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

/// A sign-in, as [`Auth::signed_in_from`] noted it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    /// When its device was first seen ([`Auth::by_device`]).
    pub since: OffsetDateTime,
    /// When it is a new one that its player should hear of.
    pub new: Option<NewDevice>,
}

/// What a link undoes. The one rule: a change is undone when the device that made it was first seen no earlier than the
/// first sign-in in doubt, however long ago it made it; a device from before that sign-in is the player's.
struct Doubt {
    since: OffsetDateTime,
    /// The last address that a device from before the doubt, or an admin, gave the account.
    email: String,
}

impl Doubt {
    fn covers(&self, from: Option<OffsetDateTime>) -> bool {
        from.is_some_and(|from| from >= self.since)
    }
}

fn doubt_from_row(row: &Row<'_>) -> rusqlite::Result<Doubt> {
    Ok(Doubt {
        since: row.get::<_, Ts>("since")?.0,
        email: row.get("email")?,
    })
}

/// The address of `account` and when the device was first seen that set it.
fn address_of(
    conn: &Connection,
    account: AccountId,
) -> Result<Option<(String, Option<OffsetDateTime>)>> {
    let sql = "SELECT email, set_from FROM account_emails WHERE account_id = ?1";
    let read = |row: &Row<'_>| Ok((row.get(0)?, row.get::<_, Option<Ts>>(1)?.map(|at| at.0)));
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
    let login = login_of(conn, account)?;
    let login = login.filter(|login| login.allowed && !login.is_provisional());
    Ok(login.map(|login| (login, doubt)))
}

/// Has the links of `account` follow it to `email`, set by the device first seen at `from`: when that is one from
/// before their doubt, or none, whoever reads the address before has no more say.
pub(crate) fn moved(
    conn: &Connection,
    account: AccountId,
    email: &str,
    from: Option<OffsetDateTime>,
) -> Result<()> {
    let from = from.map(Ts);
    conn.execute(
        "UPDATE account_emails SET set_from = ?2 WHERE account_id = ?1",
        params![account, from],
    )?;
    conn.execute(
        "UPDATE device_links SET email = ?2, token_hash = NULL
         WHERE account_id = ?1 AND email <> ?2 COLLATE NOCASE AND (?3 IS NULL OR since > ?3)",
        params![account, email, from],
    )?;
    Ok(())
}

/// Keeps a link for a new device of `account`; returns it with the address its mail goes to.
fn begin_link(
    conn: &Connection,
    account: AccountId,
    now: OffsetDateTime,
) -> Result<Option<(i64, String)>> {
    let Some((mut email, from)) = address_of(conn, account)? else {
        return Ok(None);
    };
    // A doubt goes on with the next new device, so that any of its mails undoes all of it, and the mails keep going to
    // the address from before.
    let before = conn
        .query_row(
            "SELECT * FROM device_links WHERE account_id = ?1 AND since > ?2 ORDER BY since, id LIMIT 1",
            params![account, Ts(now.saturating_sub(DISOWN_FOR))],
            doubt_from_row,
        )
        .optional()?;
    let mut since = now;
    if let Some(doubt) = before {
        since = doubt.since;
        if doubt.covers(from) {
            email = doubt.email;
        }
    }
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
    let changed = address_of(conn, account)?.is_some_and(|(email, from)| {
        doubt.covers(from) && !email.eq_ignore_ascii_case(&doubt.email)
    });
    if changed {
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
    let sql = "SELECT set_from, codes_from FROM two_factor WHERE account_id = ?1";
    let read = |row: &Row<'_>| {
        Ok((
            row.get::<_, Option<Ts>>(0)?.map(|at| at.0),
            row.get::<_, Option<Ts>>(1)?.map(|at| at.0),
        ))
    };
    let Some((set_from, codes_from)) = conn.query_row(sql, [account], read).optional()? else {
        return Ok(());
    };
    let now = if doubt.covers(set_from) {
        conn.execute("DELETE FROM two_factor WHERE account_id = ?1", [account])?;
        note("account.two_factor_off", "a sign-in disowned")?;
        "off"
    } else if doubt.covers(codes_from) {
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
    /// Has the changes that follow made by the player's device first seen at `since` ([`Seen::since`]).
    #[must_use]
    pub fn by_device(mut self, since: OffsetDateTime) -> Self {
        self.from = Some(since);
        self
    }

    /// Notes a sign-in of `account` at `now` from the device that `marks` name, called `device`. A new device, which
    /// is an event, is one of which no mark was known while the account had devices before.
    pub fn signed_in_from(
        &mut self,
        account: AccountId,
        marks: &[Mark],
        device: &str,
        now: OffsetDateTime,
    ) -> Result<Seen> {
        if marks.is_empty() {
            return Ok(Seen {
                since: now,
                new: None,
            });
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
        let since = known.unwrap_or(now);
        Ok(Seen { since, new })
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
            new.unwrap().new.is_some()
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
        assert!(back.unwrap().new.is_some());
        let known = store
            .auth()
            .signed_in_from(one, &[cookie], "Firefox", day(3));
        assert!(known.unwrap().new.is_none());
        let history = store.events().of(one, 9).unwrap();
        let new = history.iter().filter(|e| e.kind == EventKind::NewDevice);
        assert_eq!(new.count(), 2);
    }

    const MINE: &str = "mine@example.org";
    const THIEFS: &str = "thief@example.org";
    const NEXT: &str = "next@example.org";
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
        assert_eq!(first.unwrap().new, None);
        (store, one)
    }

    /// A sign-in from the new device `mark`; returns its link's id and where its mail goes.
    fn strange(store: &mut Store, one: AccountId, mark: Mark) -> (i64, String) {
        let new = store.auth().signed_in_from(one, &[mark], "x", ts::now());
        new.unwrap().new.unwrap().mail.unwrap()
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

    /// The account as `mark`, seen before, changes it.
    fn by(store: &mut Store, one: AccountId, mark: Mark) -> Auth<'_> {
        let seen = store.auth().signed_in_from(one, &[mark], "x", ts::now());
        let seen = seen.unwrap();
        assert_eq!(seen.new, None);
        store.auth().by_device(seen.since)
    }

    fn change_email(store: &mut Store, one: AccountId, mark: Mark, email: &str) {
        let set = by(store, one, mark).set_email(Actor::server(), one, email);
        set.unwrap();
    }

    fn set_app(store: &mut Store, one: AccountId, mark: Mark, codes: u8) {
        let secret = zeroize::Zeroizing::new([5; crate::two_factor::SECRET_BYTES]);
        let mut auth = by(store, one, mark);
        let app = Some((&secret, 1));
        auth.set_two_factor(Actor::server(), one, app, &[[codes; 32]])
            .unwrap();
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
    fn disowning_undoes_what_the_thief_changed_whenever_it_did() {
        // The player at home in between changes nothing: the thief may have waited for it.
        for (before_the_mail, player_there) in [(true, false), (false, false), (false, true)] {
            let (mut store, one) = at_home();
            let (id, to) = strange(&mut store, one, STRANGE);
            if before_the_mail {
                change_email(&mut store, one, STRANGE, THIEFS);
            }
            assert!(arm(&mut store, id, &to));
            if player_there {
                by(&mut store, one, HOME);
            }
            if !before_the_mail {
                change_email(&mut store, one, STRANGE, THIEFS);
            }
            set_app(&mut store, one, STRANGE, 1);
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
            set_app(&mut store, one, HOME, 1);
            let (id, to) = strange(&mut store, one, STRANGE);
            if codes_again {
                let made = by(&mut store, one, STRANGE).set_recovery_codes(
                    Actor::server(),
                    one,
                    &[[2; 32]],
                );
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
        change_email(&mut store, one, STRANGE, THIEFS);
        let taken = store.auth().set_email(Actor::server(), two, MINE);
        taken.unwrap();
        assert_eq!(disown(&mut store), Some(one));
        assert_eq!(email(&mut store, one), None);
        assert_eq!(email(&mut store, two).as_deref(), Some(MINE));
        let emails = told(&mut store, one, EventKind::EmailChanged);
        assert_eq!(emails[0], json!({ "how": "removed" }));
        let reset = store.auth().reset_of(&RESET, ts::now());
        assert!(reset.unwrap().is_some());
    }

    #[test]
    fn an_old_link_undoes_nothing_that_a_known_device_changed() {
        let (mut store, one) = at_home();
        let (id, to) = strange(&mut store, one, STRANGE);
        assert!(arm(&mut store, id, &to));
        set_app(&mut store, one, HOME, 1);
        assert_eq!(disown(&mut store), Some(one));
        assert!(store.auth().two_factor(one).unwrap().is_some());

        // With another address since, whoever reads the old one has no say at all.
        for by_admin in [false, true] {
            let (mut store, one) = at_home();
            let (id, to) = strange(&mut store, one, STRANGE);
            assert!(arm(&mut store, id, &to));
            if by_admin {
                let set = store.auth().set_email(Actor::server(), one, NEXT);
                set.unwrap();
            } else {
                change_email(&mut store, one, HOME, NEXT);
            }
            assert_eq!(disown(&mut store), None);
            assert!(!arm(&mut store, id, &to));

            // The thief, still there, takes that one over: the next mail puts it back, not the first.
            change_email(&mut store, one, STRANGE, THIEFS);
            assert_eq!(disown(&mut store), None);
            let (id, to) = strange(&mut store, one, STRANGER);
            assert_eq!(to, NEXT);
            assert!(arm(&mut store, id, &to));
            assert_eq!(disown(&mut store), Some(one));
            assert_eq!(email(&mut store, one).as_deref(), Some(NEXT));
        }
    }

    #[test]
    fn a_thief_with_two_devices_gets_no_link_and_loses_both() {
        let (mut store, one) = at_home();
        strange(&mut store, one, STRANGE);
        change_email(&mut store, one, STRANGE, THIEFS);
        set_app(&mut store, one, STRANGE, 1);
        by(&mut store, one, HOME);
        let (id, to) = strange(&mut store, one, STRANGER);
        assert_eq!(to, MINE, "not to the thief's address");
        assert!(arm(&mut store, id, &to));
        assert_eq!(disown(&mut store), Some(one));
        assert_eq!(email(&mut store, one).as_deref(), Some(MINE));
        assert!(store.auth().two_factor(one).unwrap().is_none());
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
