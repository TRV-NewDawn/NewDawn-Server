//! An account's second step after its password (`two_factor`, `recovery_codes`).

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;
use zeroize::Zeroizing;

use crate::auth::{Auth, revoke_all};
use crate::events::{self, EventKind};
use crate::ts::{self, Ts};
use crate::{AccountId, Actor, Result, accounts, audit};

/// The bytes of an authenticator app's secret.
pub const SECRET_BYTES: usize = 20;

/// An authenticator app's secret.
pub type AppSecret = Zeroizing<[u8; SECRET_BYTES]>;

/// An account's second step.
#[derive(Clone)]
pub struct TwoFactor {
    /// The app's secret; `None` for codes mailed to the account's address.
    pub secret: Option<AppSecret>,
    /// Recovery codes not used yet.
    pub recovery: u32,
}

impl std::fmt::Debug for TwoFactor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TwoFactor")
            .field("app", &self.secret.is_some())
            .field("recovery", &self.recovery)
            .finish()
    }
}

fn replace_codes(conn: &Connection, account: AccountId, codes: &[[u8; 32]]) -> Result<()> {
    conn.execute(
        "DELETE FROM recovery_codes WHERE account_id = ?1",
        [account],
    )?;
    let mut insert =
        conn.prepare("INSERT INTO recovery_codes (account_id, hash) VALUES (?1, ?2)")?;
    for code in codes {
        insert.execute(params![account, &code[..]])?;
    }
    Ok(())
}

impl Auth<'_> {
    /// The second step of `account`, if it set one.
    pub fn two_factor(&self, account: AccountId) -> Result<Option<TwoFactor>> {
        let sql = "SELECT secret, (SELECT count(*) FROM recovery_codes r WHERE r.account_id = ?1)
                   FROM two_factor WHERE account_id = ?1";
        let read = |row: &rusqlite::Row<'_>| {
            Ok(TwoFactor {
                secret: row
                    .get::<_, Option<[u8; SECRET_BYTES]>>(0)?
                    .map(Zeroizing::new),
                recovery: row.get(1)?,
            })
        };
        let conn = &self.store.conn;
        Ok(conn.query_row(sql, [account], read).optional()?)
    }

    /// Accounts with a second step.
    pub fn two_factor_count(&self) -> Result<u32> {
        let sql = "SELECT count(*) FROM two_factor";
        Ok(self.store.conn.query_row(sql, [], |row| row.get(0))?)
    }

    /// Gives `account` a second step, in place of one before, with the digests of its recovery
    /// codes; what signed in without it ends. `step` is the time step of the app code that proved
    /// `secret`. Audited as `auth.two_factor_set`.
    pub fn set_two_factor(
        &mut self,
        actor: Actor,
        account: AccountId,
        secret: Option<(&AppSecret, i64)>,
        codes: &[[u8; 32]],
    ) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        accounts::ensure_exists(&tx, account)?;
        let (key, step) = secret.map_or((None, 0), |(secret, step)| (Some(&secret[..]), step));
        tx.execute(
            "INSERT INTO two_factor (account_id, secret, last_step, set_at, set_from, codes_from)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5) ON CONFLICT (account_id)
             DO UPDATE SET secret = ?2, last_step = ?3, set_at = ?4, set_from = ?5,
                 codes_from = ?5",
            params![account, key, step, Ts(ts::now()), self.from.map(Ts)],
        )?;
        replace_codes(&tx, account, codes)?;
        revoke_all(&tx, account, ts::now())?;
        let note = if secret.is_some() { "app" } else { "email" };
        let target = account.audit_target();
        audit::note(&tx, actor, "auth.two_factor_set", &target, note)?;
        let details = json!({ "now": note });
        events::record(&tx, EventKind::TwoFactorChanged, Some(account), &details)?;
        tx.commit()?;
        Ok(())
    }

    /// Takes `account`'s second step away; whether it had one. Audited as `account.two_factor_off`.
    pub fn end_two_factor(&mut self, actor: Actor, account: AccountId) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        accounts::ensure_exists(&tx, account)?;
        replace_codes(&tx, account, &[])?;
        crate::trusts::end_trusts(&tx, account)?;
        let had = tx.execute("DELETE FROM two_factor WHERE account_id = ?1", [account])? > 0;
        if had {
            let target = account.audit_target();
            audit::note(&tx, actor, "account.two_factor_off", &target, "")?;
            let details = json!({ "now": "off" });
            events::record(&tx, EventKind::TwoFactorChanged, Some(account), &details)?;
        }
        tx.commit()?;
        Ok(had)
    }

    /// Replaces `account`'s recovery codes. Audited as `auth.recovery_codes`.
    pub fn set_recovery_codes(
        &mut self,
        actor: Actor,
        account: AccountId,
        codes: &[[u8; 32]],
    ) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        replace_codes(&tx, account, codes)?;
        let sql = "UPDATE two_factor SET codes_from = ?2 WHERE account_id = ?1";
        tx.execute(sql, params![account, self.from.map(Ts)])?;
        let target = account.audit_target();
        audit::note(&tx, actor, "auth.recovery_codes", &target, "")?;
        let details = json!({ "now": "codes" });
        events::record(&tx, EventKind::TwoFactorChanged, Some(account), &details)?;
        tx.commit()?;
        Ok(())
    }

    /// Spends the app code of time step `step`; false when it or a later one was spent before.
    pub fn spend_step(&mut self, account: AccountId, step: i64) -> Result<bool> {
        let sql = "UPDATE two_factor SET last_step = ?2 WHERE account_id = ?1 AND last_step < ?2";
        Ok(self.store.conn.execute(sql, params![account, step])? > 0)
    }

    /// Spends the recovery code of digest `code`; false when `account` has no such one.
    pub fn spend_recovery_code(&mut self, account: AccountId, code: &[u8; 32]) -> Result<bool> {
        let sql = "DELETE FROM recovery_codes WHERE account_id = ?1 AND hash = ?2";
        let conn = &self.store.conn;
        Ok(conn.execute(sql, params![account, &code[..]])? > 0)
    }

    /// The player of the ticket of digest `ticket` typed its code: its later logins ask for none.
    pub fn ticket_proven(&mut self, ticket: &[u8; 32]) -> Result<()> {
        let sql = "UPDATE auth_tickets SET needs_code = 0 WHERE token_hash = ?1";
        self.store.conn.execute(sql, [&ticket[..]])?;
        Ok(())
    }

    /// Ends every ticket and kept sign-in of the accounts with a second step: they may be from
    /// when the switch was off. Returns those accounts.
    pub fn end_unproven(&mut self) -> Result<Vec<AccountId>> {
        let tx = self.store.conn.transaction()?;
        let accounts: Vec<AccountId> = tx
            .prepare("SELECT account_id FROM two_factor")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for account in &accounts {
            revoke_all(&tx, *account, ts::now())?;
        }
        tx.commit()?;
        Ok(accounts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;

    #[test]
    fn codes_are_spent_once() {
        let mut store = Store::open_in_memory().unwrap();
        let admin = Actor::Admin { uid: 1000, pid: 1 };
        let account = store.accounts().allow(admin, "123456789", None).unwrap().id;
        let now = time::OffsetDateTime::now_utc();
        let mut auth = store.auth();
        assert!(auth.two_factor(account).unwrap().is_none());
        auth.keep_sign_in(account, &[9; 32], now).unwrap();
        let secret = Zeroizing::new([7; SECRET_BYTES]);
        auth.set_two_factor(admin, account, Some((&secret, 5)), &[[1; 32], [2; 32]])
            .unwrap();
        assert_eq!(auth.kept_sign_in(&[9; 32], now).unwrap(), None);
        let set = auth.two_factor(account).unwrap().unwrap();
        assert_eq!((set.secret, set.recovery), (Some(secret), 2));
        let steps = [5, 6, 6, 4, 7].map(|step| auth.spend_step(account, step).unwrap());
        assert_eq!(steps, [false, true, false, false, true]);
        let codes = [1, 1, 3].map(|n| auth.spend_recovery_code(account, &[n; 32]).unwrap());
        assert_eq!(codes, [true, false, false]);
        auth.set_two_factor(admin, account, None, &[]).unwrap();
        let set = auth.two_factor(account).unwrap().unwrap();
        assert_eq!((set.secret, set.recovery), (None, 0));
        assert!(auth.end_two_factor(admin, account).unwrap());
        assert!(!auth.end_two_factor(admin, account).unwrap());
    }
}
