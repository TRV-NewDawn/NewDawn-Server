//! The players' stream overlays: what the page behind a player's own link shows, and how it looks.

use rusqlite::{OptionalExtension, Row, params};
use time::OffsetDateTime;

use crate::Store;
use crate::error::Result;
use crate::ids::AccountId;
use crate::ts::Ts;

text_enum! {
    /// How large an overlay's text is.
    pub enum OverlaySize("overlay size") {
        Small => "small",
        Medium => "medium",
        Large => "large",
    }
}

/// What an overlay shows, and how.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverlayLook {
    pub mastery: bool,
    pub power_rank: bool,
    pub drops: bool,
    pub timers: bool,
    /// Dark text, for a light scene.
    pub dark_text: bool,
    pub size: OverlaySize,
}

/// A player's overlay.
#[derive(Clone, PartialEq, Eq)]
pub struct Overlay {
    pub account: AccountId,
    pub key: String,
    pub look: OverlayLook,
}

/// The overlays; obtained from [`Store::overlays`].
pub struct Overlays<'s> {
    pub(crate) store: &'s mut Store,
}

fn from_row(row: &Row<'_>) -> rusqlite::Result<Overlay> {
    Ok(Overlay {
        account: row.get(0)?,
        key: row.get(1)?,
        look: OverlayLook {
            mastery: row.get(2)?,
            power_rank: row.get(3)?,
            drops: row.get(4)?,
            timers: row.get(5)?,
            dark_text: row.get(6)?,
            size: row.get(7)?,
        },
    })
}

const OVERLAYS: &str = "SELECT account_id, link_key, mastery, power_rank, drops, timers, dark_text, size FROM stream_overlays";

impl Overlays<'_> {
    /// `account`'s overlay, if it made one.
    pub fn of(&self, account: AccountId) -> Result<Option<Overlay>> {
        let sql = format!("{OVERLAYS} WHERE account_id = ?1");
        let mut read = self.store.conn.prepare_cached(&sql)?;
        Ok(read.query_row([account], from_row).optional()?)
    }

    /// The overlay whose link has `key`.
    pub fn with_key(&self, key: &str) -> Result<Option<Overlay>> {
        let sql = format!("{OVERLAYS} WHERE link_key = ?1");
        let mut read = self.store.conn.prepare_cached(&sql)?;
        Ok(read.query_row([key], from_row).optional()?)
    }

    /// Has `account`'s overlay show `look`; `key` is its link's when it had none before.
    pub fn save(
        &mut self,
        account: AccountId,
        look: OverlayLook,
        key: &str,
        now: OffsetDateTime,
    ) -> Result<()> {
        self.store.conn.execute(
            "INSERT INTO stream_overlays
                 (account_id, link_key, created_at, mastery, power_rank, drops, timers, dark_text, size)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT (account_id) DO UPDATE SET
                 mastery = excluded.mastery, power_rank = excluded.power_rank, drops = excluded.drops,
                 timers = excluded.timers, dark_text = excluded.dark_text, size = excluded.size",
            params![
                account,
                key,
                Ts(now),
                look.mastery,
                look.power_rank,
                look.drops,
                look.timers,
                look.dark_text,
                look.size
            ],
        )?;
        Ok(())
    }

    /// Gives `account`'s overlay the link of `key` in place of the one it has; `false` without an overlay.
    pub fn replace_key(
        &mut self,
        account: AccountId,
        key: &str,
        now: OffsetDateTime,
    ) -> Result<bool> {
        let sql = "UPDATE stream_overlays SET link_key = ?2, created_at = ?3 WHERE account_id = ?1";
        let changed = self
            .store
            .conn
            .execute(sql, params![account, key, Ts(now)])?;
        Ok(changed > 0)
    }

    /// Ends `account`'s overlay and its link.
    pub fn end(&mut self, account: AccountId) -> Result<()> {
        let sql = "DELETE FROM stream_overlays WHERE account_id = ?1";
        self.store.conn.execute(sql, [account])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::Actor;
    use crate::auth::{Admission, SignUp};

    #[test]
    fn an_overlay_keeps_its_key_until_another_or_its_end() {
        let mut store = Store::open_in_memory().unwrap();
        let sign_up = SignUp {
            player_name: Some("Zq_One"),
            login_name: "zq_login",
            password_hash: "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaGhhc2hoYXNoaGFzaA",
            code: None,
            email: None,
            admission: Admission {
                open: true,
                invites: true,
                approval: false,
            },
        };
        let made = store.auth().sign_up(Actor::server(), &sign_up).unwrap();
        let account = made.account();
        let now = crate::ts::now();
        let mut look = OverlayLook {
            mastery: true,
            power_rank: false,
            drops: true,
            timers: false,
            dark_text: false,
            size: OverlaySize::Medium,
        };
        assert!(!store.overlays().replace_key(account, "zero", now).unwrap());
        store.overlays().save(account, look, "one", now).unwrap();
        look.size = OverlaySize::Large;
        store.overlays().save(account, look, "two", now).unwrap();
        let kept = store.overlays().of(account).unwrap().unwrap();
        assert_eq!((kept.key.as_str(), kept.look), ("one", look));
        assert!(store.overlays().with_key("two").unwrap().is_none());

        assert!(store.overlays().replace_key(account, "two", now).unwrap());
        assert!(store.overlays().with_key("one").unwrap().is_none());
        assert!(store.overlays().with_key("two").unwrap().is_some());
        let mine = store.export_for_player(account).unwrap();
        let theirs = store.export_account(account).unwrap();
        for row in [
            &mine["tables"]["stream_overlays"][0],
            &theirs["tables"]["stream_overlays.account_id"][0],
        ] {
            assert_eq!(row["size"], "large");
            assert!(row.get("link_key").is_none());
        }

        store.erase_account(Actor::server(), account).unwrap();
        assert!(store.overlays().with_key("two").unwrap().is_none());
    }
}
