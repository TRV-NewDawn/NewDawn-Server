//! The Neon Ninja's revamp (data/revamps/neonninja.yaml holds every number here).
//!
//! - **The ramp**, here. Each energy sword puts a stack on the first enemy it hits, which raises all
//!   that enemy takes from the ninja ([`Sim::ramped`]). Another first enemy ends the stacks of the
//!   one before.
//! - **Final Technique**, its slashes and its clones: [`super::technique`].
//!
//! Nothing here runs for a ninja with the game's kit: the ramp's sword and the technique are
//! prefabs of the revamp's own.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use libretrv_content::revamp::{NeonNinja, Ramp, Revamp};
use libretrv_content::tables::{AbilityUses, Prefabs};

use super::technique::{Technique, TechniqueKit};
use crate::error::WorldError;
use crate::events::{EntityId, Outgoing, WorldEvent};
use crate::instance::Sim;

/// The class of the revamp.
const CLASS: &str = "neonninja";

/// The revamp's rules, with what they name of the content.
#[derive(Clone, Debug, PartialEq)]
pub struct NinjaKit {
    ramp: Ramp,
    /// The energy sword, the bullet that brings the ramp.
    sword: String,
    /// Final Technique.
    pub(super) technique: TechniqueKit,
}

impl NinjaKit {
    /// The kit of the ninja's revamp among `revamps`, over `abilities` and `prefabs`; `None`
    /// without one.
    pub(crate) fn of(
        revamps: &[Arc<Revamp>],
        abilities: &AbilityUses,
        prefabs: &Prefabs,
    ) -> Result<Option<Self>, WorldError> {
        let Some(revamp) = revamps.iter().find(|revamp| revamp.class() == CLASS) else {
            return Ok(None);
        };
        let numbers: NeonNinja = revamp.numbers()?;
        let sword = revamp.path("energy_blade_effect_bullet");
        if prefabs.get(&sword).is_none() {
            return Err(lacks(&sword));
        }
        Ok(Some(Self {
            ramp: numbers.ramp,
            sword,
            technique: TechniqueKit::of(revamp, numbers.final_technique, abilities, prefabs)?,
        }))
    }

    /// How long the ability `ability` is held for its full charge: Final Technique alone.
    #[must_use]
    pub fn full_charge(&self, ability: &str) -> Option<Duration> {
        (self.is_technique(ability)).then(|| self.technique.full_charge())
    }

    /// Whether `ability` is Final Technique, whose cooldown begins at its release.
    pub(crate) fn is_technique(&self, ability: &str) -> bool {
        self.technique.ability == ability
    }
}

/// The content lacks `what`, which the revamp names.
pub(super) fn lacks(what: &str) -> WorldError {
    WorldError::InvalidContent(format!("the ninja's revamp needs {what}"))
}

/// The ramps and the techniques under way in an instance.
#[derive(Debug, Default)]
pub(crate) struct Ninjas {
    /// The stacks each ninja has on each enemy.
    ramps: BTreeMap<(EntityId, EntityId), Stacks>,
    /// The enemy each ninja's energy swords last hit first.
    swords: BTreeMap<EntityId, EntityId>,
    pub(super) techniques: Vec<Technique>,
    /// The ninja whose slash lands now, with its hits; `None` while none does.
    pub(super) gathering: Option<(EntityId, Vec<WorldEvent>)>,
    /// The last such hit of the tick on each creature, for the clients that know no slash.
    pub(super) gathered: BTreeMap<EntityId, WorldEvent>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Stacks {
    count: u32,
    until: Instant,
}

impl Sim {
    /// What `enemy` takes of a hit of `amount` by `ninja` at `now`, with its stacks.
    pub(crate) fn ramped(
        &self,
        ninja: EntityId,
        enemy: EntityId,
        amount: i64,
        now: Instant,
    ) -> i64 {
        let stacks = self.ninjas.ramps.get(&(ninja, enemy));
        let stacks = stacks.filter(|stacks| now < stacks.until);
        match (stacks, &self.content.ninja) {
            (Some(stacks), Some(kit)) => {
                let bonus = kit.ramp.bonus * f64::from(stacks.count);
                (amount as f64 * (1.0 + bonus)) as i64
            }
            _ => amount,
        }
    }

    /// The bullet of `prefab` cast by `caster` hit `enemy`, its first: an energy sword puts its
    /// stack there, and ends those of the enemy the sword before hit first.
    pub(crate) fn sword_landed(
        &mut self,
        prefab: &str,
        caster: EntityId,
        enemy: EntityId,
        now: Instant,
    ) -> Vec<Outgoing> {
        let sword = self.content.ninja.as_ref();
        if sword.is_none_or(|kit| kit.sword != prefab) {
            return Vec::new();
        }
        let mut events = Vec::new();
        let before = self.ninjas.swords.insert(caster, enemy);
        if let Some(before) = before.filter(|&before| before != enemy)
            && self.ninjas.ramps.remove(&(caster, before)).is_some()
        {
            events.extend(self.tell_ramp(caster, before, None));
        }
        events.extend(self.add_stack(caster, enemy, now));
        events
    }

    /// One more stack of `ninja`'s on `enemy`, which lives.
    pub(super) fn add_stack(
        &mut self,
        ninja: EntityId,
        enemy: EntityId,
        now: Instant,
    ) -> Vec<Outgoing> {
        let Some(ramp) = self.content.ninja.as_ref().map(|kit| &kit.ramp) else {
            return Vec::new();
        };
        if self.ents.dead(enemy) {
            return Vec::new();
        }
        let held = self.ninjas.ramps.get(&(ninja, enemy));
        let held = held
            .filter(|held| now < held.until)
            .map_or(0, |held| held.count);
        let stacks = Stacks {
            count: (held + 1).min(ramp.most),
            until: now + Duration::try_from_secs_f64(ramp.lasts).unwrap_or_default(),
        };
        self.ninjas.ramps.insert((ninja, enemy), stacks);
        self.tell_ramp(ninja, enemy, Some(stacks))
    }

    /// Tells `ninja`'s player of its stacks on `enemy`, `None` for none any more.
    fn tell_ramp(&self, ninja: EntityId, enemy: EntityId, held: Option<Stacks>) -> Vec<Outgoing> {
        let event = WorldEvent::RampChanged {
            ninja,
            enemy,
            stacks: held.map_or(0, |held| held.count),
            until: held.map(|held| held.until),
        };
        let session = self.player_of(ninja).map(|(session, _)| session);
        session
            .map(|to| Outgoing::new(to, event))
            .into_iter()
            .collect()
    }

    /// Whether `id` is a creature or a player that lives, rather than a chest or a fuse.
    pub(super) fn is_enemy(&self, id: EntityId) -> bool {
        let creature = self.ents.brain.contains_key(&id) || self.ents.session.contains_key(&id);
        creature && !self.ents.dead(id)
    }

    /// The ends of the ramps that ran out by `now`, or whose enemy or ninja is gone.
    pub(crate) fn tick_ramps(&mut self, now: Instant) -> Vec<Outgoing> {
        let ended = |(&(ninja, enemy), stacks): (&(EntityId, EntityId), &Stacks)| {
            let holds = now < stacks.until && self.is_enemy(enemy) && self.live(ninja);
            (!holds).then_some((ninja, enemy))
        };
        let ended: Vec<_> = self.ninjas.ramps.iter().filter_map(ended).collect();
        let mut events = Vec::new();
        for (ninja, enemy) in ended {
            self.ninjas.ramps.remove(&(ninja, enemy));
            events.extend(self.tell_ramp(ninja, enemy, None));
        }
        if !self.ninjas.swords.is_empty() {
            let players = &self.ents.session;
            (self.ninjas.swords).retain(|ninja, _| players.contains_key(ninja));
        }
        events
    }
}
