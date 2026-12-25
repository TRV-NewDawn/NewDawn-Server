//! The devices an account signed in from (`known_devices`), the links that say a sign-in was not its player's
//! (`device_links`), and how one device alone is signed out.

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;
use time::{Duration, OffsetDateTime};

use crate::audit::{self, Actor};
use crate::auth::{Auth, Login, login_of, write_password};
use crate::error::Result;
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

fn link_of(conn: &Connection, link: &[u8; 32], now: OffsetDateTime) -> Result<Option<Login>> {
    let sql = "SELECT account_id FROM device_links WHERE token_hash = ?1 AND expires_at > ?2";
    let account = conn
        .query_row(sql, params![&link[..], Ts(now)], |row| row.get(0))
        .optional()?;
    let login = account.map_or(Ok(None), |account| login_of(conn, account))?;
    Ok(login.filter(|login| login.allowed && !login.is_provisional()))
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
    /// Notes a sign-in of `account` at `now` from the device that `marks` name, called `device`. Whether the device
    /// is new, which is an event: none of its marks was known, and the account had devices before.
    pub fn signed_in_from(
        &mut self,
        account: AccountId,
        marks: &[Mark],
        device: &str,
        now: OffsetDateTime,
    ) -> Result<bool> {
        if marks.is_empty() {
            return Ok(false);
        }
        let tx = self.store.conn.transaction()?;
        accounts::ensure_exists(&tx, account)?;
        let mut known = false;
        for mark in marks {
            let (mark, by_address) = mark.parts();
            let seen = tx.execute(
                "UPDATE known_devices SET last_seen = ?3 WHERE account_id = ?1 AND mark = ?2",
                params![account, mark, Ts(now)],
            )?;
            known |= seen > 0;
            if seen == 0 {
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
        let new = !known && !first;
        if new {
            let details = json!({ "device": device });
            events::record(&tx, EventKind::NewDevice, Some(account), &details)?;
        }
        tx.commit()?;
        Ok(new)
    }

    /// Forgets the devices last seen before `addresses`, when known by their address, or [`KNOWN_FOR`] before `now`;
    /// returns how many. Not audited.
    pub fn forget_devices(
        &mut self,
        addresses: OffsetDateTime,
        now: OffsetDateTime,
    ) -> Result<usize> {
        Ok(self.store.conn.execute(
            "DELETE FROM known_devices WHERE (by_address = 1 AND last_seen < ?1) OR last_seen < ?2",
            params![Ts(addresses), Ts(now.saturating_sub(KNOWN_FOR))],
        )?)
    }

    /// Keeps `link`, of a mail about a new device of `account`, until `until`; links past their time at `now` go.
    pub fn start_device_link(
        &mut self,
        account: AccountId,
        link: &[u8; 32],
        now: OffsetDateTime,
        until: OffsetDateTime,
    ) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        tx.execute("DELETE FROM device_links WHERE expires_at <= ?1", [Ts(now)])?;
        tx.execute(
            "INSERT INTO device_links (token_hash, account_id, expires_at) VALUES (?1, ?2, ?3)",
            params![&link[..], account, Ts(until)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The login that the mail with `link` is about at `now`; none for a denied one.
    pub fn device_link_of(&self, link: &[u8; 32], now: OffsetDateTime) -> Result<Option<Login>> {
        link_of(&self.store.conn, link, now)
    }

    /// The player of the account whose mail had `link` says that the sign-in was not its own: all that is signed in
    /// ends, the password becomes `dead_hash`, which nobody knows, no device is known any more, and the link `reset`
    /// sets another password until `until`. `None` when the link does not work.
    pub fn disown(
        &mut self,
        link: &[u8; 32],
        dead_hash: &str,
        reset: &[u8; 32],
        now: OffsetDateTime,
        until: OffsetDateTime,
    ) -> Result<Option<AccountId>> {
        let tx = self.store.conn.transaction()?;
        let Some(login) = link_of(&tx, link, now)? else {
            return Ok(None);
        };
        let account = login.account;
        events::record(&tx, EventKind::Disowned, Some(account), &json!({}))?;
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
            auth.signed_in_from(account, marks, "Firefox", at).unwrap()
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
        assert!(back.unwrap());
        let known = store
            .auth()
            .signed_in_from(one, &[cookie], "Firefox", day(3));
        assert!(!known.unwrap());
        let history = store.events().of(one, 9).unwrap();
        let new = history.iter().filter(|e| e.kind == EventKind::NewDevice);
        assert_eq!(new.count(), 2);
    }

    #[test]
    fn a_disowned_sign_in_ends_all_and_needs_a_new_password() {
        let mut store = Store::open_in_memory().unwrap();
        let one = sign_up(&mut store, "ZqOne");
        let now = ts::now();
        let until = now + Duration::days(7);
        let mut auth = store.auth();
        for link in [1, 2] {
            auth.start_device_link(one, &[link; 32], now, until)
                .unwrap();
        }
        // Whoever has the password cannot end the link with it.
        auth.set_password(Actor::server(), one, HASH).unwrap();
        auth.sign_out_everywhere(one).unwrap();
        auth.keep_sign_in(one, &[8; 32], now).unwrap();
        auth.issue_ticket(one, &[9; 32], None, now, until, None, false)
            .unwrap();
        assert!(auth.device_link_of(&[1; 32], until).unwrap().is_none());
        assert_eq!(
            auth.disown(&[3; 32], DEAD, &[7; 32], now, until).unwrap(),
            None
        );
        let done = auth.disown(&[1; 32], DEAD, &[7; 32], now, until).unwrap();
        assert_eq!(done, Some(one));
        assert_eq!(auth.login_of(one).unwrap().unwrap().password_hash, DEAD);
        assert!(auth.live_tickets(Some(one), now).unwrap().is_empty());
        assert!(auth.kept_of(one, now).unwrap().is_empty());
        for spent in [1, 2] {
            assert!(auth.device_link_of(&[spent; 32], now).unwrap().is_none());
        }
        let set = auth.reset_by_link(Actor::server(), &[7; 32], HASH, now);
        assert_eq!(set.unwrap(), Some(one));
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
