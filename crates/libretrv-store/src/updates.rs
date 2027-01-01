//! The update log that launchers show: what each version of the game, the launcher or the server changed.

use rusqlite::params;

use crate::Store;
use crate::audit::{self, Actor};
use crate::error::{Result, StoreError};
use crate::ts;

/// Most updates kept.
pub const UPDATES_MAX: i64 = 500;

text_enum! {
    /// What an update is of.
    pub enum UpdatePart("part") {
        Game => "game",
        Launcher => "launcher",
        Server => "server",
    }
}

/// What one version changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub part: UpdatePart,
    pub version: String,
    /// Empty without one.
    pub title: String,
    /// Unix ms; `None` keeps the time of one that is there, or is now.
    pub at: Option<i64>,
    /// A JSON object of lists.
    pub changes: String,
}

/// The update log; obtained from [`Store::updates`].
pub struct Updates<'s> {
    pub(crate) store: &'s mut Store,
}

impl Updates<'_> {
    /// Up to `most` updates, the newest first.
    pub fn newest(&self, most: i64) -> Result<Vec<Update>> {
        let sql = "SELECT part, version, title, at, changes FROM updates
                   ORDER BY at DESC, part, version DESC LIMIT ?1";
        let mut statement = self.store.conn.prepare_cached(sql)?;
        let updates = statement.query_map([most], |row| {
            Ok(Update {
                part: row.get(0)?,
                version: row.get(1)?,
                title: row.get(2)?,
                at: row.get(3)?,
                changes: row.get(4)?,
            })
        })?;
        Ok(updates.collect::<rusqlite::Result<_>>()?)
    }

    /// Adds `updates`, all or none; one of a part and version that is there takes its place.
    pub fn save(&mut self, actor: Actor, updates: &[Update]) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        let now = i64::try_from(ts::now().unix_timestamp_nanos() / 1_000_000).unwrap_or(i64::MAX);
        for one in updates {
            tx.execute(
                "INSERT INTO updates (part, version, title, at, changes)
                 VALUES (?1, ?2, ?3, coalesce(?4, ?6), ?5)
                 ON CONFLICT (part, version)
                 DO UPDATE SET title = ?3, at = coalesce(?4, at), changes = ?5",
                params![one.part, one.version, one.title, one.at, one.changes, now],
            )?;
            let note = format!("{} {}", one.part, one.version);
            audit::note(&tx, actor, "updates.save", "server", &note)?;
        }
        let kept: i64 = tx.query_row("SELECT count(*) FROM updates", [], |row| row.get(0))?;
        if kept > UPDATES_MAX {
            let full = format!("there is room for {UPDATES_MAX} updates; delete old ones");
            return Err(StoreError::InvalidInput(full));
        }
        tx.commit()?;
        Ok(())
    }

    /// Deletes the update of `part` to `version`; whether there was one.
    pub fn delete(&mut self, actor: Actor, part: UpdatePart, version: &str) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        let sql = "DELETE FROM updates WHERE part = ?1 AND version = ?2";
        if tx.execute(sql, params![part, version])? == 0 {
            return Ok(false);
        }
        let note = format!("{part} {version}");
        audit::note(&tx, actor, "updates.delete", "server", &note)?;
        tx.commit()?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_are_added_replaced_and_deleted() {
        let mut store = Store::open_in_memory().unwrap();
        let mut log = store.updates();
        let system = Actor::server();
        let update = |part, version: &str, at, changes: &str| Update {
            part,
            version: version.to_owned(),
            title: String::new(),
            at,
            changes: changes.to_owned(),
        };
        let first = update(UpdatePart::Game, "1", Some(5), "{}");
        let other = update(UpdatePart::Launcher, "1", Some(9), "{}");
        log.save(system, &[first, other.clone()]).unwrap();
        let changed = update(UpdatePart::Game, "1", None, "{\"Added\":[\"zq\"]}");
        log.save(system, std::slice::from_ref(&changed)).unwrap();
        let first = Update {
            at: Some(5),
            ..changed
        };
        assert_eq!(log.newest(9).unwrap(), [other.clone(), first]);
        assert_eq!(log.newest(1).unwrap(), [other]);
        assert!(log.delete(system, UpdatePart::Game, "1").unwrap());
        assert!(!log.delete(system, UpdatePart::Game, "1").unwrap());

        log.save(system, &[update(UpdatePart::Game, "2", None, "{}")])
            .unwrap();
        assert!(log.newest(1).unwrap()[0].at > Some(1_700_000_000_000));
        let many: Vec<_> = (0..UPDATES_MAX)
            .map(|one| update(UpdatePart::Server, &one.to_string(), Some(1), "{}"))
            .collect();
        assert!(log.save(system, &many).is_err());
        assert_eq!(log.newest(1000).unwrap().len(), 2, "all or none");
    }
}
