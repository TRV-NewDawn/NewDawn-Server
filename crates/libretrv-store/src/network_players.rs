//! The accounts that players reach with their Network account (`network_accounts`).

use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, params};
use time::OffsetDateTime;

use crate::auth::Auth;
use crate::error::Result;
use crate::ts::Ts;
use crate::{AccountId, Actor, audit};

impl Auth<'_> {
    /// The account of the Network's `player`.
    pub fn by_network(&self, player: &str) -> Result<Option<AccountId>> {
        let sql = "SELECT account_id FROM network_players WHERE player = ?1";
        let read = self.store.conn.query_row(sql, [player], |row| row.get(0));
        Ok(read.optional()?)
    }

    /// Whether `account` belongs to a player of the Network.
    pub fn on_network(&self, account: AccountId) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM network_players WHERE account_id = ?1)";
        Ok(self
            .store
            .conn
            .query_row(sql, [account], |row| row.get(0))?)
    }

    /// Every account that belongs to a player of the Network.
    pub fn network_players(&self) -> Result<BTreeSet<AccountId>> {
        let sql = "SELECT account_id FROM network_players";
        let mut stmt = self.store.conn.prepare(sql)?;
        let ids = stmt.query_map([], |row| row.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    /// Gives `account` to the Network's `player`; `false` when either has another. Audited as
    /// `auth.network`.
    pub fn connect_network(
        &mut self,
        account: AccountId,
        player: &str,
        now: OffsetDateTime,
    ) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        let sql =
            "SELECT EXISTS (SELECT 1 FROM network_players WHERE player = ?1 OR account_id = ?2)";
        if tx.query_row(sql, params![player, account], |row| row.get(0))? {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO network_players (account_id, player, connected_at) VALUES (?1, ?2, ?3)",
            params![account, player, Ts(now)],
        )?;
        let target = account.audit_target();
        let note = "Network account connected";
        audit::note(&tx, Actor::server(), "auth.network", &target, note)?;
        tx.commit()?;
        Ok(true)
    }

    /// Ends the connection of `account`; whether there was one.
    pub fn disconnect_network(&mut self, actor: Actor, account: AccountId) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        let sql = "DELETE FROM network_players WHERE account_id = ?1";
        let ended = tx.execute(sql, [account])? > 0;
        if ended {
            let target = account.audit_target();
            let note = "Network account disconnected";
            audit::note(&tx, actor, "auth.network", &target, note)?;
        }
        tx.commit()?;
        Ok(ended)
    }
}
