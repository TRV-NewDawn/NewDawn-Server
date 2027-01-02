//! Terraforming a club's world: a terraformer turns one zone of it into the zone of its objective
//! (seen twice in a capture).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;
use std::time::Instant;

use libretrv_store::{Aabb, AccountId, Store, TerraformRow, WorldId};
use serde::Deserialize;
use tracing::{debug, info, warn};

use crate::club_world::{ClubTemplate, ClubZone};
use crate::clubs::{ClubId, Permission};
use crate::columns::COLUMN_EDGE;
use crate::error::WorldError;
use crate::events::{EntityId, Outgoing, SessionId};
use crate::inventory::ContainerKind;
use crate::registry::FlushReport;
use crate::worlds::Biome;
use crate::zones::{Hex, Placement, ZoneLayout, ZoneRule};

/// The path a terraformer's objective starts with (inst, the 33 terraformers); the rest is a
/// key of data/terraforming.yaml.
pub const OBJECTIVE_PREFIX: &str = "scenario/objective/home/";

/// What a terraform is stored with behind its objective since data/terraforming.yaml's rows have a
/// `now`. A zone stored without it keeps the ground that it was built on.
const NOW: &str = "#2";

/// The text a fixture in the zone refuses a terraform with, "A placed fixture is
/// blocking this terraform...". The server is assumed to send it.
pub const BLOCKED_BY_FIXTURE: &str = "$TerraformBlockedByFixture";

/// The text a rank without Terraform is refused with (inst, the client's own).
pub const BAD_PERMISSIONS: &str = "$TerraformBadPermissions";

/// The text a zone its player may not build in is refused with (`FUN_14029c530`, the client's own).
pub const ZONE_PERMISSIONS: &str = "$TerraformZonePermissions";

/// The text an objective trvd has no zone of is refused with. The server is assumed to send
/// it.
pub const INVALID_OBJECTIVE: &str = "$TerraformInvalidStylingObjective";

/// Why a terraform is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerraformRefusal {
    /// The player is in no world, or in one that is no club's world of template 2's land.
    NotTerraformable,
    /// Its rank in the world's club lacks Terraform.
    NoPermission,
    /// Its rank holds Terraform, yet not what the zone asks for
    /// ([`crate::clubs::Book::terraforms`]).
    NoZonePermission,
    /// The key names no hex of the world.
    NoZone,
    /// The player holds no such item where a use takes it, or it is no terraformer.
    NoTerraformer,
    /// The terraformer names an objective data/terraforming.yaml lacks.
    UnknownObjective,
    /// A club fixture stands in the zone.
    BlockedByFixture,
}

impl TerraformRefusal {
    /// The notice the player is shown, a text key of the install's (the texts); none for a
    /// request its own client never sends.
    #[must_use]
    pub fn notice(self) -> Option<&'static str> {
        match self {
            Self::NoPermission => Some(BAD_PERMISSIONS),
            Self::NoZonePermission => Some(ZONE_PERMISSIONS),
            Self::UnknownObjective => Some(INVALID_OBJECTIVE),
            Self::BlockedByFixture => Some(BLOCKED_BY_FIXTURE),
            Self::NotTerraformable | Self::NoZone | Self::NoTerraformer => None,
        }
    }
}

impl std::fmt::Display for TerraformRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotTerraformable => "not in a club's world that may be terraformed",
            Self::NoPermission => "the rank lacks Terraform",
            Self::NoZonePermission => "the player may not build in the zone",
            Self::NoZone => "no such zone",
            Self::NoTerraformer => "no such terraformer held",
            Self::UnknownObjective => "the terraformer's objective has no zone",
            Self::BlockedByFixture => "a club fixture stands in the zone",
        })
    }
}

impl std::error::Error for TerraformRefusal {}

/// A zone the player of a session may make anew ([`crate::Registry::zone_site`]).
#[derive(Debug, Clone)]
pub struct ZoneSite {
    /// Its world, a club's.
    pub world: WorldId,
    /// That world's club.
    pub club: ClubId,
    /// The player's account.
    pub account: AccountId,
    /// What it changes.
    pub area: Area,
}

/// A terraform the player of a session may make ([`crate::Registry::terraform_site`]).
#[derive(Debug, Clone)]
pub struct TerraformSite {
    /// Where.
    pub site: ZoneSite,
    /// The terraformer's container and slot.
    pub item: (ContainerKind, usize),
    /// The objective as it is stored: a terraformer's path and `NOW`.
    pub objective: String,
    /// The zone it makes, fixed on the hex picked.
    pub zone: ClubZone,
}

impl TerraformSite {
    /// Its store row.
    #[must_use]
    pub fn row(&self) -> TerraformRow {
        let Hex { q, r } = self.site.area.hex;
        TerraformRow {
            q,
            r,
            objective: self.objective.clone(),
            imported: false,
        }
    }
}

/// What a terraform made ([`crate::Registry::terraformed`]).
#[derive(Debug)]
pub struct Terraformed {
    /// The despawns of the objects that stood in the zone, and the followers there made anew.
    pub events: Vec<Outgoing>,
    /// The world's template now, with its terraformed zones.
    pub template: ClubTemplate,
    /// Each player of the world with a column view, and the area's map columns it holds.
    pub holders: Vec<(SessionId, Vec<[i32; 2]>)>,
    /// How many block edits and objects went.
    pub removed: (usize, usize),
}

/// The block columns a terraform of one hex changes, and the map columns that hold them
/// ([`Area::of`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Area {
    /// The zone's hex.
    pub hex: Hex,
    /// The map columns' origins, nearest the hex's site first: those that hold a block column of
    /// the zone, and those within data/terraforming.yaml's `area_margin` blocks of them, which the
    /// zone's border blend reaches (data/terraforming.yaml), within the world's bounds.
    pub columns: Vec<[i32; 2]>,
}

impl Area {
    /// The area of `hex` in a world of the zone grid `zones` within `bounds`.
    #[must_use]
    pub fn of(zones: &ZoneLayout, hex: Hex, bounds: &Aabb) -> Self {
        const STEP: i32 = 4;
        let size = zones.hex_size();
        let centre = hex.centre(size);
        let span = |axis: usize| {
            let low = (centre[axis] - 2.0 * size[axis]).floor() as i32;
            let high = (centre[axis] + 2.0 * size[axis]).ceil() as i32;
            (low.div_euclid(COLUMN_EDGE)..=high.div_euclid(COLUMN_EDGE)).map(|at| at * COLUMN_EDGE)
        };
        let mut cell = BTreeSet::new();
        for ox in span(0) {
            for oz in span(1) {
                let samples = (0..COLUMN_EDGE / STEP).flat_map(|i| {
                    (0..COLUMN_EDGE / STEP).map(move |j| [ox + STEP * i + 2, oz + STEP * j + 2])
                });
                if samples
                    .into_iter()
                    .any(|[x, z]| holds_block(zones, hex, x, z))
                {
                    cell.insert([ox, oz]);
                }
            }
        }
        let ring = (table().area_margin + COLUMN_EDGE - 1).div_euclid(COLUMN_EDGE);
        let (min, max) = (bounds.min(), bounds.max());
        let within = |[ox, oz]: [i32; 2]| {
            ox + COLUMN_EDGE > min[0] && ox <= max[0] && oz + COLUMN_EDGE > min[2] && oz <= max[2]
        };
        let mut columns: BTreeSet<[i32; 2]> = BTreeSet::new();
        for &[ox, oz] in &cell {
            for dx in -ring..=ring {
                for dz in -ring..=ring {
                    let origin = [ox + dx * COLUMN_EDGE, oz + dz * COLUMN_EDGE];
                    if within(origin) {
                        columns.insert(origin);
                    }
                }
            }
        }
        let site = zones.site(hex);
        let away = |[ox, oz]: [i32; 2]| {
            let (dx, dz) = (ox as f32 + 8.0 - site[0], oz as f32 + 8.0 - site[1]);
            dx * dx + dz * dz
        };
        let mut columns: Vec<[i32; 2]> = columns.into_iter().collect();
        columns.sort_by(|a, b| away(*a).total_cmp(&away(*b)).then(a.cmp(b)));
        Self { hex, columns }
    }

    /// Whether the block column `(x, z)` is the zone's ([`Area::of`]).
    #[must_use]
    pub fn holds(&self, zones: &ZoneLayout, x: i32, z: i32) -> bool {
        holds_block(zones, self.hex, x, z)
    }
}

/// Whether the block column `(x, z)`'s warped cell is `hex`.
fn holds_block(zones: &ZoneLayout, hex: Hex, x: i32, z: i32) -> bool {
    zones.warped_cell_at(x as f32 + 0.5, z as f32 + 0.5) == hex
}

/// The zone of the objective `path` (a terraformer's, [`OBJECTIVE_PREFIX`] and a key of
/// data/terraforming.yaml, ASCII case ignored) fixed on `hex`, with its ground of today behind
/// `NOW`; `None` for an objective the data lacks.
#[must_use]
pub fn zone(path: &str, hex: Hex) -> Option<ClubZone> {
    let (path, is_now) = match path.strip_suffix(NOW) {
        Some(path) => (path, true),
        None => (path, false),
    };
    let key = path.strip_prefix(OBJECTIVE_PREFIX)?.to_ascii_lowercase();
    let zone = &table().objectives.get(&key)?[usize::from(is_now)];
    Some(ClubZone {
        rule: ZoneRule::new(Placement::Fixed, hex.q, hex.r),
        ..*zone
    })
}

/// The zones of a world's stored terraforms ([`zone`]), in their order; a row whose objective the
/// data lacks now is left out, with a warning (its hex keeps the zone it had before).
#[must_use]
pub fn zones_of(rows: &[TerraformRow]) -> Vec<ClubZone> {
    (rows.iter())
        .filter_map(|row| {
            let made = zone(&row.objective, Hex::new(row.q, row.r));
            if made.is_none() {
                warn!(q = row.q, r = row.r, objective = %row.objective, "a terraformed zone of an objective the data lacks; left out");
            }
            made
        })
        .collect()
}

/// Every objective path data/terraforming.yaml holds a zone of.
pub fn objectives() -> impl Iterator<Item = String> {
    (table().objectives.keys()).map(|key| format!("{OBJECTIVE_PREFIX}{key}"))
}

/// Whether the object of prefab `path` is a club fixture, which a terraform of its zone refuses
/// to destroy (data/terraforming.yaml `fixture_prefix`).
#[must_use]
pub fn is_fixture(path: &str) -> bool {
    path.starts_with(&table().fixture_prefix)
}

/// data/terraforming.yaml, read.
struct Table {
    /// Each objective's zone on the origin hex, by its key, lower case: as it was first, and as it
    /// is now.
    objectives: BTreeMap<String, [ClubZone; 2]>,
    fixture_prefix: String,
    area_margin: i32,
}

/// data/terraforming.yaml.
const TERRAFORMING_YAML: &str = include_str!("../../../data/terraforming.yaml");

/// data/terraforming.yaml's rows (its header comment).
fn table() -> &'static Table {
    static TABLE: LazyLock<Table> = LazyLock::new(|| {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct File {
            objectives: BTreeMap<String, Row>,
            fixture_prefix: String,
            area_margin: i32,
        }
        let file: File = serde_norway::from_str(TERRAFORMING_YAML)
            .unwrap_or_else(|error| panic!("terraforming.yaml: {error}"));
        let objectives = (file.objectives.into_iter())
            .map(|(key, row)| (key.to_ascii_lowercase(), row.zones()))
            .collect();
        Table {
            objectives,
            fixture_prefix: file.fixture_prefix,
            area_margin: file.area_margin.max(0),
        }
    });
    &TABLE
}

/// The ground an objective has now, in place of the one its row had first.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Now {
    /// Its biome, if that changed.
    ground: Option<Biome>,
    /// The biome path it is of, if that isn't its biome's own ([`ClubZone::land`]).
    land: Option<String>,
}

/// An objective's row of data/terraforming.yaml.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    ground: Biome,
    now: Option<Now>,
    name: Option<String>,
    path: Option<String>,
    music: Option<String>,
    lighting: Option<String>,
    #[serde(default)]
    layers: Vec<String>,
    #[serde(default)]
    loot: Vec<String>,
    colour: Option<u32>,
    sprite: Option<i32>,
    on_map: Option<bool>,
    effects: Option<String>,
    clouds: Option<String>,
}

/// Every zone a terraform makes holds f22 2 (every terraformed zone).
const F22: i32 = 2;

impl Row {
    /// Its zones on the origin hex: as it was first, and as it is now.
    fn zones(self) -> [ClubZone; 2] {
        let mut now = self.clone();
        let Now { ground, land } = now.now.take().unwrap_or(Now {
            ground: None,
            land: None,
        });
        now.ground = ground.unwrap_or(now.ground);
        let land = land.map(|land| -> &'static str { Box::leak(land.into_boxed_str()) });
        let now = ClubZone { land, ..now.zone() };
        [self.zone(), now]
    }

    /// Its zone on the origin hex: an observed template's fields, or its ground's look (the file's
    /// header). Its strings live as long as the table.
    fn zone(self) -> ClubZone {
        let leak = |text: String| -> &'static str { Box::leak(text.into_boxed_str()) };
        let list = |items: Vec<String>| -> &'static [&'static str] {
            Box::leak(
                items
                    .into_iter()
                    .map(leak)
                    .collect::<Vec<_>>()
                    .into_boxed_slice(),
            )
        };
        let look = &self.ground.row().look;
        let sea = self.ground == Biome::Sea;
        let observed = self.path.is_some();
        let pick = |own: Option<String>, ours: &str| leak(own.unwrap_or_else(|| ours.to_owned()));
        ClubZone {
            rule: ZoneRule::new(Placement::Fixed, 0, 0),
            name: pick(self.name, &look.objective),
            path: pick(self.path, &format!("biome/{}", self.ground)),
            music: pick(self.music, &look.music),
            lighting: pick(self.lighting, &look.lighting),
            dungeon_list: "",
            layers: list(self.layers),
            loot: list(self.loot),
            colour: self
                .colour
                .unwrap_or(if observed { 0 } else { look.colour }),
            sprite: self.sprite.unwrap_or(if sea && !observed { 4 } else { 0 }),
            on_map: self.on_map.unwrap_or(observed || !sea),
            effects: match (observed, self.effects) {
                (_, Some(effects)) => leak(effects),
                (true, None) => "",
                (false, None) => leak(look.weather.clone().unwrap_or_default()),
            },
            clouds: match (observed, self.clouds) {
                (_, Some(clouds)) => leak(clouds),
                (true, None) => "",
                (false, None) => leak(look.clouds.clone().unwrap_or_default()),
            },
            f22: F22,
            key: "",
            ground: Some(self.ground),
            land: None,
        }
    }
}

impl crate::Registry {
    /// Whether the player of `session` may make the zone `key` (`(r << 16) | (q & 0xFFFF)`) of its
    /// world anew: its rank holds Terraform, and it may build there.
    pub fn zone_site(&self, session: SessionId, key: u32) -> Result<ZoneSite, TerraformRefusal> {
        let refused = TerraformRefusal::NotTerraformable;
        let (world, instance) = self.located(session).map_err(|_| refused)?;
        let account = (instance.player_state(session)).map(|player| player.account);
        let (Some(account), Some(club)) = (account, instance.club()) else {
            return Err(refused);
        };
        let template = instance.club_template().ok_or(refused)?;
        if !template.terraformable() {
            return Err(refused);
        }
        let (permitted, builds) = instance.club_book().map_or((false, false), |book| {
            let book = book
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let permitted = book.has(club, account, Permission::Terraform);
            (permitted, book.terraforms(club, account, key))
        });
        if !permitted {
            return Err(TerraformRefusal::NoPermission);
        }
        if !builds {
            return Err(TerraformRefusal::NoZonePermission);
        }
        let hex = Hex::from_key(key);
        let area = (crate::club_world::holds_zone(key))
            .then(|| instance.terraform_area(hex))
            .flatten()
            .filter(|area| !area.columns.is_empty())
            .ok_or(TerraformRefusal::NoZone)?;
        if instance.fixture_in(&area) {
            return Err(TerraformRefusal::BlockedByFixture);
        }
        Ok(ZoneSite {
            world,
            club,
            account,
            area,
        })
    }

    /// Whether the player of `session` may terraform the zone `key` of its world with its item
    /// `item` now ([`crate::Registry::zone_site`]): the terraform it would make.
    pub fn terraform_site(
        &self,
        session: SessionId,
        item: i64,
        key: u32,
    ) -> Result<TerraformSite, TerraformRefusal> {
        let site = self.zone_site(session, key)?;
        let inventory = (self.inventory(session)).ok_or(TerraformRefusal::NotTerraformable)?;
        let held = u64::try_from(item).ok().map(EntityId);
        let (kind, at, slot) = held
            .and_then(|item| inventory.usable(item))
            .ok_or(TerraformRefusal::NoTerraformer)?;
        let def = self.content().items.get(&slot.item.prefab);
        let objective = (def.and_then(|def| def.terraform.as_ref()))
            .map(|objective| format!("{objective}{NOW}"))
            .ok_or(TerraformRefusal::NoTerraformer)?;
        let zone = zone(&objective, site.area.hex).ok_or(TerraformRefusal::UnknownObjective)?;
        Ok(TerraformSite {
            site,
            item: (kind, at),
            objective,
            zone,
        })
    }

    /// Makes the zone of `site` anew at `now`, as `zone`, stored already with its item's take
    /// (`libretrv_store::Worlds::terraform`), or as it was made first when that is none. The
    /// world's template takes the zone, and its ground is made from the world's stored terraforms.
    /// The block edits and the objects whose column is the zone's go from the store and the world.
    /// A store that refuses an object, one holding items, keeps it, as does a trade post in use.
    /// The followers in its area come back under new ids.
    pub fn terraformed(
        &mut self,
        store: &mut Store,
        site: &ZoneSite,
        zone: Option<ClubZone>,
        now: Instant,
    ) -> Result<Terraformed, WorldError> {
        let world = site.world;
        let gone = || WorldError::UnknownWorld(world);
        let made = match zone {
            Some(zone) => {
                let row = self.instance(world).ok_or_else(gone)?.world().clone();
                let rows = store.worlds().terraforms(world)?;
                let laid = crate::registry::laid_of(store, &row)?;
                let setup = self.setup_of(&crate::WorldSpec {
                    terraformed: &rows,
                    laid: &laid,
                    ..crate::WorldSpec::of_row(&row)
                })?;
                Some((zone, setup.generator))
            }
            None => None,
        };
        // A chest's emptied slots go first, so that the store sees it empty (crate::chests).
        if let Some(error) = self.write_chests(store) {
            return Err(error);
        }
        let standing = self
            .instance(world)
            .ok_or_else(gone)?
            .objects_in_zone(&site.area);
        let mut events = Vec::new();
        let mut objects = 0;
        for id in standing {
            // A post in use stays until its trades end (crate::trade).
            let instance = self.instance(world).ok_or_else(gone)?;
            let entity = instance.object(id).and_then(|object| object.entity);
            if entity.is_some_and(|post| self.post_in_use(post)) {
                continue;
            }
            if let Err(error) = store.objects().remove(id) {
                warn!(world = %world, object = %id, %error, "an object in a terraformed zone stays");
                continue;
            }
            self.chests.forget(id);
            let instance = self.instance_mut(world).ok_or_else(gone)?;
            events.extend(
                instance
                    .take_object(id)
                    .into_iter()
                    .flat_map(|(_, gone)| gone),
            );
            objects += 1;
        }
        let instance = self.instance_mut(world).ok_or_else(gone)?;
        let (followers, edits) = instance.make_terraform(store, made, &site.area, now)?;
        events.extend(followers);
        let template = instance.club_template().cloned().ok_or_else(gone)?;
        let holders = instance.area_holders(&site.area);
        let Hex { q, r } = site.area.hex;
        info!(world = %world, q, r, edits, objects, columns = site.area.columns.len(), "a club's zone made anew");
        let mut failure = None;
        self.write_ground(
            store,
            world,
            None,
            &mut FlushReport::default(),
            &mut failure,
        );
        if let Some(error) = failure {
            warn!(world = %world, %error, "a terraformed zone's edits wait for the next flush");
        }
        Ok(Terraformed {
            events,
            template,
            holders,
            removed: (edits, objects),
        })
    }

    /// Of `origins`, the map columns the player of `session` is sent at once, as its world's ground
    /// makes them now (a terraform's [`Area`]). First [`crate::WorldEvent::ColumnsDue`] of those
    /// the ground pool has made, then the objects in them, those taken from `origins`. The pool
    /// makes the others, which stay.
    pub fn area_columns(
        &mut self,
        session: SessionId,
        origins: &mut Vec<[i32; 2]>,
    ) -> Vec<Outgoing> {
        match self.located_mut(session) {
            Ok(instance) => instance.area_columns(session, origins),
            Err(_) => {
                debug!(session = %session, "a terraform's columns for a player gone; dropped");
                origins.clear();
                Vec::new()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a club built on a zone stands on the ground it was built on: a stored zone has the
    /// ground its objective had then.
    #[test]
    fn a_stored_zone_keeps_its_ground() {
        let stored = |objective: &str| {
            let objective = format!("{OBJECTIVE_PREFIX}{objective}");
            let zone = zone(&objective, Hex::ORIGIN).unwrap();
            (zone.ground.unwrap(), zone.land, zone.name)
        };
        let lot = "$Objective_TabulaRasa";
        assert_eq!(stored("parkinglot"), (Biome::Peaceful, None, lot));
        let now = stored("ParkingLot#2");
        assert_eq!(now, (Biome::Peaceful, Some("parkinglot"), lot));
        // Every `land` is a row of the ground's files, or the zone would have its biome's own.
        for zone in table().objectives.values().map(|[_, now]| now) {
            let Some(land) = zone.land else { continue };
            assert_eq!(Biome::of_official_path(land), zone.ground, "{land}");
            let has = crate::adventure::has_land(zone.ground.unwrap(), land);
            assert!(has, "{land}");
        }
    }
}
