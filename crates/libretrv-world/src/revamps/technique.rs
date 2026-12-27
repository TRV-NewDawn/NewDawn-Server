//! Final Technique of the Neon Ninja's revamp: held to charge, let go to dash. The dash marks who
//! it hits ([`Sim::release_technique`]). Then one slash after another goes through one of the
//! marked at the tick ([`Sim::tick_techniques`]), with a share of its hit for whoever else is on
//! its line. Where the last on each enemy ends, a clone stands.

use std::collections::{BTreeMap, VecDeque};
use std::f32::consts::TAU;
use std::sync::Arc;
use std::time::{Duration, Instant};

use libretrv_content::revamp::{FinalTechnique, Revamp};
use libretrv_content::tables::{AbilityUses, DamageInfo, EffectDetail, Prefabs, prefab_key};

use super::neonninja::{Ninjas, lacks};
use crate::ability_entities::sweep::first_solid;
use crate::ability_entities::{EntitySpawn, Target, distance, meets_line};
use crate::combat::{Dice, HitForm, MOB_HEIGHT};
use crate::error::WorldError;
use crate::events::{EntityId, Outgoing, SessionId, SlashHit, WorldEvent};
use crate::instance::{Hit, Rolls, Sim};
use crate::motion::Blocks;

/// How far short of a wall a slash's end stays, in blocks.
const OFF_WALL: f32 = 0.05;

/// What Final Technique's rules name of the content, and those rules.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TechniqueKit {
    rules: FinalTechnique,
    /// The ability.
    pub(super) ability: String,
    /// What the clients that know nothing of a slash see of it.
    seen: String,
    /// The class gem's effect.
    gem: String,
    /// The stars' fuel type.
    fuel: u32,
    /// A slash's hit from each number of stars on.
    hits: Vec<(f32, DamageInfo)>,
}

impl TechniqueKit {
    pub(super) fn of(
        revamp: &Revamp,
        rules: FinalTechnique,
        abilities: &AbilityUses,
        prefabs: &Prefabs,
    ) -> Result<Self, WorldError> {
        let throw = abilities.get(&rules.throw);
        let pick = throw.and_then(|throw| throw.fuel_pick());
        let pick = pick.ok_or_else(|| lacks(&rules.throw))?;
        let hit = |star: &String| {
            let effect = prefabs.get(star).and_then(|star| star.effect.as_ref());
            match effect.map(|effect| &effect.detail) {
                Some(EffectDetail::Damage(damage)) => Ok(shared(&damage.start.hit, rules.share)),
                _ => Err(lacks(star)),
            }
        };
        let hits: Vec<DamageInfo> = rules.stars.iter().map(hit).collect::<Result<_, _>>()?;
        if hits.is_empty() || hits.len() != pick.tiers.len() {
            return Err(lacks("a star for each tier of the throw"));
        }
        let seen = revamp.path("final_technique_slash");
        if let Some(path) = [&seen, &rules.clone]
            .into_iter()
            .find(|p| prefabs.get(p).is_none())
        {
            return Err(lacks(path));
        }
        Ok(Self {
            ability: revamp.path("final_technique"),
            seen,
            gem: prefab_key(&rules.gem),
            fuel: pick.kind,
            hits: pick.tiers.iter().map(|(from, _)| *from).zip(hits).collect(),
            rules,
        })
    }

    pub(super) fn full_charge(&self) -> Duration {
        seconds(self.rules.charge)
    }

    /// A slash's hit with `stars` held; none counts as one.
    fn hit(&self, stars: f32) -> DamageInfo {
        let met = self.hits.iter().rev().find(|(from, _)| *from <= stars);
        met.unwrap_or(&self.hits[0]).1
    }
}

/// `hit` with `share` of its damage.
fn shared(hit: &DamageInfo, share: f32) -> DamageInfo {
    DamageInfo {
        factor: hit.factor * share,
        flat: (hit.flat as f32 * share).round() as i64,
        health_share: hit.health_share * share,
        ..*hit
    }
}

/// `n` seconds to the nearest millisecond, as the data file means them.
fn seconds(n: f32) -> Duration {
    Duration::from_millis((n.max(0.0) * 1000.0).round() as u64)
}

/// A Final Technique after its release: its slashes to come.
#[derive(Clone, Debug)]
pub(super) struct Technique {
    ninja: EntityId,
    /// Who the dash marked.
    marked: Vec<EntityId>,
    /// Who each slash to come is for, the next first.
    order: VecDeque<EntityId>,
    /// How many slashes it is in all.
    of: u32,
    /// When the next comes.
    due: Instant,
    hit: DamageInfo,
    /// Whether the slashes add to the ramp and gain by it.
    gem: bool,
    /// The last slash on each enemy: the way from the enemy to where it began, and where it ended.
    last: BTreeMap<EntityId, ([f32; 3], [f32; 3])>,
    /// The enemies whose clone stands.
    cloned: Vec<EntityId>,
    /// Who the last slash was for.
    before: Option<EntityId>,
}

impl Ninjas {
    /// Takes `event`, a creature's hit, where it is a slash's that only took health: whether it
    /// did. Any other is told by itself, and ends what was gathered of its creature.
    pub(crate) fn gathers(&mut self, event: &WorldEvent) -> bool {
        let Some((ninja, gathering)) = &mut self.gathering else {
            return false;
        };
        let WorldEvent::MobHit {
            mob,
            attacker,
            died,
            provoked,
            ..
        } = event
        else {
            return false;
        };
        // Another's is one that this one set off.
        if *died || *provoked || attacker != ninja {
            self.gathered.remove(mob);
            return false;
        }
        gathering.push(event.clone());
        true
    }
}

/// One of `among`, drawn, not `but` while there is another; `None` of none.
fn draw(among: &[EntityId], but: Option<EntityId>, dice: &mut Dice) -> Option<EntityId> {
    let others: Vec<EntityId> = (among.iter().copied())
        .filter(|&one| Some(one) != but)
        .collect();
    let from = if others.is_empty() { among } else { &others };
    let at = (dice.unit() * from.len() as f32) as usize;
    from.get(at.min(from.len().saturating_sub(1))).copied()
}

impl Technique {
    /// Draws who each of `slashes` slashes is for.
    fn draw_order(&mut self, slashes: u32, dice: &mut Dice) {
        for _ in 0..slashes {
            let before = self.order.back().copied();
            self.order.extend(draw(&self.marked, before, dice));
        }
    }

    /// Takes `gone` off the marked: what was meant for it goes to those that still have a slash to
    /// come, else to any left; nothing is left of the order when none is.
    fn lose(&mut self, gone: EntityId, dice: &mut Dice) {
        self.marked.retain(|&marked| marked != gone);
        let to_come = |&one: &EntityId| one != gone && self.order.contains(&one);
        let waiting: Vec<EntityId> = self.marked.iter().copied().filter(to_come).collect();
        if self.marked.is_empty() {
            self.order.clear();
        }
        for at in 0..self.order.len() {
            if self.order[at] != gone {
                continue;
            }
            let before = at
                .checked_sub(1)
                .map_or(self.before, |at| Some(self.order[at]));
            let waits = waiting.iter().any(|&one| Some(one) != before);
            let among = if waits { &waiting } else { &self.marked };
            if let Some(one) = draw(among, before, dice) {
                self.order[at] = one;
            }
        }
    }
}

impl Sim {
    /// `ninja` let its Final Technique go at `now` after holding it for `held`, and its dash hit
    /// `hit`: those of them that live are marked, and the slashes to come are drawn, with the hit
    /// its stars give, which are used up.
    pub(crate) fn release_technique(
        &mut self,
        ninja: EntityId,
        held: Duration,
        hit: &[EntityId],
        now: Instant,
    ) -> Vec<Outgoing> {
        let content = Arc::clone(&self.content);
        let Some(kit) = content.ninja.as_ref().map(|kit| &kit.technique) else {
            return Vec::new();
        };
        let rules = &kit.rules;
        let slash = kit.hit(self.fuel.amount(ninja, kit.fuel));
        let mut events = self.spend_fuel(ninja, (kit.fuel, -1.0), now);
        let marked: Vec<EntityId> = (hit.iter().copied())
            .filter(|&enemy| self.is_enemy(enemy))
            .collect();
        if marked.is_empty() {
            return events;
        }
        let of = rules.slashes_of(held.as_secs_f32());
        let mut technique = Technique {
            ninja,
            marked: marked.clone(),
            order: VecDeque::new(),
            of,
            due: now + seconds(rules.first),
            hit: slash,
            gem: self
                .effects
                .on(ninja)
                .any(|effect| effect.prefab == kit.gem),
            last: BTreeMap::new(),
            cloned: Vec::new(),
            before: None,
        };
        technique.draw_order(of, &mut self.dice);
        events.extend(self.to_knowing(&WorldEvent::EnemiesMarked {
            ninja,
            marked,
            slashes: of,
        }));
        self.ninjas.techniques.push(technique);
        events
    }

    /// The slashes due by `now`, over `blocks`.
    pub(crate) fn tick_techniques(&mut self, blocks: &Blocks, now: Instant) -> Vec<Outgoing> {
        let mut events = Vec::new();
        if self.ninjas.techniques.is_empty() {
            return events;
        }
        let content = Arc::clone(&self.content);
        let Some(kit) = content.ninja.as_ref().map(|kit| &kit.technique) else {
            return events;
        };
        let apart = seconds(kit.rules.apart);
        for mut technique in std::mem::take(&mut self.ninjas.techniques) {
            while !technique.order.is_empty() && technique.due <= now && self.may_slash(&technique)
            {
                events.extend(self.next_slash(blocks, kit, &mut technique, now));
                technique.due += apart;
            }
            if !technique.order.is_empty() && self.may_slash(&technique) {
                self.ninjas.techniques.push(technique);
            }
        }
        let gathered = std::mem::take(&mut self.ninjas.gathered);
        if self.players.values().any(|player| !player.knows_revamps) {
            let gathered: Vec<WorldEvent> = gathered.into_values().collect();
            let told = self.to_all_each(&gathered).into_iter();
            events.extend(told.filter(|told| !self.knows(told.to)));
        }
        events
    }

    /// Whether the ninja of `technique` is there, alive and still one.
    fn may_slash(&self, technique: &Technique) -> bool {
        let kit = self.content.ninja.as_ref();
        let player = self.player_of(technique.ninja).map(|(_, player)| player);
        player.is_some_and(|player| {
            player.death.is_none()
                && kit.is_some_and(|kit| player.bar.contains(&kit.technique.ability))
        })
    }

    /// The next slash of `technique` over `blocks` at `now`, or none once nobody is left of the
    /// marked, whose clones then stand where the last on each ended.
    fn next_slash(
        &mut self,
        blocks: &Blocks,
        kit: &TechniqueKit,
        technique: &mut Technique,
        now: Instant,
    ) -> Vec<Outgoing> {
        let mut events = Vec::new();
        let gone: Vec<EntityId> = (technique.marked.iter().copied())
            .filter(|&enemy| !self.is_enemy(enemy))
            .collect();
        for enemy in gone {
            events.extend(self.lose_marked(blocks, kit, technique, enemy, now));
        }
        let Some(enemy) = technique.order.pop_front() else {
            return events;
        };
        let Some(centre) = self.box_centre(enemy, now) else {
            return events;
        };
        let ninja = technique.ninja;
        let before = technique.last.get(&enemy).map(|(side, _)| *side);
        let (side, reach) = self.side_of_slash(blocks, kit, centre, before);
        let [from, to] = [reach, -reach].map(|by| [0, 1, 2].map(|k| centre[k] + side[k] * by));
        technique.last.insert(enemy, (side, to));
        technique.before = Some(enemy);

        let damage = [self.dice.unit(), self.dice.unit()];
        let Some(dealer) = self.dealer_of(ninja, None, now) else {
            return events;
        };
        let radius = kit.rules.radius;
        let others = self.on_line(
            (ninja, enemy),
            (from, to),
            (centre, reach + radius),
            radius,
            now,
        );
        let blow = |share: f32, ramps: bool| Hit {
            dealer,
            damage: shared(&technique.hit, share),
            form: HitForm::Direct,
            tags: &[],
            spike: false,
            ramps,
        };
        let mut landed = Vec::new();
        self.ninjas.gathering = Some((ninja, Vec::new()));
        let whole = blow(1.0, technique.gem);
        let landing = self.land(enemy, &whole, now, Rolls::Given(&damage, 0));
        landed.extend(landing.into_iter().flat_map(|landing| landing.events));
        let part = blow(kit.rules.collateral, false);
        for other in others {
            let landing = self.land(other, &part, now, Rolls::Given(&damage, 0));
            landed.extend(landing.into_iter().flat_map(|landing| landing.events));
        }
        if technique.gem {
            landed.extend(self.add_stack(ninja, enemy, now));
        }
        let gathered = self.ninjas.gathering.take().map(|(_, hits)| hits);
        let gathered = gathered.unwrap_or_default();
        let hits = gathered.iter().filter_map(SlashHit::of).collect();
        let last_of = gathered.into_iter().filter_map(|hit| match hit {
            WorldEvent::MobHit { mob, .. } => Some((mob, hit)),
            _ => None,
        });
        self.ninjas.gathered.extend(last_of);
        let left = technique.order.len();
        let last = !technique.order.contains(&enemy) || self.ents.dead(enemy);
        let last = last && !technique.cloned.contains(&enemy);
        events.extend(self.to_knowing(&WorldEvent::Slashed {
            ninja,
            enemy,
            from,
            to,
            number: technique.of - u32::try_from(left).unwrap_or(0),
            of: technique.of,
            last,
            at: technique.due,
            hits,
        }));
        events.extend(self.show_slash(blocks, kit, (ninja, enemy), (from, to), now));
        events.extend(landed);
        if self.ents.dead(enemy) {
            events.extend(self.lose_marked(blocks, kit, technique, enemy, now));
        } else if last {
            events.extend(self.leave_clone(blocks, kit, technique, enemy, now));
        }
        events
    }

    /// `enemy` is no longer there to be slashed: its clone stands where the last slash on it
    /// ended, and the others of `technique` take what was meant for it.
    fn lose_marked(
        &mut self,
        blocks: &Blocks,
        kit: &TechniqueKit,
        technique: &mut Technique,
        enemy: EntityId,
        now: Instant,
    ) -> Vec<Outgoing> {
        technique.lose(enemy, &mut self.dice);
        self.leave_clone(blocks, kit, technique, enemy, now)
    }

    /// The clone of `technique` where the last slash on `enemy` ended: one an enemy, none for one
    /// never slashed.
    fn leave_clone(
        &mut self,
        blocks: &Blocks,
        kit: &TechniqueKit,
        technique: &mut Technique,
        enemy: EntityId,
        now: Instant,
    ) -> Vec<Outgoing> {
        let Some(&(_, at)) = technique.last.get(&enemy) else {
            return Vec::new();
        };
        if technique.cloned.contains(&enemy) {
            return Vec::new();
        }
        technique.cloned.push(enemy);
        let spawn = EntitySpawn {
            parent: Some(technique.ninja),
            ..EntitySpawn::new(&kit.rules.clone, at, technique.ninja)
        };
        self.spawn_at(blocks, spawn, now, 0)
    }

    /// Whether the client of `session`'s player knows the revamps.
    fn knows(&self, session: SessionId) -> bool {
        (self.players.get(&session)).is_some_and(|player| player.knows_revamps)
    }

    /// `event`, one of a revamp's own, to the players whose clients know it.
    fn to_knowing(&self, event: &WorldEvent) -> Vec<Outgoing> {
        let mut events = self.to_all(event);
        events.retain(|told| self.knows(told.to));
        events
    }

    /// What the clients that know nothing of a slash of `ninja` on `enemy` along `(from, to)` see
    /// of it: a bullet that meets nothing. None where all know.
    fn show_slash(
        &mut self,
        blocks: &Blocks,
        kit: &TechniqueKit,
        (ninja, enemy): (EntityId, EntityId),
        (from, to): ([f32; 3], [f32; 3]),
        now: Instant,
    ) -> Vec<Outgoing> {
        let mut others = self.told_of_cast(enemy);
        others.retain(|&session| !self.knows(session));
        if others.is_empty() {
            return Vec::new();
        }
        let crosses = kit.rules.crosses.max(f32::EPSILON);
        let velocity = [0, 1, 2].map(|k| (to[k] - from[k]) / crosses);
        let spawn = EntitySpawn {
            yaw: Some(velocity[0].atan2(velocity[2])),
            velocity,
            life: Some(crosses),
            mask: Some(0),
            told: Some(others),
            ..EntitySpawn::new(&kit.seen, from, ninja)
        };
        self.spawn_at(blocks, spawn, now, 0)
    }

    /// The enemies of `ninja` other than `enemy` whose bodies the line `(from, to)` meets within
    /// `radius`, `ball` a ball about it.
    fn on_line(
        &self,
        (ninja, enemy): (EntityId, EntityId),
        line: ([f32; 3], [f32; 3]),
        ball: ([f32; 3], f32),
        radius: f32,
        now: Instant,
    ) -> Vec<EntityId> {
        let side = self.side_of(ninja, false);
        let near = |(id, feet): &(EntityId, [f32; 3])| match self.ents.body.get(id) {
            Some(body) => body.may_meet(*feet, ball),
            None => distance(*feet, ball.0) <= ball.1 + MOB_HEIGHT,
        };
        let standing = self.standing([Some(ninja), Some(enemy)], side.0, now);
        let met = |target: &Target| target.hostile && meets_line(target, line, radius);
        (standing.filter(near))
            .map(|(id, feet)| self.target_as(id, feet, side, now))
            .filter(met)
            .map(|target| target.entity)
            .collect()
    }

    /// From which side a slash on an enemy whose middle is `centre` comes, as a unit way from
    /// there, and how far from there it begins and ends. `before` is the side the last one on it
    /// came from.
    fn side_of_slash(
        &mut self,
        blocks: &Blocks,
        kit: &TechniqueKit,
        centre: [f32; 3],
        before: Option<[f32; 3]>,
    ) -> ([f32; 3], f32) {
        let rules = &kit.rules;
        // How far a slash through the enemy has room both ways.
        let room = |side: [f32; 3]| {
            let ways = [rules.reach, -rules.reach].map(|by| {
                let end = [0, 1, 2].map(|k| centre[k] + side[k] * by);
                match first_solid(centre, end, blocks) {
                    Some(share) => (share * rules.reach - OFF_WALL).max(0.0),
                    None => rules.reach,
                }
            });
            ways[0].min(ways[1])
        };
        let near = rules.turn.to_radians().cos();
        let far_off = |side: [f32; 3]| {
            before.is_none_or(|last| (0..3).map(|k| side[k] * last[k]).sum::<f32>() <= near)
        };
        let mut freest = None;
        for _ in 0..rules.draws.max(1) {
            let yaw = self.dice.unit() * TAU;
            let tilt = (self.dice.unit() * 2.0 - 1.0) * rules.tilt.to_radians();
            let flat = tilt.cos();
            let side = [yaw.sin() * flat, tilt.sin(), yaw.cos() * flat];
            let has = room(side);
            if has >= rules.reach && far_off(side) {
                return (side, has);
            }
            if freest.is_none_or(|(_, most)| has > most) {
                freest = Some((side, has));
            }
        }
        match (before, freest) {
            (Some(last), _) => {
                let opposite = last.map(|k| -k);
                (opposite, room(opposite))
            }
            (None, Some(freest)) => freest,
            (None, None) => ([0.0, 0.0, 1.0], 0.0),
        }
    }
}
