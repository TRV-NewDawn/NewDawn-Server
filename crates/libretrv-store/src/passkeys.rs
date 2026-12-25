//! The passkeys that sign an account in on the website (`passkeys`), without its password and 2FA code.

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;
use time::OffsetDateTime;

use crate::auth::{Auth, Login, login_of};
use crate::error::Result;
use crate::events::{self, EventKind};
use crate::ts::Ts;
use crate::{AccountId, Actor, audit};

/// Most passkeys of one account.
pub const PASSKEYS_MAX: u32 = 10;

/// The longest name of a passkey, in characters.
pub const PASSKEY_NAME_MAX: usize = 40;

/// A passkey, as its player's list has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasskeyRow {
    pub id: i64,
    pub credential_id: Vec<u8>,
    pub name: String,
    pub created_at: OffsetDateTime,
    pub used_at: Option<OffsetDateTime>,
}

/// A passkey to add.
#[derive(Clone, Debug)]
pub struct NewPasskey {
    pub credential_id: Vec<u8>,
    /// Its public key and state, as text.
    pub credential: String,
    pub name: String,
}

/// What came of [`Auth::add_passkey`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasskeyAdded {
    Added,
    /// An account has it already.
    Known,
    /// The account has [`PASSKEYS_MAX`].
    Full,
    /// The password changed since the player began.
    Changed,
}

fn changed(conn: &Connection, account: AccountId, now: &str, name: &str) -> Result<()> {
    let target = account.audit_target();
    let note = format!("a passkey {now}");
    audit::note(conn, Actor::server(), "auth.passkey", &target, &note)?;
    let details = json!({ "now": now, "name": name });
    events::record(conn, EventKind::PasskeyChanged, Some(account), &details)
}

/// Ends every passkey of `account`: its password was set by a way back in, so whoever had it may have added one.
pub(crate) fn end_passkeys(conn: &Connection, account: AccountId) -> Result<()> {
    let ended = conn.execute("DELETE FROM passkeys WHERE account_id = ?1", [account])?;
    if ended > 0 {
        changed(conn, account, "ended", "")?;
    }
    Ok(())
}

impl Auth<'_> {
    /// The name `account` goes by in its passkeys: `fresh`, random, when it had none.
    pub fn passkey_handle(&mut self, account: AccountId, fresh: &[u8; 16]) -> Result<[u8; 16]> {
        let conn = &self.store.conn;
        conn.execute(
            "INSERT INTO passkey_handles (account_id, handle) VALUES (?1, ?2)
             ON CONFLICT (account_id) DO NOTHING",
            params![account, &fresh[..]],
        )?;
        let sql = "SELECT handle FROM passkey_handles WHERE account_id = ?1";
        Ok(conn.query_row(sql, [account], |row| row.get(0))?)
    }

    /// The passkeys of `account`, the oldest first.
    pub fn passkeys_of(&self, account: AccountId) -> Result<Vec<PasskeyRow>> {
        let mut read = self.store.conn.prepare_cached(
            "SELECT id, credential_id, name, created_at, used_at FROM passkeys
             WHERE account_id = ?1 ORDER BY id",
        )?;
        let rows = read.query_map([account], |row| {
            Ok(PasskeyRow {
                id: row.get(0)?,
                credential_id: row.get(1)?,
                name: row.get(2)?,
                created_at: row.get::<_, Ts>(3)?.0,
                used_at: row.get::<_, Option<Ts>>(4)?.map(|at| at.0),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Adds `new` to the account of `login`, as read when its player typed the password. Audited as `auth.passkey`.
    pub fn add_passkey(
        &mut self,
        login: &Login,
        new: &NewPasskey,
        now: OffsetDateTime,
    ) -> Result<PasskeyAdded> {
        let account = login.account;
        let tx = self.store.conn.transaction()?;
        let same = login_of(&tx, account)?.is_some_and(|l| l.password_hash == login.password_hash);
        if !same {
            return Ok(PasskeyAdded::Changed);
        }
        let sql = "SELECT count(*) FROM passkeys WHERE account_id = ?1";
        let held: u32 = tx.query_row(sql, [account], |row| row.get(0))?;
        if held >= PASSKEYS_MAX {
            return Ok(PasskeyAdded::Full);
        }
        let added = tx.execute(
            "INSERT INTO passkeys (account_id, credential_id, credential, name, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (credential_id) DO NOTHING",
            params![
                account,
                new.credential_id,
                new.credential,
                new.name,
                Ts(now)
            ],
        )?;
        if added == 0 {
            return Ok(PasskeyAdded::Known);
        }
        changed(&tx, account, "added", &new.name)?;
        tx.commit()?;
        Ok(PasskeyAdded::Added)
    }

    /// The login and the credential of the passkey `credential_id` of the account that goes by `handle`.
    pub fn passkey_with(
        &self,
        handle: &[u8; 16],
        credential_id: &[u8],
    ) -> Result<Option<(Login, String)>> {
        let conn = &self.store.conn;
        let found = conn
            .query_row(
                "SELECT p.account_id, p.credential FROM passkeys p
                 JOIN passkey_handles h ON h.account_id = p.account_id
                 WHERE p.credential_id = ?1 AND h.handle = ?2",
                params![credential_id, &handle[..]],
                |row| Ok((row.get::<_, AccountId>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        let Some((account, credential)) = found else {
            return Ok(None);
        };
        Ok(login_of(conn, account)?.map(|login| (login, credential)))
    }

    /// Notes at `now` that the passkey `credential_id` of `account` signed in and is `credential` since; whether it is
    /// there still.
    pub fn passkey_used(
        &mut self,
        account: AccountId,
        credential_id: &[u8],
        credential: &str,
        now: OffsetDateTime,
    ) -> Result<bool> {
        let used = self.store.conn.execute(
            "UPDATE passkeys SET credential = ?3, used_at = ?4
             WHERE credential_id = ?1 AND account_id = ?2",
            params![credential_id, account, credential, Ts(now)],
        )?;
        Ok(used > 0)
    }

    /// Removes the passkey `id` of `account`; whether it had it. Audited as `auth.passkey`.
    pub fn remove_passkey(&mut self, account: AccountId, id: i64) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        let name: Option<String> = tx
            .query_row(
                "DELETE FROM passkeys WHERE account_id = ?1 AND id = ?2 RETURNING name",
                params![account, id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(name) = &name {
            changed(&tx, account, "removed", name)?;
        }
        tx.commit()?;
        Ok(name.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use crate::auth::{Admission, SignUp};

    const HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaGhhc2hoYXNoaGFzaA";

    fn sign_up(store: &mut Store, name: &str) -> Login {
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
        let mut auth = store.auth();
        let made = auth.sign_up(Actor::server(), &sign_up).unwrap();
        auth.login_of(made.account()).unwrap().unwrap()
    }

    fn new(id: u8) -> NewPasskey {
        NewPasskey {
            credential_id: vec![id; 16],
            credential: "zq".to_owned(),
            name: format!("Key {id}"),
        }
    }

    #[test]
    fn a_passkey_is_one_accounts() {
        let mut store = Store::open_in_memory().unwrap();
        let (one, two) = (sign_up(&mut store, "ZqOne"), sign_up(&mut store, "ZqTwo"));
        let now = crate::ts::now();
        let mut auth = store.auth();
        let handle = auth.passkey_handle(one.account, &[1; 16]).unwrap();
        assert_eq!(auth.passkey_handle(one.account, &[9; 16]).unwrap(), handle);
        let other = auth.passkey_handle(two.account, &[2; 16]).unwrap();
        let add = |auth: &mut Auth<'_>, login, id| auth.add_passkey(login, &new(id), now).unwrap();
        assert_eq!(add(&mut auth, &one, 1), PasskeyAdded::Added);
        assert_eq!(add(&mut auth, &two, 1), PasskeyAdded::Known);
        let (login, _) = auth.passkey_with(&handle, &[1; 16]).unwrap().unwrap();
        assert_eq!(login.account, one.account);
        assert!(auth.passkey_with(&other, &[1; 16]).unwrap().is_none());
        assert!(auth.passkey_with(&handle, &[2; 16]).unwrap().is_none());

        let id = auth.passkeys_of(one.account).unwrap()[0].id;
        assert!(!auth.remove_passkey(two.account, id).unwrap());
        assert!(auth.remove_passkey(one.account, id).unwrap());
        assert!(!auth.passkey_used(one.account, &[1; 16], "zq", now).unwrap());

        for id in 10..20 {
            assert_eq!(add(&mut auth, &one, id), PasskeyAdded::Added);
        }
        assert_eq!(add(&mut auth, &one, 20), PasskeyAdded::Full);
        let mut stale = two.clone();
        stale.password_hash = "zq-before".to_owned();
        assert_eq!(add(&mut auth, &stale, 21), PasskeyAdded::Changed);
    }

    #[test]
    fn a_reset_ends_the_passkeys_and_a_new_password_does_not() {
        let mut store = Store::open_in_memory().unwrap();
        let login = sign_up(&mut store, "ZqOne");
        let (account, now) = (login.account, crate::ts::now());
        let mut auth = store.auth();
        auth.add_passkey(&login, &new(1), now).unwrap();
        auth.set_password(Actor::server(), account, HASH).unwrap();
        auth.sign_out_everywhere(account).unwrap();
        assert_eq!(auth.passkeys_of(account).unwrap().len(), 1);
        let code = crate::auth::NewCode {
            kind: crate::auth::CodeKind::Setup,
            code: [7; 32],
            account: Some(account),
            uses: 1,
            expires_at: None,
            note: None,
            inviter: None,
            claim: None,
        };
        auth.create_code(Actor::server(), &code).unwrap();
        let reset = SignUp {
            player_name: None,
            login_name: "ZqOne",
            password_hash: HASH,
            code: Some([7; 32]),
            email: None,
            admission: Admission {
                open: false,
                invites: false,
                approval: false,
            },
        };
        auth.sign_up(Actor::server(), &reset).unwrap();
        assert!(auth.passkeys_of(account).unwrap().is_empty());
    }
}
