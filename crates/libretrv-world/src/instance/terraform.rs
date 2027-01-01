//! A club's world's side of a terraform (`crate::terraform`): its zone's area, what stands in it,
//! and the zone made anew.

use std::collections::HashSet;
use std::time::Instant;

use libretrv_store::{ObjectId, Store};
use tracing::warn;

use super::Instance;
use crate::adventure::ORE_KIND;
use crate::club_world::{ClubTemplate, ClubZone};
use crate::clubs::SharedClubs;
use crate::columns::{PROTECTED_CELL_BIT, block_cell};
use crate::error::WorldError;
use crate::events::{Outgoing, SessionId};
use crate::geom::BlockPos;
use crate::terraform::{Area, is_fixture};
use crate::terrain::TerrainGenerator;
use crate::zones::Hex;

impl Instance {
    /// This world's template, a club's world's, with its terraformed zones.
    #[must_use]
    pub fn club_template(&self) -> Option<&ClubTemplate> {
        self.club.as_ref().map(|world| &world.template)
    }

    /// The book of this world's club, a club's world's.
    pub(crate) fn club_book(&self) -> Option<&SharedClubs> {
        self.club.as_ref().map(|world| &world.book)
    }

    /// The area of the hex `hex` of this world, a club's ([`Area::of`]).
    pub(crate) fn terraform_area(&self, hex: Hex) -> Option<Area> {
        let world = self.club.as_ref()?;
        Some(Area::of(&world.zones, hex, &self.config.bounds))
    }

    /// The objects whose cell is the zone of `area`'s, none of a cornerstone.
    fn objects_where(&self, area: &Area) -> impl Iterator<Item = &crate::objects::ObjectView> {
        let zones = self.club.as_ref().map(|world| &world.zones);
        (self.objects.values()).filter(move |object| {
            !object.is_fixture()
                && zones.is_some_and(|zones| area.holds(zones, object.cell.x, object.cell.z))
        })
    }

    /// Whether a club fixture stands in the zone of `area`: a fixture object ([`is_fixture`]), or
    /// one its club placed (a stamped blueprint) whose origin or any block is in the zone: it may stand
    /// over the border of two.
    pub(crate) fn fixture_in(&self, area: &Area) -> bool {
        if self
            .objects_where(area)
            .any(|object| is_fixture(&object.path))
        {
            return true;
        }
        let (Some(world), Some(club)) = (self.club.as_ref(), self.club()) else {
            return false;
        };
        let book = (world.book.read()).unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(found) = book.club(club) else {
            return false;
        };
        let mut places = (found.fixtures.owned.values()).filter_map(|owned| owned.place);
        let kept = |pos: &BlockPos| {
            let word = self.edits.word(*pos);
            word.is_some_and(|word| word & PROTECTED_CELL_BIT != 0)
                && area.holds(&world.zones, pos.x, pos.z)
        };
        places.any(|place| area.holds(&world.zones, place.at[0], place.at[2]))
            || (area.columns.iter())
                .any(|&origin| self.edits.positions_in_column(origin).iter().any(kept))
    }

    /// The placed objects in the zone of `area`.
    pub(crate) fn objects_in_zone(&self, area: &Area) -> Vec<ObjectId> {
        self.objects_where(area).map(|object| object.id).collect()
    }

    /// The terraform of `area`'s zone at `now` (`crate::Registry::terraformed`, its objects gone
    /// already). With `made`, its new zone and what makes the ground, the template and the zone grid
    /// take the zone, and the ground is that generator's from now on. Without, both stay, and what the ground gave
    /// doesn't grow again ([`Instance::ground_gives`]), as that costs nothing. The block edits whose column is
    /// the zone's go and are written at once. The area's flowed liquid goes, and what still feeds
    /// one runs again. The followers in the area come back under new ids.
    pub(crate) fn make_terraform(
        &mut self,
        store: &mut Store,
        made: Option<(ClubZone, Box<dyn TerrainGenerator>)>,
        area: &Area,
        now: Instant,
    ) -> Result<(Vec<Outgoing>, usize), WorldError> {
        // Off the ground they lie on, while it still stands.
        let flowed = self.unlay_ground(&area.columns);
        let given: HashSet<BlockPos> = match made {
            Some(_) => HashSet::new(),
            None => (area.columns.iter())
                .flat_map(|&origin| self.edits.positions_in_column(origin))
                .filter(|&pos| self.ground_gives(pos))
                .collect(),
        };
        let Some(world) = self.club.as_mut() else {
            return Ok((Vec::new(), 0));
        };
        if let Some((zone, generator)) = made {
            world.template.terraform(zone);
            world.zones = world.template.zone_grid(world.club);
            // The ground's settings are the new generator's (Instance::settle_profile).
            self.generator = generator;
            self.sim.spawn = self.generator.spawn();
            let profile = self.generator.profile_id();
            match store.worlds().set_profile(self.world.id, &profile) {
                Ok(()) => self.world.profile_id = Some(profile),
                Err(error) => {
                    warn!(world = %self.world.id, %error, "a terraformed world's settings are recorded at its next load")
                }
            }
        }
        let zones = &world.zones;
        let edited: Vec<BlockPos> = (area.columns.iter())
            .flat_map(|&origin| self.edits.positions_in_column(origin))
            .filter(|pos| area.holds(zones, pos.x, pos.z))
            .collect();
        let mut woken: Vec<BlockPos> = (flowed.into_iter())
            .filter(|pos| !area.holds(zones, pos.x, pos.z))
            .collect();
        for &pos in &edited {
            if given.contains(&pos) {
                self.edits.hollow(pos);
            } else {
                self.edits.remove(pos);
            }
            self.sim.pools.remove(pos);
        }
        // A neighbouring zone's flow in the area, and its liquids beside the new ground.
        let liquids = self.content.data.liquids();
        let wet = |&pos: &BlockPos| {
            let cell =
                (self.edits.get(pos)).and_then(|block| block_cell(&self.content.blocks, block));
            cell.is_some_and(|cell| liquids.wets(cell.kind))
        };
        let left = (area.columns.iter()).flat_map(|&origin| self.edits.positions_in_column(origin));
        woken.extend(left.filter(wet));
        let origin = self.flow.origin();
        self.wake_liquids(&woken, origin);
        // A sprout its old zone kept in the dark may have its light.
        self.club_garden.due = i64::MIN;
        let inside = |at: [f32; 3]| {
            let column = [at[0].floor() as i32, at[2].floor() as i32];
            let origin = column.map(|v| v.div_euclid(crate::COLUMN_EDGE) * crate::COLUMN_EDGE);
            area.columns.contains(&origin)
        };
        let events = self.sim.remake_followers_in(inside, now);
        Ok((events, edited.len()))
    }

    /// Whether the ground as it was made holds something at `pos` that gives more than its block: an ore or a plant.
    fn ground_gives(&self, pos: BlockPos) -> bool {
        let terrain = self.generator.columns();
        let made = terrain.and_then(|terrain| terrain.shown_cell(pos, false));
        let plants = &self.content.data.loot().blocks.plant_kinds;
        made.is_some_and(|cell| cell.kind == ORE_KIND || plants.contains(&cell.kind))
    }

    /// Each player with a column view, and the map columns of `area` it holds.
    pub(crate) fn area_holders(&self, area: &Area) -> Vec<(SessionId, Vec<[i32; 2]>)> {
        if !self.keeps_views() {
            return Vec::new();
        }
        let mut holders: Vec<(SessionId, Vec<[i32; 2]>)> = (self.sim.players.keys())
            .filter(|&&session| self.views.has_view(session))
            .map(|&session| {
                let held = (area.columns.iter())
                    .filter(|&&origin| self.views.holds(session, origin))
                    .copied()
                    .collect();
                (session, held)
            })
            .collect();
        holders.sort_unstable_by_key(|(session, _)| *session);
        holders
    }

    /// Of `origins`, what goes to the player of `session` at once (`crate::Registry::area_columns`):
    /// the columns the ground has made, which it holds from now on, then the objects in them.
    pub(crate) fn area_columns(
        &mut self,
        session: SessionId,
        origins: &mut Vec<[i32; 2]>,
    ) -> Vec<Outgoing> {
        if !self.keeps_views() || !self.views.has_view(session) {
            origins.clear();
            return Vec::new();
        }
        let terrain = self.generator.columns();
        let ready = |origin: &[i32; 2]| terrain.is_none_or(|terrain| terrain.is_ready(*origin));
        let (due, waiting): (Vec<[i32; 2]>, Vec<[i32; 2]>) =
            origins.iter().copied().partition(ready);
        if let Some(terrain) = terrain {
            terrain.warm(&waiting);
        }
        *origins = waiting;
        self.views.hold(session, &due);
        self.columns_shown(session, due)
    }
}
