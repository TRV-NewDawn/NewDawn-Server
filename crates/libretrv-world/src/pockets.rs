//! Pockets: where an owner's other builds stand beside its cornerstone.
//!
//! An owner's selected slot stands on the plot it claimed, its home. Its other slots may stand in
//! the same world too, each on a lot of its own in the world's outermost corner, which nothing else
//! uses. Such a place is a [`Space`] of its own: open air around one lot. Only the server takes
//! anybody from one space into another (`Instance::take_across`); a plain move that ends in
//! another is refused (`Instance::step_player`). The columns of a pocket, and what happens in it,
//! go to those in it alone.
//!
//! Who is in a pocket still counts as standing outside, at `Player::outside`, for all the world
//! does around its players: its mobs, its residents, its fog, its zones. Blocks, reach and hits go
//! by where it is.

use std::collections::BTreeMap;
use std::time::Instant;

use libretrv_store::{Aabb, AccountId};
use tracing::{debug, info};

use crate::columns::{COLUMN_EDGE, COLUMN_HEIGHT};
use crate::cornerstone::{BAND_ABOVE, Content, PlacedCornerstone, PlotSpec};
use crate::error::{CornerstoneRejection, WorldError};
use crate::events::{BlockChange, EntityId, Outgoing, SessionId, WorldEvent};
use crate::geom::{BlockPos, Position};
use crate::guard;
use crate::instance::{Instance, Player, Sim};
use crate::objects::ObjectView;

/// The corner's edge, in blocks.
const CORNER: i32 = 2048;

/// A place's edge, in blocks: a player's circle of columns reaches 192, but only its own place's
/// go to it, and no mob or shot of one reaches the next.
const PLACE: i32 = 128;

/// The places along each axis of the corner.
const ACROSS: i32 = CORNER / PLACE;

/// How many builds can stand in the pockets of one world: each of 64 players' four other slots.
pub const PLACES: usize = (ACROSS * ACROSS) as usize;

/// Where a place's lot lies in it, on both axes.
const LOT_AT: i32 = 4 * COLUMN_EDGE;

/// The floors a build shows whole over: the lowest its base stays over the world's bottom with, the
/// highest its band stays in the column with.
const FLOORS: (i32, i32) = (crate::adventure::LOT_DEPTH, COLUMN_HEIGHT - BAND_ABOVE);

/// The part of a world a place belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Space {
    /// The world itself.
    World,
    /// The place of this number in the hidden corner, below [`PLACES`].
    Pocket(u8),
}

/// The hidden corner of a world whose plots take cornerstones: its 2,048 outermost blocks along
/// x and z.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Corner {
    /// Its least x and z.
    min: [i32; 2],
}

impl Corner {
    /// The corner of a world of `bounds`; `None` for one too small to spare it, whose corner would
    /// reach nearer than its own edge to the world's middle, or that isn't a column high.
    #[must_use]
    pub fn of(bounds: &Aabb) -> Option<Self> {
        let (low, high) = (bounds.min(), bounds.max());
        let tall = low[1] <= 0 && high[1] >= COLUMN_HEIGHT - 1;
        let min = [high[0], high[2]].map(|v| v.saturating_add(1) - CORNER);
        let fits = |v: i32| v >= CORNER && v % PLACE == 0;
        (tall && min.into_iter().all(fits)).then_some(Self { min })
    }

    /// The space of the block column `(x, z)`. What lies past the world's edge there is its last
    /// places'.
    #[must_use]
    pub fn space_of(&self, x: i32, z: i32) -> Space {
        let [px, pz] = [x.saturating_sub(self.min[0]), z.saturating_sub(self.min[1])];
        if px < 0 || pz < 0 {
            return Space::World;
        }
        let [px, pz] = [px, pz].map(|v| (v / PLACE).min(ACROSS - 1));
        // Below 256.
        Space::Pocket((pz * ACROSS + px) as u8)
    }

    /// The column of the lot of the place `place`.
    #[must_use]
    pub fn lot(&self, place: u8) -> [i32; 2] {
        let place = i32::from(place);
        let at = [place % ACROSS, place / ACROSS].map(|v| v * PLACE + LOT_AT);
        [self.min[0] + at[0], self.min[1] + at[1]]
    }

    /// The lot of the place `place` for a pocket of the home `home`: facing as it does and as high,
    /// so that what leads from one to the other is a plain shift, unless some of a build would lie
    /// under the world or over it there.
    #[must_use]
    pub fn plot(&self, place: u8, home: &PlotSpec) -> PlotSpec {
        PlotSpec {
            origin: self.lot(place),
            floor: home.floor.clamp(FLOORS.0, FLOORS.1),
            facing: home.facing,
        }
    }
}

/// The cell or place `event` happens at, where it says one.
fn place_of(event: &WorldEvent) -> Option<[f32; 3]> {
    use WorldEvent as E;
    let cell = |pos: &BlockPos| Some([pos.x as f32, pos.y as f32, pos.z as f32]);
    match event {
        E::BlocksChanged(changes) => cell(&changes.first()?.pos),
        E::PlantsChanged(plants) | E::PlantsWatered(plants) | E::PlantsHarvested(plants) => {
            cell(&plants.first()?.0)
        }
        E::BlockDamaged { pos, .. } | E::BlockWornOut { pos, .. } | E::BlockRegrown { pos, .. } => {
            cell(pos)
        }
        E::ObjectPlaced(object) => cell(&object.cell),
        E::PlotShown(plot) => Some(plot.spec.stand()),
        E::TinyOffered { machine, .. } => Some(machine.at),
        E::PropSpawned { position, .. }
        | E::LootItemSpawned { position, .. }
        | E::TownPortalOpened { position, .. }
        | E::AllyMoved { position, .. } => Some(*position),
        E::BulletFired { origin, .. } => Some(*origin),
        E::MobSpawned(view) => Some(view.position),
        E::AllySpawned(view) => Some(view.position),
        E::AbilityEntitySpawned(view) => Some(view.position),
        E::MinionSpawned(view) => Some(view.position),
        E::LootSpawned(cube) => Some(cube.at.to_array()),
        E::TombstoneShown { tombstone, .. } => Some(tombstone.position),
        _ => None,
    }
}

/// Whether `event` takes something from sight.
fn goes(event: &WorldEvent) -> bool {
    use WorldEvent as E;
    matches!(
        event,
        E::PlayerDespawned { .. }
            | E::ObjectRemoved { .. }
            | E::PlotGone { .. }
            | E::PropRemoved { .. }
            | E::MobRemoved { .. }
            | E::TownPortalClosed { .. }
            | E::TombstoneGone { .. }
            | E::AllyGone { .. }
            | E::AbilityEntityGone { .. }
            | E::LootGone { .. }
    )
}

/// The entity `event` is about, where that is a player or something a player cast or holds.
fn subject(event: &WorldEvent) -> Option<EntityId> {
    use WorldEvent as E;
    Some(match event {
        E::PlayerSpawned(view) => view.entity,
        E::PlayerMoved { entity, .. }
        | E::ClassChanged { entity, .. }
        | E::HealthRegenerated { entity, .. }
        | E::RespawnAllowed { entity }
        | E::RespawnHeld { entity }
        | E::PlayerRespawned { entity, .. }
        | E::PlayerTaken { entity, .. }
        | E::FuelChanged { entity, .. }
        | E::FuelDropped { entity, .. } => *entity,
        E::PlayerHurt { victim, .. }
        | E::PlayerDied { victim, .. }
        | E::Knockout { victim, .. } => *victim,
        E::Healed { target, .. } => *target,
        E::ObjectiveChanged { player, .. }
        | E::QuestCompleted { player, .. }
        | E::DungeonCompleted { player }
        | E::ExperienceGained { player, .. }
        | E::LiquidChanged { player, .. }
        | E::InventoryChanged { player, .. }
        | E::Deconstructed { player, .. }
        | E::EquipmentChanged { player, .. }
        | E::StatsChanged { player, .. }
        | E::PowerRankChanged { player, .. }
        | E::EffectStatsChanged { player, .. }
        | E::InteractionStarted { player, .. }
        | E::InteractionEnded { player }
        | E::InteractionCancelled { player, .. }
        | E::DashAimed { player, .. }
        | E::DashLeapt { player, .. }
        | E::FishingState { player, .. }
        | E::LureSpawned { player, .. }
        | E::FishingCancelled { player }
        | E::FishCaught { player, .. }
        | E::EnergySet { player, .. }
        | E::NChargeSet { player, .. }
        | E::SaveRearmed { player }
        | E::CooldownStarted { player, .. }
        | E::CooldownChanged { player, .. }
        | E::CooldownCompleted { player, .. }
        | E::PlayerResized { player, .. }
        | E::PlayerHeadResized { player, .. }
        | E::MagicFindTriggered { player }
        | E::BoxUsed { player, .. }
        | E::ConsumableUsed { player, .. }
        | E::CraftStarted { player, .. }
        | E::Crafted { player, .. }
        | E::EscrowPost { player, .. } => *player,
        E::LootCollected(cube) => cube.owner,
        E::LootPickedUp { collector, .. } => *collector,
        E::TradePost { post, .. } | E::TradeEnded { post, .. } => *post,
        event => return crate::instance::about(event),
    })
}

impl Player {
    /// Where it counts as standing for all the world does around its players: where it is, or for
    /// one in a pocket where it went in.
    pub(crate) fn outside(&self) -> Position {
        self.entered_from.unwrap_or(self.position)
    }
}

impl Sim {
    /// The space `at` belongs to.
    pub(crate) fn space_at(&self, [x, _, z]: [f32; 3]) -> Space {
        let corner = self.corner.filter(|_| x.is_finite() && z.is_finite());
        // A conversion past the range stops at its end.
        corner.map_or(Space::World, |corner| {
            corner.space_of(x.floor() as i32, z.floor() as i32)
        })
    }

    /// Where `player` counts as standing for what is at `at`: in its own pocket where it is, for
    /// everything else outside.
    pub(crate) fn feet_for(&self, player: &Player, at: [f32; 3]) -> [f32; 3] {
        match self.space_at(at) {
            Space::World => player.outside().to_array(),
            Space::Pocket(_) => player.position.to_array(),
        }
    }

    /// The place in the world's own ground whose zone, level and biome `at` has: its own, or for one
    /// in a pocket its owner's home's.
    pub(crate) fn ground_place(&self, at: [f32; 3]) -> [f32; 3] {
        let home = match self.space_at(at) {
            Space::World => None,
            Space::Pocket(place) => self.homes.get(&place),
        };
        home.copied().unwrap_or(at)
    }

    /// Whether the player of `session` is in the space `space`, or may look into it: the world
    /// itself is everybody's.
    pub(crate) fn sees_into(&self, session: SessionId, space: Space) -> bool {
        let there = |player: &Player| self.space_at(player.position.to_array()) == space;
        space == Space::World || self.players.get(&session).is_some_and(there)
    }

    /// Whether `event` may be told to the player of `session`: what happens in a pocket goes to
    /// those in it. What goes from sight is told to whom it was addressed, who saw it.
    pub(crate) fn tells(&self, session: SessionId, event: &WorldEvent) -> bool {
        if self.homes.is_empty() || goes(event) {
            return true;
        }
        let of = |id: EntityId| {
            let player = self.player_of(id);
            let place = self.ents.place.get(&id);
            (player.map(|(_, player)| player.position.to_array())).or(place.map(|place| place.at))
        };
        let at = place_of(event).or_else(|| of(subject(event)?));
        at.is_none_or(|at| self.sees_into(session, self.space_at(at)))
    }
}

/// How far from a lot who was in its pockets is put out: beside it, then farther and to its sides.
const BESIDE: [(f32, f32); 9] = [
    (1.5, 0.0),
    (1.5, 3.0),
    (1.5, -3.0),
    (3.5, 0.0),
    (3.5, 6.0),
    (3.5, -6.0),
    (6.5, 0.0),
    (6.5, 6.0),
    (6.5, -6.0),
];

/// How far over and under a lot's floor the ground beside it is looked for.
const LOOK: i32 = 24;

impl Instance {
    /// The space the cell `pos` belongs to.
    pub(crate) fn space_of(&self, pos: BlockPos) -> Space {
        let corner = self.sim.corner;
        corner.map_or(Space::World, |corner| corner.space_of(pos.x, pos.z))
    }

    /// Whether the block column `(x, z)` is the world's own ground, not the hidden corner's air.
    pub(crate) fn is_ground(&self, x: i32, z: i32) -> bool {
        self.space_of(BlockPos::new(x, 0, z)) == Space::World
    }

    /// Whether the block column `(x, z)` is ground the world's generator makes, not a recorded column
    /// ([`crate::laid`]) either: only there does what it grows stand.
    pub(crate) fn is_made(&self, x: i32, z: i32) -> bool {
        let origin = crate::column_origin(x, z);
        let set = self.generator.columns().and_then(crate::ColumnTerrain::set);
        self.is_ground(x, z) && set.is_none_or(|set| set.column(origin).is_none())
    }

    /// Whether `pos` lies in the hidden corner off every standing pocket's lot: open air, where
    /// nothing is built, placed or flows.
    pub(crate) fn is_void(&self, pos: BlockPos) -> bool {
        self.space_of(pos) != Space::World && self.lot_at(pos).is_none()
    }

    /// `event`, which happens at `cell`, for every player present, or, where that is in a pocket,
    /// for those in it that hold its column.
    pub(crate) fn to_space(&self, cell: BlockPos, event: &WorldEvent) -> Vec<Outgoing> {
        match self.space_of(cell) {
            Space::World => self.to_all(event),
            Space::Pocket(_) => self.to_holders(cell, event),
        }
    }

    /// [`WorldEvent::BlocksChanged`] of `changes` for every player present but `except`, of those in
    /// a pocket for who holds its column: a batch may have cells of several spaces.
    pub(crate) fn tell_cells(
        &self,
        changes: Vec<BlockChange>,
        except: Option<SessionId>,
    ) -> Vec<Outgoing> {
        let mut spaces: BTreeMap<Space, Vec<BlockChange>> = BTreeMap::new();
        for change in changes {
            let space = self.space_of(change.pos);
            spaces.entry(space).or_default().push(change);
        }
        let mut told = Vec::new();
        for changes in spaces.into_values() {
            let cell = changes[0].pos;
            told.extend(self.to_space(cell, &WorldEvent::BlocksChanged(changes)));
        }
        told.retain(|told| Some(told.to) != except);
        told
    }

    /// Whether `a` and `b` lie in one space.
    #[must_use]
    pub fn same_space(&self, a: [f32; 3], b: [f32; 3]) -> bool {
        self.sim.space_at(a) == self.sim.space_at(b)
    }

    /// Whether a plain move takes the player of `session` to `to`: not into another space.
    pub(crate) fn stays(&self, player: &Player, to: Position) -> bool {
        self.sim.space_at(player.position.to_array()) == self.sim.space_at(to.to_array())
    }

    /// Takes the player of `session` to `to`, in whatever space that is: the one way from one into
    /// another. In a pocket it counts as standing where it was before it went into any. Who saw it
    /// and doesn't now is told it is gone, who does now is shown it, and so is it the others.
    /// Whoever calls this tells its client ([`WorldEvent::PlayerTaken`]).
    pub(crate) fn take_across(
        &mut self,
        session: SessionId,
        to: Position,
        now: Instant,
    ) -> Vec<Outgoing> {
        let Some(player) = self.sim.players.get(&session) else {
            return Vec::new();
        };
        let from = self.sim.space_at(player.position.to_array());
        let into = self.sim.space_at(to.to_array());
        let outside = player.outside();
        let told = if from == into {
            Vec::new()
        } else {
            self.told_gone(session, from, into, now)
        };
        let Some(player) = self.sim.players.get_mut(&session) else {
            return Vec::new();
        };
        player.entered_from = (into != Space::World).then_some(outside);
        player.position = to;
        player.velocity = [0.0; 3];
        player.moved_at = None;
        player.footing = crate::void_rescue::Footing {
            stood: Some(to),
            ..player.footing
        };
        if from == into {
            return told;
        }
        debug!(world = %self.id(), %session, ?from, ?into, "a player changes its space");
        self.hold_far(session);
        let mut events = told;
        events.extend(self.shown_anew(session, from, into, now));
        events
    }

    /// The columns the player of `session` holds apart from its circle: its pocket's lot, when its
    /// client knows portals and so keeps the columns outside. Any other client drops what is far
    /// from it, so that its circle goes along.
    fn hold_far(&mut self, session: SessionId) {
        let Some(player) = self.sim.players.get(&session).filter(|p| p.portals) else {
            return;
        };
        let far = match (
            self.sim.corner,
            self.sim.space_at(player.position.to_array()),
        ) {
            (Some(corner), Space::Pocket(place)) => vec![corner.lot(place)],
            _ => Vec::new(),
        };
        self.views.set_far(session, far);
    }

    /// Where the circle of columns of `player` at `at` lies ([`Instance::hold_far`]).
    pub(crate) fn stream_centre(&self, player: &Player, at: Position) -> Position {
        if player.portals && self.sim.space_at(at.to_array()) != Space::World {
            player.outside()
        } else {
            at
        }
    }

    /// The pairs of the player of `session` and another, first who sees and then who is seen, that
    /// see each other in one of the spaces `there` and not in `gone`, as it goes from one to the
    /// other.
    fn pairs(&self, session: SessionId, there: Space, gone: Space) -> Vec<(SessionId, SessionId)> {
        let mut pairs = Vec::new();
        for (&other, player) in &self.sim.players {
            let its = self.sim.space_at(player.position.to_array());
            if other == session {
                continue;
            }
            let sees = |mine: Space, theirs: Space| theirs == Space::World || mine == theirs;
            if sees(its, there) && !sees(its, gone) {
                pairs.push((other, session));
            }
            if sees(there, its) && !sees(gone, its) {
                pairs.push((session, other));
            }
        }
        pairs
    }

    /// What the player of `session` and the others are told as gone as it goes from the space
    /// `from` into `into`: called before it goes.
    fn told_gone(
        &self,
        session: SessionId,
        from: Space,
        into: Space,
        now: Instant,
    ) -> Vec<Outgoing> {
        let mut events = Vec::new();
        for (to, of) in self.pairs(session, from, into) {
            let Some(player) = self.sim.players.get(&of) else {
                continue;
            };
            for ally in player.followers() {
                if let Some(position) = self.sim.at(ally, now) {
                    events.push(Outgoing::new(to, WorldEvent::AllyGone { ally, position }));
                }
            }
            let entity = player.entity;
            events.push(Outgoing::new(to, WorldEvent::PlayerDespawned { entity }));
        }
        events
    }

    /// What the player of `session` and the others are shown of each other as it came from the
    /// space `from` into `into`: called once it is there.
    fn shown_anew(
        &self,
        session: SessionId,
        from: Space,
        into: Space,
        now: Instant,
    ) -> Vec<Outgoing> {
        let mut events = Vec::new();
        for (to, of) in self.pairs(session, into, from) {
            let Some(player) = self.sim.players.get(&of) else {
                continue;
            };
            events.push(Outgoing::new(to, WorldEvent::PlayerSpawned(player.view())));
            let of_it: Vec<EntityId> = player.followers().chain([player.entity]).collect();
            let shown = (self.shown_player_effects(to).into_iter())
                .chain(self.sim.show_allies(to, now))
                .filter(|shown| {
                    let ally = match &shown.event {
                        WorldEvent::AllySpawned(view) => Some(view.ally),
                        WorldEvent::AllyMoved { ally, .. } => Some(*ally),
                        event => subject(event),
                    };
                    ally.is_some_and(|id| of_it.contains(&id))
                });
            events.extend(shown);
        }
        events
    }

    /// Before the plot of the pocket whose place holds `at`, on the floor of its lot.
    pub(crate) fn pocket_plate(&self, at: BlockPos) -> Option<Position> {
        let Space::Pocket(place) = self.space_of(at) else {
            return None;
        };
        let [x, z] = self.sim.corner?.lot(place);
        let [x, y, z] = self.plots.at(BlockPos::new(x, 0, z))?.spec.stand();
        Some(Position::new(x, y, z))
    }

    /// Where who comes into the pocket on the lot of `spec` stands: before its plot, else the free
    /// place on ground nearest to it.
    fn landing(&self, spec: &PlotSpec) -> Position {
        let [x, y, z] = spec.stand();
        let plate = Position::new(x, y, z);
        let open = self.is_open();
        let free = |at: Position| {
            let head = Position::new(at.x, at.y + 1.0, at.z).block();
            let cell = head.and_then(|head| self.cell_at(head, open));
            let clear = !cell.is_some_and(|cell| crate::block_kinds::collides(cell.kind));
            clear && self.stands_at(at)
        };
        if free(plate) {
            return plate;
        }
        let [ox, oz] = spec.origin;
        let heights = (spec.floor - LOOK).max(1)..(spec.floor + BAND_ABOVE).min(COLUMN_HEIGHT - 1);
        let cells = heights.flat_map(|y| {
            (0..COLUMN_EDGE)
                .flat_map(move |dx| (0..COLUMN_EDGE).map(move |dz| [ox + dx, y, oz + dz]))
        });
        let centres =
            cells.map(|[x, y, z]| Position::new(x as f32 + 0.5, y as f32, z as f32 + 0.5));
        let away = |at: &Position| at.distance_squared(plate);
        let near = centres.filter(|&at| free(at));
        near.min_by(|a, b| away(a).total_cmp(&away(b)))
            .unwrap_or(plate)
    }

    /// Beside the lot of `spec`, at its plot's side: where who was in its pockets is put out, on
    /// ground and off every lot, else the world's spawn.
    fn beside(&self, spec: &PlotSpec) -> Position {
        let [x, y, z] = spec.stand();
        let spots = BESIDE.iter().flat_map(|&(out, along)| {
            let [dx, dz] = match spec.facing & 3 {
                0 => [along, -out],
                1 => [-out, along],
                2 => [along, out],
                _ => [out, along],
            };
            let heights = (0..=LOOK).flat_map(|d| [d, -d]);
            heights.map(move |dy| Position::new(x + dx, y + dy as f32, z + dz))
        });
        let open = self.is_open();
        let mut free = spots.filter(|&at| {
            let head = Position::new(at.x, at.y + 1.0, at.z).block();
            let clear = head.is_some_and(|head| {
                self.lot_at(head).is_none()
                    && !(self.cell_at(head, open))
                        .is_some_and(|cell| crate::block_kinds::collides(cell.kind))
            });
            clear && self.stands_at(at)
        });
        free.next().unwrap_or_else(|| self.spawn())
    }

    /// Puts out whoever is in the pocket `place` of the home of `home`, at `now`: beside that lot,
    /// protected as after a respawn.
    fn put_out(&mut self, place: u8, home: &PlotSpec, now: Instant) -> Vec<Outgoing> {
        let inside: Vec<SessionId> = (self.sim.players.iter())
            .filter(|(_, player)| {
                self.sim.space_at(player.position.to_array()) == Space::Pocket(place)
            })
            .map(|(&session, _)| session)
            .collect();
        if inside.is_empty() {
            return Vec::new();
        }
        let to = self.beside(home);
        let content = std::sync::Arc::clone(self.content());
        let protection = &content.data.tuning().combat.respawn_protection;
        let mut events = Vec::new();
        for session in inside {
            events.extend(self.take_across(session, to, now));
            let Some(entity) = self.player_state(session).map(|player| player.entity) else {
                continue;
            };
            let taken = WorldEvent::PlayerTaken { entity, spawn: to };
            events.push(Outgoing::new(session, taken));
            let who = (entity, crate::effects::NO_CASTER, None);
            events.extend(self.apply_effect(who, protection, crate::effects::Via::Applier, now));
        }
        events
    }

    /// Stands `content`, a build of `owner`, whose player is `entity`, in a free pocket of the
    /// plot it claimed: ready at once, its things and its garden alive. Nobody is told: nobody is
    /// in it. Its number.
    pub(crate) fn stand_pocket(
        &mut self,
        (owner, entity): (AccountId, EntityId),
        content: Content,
        now: Instant,
    ) -> Result<u8, WorldError> {
        let slot = content.settings.slot;
        let home = (self.plots.home(owner)).ok_or(CornerstoneRejection::NotPlaced)?;
        let corner = (self.sim.corner).ok_or(CornerstoneRejection::NoRoom)?;
        // Below 256.
        let place = (0..PLACES as u16)
            .map(|place| place as u8)
            .find(|place| !self.sim.homes.contains_key(place));
        let place = place.ok_or(CornerstoneRejection::NoRoom)?;
        if self.plots.of(owner, slot).is_some() {
            return Err(CornerstoneRejection::Standing(slot).into());
        }
        let spec = corner.plot(place, &home.spec);
        let outside = home.spec.stand();
        let id = self.sim.ids.next();
        let permit =
            guard::pocket_permit(owner, entity, id, spec).ok_or(CornerstoneRejection::NoRoom)?;
        let build = PlacedCornerstone::standing(
            permit,
            content,
            self.generator.ground(),
            &self.sim.ids,
            now,
        );
        let fixtures: Vec<ObjectView> = build.fixture_views().collect();
        if !self.plots.stand_in_pocket(id, spec, build) {
            return Err(CornerstoneRejection::Standing(slot).into());
        }
        self.sim.homes.insert(place, outside);
        for fixture in fixtures {
            // Nobody holds its column.
            self.add_object(fixture);
        }
        self.wake_lot(id);
        info!(world = %self.id(), account = %owner, slot, place, "a slot stands in a pocket");
        Ok(place)
    }

    /// The pocket `owner`'s build of `slot` stands in, and its lot.
    pub(crate) fn pocket_of(&self, owner: AccountId, slot: u8) -> Option<(u8, PlotSpec)> {
        let plot = self.plots.of(owner, slot).filter(|plot| plot.pocket)?;
        let [x, z] = plot.spec.origin;
        match self.space_of(BlockPos::new(x, 0, z)) {
            Space::Pocket(place) => Some((place, plot.spec)),
            Space::World => None,
        }
    }

    /// Takes `owner`'s build of `slot` out of its pocket: its things are told gone to those in it,
    /// who are put out, and its place is free. `None` where it stands in none.
    pub(crate) fn take_pocket(
        &mut self,
        owner: AccountId,
        slot: u8,
        now: Instant,
    ) -> Option<(PlacedCornerstone, Vec<Outgoing>)> {
        let (place, spec) = self.pocket_of(owner, slot)?;
        let home = self.plots.home(owner).map(|home| home.spec);
        let [x, z] = spec.origin;
        let cell = BlockPos::new(x, spec.floor, z);
        let (_, _) = self.unlay_column(spec.origin);
        let plot = self.plots.of(owner, slot)?.id;
        let gone = WorldEvent::PlotGone {
            plot,
            at: spec.stand(),
        };
        let mut events = self.to_holders(cell, &gone);
        let build = self.plots.of(owner, slot)?.cornerstone.as_deref()?;
        let things: Vec<ObjectView> = build.fixture_views().collect();
        let upkeep: Vec<ObjectView> = build.upkeep_views(&self.content().blocks).collect();
        for upkeep in upkeep {
            events.extend(self.upkeep_gone(&upkeep));
        }
        // Off its lot first, or its things would be taken from the build with their objects.
        let (_, build) = self.plots.take(owner, slot)?;
        for thing in things {
            if let Some((_, gone)) = self.take_object(thing.id) {
                events.extend(gone);
            }
        }
        let before = home.unwrap_or(spec);
        events.extend(self.put_out(place, &before, now));
        // Loot that waits there for a full bag waits beside the home's lot.
        let beside = self.beside(&before);
        let sim = &self.sim;
        let there = |at: Position| sim.space_at(at.to_array()) == Space::Pocket(place);
        for (at, cube) in self.loot.carry(there, beside) {
            events.extend(self.to_all(&WorldEvent::LootGone {
                cube: cube.cube,
                at,
            }));
            events.extend(self.to_all(&WorldEvent::LootSpawned(Box::new(cube))));
        }
        self.sim.homes.remove(&place);
        self.views.forget(spec.origin);
        info!(world = %self.id(), account = %owner, slot, place, "a pocket closed");
        Some((build, events))
    }
}

impl crate::Registry {
    /// Takes the player of `session` into the pocket of `owner`'s build of `slot` in its world, at
    /// `now`: before its plot, or the nearest free place on its lot. Where it is now; its client is
    /// not told by these events.
    pub fn enter_pocket(
        &mut self,
        session: SessionId,
        owner: AccountId,
        slot: u8,
        now: Instant,
    ) -> Result<(Position, Vec<Outgoing>), WorldError> {
        let instance = self.located_mut(session)?;
        let (_, lot) = (instance.pocket_of(owner, slot)).ok_or(CornerstoneRejection::NotPlaced)?;
        let to = instance.landing(&lot);
        Ok((to, instance.take_across(session, to, now)))
    }

    /// Takes the player of `session` out of the pocket it is in, at `now`: to where it went in from,
    /// or beside the home's lot when it can't stand there any more. Where it is now, as
    /// [`crate::Registry::enter_pocket`]; `None` for one in no pocket.
    pub fn leave_pocket(
        &mut self,
        session: SessionId,
        now: Instant,
    ) -> Result<Option<(Position, Vec<Outgoing>)>, WorldError> {
        let instance = self.located_mut(session)?;
        let player = (instance.player_state(session)).ok_or(WorldError::UnknownSession(session))?;
        let Some(from) = player.entered_from else {
            return Ok(None);
        };
        let at = player.position.block();
        let owner = at
            .and_then(|at| instance.plots.at(at)?.cornerstone.as_deref())
            .map(PlacedCornerstone::owner);
        let home = owner.and_then(|owner| Some(instance.plots.home(owner)?.spec));
        let to = if instance.stands_at(from) {
            from
        } else {
            home.map_or_else(|| instance.spawn(), |home| instance.beside(&home))
        };
        Ok(Some((to, instance.take_across(session, to, now))))
    }

    /// Whether a pocket stands in any world.
    #[must_use]
    pub fn has_pockets(&self) -> bool {
        (self.instances()).any(|instance| !instance.sim.homes.is_empty())
    }

    /// Whether `event` may be told to the player of `to`: what happens in a pocket goes to those
    /// in it.
    #[must_use]
    pub fn tells(&self, to: SessionId, event: &WorldEvent) -> bool {
        let instance = self.located(to).ok();
        instance.is_none_or(|(_, instance)| instance.sim.tells(to, event))
    }

    /// Whether the player of `to` sees the player of `other` in its world: one in a pocket is seen
    /// by those in it.
    #[must_use]
    pub fn sees(&self, to: SessionId, other: SessionId) -> bool {
        let Ok((_, instance)) = self.located(to) else {
            return true;
        };
        let other = (instance.player_state(other)).filter(|_| !instance.sim.homes.is_empty());
        other.is_none_or(|other| {
            let space = instance.sim.space_at(other.position.to_array());
            instance.sim.sees_into(to, space)
        })
    }

    /// Whether `at` is in the space the player of `session` is in, which a plain move doesn't
    /// leave; `true` for no player.
    #[must_use]
    pub fn in_reach(&self, session: SessionId, at: Position) -> bool {
        let player = self.located(session).ok();
        let player = player.and_then(|(_, i)| Some((i, i.player_state(session)?)));
        player.is_none_or(|(instance, player)| instance.stays(player, at))
    }

    /// Where the player of `session` is.
    #[must_use]
    pub fn place_of(&self, session: SessionId) -> Option<Position> {
        let (_, instance) = self.located(session).ok()?;
        Some(instance.player_state(session)?.position)
    }

    /// Where the player of `session` counts as standing for all the world does around it: where it
    /// is, or for one in a pocket where it went in.
    #[must_use]
    pub fn outside_of(&self, session: SessionId) -> Option<Position> {
        let (_, instance) = self.located(session).ok()?;
        Some(instance.player_state(session)?.outside())
    }

    /// The player of `session` was sent `TeleportTo (to)` by the server, out of the pocket it is
    /// in: it is there now, and everybody is told (`Instance::take_across`). Nothing where that is
    /// in its own space, whose moves its client makes. `None`, and nothing done, for a place in a
    /// pocket it isn't in: nothing but [`crate::Registry::enter_pocket`] takes a player there.
    pub fn follow_teleport(
        &mut self,
        session: SessionId,
        to: Position,
        now: Instant,
    ) -> Option<Vec<Outgoing>> {
        if self.in_reach(session, to) {
            return Some(Vec::new());
        }
        let instance = self.located_mut(session).ok()?;
        (instance.sim.space_at(to.to_array()) == Space::World)
            .then(|| instance.take_across(session, to, now))
    }
}

#[cfg(test)]
mod numbers;
#[cfg(test)]
mod row;

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use libretrv_content::tables::{Prefab, Prefabs, TOWN_PORTAL_COMPONENT, prefab_key};
    use libretrv_store::Store;

    use super::*;
    use crate::ability_entities::EntitySpawn;
    use crate::data::Data;
    use crate::test_rig::{account, class, flat_hub, palette, registry};
    use crate::{BlockCatalog, ClassCatalog, MobSeed, PlayerSeed, Registry, WorldContent};

    const POTION: &str = "townportal_spawn";
    const ALICE: SessionId = SessionId(1);
    const BOB: SessionId = SessionId(2);
    const HOME: PlotSpec = PlotSpec {
        origin: [512, 512],
        floor: crate::provisional::FLAT_SURFACE_Y + 1,
        facing: 0,
    };

    /// A wide hub with Alice and Bob beside her home, and her slot 1 in a pocket, which she is in.
    fn pocketed() -> (Store, Registry, Instant) {
        let mut store = Store::open_in_memory().unwrap();
        let blocks = BlockCatalog::from_palette(&palette()).unwrap();
        let classes = ClassCatalog::from_classes(&[class("knight")]).unwrap();
        let potion = Prefab {
            path: prefab_key(POTION),
            components: vec![0x2E, TOWN_PORTAL_COMPONENT],
            town_portal: Some(90.0),
            ..Prefab::default()
        };
        let content = WorldContent::new(blocks, classes);
        let content = Arc::new(content.with_prefabs(Prefabs::from_prefabs([potion])));
        let mut flat = flat_hub(&content.blocks);
        flat.hub.config.bounds = Aabb::from_corners([-4096, 0, -4096], [4095, 255, 4095]);
        flat.hub.config.plots = vec![HOME];
        let mut registry = registry(content, flat);
        let hub = registry.ensure_hub(&mut store).unwrap();
        let accounts = [1, 2].map(|session| account(&mut store, session));
        let [x, y, z] = HOME.stand();
        for (session, account) in [ALICE, BOB].into_iter().zip(accounts) {
            (registry.join(&mut store, hub, session, PlayerSeed::new(account))).unwrap();
            let beside = Position::new(x, y, z - 2.0);
            registry
                .move_player(session, beside, Default::default(), [0.0; 3])
                .unwrap();
        }
        let now = Instant::now();
        let plot = registry.instance(hub).unwrap().plots().next().unwrap().id;
        registry.claim_plot(&mut store, ALICE, plot, now).unwrap();
        (registry.stand_pocket(&mut store, accounts[0], 1, now)).unwrap();
        (registry.enter_pocket(ALICE, accounts[0], 1, now)).unwrap();
        (store, registry, now)
    }

    /// The Origin Portal Potion opens nothing in a pocket: its way back would let anybody in.
    #[test]
    fn the_origin_potion_does_nothing_in_a_pocket() {
        let (_, mut registry, now) = pocketed();
        for (session, opened) in [(ALICE, 0), (BOB, 2)] {
            let thrower = registry.player(session).unwrap();
            let (thrower, at) = (thrower.entity, thrower.position.to_array());
            let (_, instance) = registry.located(session).unwrap();
            let world = instance.id();
            let instance = registry.instance_mut(world).unwrap();
            let (sim, blocks) = instance.sim_and_blocks();
            let spawn = EntitySpawn::new(POTION, at, thrower);
            assert!(!sim.spawn_at(&blocks, spawn, now, 0).is_empty());
            let events = registry.tick(now + Duration::from_millis(40));
            let portals = (events.iter())
                .filter(|out| out.to == BOB)
                .filter(|out| matches!(out.event, WorldEvent::TownPortalOpened { .. }));
            assert_eq!(portals.count(), opened, "{session}");
        }
    }

    /// Who is in a pocket goes on being shown the mobs about where it went in; one born in the
    /// pocket is shown to those in it alone.
    #[test]
    fn mobs_are_seen_from_outside() {
        let (_, mut registry, now) = pocketed();
        let seed = || MobSeed::new("firefly", Data::builtin(), 50.0);
        let seen = |events: &[Outgoing]| {
            let seen = [ALICE, BOB].map(|session| {
                let shown = events.iter().filter(|out| out.to == session);
                let shown = shown.filter(|out| matches!(out.event, WorldEvent::MobSpawned(_)));
                shown.count()
            });
            (seen[0], seen[1])
        };
        let outside = registry.spawn_mobs(BOB, seed(), 1, now).unwrap();
        assert_eq!(seen(&outside.events), (1, 1));
        let inside = registry.spawn_mobs(ALICE, seed(), 1, now).unwrap();
        assert_eq!(seen(&inside.events), (1, 0));
        let mut later = Vec::new();
        for step in 1..=20 {
            later.extend(registry.tick(now + Duration::from_millis(40 * step)));
        }
        let gone = |out: &&Outgoing| matches!(out.event, WorldEvent::MobRemoved { .. });
        assert_eq!(later.iter().filter(gone).count(), 0, "still in sight");
    }

    /// A blink or a grapple records its player no farther than its own space.
    #[test]
    fn no_ability_lands_in_another_space() {
        let (_, mut registry, _) = pocketed();
        let [alice, bob] = [ALICE, BOB].map(|session| {
            let player = registry.player(session).unwrap();
            (player.entity, player.position)
        });
        let instance = registry.located_mut(BOB).unwrap();
        instance.land(bob.0, alice.1.to_array());
        instance.land(alice.0, bob.1.to_array());
        for ((_, at), session) in [alice, bob].into_iter().zip([ALICE, BOB]) {
            assert_eq!(registry.player(session).unwrap().position, at);
        }
    }

    /// A death in a pocket ends in the usual respawn, outside, where everybody sees it again.
    #[test]
    fn a_respawn_leads_out_of_a_pocket() {
        let (_, mut registry, now) = pocketed();
        let alice = registry.player(ALICE).unwrap().entity;
        let instance = registry.located_mut(ALICE).unwrap();
        let spawn = instance.spawn();
        let player = instance.sim.players.get_mut(&ALICE).unwrap();
        player.death = Some(crate::instance::Death::at(now));
        let events = instance.live_again(ALICE, Some(spawn), now);
        let shown = (events.iter()).any(|out| {
            out.to == BOB
                && matches!(&out.event, WorldEvent::PlayerSpawned(view) if view.entity == alice)
        });
        assert!(shown, "{events:?}");
        let player = registry.player(ALICE).unwrap();
        assert_eq!((player.position, player.outside()), (spawn, spawn));
    }
}
