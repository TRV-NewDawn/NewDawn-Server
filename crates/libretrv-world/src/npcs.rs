//! The placed NPC creatures that go about by themselves. A placed object whose prefab is a creature of
//! the `wanderer` brain does so by its own prefab's [`Wander`]: the tutorial's chickens and the hub's
//! animals walk, a merchant, a Good Karma monkey with a shop or a dressed-up Qubesly only turns on
//! its spot, and some do neither. One of the `immobile` brain, or any other, stands. The official
//! server had them so in seven recordings (40 kinds): every decision came by the prefab's clock, each
//! walk began where the creature stood and was no longer than its radius, and none went home.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use libretrv_content::tables::Wander;
use libretrv_store::ObjectId;
use tracing::debug;

use crate::Registry;
use crate::events::{EntityId, Outgoing, SessionId, WorldEvent};
use crate::geom::BlockPos;
use crate::instance::Instance;
use crate::objects::{ObjectSpec, ObjectView};
use crate::spawner::{Ground, OpenGround, Place};
use crate::zones::Hex;

/// The brain of a placed creature that walks (the prefabs' 0xDE).
pub const WANDERER: &str = "wanderer";

/// A creature's full speed, in blocks a second, of which its pace is a share: the village's chickens
/// walk at 2.72, 0.4 of it, the hub's animals at 2.04, 0.3 (seen; the official server then slowed each
/// to about 0.2 before it stopped, which trvd leaves out).
pub const FULL_SPEED: f32 = 6.8;

/// A walk shorter than this, in blocks, is not made.
const SHORTEST_WALK: f32 = 0.5;

/// The steps a walk's way is looked at, in blocks.
const LOOK_STEP: f32 = 0.25;

/// A creature of the captured entry that goes about.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EntryWalker {
    /// Its entity, as the entry spawns it.
    pub entity: EntityId,
    /// Where it stands then.
    pub at: [f32; 3],
    /// Its prefab's.
    pub wander: Wander,
}

/// Whether a creature that goes about by `wander` ever does anything.
#[must_use]
pub fn goes_about(wander: &Wander) -> bool {
    wander.turns > 0.0 || walks(wander)
}

fn walks(wander: &Wander) -> bool {
    wander.walks > 0.0 && wander.radius >= SHORTEST_WALK
}

/// One placed creature's going about.
#[derive(Debug, Clone, PartialEq)]
struct Walker {
    entity: EntityId,
    /// Where it was placed: its cell's floor centre.
    home: [f32; 3],
    /// Where it stands, or set off from.
    at: [f32; 3],
    yaw: f32,
    /// A walk under way: where it ends and when.
    walk: Option<([f32; 3], Instant)>,
    next_think: Instant,
    draws: Draws,
    wander: Wander,
}

/// A walker's or a placing's draws: splitmix64 from a seed.
#[derive(Debug, Clone, PartialEq)]
struct Draws(u64);

impl Draws {
    /// The next draw in `[0, 1)`.
    fn unit(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        (crate::worldgen::mix(self.0) >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// The placed creatures that go about in one instance, by their objects' ids, and its entry's.
#[derive(Debug, Default)]
pub(crate) struct Walkers {
    by_object: BTreeMap<ObjectId, Walker>,
    /// The objects not looked at yet: each is once, when it was first shown.
    unseen: BTreeSet<ObjectId>,
    /// The entry's creatures not yet going about, which the next tick sets going.
    entry_due: Vec<EntryWalker>,
    /// The entry's creatures, by entity.
    by_entry: BTreeMap<EntityId, Walker>,
    /// The stores held still, each by the players who have it open ([`Registry::hold_merchant`]).
    held: BTreeMap<EntityId, BTreeSet<SessionId>>,
}

/// The cell of the point `at`.
fn cell_of(at: [f32; 3]) -> BlockPos {
    BlockPos::new(
        at[0].floor() as i32,
        at[1].floor() as i32,
        at[2].floor() as i32,
    )
}

/// The floor centre of `cell`, where a placed object stands.
fn floor_centre(cell: BlockPos) -> [f32; 3] {
    [cell.x as f32 + 0.5, cell.y as f32, cell.z as f32 + 0.5]
}

impl Walkers {
    /// The walkers of an instance whose entry's creatures `entry` go about, `placed` its objects.
    pub(crate) fn with_entry(
        entry: &[EntryWalker],
        placed: impl IntoIterator<Item = ObjectId>,
    ) -> Self {
        Self {
            entry_due: entry.to_vec(),
            unseen: BTreeSet::from_iter(placed),
            ..Self::default()
        }
    }

    /// The object `id` was placed.
    pub(crate) fn placed(&mut self, id: ObjectId) {
        self.unseen.insert(id);
    }

    /// The object `id` is gone.
    pub(crate) fn taken(&mut self, id: ObjectId) {
        self.unseen.remove(&id);
        self.by_object.remove(&id);
    }

    /// What the player of `session` is told after the spawn of `object`: where its creature stands
    /// when it is not at home.
    pub(crate) fn shown(&self, session: SessionId, object: &ObjectView) -> Option<Outgoing> {
        let walker = self.by_object.get(&object.id)?;
        walker.away().map(|moved| Outgoing::new(session, moved))
    }

    /// What the player of `session` is told after its join: where each of the entry's creatures
    /// stands that is not at home.
    pub(crate) fn shown_entry(&self, session: SessionId) -> impl Iterator<Item = Outgoing> + '_ {
        let away = self.by_entry.values().filter_map(Walker::away);
        away.map(move |moved| Outgoing::new(session, moved))
    }
}

impl Walker {
    /// One that stands at `at`, its first decision `now` and a time of its own away.
    fn new(entity: EntityId, at: [f32; 3], wander: Wander, seed: u64, now: Instant) -> Self {
        Self {
            entity,
            home: at,
            at,
            yaw: 0.0,
            walk: None,
            next_think: now + Duration::from_secs_f32(wander.decides),
            draws: Draws(seed),
            wander,
        }
    }

    /// Where it stands when it stands away from home, a newcomer's to be told; `None` at home or
    /// on a walk, whose end tells it.
    fn away(&self) -> Option<WorldEvent> {
        (self.walk.is_none() && self.at != self.home).then_some(WorldEvent::MobMoved {
            mob: self.entity,
            position: self.at,
            yaw: self.yaw,
            look: self.yaw,
            velocity: [0.0; 3],
        })
    }
}

impl Instance {
    /// One tick of the placed creatures that go about at `now`. The objects shown so far that do
    /// get their walker, and those gone lose it. Each one due decides, or ends its walk. The
    /// entry's the same, from its first tick.
    pub(crate) fn tick_walkers(&mut self, now: Instant) -> Vec<Outgoing> {
        let mut walkers = std::mem::take(&mut self.walkers);
        for id in std::mem::take(&mut walkers.unseen) {
            let Some(object) = self.objects.get(&id) else {
                continue;
            };
            // It has an entity once it was shown.
            let Some(entity) = object.entity else {
                walkers.unseen.insert(id);
                continue;
            };
            let wander = self.content().npc_brains.wander(&object.path);
            let Some(wander) = wander.filter(goes_about) else {
                continue;
            };
            debug!(mob = %entity, path = %object.path, ?wander, "a placed creature goes about");
            let seed = object.id.0.cast_unsigned() ^ entity.0.rotate_left(32);
            let walker = Walker::new(entity, floor_centre(object.cell), wander, seed, now);
            walkers.by_object.insert(object.id, walker);
        }
        for EntryWalker { entity, at, wander } in std::mem::take(&mut walkers.entry_due) {
            let seed = entity.0.rotate_left(32) ^ 0x5741_4E44;
            let walker = Walker::new(entity, at, wander, seed, now);
            walkers.by_entry.insert(entity, walker);
        }
        // A store is held while a player present has it open.
        walkers.held.retain(|_, open| {
            open.retain(|session| self.player(*session).is_some());
            !open.is_empty()
        });
        let mut events = Vec::new();
        for walker in walkers.by_object.values_mut() {
            let told = self.step(walker, now, walkers.held.contains_key(&walker.entity));
            let home = cell_of(walker.home);
            events.extend(told.iter().flat_map(|told| self.to_holders(home, told)));
        }
        for walker in walkers.by_entry.values_mut() {
            let told = self.step(walker, now, walkers.held.contains_key(&walker.entity));
            events.extend(told.iter().flat_map(|told| self.to_all(told)));
        }
        self.walkers = walkers;
        events
    }

    /// One walker's tick at `now`, `held` while a player has its store open: what its client is
    /// told, if anything. Held it ends its walk and then stands.
    fn step(&self, walker: &mut Walker, now: Instant, held: bool) -> Option<WorldEvent> {
        if let Some((to, ends)) = walker.walk {
            if now < ends {
                return None;
            }
            walker.walk = None;
            walker.at = to;
            return Some(WorldEvent::MobMoved {
                mob: walker.entity,
                position: to,
                yaw: walker.yaw,
                look: walker.yaw,
                velocity: [0.0; 3],
            });
        }
        if now < walker.next_think {
            return None;
        }
        // From decision to decision, whatever a walk between takes.
        walker.next_think = now + Duration::from_secs_f32(walker.wander.decides);
        if held {
            return None;
        }
        let Wander {
            turns,
            radius,
            pace,
            ..
        } = walker.wander;
        if walks(&walker.wander) && walker.draws.unit() < walker.wander.walks {
            let bearing = walker.draws.unit() * std::f32::consts::TAU;
            // Any place of the circle is as likely: the official legs were 1.3 to 1.9 blocks long
            // in the middle, of 2.
            let reach = walker.draws.unit().sqrt() * radius;
            let [x, y, z] = walker.at;
            let goal = [x + bearing.sin() * reach, y, z + bearing.cos() * reach];
            let to = self.walkable_to(walker.at, goal);
            let [dx, dz] = [to[0] - walker.at[0], to[2] - walker.at[2]];
            let length = dx.hypot(dz);
            if length < SHORTEST_WALK {
                debug!(mob = %walker.entity, ?goal, "a placed creature's walk is blocked");
                return None;
            }
            debug!(mob = %walker.entity, ?to, "a placed creature walks");
            walker.yaw = dx.atan2(dz);
            let speed = FULL_SPEED * pace;
            let velocity = [dx / length * speed, 0.0, dz / length * speed];
            walker.walk = Some((to, now + Duration::from_secs_f32(length / speed)));
            Some(WorldEvent::MobSteered {
                mob: walker.entity,
                yaw: walker.yaw,
                look: walker.yaw,
                velocity,
            })
        } else if walker.draws.unit() < turns {
            walker.yaw = walker.draws.unit() * std::f32::consts::TAU - std::f32::consts::PI;
            Some(WorldEvent::MinionTurned {
                minion: walker.entity,
                yaw: walker.yaw,
            })
        } else {
            None
        }
    }

    /// Holds the store `merchant` still while the player of `session` has it open, or lets it
    /// turn again once `open` is false and no other player has it open.
    pub(crate) fn hold_merchant(&mut self, session: SessionId, merchant: EntityId, open: bool) {
        let held = &mut self.walkers.held;
        if open {
            held.entry(merchant).or_default().insert(session);
        } else if let Some(players) = held.get_mut(&merchant) {
            players.remove(&session);
            if players.is_empty() {
                held.remove(&merchant);
            }
        }
    }

    /// How far toward `goal` a creature standing at `from` walks on its level.
    fn walkable_to(&self, from: [f32; 3], goal: [f32; 3]) -> [f32; 3] {
        let [dx, dz] = [goal[0] - from[0], goal[2] - from[2]];
        let length = dx.hypot(dz);
        let steps = (length / LOOK_STEP).floor() as u32;
        let mut reached = from;
        for step in 1..=steps {
            let along = step as f32 * LOOK_STEP / length;
            let at = [from[0] + dx * along, from[1], from[2] + dz * along];
            let feet = cell_of(at);
            let up = |by: i32| BlockPos::new(feet.x, feet.y + by, feet.z);
            let free = self.block_at(feet).is_air() && self.block_at(up(1)).is_air();
            if !free || self.block_at(up(-1)).is_air() {
                break;
            }
            reached = at;
        }
        reached
    }
}

impl Registry {
    /// Holds the store `merchant` of `session`'s player's world still while that player has its
    /// store open, or lets it turn again when `open` is false; nothing out of a
    /// world.
    pub fn hold_merchant(&mut self, session: SessionId, merchant: EntityId, open: bool) {
        let world = self.world_of(session);
        if let Some(instance) = world.and_then(|world| self.instance_mut(world)) {
            instance.hold_merchant(session, merchant, open);
        }
    }
}

/// The Good Karma NPCs of an adventure world ([`crate::InstanceConfig::good_karma`]). They go in
/// each hex within the map's rings of a start players arrive on (`AdventureGround::arrival_hexes`)
/// that bears one ([`good_karma_at`]). Ground for one takes longest of all that a world is made of,
/// so a hex's is looked for once in a world, when the first player comes within two hexes of it
/// and the ground threads have nothing else to do: nobody who enters waits for it, however many
/// players are on the move.
pub(crate) struct GoodKarma {
    /// The starts players arrive on.
    starts: Vec<Hex>,
    /// The hex each player was last seen in.
    players: BTreeMap<SessionId, Hex>,
    /// The hexes looked at, or about to be.
    seen: HashSet<Hex>,
    /// Those found, for the registry to place ([`Registry::place_standing_objects`]).
    found: Arc<Mutex<Vec<ObjectSpec>>>,
}

impl GoodKarma {
    pub(crate) fn new(ground: &crate::AdventureGround) -> Self {
        Self {
            starts: ground.arrival_hexes(),
            players: BTreeMap::new(),
            seen: HashSet::new(),
            found: Arc::default(),
        }
    }

    /// Whether a hex may bear one.
    fn covers(&self, hex: Hex) -> bool {
        // Six: the conversion is exact.
        let rings = 1..=crate::adventure::dungeons::MAP_RINGS as i32;
        (self.starts.iter()).any(|start| rings.contains(&hex.distance(*start)))
    }

    /// Has the NPCs looked for around the `players` that came into another hex.
    pub(crate) fn follow(
        &mut self,
        terrain: &crate::ColumnTerrain,
        bounds: &libretrv_store::Aabb,
        content: &Arc<crate::WorldContent>,
        players: impl Iterator<Item = (SessionId, [f32; 2])>,
    ) {
        let Some(ground) = terrain.set().and_then(|set| set.adventure_ground()) else {
            return;
        };
        // Not by the cells' borders, which are some way off: two hexes are far enough.
        let size = ground.layout().hex_size();
        let players = players.map(|(session, [x, z])| (session, Hex::at(x, z, size)));
        let before = std::mem::replace(&mut self.players, players.collect());
        let moved = (self.players.iter()).filter(|(session, hex)| before.get(session) != Some(hex));
        let near: Vec<Hex> = moved.flat_map(|(_, hex)| hex.within_two()).collect();
        for hex in near {
            if !self.covers(hex) || !self.seen.insert(hex) {
                continue;
            }
            let (found, content) = (Arc::clone(&self.found), Arc::clone(content));
            let bounds = *bounds;
            terrain.when_idle(move |terrain| {
                let ground = terrain.set().and_then(|set| set.adventure_ground());
                if let Some(npc) =
                    ground.and_then(|g| good_karma_at(g, &bounds, &content.data, hex))
                {
                    found
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(npc);
                }
            });
        }
    }

    /// Those found since the last call.
    pub(crate) fn take(&self) -> Vec<ObjectSpec> {
        std::mem::take(&mut self.found.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Looks at every hex anew: a reset took them.
    pub(crate) fn forget(&mut self) {
        self.seen.clear();
        self.players.clear();
    }
}

/// The Good Karma NPC the hex `hex` of the adventure world of `ground` within `bounds` bears, drawn
/// from its seed: where its zone lists a spawn layer of a row of `data`, with the chance of
/// tuning.yaml's `good_karma.share`. It is one of those rows at a point within its `reach` of the
/// hex's site where the open ground holds one, turned by a draw.
fn good_karma_at(
    ground: &crate::AdventureGround,
    bounds: &libretrv_store::Aabb,
    data: &crate::data::Data,
    hex: Hex,
) -> Option<ObjectSpec> {
    let open = OpenGround { ground, bounds };
    let rules = data.tuning().good_karma;
    let zone = ground.layout().zone_of(hex)?;
    let zone = ground.recipe().zones.get(zone)?;
    // A zone names its layers under `biome/gen/` (WORLD_DATA f9).
    let lists = |layer: &String| {
        let listed = zone.layers.iter();
        listed
            .map(|of| of.trim_start_matches("biome/gen/"))
            .any(|of| of == layer)
    };
    let rows: Vec<&crate::data::GoodKarma> = (data.good_karma().iter())
        .filter(|row| row.layers.iter().any(lists))
        .collect();
    if rows.is_empty() {
        return None;
    }
    let [q, r] = [hex.q, hex.r].map(|v| u64::from(v.cast_unsigned()));
    let mut draws = Draws(u64::from(ground.world().seed) ^ (q << 32) ^ r ^ 0x600D_CA72);
    if draws.unit() >= rules.share {
        return None;
    }
    let row = rows[(draws.unit() * rows.len() as f32) as usize % rows.len()];
    // On the ground, or where its layer's points stand when that is a spawn layer (the
    // pirate-hat pebble's sea floor).
    let layer = row.layers.iter().find(|layer| lists(layer));
    let stand = layer.and_then(|layer| data.spawn_layers().stand(layer));
    let (place, band) = stand.unwrap_or((Place::Ground, [i32::MIN, i32::MAX]));
    let [sx, sz] = ground.layout().site(hex);
    (0..rules.tries).find_map(|_| {
        let (bearing, reach) = (draws.unit() * std::f32::consts::TAU, draws.unit());
        let x = (sx + bearing.sin() * reach * rules.reach).floor() as i32;
        let z = (sz + bearing.cos() * reach * rules.reach).floor() as i32;
        let y = open.floor(x, z, rules.clear, place, band)?;
        Some(ObjectSpec {
            path: row.prefab.clone(),
            cell: BlockPos::new(x, y, z),
            rotation: (draws.unit() * 4.0) as u8 % 4,
            tilt: 0,
        })
    })
}
