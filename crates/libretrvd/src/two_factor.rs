//! The second step of a sign-in, for accounts that set one while an admin has it on
//! (`auth.two_factor`): a code of an authenticator app (RFC 6238 as those apps have it: SHA-1, 6
//! digits, 30 seconds), a code mailed to the account's address, or one of its recovery codes.
//! The web page, the launcher and the game's name box (`crate::signup`) ask for it.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use hmac::{Hmac, KeyInit, Mac};
use libretrv_store::auth::Login;
use libretrv_store::two_factor::{AppSecret, SECRET_BYTES};
use libretrv_store::{AccountId, StoreError};
use sha1::Sha1;
use time::OffsetDateTime;
use tokio::time::Instant;
use tracing::{info, warn};
use zeroize::Zeroizing;

use crate::identity::codes;
use crate::mail::Mail;
use crate::net::{PerAddress, lock};
use crate::post::{News, cause};
use crate::server::Shared;
use crate::token::{RandomError, constant_time_eq, fill_random};
use crate::web::proofs::{LASTS, Proofs, Typed};

/// Seconds that a code of an app is shown.
const STEP: i64 = 30;

/// Wrong codes of an account in an hour before no more are read.
const WRONG_PER_HOUR: usize = 10;

/// Codes mailed to an account in a minute and in a day.
const MAILS_PER_MINUTE: usize = 1;
const MAILS_PER_DAY: usize = 30;

/// Recovery codes of an account.
const RECOVERY_CODES: usize = 8;

/// Sign-ins that wait for their code at once, of one account and of all.
const MOST_OF_ONE: usize = 4;
const MOST: usize = 500;

const SERVER_FAILED: &str = "The server failed; try again later.";

/// Where an account's codes come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Method {
    App,
    /// Mails to this address.
    Email(String),
}

/// A second step being set up, by the browser that does.
#[derive(Clone)]
pub(crate) enum SettingUp {
    App(AppSecret),
    Email(String),
}

/// A sign-in on the web page whose password was right.
#[derive(Clone)]
pub(crate) struct Waiting {
    pub(crate) login: Login,
    /// The question of the app that sent the player ([`crate::web`]'s `next`).
    pub(crate) next: Option<String>,
    since: Instant,
}

/// The second steps as they run. In memory only.
pub(crate) struct Steps {
    mailed: Proofs<AccountId, ()>,
    wrong: PerAddress<AccountId>,
    mails: [PerAddress<AccountId>; 2],
    /// By the digest of the browser's cookie.
    setting_up: Mutex<HashMap<[u8; 32], (SettingUp, Instant)>>,
    waiting: Mutex<HashMap<[u8; 32], Waiting>>,
    /// Codes are read one at a time, so that no try escapes the count.
    turn: tokio::sync::Mutex<()>,
}

impl Default for Steps {
    fn default() -> Self {
        Self {
            mailed: Proofs::default(),
            wrong: PerAddress::new(Duration::from_secs(3600), WRONG_PER_HOUR),
            mails: [
                PerAddress::new(Duration::from_secs(60), MAILS_PER_MINUTE),
                PerAddress::new(Duration::from_secs(24 * 3600), MAILS_PER_DAY),
            ],
            setting_up: Mutex::default(),
            waiting: Mutex::default(),
            turn: tokio::sync::Mutex::default(),
        }
    }
}

impl Steps {
    pub(crate) fn set_up(&self, browser: [u8; 32], what: SettingUp) {
        let now = Instant::now();
        let mut all = lock(&self.setting_up);
        all.retain(|_, (_, since)| now.duration_since(*since) < LASTS);
        all.insert(browser, (what, now));
    }

    pub(crate) fn being_set_up(&self, browser: &[u8; 32]) -> Option<SettingUp> {
        let all = lock(&self.setting_up);
        let (what, since) = all.get(browser)?;
        (since.elapsed() < LASTS).then(|| what.clone())
    }

    pub(crate) fn end_set_up(&self, browser: &[u8; 32]) {
        lock(&self.setting_up).remove(browser);
    }

    /// Keeps a sign-in until its code comes, by the digest of its browser's cookie.
    pub(crate) fn wait(&self, browser: [u8; 32], login: Login, next: Option<String>) {
        let since = Instant::now();
        let mut all = lock(&self.waiting);
        all.retain(|_, one| since.duration_since(one.since) < LASTS);
        let account = login.account;
        while all.values().filter(|w| w.login.account == account).count() >= MOST_OF_ONE {
            end_oldest(&mut all, |one| one.login.account == account);
        }
        if all.len() >= MOST {
            end_oldest(&mut all, |_| true);
        }
        all.insert(browser, Waiting { login, next, since });
    }

    pub(crate) fn waits(&self, browser: &[u8; 32]) -> Option<Waiting> {
        let all = lock(&self.waiting);
        all.get(browser)
            .filter(|one| one.since.elapsed() < LASTS)
            .cloned()
    }

    pub(crate) fn end_wait(&self, browser: &[u8; 32]) {
        lock(&self.waiting).remove(browser);
    }
}

fn end_oldest(all: &mut HashMap<[u8; 32], Waiting>, of: impl Fn(&Waiting) -> bool) {
    let oldest = all
        .iter()
        .filter(|(_, one)| of(one))
        .min_by_key(|(_, one)| one.since)
        .map(|(key, _)| *key);
    if let Some(key) = oldest {
        all.remove(&key);
    }
}

/// A new secret for an app.
pub(crate) fn new_secret() -> Result<AppSecret, RandomError> {
    let mut secret = Zeroizing::new([0u8; SECRET_BYTES]);
    fill_random(secret.as_mut())?;
    Ok(secret)
}

/// `secret` as apps take it typed: base32 (RFC 4648).
pub(crate) fn secret_text(secret: &AppSecret) -> Zeroizing<String> {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut text = Zeroizing::new(String::with_capacity(32));
    for five in secret.chunks(5) {
        let bits = five
            .iter()
            .fold(0u64, |bits, &byte| bits << 8 | u64::from(byte));
        for at in (0..8).rev() {
            let index = usize::try_from(bits >> (5 * at) & 31).unwrap_or_default();
            text.push(char::from(ALPHABET[index]));
        }
    }
    text
}

/// New recovery codes and their digests.
pub(crate) fn new_recovery_codes() -> Result<(Vec<String>, Vec<[u8; 32]>), RandomError> {
    let mut made = (Vec::new(), Vec::new());
    while made.0.len() < RECOVERY_CODES {
        let code = codes::new_code()?;
        if let Some(digest) = codes::digest(&code) {
            made.0.push(code);
            made.1.push(digest);
        }
    }
    Ok(made)
}

/// The code that an app with `secret` shows in time step `step`.
fn app_code(secret: &AppSecret, step: i64) -> Option<String> {
    let mut mac = Hmac::<Sha1>::new_from_slice(&secret[..]).ok()?;
    mac.update(&step.to_be_bytes());
    let sum = mac.finalize().into_bytes();
    let at = usize::from(sum[19] & 15);
    let word: [u8; 4] = sum.get(at..at + 4)?.try_into().ok()?;
    let number = (u32::from_be_bytes(word) & 0x7fff_ffff) % 1_000_000;
    Some(format!("{number:06}"))
}

/// The time step whose code of `secret` was typed: the one at `now` or one beside it.
pub(crate) fn step_of(secret: &AppSecret, typed: &str, now: OffsetDateTime) -> Option<i64> {
    let typed: [u8; 6] = digits(typed)?.into_bytes().try_into().ok()?;
    let step = now.unix_timestamp() / STEP;
    (step - 1..=step + 1).find(|&step| {
        app_code(secret, step)
            .and_then(|code| <[u8; 6]>::try_from(code.into_bytes()).ok())
            .is_some_and(|code| constant_time_eq(&code, &typed))
    })
}

/// The 6 digits typed, spaces and dashes aside; `None` for anything else.
fn digits(typed: &str) -> Option<String> {
    let typed: String = typed
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '_'))
        .collect();
    (typed.len() == 6 && typed.bytes().all(|b| b.is_ascii_digit())).then_some(typed)
}

/// What `typed` was: right, or not and why.
enum Read {
    Right,
    Wrong(&'static str),
    Failed(&'static str),
}

const WRONG: &str = "That code is not right.";
pub(crate) const TOO_MANY: &str = "Too many wrong codes; try again in an hour.";

impl Shared {
    /// Whether accounts may have a second step.
    pub(crate) fn two_factor_on(&self) -> bool {
        self.web_sign_ups.setup().two_factor
    }

    /// Where the codes come from that a sign-in to `account` needs now, if it needs one.
    pub(crate) async fn second_step(
        &self,
        account: AccountId,
    ) -> Result<Option<Method>, StoreFailed> {
        if !self.two_factor_on() {
            return Ok(None);
        }
        let read = self
            .store
            .call(move |store| {
                let auth = store.auth();
                let Some(set) = auth.two_factor(account)? else {
                    return Ok(None);
                };
                Ok::<_, StoreError>(Some(match set.secret {
                    Some(_) => Method::App,
                    None => Method::Email(auth.email(account)?.unwrap_or_default()),
                }))
            })
            .await;
        match read {
            Ok(Ok(method)) => Ok(method),
            _ => Err(StoreFailed),
        }
    }

    /// Mails `account` a code to `to`, unless one went less than a minute ago and still works.
    pub(crate) async fn mail_second_step(
        &self,
        account: AccountId,
        to: &str,
    ) -> Result<(), &'static str> {
        const NOT_SENT: &str = "The mail with your code could not be sent; try again later.";
        let (steps, now) = (&self.web_sign_ups.two_factor, Instant::now());
        let [minute, day] = &steps.mails;
        if minute.full(account, now) && steps.mailed.address(&account, now).is_some() {
            return Ok(());
        }
        if minute.full(account, now) || day.full(account, now) {
            return Err("Many codes were mailed to you; try again later.");
        }
        if !self.web_sign_ups.setup().proven {
            return Err(NOT_SENT);
        }
        steps
            .mails
            .iter()
            .for_each(|mails| mails.note(account, now));
        let Ok(Some(code)) = steps.mailed.start(account, (), to, now) else {
            return Err(NOT_SENT);
        };
        let mail = Mail {
            unsubscribe: None,
            to: to.to_owned(),
            title: "sign in".to_owned(),
            lines: vec!["Type this code where you were asked for it.".to_owned()],
            code: Some(code),
            link: None,
            unasked: "If it was not you, someone knows your password: change it.".to_owned(),
        };
        if let Err(why) = self.send_mail("sign-in", Some(account), mail).await {
            warn!(why = cause(&why), "a sign-in's code could not be mailed");
            steps.mailed.end(&account);
            return Err(NOT_SENT);
        }
        info!(%account, "a sign-in's code is mailed");
        Ok(())
    }

    /// Checks the code `typed` for a sign-in to `account`, and spends it.
    pub(crate) async fn check_second_step(
        &self,
        account: AccountId,
        typed: &str,
    ) -> Result<(), &'static str> {
        self.read_code(account, async {
            let set = self
                .store
                .call(move |store| store.auth().two_factor(account))
                .await;
            let set = match set {
                Ok(Ok(Some(set))) => set,
                Ok(Ok(None)) => return Read::Right,
                _ => return Read::Failed(SERVER_FAILED),
            };
            let spent = match (digits(typed), set.secret) {
                (Some(_), Some(secret)) => {
                    let Some(step) = step_of(&secret, typed, OffsetDateTime::now_utc()) else {
                        return Read::Wrong(WRONG);
                    };
                    let spend = move |store: &mut libretrv_store::Store| {
                        store.auth().spend_step(account, step)
                    };
                    self.store.call(spend).await
                }
                (Some(_), None) => return self.read_mailed(account, typed),
                (None, _) => {
                    let Some(code) = codes::digest(typed) else {
                        return Read::Wrong(WRONG);
                    };
                    let spend = move |store: &mut libretrv_store::Store| {
                        store.auth().spend_recovery_code(account, &code)
                    };
                    let spent = self.store.call(spend).await;
                    if matches!(spent, Ok(Ok(true))) {
                        self.tell(account, News::RecoveryCodeUsed, None).await;
                    }
                    spent
                }
            };
            match spent {
                Ok(Ok(true)) => Read::Right,
                Ok(Ok(false)) => Read::Wrong(WRONG),
                _ => Read::Failed(SERVER_FAILED),
            }
        })
        .await
    }

    /// Checks the code `typed` against a second step of `account` that is being set up; returns
    /// the app code's time step.
    pub(crate) async fn check_set_up(
        &self,
        account: AccountId,
        what: &SettingUp,
        typed: &str,
    ) -> Result<i64, &'static str> {
        let mut step = 0;
        self.read_code(account, async {
            match what {
                SettingUp::App(secret) => {
                    match step_of(secret, typed, OffsetDateTime::now_utc()) {
                        Some(at) => step = at,
                        None => return Read::Wrong(WRONG),
                    }
                    Read::Right
                }
                SettingUp::Email(_) => self.read_mailed(account, typed),
            }
        })
        .await?;
        Ok(step)
    }

    fn read_mailed(&self, account: AccountId, typed: &str) -> Read {
        let mailed = &self.web_sign_ups.two_factor.mailed;
        match mailed.typed(&account, typed, Instant::now()) {
            Typed::Right(..) => Read::Right,
            Typed::Wrong(_) => Read::Wrong(WRONG),
            Typed::Gone => Read::Wrong("That code no longer works; ask for another one."),
        }
    }

    async fn read_code(
        &self,
        account: AccountId,
        read: impl Future<Output = Read>,
    ) -> Result<(), &'static str> {
        let steps = &self.web_sign_ups.two_factor;
        let _turn = steps.turn.lock().await;
        if steps.wrong.full(account, Instant::now()) {
            return Err(TOO_MANY);
        }
        match read.await {
            Read::Right => Ok(()),
            Read::Failed(why) => Err(why),
            Read::Wrong(why) => {
                info!(%account, "a wrong code after the password");
                steps.wrong.note(account, Instant::now());
                Err(why)
            }
        }
    }
}

/// The store did not answer.
#[derive(Debug)]
pub(crate) struct StoreFailed;

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 6238, appendix B, its last 6 digits.
    #[test]
    fn app_codes_are_the_standard_ones() {
        let secret = Zeroizing::new(*b"12345678901234567890");
        assert_eq!(&*secret_text(&secret), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        let at = |seconds| OffsetDateTime::from_unix_timestamp(seconds).unwrap();
        for (seconds, code) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_234_567_890, "005924"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(step_of(&secret, code, at(seconds)), Some(seconds / STEP));
        }
        assert_eq!(step_of(&secret, "287 082", at(59 + STEP)), Some(1));
        assert_eq!(step_of(&secret, "287082", at(59 + 2 * STEP)), None);
        assert_eq!(step_of(&secret, "28708", at(59)), None);
    }
}
