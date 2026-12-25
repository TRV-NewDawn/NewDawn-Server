//! The browsers that a player lets skip its 2FA code for a while (`browser_trusts`).

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;
use time::{Duration, OffsetDateTime};

use crate::auth::{Auth, Login, login_of};
use crate::error::Result;
use crate::events::{self, EventKind};
use crate::ts::Ts;
use crate::{AccountId, Actor, audit};

/// How long a browser is trusted; its use does not make it longer.
pub const TRUSTED_FOR: Duration = Duration::days(30);

/// Most browsers trusted of one account; past it the oldest trust ends.
const MOST: i64 = 8;

/// A browser that skips the code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trust {
    /// The first 8 hex digits of its token's digest.
    pub id: String,
    pub device: String,
    pub created_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
    pub used_at: Option<OffsetDateTime>,
}

/// Ends every trust of `account`.
pub(crate) fn end_trusts(conn: &Connection, account: AccountId) -> Result<()> {
    conn.execute(
        "DELETE FROM browser_trusts WHERE account_id = ?1",
        [account],
    )?;
    Ok(())
}

impl Auth<'_> {
    /// Lets the browser called `device`, whose cookie has the digest `token`, skip the code of `login` from `now`, in
    /// place of the trust `before`; false when the password or 2FA changed since `login` was read.
    pub fn trust_browser(
        &mut self,
        login: &Login,
        token: &[u8; 32],
        before: Option<&[u8; 32]>,
        device: &str,
        now: OffsetDateTime,
    ) -> Result<bool> {
        let account = login.account;
        let tx = self.store.conn.transaction()?;
        let same = login_of(&tx, account)?.is_some_and(|l| l.password_hash == login.password_hash);
        let asked = tx
            .query_row(
                "SELECT 1 FROM two_factor WHERE account_id = ?1",
                [account],
                |_| Ok(()),
            )
            .optional()?;
        if !same || asked.is_none() {
            return Ok(false);
        }
        tx.execute(
            "DELETE FROM browser_trusts WHERE expires_at <= ?1 OR (account_id = ?2 AND token_hash = ?3)",
            params![Ts(now), account, before.map(|before| &before[..])],
        )?;
        tx.execute(
            "DELETE FROM browser_trusts WHERE account_id = ?1 AND token_hash NOT IN (
                 SELECT token_hash FROM browser_trusts WHERE account_id = ?1
                 ORDER BY created_at DESC LIMIT ?2)",
            params![account, MOST - 1],
        )?;
        tx.execute(
            "INSERT INTO browser_trusts (token_hash, account_id, device, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                &token[..],
                account,
                device,
                Ts(now),
                Ts(now.saturating_add(TRUSTED_FOR))
            ],
        )?;
        let note = "a browser skips the code for 30 days";
        let target = account.audit_target();
        audit::note(&tx, Actor::server(), "auth.trust", &target, note)?;
        let details = json!({ "now": "trusted", "device": device });
        events::record(&tx, EventKind::TwoFactorChanged, Some(account), &details)?;
        tx.commit()?;
        Ok(true)
    }

    /// Whether the browser whose cookie has the digest `token` skips the code of `account` at `now`; notes its use.
    pub fn is_trusted(
        &mut self,
        account: AccountId,
        token: &[u8; 32],
        now: OffsetDateTime,
    ) -> Result<bool> {
        let used = self.store.conn.execute(
            "UPDATE browser_trusts SET used_at = ?3
             WHERE token_hash = ?1 AND account_id = ?2 AND expires_at > ?3",
            params![&token[..], account, Ts(now)],
        )?;
        Ok(used > 0)
    }

    /// The browsers that skip the code of `account` at `now`, the last trusted first.
    pub fn trusts_of(&self, account: AccountId, now: OffsetDateTime) -> Result<Vec<Trust>> {
        let mut read = self.store.conn.prepare_cached(
            "SELECT token_hash, device, created_at, expires_at, used_at FROM browser_trusts
             WHERE account_id = ?1 AND expires_at > ?2 ORDER BY created_at DESC",
        )?;
        let trusts = read.query_map(params![account, Ts(now)], |row| {
            Ok(Trust {
                id: hex::encode(&row.get::<_, [u8; 32]>(0)?[..4]),
                device: row.get(1)?,
                created_at: row.get::<_, Ts>(2)?.0,
                expires_at: row.get::<_, Ts>(3)?.0,
                used_at: row.get::<_, Option<Ts>>(4)?.map(|at| at.0),
            })
        })?;
        Ok(trusts.collect::<rusqlite::Result<_>>()?)
    }

    /// Ends the trust `id` ([`Trust::id`]) of `account`; whether it had it.
    pub fn end_trust_of(&mut self, account: AccountId, id: &str) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        let ended = tx.execute(
            "DELETE FROM browser_trusts WHERE account_id = ?1
                 AND lower(hex(substr(token_hash, 1, 4))) = ?2",
            params![account, id],
        )? > 0;
        if ended {
            let note = "a browser is asked for the code again";
            let target = account.audit_target();
            audit::note(&tx, Actor::server(), "auth.trust", &target, note)?;
            let details = json!({ "now": "untrusted" });
            events::record(&tx, EventKind::TwoFactorChanged, Some(account), &details)?;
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

    fn sign_up(store: &mut Store, name: &str) -> Login {
        let sign_up = SignUp {
            player_name: Some(name),
            login_name: name,
            password_hash: "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaGhhc2hoYXNoaGFzaA",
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
        let account = made.account();
        auth.set_two_factor(Actor::server(), account, None, &[])
            .unwrap();
        auth.login_of(account).unwrap().unwrap()
    }

    #[test]
    fn a_trust_is_one_accounts_and_ends_on_its_day() {
        let mut store = Store::open_in_memory().unwrap();
        let (one, two) = (sign_up(&mut store, "ZqOne"), sign_up(&mut store, "ZqTwo"));
        let now = crate::ts::now();
        let mut auth = store.auth();
        assert!(
            auth.trust_browser(&one, &[1; 32], None, "Firefox", now)
                .unwrap()
        );
        assert!(auth.is_trusted(one.account, &[1; 32], now).unwrap());
        assert!(!auth.is_trusted(two.account, &[1; 32], now).unwrap());
        let late = now + TRUSTED_FOR;
        assert!(
            auth.is_trusted(one.account, &[1; 32], late - Duration::SECOND)
                .unwrap()
        );
        assert!(!auth.is_trusted(one.account, &[1; 32], late).unwrap());

        // The same browser again has one trust, and an account no more than the most.
        assert!(
            auth.trust_browser(&one, &[2; 32], Some(&[1; 32]), "Firefox", now)
                .unwrap()
        );
        assert_eq!(auth.trusts_of(one.account, now).unwrap().len(), 1);
        for n in 3..20 {
            let at = now + Duration::seconds(n.into());
            assert!(
                auth.trust_browser(&one, &[n; 32], None, "Firefox", at)
                    .unwrap()
            );
        }
        let trusts = auth.trusts_of(one.account, now).unwrap();
        assert_eq!(trusts.len(), 8);
        assert!(!auth.end_trust_of(two.account, &trusts[0].id).unwrap());
        assert!(auth.end_trust_of(one.account, &trusts[0].id).unwrap());
        assert!(!auth.is_trusted(one.account, &[19; 32], now).unwrap());
    }

    #[test]
    fn what_changes_the_sign_in_ends_the_trusts() {
        let mut store = Store::open_in_memory().unwrap();
        let login = sign_up(&mut store, "ZqOne");
        let (account, now) = (login.account, crate::ts::now());
        let mut stale = login.clone();
        stale.password_hash = "zq-before".to_owned();
        let trust = |store: &mut Store, login: &Login| {
            let mut auth = store.auth();
            let _ = auth.end_trust_of(account, "01010101");
            auth.trust_browser(login, &[1; 32], None, "Firefox", now)
                .unwrap()
        };
        let trusted = |store: &mut Store| store.auth().is_trusted(account, &[1; 32], now).unwrap();
        assert!(!trust(&mut store, &stale));

        assert!(trust(&mut store, &login));
        store.auth().sign_out_everywhere(account).unwrap();
        assert!(!trusted(&mut store));
        assert!(trust(&mut store, &login));
        store
            .auth()
            .end_two_factor(Actor::server(), account)
            .unwrap();
        assert!(!trusted(&mut store));
        assert!(!trust(&mut store, &login), "there is no code to skip");
    }
}
