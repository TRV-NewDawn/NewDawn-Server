//! The target dummies players place. Each one's item places a creature that stands still, is tagged
//! [`DUMMY_TAG`], heals all the time and comes back whole from a hit that would kill it. Such an
//! object is a mob here rather than the bare entity any other object is shown as, so that hits land on
//! it. It never fights, moves or dies, and so gives no experience and no loot.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use libretrv_store::ObjectId;
use tracing::debug;

use crate::content::WorldContent;
use crate::dungeon_runs::ACTIVATE_AFTER;
use crate::effects::has_tag;
use crate::events::{EntityId, Outgoing, WorldEvent};
use crate::instance::Instance;
use crate::mobs::{CREATURE_KIND, MobSeed, Stance};
use crate::objects::ObjectView;
use crate::stats::MAX_HEALTH;

/// The tag of every target dummy's prefab (its 0xD4).
pub(crate) const DUMMY_TAG: &str = "dummy_health";

/// The creatures the install's dummy items place, read with the world's other creatures.
pub(crate) const DUMMIES: [&str; 6] = [
    "npc/events/2022/dummy_cowboy_poster",
    "npc/events/2022/dummy_dino_poster",
    "npc/events/2024/dummy_garx_punchbag",
    "npc/events/feb2022/pirate_decoy_heckbug",
    "npc/events/september2021/blastflower_dummy_fae",
    "npc/events/september2021/blastflower_dummy_undead",
];

/// A dummy's health (chosen: no birth of one was seen). A hit shows its whole damage whatever this is.
const HEALTH: f64 = 100_000_000.0;

/// How often a hurt dummy is whole again (chosen: its own effect heals a tenth every 0.05 s, which is
/// whole in this time, and would send twenty heals a second).
const HEAL: Duration = Duration::from_millis(500);

/// The most dummies of one world that can be hit (chosen); any past them only stands there.
const MOST: usize = 32;

/// The target dummies of one instance.
#[derive(Debug, Default)]
pub(crate) struct Dummies {
    /// Each one's object, and its mob once it stands.
    by_object: BTreeMap<ObjectId, Option<EntityId>>,
    /// The mobs of those taken away, which the next tick removes.
    gone: Vec<EntityId>,
    next_heal: Option<Instant>,
}

impl Dummies {
    /// The dummies among the `placed` objects of an instance.
    pub(crate) fn among<'a>(
        content: &WorldContent,
        placed: impl IntoIterator<Item = &'a ObjectView>,
    ) -> Self {
        let mut dummies = Self::default();
        for object in placed {
            dummies.placed(content, object);
        }
        dummies
    }

    /// `object` was placed: whether it is a dummy, shown as its mob instead.
    pub(crate) fn placed(&mut self, content: &WorldContent, object: &ObjectView) -> bool {
        let prefab = content.prefabs.get(&object.path);
        let dummy =
            prefab.is_some_and(|own| own.kind == CREATURE_KIND && has_tag(&own.tags, DUMMY_TAG));
        let stands = dummy && self.by_object.len() < MOST;
        if stands {
            self.by_object.insert(object.id, None);
        }
        stands
    }

    /// Whether the object `id` is shown as its mob.
    pub(crate) fn holds(&self, id: ObjectId) -> bool {
        self.by_object.contains_key(&id)
    }

    /// The object `id` is gone: whether it was a dummy.
    pub(crate) fn taken(&mut self, id: ObjectId) -> bool {
        let taken = self.by_object.remove(&id);
        self.gone.extend(taken.flatten());
        taken.is_some()
    }
}

impl Instance {
    /// One tick of the target dummies at `now`: the mobs of those taken go, those without one get
    /// theirs, and the hurt ones are whole again every [`HEAL`].
    pub(crate) fn tick_dummies(&mut self, now: Instant) -> Vec<Outgoing> {
        let gone = std::mem::take(&mut self.dummies.gone);
        let mut events = if gone.is_empty() {
            Vec::new()
        } else {
            self.sim.take_away(gone, now)
        };
        if self.dummies.by_object.is_empty() {
            return events;
        }
        let brains = &self.sim.ents.brain;
        let without: Vec<ObjectId> = (self.dummies.by_object.iter())
            .filter(|(_, mob)| mob.is_none_or(|mob| !brains.contains_key(&mob)))
            .map(|(&id, _)| id)
            .collect();
        for id in without {
            events.extend(self.stand_dummy(id, now));
        }
        if self.dummies.next_heal.is_none_or(|next| now >= next) {
            self.dummies.next_heal = Some(now + HEAL);
            let mobs: Vec<EntityId> = self.dummies.by_object.values().flatten().copied().collect();
            for mob in mobs {
                let Some(vitals) = self.sim.ents.vitals.get_mut(&mob) else {
                    continue;
                };
                if vitals.restore(vitals.max) > 0.0 {
                    let health = vitals.now();
                    events.extend(self.to_all(&WorldEvent::MobHealth { mob, health }));
                }
            }
        }
        events
    }

    /// The mob of the dummy `id`, born where its object stands and turned as it is.
    fn stand_dummy(&mut self, id: ObjectId, now: Instant) -> Vec<Outgoing> {
        let content = Arc::clone(self.content());
        let Some(object) = self.objects.get(&id) else {
            return Vec::new();
        };
        let Some(own) = content.prefabs.get(&object.path) else {
            return Vec::new();
        };
        let cell = object.cell;
        // As the object itself would be turned: a quarter turn is -90 degrees.
        let yaw = (-f32::from(object.rotation % 4) * std::f32::consts::FRAC_PI_2)
            .rem_euclid(std::f32::consts::TAU);
        let kind = crate::delves::births::kind(&content, own);
        let mut seed = MobSeed::new(own.path.clone(), &content.data, HEALTH).with_kind(&kind);
        (seed.stance, seed.walks) = (Stance::Immobile, false);
        seed.told.insert(MAX_HEALTH);
        // Shown over its own prefab, as a cave's creatures are.
        seed.delve = Some(Box::new(crate::geode::spawners::own_prefab_birth()));
        let at = [cell.x as f32 + 0.5, cell.y as f32, cell.z as f32 + 0.5];
        let view = self.born(&seed, at, cell.to_array(), yaw, now);
        // Out of the count a dungeon's mobs are held to.
        if let Some(mind) = self.sim.ents.brain.get_mut(&view.entity) {
            mind.resident = true;
        }
        // Its object goes by the mob's entity, which is what a player points at.
        if let Some(object) = self.objects.get_mut(&id) {
            object.entity = Some(view.entity);
        }
        self.dummies.by_object.insert(id, Some(view.entity));
        (self.runs.activations).push((now + ACTIVATE_AFTER, view.entity, false));
        debug!(mob = %view.entity, path = %own.path, "a target dummy stands");
        self.birth_told(&view, now)
    }
}

#[cfg(test)]
mod tests {
    use libretrv_content::tables::{Behaviour, Prefab, Prefabs, prefab_key};
    use libretrv_store::Store;

    use super::*;
    use crate::combat::HitForm;
    use crate::geom::BlockPos;
    use crate::instance::{Hit, Rolls};
    use crate::objects::ObjectSpec;
    use crate::provisional::FLAT_SURFACE_Y;
    use crate::test_rig::{ADMIN, account, class, flat_hit, flat_hub, palette, registry, to};
    use crate::{BlockCatalog, ClassCatalog, PlayerSeed, SessionId};

    /// A placed dummy is shown as a mob and not as an object. A hit takes health, one that would kill
    /// it leaves it whole and alive, it is whole again soon after any other, and it goes when its
    /// object is taken.
    #[test]
    fn placed_dummy_takes_hits_and_never_dies() {
        let mut store = Store::open_in_memory().unwrap();
        let creature = Prefab {
            path: prefab_key(DUMMIES[2]),
            kind: CREATURE_KIND,
            tags: vec![DUMMY_TAG.to_owned()],
            behaviour: Some(Behaviour {
                class: "immobile".to_owned(),
                ..Behaviour::DEFAULT
            }),
            ..Prefab::default()
        };
        let blocks = BlockCatalog::from_palette(&palette()).unwrap();
        let classes = ClassCatalog::from_classes(&[class("knight")]).unwrap();
        let content = Arc::new(
            WorldContent::new(blocks, classes).with_prefabs(Prefabs::from_prefabs([creature])),
        );
        let mut registry = registry(Arc::clone(&content), flat_hub(&content.blocks));
        let hub = registry.ensure_hub(&mut store).unwrap();
        let seed = PlayerSeed::new(account(&mut store, 1));
        registry.join_hub(&mut store, SessionId(1), seed).unwrap();
        let player = registry.player(SessionId(1)).unwrap().entity;
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        registry.tick(t0);

        let spec = ObjectSpec {
            path: DUMMIES[2].to_owned(),
            cell: BlockPos::new(3, FLAT_SURFACE_Y + 1, 3),
            rotation: 1,
            tilt: 0,
        };
        let placed = registry
            .admin_place_objects(&mut store, ADMIN, hub, &[spec], None, None)
            .unwrap();
        assert_eq!(placed.placed.len(), 1);
        let objects = |told: &[Outgoing]| {
            let placed = |event: &&WorldEvent| matches!(event, WorldEvent::ObjectPlaced(_));
            to(told, 1).into_iter().filter(placed).count()
        };
        assert_eq!(objects(&placed.events), 0);
        let born: Vec<EntityId> = (to(&registry.tick(at(50)), 1).into_iter())
            .filter_map(|event| match event {
                WorldEvent::MobSpawned(view) => Some(view.entity),
                _ => None,
            })
            .collect();
        let [mob] = born[..] else {
            panic!("one dummy is born: {born:?}");
        };
        let id = placed.placed[0].id;
        let instance = registry.instance_mut(hub).unwrap();
        assert_eq!(instance.objects[&id].entity, Some(mob));

        // The dummy's health after a hit of `flat` at `ms`, and whether it died.
        let hit = |instance: &mut Instance, flat: i64, ms: u64| {
            let sim = &mut instance.sim;
            let blow = Hit {
                dealer: sim.dealer_of(player, None, at(ms)).unwrap(),
                damage: flat_hit(flat),
                form: HitForm::Direct,
                tags: &[],
                spike: false,
                ramps: true,
            };
            let landing = sim.land(mob, &blow, at(ms), Rolls::Never).unwrap();
            let told = to(&landing.events, 1).into_iter();
            let mut hits = told.filter_map(|event| match event {
                WorldEvent::MobHit {
                    health_after, died, ..
                } => Some((*health_after, *died)),
                _ => None,
            });
            hits.next().unwrap()
        };
        let (left, died) = hit(instance, 1_000, 100);
        assert!(left < HEALTH && !died, "{left}");
        assert_eq!(hit(instance, 2_000_000_000, 150), (HEALTH, false));
        let (left, died) = hit(instance, 1_000, 200);
        assert!(left < HEALTH && !died, "{left}");
        registry.tick(at(700));
        let sim = &registry.instance_mut(hub).unwrap().sim;
        assert_eq!(sim.ents.vitals[&mob].now(), HEALTH);
        assert!(sim.mob_deaths.is_empty());

        registry
            .admin_remove_objects(&mut store, ADMIN, hub, &[id], None)
            .unwrap();
        let told = registry.tick(at(750));
        let gone = |event: &&WorldEvent| matches!(event, WorldEvent::MobRemoved { mob: m, .. } if *m == mob);
        assert_eq!(to(&told, 1).into_iter().filter(gone).count(), 1);
        assert!(registry.instance_mut(hub).unwrap().mob(mob).is_none());
    }
}
