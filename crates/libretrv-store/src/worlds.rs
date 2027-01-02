//! World instances and their protected areas.

use std::fmt;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use time::OffsetDateTime;
use tracing::info;

use crate::Store;
use crate::audit::{self, Actor, AuditRecord};
use crate::error::{Result, StoreError};
use crate::ids::{AccountId, AreaId, WorldId};
use crate::items::ItemRow;
use crate::ts::{self, Ts};

text_enum! {
    /// What a world instance is for.
    pub enum WorldKind("world kind") {
        /// The shared hub.
        Hub => "hub",
        /// A procedurally generated adventure world.
        Adventure => "adventure",
        /// A player's cornerstone world.
        Cornerstone => "cornerstone",
        /// A world made for one run, gone with its rows when the run ends ([`Worlds::delete`]).
        Run => "run",
        /// The Shadow Tower's lobby.
        TowerLobby => "tower_lobby",
        /// A club's own world, made with the club ([`crate::Clubs::create`]) and never deleted.
        Club => "club",
        /// A vault club's world, made and kept as a club's.
        VaultClub => "vault_club",
        /// The Sky Realm, the Radiant Ruins: generated from its seed and recipe version as a world
        /// of a tier is, with no tier, and gone once it expired and its players left.
        SkyRealm => "sky_realm",
        /// One game of the hourly coin collection challenge, made per game and gone with its rows
        /// when the game ends, as a run's world ([`Worlds::delete`]).
        Minigame => "minigame",
        /// The geode hub: a captured entry and its captured columns, made on its first visit and
        /// kept, as the Shadow Tower's lobby is.
        GeodeHub => "geode_hub",
        /// The tutorial world a new account begins in (`$Tutorial`). It is generated from its
        /// seed and recipe version as the Sky Realm is, with no tier. It is shared by up to 32
        /// players and gone once it expired and its players left, as an adventure world.
        Tutorial => "tutorial",
        /// One run of the Delves (world kind 17 on the wire), made for its party or its public
        /// group and gone with its rows when it ends, as a run's world ([`Worlds::delete`]).
        Delve => "delve",
        /// One instance of a Geode cave (world kind 16 on the wire), its letter in its name
        /// (`geode_cave_<x>-<n>`). It is made when a cave portal finds none to join. It is gone
        /// with its rows once it ends empty, as a delve's world ([`Worlds::delete`]).
        GeodeCave => "geode_cave",
    }
}

impl WorldKind {
    /// Whether it is a club's world, [`WorldKind::Club`] or [`WorldKind::VaultClub`].
    #[must_use]
    pub const fn is_club(self) -> bool {
        matches!(self, Self::Club | Self::VaultClub)
    }
}

/// A world instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct World {
    /// World id.
    pub id: WorldId,
    /// Unique name used by admins (`trvctl world ...`).
    pub name: String,
    /// What the world is for.
    pub kind: WorldKind,
    /// Generation seed, if the world is generated.
    pub seed: Option<i64>,
    /// Content/worldgen profile the world was created with (opaque to the store).
    pub profile_id: Option<String>,
    /// When the world was created.
    pub created_at: OffsetDateTime,
    /// Whether every player can damage every other here ([`Worlds::set_pvp`]); off by default.
    pub pvp: bool,
    /// Whether the world's official protection holds ([`Worlds::set_protection`]). Its map data
    /// goes to the clients as the official server sent it, column owners and protected cells
    /// included. On by default; off, trvd sends the map data opened, so that every block can be
    /// mined.
    pub protection: bool,
    /// For the one adventure world of a zone level, that level: 0 (Novice) to [`MAX_TIER`]
    /// (Uber 12). `None` for every other world.
    pub tier: Option<u8>,
    /// For a world of a tier and the Sky Realm, the version of the built-in recipe it was made with
    /// ([`Worlds::regenerate`] changes it). So it stays the same world after an upgrade. For a
    /// club's world, the version of the club world template it was made with, which it keeps.
    pub recipe: Option<u32>,
    /// Whether trvd made it beside a full world of its kind ([`Worlds::mark_overflow`]): it ends
    /// once empty, and the newest world of its kind or tier is never one.
    pub overflow: bool,
    /// For a club's world whose ground came from a recording ([`Worlds::import_ground`]).
    pub ground: Option<ImportedGround>,
}

/// What a club's world with the ground of a recording is laid with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImportedGround {
    /// The seed of its zone grid, and of the ground made where the recording has none.
    pub seed: u32,
    /// The block players arrive in.
    pub spawn: [i32; 3],
}

/// A map column of a recorded ground ([`Worlds::ground_columns`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroundColumn {
    /// Its minimum corner, x and z.
    pub origin: [i32; 2],
    /// The column as libretrv-world encodes it (opaque to the store).
    pub data: Vec<u8>,
}

/// A recorded world that takes the place of a club's ([`Worlds::import_ground`]).
#[derive(Clone, Copy, Debug)]
pub struct NewGround<'a> {
    /// Its seed and spawn.
    pub ground: ImportedGround,
    /// Its map columns.
    pub columns: &'a [GroundColumn],
    /// Its terraformed zones, in the order they were first terraformed.
    pub terraforms: &'a [TerraformRow],
    /// Its placed objects.
    pub objects: &'a [crate::NewObject],
}

/// A dungeon an admin placed in a world ([`Worlds::place_dungeon`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacedDungeonRow {
    /// The hex's axial q.
    pub q: i32,
    /// The hex's axial r.
    pub r: i32,
    /// The kit's name.
    pub kit: String,
}

/// A zone terraformed in a club's world ([`Worlds::terraform`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerraformRow {
    /// The hex's axial q.
    pub q: i32,
    /// The hex's axial r.
    pub r: i32,
    /// The objective it was turned into, a terraformer's (`scenario/objective/home/<key>`).
    pub objective: String,
    /// Whether it came with a recorded ground ([`Worlds::import_ground`]), which holds its land.
    pub imported: bool,
}

/// A planted cell of a club's world ([`Worlds::garden`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GardenRow {
    /// The cell.
    pub pos: [i32; 3],
    /// The planted cell, as JSON (libretrv_world::club_garden).
    pub entry: String,
}

/// Where a Shadow Tower kit's rooms take their players in (libretrv-world's `Pads::mark`): a cell of
/// its piece `piece` in the piece's own frame, unturned, so it holds in every layout that places
/// that piece, at any turn.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TowerArrival {
    /// The kit's name.
    pub kit: String,
    /// The piece's name.
    pub piece: String,
    pub cell: [i32; 3],
}

impl fmt::Display for TowerArrival {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ([x, y, z], kit, piece) = (self.cell, &self.kit, &self.piece);
        write!(f, "{{kit: {kit}, piece: {piece}, cell: [{x}, {y}, {z}]}}")
    }
}

/// The highest tier, the zone level of Uber 12 (libretrv-world's zone levels).
pub const MAX_TIER: u8 = 15;

/// Parameters for [`Worlds::create`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewWorld {
    /// Unique, non-empty name.
    pub name: String,
    /// What the world is for.
    pub kind: WorldKind,
    /// Generation seed.
    pub seed: Option<i64>,
    /// Content/worldgen profile identifier.
    pub profile_id: Option<String>,
    /// The tier of an adventure world of a tier ([`World::tier`]), with [`NewWorld::recipe`].
    pub tier: Option<u8>,
    /// The recipe version of a world of a tier ([`World::recipe`]).
    pub recipe: Option<u32>,
}

impl NewWorld {
    /// A world with no seed, no profile id and no tier.
    pub fn new(name: impl Into<String>, kind: WorldKind) -> Self {
        Self {
            name: name.into(),
            kind,
            seed: None,
            profile_id: None,
            tier: None,
            recipe: None,
        }
    }
}

/// An axis-aligned box in block coordinates with inclusive bounds on every axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Aabb {
    min: [i32; 3],
    max: [i32; 3],
}

/// Returned by [`Aabb::new`] when a minimum exceeds the matching maximum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("box minimum {min:?} exceeds maximum {max:?} on at least one axis")]
pub struct InvalidAabb {
    /// Requested minimum corner.
    pub min: [i32; 3],
    /// Requested maximum corner.
    pub max: [i32; 3],
}

impl Aabb {
    /// A box from its minimum and maximum corners (both inclusive).
    pub fn new(min: [i32; 3], max: [i32; 3]) -> Result<Self, InvalidAabb> {
        if (0..3).all(|axis| min[axis] <= max[axis]) {
            Ok(Self { min, max })
        } else {
            Err(InvalidAabb { min, max })
        }
    }

    /// The smallest box containing both corners, in any order.
    pub fn from_corners(a: [i32; 3], b: [i32; 3]) -> Self {
        Self {
            min: [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])],
            max: [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])],
        }
    }

    /// Minimum corner (inclusive).
    pub fn min(&self) -> [i32; 3] {
        self.min
    }

    /// Maximum corner (inclusive).
    pub fn max(&self) -> [i32; 3] {
        self.max
    }

    /// Whether the block at `(x, y, z)` lies inside the box, bounds included.
    pub fn contains(&self, x: i32, y: i32, z: i32) -> bool {
        let point = [x, y, z];
        (0..3).all(|axis| self.min[axis] <= point[axis] && point[axis] <= self.max[axis])
    }

    /// Whether the boxes share at least one block (touching faces count).
    pub fn intersects(&self, other: &Aabb) -> bool {
        (0..3).all(|axis| self.min[axis] <= other.max[axis] && other.min[axis] <= self.max[axis])
    }
}

impl fmt::Display for Aabb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [x0, y0, z0] = self.min;
        let [x1, y1, z1] = self.max;
        write!(f, "({x0},{y0},{z0})..=({x1},{y1},{z1})")
    }
}

/// What [`Worlds::reset`] discarded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorldReset {
    /// Edited chunks.
    pub chunks: usize,
    /// Placed objects.
    pub objects: usize,
}

/// A non-editable region of a world.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtectedArea {
    /// Area id.
    pub id: AreaId,
    /// World the area belongs to.
    pub world_id: WorldId,
    /// Protected blocks (inclusive).
    pub bounds: Aabb,
    /// Admin label, e.g. `hub centre`.
    pub label: Option<String>,
    /// When the area was defined.
    pub created_at: OffsetDateTime,
}

const WORLD_COLUMNS: &str =
    "id, name, kind, seed, profile_id, created_at, pvp, protection, tier, recipe, overflow,
     (SELECT seed FROM world_grounds WHERE world_id = worlds.id),
     (SELECT spawn_x FROM world_grounds WHERE world_id = worlds.id),
     (SELECT spawn_y FROM world_grounds WHERE world_id = worlds.id),
     (SELECT spawn_z FROM world_grounds WHERE world_id = worlds.id)";
const AREA_COLUMNS: &str =
    "id, world_id, min_x, min_y, min_z, max_x, max_y, max_z, label, created_at";

fn world_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<World> {
    Ok(World {
        id: row.get(0)?,
        name: row.get(1)?,
        kind: row.get(2)?,
        seed: row.get(3)?,
        profile_id: row.get(4)?,
        created_at: row.get::<_, Ts>(5)?.0,
        pvp: row.get(6)?,
        protection: row.get(7)?,
        tier: row.get(8)?,
        recipe: row.get(9)?,
        overflow: row.get(10)?,
        ground: match row.get::<_, Option<u32>>(11)? {
            Some(seed) => Some(ImportedGround {
                seed,
                spawn: [row.get(12)?, row.get(13)?, row.get(14)?],
            }),
            None => None,
        },
    })
}

fn area_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProtectedArea> {
    let min = [row.get(2)?, row.get(3)?, row.get(4)?];
    let max = [row.get(5)?, row.get(6)?, row.get(7)?];
    let bounds = Aabb::new(min, max).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Integer, Box::new(err))
    })?;
    Ok(ProtectedArea {
        id: row.get(0)?,
        world_id: row.get(1)?,
        bounds,
        label: row.get(8)?,
        created_at: row.get::<_, Ts>(9)?.0,
    })
}

fn get_world(conn: &Connection, id: WorldId) -> Result<Option<World>> {
    Ok(conn
        .prepare_cached(&format!("SELECT {WORLD_COLUMNS} FROM worlds WHERE id = ?1"))?
        .query_row([id], world_from_row)
        .optional()?)
}

/// Loads a world that must exist.
pub(crate) fn load_world(conn: &Connection, id: WorldId) -> Result<World> {
    get_world(conn, id)?.ok_or(StoreError::WorldNotFound(id))
}

fn get_area(conn: &Connection, id: AreaId) -> Result<Option<ProtectedArea>> {
    Ok(conn
        .query_row(
            &format!("SELECT {AREA_COLUMNS} FROM protected_areas WHERE id = ?1"),
            [id],
            area_from_row,
        )
        .optional()?)
}

fn area_note(area_id: AreaId, bounds: &Aabb, label: Option<&str>) -> String {
    match label {
        Some(label) => format!("area {area_id} {bounds} {label:?}"),
        None => format!("area {area_id} {bounds}"),
    }
}

/// Refuses a world name that is empty, has surrounding whitespace or holds control characters:
/// the name is logged as is, so newlines and NUL are refused too.
fn check_world_name(name: &str) -> Result<()> {
    if name.trim().is_empty() || name.trim() != name || name.chars().any(char::is_control) {
        return Err(StoreError::InvalidInput(
            "world name must be non-empty, without surrounding whitespace or control characters"
                .into(),
        ));
    }
    Ok(())
}

/// Deletes `world` and every row that belongs to it.
pub(crate) fn delete_rows(conn: &Connection, world: WorldId) -> Result<()> {
    discard_edits(conn, world)?;
    for table in [
        "protected_areas",
        "world_dungeons",
        "world_terraforms",
        "world_ground_columns",
        "world_grounds",
        "dead_residents",
    ] {
        conn.execute(&format!("DELETE FROM {table} WHERE world_id = ?1"), [world])?;
    }
    conn.execute("DELETE FROM worlds WHERE id = ?1", [world])?;
    Ok(())
}

/// Deletes `world`'s chunk edits and its placed objects with what they hold; returns how many
/// of each went.
fn discard_edits(conn: &Connection, world: WorldId) -> Result<WorldReset> {
    let chunks = conn.execute("DELETE FROM chunk_edits WHERE world_id = ?1", [world])?;
    // The garden of a club world lives in its edits (libretrv_world::club_garden).
    conn.execute("DELETE FROM world_garden WHERE world_id = ?1", [world])?;
    conn.execute(
        "DELETE FROM chest_items WHERE object_id IN
             (SELECT id FROM placed_objects WHERE world_id = ?1)",
        [world],
    )?;
    let objects = conn.execute("DELETE FROM placed_objects WHERE world_id = ?1", [world])?;
    Ok(WorldReset { chunks, objects })
}

/// World and protected-area operations; obtained from [`Store::worlds`].
pub struct Worlds<'s> {
    pub(crate) store: &'s mut Store,
}

/// [`Worlds::save_garden`] in the caller's transaction.
pub(crate) fn put_garden(
    conn: &rusqlite::Connection,
    world: WorldId,
    rows: &[GardenRow],
) -> Result<()> {
    conn.execute("DELETE FROM world_garden WHERE world_id = ?1", [world])?;
    let mut insert = conn.prepare_cached(
        "INSERT INTO world_garden (world_id, x, y, z, entry) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for row in rows {
        let [x, y, z] = row.pos;
        let put = insert.execute(rusqlite::params![world, x, y, z, row.entry]);
        put.map_err(|err| {
            if crate::encoding::is_foreign_key_violation(&err) {
                StoreError::WorldNotFound(world)
            } else {
                err.into()
            }
        })?;
    }
    Ok(())
}

impl Worlds<'_> {
    /// Creates a world. Audited as `world.create`.
    pub fn create(&mut self, actor: Actor, world: &NewWorld) -> Result<World> {
        check_world_name(&world.name)?;
        match (world.tier, world.recipe) {
            (None, None) => {}
            // The Sky Realm and the tutorial world have a recipe and no tier.
            (None, Some(recipe))
                if matches!(world.kind, WorldKind::SkyRealm | WorldKind::Tutorial)
                    && recipe >= 1 => {}
            (Some(tier), Some(recipe)) => {
                if world.kind != WorldKind::Adventure || tier > MAX_TIER || recipe == 0 {
                    return Err(StoreError::InvalidInput(format!(
                        "a tier is 0 to {MAX_TIER}, of an adventure world, with a recipe version from 1"
                    )));
                }
            }
            _ => {
                return Err(StoreError::InvalidInput(
                    "a world of a tier has a recipe version, and only it has one".into(),
                ));
            }
        }
        let tx = self.store.conn.transaction()?;
        let taken: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM worlds WHERE name = ?1)",
            [&world.name],
            |row| row.get(0),
        )?;
        if taken {
            return Err(StoreError::WorldNameTaken(world.name.clone()));
        }
        tx.execute(
            "INSERT INTO worlds (name, kind, seed, profile_id, created_at, tier, recipe) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                world.name,
                world.kind,
                world.seed,
                world.profile_id,
                Ts(ts::now()),
                world.tier,
                world.recipe
            ],
        )?;
        let id = WorldId(tx.last_insert_rowid());
        let note = match world.tier {
            Some(tier) => format!("{} {:?} of tier {tier}", world.kind, world.name),
            None => format!("{} {:?}", world.kind, world.name),
        };
        audit::note(&tx, actor, "world.create", &id.audit_target(), &note)?;
        let created = load_world(&tx, id)?;
        tx.commit()?;
        info!(world = %id, name = %created.name, kind = %created.kind, %actor, "world created");
        Ok(created)
    }

    /// Gives `world` the name `name`, which no other world holds. Audited as `world.rename`.
    pub fn rename(&mut self, actor: Actor, world: WorldId, name: &str) -> Result<World> {
        check_world_name(name)?;
        let tx = self.store.conn.transaction()?;
        let old = load_world(&tx, world)?;
        let taken: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM worlds WHERE name = ?1 AND id != ?2)",
            params![name, world],
            |row| row.get(0),
        )?;
        if taken {
            return Err(StoreError::WorldNameTaken(name.to_owned()));
        }
        tx.execute(
            "UPDATE worlds SET name = ?1 WHERE id = ?2",
            params![name, world],
        )?;
        let note = format!("{:?} to {name:?}", old.name);
        audit::note(&tx, actor, "world.rename", &world.audit_target(), &note)?;
        let renamed = load_world(&tx, world)?;
        tx.commit()?;
        info!(world = %world, from = %old.name, to = name, %actor, "world renamed");
        Ok(renamed)
    }

    /// Every world, ordered by id.
    pub fn list(&self) -> Result<Vec<World>> {
        let mut stmt = self
            .store
            .conn
            .prepare(&format!("SELECT {WORLD_COLUMNS} FROM worlds ORDER BY id"))?;
        Ok(stmt
            .query_map([], world_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The world with this id, if any.
    pub fn get(&self, id: WorldId) -> Result<Option<World>> {
        get_world(&self.store.conn, id)
    }

    /// The newest adventure world of `tier`, if one was made ([`World::tier`]), an overflow world
    /// aside ([`World::overflow`]). A tier holds more than one while an expired world keeps its
    /// players (trvd's `world.lifetime`).
    pub fn by_tier(&self, tier: u8) -> Result<Option<World>> {
        Ok(self
            .store
            .conn
            .query_row(
                &format!(
                    "SELECT {WORLD_COLUMNS} FROM worlds WHERE tier = ?1 AND overflow = 0 \
                     ORDER BY id DESC LIMIT 1"
                ),
                [tier],
                world_from_row,
            )
            .optional()?)
    }

    /// The newest world of `kind`, if one was made, an overflow world aside ([`World::overflow`]):
    /// the Sky Realm's takes over from an expired one while that one keeps its players (trvd's
    /// `world.lifetime`).
    pub fn newest_of_kind(&self, kind: WorldKind) -> Result<Option<World>> {
        Ok(self
            .store
            .conn
            .query_row(
                &format!(
                    "SELECT {WORLD_COLUMNS} FROM worlds WHERE kind = ?1 AND overflow = 0 \
                     ORDER BY id DESC LIMIT 1"
                ),
                [kind],
                world_from_row,
            )
            .optional()?)
    }

    /// Marks `world` as made beside a full world of its kind ([`World::overflow`]). Audited as
    /// `world.overflow`.
    pub fn mark_overflow(&mut self, actor: Actor, world: WorldId) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        load_world(&tx, world)?;
        tx.execute("UPDATE worlds SET overflow = 1 WHERE id = ?1", [world])?;
        audit::note(
            &tx,
            actor,
            "world.overflow",
            &world.audit_target(),
            "made beside a full world",
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The overflow worlds ([`World::overflow`]), by id.
    pub fn overflow(&self) -> Result<Vec<WorldId>> {
        let mut stmt = self
            .store
            .conn
            .prepare("SELECT id FROM worlds WHERE overflow = 1 ORDER BY id")?;
        Ok(stmt
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The world with this name, if any.
    pub fn get_by_name(&self, name: &str) -> Result<Option<World>> {
        Ok(self
            .store
            .conn
            .query_row(
                &format!("SELECT {WORLD_COLUMNS} FROM worlds WHERE name = ?1"),
                [name],
                world_from_row,
            )
            .optional()?)
    }

    /// Discards every block edit of the world (its chunk edits), every placed object and its
    /// killed residents ([`Worlds::dead_residents`]); protected areas stay. Returns how many of
    /// each went. Audited as `world.reset`.
    pub fn reset(&mut self, actor: Actor, world: WorldId) -> Result<WorldReset> {
        let tx = self.store.conn.transaction()?;
        load_world(&tx, world)?;
        let removed = discard_edits(&tx, world)?;
        let WorldReset { chunks, objects } = removed;
        // The world's fresh state: its killed residents live again.
        tx.execute("DELETE FROM dead_residents WHERE world_id = ?1", [world])?;
        let note = format!("{chunks} edited chunk(s) and {objects} placed object(s) discarded");
        audit::note(&tx, actor, "world.reset", &world.audit_target(), &note)?;
        tx.commit()?;
        info!(world = %world, chunks, objects, %actor, "world reset");
        Ok(removed)
    }

    /// Records `profile` as the terrain settings that the stored edits of `world` now apply to
    /// (the generator's profile id, `libretrv_world::TerrainGenerator::profile_id`), once the
    /// world has been opened with them.
    pub fn set_profile(&mut self, world: WorldId, profile: &str) -> Result<()> {
        let changed = self.store.conn.execute(
            "UPDATE worlds SET profile_id = ?1 WHERE id = ?2",
            params![profile, world],
        )?;
        if changed == 0 {
            return Err(StoreError::WorldNotFound(world));
        }
        Ok(())
    }

    /// Makes `world` anew from `seed`, and a world of a tier from the recipe version `recipe` too.
    /// Every block edit and placed object goes, as [`Worlds::reset`] discards them, since they
    /// stood on the ground of the old seed. So do its placed dungeons and its killed residents
    /// ([`Worlds::dead_residents`]). Protected areas stay.
    pub fn regenerate(
        &mut self,
        actor: Actor,
        world: WorldId,
        seed: i64,
        recipe: Option<u32>,
    ) -> Result<WorldReset> {
        let tx = self.store.conn.transaction()?;
        let row = load_world(&tx, world)?;
        // A club's world keeps the template it was made with: only its seed is new.
        let recipe = if row.kind.is_club() {
            row.recipe
        } else {
            recipe
        };
        match (row.tier.is_some() || row.kind.is_club(), recipe) {
            (true, Some(version)) if version >= 1 => {}
            (false, None) => {}
            _ => {
                return Err(StoreError::InvalidInput(
                    "a world of a tier is made anew with a recipe version from 1, and only it"
                        .into(),
                ));
            }
        }
        tx.execute(
            // The old ground's terrain settings go with it: the world's next opening records the
            // new ones (`Worlds::set_profile`).
            "UPDATE worlds SET seed = ?1, recipe = ?2, profile_id = NULL WHERE id = ?3",
            params![seed, recipe, world],
        )?;
        let removed = discard_edits(&tx, world)?;
        let WorldReset { chunks, objects } = removed;
        tx.execute("DELETE FROM world_dungeons WHERE world_id = ?1", [world])?;
        // The new ground's columns populate anew.
        tx.execute("DELETE FROM dead_residents WHERE world_id = ?1", [world])?;
        let note = match recipe {
            Some(version) => format!(
                "a new seed, recipe {version}; {chunks} edited chunk(s) and {objects} placed object(s) discarded"
            ),
            None => format!(
                "a new seed; {chunks} edited chunk(s) and {objects} placed object(s) discarded"
            ),
        };
        audit::note(&tx, actor, "world.regenerate", &world.audit_target(), &note)?;
        tx.commit()?;
        info!(world = %world, chunks, objects, %actor, "world regenerated");
        Ok(removed)
    }

    /// Deletes `world` and every row that belongs to it: its edits, placed objects and their
    /// contents, protected areas, placed dungeons and killed residents.
    pub fn delete(&mut self, actor: Actor, world: WorldId) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        let row = load_world(&tx, world)?;
        if !matches!(
            row.kind,
            WorldKind::Run
                | WorldKind::Delve
                | WorldKind::GeodeCave
                | WorldKind::Minigame
                | WorldKind::Hub
                | WorldKind::Adventure
                | WorldKind::SkyRealm
                | WorldKind::Tutorial
        ) {
            return Err(StoreError::InvalidInput(format!(
                "world {world} is a {} world, which is never deleted",
                row.kind
            )));
        }
        delete_rows(&tx, world)?;
        let note = format!("{} {:?}", row.kind, row.name);
        audit::note(&tx, actor, "world.delete", &world.audit_target(), &note)?;
        tx.commit()?;
        info!(world = %world, %actor, "world deleted");
        Ok(())
    }

    /// The home blocks of `world`'s residents that were killed ([`Worlds::bury_residents`]), in
    /// block order.
    pub fn dead_residents(&self, world: WorldId) -> Result<Vec<[i32; 3]>> {
        let mut statement = self.store.conn.prepare_cached(
            "SELECT x, y, z FROM dead_residents WHERE world_id = ?1 ORDER BY x, y, z",
        )?;
        let rows = statement
            .query_map([world], |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?]))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Records the residents of `world` whose homes are `homes` as killed, in one transaction; a
    /// home already recorded stays as it was. Returns how many were new. Not audited: trvd's
    /// own bookkeeping, as the block edits are.
    pub fn bury_residents(&mut self, world: WorldId, homes: &[[i32; 3]]) -> Result<usize> {
        let tx = self.store.conn.transaction()?;
        load_world(&tx, world)?;
        let at = Ts(ts::now());
        let mut new = 0;
        {
            let mut statement = tx.prepare_cached(
                "INSERT INTO dead_residents (world_id, x, y, z, killed_at) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (world_id, x, y, z) DO NOTHING",
            )?;
            for [x, y, z] in homes {
                new += statement.execute(params![world, x, y, z, at])?;
            }
        }
        tx.commit()?;
        Ok(new)
    }

    /// The dungeons an admin placed in `world` ([`Worlds::place_dungeon`]): each hex (q, r) of its
    /// layout with its kit's name, in hex order.
    pub fn placed_dungeons(&self, world: WorldId) -> Result<Vec<PlacedDungeonRow>> {
        let mut statement = self.store.conn.prepare_cached(
            "SELECT q, r, kit FROM world_dungeons WHERE world_id = ?1 ORDER BY q, r",
        )?;
        let rows = statement
            .query_map([world], |row| {
                Ok(PlacedDungeonRow {
                    q: row.get(0)?,
                    r: row.get(1)?,
                    kit: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Places the kit `kit` in the hex (`q`, `r`) of `world`, in place of what stood there or was
    /// placed before. Audited as `world.dungeon_place`.
    pub fn place_dungeon(
        &mut self,
        actor: Actor,
        world: WorldId,
        q: i32,
        r: i32,
        kit: &str,
    ) -> Result<()> {
        if kit.is_empty() || kit.len() > 64 {
            return Err(StoreError::InvalidInput(
                "a kit's name is 1 to 64 bytes".into(),
            ));
        }
        let tx = self.store.conn.transaction()?;
        load_world(&tx, world)?;
        tx.execute(
            "INSERT INTO world_dungeons (world_id, q, r, kit, placed_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (world_id, q, r) DO UPDATE SET kit = excluded.kit, placed_at = excluded.placed_at",
            params![world, q, r, kit, Ts(ts::now())],
        )?;
        // The admin changed the ground on purpose: the world's next opening records its new
        // terrain settings without a warning (`Worlds::set_profile`).
        tx.execute("UPDATE worlds SET profile_id = NULL WHERE id = ?1", [world])?;
        let note = format!("{kit} in hex ({q}, {r})");
        audit::note(
            &tx,
            actor,
            "world.dungeon_place",
            &world.audit_target(),
            &note,
        )?;
        tx.commit()?;
        info!(world = %world, q, r, kit, %actor, "dungeon placed");
        Ok(())
    }

    /// The planted cells of `world`, a club's (migration 0040), in cell order.
    pub fn garden(&self, world: WorldId) -> Result<Vec<GardenRow>> {
        let mut statement = self.store.conn.prepare_cached(
            "SELECT x, y, z, entry FROM world_garden WHERE world_id = ?1 ORDER BY x, y, z",
        )?;
        let rows = statement
            .query_map([world], |row| {
                Ok(GardenRow {
                    pos: [row.get(0)?, row.get(1)?, row.get(2)?],
                    entry: row.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Writes `rows` as the whole garden of `world`, in one transaction.
    pub fn save_garden(&mut self, world: WorldId, rows: &[GardenRow]) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        put_garden(&tx, world, rows)?;
        tx.commit()?;
        Ok(())
    }

    /// The zones terraformed in `world` ([`Worlds::terraform`]), each hex's first terraform first.
    pub fn terraforms(&self, world: WorldId) -> Result<Vec<TerraformRow>> {
        let mut statement = self.store.conn.prepare_cached(
            "SELECT q, r, objective, imported FROM world_terraforms WHERE world_id = ?1 ORDER BY seq",
        )?;
        let rows = statement
            .query_map([world], |row| {
                Ok(TerraformRow {
                    q: row.get(0)?,
                    r: row.get(1)?,
                    objective: row.get(2)?,
                    imported: row.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// `account`'s terraform of the hex of `row` in `world`, a club's, with the item rows it is
    /// given in the same transaction. Those are the terraformer's take, `filled` and `emptied`
    /// as [`crate::Items`] writes them. A crash keeps both or neither.
    pub fn terraform(
        &mut self,
        world: WorldId,
        account: AccountId,
        row: &TerraformRow,
        (filled, emptied): (&[ItemRow], &[(u32, u32)]),
    ) -> Result<()> {
        if row.objective.is_empty() || row.objective.len() > 128 {
            return Err(StoreError::InvalidInput(
                "an objective is 1 to 128 bytes".into(),
            ));
        }
        let tx = self.store.conn.transaction()?;
        let found = load_world(&tx, world)?;
        if !matches!(found.kind, WorldKind::Club) {
            return Err(StoreError::InvalidInput(format!(
                "world {world} is a {} world; only a club's world is terraformed",
                found.kind
            )));
        }
        let TerraformRow {
            q, r, objective, ..
        } = row;
        tx.execute(
            "INSERT INTO world_terraforms (world_id, q, r, objective, seq, terraformed_at)
             VALUES (?1, ?2, ?3, ?4,
                 (SELECT coalesce(max(seq), 0) + 1 FROM world_terraforms WHERE world_id = ?1), ?5)
             ON CONFLICT (world_id, q, r) DO UPDATE
                 SET objective = excluded.objective, terraformed_at = excluded.terraformed_at,
                     imported = 0",
            params![world, q, r, objective, Ts(ts::now())],
        )?;
        tx.execute("UPDATE worlds SET profile_id = NULL WHERE id = ?1", [world])?;
        crate::items::write(&tx, account, filled, emptied, crate::ItemSource::World)?;
        let note = format!("hex ({q}, {r}) to {objective}, by account:{account}");
        let target = world.audit_target();
        audit::note(&tx, Actor::server(), "world.terraform", &target, &note)?;
        tx.commit()?;
        info!(world = %world, q, r, %account, "zone terraformed");
        Ok(())
    }

    /// The map columns of the recorded ground of `world`, by origin; none for a made one.
    pub fn ground_columns(&self, world: WorldId) -> Result<Vec<GroundColumn>> {
        let mut statement = self.store.conn.prepare_cached(
            "SELECT x, z, data FROM world_ground_columns WHERE world_id = ?1 ORDER BY x, z",
        )?;
        let rows = statement
            .query_map([world], |row| {
                Ok(GroundColumn {
                    origin: [row.get(0)?, row.get(1)?],
                    data: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Gives the club's world `world` the recorded world `new` in place of all it holds, in one
    /// transaction: its ground, terraformed zones, block edits, objects with what they hold, garden
    /// and killed residents. Unless `replace`, a world with an edit or an object is refused. Returns
    /// how many of those went. Audited as `world.import`.
    pub fn import_ground(
        &mut self,
        actor: Actor,
        world: WorldId,
        new: &NewGround<'_>,
        replace: bool,
    ) -> Result<WorldReset> {
        let tx = self.store.conn.transaction()?;
        let found = load_world(&tx, world)?;
        if found.kind != WorldKind::Club {
            return Err(StoreError::InvalidInput(format!(
                "world {world} is a {} world; only a club's world takes a recorded one",
                found.kind
            )));
        }
        let gone = discard_edits(&tx, world)?;
        if !replace && (gone.chunks, gone.objects) != (0, 0) {
            return Err(StoreError::InvalidInput(format!(
                "world {world} holds {} edited chunk(s) and {} object(s), which would be lost",
                gone.chunks, gone.objects
            )));
        }
        for table in [
            "world_terraforms",
            "world_ground_columns",
            "world_grounds",
            "dead_residents",
        ] {
            tx.execute(&format!("DELETE FROM {table} WHERE world_id = ?1"), [world])?;
        }
        let now = Ts(ts::now());
        let ImportedGround { seed, spawn } = new.ground;
        tx.execute(
            "INSERT INTO world_grounds (world_id, seed, spawn_x, spawn_y, spawn_z, imported_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![world, seed, spawn[0], spawn[1], spawn[2], now],
        )?;
        for GroundColumn { origin, data } in new.columns {
            tx.prepare_cached(
                "INSERT INTO world_ground_columns (world_id, x, z, data) VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![world, origin[0], origin[1], data])?;
        }
        for (seq, row) in new.terraforms.iter().enumerate() {
            tx.execute(
                "INSERT INTO world_terraforms
                     (world_id, q, r, objective, seq, terraformed_at, imported)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1)",
                params![world, row.q, row.r, row.objective, seq as i64 + 1, now],
            )?;
        }
        for object in new.objects {
            crate::objects::insert(&tx, world, object)?;
        }
        tx.execute("UPDATE worlds SET profile_id = NULL WHERE id = ?1", [world])?;
        let note = format!(
            "{} column(s), {} zone(s) and {} object(s) in place of {} edited chunk(s) and {} object(s)",
            new.columns.len(),
            new.terraforms.len(),
            new.objects.len(),
            gone.chunks,
            gone.objects
        );
        audit::note(&tx, actor, "world.import", &world.audit_target(), &note)?;
        tx.commit()?;
        info!(world = %world, %actor, "recorded world imported");
        Ok(gone)
    }

    /// The tower kits' marked arrivals ([`Worlds::mark_arrival`]), by kit.
    pub fn arrivals(&self) -> Result<Vec<TowerArrival>> {
        let mut statement = self
            .store
            .conn
            .prepare_cached("SELECT kit, piece, x, y, z FROM tower_arrivals ORDER BY kit")?;
        let rows = statement
            .query_map([], |row| {
                Ok(TowerArrival {
                    kit: row.get(0)?,
                    piece: row.get(1)?,
                    cell: [row.get(2)?, row.get(3)?, row.get(4)?],
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Marks `row` as its kit's arrival, in place of one marked before, with `note` in the audit
    /// row. Audited as `tower.arrival_mark`.
    pub fn mark_arrival(&mut self, actor: Actor, row: &TowerArrival, note: &str) -> Result<()> {
        let named = |name: &str| (1..=64).contains(&name.len());
        if !named(&row.kit) || !named(&row.piece) {
            return Err(StoreError::InvalidInput(
                "a kit's and a piece's names are 1 to 64 bytes".into(),
            ));
        }
        let tx = self.store.conn.transaction()?;
        let [x, y, z] = row.cell;
        tx.execute(
            "INSERT INTO tower_arrivals (kit, piece, x, y, z, marked_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (kit) DO UPDATE SET piece = excluded.piece, x = excluded.x, y = excluded.y,
             z = excluded.z, marked_at = excluded.marked_at",
            params![row.kit, row.piece, x, y, z, Ts(ts::now())],
        )?;
        let note = format!("{note}: {row}");
        let record = AuditRecord {
            action: "tower.arrival_mark",
            note: Some(&note),
            ..AuditRecord::default()
        };
        audit::append(&tx, actor, &record)?;
        tx.commit()?;
        info!(kit = row.kit, %actor, "tower arrival marked");
        Ok(())
    }

    /// Drops `kit`'s marked arrival, with `note` in the audit row; whether it had one. Audited as
    /// `tower.arrival_drop`.
    pub fn drop_arrival(&mut self, actor: Actor, kit: &str, note: &str) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        if tx.execute("DELETE FROM tower_arrivals WHERE kit = ?1", [kit])? == 0 {
            return Ok(false);
        }
        let note = format!("{note}: {kit}");
        let record = AuditRecord {
            action: "tower.arrival_drop",
            note: Some(&note),
            ..AuditRecord::default()
        };
        audit::append(&tx, actor, &record)?;
        tx.commit()?;
        info!(kit, %actor, "tower arrival dropped");
        Ok(true)
    }

    /// Turns PvP on or off for `world`, with `note` in the audit row (who asked, for a chat command
    /// the server carries out). Returns whether it changed; an unchanged switch writes no audit
    /// row. Audited as `world.pvp`.
    pub fn set_pvp(
        &mut self,
        actor: Actor,
        world: WorldId,
        on: bool,
        note: Option<&str>,
    ) -> Result<bool> {
        let changed = self.switch(actor, world, ("pvp", |row| row.pvp), on, note)?;
        if changed {
            info!(world = %world, on, %actor, "world PvP switched");
        }
        Ok(changed)
    }

    /// Turns the official protection of `world` on or off ([`World::protection`]), with `note` in
    /// the audit row (who asked, for a chat command the server carries out). Returns whether it
    /// changed; an unchanged switch writes no audit row. Audited as `world.protection`.
    pub fn set_protection(
        &mut self,
        actor: Actor,
        world: WorldId,
        on: bool,
        note: Option<&str>,
    ) -> Result<bool> {
        let changed = self.switch(actor, world, ("protection", |row| row.protection), on, note)?;
        if changed {
            info!(world = %world, on, %actor, "world protection switched");
        }
        Ok(changed)
    }

    /// Sets `world`'s switch, its column and its value in a [`World`], to `on`, audited as
    /// `world.<column>` with the note `<column> on|off` and `note`; whether it changed.
    fn switch(
        &mut self,
        actor: Actor,
        world: WorldId,
        (column, current): (&str, fn(&World) -> bool),
        on: bool,
        note: Option<&str>,
    ) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        if current(&load_world(&tx, world)?) == on {
            return Ok(false);
        }
        tx.execute(
            &format!("UPDATE worlds SET {column} = ?1 WHERE id = ?2"),
            params![on, world],
        )?;
        let state = format!("{column} {}", if on { "on" } else { "off" });
        let note = match note {
            Some(note) => format!("{state}; {note}"),
            None => state,
        };
        let action = format!("world.{column}");
        audit::note(&tx, actor, &action, &world.audit_target(), &note)?;
        tx.commit()?;
        Ok(true)
    }

    /// Defines a protected area. Audited as `world.protect`.
    pub fn protect(
        &mut self,
        actor: Actor,
        world: WorldId,
        bounds: Aabb,
        label: Option<&str>,
    ) -> Result<AreaId> {
        let tx = self.store.conn.transaction()?;
        load_world(&tx, world)?;
        let [min_x, min_y, min_z] = bounds.min();
        let [max_x, max_y, max_z] = bounds.max();
        tx.execute(
            "INSERT INTO protected_areas (world_id, min_x, min_y, min_z, max_x, max_y, max_z, label, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![world, min_x, min_y, min_z, max_x, max_y, max_z, label, Ts(ts::now())],
        )?;
        let area = AreaId(tx.last_insert_rowid());
        let note = area_note(area, &bounds, label);
        audit::note(&tx, actor, "world.protect", &world.audit_target(), &note)?;
        tx.commit()?;
        info!(world = %world, area = %area, %bounds, %actor, "protected area defined");
        Ok(area)
    }

    /// Removes a protected area and returns it. Audited as `world.unprotect`.
    pub fn unprotect(&mut self, actor: Actor, area: AreaId) -> Result<ProtectedArea> {
        let tx = self.store.conn.transaction()?;
        let removed = get_area(&tx, area)?.ok_or(StoreError::AreaNotFound(area))?;
        tx.execute("DELETE FROM protected_areas WHERE id = ?1", [area])?;
        let note = area_note(area, &removed.bounds, removed.label.as_deref());
        audit::note(
            &tx,
            actor,
            "world.unprotect",
            &removed.world_id.audit_target(),
            &note,
        )?;
        tx.commit()?;
        info!(world = %removed.world_id, area = %area, %actor, "protected area removed");
        Ok(removed)
    }

    /// Protected areas of a world, ordered by id.
    pub fn protected_areas(&self, world: WorldId) -> Result<Vec<ProtectedArea>> {
        load_world(&self.store.conn, world)?;
        let mut stmt = self.store.conn.prepare(&format!(
            "SELECT {AREA_COLUMNS} FROM protected_areas WHERE world_id = ?1 ORDER BY id"
        ))?;
        Ok(stmt
            .query_map([world], area_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Whether the block at `(x, y, z)` lies inside any protected area of the world.
    pub fn is_protected(&self, world: WorldId, x: i32, y: i32, z: i32) -> Result<bool> {
        load_world(&self.store.conn, world)?;
        Ok(self.store.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM protected_areas WHERE world_id = ?1
                 AND ?2 BETWEEN min_x AND max_x AND ?3 BETWEEN min_y AND max_y AND ?4 BETWEEN min_z AND max_z)",
            params![world, x, y, z],
            |row| row.get(0),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_rejects_inverted_boxes() {
        assert!(Aabb::new([0, 0, 0], [0, 0, 0]).is_ok());
        assert_eq!(
            Aabb::new([1, 0, 0], [0, 5, 5]),
            Err(InvalidAabb {
                min: [1, 0, 0],
                max: [0, 5, 5]
            })
        );
        assert!(Aabb::new([0, 6, 0], [5, 5, 5]).is_err());
        assert!(Aabb::new([0, 0, 6], [5, 5, 5]).is_err());
    }

    #[test]
    fn from_corners_normalises() {
        let aabb = Aabb::from_corners([10, -2, 3], [-1, 4, 3]);
        assert_eq!(aabb.min(), [-1, -2, 3]);
        assert_eq!(aabb.max(), [10, 4, 3]);
    }

    #[test]
    fn contains_is_inclusive_on_every_face() {
        let aabb = Aabb::new([-5, 0, 10], [5, 3, 20]).unwrap();
        for (x, y, z) in [(-5, 0, 10), (5, 3, 20), (0, 1, 15), (-5, 3, 20), (5, 0, 10)] {
            assert!(aabb.contains(x, y, z), "({x},{y},{z}) should be inside");
        }
        for (x, y, z) in [
            (-6, 0, 10),
            (6, 0, 10),
            (0, -1, 15),
            (0, 4, 15),
            (0, 1, 9),
            (0, 1, 21),
        ] {
            assert!(!aabb.contains(x, y, z), "({x},{y},{z}) should be outside");
        }
        let point = Aabb::new([7, 7, 7], [7, 7, 7]).unwrap();
        assert!(point.contains(7, 7, 7));
        assert!(!point.contains(7, 7, 8));
    }

    #[test]
    fn intersects_counts_touching_faces() {
        let a = Aabb::new([0, 0, 0], [10, 10, 10]).unwrap();
        let touching = Aabb::new([10, 0, 0], [20, 10, 10]).unwrap();
        let apart = Aabb::new([11, 0, 0], [20, 10, 10]).unwrap();
        let inside = Aabb::new([2, 2, 2], [3, 3, 3]).unwrap();
        let apart_on_z = Aabb::new([0, 0, 11], [10, 10, 12]).unwrap();
        assert!(a.intersects(&touching) && touching.intersects(&a));
        assert!(!a.intersects(&apart) && !apart.intersects(&a));
        assert!(a.intersects(&inside) && inside.intersects(&a));
        assert!(!a.intersects(&apart_on_z));
    }

    #[test]
    fn display_shows_inclusive_range() {
        let aabb = Aabb::new([-1, 0, 1], [2, 3, 4]).unwrap();
        assert_eq!(aabb.to_string(), "(-1,0,1)..=(2,3,4)");
    }
}

#[cfg(test)]
mod placed_dungeon_tests {
    use crate::{Actor, NewWorld, PlacedDungeonRow, Store, WorldKind};

    #[test]
    fn placed_dungeon_kept_and_replaced() {
        let mut store = Store::open_in_memory().unwrap();
        let world = store
            .worlds()
            .create(
                Actor::server(),
                &NewWorld {
                    seed: Some(5),
                    ..NewWorld::new("wild", WorldKind::Adventure)
                },
            )
            .unwrap()
            .id;
        let mut worlds = store.worlds();
        worlds
            .place_dungeon(Actor::server(), world, 2, -3, "lair")
            .unwrap();
        worlds
            .place_dungeon(Actor::server(), world, 2, -3, "catacomb")
            .unwrap();
        worlds
            .place_dungeon(Actor::server(), world, -1, 0, "lair")
            .unwrap();
        assert_eq!(
            worlds.placed_dungeons(world).unwrap(),
            [
                PlacedDungeonRow {
                    q: -1,
                    r: 0,
                    kit: "lair".into()
                },
                PlacedDungeonRow {
                    q: 2,
                    r: -3,
                    kit: "catacomb".into()
                },
            ]
        );
        assert!(
            worlds
                .place_dungeon(Actor::server(), world, 0, 0, "")
                .is_err()
        );
        worlds.regenerate(Actor::server(), world, 9, None).unwrap();
        assert!(worlds.placed_dungeons(world).unwrap().is_empty());
    }

    #[test]
    fn regen_drops_old_terrain_settings() {
        let mut store = Store::open_in_memory().unwrap();
        let world = store
            .worlds()
            .create(
                Actor::server(),
                &NewWorld {
                    seed: Some(5),
                    profile_id: Some("adventure/5 old".into()),
                    ..NewWorld::new("wild", WorldKind::Adventure)
                },
            )
            .unwrap()
            .id;
        let mut worlds = store.worlds();
        let profile = |worlds: &super::Worlds<'_>| worlds.get(world).unwrap().unwrap().profile_id;
        worlds.set_profile(world, "adventure/7 now").unwrap();
        assert_eq!(profile(&worlds).as_deref(), Some("adventure/7 now"));
        worlds.regenerate(Actor::server(), world, 9, None).unwrap();
        assert_eq!(profile(&worlds), None);
        worlds.set_profile(world, "adventure/7 seed 9").unwrap();
        worlds
            .place_dungeon(Actor::server(), world, 2, -3, "lair")
            .unwrap();
        assert_eq!(profile(&worlds), None);
        assert!(matches!(
            worlds.set_profile(crate::WorldId(404), "x"),
            Err(crate::StoreError::WorldNotFound(_))
        ));
    }

    /// A recorded ground takes the place of all a club's world holds, in no other kind of world, and goes with it. A hex
    /// terraformed since is no longer the recording's.
    #[test]
    fn recorded_ground_replaces_a_clubs_world() {
        use crate::{
            AccountId, GroundColumn, ImportedGround, NewClub, NewGround, NewObject, TerraformRow,
        };

        let mut store = Store::open_in_memory().unwrap();
        let admin = Actor::Admin { uid: 1, pid: 1 };
        let account: AccountId = (store.accounts())
            .allow(admin, "900000000000601", Some("Zqa"))
            .unwrap()
            .id;
        let club = NewClub {
            name: "Zq".to_owned(),
            kind: 0,
            creator: account,
            primary: true,
            position: 0,
            joined_at: 1,
            template: 2,
        };
        let club = store.clubs().create(Actor::server(), &club).unwrap().club;
        let object = |x: i32| NewObject {
            path: "placeable/zq".to_owned(),
            pos: [x, 60, 0],
            rotation: 0,
            tilt: 0,
            owner: Some(account),
            item: None,
            made_in: None,
        };
        store.objects().place(club.world, &object(1)).unwrap();
        let ground = ImportedGround {
            seed: u32::MAX,
            spawn: [-5, 61, 7],
        };
        let columns = [GroundColumn {
            origin: [-16, 0],
            data: vec![1, 2, 3],
        }];
        let row = |q: i32, imported: bool| TerraformRow {
            q,
            r: 0,
            objective: "scenario/objective/home/zq".to_owned(),
            imported,
        };
        let zones = [row(1, true), row(0, true)];
        let objects = [object(2), object(3)];
        let new = NewGround {
            ground,
            columns: &columns,
            terraforms: &zones,
            objects: &objects,
        };
        let hub = (store.worlds())
            .create(admin, &NewWorld::new("hub", WorldKind::Hub))
            .unwrap();
        assert!((store.worlds().import_ground(admin, hub.id, &new, true)).is_err());
        assert!((store.worlds().import_ground(admin, club.world, &new, false)).is_err());
        assert_eq!(
            store.worlds().get(club.world).unwrap().unwrap().ground,
            None
        );
        assert_eq!(store.objects().list(club.world).unwrap().len(), 1);

        let gone = (store.worlds())
            .import_ground(admin, club.world, &new, true)
            .unwrap();
        assert_eq!((gone.chunks, gone.objects), (0, 1));
        let world = store.worlds().get(club.world).unwrap().unwrap();
        assert_eq!(world.ground, Some(ground));
        assert_eq!(store.worlds().ground_columns(club.world).unwrap(), columns);
        assert_eq!(store.worlds().terraforms(club.world).unwrap(), zones);
        assert_eq!(store.objects().list(club.world).unwrap().len(), 2);
        (store.worlds())
            .terraform(club.world, account, &row(1, false), (&[], &[]))
            .unwrap();
        let now = [row(1, false), row(0, true)];
        assert_eq!(store.worlds().terraforms(club.world).unwrap(), now);

        let disband = [crate::ClubChange::Disband { club: club.id }];
        (store.clubs())
            .write(Actor::server(), None, &disband)
            .unwrap();
        store.clubs().purge(admin, club.id).unwrap();
        assert_eq!(store.worlds().ground_columns(club.world).unwrap(), []);
    }
}
