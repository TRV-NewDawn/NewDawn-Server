//! The Neon Ninja's revamp by its own data file (data/revamps/neonninja.yaml), on made-up prefabs
//! at the paths it names: the energy swords' ramp, and Final Technique from the hold to the clones.

use libretrv_content::revamp::{NeonNinja, Revamp};
use libretrv_content::tables::{
    DASH_COMPONENT, Dash, FUEL_PICK_USE, FuelDef, FuelDefs, FuelMode, FuelPick,
};

use super::*;

const TECHNIQUE: &str = "abilities/neonninja/revamp/final_technique";
const BLADE: &str = "abilities/neonninja/revamp/energy_blade_effect_shoot";
const SWORD: &str = "abilities/neonninja/revamp/energy_blade_effect_bullet";
const SEEN: &str = "abilities/neonninja/revamp/final_technique_slash";
const ITEM: u64 = 9_050;

/// The stars' fuel.
const STARS: u32 = 2;

fn numbers() -> NeonNinja {
    let ninja = Revamp::of_class("neonninja").unwrap();
    ninja.numbers().unwrap()
}

/// Alice (session 1), a ninja of the revamp with 100 physical damage who stands at the hub's
/// spawn, and session 2, which bears the mobs, away from it all.
fn ninja() -> (Rig, EntityId) {
    ninja_with(|seed| seed)
}

/// [`ninja`] with her seed changed by `change`.
fn ninja_with(change: impl FnOnce(PlayerSeed) -> PlayerSeed) -> (Rig, EntityId) {
    let rules = numbers().final_technique;
    let mut dash = hit(50, "");
    dash.hit.factor = 4.5;
    let dash = AbilityUse {
        path: TECHNIQUE.into(),
        components: vec![DASH_COMPONENT],
        slot_type: Some(3),
        kind: UseKind::Dash(Dash {
            hit: dash.clone(),
            slow: 0.5,
            cost: 0,
            cooldown: rules.cooldown,
        }),
        hits: vec![(DASH_COMPONENT, 1, dash)],
        ..AbilityUse::default()
    };
    let mut blade = piercer(30.0, 0.8);
    blade.path = BLADE.into();
    if let UseKind::Shooter(shooter) = &mut blade.kind {
        shooter.bullets = vec![SWORD.into()];
    }
    let throw = AbilityUse {
        path: rules.throw.clone(),
        components: vec![FUEL_PICK_USE],
        kind: UseKind::FuelPick(FuelPick {
            kind: STARS,
            tiers: vec![(1.0, "a".into()), (2.0, "b".into()), (3.0, "c".into())],
            cooldown: 0.0,
            field_3: false,
        }),
        ..AbilityUse::default()
    };
    let star = |(path, factor): (&String, f32)| {
        let mut start = hit(0, "");
        (start.hit.factor, start.hit.critical) = (factor, 1.0);
        let damage = DamageOverTime {
            start,
            ..over_time()
        };
        effect(
            path,
            0x138,
            0.0,
            &[],
            EffectDetail::Damage(Box::new(damage)),
        )
    };
    let mut prefabs: Vec<Prefab> = rules.stars.iter().zip([1.0, 2.0, 4.0]).map(star).collect();
    let mut clone = decoy();
    clone.path = rules.clone.clone();
    prefabs.extend([
        projectile(SWORD, 0x40F, None, hit(100, ""), 0.0),
        projectile(SEEN, 0, None, hit(0, ""), 0.0),
        clone,
        effect(&rules.gem, 0x1D2, -1.0, &[], EffectDetail::Bare),
    ]);
    let mut rig = Rig::with_content(vec![dash, blade, throw], prefabs, |content| {
        let stars = FuelDef {
            max: 3.0,
            mode: FuelMode::Keep,
            rate: 0.0,
            flags: vec![1],
        };
        let content = content.with_fuels(FuelDefs::from_defs([(STARS, stars)]));
        let ninja = Revamp::of_class("neonninja").unwrap();
        content.with_revamps(vec![Arc::clone(ninja)]).unwrap()
    });
    let alice = rig.join_armed(1, |mut seed| {
        seed.base_stats[PHYSICAL_DAMAGE] = 100.0;
        seed.base_stats[MAX_ENERGY] = 100.0;
        seed.base_stats[crate::stats::MAX_HEALTH] = 1e9;
        change(seed.with_revamps_known(true))
    });
    rig.join(2);
    let bar = vec![TECHNIQUE.to_owned()];
    let t0 = rig.t0;
    rig.registry.wear(SessionId(1), Vec::new(), bar, t0);
    (rig, alice)
}

/// A mob that outlives anything here.
fn tough() -> MobSeed {
    MobSeed::new("testmob", Data::builtin(), 1e9)
}

/// One slash as it was told.
#[derive(Clone, Debug, PartialEq)]
struct Slash {
    enemy: EntityId,
    from: [f32; 3],
    to: [f32; 3],
    number: u32,
    of: u32,
    last: bool,
    /// When it was due and when it was told, in milliseconds of the rig.
    at: (u64, u64),
    /// Whom it hit, in order, with how much and whether it was critical.
    hit: Vec<(EntityId, i64, bool)>,
    /// Its enemy's own middle then; `None` for one it killed.
    middle: Option<[f32; 3]>,
}

impl Slash {
    /// How far its middle is off its enemy's.
    fn off(&self) -> f32 {
        let own = [0, 1, 2].map(|k| (self.from[k] + self.to[k]) / 2.0);
        self.middle.map_or(0.0, |middle| distance(own, middle))
    }

    fn length(&self) -> f32 {
        distance(self.from, self.to)
    }

    /// The way from the enemy to where it began.
    fn side(&self) -> [f32; 3] {
        unit([0, 1, 2].map(|k| self.from[k] - self.to[k])).unwrap()
    }
}

/// The degrees between two unit ways.
fn apart(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dot: f32 = (0..3).map(|k| a[k] * b[k]).sum();
    dot.clamp(-1.0, 1.0).acos().to_degrees()
}

/// What a use of Final Technique told Alice.
struct Used {
    release: Vec<Outgoing>,
    slashes: Vec<Slash>,
    /// Where each clone stands and when it came.
    clones: Vec<([f32; 3], u64)>,
    /// The ramp changes of the time after the release: the enemy and its stacks.
    ramps: Vec<(EntityId, u32)>,
}

/// Alice, at (0.5, 0.5), holds Final Technique from `start` for `held` ms and dashes along x to
/// `to`; the 4 s after it.
fn technique(rig: &mut Rig, (start, held): (u64, u64), to_x: f32) -> Used {
    rig.input(1, start, begin(ITEM, 1, TECHNIQUE));
    let done = start + held;
    let aim = AbilityInput::PositionTarget {
        counter: 1,
        target: [to_x, GROUND, 0.5],
        position: [0.5, GROUND, 0.5],
    };
    rig.input(1, done, aim);
    let release = rig.input(1, done, end(1, TECHNIQUE));
    let mut used = Used {
        release,
        slashes: Vec::new(),
        clones: Vec::new(),
        ramps: Vec::new(),
    };
    for ms in (done + 10..done + 4_000).step_by(10) {
        let events = rig.tick(ms);
        used.read(rig, &events, ms);
    }
    used
}

impl Used {
    fn read(&mut self, rig: &Rig, events: &[Outgoing], ms: u64) {
        for event in to(events, 1) {
            match event {
                WorldEvent::Slashed {
                    enemy,
                    from,
                    to,
                    number,
                    of,
                    last,
                    at,
                    hits,
                    ..
                } => {
                    let due = at.duration_since(rig.t0).as_millis() as u64;
                    self.slashes.push(Slash {
                        enemy: *enemy,
                        from: *from,
                        to: *to,
                        number: *number,
                        of: *of,
                        last: *last,
                        at: (due, ms),
                        hit: (hits.iter())
                            .map(|hit| (hit.mob, hit.amount as i64, hit.critical))
                            .collect(),
                        middle: rig.view().sim.box_centre(*enemy, rig.at(ms)),
                    });
                }
                WorldEvent::MobHit {
                    mob,
                    amount,
                    critical,
                    ..
                } => {
                    // One that killed; a clone's end is a hit too.
                    if let Some(slash) = self.slashes.last_mut().filter(|s| s.at.1 == ms) {
                        slash.hit.push((*mob, *amount as i64, *critical));
                    }
                }
                WorldEvent::MinionSpawned(view) => self.clones.push((view.position, ms)),
                WorldEvent::RampChanged { enemy, stacks, .. } => self.ramps.push((*enemy, *stacks)),
                _ => {}
            }
        }
    }

    fn enemies(&self) -> Vec<EntityId> {
        self.slashes.iter().map(|slash| slash.enemy).collect()
    }
}

/// Alice's stars set to `stars`.
fn stars(rig: &mut Rig, alice: EntityId, stars: f32) {
    rig.instance().sim.fuel.seed(alice, STARS, stars);
}

/// Alice's class gem on.
fn gem(rig: &mut Rig, alice: EntityId) {
    let gem = numbers().final_technique.gem;
    rig.outside(0, |instance, now| {
        let applied = instance
            .sim
            .apply_system(alice, std::slice::from_ref(&gem), now);
        drop(applied);
        assert!(
            instance
                .sim
                .effects
                .on(alice)
                .any(|held| held.prefab == gem)
        );
    });
}

// the ramp

/// An enemy whose stacks changed, and how many it has now.
type Ramped = (EntityId, u32);

/// Alice throws an energy sword from `x` along +x at `ms`; the hits and the ramp changes by the
/// time it is through.
fn sword(rig: &mut Rig, alice: EntityId, x: f32, ms: u64) -> (Vec<(EntityId, i64)>, Vec<Ramped>) {
    rig.place(1, x, 0.5);
    let way = ([x, GROUND + 1.0, 0.5], [1.0, 0.0, 0.0]);
    let mut events = rig.outside(ms, |instance, now| {
        instance.fire(shot(alice, BLADE, 1, way, now), now)
    });
    for later in 1..=9 {
        events.extend(rig.tick(ms + later * 100));
    }
    let ramps = to(&events, 1).into_iter().filter_map(|event| match event {
        WorldEvent::RampChanged { enemy, stacks, .. } => Some((*enemy, *stacks)),
        _ => None,
    });
    (hurt(&events), ramps.collect())
}

/// Every energy sword puts a stack on the first enemy it meets and on none behind it, and each
/// stack raises what that enemy takes from the next hit on, up to the most.
#[test]
fn swords_stack_on_the_first_enemy() {
    let (mut rig, alice) = ninja();
    let [near, far] = [3.5, 9.5].map(|x| rig.mob_at(rooted(), x, 0.5));
    let most = numbers().ramp.most;
    for sword_no in 0..most + 2 {
        let held = sword_no.min(most);
        let (hits, ramps) = sword(&mut rig, alice, 0.5, u64::from(sword_no) * 1_000);
        let raised = 100 + 10 * i64::from(held);
        assert_eq!(hits, [(near, raised), (far, 100)], "sword {sword_no}");
        assert_eq!(ramps, [(near, (held + 1).min(most))]);
    }
}

/// A mob that stands still.
fn rooted() -> MobSeed {
    let mut seed = tough();
    seed.prefab = Some(Arc::new(Prefab {
        tags: vec![NO_AGGRO.into()],
        ..Prefab::default()
    }));
    seed
}

/// Another first enemy ends the stacks of the one before and begins with one; without a new one
/// they lapse; and they raise what Alice does alone, whatever it is.
#[test]
fn stacks_end_with_another_enemy_or_with_time() {
    let (mut rig, alice) = ninja();
    let [near, far] = [3.5, 9.5].map(|x| rig.mob_at(rooted(), x, 0.5));
    sword(&mut rig, alice, 0.5, 0);
    sword(&mut rig, alice, 0.5, 1_000);
    // From between them the far one is the first.
    let (hits, ramps) = sword(&mut rig, alice, 6.5, 2_000);
    assert_eq!((hits, ramps), (vec![(far, 100)], vec![(near, 0), (far, 1)]));
    let bob = rig.registry.player(SessionId(2)).unwrap().entity;
    let blow = |rig: &mut Rig, by: EntityId, ms: u64| {
        let events = rig.outside(ms, |instance, now| {
            let (sim, blocks) = instance.sim_and_blocks();
            let targets: Vec<Target> = (sim.targets(by, now).into_iter())
                .filter(|target| target.entity == far)
                .collect();
            sim.hit_targets(&blocks, (by, by, None), (&targets, &hit(100, "")), now, 0)
        });
        hurt(&events)[0].1
    };
    assert_eq!(
        (blow(&mut rig, alice, 3_000), blow(&mut rig, bob, 3_000)),
        (110, 100)
    );
    // It came within the 40 ms after 2 s; it lasts 4 s.
    let ends = |events: &[Outgoing]| {
        let over = |event: &&WorldEvent| matches!(event, WorldEvent::RampChanged { stacks: 0, .. });
        to(events, 1).into_iter().filter(over).count()
    };
    assert_eq!(
        (ends(&rig.tick(5_950)), blow(&mut rig, alice, 5_950)),
        (0, 110)
    );
    assert_eq!(
        (ends(&rig.tick(6_300)), blow(&mut rig, alice, 6_300)),
        (1, 100)
    );
}

// Final Technique

/// The hold costs nothing and starts no cooldown; the release does, and marks those the dash hit.
/// The slashes come from 150 ms on, one every 100 ms, as many as the hold gives.
#[test]
fn release_marks_and_slashes_follow() {
    for (held, wanted) in [(20, 8), (750, 12), (1_500, 15), (2_600, 15)] {
        let (mut rig, alice) = ninja();
        let hit = [3.5, 6.5].map(|x| rig.mob_at(tough(), x, 0.5));
        rig.mob_at(tough(), 30.5, 0.5);
        let pressed = rig.input(1, 0, begin(ITEM, 1, TECHNIQUE));
        let cools = |event: &&WorldEvent| matches!(event, WorldEvent::CooldownStarted { .. });
        assert!(!to(&pressed, 1).iter().any(cools));
        let cancelled = AbilityInput::Cancel { counter: 1 };
        rig.input(1, 0, cancelled);
        let used = technique(&mut rig, (10, held), 8.5);
        let told = to(&used.release, 1);
        let cooldown = told.iter().find_map(|event| match event {
            WorldEvent::CooldownStarted { started, .. } => Some(started.cooldown.duration),
            _ => None,
        });
        assert_eq!(cooldown, Some(numbers().final_technique.cooldown));
        assert!(
            !told
                .iter()
                .any(|event| matches!(event, WorldEvent::EnergySet { .. }))
        );
        assert_eq!(hurt(&used.release), hit.map(|mob| (mob, 500)));
        let marked = WorldEvent::EnemiesMarked {
            ninja: alice,
            marked: hit.to_vec(),
            slashes: wanted,
        };
        assert!(told.contains(&&marked) && !to(&used.release, 2).contains(&&marked));
        let numbers: Vec<u32> = used.slashes.iter().map(|slash| slash.number).collect();
        assert_eq!(numbers, (1..=wanted).collect::<Vec<_>>(), "{held} ms held");
        for slash in &used.slashes {
            let due = 10 + held + 150 + 100 * u64::from(slash.number - 1);
            assert_eq!((slash.of, slash.at.0), (wanted, due));
            assert!(
                slash.at.1 >= due && slash.at.1 < due + 10,
                "at the first tick from then"
            );
            assert!(hit.contains(&slash.enemy));
        }
    }
}

/// A client that knows nothing of the revamp is told of no slash; it is shown a bullet that runs
/// along each and meets nothing, and what the slashes of a tick did to a creature as one hit.
/// Players too far off to be shown the enemy are told of none of it.
#[test]
fn other_clients_are_shown_a_bullet() {
    let (mut rig, _) = ninja();
    rig.join_armed(3, |seed| seed.with_revamps_known(true));
    rig.join(4);
    for far in [3, 4] {
        rig.place(far, 200.5, 0.5);
    }
    let mob = rig.mob_at(tough(), 4.5, 0.5);
    let done = 10;
    rig.input(1, 0, begin(ITEM, 1, TECHNIQUE));
    let aim = AbilityInput::PositionTarget {
        counter: 1,
        target: [8.5, GROUND, 0.5],
        position: [0.5, GROUND, 0.5],
    };
    rig.input(1, done, aim);
    rig.input(1, done, end(1, TECHNIQUE));
    let events = rig.tick(done + 150);
    let slash = to(&events, 1).into_iter().find_map(|event| match event {
        WorldEvent::Slashed { from, to, .. } => Some((*from, *to)),
        _ => None,
    });
    let (from, end) = slash.unwrap();
    assert!(born(&events).is_empty(), "who knows it draws it");
    let [bullet] = told_of(&events, 2, |event| {
        matches!(
            event,
            WorldEvent::AbilityEntitySpawned(_) | WorldEvent::Slashed { .. }
        )
    })[..] else {
        panic!("one bullet, no slash");
    };
    let WorldEvent::AbilityEntitySpawned(view) = bullet else {
        panic!("{bullet:?}");
    };
    assert_eq!(
        (view.prefab.as_str(), view.position, view.mask),
        (SEEN, from, Some(0))
    );
    let (velocity, life) = (view.velocity.unwrap(), view.life.unwrap());
    let flown = [0, 1, 2].map(|k| from[k] + velocity[k] * life);
    assert!(distance(flown, end) < 1e-3);
    let of_slash = |event: &WorldEvent| {
        matches!(
            event,
            WorldEvent::Slashed { .. }
                | WorldEvent::MobHit { .. }
                | WorldEvent::AbilityEntitySpawned(_)
        )
    };
    for far in [3, 4] {
        assert!(told_of(&events, far, of_slash).is_empty());
    }
    // The next two slashes at one tick.
    let hits = |events: &[Outgoing], session| -> Vec<f64> {
        let hit = |event: &&WorldEvent| match event {
            WorldEvent::MobHit {
                mob: hit,
                health_after,
                ..
            } if *hit == mob => Some(*health_after),
            _ => None,
        };
        to(events, session).iter().filter_map(hit).collect()
    };
    assert_eq!((hits(&events, 1).len(), hits(&events, 2).len()), (0, 1));
    let events = rig.tick(done + 350);
    let left = rig.instance().sim.ents.vitals.get(&mob).unwrap().now();
    assert_eq!((hits(&events, 1), hits(&events, 2)), (vec![], vec![left]));
    let gone = |event: &WorldEvent| matches!(event, WorldEvent::AbilityEntityGone { .. });
    let of = |session| told_of(&events, session, gone).len();
    assert_eq!((of(1), of(2)), (0, 1));
}

#[test]
fn nobody_marked_nobody_slashed() {
    let (mut rig, alice) = ninja();
    rig.mob_at(tough(), 30.5, 0.5);
    stars(&mut rig, alice, 2.0);
    let used = technique(&mut rig, (0, 1_500), 8.5);
    let marked = |event: &&WorldEvent| matches!(event, WorldEvent::EnemiesMarked { .. });
    assert!(!to(&used.release, 1).iter().any(marked));
    assert!(used.slashes.is_empty() && used.clones.is_empty());
}

/// A slash deals 70 % of the star of the stars held at the release, one for none, and they are
/// used up.
#[test]
fn slashes_take_their_damage_from_the_stars() {
    for (held, factor) in [(0.0, 1.0), (1.0, 1.0), (2.0, 2.0), (3.0, 4.0)] {
        let (mut rig, alice) = ninja();
        let mob = rig.mob_at(tough(), 3.5, 0.5);
        stars(&mut rig, alice, held);
        let used = technique(&mut rig, (0, 10), 8.5);
        let left = rig.instance().sim.fuel.amount(alice, STARS);
        assert_eq!(left, 0.0);
        let whole = (factor * 100.0f32 * 0.7).round() as i64;
        for slash in &used.slashes {
            let [(hit, amount, _)] = slash.hit[..] else {
                panic!("{slash:?}");
            };
            assert!(
                hit == mob && (amount - whole).abs() <= 1,
                "{held} stars: {amount}"
            );
        }
    }
}

/// The slashes go from one of the marked to another at random, never the same twice in a row while
/// there is another.
#[test]
fn slashes_chain_among_the_marked() {
    let mut orders = BTreeSet::new();
    for _ in 0..4 {
        let (mut rig, _) = ninja();
        let mobs = [2.5, 4.5, 6.5].map(|x| rig.mob_at(tough(), x, 0.5));
        // Other rolls each time, as the instance's dice are seeded alike.
        for _ in 0..orders.len() * 7 {
            rig.instance().sim.dice.unit();
        }
        let used = technique(&mut rig, (0, 1_500), 8.5);
        let order: Vec<_> = (used.enemies().iter())
            .map(|enemy| mobs.iter().position(|mob| mob == enemy).unwrap())
            .collect();
        assert_eq!(order.len(), 15);
        assert!(order.windows(2).all(|pair| pair[0] != pair[1]), "{order:?}");
        orders.insert(order);
    }
    assert!(orders.len() > 1, "{orders:?}");
    // One alone takes all.
    let (mut rig, _) = ninja();
    let mob = rig.mob_at(tough(), 4.5, 0.5);
    assert_eq!(technique(&mut rig, (0, 10), 8.5).enemies(), [mob; 8]);
}

/// Whoever else is on a slash's line takes 20 % of it, marked or not, each as critical as it is.
#[test]
fn others_on_the_line_take_a_fifth() {
    let (mut rig, alice) = ninja_with(|mut seed| {
        seed.base_stats[crate::combat::CRITICAL_HIT_CHANCE] = 500.0;
        seed.base_stats[crate::combat::CRITICAL_HIT_DAMAGE] = 100.0;
        seed
    });
    // Two beside each other, one of them past the dash's end.
    let mobs = [7.5, 9.6].map(|x| rig.mob_at(rooted(), x, 0.5));
    stars(&mut rig, alice, 3.0);
    let used = technique(&mut rig, (0, 1_500), 7.0);
    let marked = &used.enemies()[0];
    assert!(
        used.enemies().iter().all(|enemy| enemy == marked),
        "the dash hit one"
    );
    let (mut both, mut criticals) = (0, BTreeSet::new());
    for slash in &used.slashes {
        let (enemy, whole, critical) = slash.hit[0];
        assert_eq!(enemy, slash.enemy, "its own first");
        criticals.insert(critical);
        for &(other, amount, also) in &slash.hit[1..] {
            assert!(mobs.contains(&other) && other != enemy);
            assert_eq!((amount, also), (whole / 5, critical));
            both += 1;
        }
    }
    assert!(both > 0, "some slash goes through both: {:?}", used.slashes);
    assert_eq!(criticals.len(), 2, "half are critical: {:?}", used.slashes);
}

/// Each of the marked is left one clone, under the end of the last slash on it, as that ends.
#[test]
fn a_clone_stands_where_the_last_slash_ended() {
    let (mut rig, _) = ninja();
    for x in [2.5, 4.5, 6.5] {
        rig.mob_at(tough(), x, 0.5);
    }
    let used = technique(&mut rig, (0, 1_500), 8.5);
    let lasts: Vec<&Slash> = used.slashes.iter().filter(|slash| slash.last).collect();
    let mut enemies: Vec<_> = lasts.iter().map(|slash| slash.enemy).collect();
    enemies.dedup();
    assert_eq!((lasts.len(), enemies.len(), used.clones.len()), (3, 3, 3));
    for (slash, (at, ms)) in lasts.iter().zip(&used.clones) {
        let after = |other: &&Slash| other.enemy == slash.enemy && other.number > slash.number;
        assert!(!used.slashes.iter().any(|other| after(&other)));
        assert_eq!(slash.at.1, *ms);
        assert!(
            near(at[0], slash.to[0]) && near(at[2], slash.to[2]),
            "{at:?} {slash:?}"
        );
    }
}

/// The slash that kills an enemy is its last. The others take what was still meant for it, and
/// once nobody is left, the rest is lost.
#[test]
fn the_dead_leave_their_slashes_to_the_others() {
    let (mut rig, alice) = ninja();
    stars(&mut rig, alice, 3.0);
    // The dash's 500, and then two slashes of 280 each.
    let frail = || MobSeed::new("testmob", Data::builtin(), 1_000.0);
    let weak = rig.mob_at(frail(), 2.5, 0.5);
    let strong = rig.mob_at(tough(), 6.5, 0.5);
    let used = technique(&mut rig, (0, 1_500), 8.5);
    let on = |enemy| {
        used.slashes
            .iter()
            .filter(move |slash| slash.enemy == enemy)
    };
    assert_eq!((on(weak).count(), on(strong).count()), (2, 13));
    assert!(on(weak).next_back().unwrap().last && !on(weak).next().unwrap().last);
    assert_eq!(used.clones.len(), 2);

    let (mut rig, alice) = ninja();
    stars(&mut rig, alice, 3.0);
    let mobs = [2.5, 6.5].map(|x| rig.mob_at(frail(), x, 0.5));
    let used = technique(&mut rig, (0, 1_500), 8.5);
    assert_eq!((used.slashes.len(), used.clones.len()), (4, 2));
    assert!(mobs.iter().all(|mob| used.enemies().contains(mob)));

    // Alice's own death ends it.
    let (mut rig, alice) = ninja();
    rig.mob_at(tough(), 4.5, 0.5);
    technique_until_death(&mut rig, alice);
}

fn technique_until_death(rig: &mut Rig, alice: EntityId) {
    rig.input(1, 0, begin(ITEM, 1, TECHNIQUE));
    let aim = AbilityInput::PositionTarget {
        counter: 1,
        target: [8.5, GROUND, 0.5],
        position: [0.5, GROUND, 0.5],
    };
    rig.input(1, 1_500, aim);
    rig.input(1, 1_500, end(1, TECHNIQUE));
    let slashed = |events: &[Outgoing]| {
        let slash = |event: &&WorldEvent| matches!(event, WorldEvent::Slashed { .. });
        to(events, 1).into_iter().filter(slash).count()
    };
    assert_eq!(slashed(&rig.tick(1_760)), 2);
    let died = rig.outside(1_770, |instance, now| {
        let session = SessionId(1);
        instance.sim.fall_out(session, now)
    });
    assert!(!died.is_empty() && rig.instance().sim.ents.dead(alice));
    let after: usize = (1_800..4_000)
        .step_by(100)
        .map(|ms| slashed(&rig.tick(ms)))
        .sum();
    assert_eq!(after, 0);
}

/// With the class gem each slash adds a stack to its enemy and gains by those there, each enemy
/// keeping its own; what else it goes through neither adds nor gains. Without the gem no slash does,
/// whatever stacks there are.
#[test]
fn the_gem_ramps_the_slashes() {
    let (mut rig, alice) = ninja();
    gem(&mut rig, alice);
    let mobs = [2.5, 6.5].map(|x| rig.mob_at(tough(), x, 0.5));
    let used = technique(&mut rig, (0, 1_500), 8.5);
    let mut stacks = BTreeMap::from(mobs.map(|mob| (mob, 0)));
    let mut told = Vec::new();
    for slash in &used.slashes {
        let held = stacks.get_mut(&slash.enemy).unwrap();
        let (_, amount, _) = slash.hit[0];
        // 70 % of 100, and 10 % of that for each stack.
        assert!((amount - (70 + 7 * *held)).abs() <= 1, "{held}: {slash:?}");
        for (_, amount, _) in &slash.hit[1..] {
            assert!((amount - 14).abs() <= 1, "{slash:?}");
        }
        *held = (*held + 1).min(5);
        told.push((slash.enemy, *held as u32));
    }
    assert_eq!(used.ramps[..told.len()], told);
    assert!(stacks.values().all(|&held| held == 5), "each has its own");

    let (mut rig, alice) = ninja();
    let mob = rig.mob_at(rooted(), 4.5, 0.5);
    let (_, ramps) = sword(&mut rig, alice, 0.5, 0);
    assert_eq!(ramps, [(mob, 1)]);
    rig.place(1, 0.5, 0.5);
    let used = technique(&mut rig, (1_000, 10), 8.5);
    let amounts: BTreeSet<_> = used.slashes.iter().map(|slash| slash.hit[0].1).collect();
    assert_eq!(amounts.len(), 1, "{amounts:?}");
    assert!((amounts.first().unwrap() - 70).abs() <= 1, "{amounts:?}");
}

// where the slashes run

/// The solid cells a line crosses.
fn walls_on(rig: &mut Rig, slash: &Slash) -> usize {
    let (_, blocks) = rig.instance().sim_and_blocks();
    let cells = sweep::cells(slash.from, slash.to).into_iter();
    cells
        .filter(|(cell, ..)| blocks.bullet_block(*cell).is_some())
        .count()
}

/// In the open: 15 slashes on one enemy, each through its middle at full length, each from at least
/// 60 degrees off the last, tilted 45 degrees at most, none out of the ground.
#[test]
fn slashes_in_the_open_change_sides() {
    let (mut rig, _) = ninja();
    rig.mob_at(rooted(), 4.5, 0.5);
    let used = technique(&mut rig, (0, 1_500), 8.5);
    assert_eq!(used.slashes.len(), 15);
    let rules = numbers().final_technique;
    for pair in used.slashes.windows(2) {
        let turned = apart(pair[0].side(), pair[1].side());
        assert!(turned >= rules.turn - 0.1, "{turned}");
    }
    let mut sides = BTreeSet::new();
    for slash in &used.slashes {
        assert!(slash.off() < 1e-3, "{slash:?}");
        assert!(
            (slash.length() - 2.0 * rules.reach).abs() < 1e-3,
            "{slash:?}"
        );
        assert!(slash.side()[1].abs() <= rules.tilt.to_radians().sin() + 1e-3);
        assert_eq!(walls_on(&mut rig, slash), 0, "{slash:?}");
        let yaw = slash.side()[0].atan2(slash.side()[2]).to_degrees();
        sides.insert((yaw / 45.0).floor() as i32);
    }
    assert!(sides.len() >= 4, "all round: {sides:?}");
}

/// Beside a wall no slash begins in it, nor has it on its way, nor ends in it.
#[test]
fn slashes_keep_out_of_a_wall() {
    let (mut rig, _) = ninja();
    rig.mob_at(rooted(), 4.5, 0.5);
    let wall: Vec<[i32; 3]> = (-8..18)
        .flat_map(|x| (32..40).map(move |y| [x, y, 1]))
        .collect();
    rig.wall(&wall);
    let used = technique(&mut rig, (0, 1_500), 8.5);
    assert_eq!(used.slashes.len(), 15);
    for slash in &used.slashes {
        assert_eq!(walls_on(&mut rig, slash), 0, "{slash:?}");
        assert!(slash.off() < 1e-3, "{slash:?}");
        assert!(slash.length() > 0.5, "{slash:?}");
    }
    for pair in used.slashes.windows(2) {
        assert!(apart(pair[0].side(), pair[1].side()) >= 59.9);
    }
}

/// In a corridor one block wide they go to and fro, shorter where there is no room, the enemy
/// always in the middle.
#[test]
fn slashes_in_a_corridor_go_to_and_fro() {
    let (mut rig, _) = ninja();
    rig.mob_at(rooted(), 4.5, 0.5);
    let walls: Vec<[i32; 3]> = (-8..18)
        .flat_map(|x| (32..40).flat_map(move |y| [[x, y, -1], [x, y, 1]]))
        .collect();
    rig.wall(&walls);
    let used = technique(&mut rig, (0, 1_500), 8.5);
    assert_eq!(used.slashes.len(), 15);
    for slash in &used.slashes {
        assert_eq!(walls_on(&mut rig, slash), 0, "{slash:?}");
        assert!(slash.off() < 1e-3, "{slash:?}");
    }
    for pair in used.slashes.windows(2) {
        let turned = apart(pair[0].side(), pair[1].side());
        assert!(turned > 90.0, "from the other end: {turned}");
    }
}

/// Each of two enemies slashed in turn keeps the side the last slash on it came from.
#[test]
fn each_enemy_keeps_its_own_last_side() {
    let (mut rig, _) = ninja();
    let mobs = [2.5, 6.5].map(|x| rig.mob_at(rooted(), x, 0.5));
    let used = technique(&mut rig, (0, 1_500), 8.5);
    for mob in mobs {
        let on: Vec<&Slash> = used.slashes.iter().filter(|s| s.enemy == mob).collect();
        assert!(on.len() >= 7);
        for pair in on.windows(2) {
            assert!(pair[1].number - pair[0].number == 2, "in turn");
            assert!(apart(pair[0].side(), pair[1].side()) >= 59.9);
        }
    }
}
