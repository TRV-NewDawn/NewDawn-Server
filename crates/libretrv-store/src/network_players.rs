//! The accounts that players reach with their Network account (`network_accounts`). Each account
//! of a player is a character of its own.

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, params};
use time::OffsetDateTime;

use crate::auth::Auth;
use crate::error::Result;
use crate::ts::Ts;
use crate::{AccountId, Actor, audit};

/// An account of a player of the Network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Character {
    pub account: AccountId,
    pub login_name: String,
    /// The In-Game Name, once it has one.
    pub shown: Option<String>,
}

/// A ban as its player reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerBan {
    /// Why, in the words that an admin wrote for them.
    pub told: Option<String>,
    /// When it ends; `None` for good.
    pub ends_at: Option<OffsetDateTime>,
}

/// What came of [`Auth::connect_network`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connected {
    Done,
    /// Another player of the Network has the account.
    Taken,
    /// The player has as many characters as there may be.
    Full,
    /// The player or the account is banned.
    Banned,
}

fn player_of(conn: &Connection, account: AccountId) -> Result<Option<String>> {
    let sql = "SELECT player FROM network_players WHERE account_id = ?1";
    Ok(conn
        .query_row(sql, [account], |row| row.get(0))
        .optional()?)
}

/// The ban of an account of `player`, or of `account` itself, that holds longest at `now`.
fn longest_ban(
    conn: &Connection,
    player: Option<&str>,
    account: Option<AccountId>,
    now: OffsetDateTime,
) -> Result<Option<PlayerBan>> {
    let sql = "SELECT told, ends_at FROM sanctions
               WHERE kind = 'ban' AND lifted_at IS NULL AND (ends_at IS NULL OR ends_at > ?3)
                 AND (account_id = ?2
                   OR account_id IN (SELECT account_id FROM network_players WHERE player = ?1))
               ORDER BY ends_at IS NOT NULL, ends_at DESC, id DESC LIMIT 1";
    let mut stmt = conn.prepare_cached(sql)?;
    let ban = stmt.query_row(params![player, account, Ts(now)], |row| {
        Ok(PlayerBan {
            told: row.get(0)?,
            ends_at: row.get::<_, Option<Ts>>(1)?.map(|ts| ts.0),
        })
    });
    Ok(ban.optional()?)
}

/// Whether a ban holds for an account of `player`, or for `account` itself.
fn is_banned(
    conn: &Connection,
    player: Option<&str>,
    account: Option<AccountId>,
    now: OffsetDateTime,
) -> Result<bool> {
    let sql = "SELECT EXISTS (
                 SELECT 1 FROM sanctions
                 WHERE kind = 'ban' AND lifted_at IS NULL AND (ends_at IS NULL OR ends_at > ?3)
                   AND (account_id = ?2
                     OR account_id IN (SELECT account_id FROM network_players WHERE player = ?1)))";
    Ok(conn.query_row(sql, params![player, account, Ts(now)], |row| row.get(0))?)
}

/// Takes `account` from its player of the Network, so that another can connect it. A player who is
/// banned keeps it, and the ban with it. Audited as `auth.network`.
pub(crate) fn release(conn: &Connection, account: AccountId, now: OffsetDateTime) -> Result<()> {
    let player = player_of(conn, account)?;
    if player.is_none() || is_banned(conn, player.as_deref(), Some(account), now)? {
        return Ok(());
    }
    conn.execute(
        "DELETE FROM network_players WHERE account_id = ?1",
        [account],
    )?;
    let note = "Network account disconnected by a setup code";
    let target = account.audit_target();
    audit::note(conn, Actor::server(), "auth.network", &target, note)?;
    Ok(())
}

impl Auth<'_> {
    /// The accounts of the Network's `player`, the one connected first at the front.
    pub fn characters(&self, player: &str) -> Result<Vec<Character>> {
        let sql = "SELECT n.account_id, l.login_name, a.display_name
                   FROM network_players n JOIN accounts a ON a.id = n.account_id
                     JOIN account_logins l ON l.account_id = n.account_id
                   WHERE n.player = ?1 ORDER BY n.connected_at, n.account_id";
        let mut stmt = self.store.conn.prepare_cached(sql)?;
        let rows = stmt.query_map([player], |row| {
            Ok(Character {
                account: row.get(0)?,
                login_name: row.get(1)?,
                shown: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The other accounts of the player of the Network whom `account` belongs to.
    pub fn other_characters(&self, account: AccountId) -> Result<Vec<AccountId>> {
        let sql = "SELECT other.account_id FROM network_players own
                     JOIN network_players other ON other.player = own.player
                   WHERE own.account_id = ?1 AND other.account_id <> ?1
                   ORDER BY other.account_id";
        let mut stmt = self.store.conn.prepare_cached(sql)?;
        let ids = stmt.query_map([account], |row| row.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    /// Whether `account` belongs to a player of the Network.
    pub fn on_network(&self, account: AccountId) -> Result<bool> {
        Ok(player_of(&self.store.conn, account)?.is_some())
    }

    /// Every account that belongs to a player of the Network, with the first account of that
    /// player.
    pub fn first_characters(&self) -> Result<BTreeMap<AccountId, AccountId>> {
        let sql = "SELECT account_id, first_value(account_id) OVER (
                     PARTITION BY player ORDER BY connected_at, account_id)
                   FROM network_players";
        let mut stmt = self.store.conn.prepare(sql)?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Whether `account` is banned at `now`. A ban of one account of a player of the Network holds
    /// for all of them.
    pub fn is_banned(&self, account: AccountId, now: OffsetDateTime) -> Result<bool> {
        let player = player_of(&self.store.conn, account)?;
        is_banned(&self.store.conn, player.as_deref(), Some(account), now)
    }

    /// Whether the Network's `player` is banned at `now`.
    pub fn is_player_banned(&self, player: &str, now: OffsetDateTime) -> Result<bool> {
        is_banned(&self.store.conn, Some(player), None, now)
    }

    /// The ban of the Network's `player` that holds longest at `now`: what they read of why, and
    /// when it ends.
    pub fn player_ban(&self, player: &str, now: OffsetDateTime) -> Result<Option<PlayerBan>> {
        longest_ban(&self.store.conn, Some(player), None, now)
    }

    /// The ban that keeps `account` out longest at `now`, its own or one of another account of
    /// its player of the Network.
    pub fn ban_of(&self, account: AccountId, now: OffsetDateTime) -> Result<Option<PlayerBan>> {
        let player = player_of(&self.store.conn, account)?;
        longest_ban(&self.store.conn, player.as_deref(), Some(account), now)
    }

    /// The players of the Network who are banned at `now`, at most `most`.
    pub fn banned_players(&self, now: OffsetDateTime, most: u32) -> Result<Vec<String>> {
        let sql = "SELECT DISTINCT n.player FROM network_players n
                     JOIN sanctions s ON s.account_id = n.account_id
                   WHERE s.kind = 'ban' AND s.lifted_at IS NULL
                     AND (s.ends_at IS NULL OR s.ends_at > ?1)
                   ORDER BY n.player LIMIT ?2";
        let mut stmt = self.store.conn.prepare_cached(sql)?;
        let players = stmt.query_map(params![Ts(now), most], |row| row.get(0))?;
        Ok(players.collect::<rusqlite::Result<_>>()?)
    }

    /// Gives `account` to the Network's `player`, who may have up to `most`. It stays theirs: only
    /// a setup code frees it. Audited as `auth.network`.
    pub fn connect_network(
        &mut self,
        account: AccountId,
        player: &str,
        most: u32,
        now: OffsetDateTime,
    ) -> Result<Connected> {
        let tx = self.store.conn.transaction()?;
        let has = player_of(&tx, account)?;
        if is_banned(&tx, Some(player), Some(account), now)? {
            return Ok(Connected::Banned);
        }
        match has.as_deref() {
            Some(has) if has == player => return Ok(Connected::Done),
            Some(_) => return Ok(Connected::Taken),
            None => {}
        }
        let sql = "SELECT count(*) FROM network_players WHERE player = ?1";
        let number: u32 = tx.query_row(sql, [player], |row| row.get(0))?;
        if number >= most {
            return Ok(Connected::Full);
        }
        let target = account.audit_target();
        tx.execute(
            "INSERT INTO network_players (account_id, player, connected_at) VALUES (?1, ?2, ?3)",
            params![account, player, Ts(now)],
        )?;
        let note = "Network account connected";
        audit::note(&tx, Actor::server(), "auth.network", &target, note)?;
        tx.commit()?;
        Ok(Connected::Done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{Admission, SignUp};
    use crate::{NewSanction, SanctionKind, Store};

    fn account(store: &mut Store, name: &str) -> AccountId {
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
        let made = store.auth().sign_up(Actor::server(), &sign_up);
        made.unwrap().account()
    }

    #[test]
    fn a_player_has_several_characters_up_to_the_most() {
        let mut store = Store::open_in_memory().unwrap();
        let ids = ["zq1", "zq2", "zq3"].map(|name| account(&mut store, name));
        let now = crate::ts::now();
        let mut auth = store.auth();
        let mut connect = |id, player| auth.connect_network(id, player, 2, now).unwrap();
        assert_eq!(connect(ids[1], "anna"), Connected::Done);
        assert_eq!(connect(ids[0], "anna"), Connected::Done);
        assert_eq!(connect(ids[0], "anna"), Connected::Done, "again");
        assert_eq!(connect(ids[2], "anna"), Connected::Full);
        assert_eq!(connect(ids[0], "bert"), Connected::Taken);
        release(&store.conn, ids[0], now).unwrap();
        let mut auth = store.auth();
        let mut connect = |id, player| auth.connect_network(id, player, 2, now).unwrap();
        assert_eq!(connect(ids[0], "bert"), Connected::Done);
        assert_eq!(connect(ids[2], "anna"), Connected::Done);
        let mut names = |player| -> Vec<String> {
            let found = store.auth().characters(player).unwrap();
            found.into_iter().map(|one| one.login_name).collect()
        };
        assert_eq!(names("anna"), ["zq2", "zq3"]);
        assert_eq!(names("bert"), ["zq1"]);
        let auth = store.auth();
        let firsts = [(ids[0], ids[0]), (ids[1], ids[1]), (ids[2], ids[1])];
        assert_eq!(auth.first_characters().unwrap(), BTreeMap::from(firsts));
        assert_eq!(auth.other_characters(ids[1]).unwrap(), [ids[2]]);
        assert!(auth.other_characters(ids[0]).unwrap().is_empty());
    }

    #[test]
    fn a_ban_holds_for_every_character_and_stays_with_the_player() {
        let mut store = Store::open_in_memory().unwrap();
        let ids = ["zq1", "zq2", "zq3"].map(|name| account(&mut store, name));
        let now = crate::ts::now();
        for id in &ids[..2] {
            let done = store.auth().connect_network(*id, "anna", 6, now).unwrap();
            assert_eq!(done, Connected::Done);
        }
        let ban = NewSanction {
            kind: SanctionKind::Ban,
            channel: None,
            reason: "zq",
            ends_at: Some(now + time::Duration::hours(1)),
            told: None,
        };
        let actor = Actor::server();
        store.moderation().sanction(actor, ids[0], &ban).unwrap();
        release(&store.conn, ids[1], now).unwrap();
        let mut auth = store.auth();
        assert!(ids[..2].iter().all(|id| auth.is_banned(*id, now).unwrap()));
        assert!(!auth.is_banned(ids[2], now).unwrap());
        assert_eq!(auth.banned_players(now, 9).unwrap(), ["anna"]);
        for (id, player, why) in [
            (ids[1], "bert", Connected::Taken),
            (ids[0], "bert", Connected::Banned),
            (ids[2], "anna", Connected::Banned),
        ] {
            let refused = auth.connect_network(id, player, 6, now).unwrap();
            assert_eq!(refused, why, "{player}");
        }
        let later = now + time::Duration::hours(2);
        assert!(!auth.is_player_banned("anna", later).unwrap());
        assert!(auth.banned_players(later, 9).unwrap().is_empty());
    }
}
