//! Tiny Quests' machines: a finished dungeon quest leaves one beside its cell, which offers one
//! quest to the players who were there for as long as it stands. What a start costs and gives is
//! [`libretrv_content::tables::TinyQuests`]; the quests running are trvd's.

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use libretrv_store::AccountId;
use tracing::debug;

use crate::dungeon_runs::{Prop, RunKey, RunProp};
use crate::events::{EntityId, Outgoing, SessionId, WorldEvent};
use crate::instance::Instance;
use crate::kill_quests::{KillQuest, QuestRole};
use crate::registry::Registry;

/// The machines quests leave: a lair's or a room's, and a large dungeon's boss's (0xC0 f23).
pub const SMALL: &str = "gameplay/tinyquest/offer_standard";
pub const LARGE: &str = "gameplay/tinyquest/offer_3star";
/// The least zone level whose quests leave one (0xC0 f23 f0, 1 to 100).
const LEAST_LEVEL: u32 = 1;
/// Where it stands from its quest's cell (38 of 47 seen, the others within a block of it).
const BESIDE: [f32; 3] = [1.5, 0.0, 0.5];
/// How near a player outside the dungeon may be and still take it, in blocks. Chosen: the game
/// says "or were even just nearby".
const NEARBY: f32 = 64.0;

/// What a machine offers, and to whom.
#[derive(Debug, Clone, PartialEq)]
pub struct TinyMachine {
    /// Its prefab, below `prefabs/` without the extension.
    pub prefab: String,
    pub at: [f32; 3],
    /// Its quest's id.
    pub quest: String,
    /// The level the quest has here.
    pub level: i64,
    /// What its places are drawn from.
    pub seed: i32,
    /// Who may still take it.
    pub takers: BTreeSet<AccountId>,
}

impl TinyMachine {
    fn is_near(&self, from: [f32; 3]) -> bool {
        near(self.at, from)
    }
}

fn near(a: [f32; 3], b: [f32; 3]) -> bool {
    let off = [0, 1, 2].map(|i| a[i] - b[i]);
    off.iter().map(|v| v * v).sum::<f32>() <= NEARBY * NEARBY
}

impl Instance {
    /// The end of `quest`, of the dungeon at `origin`, leaves its machine.
    pub(crate) fn leave_machine(
        &mut self,
        origin: [i32; 3],
        quest: &KillQuest,
        now: Instant,
    ) -> Vec<Outgoing> {
        let prefab = match quest.role {
            QuestRole::Boss => LARGE,
            QuestRole::Lair | QuestRole::Lesser => SMALL,
        };
        let cell = quest.at.map(|v| v as f32);
        let at = [0, 1, 2].map(|i| cell[i] + BESIDE[i]);
        self.stand_machine(origin, prefab, at, now)
    }

    /// The machine of `prefab` stands at `at` and is shown to every player present; none while
    /// Tiny Quests are off or where it has nothing to offer.
    pub(crate) fn stand_machine(
        &mut self,
        origin: [i32; 3],
        prefab: &str,
        at: [f32; 3],
        now: Instant,
    ) -> Vec<Outgoing> {
        let content = std::sync::Arc::clone(self.content());
        if !content.tiny_quests_on.load(Ordering::Relaxed) || self.sim.level < LEAST_LEVEL {
            return Vec::new();
        }
        let Some(offer) = content.tiny_quests.offers.get(prefab) else {
            return Vec::new();
        };
        let ground = self.adventure_ground();
        let zone = ground.as_ref().and_then(|ground| {
            let zone = ground.zone_at(at[0].floor() as i32, at[2].floor() as i32)?;
            Some(&ground.recipe().zones[zone].tags[..])
        });
        let id = self.sim.ids.next();
        let drawn = crate::worldgen::mix(self.id().0.cast_unsigned() ^ id.0.rotate_left(17));
        let part = (drawn >> 11) as f64 / (1_u64 << 53) as f64;
        let level = i64::from(self.sim.level);
        let Some(quest) = offer.drawn(level, zone.unwrap_or_default(), part) else {
            return Vec::new();
        };
        let Some(own) = content.tiny_quests.quests.get(quest) else {
            return Vec::new();
        };
        let inside = self.players_in_dungeons(&[origin]);
        let players = self.sim.players.iter();
        let takers = players
            .filter(|(session, player)| {
                inside.contains(session) || near(at, player.position.to_array())
            })
            .map(|(_, player)| player.account);
        let machine = TinyMachine {
            prefab: prefab.to_owned(),
            at,
            quest: quest.to_owned(),
            level: content.tiny_quests.level_in(own, level),
            seed: drawn as i32,
            takers: takers.collect(),
        };
        debug!(world = %self.id(), quest, ?at, "a tiny quest's machine");
        let entry = RunProp {
            prop: Prop::Offer,
            run: RunKey::Dungeon(origin),
            partner: None,
        };
        self.spawn_prop(id, entry, at);
        self.runs.machines.insert(id, machine);
        let gone = now + Duration::from_secs_f64(offer.seconds);
        self.runs.broken.push((gone, id, at));
        let shown = self.machine_shown(id).into_iter();
        shown.flat_map(|event| self.to_all(&event)).collect()
    }

    /// The machine `id` as it stands; `None` for another entity.
    pub(crate) fn machine_shown(&self, id: EntityId) -> Option<WorldEvent> {
        let machine = self.runs.machines.get(&id)?;
        Some(WorldEvent::TinyOffered {
            entity: id,
            machine: Box::new(machine.clone()),
        })
    }
}

impl Registry {
    /// The machine `entity` where `session`'s player may still take it and is near it.
    #[must_use]
    pub fn tiny_machine(&self, session: SessionId, entity: EntityId) -> Option<TinyMachine> {
        let (_, instance) = self.located(session).ok()?;
        let player = instance.sim.players.get(&session)?;
        let machine = instance.runs.machines.get(&entity)?;
        let near = machine.is_near(player.position.to_array());
        (near && machine.takers.contains(&player.account)).then(|| machine.clone())
    }

    /// `session`'s player takes the machine `entity` no more, told to every player present.
    pub fn leave_tiny_machine(&mut self, session: SessionId, entity: EntityId) -> Vec<Outgoing> {
        let Some(world) = self.world_of(session) else {
            return Vec::new();
        };
        let Some(instance) = self.instance_mut(world) else {
            return Vec::new();
        };
        let Ok(account) = instance.account_of(session) else {
            return Vec::new();
        };
        let machine = instance.runs.machines.get_mut(&entity);
        let Some(machine) = machine.filter(|machine| machine.takers.contains(&account)) else {
            return Vec::new();
        };
        machine.takers.remove(&account);
        let takers = machine.takers.iter().copied().collect();
        instance.to_all(&WorldEvent::TinyTakers { entity, takers })
    }

    /// Whether finished dungeons leave machines.
    pub fn set_tiny_quests(&self, on: bool) {
        self.content().tiny_quests_on.store(on, Ordering::Relaxed);
    }
}
