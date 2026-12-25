//! The devices an account signed in from (`known_devices`), the links that say a sign-in was not its player's
//! (`device_links`), and how one device alone is signed out.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::json;
use time::{Duration, OffsetDateTime};

use crate::audit::{self, Actor};
use crate::auth::{Auth, AuthRefusal, Login, login_of, write_email, write_password};
use crate::error::{Result, StoreError};
use crate::events::{self, EventKind, PasswordHow};
use crate::ts::{self, Ts};
use crate::{AccountId, accounts};

/// How long a device is known from its last sign-in.
pub const KNOWN_FOR: Duration = Duration::days(400);

/// Most marks known of one account; past it the one seen longest ago goes.
const KNOWN_MOST: i64 = 60;

/// What a device is known again by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// The digest of a browser's cookie.
    Cookie([u8; 32]),
    /// The digest of the account and an address.
    Address([u8; 32]),
}

impl Mark {
    fn parts(self) -> ([u8; 32], bool) {
        match self {
            Self::Cookie(mark) => (mark, false),
            Self::Address(mark) => (mark, true),
        }
    }
}

/// A sign-in the launcher keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptSignIn {
    /// The first 8 hex digits of its token's digest, as [`crate::auth::TicketRow::short_id`].
    pub id: String,
    pub created_at: OffsetDateTime,
    pub used_at: OffsetDateTime,
}

/// How long the link of a mail about a new device works, and how long a sign-in stays in doubt.
pub const DISOWN_FOR: Duration = Duration::days(7);

/// A sign-in from a device not seen before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewDevice {
    /// What the mail about it needs ([`Auth::arm_device_link`]) and the address it goes to; `None` when the account
    /// has no address.
    pub mail: Option<(i64, String)>,
}

/// What a link undoes. The one rule: a change is undone when it came after the first sign-in still in doubt and
/// before a device known from before that sign-in was used again, as from there on the player had the account.
struct Doubt {
    since: OffsetDateTime,
    settled_at: Option<OffsetDateTime>,
    /// The account's address before the doubt.
    email: String,
}

impl Doubt {
    fn covers(&self, at: OffsetDateTime) -> bool {
        at > self.since && self.settled_at.is_none_or(|settled| at < settled)
    }

    /// Whether `now_has`, an address and since when, is the one from before or came in the doubt. Any other the
    /// player chose itself, and whoever reads the old one has no more say.
    fn holds_for(&self, now_has: Option<&(String, OffsetDateTime)>) -> bool {
        now_has
            .is_some_and(|(email, at)| email.eq_ignore_ascii_case(&self.email) || self.covers(*at))
    }
}

fn doubt_from_row(row: &Row<'_>) -> rusqlite::Result<Doubt> {
    Ok(Doubt {
        since: row.get::<_, Ts>("since")?.0,
        settled_at: row.get::<_, Option<Ts>>("settled_at")?.map(|at| at.0),
        email: row.get("email")?,
    })
}

/// The address of `account` and since when it has it.
fn address_of(conn: &Connection, account: AccountId) -> Result<Option<(String, OffsetDateTime)>> {
    let sql = "SELECT email, proven_at FROM account_emails WHERE account_id = ?1";
    let read = |row: &Row<'_>| Ok((row.get(0)?, row.get::<_, Ts>(1)?.0));
    Ok(conn.query_row(sql, [account], read).optional()?)
}

/// The login and the doubt of the link that `which` finds with `key`, while it works.
fn link_of(
    conn: &Connection,
    which: &str,
    key: impl rusqlite::ToSql,
    now: OffsetDateTime,
) -> Result<Option<(Login, Doubt)>> {
    let sql = format!("SELECT * FROM device_links WHERE {which} = ?1 AND expires_at > ?2");
    let found = conn
        .query_row(&sql, params![key, Ts(now)], |row| {
            Ok((row.get::<_, AccountId>("account_id")?, doubt_from_row(row)?))
        })
        .optional()?;
    let Some((account, doubt)) = found else {
        return Ok(None);
    };
    if !doubt.holds_for(address_of(conn, account)?.as_ref()) {
        return Ok(None);
    }
    let login = login_of(conn, account)?;
    let login = login.filter(|login| login.allowed && !login.is_provisional());
    Ok(login.map(|login| (login, doubt)))
}

/// Ends the doubts of `account` at `now` when who acts was there since `known`, before all of them.
fn settle(
    conn: &Connection,
    account: AccountId,
    known: OffsetDateTime,
    now: OffsetDateTime,
) -> Result<()> {
    conn.execute(
        "UPDATE device_links SET settled_at = ?3 WHERE account_id = ?1 AND settled_at IS NULL
             AND ?2 < (SELECT min(since) FROM device_links WHERE account_id = ?1 AND expires_at > ?3)",
        params![account, Ts(known), Ts(now)],
    )?;
    Ok(())
}

/// Keeps a link for a new device of `account`; returns it with the address its mail goes to.
fn begin_link(
    conn: &Connection,
    account: AccountId,
    now: OffsetDateTime,
) -> Result<Option<(i64, String)>> {
    let Some(address) = address_of(conn, account)? else {
        return Ok(None);
    };
    let mut read = conn.prepare_cached(
        "SELECT * FROM device_links WHERE account_id = ?1 AND since > ?2 ORDER BY since, id",
    )?;
    let after = Ts(now.saturating_sub(DISOWN_FOR));
    let doubts = read.query_map(params![account, after], doubt_from_row)?;
    let doubts: Vec<Doubt> = doubts.collect::<rusqlite::Result<_>>()?;
    // A doubt goes on with the next new device, so that any of its mails undoes all of it, and the mails keep going to
    // the address from before while the one since is in doubt.
    let goes_on = doubts.into_iter().find(|doubt| {
        let other = !address.0.eq_ignore_ascii_case(&doubt.email);
        doubt.settled_at.is_none() || (other && doubt.covers(address.1))
    });
    let (since, email) = goes_on.map_or((now, address.0), |doubt| (doubt.since, doubt.email));
    conn.execute(
        "INSERT INTO device_links (account_id, since, email, expires_at) VALUES (?1, ?2, ?3, ?4)",
        params![
            account,
            Ts(since),
            email,
            Ts(now.saturating_add(DISOWN_FOR))
        ],
    )?;
    Ok(Some((conn.last_insert_rowid(), email)))
}

/// Puts back what changed of `account` in `doubt`: its address, its second step and its recovery codes.
fn undo(conn: &Connection, account: AccountId, doubt: &Doubt) -> Result<()> {
    let target = account.audit_target();
    let note = |action, note: &str| audit::note(conn, Actor::server(), action, &target, note);
    let changed = address_of(conn, account)?
        .filter(|(email, at)| !email.eq_ignore_ascii_case(&doubt.email) && doubt.covers(*at));
    if changed.is_some() {
        let how = match write_email(conn, account, &doubt.email, ts::now()) {
            Ok(()) => "back",
            // Another account proved it meanwhile. The one since goes all the same: it can ask for a new password.
            Err(StoreError::Auth(AuthRefusal::EmailTaken)) => {
                conn.execute(
                    "DELETE FROM account_emails WHERE account_id = ?1",
                    [account],
                )?;
                "removed"
            }
            Err(error) => return Err(error),
        };
        note("auth.email", &format!("{how}: a sign-in disowned"))?;
        let details = json!({ "how": how });
        events::record(conn, EventKind::EmailChanged, Some(account), &details)?;
    }
    let sql = "SELECT set_at, codes_at FROM two_factor WHERE account_id = ?1";
    let read = |row: &Row<'_>| {
        let codes = row.get::<_, Option<Ts>>(1)?;
        Ok((row.get::<_, Ts>(0)?.0, codes.map(|at| at.0)))
    };
    let Some((set_at, codes_at)) = conn.query_row(sql, [account], read).optional()? else {
        return Ok(());
    };
    let now = if doubt.covers(set_at) {
        conn.execute("DELETE FROM two_factor WHERE account_id = ?1", [account])?;
        note("account.two_factor_off", "a sign-in disowned")?;
        "off"
    } else if codes_at.is_some_and(|at| doubt.covers(at)) {
        note("auth.recovery_codes", "ended: a sign-in disowned")?;
        "no-codes"
    } else {
        return Ok(());
    };
    conn.execute(
        "DELETE FROM recovery_codes WHERE account_id = ?1",
        [account],
    )?;
    let details = json!({ "now": now });
    events::record(conn, EventKind::TwoFactorChanged, Some(account), &details)
}

/// Notes that one device of `account` was signed out by its player, `what` being its kind.
fn signed_out(conn: &Connection, account: AccountId, what: &str) -> Result<()> {
    let note = format!("one signed out by its player on the account page: {what}");
    audit::note(
        conn,
        Actor::server(),
        "auth.revoke",
        &account.audit_target(),
        &note,
    )?;
    let details = json!({ "device": what });
    events::record(conn, EventKind::SignedOut, Some(account), &details)
}

impl Auth<'_> {
    /// Notes a sign-in of `account` at `now` from the device that `marks` name, called `device`. A new device, which
    /// is an event, is one of which no mark was known while the account had devices before.
    pub fn signed_in_from(
        &mut self,
        account: AccountId,
        marks: &[Mark],
        device: &str,
        now: OffsetDateTime,
    ) -> Result<Option<NewDevice>> {
        if marks.is_empty() {
            return Ok(None);
        }
        let tx = self.store.conn.transaction()?;
        accounts::ensure_exists(&tx, account)?;
        let mut known: Option<OffsetDateTime> = None;
        for mark in marks {
            let (mark, by_address) = mark.parts();
            let seen = tx
                .query_row(
                    "UPDATE known_devices SET last_seen = ?3 WHERE account_id = ?1 AND mark = ?2
                     RETURNING first_seen",
                    params![account, mark, Ts(now)],
                    |row| row.get::<_, Ts>(0),
                )
                .optional()?;
            if let Some(Ts(first)) = seen {
                known = Some(known.map_or(first, |known| known.min(first)));
            } else {
                tx.execute(
                    "INSERT INTO known_devices (account_id, mark, by_address, first_seen, last_seen)
                     VALUES (?1, ?2, ?3, ?4, ?4)",
                    params![account, mark, by_address, Ts(now)],
                )?;
            }
        }
        if let Some(known) = known {
            settle(&tx, account, known, now)?;
        }
        tx.execute(
            "DELETE FROM known_devices WHERE account_id = ?1 AND mark NOT IN (
                 SELECT mark FROM known_devices WHERE account_id = ?1
                 ORDER BY last_seen DESC, first_seen DESC LIMIT ?2)",
            params![account, KNOWN_MOST],
        )?;
        let first = tx.execute(
            "UPDATE accounts SET devices_since = ?2 WHERE id = ?1 AND devices_since IS NULL",
            params![account, Ts(now)],
        )? > 0;
        let mut new = None;
        if known.is_none() && !first {
            let details = json!({ "device": device });
            events::record(&tx, EventKind::NewDevice, Some(account), &details)?;
            let mail = begin_link(&tx, account, now)?;
            new = Some(NewDevice { mail });
        }
        tx.commit()?;
        Ok(new)
    }

    /// Notes that who signed in at `signed_in` and is still there changes `account` at `now`: when that was before a
    /// sign-in in doubt, no link undoes what comes from here on.
    pub fn acts_from(
        &mut self,
        account: AccountId,
        signed_in: OffsetDateTime,
        now: OffsetDateTime,
    ) -> Result<()> {
        settle(&self.store.conn, account, signed_in, now)
    }

    /// Forgets the devices last seen before `addresses`, when known by their address, or [`KNOWN_FOR`] before `now`,
    /// and the links past their time; returns how many devices. Not audited.
    pub fn forget_devices(
        &mut self,
        addresses: OffsetDateTime,
        now: OffsetDateTime,
    ) -> Result<usize> {
        let conn = &self.store.conn;
        conn.execute("DELETE FROM device_links WHERE expires_at <= ?1", [Ts(now)])?;
        Ok(conn.execute(
            "DELETE FROM known_devices WHERE (by_address = 1 AND last_seen < ?1) OR last_seen < ?2",
            params![Ts(addresses), Ts(now.saturating_sub(KNOWN_FOR))],
        )?)
    }

    /// Gives the link `id` ([`NewDevice::mail`]) the key of digest `link` as its mail goes out to `to` at `now`;
    /// false when it no longer works.
    pub fn arm_device_link(
        &mut self,
        id: i64,
        to: &str,
        link: &[u8; 32],
        now: OffsetDateTime,
    ) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        let found = link_of(&tx, "id", id, now)?;
        if found.is_none_or(|(_, doubt)| doubt.email != to) {
            return Ok(false);
        }
        tx.execute(
            "UPDATE device_links SET token_hash = ?2, expires_at = ?3 WHERE id = ?1",
            params![id, &link[..], Ts(now.saturating_add(DISOWN_FOR))],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// The login that the mail with `link` is about at `now`; none for a denied one.
    pub fn device_link_of(&self, link: &[u8; 32], now: OffsetDateTime) -> Result<Option<Login>> {
        let found = link_of(&self.store.conn, "token_hash", &link[..], now)?;
        Ok(found.map(|(login, _)| login))
    }

    /// The player of the account whose mail had `link` says that the sign-in was not its own: all that is signed in
    /// ends, its address and second step are as they were ([`Doubt`]), the password becomes `dead_hash`, which nobody
    /// knows, no device is known any more, and the link `reset` sets another password until `until`. `None` when the
    /// link does not work.
    pub fn disown(
        &mut self,
        link: &[u8; 32],
        dead_hash: &str,
        reset: &[u8; 32],
        now: OffsetDateTime,
        until: OffsetDateTime,
    ) -> Result<Option<AccountId>> {
        let tx = self.store.conn.transaction()?;
        let Some((login, doubt)) = link_of(&tx, "token_hash", &link[..], now)? else {
            return Ok(None);
        };
        let account = login.account;
        events::record(&tx, EventKind::Disowned, Some(account), &json!({}))?;
        undo(&tx, account, &doubt)?;
        write_password(
            &tx,
            Actor::server(),
            account,
            dead_hash,
            PasswordHow::Disowned,
        )?;
        for table in ["device_links", "known_devices"] {
            let sql = format!("DELETE FROM {table} WHERE account_id = ?1");
            tx.execute(&sql, [account])?;
        }
        let sql = "UPDATE accounts SET devices_since = NULL WHERE id = ?1";
        tx.execute(sql, [account])?;
        tx.execute(
            "INSERT INTO password_resets (token_hash, account_id, expires_at) VALUES (?1, ?2, ?3)",
            params![&reset[..], account, Ts(until)],
        )?;
        tx.commit()?;
        Ok(Some(account))
    }

    /// The sign-ins `account`'s launchers keep at `now`, the last used first.
    pub fn kept_of(&self, account: AccountId, now: OffsetDateTime) -> Result<Vec<KeptSignIn>> {
        let mut read = self.store.conn.prepare_cached(
            "SELECT token_hash, created_at, used_at FROM kept_sign_ins
             WHERE account_id = ?1 AND used_at > ?2 ORDER BY used_at DESC",
        )?;
        let since = Ts(now.saturating_sub(crate::auth::KEPT_FOR));
        let kept = read.query_map(params![account, since], |row| {
            Ok(KeptSignIn {
                id: hex::encode(&row.get::<_, [u8; 32]>(0)?[..4]),
                created_at: row.get::<_, Ts>(1)?.0,
                used_at: row.get::<_, Ts>(2)?.0,
            })
        })?;
        Ok(kept.collect::<rusqlite::Result<_>>()?)
    }

    /// Ends the kept sign-in `id` of `account`; whether it had it. Audited as `auth.revoke`.
    pub fn end_kept_of(&mut self, account: AccountId, id: &str) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        let ended = tx.execute(
            "DELETE FROM kept_sign_ins WHERE account_id = ?1
                 AND lower(hex(substr(token_hash, 1, 4))) = ?2",
            params![account, id],
        )? > 0;
        if ended {
            signed_out(&tx, account, "launcher")?;
        }
        tx.commit()?;
        Ok(ended)
    }

    /// Revokes the live ticket `id` ([`crate::auth::TicketRow::short_id`]) of `account`; the digest of its token.
    /// Audited as `auth.revoke`.
    pub fn end_ticket_of(&mut self, account: AccountId, id: &str) -> Result<Option<[u8; 32]>> {
        let tx = self.store.conn.transaction()?;
        let ended = tx
            .query_row(
                "UPDATE auth_tickets SET revoked_at = ?3
                 WHERE account_id = ?1 AND lower(hex(substr(token_hash, 1, 4))) = ?2
                     AND revoked_at IS NULL AND expires_at > ?3
                 RETURNING token_hash",
                params![account, id, Ts(ts::now())],
                |row| row.get(0),
            )
            .optional()?;
        if ended.is_some() {
            signed_out(&tx, account, "game")?;
        }
        tx.commit()?;
        Ok(ended)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use crate::auth::{Admission, SignUp};

    const HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaGhhc2hoYXNoaGFzaA";
    const DEAD: &str = "$argon2id$v=19$m=19456,t=2,p=1$ZGVhZGRlYWQ$ZGVhZGRlYWRkZWFkZGVhZA";

    fn sign_up(store: &mut Store, name: &str) -> AccountId {
        let sign_up = SignUp {
            player_name: Some(name),
            login_name: name,
            password_hash: HASH,
            code: None,
            email: None,
            admission: Admission {
                open: true,
                invites: true,
                approval: false,
            },
        };
        let made = store.auth().sign_up(Actor::server(), &sign_up).unwrap();
        made.account()
    }

    #[test]
    fn a_device_is_new_once_and_the_first_is_no_news() {
        let mut store = Store::open_in_memory().unwrap();
        let (one, two) = (sign_up(&mut store, "ZqOne"), sign_up(&mut store, "ZqTwo"));
        let now = ts::now();
        let day = |days| now + Duration::days(days);
        let (cookie, home) = (Mark::Cookie([1; 32]), Mark::Address([2; 32]));
        let away = Mark::Address([3; 32]);
        let mut auth = store.auth();
        let mut from = |account, marks: &[Mark], at| {
            let new = auth.signed_in_from(account, marks, "Firefox", at);
            new.unwrap().is_some()
        };
        assert!(!from(one, &[], now), "nothing to tell it by");
        assert!(!from(one, &[cookie, home], now), "the first");
        assert!(!from(one, &[home], now));
        assert!(!from(one, &[cookie, away], day(1)), "the browser moved");
        assert!(!from(one, &[away], day(1)));
        assert!(from(one, &[Mark::Address([4; 32])], day(2)));
        assert!(!from(two, &[cookie], now), "its own first");
        assert!(from(two, &[home], now), "another account's address");

        // Addresses go after their days; the account's next device is news all the same.
        assert_eq!(store.auth().forget_devices(day(3), day(3)).unwrap(), 4);
        let back = store.auth().signed_in_from(one, &[home], "Firefox", day(3));
        assert!(back.unwrap().is_some());
        let known = store
            .auth()
            .signed_in_from(one, &[cookie], "Firefox", day(3));
        assert!(known.unwrap().is_none());
        let history = store.events().of(one, 9).unwrap();
        let new = history.iter().filter(|e| e.kind == EventKind::NewDevice);
        assert_eq!(new.count(), 2);
    }

    const MINE: &str = "mine@example.org";
    const THIEFS: &str = "thief@example.org";
    const HOME: Mark = Mark::Cookie([1; 32]);
    const STRANGE: Mark = Mark::Cookie([2; 32]);
    const STRANGER: Mark = Mark::Cookie([3; 32]);
    const LINK: [u8; 32] = [7; 32];
    const RESET: [u8; 32] = [8; 32];

    /// "ZqOne" with an address, known at home since yesterday.
    fn at_home() -> (Store, AccountId) {
        let mut store = Store::open_in_memory().unwrap();
        let one = sign_up(&mut store, "ZqOne");
        let mut auth = store.auth();
        auth.set_email(Actor::server(), one, MINE).unwrap();
        let yesterday = ts::now() - Duration::days(1);
        let first = auth.signed_in_from(one, &[HOME], "x", yesterday);
        assert_eq!(first.unwrap(), None);
        store
            .conn
            .execute("UPDATE account_emails SET proven_at = ?1", [Ts(yesterday)])
            .unwrap();
        (store, one)
    }

    /// A sign-in from the new device `mark`; returns its link's id and where its mail goes.
    fn strange(store: &mut Store, one: AccountId, mark: Mark) -> (i64, String) {
        let new = store.auth().signed_in_from(one, &[mark], "x", ts::now());
        new.unwrap().unwrap().mail.unwrap()
    }

    fn arm(store: &mut Store, id: i64, to: &str) -> bool {
        let armed = store.auth().arm_device_link(id, to, &LINK, ts::now());
        armed.unwrap()
    }

    fn disown(store: &mut Store) -> Option<AccountId> {
        let now = ts::now();
        let until = now + Duration::minutes(30);
        let done = store.auth().disown(&LINK, DEAD, &RESET, now, until);
        done.unwrap()
    }

    fn change_email(store: &mut Store, one: AccountId, email: &str) {
        let set = store.auth().set_email(Actor::server(), one, email);
        set.unwrap();
    }

    fn set_app(store: &mut Store, one: AccountId, codes: u8) {
        let secret = zeroize::Zeroizing::new([5; crate::two_factor::SECRET_BYTES]);
        let set =
            store
                .auth()
                .set_two_factor(Actor::server(), one, Some((&secret, 1)), &[[codes; 32]]);
        set.unwrap();
    }

    fn email(store: &mut Store, one: AccountId) -> Option<String> {
        store.auth().email(one).unwrap()
    }

    /// The details of the events of `kind` of `one`, the newest first.
    fn told(store: &mut Store, one: AccountId, kind: EventKind) -> Vec<serde_json::Value> {
        let events = store.events().of(one, 99).unwrap().into_iter();
        let of = events.filter(|event| event.kind == kind);
        of.map(|event| event.details).collect()
    }

    #[test]
    fn a_disowned_sign_in_ends_all_and_needs_a_new_password() {
        let (mut store, one) = at_home();
        let (id, to) = strange(&mut store, one, STRANGE);
        assert_eq!(to, MINE);
        assert!(!arm(&mut store, id, THIEFS));
        assert!(arm(&mut store, id, MINE));
        let now = ts::now();
        let until = now + Duration::days(8);
        let mut auth = store.auth();
        // Whoever has the password cannot end the link with it.
        auth.set_password(Actor::server(), one, HASH).unwrap();
        auth.sign_out_everywhere(one).unwrap();
        auth.keep_sign_in(one, &[8; 32], now).unwrap();
        auth.issue_ticket(one, &[9; 32], None, now, until, None, false)
            .unwrap();
        assert!(auth.device_link_of(&LINK, until).unwrap().is_none());
        let unknown = auth.disown(&[3; 32], DEAD, &RESET, now, until);
        assert_eq!(unknown.unwrap(), None);
        assert_eq!(disown(&mut store), Some(one));
        assert_eq!(disown(&mut store), None, "once");
        let mut auth = store.auth();
        assert_eq!(auth.login_of(one).unwrap().unwrap().password_hash, DEAD);
        assert!(auth.live_tickets(Some(one), now).unwrap().is_empty());
        assert!(auth.kept_of(one, now).unwrap().is_empty());
        let set = auth.reset_by_link(Actor::server(), &RESET, HASH, now);
        assert_eq!(set.unwrap(), Some(one));
        assert_eq!(email(&mut store, one).as_deref(), Some(MINE));
        assert!(told(&mut store, one, EventKind::TwoFactorChanged).is_empty());
    }

    #[test]
    fn disowning_undoes_what_the_thief_changed_before_and_after_the_mail() {
        for before_the_mail in [true, false] {
            let (mut store, one) = at_home();
            let (id, to) = strange(&mut store, one, STRANGE);
            if before_the_mail {
                change_email(&mut store, one, THIEFS);
            }
            assert!(arm(&mut store, id, &to));
            if !before_the_mail {
                change_email(&mut store, one, THIEFS);
            }
            set_app(&mut store, one, 1);
            assert_eq!(disown(&mut store), Some(one));
            assert_eq!(email(&mut store, one).as_deref(), Some(MINE));
            assert!(store.auth().two_factor(one).unwrap().is_none());
            let codes = store.auth().spend_recovery_code(one, &[1; 32]);
            assert!(!codes.unwrap());
            let emails = told(&mut store, one, EventKind::EmailChanged);
            assert_eq!(emails[0], json!({ "how": "back" }));
            let steps = told(&mut store, one, EventKind::TwoFactorChanged);
            assert_eq!(steps[0], json!({ "now": "off" }));
        }
    }

    #[test]
    fn a_second_step_from_before_stays_without_codes_made_since() {
        for codes_again in [false, true] {
            let (mut store, one) = at_home();
            set_app(&mut store, one, 1);
            let (id, to) = strange(&mut store, one, STRANGE);
            if codes_again {
                let made = store
                    .auth()
                    .set_recovery_codes(Actor::server(), one, &[[2; 32]]);
                made.unwrap();
            }
            assert!(arm(&mut store, id, &to));
            assert_eq!(disown(&mut store), Some(one));
            let kept = store.auth().two_factor(one).unwrap().unwrap();
            assert_eq!(kept.recovery, u32::from(!codes_again));
        }
    }

    #[test]
    fn an_address_that_another_account_took_is_not_taken_back() {
        let (mut store, one) = at_home();
        let two = sign_up(&mut store, "ZqTwo");
        let (id, to) = strange(&mut store, one, STRANGE);
        assert!(arm(&mut store, id, &to));
        change_email(&mut store, one, THIEFS);
        change_email(&mut store, two, MINE);
        assert_eq!(disown(&mut store), Some(one));
        assert_eq!(email(&mut store, one), None);
        assert_eq!(email(&mut store, two).as_deref(), Some(MINE));
        let emails = told(&mut store, one, EventKind::EmailChanged);
        assert_eq!(emails[0], json!({ "how": "removed" }));
        let reset = store.auth().reset_of(&RESET, ts::now());
        assert!(reset.unwrap().is_some());
    }

    #[test]
    fn an_old_link_undoes_nothing_that_came_after_a_known_device() {
        // Known by a sign-in since, or by one from before that is still there.
        for signs_in in [true, false] {
            let (mut store, one) = at_home();
            let (id, to) = strange(&mut store, one, STRANGE);
            assert!(arm(&mut store, id, &to));
            let now = ts::now();
            let mut auth = store.auth();
            if signs_in {
                let home = auth.signed_in_from(one, &[HOME], "x", now);
                assert_eq!(home.unwrap(), None);
            } else {
                auth.acts_from(one, now - Duration::hours(1), now).unwrap();
            }
            set_app(&mut store, one, 1);
            assert_eq!(disown(&mut store), Some(one));
            assert!(store.auth().two_factor(one).unwrap().is_some());

            // With another address since, the old one has no say at all.
            let (mut store, one) = at_home();
            let (id, to) = strange(&mut store, one, STRANGE);
            assert!(arm(&mut store, id, &to));
            let home = store.auth().signed_in_from(one, &[HOME], "x", ts::now());
            assert_eq!(home.unwrap(), None);
            change_email(&mut store, one, "next@example.org");
            assert_eq!(disown(&mut store), None);
            assert!(!arm(&mut store, id, &to));
        }
    }

    #[test]
    fn a_thief_settles_nothing_and_never_gets_a_link() {
        let (mut store, one) = at_home();
        strange(&mut store, one, STRANGE);
        change_email(&mut store, one, THIEFS);
        // Back on its first device, on a second one, and as who it was all along.
        let mut auth = store.auth();
        let again = auth.signed_in_from(one, &[STRANGE], "x", ts::now());
        assert_eq!(again.unwrap(), None);
        auth.acts_from(one, ts::now(), ts::now()).unwrap();
        let (_, to) = strange(&mut store, one, STRANGER);
        assert_eq!(to, MINE, "not to the thief's address");

        // The player is there but did not see the address: the next mail still goes to its own.
        let home = store.auth().signed_in_from(one, &[HOME], "x", ts::now());
        assert_eq!(home.unwrap(), None);
        let (id, to) = strange(&mut store, one, Mark::Cookie([4; 32]));
        assert_eq!(to, MINE);
        assert!(arm(&mut store, id, &to));
        assert_eq!(disown(&mut store), Some(one));
        assert_eq!(email(&mut store, one).as_deref(), Some(MINE));
    }

    #[test]
    fn one_device_ends_alone_and_only_for_its_account() {
        let mut store = Store::open_in_memory().unwrap();
        let (one, two) = (sign_up(&mut store, "ZqOne"), sign_up(&mut store, "ZqTwo"));
        let now = ts::now();
        let until = now + Duration::days(1);
        let mut auth = store.auth();
        for n in [0xa1, 0xb2] {
            auth.keep_sign_in(one, &[n; 32], now).unwrap();
            auth.issue_ticket(one, &[n; 32], None, now, until, None, false)
                .unwrap();
        }
        let id = "a1a1a1a1";
        assert!(!auth.end_kept_of(two, id).unwrap());
        assert_eq!(auth.end_ticket_of(two, id).unwrap(), None);
        assert!(auth.end_kept_of(one, id).unwrap());
        assert!(!auth.end_kept_of(one, id).unwrap(), "once");
        assert_eq!(auth.end_ticket_of(one, id).unwrap(), Some([0xa1; 32]));
        assert_eq!(auth.end_ticket_of(one, id).unwrap(), None, "once");
        let kept = auth.kept_of(one, now).unwrap();
        assert_eq!((kept.len(), kept[0].id.as_str()), (1, "b2b2b2b2"));
        let live = auth.live_tickets(Some(one), now).unwrap();
        assert_eq!((live.len(), live[0].token_hash), (1, [0xb2; 32]));
        let history = store.events().of(one, 9).unwrap();
        let out = history.iter().filter(|e| e.kind == EventKind::SignedOut);
        assert_eq!(out.count(), 2);
    }
}
