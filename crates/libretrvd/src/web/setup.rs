//! What the web page needs to sign players up, as an admin set it up (`mail.set`, `captcha.set`,
//! `auth.signup`), and the codes it mailed.

use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use libretrv_admin::ApiPart;
use libretrv_admin::invites::InviteReward;
use libretrv_store::auth::digest;
use libretrv_store::{AccountId, SiteSecret, SiteSetting, Store, StoreError};
use tokio::sync::Notify;
use tokio::time::Instant;
use tracing::warn;

use super::proofs::Proofs;
use crate::captcha::Captcha;
use crate::features::Switches;
use crate::mail::Mailer;
use crate::net::{PerAddress, lock};
use crate::server::Shared;
use crate::texts::t;
use crate::two_factor::Steps;

/// Codes mailed to one address in a minute and in a day.
const TO_ONE_PER_MINUTE: usize = 1;
const TO_ONE_PER_DAY: usize = 5;

/// Codes mailed in all in an hour and in a day.
const PER_HOUR: usize = 60;
const PER_DAY: usize = 200;

/// Mails with a way back to one account in an hour and in a day, and to all in an hour.
const BACK_PER_HOUR: usize = 3;
const BACK_PER_DAY: usize = 6;
const BACK_IN_ALL: usize = 60;
/// Mails about new devices to one account in a day.
const DEVICES_PER_DAY: usize = 5;

const DAY: Duration = Duration::from_secs(24 * 3600);

/// The settings, as the store keeps them.
#[derive(Clone, Default)]
pub(crate) struct Setup {
    /// The admin's switch of the web page, over trvd.yaml's `auth.web_signup`.
    pub(crate) web: Option<bool>,
    /// The admin's switch of the HTTP API, over trvd.yaml's `api.enabled`.
    pub(crate) api: Option<bool>,
    /// Whether accounts may have a second step.
    pub(crate) two_factor: bool,
    /// The parts of it an admin left off, over trvd.yaml's `api.off`.
    pub(crate) api_off: Option<Vec<ApiPart>>,
    /// The features an admin switched, over trvd.yaml's `features`.
    pub(crate) features: Switches,
    pub(crate) mailer: Option<Arc<Mailer>>,
    /// Whether an admin typed back a code sent through the mail server.
    pub(crate) proven: bool,
    pub(crate) captcha: Option<Arc<Captcha>>,
    /// What a player gets for a friend its link brought.
    pub(crate) invite_reward: Option<Arc<InviteReward>>,
}

impl Setup {
    /// Reads the settings from `store`; ones that cannot be read are warned of and left out.
    pub(crate) fn load(store: &mut Store) -> Result<Self, StoreError> {
        let mut kept = store.moderation();
        let relay = kept.site_setting(SiteSetting::MailServer)?;
        let relay = relay.and_then(|relay| {
            serde_json::from_str(&relay)
                .inspect_err(|error| warn!(%error, "the mail server kept cannot be read"))
                .ok()
        });
        let password = kept.site_secret(SiteSecret::MailPassword)?;
        let site_key = kept.site_setting(SiteSetting::CaptchaKey)?;
        let secret = kept.site_secret(SiteSecret::CaptchaSecret)?;
        Ok(Self {
            web: (kept.site_setting(SiteSetting::WebSignup)?).map(|on| on == "1"),
            api: (kept.site_setting(SiteSetting::Api)?).map(|on| on == "1"),
            two_factor: (kept.site_setting(SiteSetting::TwoFactor)?).is_some(),
            api_off: (kept.site_setting(SiteSetting::ApiOff)?).map(|off| {
                off.split(' ')
                    .filter_map(|part| part.parse().ok())
                    .collect()
            }),
            features: (kept.site_setting(SiteSetting::Features)?)
                .map(|kept| Switches::read(&kept))
                .unwrap_or_default(),
            invite_reward: (kept.site_setting(SiteSetting::InviteReward)?).and_then(|kept| {
                serde_json::from_str::<InviteReward>(&kept)
                    .inspect_err(|error| warn!(%error, "the reward for invites cannot be read"))
                    .map(Arc::new)
                    .ok()
            }),
            proven: relay.is_some() && kept.site_setting(SiteSetting::MailProven)?.is_some(),
            mailer: relay.map(|relay| Arc::new(Mailer { relay, password })),
            captcha: site_key
                .zip(secret)
                .map(|(site_key, secret)| Arc::new(Captcha { site_key, secret })),
        })
    }
}

/// A sign-up that waits for its code.
#[derive(Clone)]
pub(crate) struct Joining {
    pub(crate) login_name: String,
    pub(crate) player_name: String,
    /// The password's hash.
    pub(crate) hash: String,
    /// The digest of its invite.
    pub(crate) invite: Option<[u8; 32]>,
    /// The invite link it came by, and the address it was asked from.
    pub(crate) by: Option<String>,
    pub(crate) client: IpAddr,
    /// Whether the address was another account's: no code is right for it.
    pub(crate) taken: bool,
}

/// The web page's sign-ups as they run.
pub(crate) struct WebSignUps {
    setup: Mutex<Setup>,
    /// The new accounts waiting for their code, by the digest of their browser's cookie.
    pub(super) joining: Proofs<[u8; 32], Joining>,
    /// The new addresses of signed-in players, by their sign-in; whether another account has it.
    pub(super) addresses: Proofs<[u8; 32], bool>,
    /// The test mail of the admin.
    pub(crate) tests: Proofs<(), ()>,
    pub(crate) two_factor: Steps,
    /// Told of each mail queued ([`crate::post`]).
    pub(crate) queued: Notify,
    /// Told of each mailing started ([`crate::mailing`]).
    pub(crate) news: Notify,
    to_one: [PerAddress<[u8; 32]>; 2],
    in_all: [PerAddress<()>; 2],
    back: [PerAddress<AccountId>; 2],
    back_in_all: PerAddress<()>,
    devices: PerAddress<AccountId>,
}

impl WebSignUps {
    pub(crate) fn new(setup: Setup) -> Self {
        Self {
            setup: Mutex::new(setup),
            joining: Proofs::default(),
            addresses: Proofs::default(),
            tests: Proofs::default(),
            two_factor: Steps::default(),
            queued: Notify::new(),
            news: Notify::new(),
            to_one: [
                PerAddress::new(Duration::from_secs(60), TO_ONE_PER_MINUTE),
                PerAddress::new(DAY, TO_ONE_PER_DAY),
            ],
            in_all: [
                PerAddress::new(Duration::from_secs(3600), PER_HOUR),
                PerAddress::new(DAY, PER_DAY),
            ],
            back: [
                PerAddress::new(Duration::from_secs(3600), BACK_PER_HOUR),
                PerAddress::new(DAY, BACK_PER_DAY),
            ],
            back_in_all: PerAddress::new(Duration::from_secs(3600), BACK_IN_ALL),
            devices: PerAddress::new(DAY, DEVICES_PER_DAY),
        }
    }

    pub(crate) fn setup(&self) -> Setup {
        lock(&self.setup).clone()
    }

    pub(crate) fn set_setup(&self, change: impl FnOnce(&mut Setup)) {
        change(&mut lock(&self.setup));
    }

    /// Whether no more codes go out this hour or this day.
    pub(crate) fn full(&self) -> bool {
        let now = Instant::now();
        self.in_all.iter().any(|sent| sent.full((), now))
    }

    /// Counts a mail to `to`, unless it or all of them are past a limit: then why not.
    pub(super) fn count(&self, to: &str) -> Result<(), &'static str> {
        let (key, now) = (digest(&to.to_ascii_lowercase()), Instant::now());
        if self.to_one.iter().any(|sent| sent.full(key, now)) {
            return Err(t!("why.address_sent_many"));
        }
        if self.full() {
            warn!("account page: no more codes are mailed for now; the limit is reached");
            return Err(t!("why.too_many_people"));
        }
        self.to_one.iter().for_each(|sent| sent.note(key, now));
        self.in_all.iter().for_each(|sent| sent.note((), now));
        Ok(())
    }

    /// Counts a mail about a new device to `account`; whether one may go.
    pub(crate) fn count_device(&self, account: AccountId) -> bool {
        let max = self.devices.max();
        self.devices.take(account, max, Instant::now()).passed
    }

    /// Counts a mail with a way back to `account`; whether one may go. Nobody is told of these
    /// limits: they would say that there is such an account.
    pub(crate) fn count_back(&self, account: AccountId) -> bool {
        let now = Instant::now();
        let spent = self.back.iter().any(|sent| sent.full(account, now));
        if spent || self.back_in_all.full((), now) {
            return false;
        }
        self.back.iter().for_each(|sent| sent.note(account, now));
        self.back_in_all.note((), now);
        true
    }
}

impl Shared {
    /// Whether the web page is on: it takes setup codes, and new accounts once it can
    /// ([`Shared::web_joins`]).
    pub(crate) fn web_page(&self) -> bool {
        let switched = self.web_sign_ups.setup().web;
        switched.unwrap_or(self.auth.web_signup)
    }

    /// Whether a forgotten login name or password comes back by mail (`crate::web`'s `/forgot`): a
    /// proven mail server sends it, and the link leads to `auth.public_url`.
    pub(crate) fn mails_back(&self) -> bool {
        let here = self.auth.public_url.is_some() && self.auth.ticket_key.is_some();
        here && self.web_sign_ups.setup().proven
    }

    /// Whether the web page makes new accounts: it is on, a proven mail server sends its codes, and
    /// players do not come with accounts of the Network.
    pub(crate) fn web_joins(&self) -> bool {
        self.web_page() && self.web_sign_ups.setup().proven && !super::network::on(self)
    }
}
