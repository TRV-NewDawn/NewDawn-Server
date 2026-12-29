//! Rampages, the hourly challenge of killing bosses in Luminopolis. While one is on in a world with
//! zones of its tag, a wave comes every 110 to 144 s: the world is warned of a point 21 to 51 blocks
//! from each crowd of players there (`WillSpawnRampage`, which the host sends) and a boss is born on
//! it 4 s later. All seen but for how a boss leaves at the run's end; it lives its lifetime here.

use std::time::{Duration, Instant};

use tracing::debug;

use crate::data::MobId;
use crate::events::{EntityId, Outgoing, WorldEvent};
use crate::instance::Instance;
use crate::invasions::InvasionEvent;
use crate::mobs::MobRole;
use crate::registry::Registry;
use libretrv_store::WorldId;

/// The tag a boss carries, by which its death scores (the challenge's own).
pub const RAMPAGE_TAG: &str = "rampage";

/// From the warning to the birth (3.99 to 4.07 s seen).
const WARNING: Duration = Duration::from_secs(4);

/// The shortest and the longest time between two waves.
const EVERY: [f32; 2] = [110.0, 144.0];

/// How far from its player a boss comes, horizontally.
const REACH: [f32; 2] = [21.0, 51.0];

/// Players this near each other share one boss: the service's own 500, and no two points of a wave
/// were nearer.
const CROWD: f32 = 500.0;

/// How long a boss lives unkilled (the service's 900 and its prefab's lifetime).
const LIFETIME: Duration = Duration::from_secs(900);

/// What is born with a boss.
const EXPLOSION: &str = "invasion_explosion";

/// How many waves in a row bring the same boss.
const WAVES_EACH: usize = 2;

/// A Rampage on in a world: its bosses in turn and the tag of the zones it comes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rampage {
    pub bosses: Vec<MobId>,
    pub zone: String,
}

/// A world's Rampage as it runs ([`Instance::rampaging`]).
#[derive(Debug)]
pub(crate) struct Rampaging {
    /// `None` once the run is over, until its last boss is gone.
    rampage: Option<Rampage>,
    next: Instant,
    waves: usize,
    warned: Vec<(Instant, [f32; 3], MobId)>,
    alive: Vec<(EntityId, Instant)>,
    dice: u64,
}

/// What a Rampage's tick did ([`Registry::tick_rampage`]).
#[derive(Debug, Default)]
pub struct RampageTick {
    /// The points warned of, each told to the world as `WillSpawnRampage` by the host.
    pub warned: Vec<[f32; 3]>,
    /// The bosses born.
    pub born: Vec<EntityId>,
    /// What their births and the old ones' leaving tell.
    pub events: Vec<Outgoing>,
}

impl Registry {
    /// `world`'s Rampage from `now` on, no more waves for `None`; the same one already on runs on.
    pub fn set_rampage(&mut self, world: WorldId, rampage: Option<Rampage>, now: Instant) {
        if let Some(instance) = self.instance_mut(world) {
            instance.set_rampage(rampage, now);
        }
    }

    /// Whether `world` runs a Rampage or still holds one's bosses.
    #[must_use]
    pub fn rampaging(&self, world: WorldId) -> bool {
        self.instance(world)
            .is_some_and(|instance| instance.rampaging.is_some())
    }

    /// `world`'s Rampage brought up to `now`: the bosses whose time ran out gone, those warned of
    /// born, and new points warned of when a wave's time came.
    pub fn tick_rampage(&mut self, world: WorldId, now: Instant) -> RampageTick {
        self.instance_mut(world)
            .map(|instance| instance.tick_rampage(now))
            .unwrap_or_default()
    }
}

/// A number from 0 to below 1 of `bits`.
fn unit(bits: u64) -> f32 {
    ((bits >> 11) as f64 / (1_u64 << 53) as f64) as f32
}

impl Instance {
    /// Whether the world is an adventure one with a zone tagged `tag`.
    #[must_use]
    pub fn has_zone_tagged(&self, tag: &str) -> bool {
        self.adventure_ground().is_some_and(|ground| {
            let zones = &ground.recipe().zones;
            zones.iter().any(|zone| zone.tags.contains(&tag))
        })
    }

    fn set_rampage(&mut self, rampage: Option<Rampage>, now: Instant) {
        let mut dice = crate::worldgen::mix(self.id().0.cast_unsigned() ^ 0x4A3B_61C5);
        match (&mut self.rampaging, rampage) {
            (Some(running), rampage) if running.rampage == rampage => {}
            (Some(running), None) => running.rampage = None,
            (None, None) => {}
            (running, Some(rampage)) => {
                let next = now + wait(&mut dice);
                let alive = running.take().map(|old| old.alive).unwrap_or_default();
                *running = Some(Rampaging {
                    rampage: Some(rampage),
                    next,
                    waves: 0,
                    warned: Vec::new(),
                    alive,
                    dice,
                });
            }
        }
    }

    fn tick_rampage(&mut self, now: Instant) -> RampageTick {
        let mut tick = RampageTick::default();
        let Some(mut running) = self.rampaging.take() else {
            return tick;
        };
        let (old, kept): (Vec<_>, Vec<_>) = (running.alive.drain(..))
            .filter(|(mob, _)| self.sim.ents.brain.contains_key(mob))
            .partition(|(_, born)| *born + LIFETIME <= now);
        running.alive = kept;
        tick.events.extend(self.dismiss(old, now));
        let (due, later): (Vec<_>, Vec<_>) =
            (running.warned.drain(..)).partition(|(at, ..)| *at <= now);
        running.warned = later;
        for (_, at, kind) in due {
            tick.born
                .extend(self.rampage_boss(kind, at, now, &mut tick.events));
        }
        running
            .alive
            .extend(tick.born.iter().map(|&mob| (mob, now)));
        if !tick.born.is_empty() {
            tick.events.extend(self.tell_world_health());
        }
        if let Some(rampage) = running.rampage.as_ref().filter(|_| now >= running.next) {
            running.next = now + wait(&mut running.dice);
            let turn = running.waves / WAVES_EACH % rampage.bosses.len().max(1);
            running.waves += 1;
            let crowds = self.crowds_in(&rampage.zone);
            for feet in crowds.into_iter().filter(|_| !rampage.bosses.is_empty()) {
                running.dice = crate::worldgen::mix(running.dice);
                let angle = unit(running.dice) * std::f32::consts::TAU;
                let [near, far] = REACH;
                let reach = near + unit(running.dice.rotate_left(29)) * (far - near);
                let point = [
                    (feet[0] + angle.cos() * reach).floor() + 0.5,
                    feet[1].floor() + 1.0,
                    (feet[2] + angle.sin() * reach).floor() + 0.5,
                ];
                (running.warned).push((now + WARNING, point, rampage.bosses[turn]));
                tick.warned.push(point);
            }
        }
        if !tick.warned.is_empty() || !tick.born.is_empty() {
            debug!(
                world = %self.id(),
                warned = tick.warned.len(),
                born = tick.born.len(),
                "a rampage's tick"
            );
        }
        let over = running.rampage.is_none() && running.alive.is_empty();
        if !over || !running.warned.is_empty() {
            self.rampaging = Some(running);
        }
        tick
    }

    /// The boss `kind` born on `at`, with its zone's level and tags; `None` off the ground's zones.
    fn rampage_boss(
        &mut self,
        kind: MobId,
        at: [f32; 3],
        now: Instant,
        events: &mut Vec<Outgoing>,
    ) -> Option<EntityId> {
        let ground = self.adventure_ground()?;
        let home = at.map(|axis| axis.floor() as i32);
        let zone = ground.zone_at(home[0], home[2]);
        let zone = zone.map(|zone| &ground.recipe().zones[zone]);
        let level = ground.world().tier.get();
        let mut seed = self.content().mob_seed(kind, level, MobRole::Normal);
        let prefab = self.content().mob_prefab(kind);
        seed.clamp = prefab.and_then(|prefab| prefab.clamp);
        let tags = zone.map_or(&[][..], |zone| &zone.tags[..]);
        for tag in std::iter::once(&RAMPAGE_TAG).chain(tags) {
            if !seed.tags.iter().any(|held| held == tag) {
                seed.tags.push((*tag).to_owned());
            }
        }
        let view = self.born(&seed, at, home, 0.0, now);
        events.extend(self.birth_told(&view, now));
        let activate = now + crate::dungeon_runs::ACTIVATE_AFTER;
        self.runs.activations.push((activate, view.entity, true));
        let blast = InvasionEvent::Exploded {
            entity: self.sim.ids.next(),
            prefab: EXPLOSION.to_owned(),
            at,
        };
        events.extend(self.sim.to_all(&WorldEvent::Invasion(blast)));
        Some(view.entity)
    }

    /// Where the living players in zones tagged `tag` stand, one for each crowd.
    fn crowds_in(&self, tag: &str) -> Vec<[f32; 3]> {
        let Some(ground) = self.adventure_ground() else {
            return Vec::new();
        };
        let mut crowds: Vec<[f32; 3]> = Vec::new();
        for player in self.sim.players.values() {
            let feet = player.outside().to_array();
            let zone = ground.zone_at(feet[0].floor() as i32, feet[2].floor() as i32);
            let inside = zone.is_some_and(|zone| ground.recipe().zones[zone].tags.contains(&tag));
            let near = |at: &[f32; 3]| (at[0] - feet[0]).hypot(at[2] - feet[2]) < CROWD;
            if player.death.is_none() && inside && !crowds.iter().any(near) {
                crowds.push(feet);
            }
        }
        crowds
    }
}

/// The time to the next wave.
fn wait(dice: &mut u64) -> Duration {
    *dice = crate::worldgen::mix(*dice);
    let [least, most] = EVERY;
    Duration::from_secs_f32(least + unit(*dice) * (most - least))
}
