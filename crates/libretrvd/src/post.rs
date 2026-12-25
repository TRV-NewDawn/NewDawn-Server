//! The mails that wait in the store and go out in the background (`libretrv_store::Mails`), and the
//! note of every mail sent. A code that a player waits for goes out at once ([`Shared::send_mail`]).

use std::sync::Arc;
use std::time::Duration;

use libretrv_admin::{AdminError, Feature, to_result};
use libretrv_store::auth::{Login, digest, is_email};
use libretrv_store::known_devices::NewDevice;
use libretrv_store::mailings::ADMIN_MAIL;
use libretrv_store::{AccountId, DueMail, Store, StoreError};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::macros::format_description;
use tracing::{info, warn};

use crate::mail::Mail;
use crate::server::Shared;
use crate::web::session::new_token;

/// How often the mails that wait are looked at, unless one is queued.
const LOOK: Duration = Duration::from_secs(20);

/// How often the note of old mails is dropped.
const PRUNE: Duration = Duration::from_secs(3600);

/// The kind of the mails with a login name and a link that sets a new password. The link's key is
/// made as the mail goes out, so that the store never has it.
const WAY_BACK: &str = "way-back";

/// The kind of the mails about a new device, whose link's key is made like that of [`WAY_BACK`].
const NEW_DEVICE: &str = "new-device";

/// How long the link of a way back works.
pub(crate) const LINK_LASTS: time::Duration = time::Duration::minutes(30);

/// Whether `login` may be mailed a way back.
fn may_come_back(login: &Login) -> bool {
    login.allowed && !login.is_provisional()
}

/// What a queued mail says.
#[derive(Serialize, Deserialize)]
struct Words {
    title: String,
    lines: Vec<String>,
    unasked: String,
    /// The link of a new device's mail (`libretrv_store::known_devices::NewDevice`).
    #[serde(default)]
    device_link: Option<i64>,
}

/// What happened to an account, which its player is told by mail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum News {
    /// Its email address is another one now; told to the one before.
    AddressChanged,
    /// Its player set another password on the account page.
    PasswordChanged,
    /// A mailed link set its password.
    PasswordReset,
    /// An admin's setup or reset code set its password.
    PasswordByCode,
    TwoFactorOn,
    TwoFactorOff,
    /// An admin turned its 2FA off.
    TwoFactorOffByAdmin,
    RecoveryCodeUsed,
    PasskeyAdded,
    /// Its player asked to have it erased.
    DeletionAsked,
    Deleted,
}

impl News {
    /// The mail's kind.
    fn kind(self) -> &'static str {
        match self {
            Self::AddressChanged => "address-changed",
            Self::PasswordChanged => "password-changed",
            Self::PasswordReset => "password-reset",
            Self::PasswordByCode => "password-by-code",
            Self::TwoFactorOn => "2fa-on",
            Self::TwoFactorOff => "2fa-off",
            Self::TwoFactorOffByAdmin => "2fa-off-by-admin",
            Self::RecoveryCodeUsed => "recovery-code-used",
            Self::PasskeyAdded => "passkey-added",
            Self::DeletionAsked => "deletion-asked",
            Self::Deleted => "account-deleted",
        }
    }

    /// The mail's title, what happened to "Your account", and what to do if it was not its player.
    fn says(self) -> (&'static str, &'static str, &'static str) {
        const CHANGE_IT: &str = "If it was not you, change your password now and tell the admin.";
        match self {
            Self::AddressChanged => (
                "your account has a new address",
                "uses another email address now, and this one no longer belongs to it.",
                CHANGE_IT,
            ),
            Self::PasswordChanged => (
                "your password was changed",
                "has a new password, set on its account page. The game, your other browsers and \
                 your apps are signed out.",
                "If it was not you, someone knew your password: tell the admin now.",
            ),
            Self::PasswordReset => (
                "your password was changed",
                "has a new password, set with a link mailed to this address. The game, your \
                 browsers and your apps are signed out.",
                "If it was not you, someone reads your mail: change the password of your mail \
                 account first, then tell the admin.",
            ),
            Self::PasswordByCode => (
                "your password was changed",
                "has a new password, set with a code from an admin.",
                "If it was not you, tell the admin now.",
            ),
            Self::TwoFactorOn => (
                "2FA is on",
                "asks for a code after the password now.",
                CHANGE_IT,
            ),
            Self::TwoFactorOff => (
                "2FA is off",
                "no longer asks for a code after the password.",
                CHANGE_IT,
            ),
            Self::TwoFactorOffByAdmin => (
                "2FA is off",
                "no longer asks for a code after the password: an admin turned its 2FA off.",
                "If you did not ask for it, tell the admin now.",
            ),
            Self::RecoveryCodeUsed => (
                "a recovery code was used",
                "was opened with one of its recovery codes, which does not work again.",
                "If it was not you, change your password now, make new recovery codes and tell the \
                 admin.",
            ),
            Self::PasskeyAdded => (
                "a passkey was added",
                "has a new passkey, which signs in on the site without the password.",
                "If it was not you, remove it on your account page, change your password now and tell \
                 the admin.",
            ),
            Self::DeletionAsked => (
                "your account will be deleted",
                "will be deleted in 7 days and works as before until then. To keep it, sign in on \
                 the site and press \"Keep my account\".",
                "If it was not you, keep the account and change your password now.",
            ),
            Self::Deleted => (
                "your account was deleted",
                "was deleted.",
                "If it was not you, tell the admin.",
            ),
        }
    }

    /// The mail; `place` is " at <host>" or empty.
    fn words(self, place: &str, at: OffsetDateTime) -> Words {
        let (title, happened, unasked) = self.says();
        Words {
            title: title.to_owned(),
            lines: vec![
                format!("Your account{place} {happened}"),
                format!("When: {}.", time_text(at)),
            ],
            unasked: unasked.to_owned(),
            device_link: None,
        }
    }
}

pub(crate) fn time_text(at: OffsetDateTime) -> String {
    let form =
        format_description!("[day padding:none] [month repr:long] [year], [hour]:[minute] UTC");
    let at = at.to_offset(time::UtcOffset::UTC);
    at.format(&form).unwrap_or_else(|_| at.to_string())
}

/// Why a mail did not go, without the mail server's own words, which may hold the address.
pub(crate) fn cause(why: &str) -> &str {
    why.split(": ").next().unwrap_or_default()
}

/// Queues the mail of `news` about `account` to `to`.
pub(crate) fn queue(
    store: &mut Store,
    account: Option<AccountId>,
    to: &str,
    news: News,
    place: &str,
) -> Result<(), StoreError> {
    let now = OffsetDateTime::now_utc();
    let content = serde_json::to_string(&news.words(place, now))
        .map_err(|error| StoreError::InvalidInput(error.to_string()))?;
    let mut mails = store.mails();
    mails.queue(news.kind(), account, to, &content, now)
}

/// The kind of the mail with the reply to an appeal.
const APPEAL: &str = "appeal";

impl Shared {
    /// Mails `account` the reply to its appeal, if mails are on and it has an address; whether one is queued.
    pub(crate) async fn mail_appeal_reply(
        &self,
        account: AccountId,
        reply: &str,
        lifted: bool,
    ) -> bool {
        if self.web_sign_ups.setup().mailer.is_none() {
            return false;
        }
        let place = crate::web::at_host(self);
        let outcome = if lifted {
            "The ban is lifted, and you can play again."
        } else {
            "The ban stays."
        };
        let mut lines = vec![format!(
            "The admins replied to your appeal{place}. {outcome}"
        )];
        let written = reply.lines().filter(|line| !line.trim().is_empty());
        lines.extend(written.map(str::to_owned));
        let words = Words {
            title: "the reply to your appeal".to_owned(),
            lines,
            unasked: "You also read it on the account page.".to_owned(),
            device_link: None,
        };
        let Ok(content) = serde_json::to_string(&words) else {
            return false;
        };
        let now = OffsetDateTime::now_utc();
        let queued = self
            .store
            .call(move |store| {
                let Some(to) = store.auth().email(account)? else {
                    return Ok(false);
                };
                let mut mails = store.mails();
                mails.queue(APPEAL, Some(account), &to, &content, now)?;
                Ok::<_, StoreError>(true)
            })
            .await;
        match queued {
            Ok(Ok(true)) => {
                self.web_sign_ups.queued.notify_one();
                true
            }
            Ok(Ok(false)) => false,
            Ok(Err(error)) => {
                warn!(%account, %error, "the reply to an appeal was not mailed");
                false
            }
            Err(_) => {
                warn!(%account, "the reply to an appeal was not mailed: the store is gone");
                false
            }
        }
    }

    /// Sends `mail` now and notes what became of it; else why not, in words for an admin.
    pub(crate) async fn send_mail(
        &self,
        kind: &'static str,
        account: Option<AccountId>,
        mail: Mail,
    ) -> Result<(), String> {
        let sent = self.deliver(mail).await;
        let failed = sent.as_ref().err().map(|why| cause(why).to_owned());
        let now = OffsetDateTime::now_utc();
        let noted = self
            .store
            .call(move |store| store.mails().note(kind, account, failed.as_deref(), now))
            .await;
        if !matches!(noted, Ok(Ok(()))) {
            warn!(kind, "a mail sent was not noted");
        }
        sent
    }

    pub(crate) async fn deliver(&self, mail: Mail) -> Result<(), String> {
        let Some(mailer) = self.web_sign_ups.setup().mailer else {
            return Err("no mail server is set".to_owned());
        };
        let host = self.auth.public_host.as_deref();
        mailer.send(&self.auth.name, host, mail).await
    }

    /// What is queued of a mail that an admin writes to one player.
    pub(crate) fn words_to_one(&self, title: &str, text: &str) -> Result<String, AdminError> {
        to_result(&Words {
            title: title.to_owned(),
            lines: crate::mailing::paragraphs(text),
            unasked: crate::mailing::TO_ONE.to_owned(),
            device_link: None,
        })
        .map(|words| words.to_string())
    }

    /// Whether `due`, which an admin wrote, may still go: the feature is on and the address is the player's.
    async fn still_theirs(&self, due: &DueMail) -> Result<bool, String> {
        let (Some(account), true) = (due.account, self.feature_on(Feature::PlayerMail)) else {
            return Ok(false);
        };
        let now = self
            .store
            .call(move |store| store.auth().email(account))
            .await;
        match now {
            Ok(Ok(now)) => Ok(now.as_ref() == Some(&due.to)),
            Ok(Err(error)) => Err(error.to_string()),
            Err(_) => Err("the store is gone".to_owned()),
        }
    }

    /// Mails `news` about `account` to `to`, or to the address it proved, if it has one.
    pub(crate) async fn tell(&self, account: AccountId, news: News, to: Option<String>) {
        if self.web_sign_ups.setup().mailer.is_none() {
            return;
        }
        let place = crate::web::at_host(self);
        let queued = self
            .store
            .call(move |store| {
                let to = match to {
                    Some(to) => Some(to),
                    None => store.auth().email(account)?,
                };
                to.map_or(Ok(()), |to| queue(store, Some(account), &to, news, &place))
            })
            .await;
        match queued {
            Ok(Ok(())) => self.web_sign_ups.queued.notify_one(),
            Ok(Err(error)) => warn!(%account, ?news, %error, "a mail was not queued"),
            Err(_) => warn!(%account, ?news, "a mail was not queued: the store is gone"),
        }
    }

    /// Mails the account that `who` names, by its login name or its address, both ways back in;
    /// nothing when there is none that may sign in, or it was mailed many times.
    pub(crate) async fn mail_way_back(&self, who: String) {
        let read = self
            .store
            .call(move |store| {
                let auth = store.auth();
                let login = if is_email(&who) {
                    let owner = auth.email_owner(&who)?;
                    owner.map_or(Ok(None), |owner| auth.login_of(owner))?
                } else {
                    auth.login(&who)?
                };
                let Some(login) = login.filter(may_come_back) else {
                    return Ok(None);
                };
                let to = auth.email(login.account)?;
                Ok::<_, StoreError>(to.map(|to| (login.account, to)))
            })
            .await;
        let (account, to) = match read {
            Ok(Ok(Some(found))) => found,
            Ok(Ok(None)) => return,
            Ok(Err(error)) => return warn!(%error, "a way back was not mailed"),
            Err(_) => return warn!("a way back was not mailed: the store is gone"),
        };
        if !self.web_sign_ups.count_back(account) {
            info!(%account, "no more ways back are mailed to an account for now");
            return;
        }
        let now = OffsetDateTime::now_utc();
        let queued = self
            .store
            .call(move |store| store.mails().queue(WAY_BACK, Some(account), &to, "", now))
            .await;
        match queued {
            Ok(Ok(())) => self.web_sign_ups.queued.notify_one(),
            Ok(Err(error)) => warn!(%account, %error, "a way back was not mailed"),
            Err(_) => warn!(%account, "a way back was not mailed: the store is gone"),
        }
    }

    /// The mail with the login name of the account of `due` and a new link that sets its password;
    /// `None` when the account may not sign in or has another address since.
    async fn way_back(&self, due: &DueMail) -> Result<Option<Mail>, String> {
        let (Some(account), Some(site)) = (due.account, self.auth.public_url.as_deref()) else {
            return Ok(None);
        };
        let token = new_token().map_err(|error| error.to_string())?;
        let (hash, to) = (digest(&token), due.to.clone());
        let started = self
            .store
            .call(move |store| {
                let mut auth = store.auth();
                let here = auth.email(account)?.as_ref() == Some(&to);
                let login = auth.login_of(account)?.filter(may_come_back);
                let Some(login) = login.filter(|_| here) else {
                    return Ok(None);
                };
                let now = OffsetDateTime::now_utc();
                auth.start_reset(account, &hash, now, now.saturating_add(LINK_LASTS))?;
                Ok::<_, StoreError>(Some(login.login_name))
            })
            .await;
        let name = match started {
            Ok(Ok(Some(name))) => name,
            Ok(Ok(None)) => return Ok(None),
            Ok(Err(error)) => return Err(error.to_string()),
            Err(_) => return Err("the store is gone".to_owned()),
        };
        let link = format!("{}/reset#{}", site.trim_end_matches('/'), *token);
        Ok(Some(Mail {
            unsubscribe: None,
            to: due.to.clone(),
            title: "sign in again".to_owned(),
            lines: vec![
                format!("Your login name{} is {name}.", crate::web::at_host(self)),
                "Forgot your password too? This link sets a new one. It works once, for 30 \
                 minutes."
                    .to_owned(),
            ],
            code: None,
            link: Some(("Set a new password", link)),
            unasked: "If it was not you, ignore this mail: nothing changes without the link."
                .to_owned(),
        }))
    }

    /// Mails `account` that `device`, not seen before, signed in to it; nothing when it has no address, no mail can
    /// go, or it was mailed many times today.
    pub(crate) async fn tell_new_device(&self, account: AccountId, device: &str, new: NewDevice) {
        let Some((link, to)) = new.mail else {
            return;
        };
        let on = self.feature_on(Feature::DeviceMails);
        if !on || !self.mails_back() || !self.web_sign_ups.count_device(account) {
            return;
        }
        let now = OffsetDateTime::now_utc();
        let words = Words {
            title: "a new device signed in".to_owned(),
            lines: vec![
                format!(
                    "Someone signed in to your account{} from a device that we have not seen before: {device}.",
                    crate::web::at_host(self)
                ),
                format!("When: {}.", time_text(now)),
                "If it was not you, the link below signs everyone out, undoes what they changed and asks you for a new password. It works for \
                 7 days."
                    .to_owned(),
            ],
            unasked: "If it was you, there is nothing to do.".to_owned(),
            device_link: Some(link),
        };
        let queued = self
            .store
            .call(move |store| {
                let content = serde_json::to_string(&words)
                    .map_err(|error| StoreError::InvalidInput(error.to_string()))?;
                let mut mails = store.mails();
                mails.queue(NEW_DEVICE, Some(account), &to, &content, now)
            })
            .await;
        match queued {
            Ok(Ok(())) => self.web_sign_ups.queued.notify_one(),
            Ok(Err(error)) => warn!(%account, %error, "a new device was not mailed about"),
            Err(_) => warn!(%account, "a new device was not mailed about: the store is gone"),
        }
    }

    /// The address of the link `id` for the mail `due` about a new device, with a key of its own; `None` when it
    /// no longer works.
    async fn disown_link(&self, due: &DueMail, id: i64) -> Result<Option<String>, String> {
        let Some(site) = self.auth.public_url.as_deref() else {
            return Ok(None);
        };
        let token = new_token().map_err(|error| error.to_string())?;
        let (hash, to) = (digest(&token), due.to.clone());
        let armed = self
            .store
            .call(move |store| {
                let now = OffsetDateTime::now_utc();
                store.auth().arm_device_link(id, &to, &hash, now)
            })
            .await;
        match armed {
            Ok(Ok(true)) => Ok(Some(format!(
                "{}/not-me#{}",
                site.trim_end_matches('/'),
                *token
            ))),
            Ok(Ok(false)) => Ok(None),
            Ok(Err(error)) => Err(error.to_string()),
            Err(_) => Err("the store is gone".to_owned()),
        }
    }

    /// What `due` says; `None` when it has nothing to say any more.
    async fn mail_of(&self, due: &DueMail) -> Result<Option<Mail>, String> {
        if due.kind == WAY_BACK {
            return self.way_back(due).await;
        }
        if due.kind == ADMIN_MAIL && !self.still_theirs(due).await? {
            return Ok(None);
        }
        let words: Words = serde_json::from_str(&due.content).map_err(|e| e.to_string())?;
        let link = match words.device_link {
            None => None,
            Some(id) => {
                let Some(link) = self.disown_link(due, id).await? else {
                    return Ok(None);
                };
                Some(("This wasn't me", link))
            }
        };
        Ok(Some(Mail {
            unsubscribe: None,
            to: due.to.clone(),
            title: words.title,
            lines: words.lines,
            code: None,
            link,
            unasked: words.unasked,
        }))
    }

    /// Tries the mail that has waited longest; whether there was one, noted.
    async fn send_due(&self) -> bool {
        let now = OffsetDateTime::now_utc();
        let due = match self.store.call(move |store| store.mails().due(now)).await {
            Ok(Ok(Some(due))) => due,
            Ok(Ok(None)) | Err(_) => return false,
            Ok(Err(error)) => {
                warn!(%error, "the mails that wait were not read");
                return false;
            }
        };
        let (id, kind) = (due.id, due.kind.clone());
        let sent = if self.web_sign_ups.setup().proven {
            match self.mail_of(&due).await {
                Ok(Some(mail)) => self.deliver(mail).await,
                Ok(None) => return self.give_up(due).await,
                Err(why) => Err(why),
            }
        } else {
            Err("the mail server is not tested".to_owned())
        };
        let now = OffsetDateTime::now_utc();
        let failed = sent.err().map(|why| cause(&why).to_owned());
        let why = failed.clone();
        let noted = self
            .store
            .call(move |store| match why {
                None => store.mails().sent(id, now).map(|()| false),
                Some(why) => store.mails().failed(id, &why, now),
            })
            .await;
        match (noted, failed) {
            (Ok(Ok(_)), None) => info!(kind, "a mail is sent"),
            (Ok(Ok(true)), Some(why)) => warn!(kind, why, "a mail was not sent; it is tried again"),
            (Ok(Ok(false)), Some(why)) => warn!(kind, why, "a mail was not sent; it is given up"),
            (Ok(Err(error)), _) => {
                warn!(kind, %error, "what became of a mail was not noted");
                return false;
            }
            (Err(_), _) => return false,
        }
        true
    }

    /// Notes that `due` is not sent, for its account changed; whether it was noted.
    async fn give_up(&self, due: DueMail) -> bool {
        let (id, now) = (due.id, OffsetDateTime::now_utc());
        let why = "the account changed";
        let noted = self
            .store
            .call(move |store| store.mails().give_up(id, why, now))
            .await;
        info!(kind = due.kind, why, "a mail is not sent");
        matches!(noted, Ok(Ok(())))
    }

    async fn prune_mails(&self) {
        let now = OffsetDateTime::now_utc();
        let mailings = self
            .store
            .call(move |store| store.mailings().prune(now))
            .await;
        if let Ok(Err(error)) = mailings {
            warn!(%error, "old mailings were not dropped");
        }
        match self.store.call(move |store| store.mails().prune(now)).await {
            Ok(Ok(0)) | Err(_) => {}
            Ok(Ok(rows)) => info!(rows, "the notes of old mails were dropped"),
            Ok(Err(error)) => warn!(%error, "the notes of old mails were not dropped"),
        }
    }
}

/// Sends the mails that wait until trvd stops. One cut off by the stop is sent again.
pub(crate) fn serve(shared: &Arc<Shared>) {
    let task = Arc::clone(shared);
    shared.tracker.spawn(async move {
        let mut looks = tokio::time::interval(LOOK);
        let mut prunes = tokio::time::interval(PRUNE);
        loop {
            tokio::select! {
                () = task.shutdown.cancelled() => return,
                () = task.web_sign_ups.queued.notified() => {}
                _ = looks.tick() => {}
                _ = prunes.tick() => task.prune_mails().await,
            }
            loop {
                tokio::select! {
                    () = task.shutdown.cancelled() => return,
                    more = task.send_due() => if !more { break },
                }
            }
        }
    });
}
