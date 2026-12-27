//! The Discord accounts that players connected to theirs (`discord_connect`).

use rusqlite::{OptionalExtension, params};
use time::OffsetDateTime;

use crate::auth::Auth;
use crate::error::Result;
use crate::ts::Ts;
use crate::{AccountId, Actor, audit};

/// A player's Discord account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscordAccount {
    /// Discord's number of it.
    pub id: String,
    /// Its name when it was connected.
    pub name: String,
}

impl Auth<'_> {
    /// The Discord account of `account`.
    pub fn discord_of(&self, account: AccountId) -> Result<Option<DiscordAccount>> {
        let sql = "SELECT discord_id, name FROM discord_accounts WHERE account_id = ?1";
        let read = self.store.conn.query_row(sql, [account], |row| {
            Ok(DiscordAccount {
                id: row.get(0)?,
                name: row.get(1)?,
            })
        });
        Ok(read.optional()?)
    }

    /// The account to which Discord's `id` is connected.
    pub fn by_discord(&self, id: &str) -> Result<Option<AccountId>> {
        let sql = "SELECT account_id FROM discord_accounts WHERE discord_id = ?1";
        let read = self.store.conn.query_row(sql, [id], |row| row.get(0));
        Ok(read.optional()?)
    }

    /// Connects `discord` to `account` in place of the one before; `false` when another account has it. Audited as
    /// `auth.discord`.
    pub fn connect_discord(
        &mut self,
        account: AccountId,
        discord: &DiscordAccount,
        now: OffsetDateTime,
    ) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        let sql = "SELECT EXISTS (SELECT 1 FROM discord_accounts WHERE discord_id = ?1 AND account_id <> ?2)";
        if tx.query_row(sql, params![discord.id, account], |row| row.get(0))? {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO discord_accounts (account_id, discord_id, name, connected_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (account_id) DO UPDATE SET discord_id = ?2, name = ?3, connected_at = ?4",
            params![account, discord.id, discord.name, Ts(now)],
        )?;
        let note = format!("Discord account {} connected", discord.id);
        audit::note(
            &tx,
            Actor::server(),
            "auth.discord",
            &account.audit_target(),
            &note,
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Ends the connection of `account`; whether there was one.
    pub fn disconnect_discord(&mut self, account: AccountId) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        let ended = tx.execute(
            "DELETE FROM discord_accounts WHERE account_id = ?1",
            [account],
        )? > 0;
        if ended {
            let target = account.audit_target();
            audit::note(
                &tx,
                Actor::server(),
                "auth.discord",
                &target,
                "Discord account disconnected",
            )?;
        }
        tx.commit()?;
        Ok(ended)
    }
}
