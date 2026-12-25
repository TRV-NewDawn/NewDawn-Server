//! The mails that wait in the store and go out in the background (`libretrv_store::Mails`), and the
//! note of every mail sent. A code that a player waits for goes out at once ([`Shared::send_mail`]).

use std::sync::Arc;
use std::time::Duration;

use libretrv_store::{AccountId, DueMail, Store, StoreError};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::macros::format_description;
use tracing::{info, warn};

use crate::mail::Mail;
use crate::server::Shared;

/// How often the mails that wait are looked at, unless one is queued.
const LOOK: Duration = Duration::from_secs(20);

/// How often the note of old mails is dropped.
const PRUNE: Duration = Duration::from_secs(3600);

/// What a queued mail says.
#[derive(Serialize, Deserialize)]
struct Words {
    title: String,
    lines: Vec<String>,
    unasked: String,
}

/// What happened to an account, which its player is told by mail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum News {
    /// Its email address is another one now; told to the one before.
    AddressChanged,
}

impl News {
    /// The mail's kind.
    fn kind(self) -> &'static str {
        match self {
            Self::AddressChanged => "address-changed",
        }
    }

    /// What the mail says of account's change at `at`; `place` is " at <host>" or empty.
    fn words(self, place: &str, at: OffsetDateTime) -> Words {
        let at = time_text(at);
        let (title, line, unasked) = match self {
            Self::AddressChanged => (
                "your account has a new address",
                format!(
                    "Your account{place} uses another email address since {at}, and this one no \
                     longer belongs to it."
                ),
                "If it was not you, change your password there and tell the admin.",
            ),
        };
        Words {
            title: title.to_owned(),
            lines: vec![line],
            unasked: unasked.to_owned(),
        }
    }
}

fn time_text(at: OffsetDateTime) -> String {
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
fn queue(
    store: &mut Store,
    account: AccountId,
    to: &str,
    news: News,
    place: &str,
) -> Result<(), StoreError> {
    let now = OffsetDateTime::now_utc();
    let content = serde_json::to_string(&news.words(place, now))
        .map_err(|error| StoreError::InvalidInput(error.to_string()))?;
    let mut mails = store.mails();
    mails.queue(news.kind(), Some(account), to, &content, now)
}

impl Shared {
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

    async fn deliver(&self, mail: Mail) -> Result<(), String> {
        let Some(mailer) = self.web_sign_ups.setup().mailer else {
            return Err("no mail server is set".to_owned());
        };
        let host = self.auth.public_host.as_deref();
        mailer.send(&self.auth.name, host, mail).await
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
                to.map_or(Ok(()), |to| queue(store, account, &to, news, &place))
            })
            .await;
        match queued {
            Ok(Ok(())) => self.web_sign_ups.queued.notify_one(),
            Ok(Err(error)) => warn!(%account, ?news, %error, "a mail was not queued"),
            Err(_) => warn!(%account, ?news, "a mail was not queued: the store is gone"),
        }
    }

    /// What `due` says.
    fn mail_of(due: &DueMail) -> Result<Mail, String> {
        let words: Words = serde_json::from_str(&due.content).map_err(|e| e.to_string())?;
        Ok(Mail {
            to: due.to.clone(),
            title: words.title,
            lines: words.lines,
            code: None,
            unasked: words.unasked,
        })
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
        let sent = match Self::mail_of(&due) {
            Ok(_) if !self.web_sign_ups.setup().proven => {
                Err("the mail server is not tested".to_owned())
            }
            Ok(mail) => self.deliver(mail).await,
            Err(why) => Err(why),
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

    async fn prune_mails(&self) {
        let now = OffsetDateTime::now_utc();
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
