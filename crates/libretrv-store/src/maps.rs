//! The public links to the map of one world. Each works until it ends or an admin ends it, and goes with its world.

use rusqlite::{OptionalExtension, Row, params};
use time::OffsetDateTime;

use crate::Store;
use crate::audit::{self, Actor};
use crate::error::{Result, StoreError};
use crate::ids::WorldId;
use crate::ts::Ts;

/// Most links that work at once.
pub const MAP_LINKS_MAX: i64 = 20;

/// A link to the map of a world.
#[derive(Clone, PartialEq, Eq)]
pub struct MapLink {
    pub id: i64,
    pub world: WorldId,
    pub world_name: String,
    pub key: String,
    pub created_at: OffsetDateTime,
    pub created_by: String,
    pub ends_at: OffsetDateTime,
}

/// The links; obtained from [`Store::maps`].
pub struct Maps<'s> {
    pub(crate) store: &'s mut Store,
}

const LINKS: &str =
    "SELECT m.id, m.world_id, w.name, m.link_key, m.created_at, m.created_by, m.ends_at
     FROM map_links m JOIN worlds w ON w.id = m.world_id";

fn from_row(row: &Row<'_>) -> rusqlite::Result<MapLink> {
    Ok(MapLink {
        id: row.get(0)?,
        world: row.get(1)?,
        world_name: row.get(2)?,
        key: row.get(3)?,
        created_at: row.get::<_, Ts>(4)?.0,
        created_by: row.get(5)?,
        ends_at: row.get::<_, Ts>(6)?.0,
    })
}

impl Maps<'_> {
    /// The links that work at `now`, the last made first.
    pub fn links(&self, now: OffsetDateTime) -> Result<Vec<MapLink>> {
        let sql = format!("{LINKS} WHERE m.ends_at > ?1 ORDER BY m.id DESC");
        let mut statement = self.store.conn.prepare_cached(&sql)?;
        let links = statement.query_map([Ts(now)], from_row)?;
        Ok(links.collect::<rusqlite::Result<_>>()?)
    }

    /// The link with `key`, if it works at `now`.
    pub fn with_key(&self, key: &str, now: OffsetDateTime) -> Result<Option<MapLink>> {
        let sql = format!("{LINKS} WHERE m.link_key = ?1 AND m.ends_at > ?2");
        let mut statement = self.store.conn.prepare_cached(&sql)?;
        let link = statement.query_row(params![key, Ts(now)], from_row);
        Ok(link.optional()?)
    }

    /// Makes a link with `key` to the map of `world` that works from `now` to `ends`, for `by`.
    pub fn link(
        &mut self,
        actor: Actor,
        by: &str,
        (world, key): (WorldId, &str),
        (now, ends): (OffsetDateTime, OffsetDateTime),
    ) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        tx.execute("DELETE FROM map_links WHERE ends_at <= ?1", [Ts(now)])?;
        let held: i64 = tx.query_row("SELECT count(*) FROM map_links", [], |row| row.get(0))?;
        if held >= MAP_LINKS_MAX {
            return Err(StoreError::AdminRefused(
                "there are 20 links to maps already; end one first",
            ));
        }
        let name: Option<String> = tx
            .query_row("SELECT name FROM worlds WHERE id = ?1", [world], |row| {
                row.get(0)
            })
            .optional()?;
        let name = name.ok_or(StoreError::WorldNotFound(world))?;
        tx.execute(
            "INSERT INTO map_links (world_id, link_key, created_at, created_by, ends_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![world, key, Ts(now), by, Ts(ends)],
        )?;
        let note = format!(
            "link {} to the map of {name:?}, ends {}",
            tx.last_insert_rowid(),
            ends.date()
        );
        audit::note(&tx, actor, "world.map_link", &world.audit_target(), &note)?;
        tx.commit()?;
        Ok(())
    }

    /// Ends link `id`.
    pub fn end(&mut self, actor: Actor, id: i64) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        let world: Option<WorldId> = tx
            .query_row(
                "DELETE FROM map_links WHERE id = ?1 RETURNING world_id",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        let world = world.ok_or(StoreError::AdminRefused("there is no such link"))?;
        let note = format!("link {id}");
        audit::note(&tx, actor, "world.map_end", &world.audit_target(), &note)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use time::Duration;

    use super::*;
    use crate::worlds::{NewWorld, WorldKind};

    #[test]
    fn a_link_works_until_it_ends_and_goes_with_its_world() {
        let mut store = Store::open_in_memory().unwrap();
        let actor = Actor::server();
        let world = store
            .worlds()
            .create(actor, &NewWorld::new("zq_map", WorldKind::Adventure))
            .unwrap()
            .id;
        let now = crate::ts::now();
        let hour = now + Duration::hours(1);
        for key in ["one", "two"] {
            (store.maps().link(actor, "zq", (world, key), (now, hour))).unwrap();
        }
        let link = store.maps().with_key("one", now).unwrap().unwrap();
        assert_eq!((link.world, link.world_name.as_str()), (world, "zq_map"));
        assert!(store.maps().with_key("one", hour).unwrap().is_none());
        assert!(store.maps().with_key("three", now).unwrap().is_none());

        store.maps().end(actor, link.id).unwrap();
        assert!(store.maps().end(actor, link.id).is_err());
        assert!(store.maps().with_key("one", now).unwrap().is_none());
        assert_eq!(store.maps().links(now).unwrap().len(), 1);
        let audit = store.audit().tail(9, None).unwrap();
        assert!(audit.iter().any(|row| row.action == "world.map_end"));
        assert!(
            !audit
                .iter()
                .any(|row| format!("{row:?}").contains("\"two\""))
        );

        for n in 1..MAP_LINKS_MAX {
            let key = format!("more{n}");
            (store.maps().link(actor, "zq", (world, &key), (now, hour))).unwrap();
        }
        let full = store.maps().link(actor, "zq", (world, "full"), (now, hour));
        assert!(full.is_err());
        let later = (hour, hour + Duration::hours(1));
        (store.maps().link(actor, "zq", (world, "full"), later)).unwrap();
        assert_eq!(store.maps().links(now).unwrap().len(), 1);

        store.worlds().delete(actor, world).unwrap();
        assert!(store.maps().links(now).unwrap().is_empty());
    }
}
