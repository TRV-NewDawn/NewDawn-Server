//! Who is signed in to the account page, in a browser or in the launcher. In memory only: a restart
//! signs everyone out.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use libretrv_admin::http::Request;
use libretrv_store::AccountId;
use libretrv_store::auth::{Login, digest};
use time::OffsetDateTime;
use zeroize::Zeroizing;

use crate::net::lock;
use crate::token::{RandomError, constant_time_eq, fill_random};

/// The sign-in's cookie; a browser takes a `__Host-` one from this host alone, over HTTPS.
const COOKIE: &str = "__Host-trv";

/// How long a sign-in lasts without a request.
const IDLE: Duration = Duration::from_secs(30 * 60);

/// How long a sign-in lasts at most.
const LONGEST: Duration = Duration::from_secs(12 * 3600);

/// Most sign-ins held, of one account and of all; past either the oldest ends.
const MOST_OF_ONE: usize = 8;
const MOST: usize = 1024;

/// The browsers and launchers signed in, by the digest of their cookie or key.
#[derive(Default)]
pub(crate) struct WebSessions(Mutex<HashMap<[u8; 32], Held>>);

/// What a sign-in was made from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SignedIn {
    /// Whether it is the launcher's account page.
    pub(crate) launcher: bool,
    pub(crate) name: String,
    pub(crate) address: String,
    /// When its device was first seen; a new password keeps it.
    pub(crate) device_since: OffsetDateTime,
}

/// A sign-in as its player's list has it.
pub(crate) struct Listed {
    pub(crate) key: [u8; 32],
    /// The first 8 hex digits of its key, which open nothing.
    pub(crate) id: String,
    pub(crate) signed_in: SignedIn,
    pub(crate) age: Duration,
    pub(crate) idle: Duration,
}

fn short_id(key: &[u8; 32]) -> String {
    hex::encode(&key[..4])
}

/// One sign-in.
#[derive(Clone)]
struct Held {
    account: AccountId,
    csrf: [u8; 32],
    /// The digest of the password hash it was made with: another one ends it.
    password: [u8; 32],
    signed_in: SignedIn,
    created: Instant,
    seen: Instant,
}

impl Held {
    fn live(&self, now: Instant) -> bool {
        now.duration_since(self.seen) < IDLE && now.duration_since(self.created) < LONGEST
    }
}

/// A browser's sign-in, as its request found it.
pub(crate) struct Session {
    key: [u8; 32],
    pub(crate) account: AccountId,
    csrf: [u8; 32],
    password: [u8; 32],
    signed_in: SignedIn,
    age: Duration,
}

impl Session {
    /// How long ago it was made.
    pub(crate) fn age(&self) -> Duration {
        self.age
    }

    /// What it was made from.
    pub(crate) fn signed_in(&self) -> SignedIn {
        self.signed_in.clone()
    }

    /// The digest of the browser's cookie or the launcher's key.
    pub(crate) fn key(&self) -> [u8; 32] {
        self.key
    }

    /// Whether `login` still allows the sign-in made with it.
    pub(crate) fn fits(&self, login: &Login) -> bool {
        login.allowed && !login.is_provisional() && digest(&login.password_hash) == self.password
    }

    /// What each form of the page carries back.
    pub(crate) fn csrf(&self) -> String {
        hex::encode(self.csrf)
    }

    /// Whether `typed` is [`Session::csrf`].
    pub(crate) fn asked_by(&self, typed: &str) -> bool {
        let mut sent = [0u8; 32];
        hex::decode_to_slice(typed, &mut sent).is_ok() && constant_time_eq(&sent, &self.csrf)
    }
}

impl WebSessions {
    /// Signs `login` in from `signed_in`; returns the key that names it.
    pub(crate) fn start(
        &self,
        login: &Login,
        signed_in: SignedIn,
        now: Instant,
    ) -> Result<Zeroizing<String>, RandomError> {
        let mut csrf = [0u8; 32];
        fill_random(&mut csrf)?;
        let token = new_token()?;
        let session = Held {
            account: login.account,
            csrf,
            password: digest(&login.password_hash),
            signed_in,
            created: now,
            seen: now,
        };
        let mut held = lock(&self.0);
        held.retain(|_, session| session.live(now));
        while held.values().filter(|s| s.account == login.account).count() >= MOST_OF_ONE {
            end_oldest(&mut held, |session| session.account == login.account);
        }
        while held.len() >= MOST {
            end_oldest(&mut held, |_| true);
        }
        held.insert(digest(&token), session);
        Ok(token)
    }

    /// The live sign-in `request`'s cookie names, seen `now`.
    pub(crate) fn of(&self, request: &Request, now: Instant) -> Option<Session> {
        self.named(cookie(request, COOKIE)?, now)
    }

    /// The live sign-in that `token` names, seen `now`.
    pub(crate) fn named(&self, token: &str, now: Instant) -> Option<Session> {
        let key = digest(token);
        let mut held = lock(&self.0);
        let session = held.get_mut(&key)?;
        if !session.live(now) {
            held.remove(&key);
            return None;
        }
        session.seen = now;
        Some(Session {
            key,
            account: session.account,
            csrf: session.csrf,
            password: session.password,
            signed_in: session.signed_in.clone(),
            age: now.duration_since(session.created),
        })
    }

    /// Ends `session`.
    pub(crate) fn end(&self, session: &Session) {
        lock(&self.0).remove(&session.key);
    }

    /// Ends every sign-in of `session`'s account but it.
    pub(crate) fn end_others(&self, session: &Session) {
        lock(&self.0).retain(|key, held| held.account != session.account || *key == session.key);
    }

    /// The live sign-ins of `account` at `now`, the last used first.
    pub(crate) fn list(&self, account: AccountId, now: Instant) -> Vec<Listed> {
        let held = lock(&self.0);
        let theirs = held
            .iter()
            .filter(|(_, held)| held.account == account && held.live(now));
        let mut listed: Vec<Listed> = theirs
            .map(|(key, held)| Listed {
                key: *key,
                id: short_id(key),
                signed_in: held.signed_in.clone(),
                age: now.duration_since(held.created),
                idle: now.duration_since(held.seen),
            })
            .collect();
        listed.sort_by_key(|listed| listed.idle);
        listed
    }

    /// Ends the sign-in `id` of `account` ([`Listed`]); whether it was the launcher's, `None` when there is none.
    pub(crate) fn end_one(&self, account: AccountId, id: &str) -> Option<bool> {
        let mut held = lock(&self.0);
        let named = held
            .iter()
            .find(|(key, held)| held.account == account && short_id(key) == id);
        let key = *named?.0;
        held.remove(&key).map(|held| held.signed_in.launcher)
    }

    /// Ends every sign-in of `account`.
    pub(crate) fn end_account(&self, account: AccountId) {
        lock(&self.0).retain(|_, held| held.account != account);
    }
}

/// The `Set-Cookie` that gives a browser the sign-in `token` names.
pub(crate) fn sign_in_cookie(token: &str) -> String {
    set_cookie(COOKIE, token)
}

/// The `Set-Cookie` that takes the cookie back.
pub(crate) fn no_cookie() -> String {
    unset_cookie(COOKIE)
}

/// A cookie's random value.
pub(crate) fn new_token() -> Result<Zeroizing<String>, RandomError> {
    let mut token = Zeroizing::new([0u8; 32]);
    fill_random(token.as_mut())?;
    Ok(Zeroizing::new(hex::encode(token.as_ref())))
}

/// The `Set-Cookie` that gives the browser cookie `name`.
pub(super) fn set_cookie(name: &str, value: &str) -> String {
    format!("{name}={value}; Path=/; Secure; HttpOnly; SameSite=Strict")
}

/// The `Set-Cookie` that takes cookie `name` back.
pub(super) fn unset_cookie(name: &str) -> String {
    format!("{}; Max-Age=0", set_cookie(name, ""))
}

/// The value of cookie `name` that `request` carries.
pub(super) fn cookie<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    let mut pairs = request.header("cookie")?.split(';');
    pairs.find_map(|pair| pair.trim().strip_prefix(name)?.strip_prefix('='))
}

fn end_oldest(held: &mut HashMap<[u8; 32], Held>, of: impl Fn(&Held) -> bool) {
    let oldest = held
        .iter()
        .filter(|(_, session)| of(session))
        .min_by_key(|(_, session)| session.seen)
        .map(|(key, _)| *key);
    if let Some(key) = oldest {
        held.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use libretrv_admin::http::Method;
    use time::OffsetDateTime;

    use super::*;

    fn login(account: i64) -> Login {
        Login {
            account: AccountId(account),
            login_name: "Zq".into(),
            password_hash: "hash".into(),
            approved: true,
            failures: 0,
            locked_until: None,
            allowed: true,
            wire_id: 1,
            created_at: OffsetDateTime::UNIX_EPOCH,
            provisional_until: None,
        }
    }

    fn from() -> SignedIn {
        SignedIn {
            launcher: false,
            name: "Zq".into(),
            address: "192.0.2.1".into(),
            device_since: OffsetDateTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn a_sign_in_ends_by_its_id_for_its_account_alone() {
        let sessions = WebSessions::default();
        let now = Instant::now();
        let browser = with(&sessions.start(&login(1), from(), now).unwrap());
        sessions.start(&login(1), from(), now).unwrap();
        let mine = sessions.of(&browser, now).unwrap().key();
        let listed = sessions.list(AccountId(1), now);
        assert_eq!(listed.len(), 2);
        assert!(sessions.list(AccountId(2), now).is_empty());
        let id = listed.iter().find(|l| l.key == mine).unwrap().id.clone();
        assert_eq!(sessions.end_one(AccountId(2), &id), None);
        assert_eq!(sessions.end_one(AccountId(1), &id), Some(false));
        assert_eq!(sessions.end_one(AccountId(1), &id), None);
        assert!(sessions.of(&browser, now).is_none());
        assert_eq!(sessions.list(AccountId(1), now).len(), 1);
    }

    /// The request a browser makes whose cookie is `token`.
    fn with(token: &str) -> Request {
        Request {
            method: Method::Get,
            head_only: false,
            path: "/".into(),
            query: None,
            headers: vec![("cookie".into(), format!("other=1; {COOKIE}={token}"))],
            body: Vec::new(),
        }
    }

    #[test]
    fn sign_ins_end_idle_old_and_past_the_cap() {
        let sessions = WebSessions::default();
        let start = Instant::now();
        let browser = with(&sessions.start(&login(1), from(), start).unwrap());
        assert!(sessions.of(&browser, start + IDLE / 2).is_some());
        assert!(sessions.of(&browser, start + IDLE).is_some(), "seen since");
        assert!(sessions.of(&browser, start + IDLE * 3).is_none());

        let browser = with(&sessions.start(&login(1), from(), start).unwrap());
        let mut now = start;
        while now + IDLE / 2 < start + LONGEST {
            now += IDLE / 2;
            assert!(sessions.of(&browser, now).is_some());
        }
        assert!(sessions.of(&browser, start + LONGEST).is_none());

        // One account's ninth sign-in ends its first, never another account's.
        let other = with(&sessions.start(&login(2), from(), start).unwrap());
        let mut browsers = Vec::new();
        for at in 0..=MOST_OF_ONE {
            let now = start + Duration::from_secs(at as u64 + 1);
            browsers.push(with(&sessions.start(&login(1), from(), now).unwrap()));
        }
        let now = start + Duration::from_secs(60);
        assert!(sessions.of(&browsers[0], now).is_none());
        assert!(sessions.of(&browsers[1], now).is_some());
        assert!(sessions.of(&other, now).is_some());
    }

    #[test]
    fn a_sign_in_fits_its_password_and_its_forms() {
        let sessions = WebSessions::default();
        let now = Instant::now();
        let session = sessions
            .of(&with(&sessions.start(&login(1), from(), now).unwrap()), now)
            .unwrap();
        assert!(session.fits(&login(1)));
        let changed = Login {
            password_hash: "another".into(),
            ..login(1)
        };
        assert!(!session.fits(&changed));
        let denied = Login {
            allowed: false,
            ..login(1)
        };
        assert!(!session.fits(&denied));
        assert!(session.asked_by(&session.csrf()));
        assert!(!session.asked_by(""));
        assert!(!session.asked_by(&"0".repeat(64)));
    }
}
