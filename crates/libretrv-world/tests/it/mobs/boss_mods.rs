//! Boss modifications.

use super::*;

/// A world boss's seed of zone level `level`: the wight king's, tagged `affixes`.
fn affixed_boss(content: &WorldContent, level: u8) -> MobSeed {
    use libretrv_world::mobs::MobRole;
    let wight = content.data.by_prefab("npc/biped_wight_king_boss").unwrap();
    let mut seed = content.mob_seed(wight, level, MobRole::WorldBoss);
    seed.tags.insert(0, "affixes".to_owned());
    seed
}

/// A boss draws distinct mods until their entries reach its level's count. That is one at level
/// 6 (two for a lone tank or speedy) and three or four at 12. It never draws a tank with a
/// speedy. A `noaffix` prefab's (the moray's) draws none.
#[test]
fn boss_draws_level_mod_count() {
    use libretrv_world::mobs::affixes::draw;
    let Some((content, mut t)) = titan_stage() else {
        return;
    };
    let (mods, layers) = (content.data.mob_tiers().mods(), content.data.spawn_layers());
    for (level, count) in [(6, 1), (12, 3)] {
        let seed = affixed_boss(&content, level);
        let mut seen = std::collections::BTreeSet::new();
        for key in 0..400 {
            let drawn = draw(
                mods,
                &content.prefabs,
                &seed,
                layers.affix_count(level),
                key,
            );
            let names: Vec<&str> = drawn.iter().map(|(_, row)| row.name.as_str()).collect();
            let counts: Vec<usize> = drawn.iter().map(|(_, row)| row.counts()).collect();
            let entries: usize = counts.iter().sum();
            let before = entries - counts.last().unwrap();
            assert!(
                before < count && (count..=count + 1).contains(&entries),
                "{names:?}"
            );
            let lone = names == ["tank"] || names == ["speedy"];
            assert!(count > 1 || (entries == 2) == lone, "{names:?}");
            assert!(
                !(names.contains(&"tank") && names.contains(&"speedy")),
                "{names:?}"
            );
            let distinct: std::collections::BTreeSet<&str> = names.iter().copied().collect();
            assert_eq!(distinct.len(), names.len(), "{names:?}");
            seen.extend(names);
        }
        assert!(seen.len() >= 15, "level {level}: {seen:?}");
    }
    let mut moray = affixed_boss(&content, 12);
    let mut prefab = (**moray.prefab.as_ref().unwrap()).clone();
    prefab.tags.push("noaffix".to_owned());
    moray.prefab = Some(Arc::new(prefab));
    assert!(draw(mods, &content.prefabs, &moray, 3, 7).is_empty());

    players(&mut t, None, ["Alice"], Some(1e12));
    put(&mut t, 1, [1.5, 32.0, -0.5], [0.0; 3]);
    let now = Instant::now();
    let seed = affixed_boss(&content, 12);
    let born = t
        .registry
        .spawn_mobs(SessionId(1), seed.clone(), 1, now)
        .unwrap();
    let boss = &born.mobs[0];
    assert!(boss.affixes.len() >= 3, "{:?}", boss.affixes);
    assert_eq!(boss.scale, seed.scale * 1.5);
    assert!(boss.affixes.iter().all(|entry| entry.effect > boss.ability));
    let told = to(&born.events, 1);
    let spawned = told.iter().find_map(|event| match event {
        WorldEvent::MobSpawned(view) if view.entity == boss.entity => Some(view),
        _ => None,
    });
    assert_eq!(spawned.map(|view| &view.affixes), Some(&boss.affixes));
    let on_it = |event: &WorldEvent| matches!(event, WorldEvent::EffectAdded { holder, .. } if *holder == boss.entity);
    assert!(!told.iter().any(on_it), "{told:?}");
    let plain = t
        .registry
        .spawn_mobs(SessionId(1), moray.clone(), 1, now)
        .unwrap();
    let plain = &plain.mobs[0];
    assert_eq!((plain.affixes.len(), plain.scale), (0, moray.scale));
}

/// A Spiders boss casts a period after it takes Alice, plus a tick, then a period apart: three
/// brown spiders a cast. Its `spawn_spiders` goes out on it in the cast's frame and is gone two
/// ticks on, as on the official server.
#[test]
fn spider_boss_casts_after_period() {
    let Some((content, mut t)) = titan_stage() else {
        return;
    };
    let [alice] = players(&mut t, None, ["Alice"], Some(1e12));
    put(&mut t, 1, [1.5, 32.0, -0.5], [0.0; 3]);
    let mut seed = affixed_boss(&content, 12);
    seed.affix = Some("spiders".to_owned());
    let start = Instant::now();
    let boss = spawn_one(&mut t, seed, start);
    let [x, y, z] = boss.position;
    put(&mut t, 1, [x + 3.0, y, z], [0.0; 3]);
    let (mut chased, mut spiders, mut told, mut gone) = (None, Vec::new(), Vec::new(), Vec::new());
    for step in 1..=450 {
        let at = start + TICK * step;
        for event in to(&t.registry.tick(at), 1) {
            match event {
                WorldEvent::MobState {
                    mob,
                    state: MobState::Chase { target },
                } if mob == boss.entity && target == alice => {
                    chased.get_or_insert(step);
                }
                WorldEvent::MobSpawned(view) if view.kind == "affix_spider_brown" => {
                    spiders.push(step)
                }
                WorldEvent::EffectAdded {
                    holder,
                    prefab,
                    effect,
                    ..
                } if holder == boss.entity && prefab.ends_with("spawn_spiders") => {
                    told.push((step, effect))
                }
                WorldEvent::EffectRemoved { holder, effect, .. } if holder == boss.entity => {
                    gone.push((step, effect))
                }
                _ => {}
            }
        }
    }
    let chased = chased.expect("it took Alice");
    let period = (Duration::from_secs(8).as_millis() / TICK.as_millis()) as u32;
    let first = chased + period + 1;
    assert_eq!(spiders, [[first; 3], [first + period + 1; 3]].concat());
    let casts: Vec<u32> = told.iter().map(|(step, _)| *step).collect();
    assert_eq!(casts, [first, first + period + 1]);
    for (step, effect) in told {
        let removed = gone.iter().find(|(_, gone)| *gone == effect);
        assert_eq!(removed.map(|(at, _)| at - step), Some(2), "{gone:?}");
    }
}

/// The same count in another adventure world: a level 12 world boss born in the Sky Realm
/// (on flat ground) draws its three entries or more.
#[test]
fn sky_realm_boss_same_count() {
    use libretrv_store::WorldKind;
    use libretrv_world::{WorldFactory, WorldSpec};
    let Some(content) = installed() else {
        return;
    };
    let content = Arc::new(WorldContent::from_install(&content, "en").unwrap());
    let flat = crate::common::flat_worlds(&content.blocks);
    let factory = Box::new(move |spec: &WorldSpec<'_>| {
        let kind = WorldKind::Adventure;
        flat.setup(&WorldSpec { kind, ..*spec })
    });
    let store = libretrv_store::Store::open_in_memory().unwrap();
    let mut t = Harness::with_factory(store, Arc::clone(&content), factory);
    let world = t.registry.sky_world(&mut t.store, 0, 0x5eed).unwrap();
    players(&mut t, Some(world), ["Alice"], Some(1e12));
    let now = Instant::now();
    for _ in 0..8 {
        let born = t
            .registry
            .spawn_mobs(SessionId(1), affixed_boss(&content, 12), 1, now);
        let boss = born.unwrap().mobs.remove(0);
        assert!(boss.affixes.len() >= 3, "{:?}", boss.affixes);
    }
}

/// A dying mana beeniebot bears one of the four mana beasts one time in three (its prefab's own
/// trigger), a world boss of the bot's level by its prefab's tags: 3.8 times the level's health,
/// drawn larger, with its mods. It outlives the bot's corpse.
#[test]
fn dying_beeniebot_bears_mana_beast() {
    use libretrv_world::mobs::MobRole;
    use libretrv_world::worlds::ZoneLevel;
    const BOTS: usize = 60;
    let Some((content, mut t)) = titan_stage() else {
        return;
    };
    players(&mut t, None, ["Alice"], Some(1e12));
    let bot = content.data.by_prefab("npc/beeniebot_mana").unwrap();
    let ordinary = content.data.mob_tier(ZoneLevel::new(12).unwrap()).health;
    let blow = flat_hit(1_000_000_000);
    let mut now = Instant::now();
    let mut beasts = Vec::new();
    for _ in 0..BOTS {
        let view = spawn_one(&mut t, content.mob_seed(bot, 12, MobRole::Normal), now);
        put(&mut t, 1, view.position, [0.0; 3]);
        now += MOB_WAKE;
        t.registry.tick(now);
        let struck = t
            .registry
            .strike(SessionId(1), Strike::Ability, Some(&blow), now, &|_| true);
        let mut told = to(&struck.unwrap().events, 1);
        for _ in 0..120 {
            now += TICK;
            told.extend(to(&t.registry.tick(now), 1));
        }
        let left = |mob| {
            (told.iter()).any(
                |event| matches!(event, WorldEvent::MobRemoved { mob: gone, .. } if *gone == mob),
            )
        };
        assert!(left(view.entity), "the bot's corpse");
        for event in &told {
            if let WorldEvent::MobSpawned(beast) = event
                && beast.kind.contains("_manabeast_")
                && !beast.tags.iter().any(|tag| tag == "clone")
            {
                assert!(beast.max_health >= ordinary * 3.8 - 1.0, "{beast:?}");
                assert!(beast.level == Some(12) && beast.scale >= 1.5 && !beast.affixes.is_empty());
                assert!(!left(beast.entity), "{} left with the bot", beast.kind);
                beasts.push(beast.kind.clone());
            }
        }
        t.registry.despawn_mobs(SessionId(1), now).unwrap();
    }
    assert!((10..=32).contains(&beasts.len()), "{beasts:?} of {BOTS}");
    beasts.sort_unstable();
    beasts.dedup();
    assert_eq!(beasts.len(), 4, "{beasts:?}");
}

/// A boss of the mod `affix` alone born beside Alice at `start`, and she put `off` blocks beside it
/// along x: the harness, her entity and the boss.
fn modded(affix: &str, off: f32, start: Instant) -> Option<(Harness, EntityId, MobView)> {
    let (content, mut t) = titan_stage()?;
    let [alice] = players(&mut t, None, ["Alice"], Some(1e12));
    put(&mut t, 1, [40.5, 32.0, -0.5], [0.0; 3]);
    let mut seed = affixed_boss(&content, 12);
    seed.affix = Some(affix.to_owned());
    let boss = spawn_one(&mut t, seed, start);
    let [x, y, z] = boss.position;
    put(&mut t, 1, [x + off, y, z], [0.0; 3]);
    Some((t, alice, boss))
}

/// Every event Alice is told in the ticks `from` to `to_step` after `start`, each with its tick.
fn ticks(
    t: &mut Harness,
    start: Instant,
    steps: std::ops::RangeInclusive<u32>,
) -> Vec<(u32, WorldEvent)> {
    let mut told = Vec::new();
    for step in steps {
        let events = to(&t.registry.tick(start + TICK * step), 1);
        told.extend(events.into_iter().map(|event| (step, event)));
    }
    told
}

/// What each of `count` strikes of Alice's from `from` ticks after `start`, one a tick, leaves of
/// `target`: its health and whether it died.
fn struck(
    t: &mut Harness,
    start: Instant,
    from: u32,
    count: u32,
    target: EntityId,
) -> Vec<(f64, bool)> {
    let mut left = Vec::new();
    for step in from..from + count {
        let blow = flat_hit(1_000_000);
        let (now, sees) = (start + TICK * step, |_| true);
        let struck = (t.registry).strike(SessionId(1), Strike::Ability, Some(&blow), now, &sees);
        left.extend(
            to(&struck.unwrap().events, 1)
                .into_iter()
                .filter_map(|event| match event {
                    WorldEvent::MobHit {
                        mob,
                        health_after,
                        died,
                        ..
                    } if mob == target => Some((health_after, died)),
                    _ => None,
                }),
        );
    }
    left
}

/// The healths `hits` strikes of one each leave, the last one 0.
fn one_by_one(hits: u32) -> Vec<(f64, bool)> {
    (0..hits)
        .rev()
        .map(|left| (f64::from(left), left == 0))
        .collect()
}

/// A dead boss's turrets go on hurting until their hits are through: 6 the flamethrower's, 4 the
/// shooting one's, whatever each hit deals. Who comes near only after its death is shown them.
#[test]
fn turrets_outlive_boss_until_broken() {
    let start = Instant::now();
    for (affix, hits) in [("flamethrower_turret", 6), ("turret", 4)] {
        let Some((mut t, alice, boss)) = modded(affix, 3.0, start) else {
            return;
        };
        let told = ticks(&mut t, start, 1..=5);
        let turret = told.iter().find_map(|(_, event)| match event {
            WorldEvent::MinionSpawned(view) => Some((view.entity, view.position)),
            _ => None,
        });
        let (turret, [x, y, z]) = turret.expect(affix);
        put(&mut t, 1, [x + 1.5, y, z], [0.0; 3]);
        let bob = t.account("Bob");
        t.join(2, bob);
        put(&mut t, 2, [x + 200.0, y, z], [0.0; 3]);
        let kill = (t.registry).kill_mobs(SessionId(1), 16.0, false, start + TICK * 5);
        assert_eq!(kill.unwrap().killed.len(), 1);
        let told = ticks(&mut t, start, 6..=250);
        let step = |wanted: &dyn Fn(&WorldEvent) -> bool| {
            let found = told.iter().rev().find(|(_, event)| wanted(event));
            found.map(|(step, _)| *step)
        };
        let gone = step(
            &|event| matches!(event, WorldEvent::MobRemoved { mob, .. } if *mob == boss.entity),
        );
        let hurt = step(&|event| {
            matches!(event, WorldEvent::PlayerHurt { victim, attacker, .. }
                if *victim == alice && *attacker == turret)
        });
        assert!(gone.is_some() && hurt > gone, "{affix}: {hurt:?} {gone:?}");
        put(&mut t, 2, [x + 20.0, y, z], [0.0; 3]);
        let shown = to(&t.registry.tick(start + TICK * 251), 2);
        let born = |event: &&WorldEvent| matches!(event, WorldEvent::MinionSpawned(view) if view.entity == turret);
        assert_eq!(shown.iter().filter(born).count(), 1, "{affix}: {shown:?}");
        assert_eq!(
            struck(&mut t, start, 252, hits, turret),
            one_by_one(hits),
            "{affix}"
        );
    }
}

/// A boss's flamethrower stands up a turret whose flame ticks every 0.2 s, as the recorded ones'
/// did: whoever stands in it takes one, then the next past its hit window.
#[test]
fn flame_turret_burns_who_stands_by() {
    let start = Instant::now();
    let Some((mut t, _, boss)) = modded("flamethrower_turret", 3.0, start) else {
        return;
    };
    let told = ticks(&mut t, start, 1..=5);
    let turret = told.iter().find_map(|(_, event)| match event {
        WorldEvent::MinionSpawned(view) if view.prefab.ends_with("flamethrower_effect_turret") => {
            Some((view.entity, view.position))
        }
        _ => None,
    });
    let (turret, [x, y, z]) = turret.expect("a turret");
    put(&mut t, 1, [x + 1.5, y, z], [0.0; 3]);
    let burns: Vec<u32> = ticks(&mut t, start, 6..=150)
        .into_iter()
        .filter_map(|(step, event)| match event {
            WorldEvent::PlayerHurt { attacker, .. } if attacker == turret => Some(step),
            _ => None,
        })
        .collect();
    let in_step = burns
        .windows(2)
        .filter(|pair| pair[1] - pair[0] == 10)
        .count();
    assert!(burns.len() >= 6 && in_step >= 4, "{burns:?}");
    assert_ne!(turret, boss.entity);
}

/// A gravity well holds whoever comes within its 5 blocks and lets go of who leaves them; a gravity
/// pylon does the same about itself, and seven hits break it.
#[test]
fn gravity_holds_who_is_near() {
    let start = Instant::now();
    let on = |told: &[(u32, WorldEvent)], who: EntityId, name: &str| {
        told.iter().any(|(_, event)| {
            matches!(event, WorldEvent::EffectAdded { holder, prefab, .. }
                if *holder == who && prefab.ends_with(name))
        })
    };
    let off = |told: &[(u32, WorldEvent)], who: EntityId| {
        let gone = |event: &WorldEvent| matches!(event, WorldEvent::EffectRemoved { holder, .. } if *holder == who);
        told.iter().any(|(_, event)| gone(event))
    };
    let Some((mut t, alice, boss)) = modded("gravity_well", 30.0, start) else {
        return;
    };
    assert!(!on(
        &ticks(&mut t, start, 1..=3),
        alice,
        "aura_gravity_well_effect"
    ));
    let [x, y, z] = boss.position;
    put(&mut t, 1, [x + 4.0, y, z], [0.0; 3]);
    assert!(on(
        &ticks(&mut t, start, 4..=8),
        alice,
        "aura_gravity_well_effect"
    ));
    put(&mut t, 1, [x + 30.0, y, z], [0.0; 3]);
    assert!(off(&ticks(&mut t, start, 9..=14), alice));

    let (mut t, alice, _) = modded("gravity_pylon", 3.0, start).unwrap();
    let told = ticks(&mut t, start, 1..=210);
    let pylon = told.iter().find_map(|(_, event)| match event {
        WorldEvent::AbilityEntitySpawned(view) if view.prefab.ends_with("pylon_gravity_pylon") => {
            Some((view.entity, view.health, view.position))
        }
        _ => None,
    });
    let (pylon, health, [x, y, z]) = pylon.expect("a pylon");
    assert_eq!(health, Some(7.0));
    put(&mut t, 1, [x + 1.0, y, z], [0.0; 3]);
    assert!(on(&told, alice, "pylon_gravity_aura_effect"));
    assert_eq!(struck(&mut t, start, 210, 7, pylon), one_by_one(7));
}

/// A mushroom master plants three mushrooms, each a creature 4 s on and gone with that. Many clones
/// are three, at a quarter of the boss's health and two thirds of its size.
#[test]
fn mushrooms_grow_and_clones_come_by_threes() {
    let start = Instant::now();
    let Some((mut t, _, _)) = modded("mushroom_master", 3.0, start) else {
        return;
    };
    let told = ticks(&mut t, start, 1..=310);
    let steps = |wanted: &dyn Fn(&WorldEvent) -> bool| -> Vec<u32> {
        (told.iter().filter(|(_, event)| wanted(event)))
            .map(|&(step, _)| step)
            .collect()
    };
    let planted = steps(&|event| {
        matches!(event, WorldEvent::AbilityEntitySpawned(view)
        if view.prefab.ends_with("spawn_mushrooms_effect_mushroom"))
    });
    let grown =
        steps(&|event| matches!(event, WorldEvent::MobSpawned(view) if view.kind == "mushroom"));
    assert_eq!((planted.len(), grown.len()), (3, 3));
    assert_eq!(grown[0] - planted[0], 100, "4 s");
    let mushrooms: Vec<EntityId> = (told.iter())
        .filter_map(|(_, event)| match event {
            WorldEvent::AbilityEntitySpawned(view) => Some(view.entity),
            _ => None,
        })
        .collect();
    let gone = steps(
        &|event| matches!(event, WorldEvent::AbilityEntityGone { entity, .. } if mushrooms.contains(entity)),
    );
    assert!(
        gone.len() == 3 && gone.iter().all(|&step| step <= grown[0] + 4),
        "{grown:?} {gone:?}"
    );

    let (mut t, _, boss) = modded("mirror_multiple", 3.0, start).unwrap();
    let told = ticks(&mut t, start, 1..=20);
    let clones: Vec<EntityId> = (told.iter())
        .filter_map(|(_, event)| match event {
            WorldEvent::MobSpawned(view) if view.kind == boss.kind => Some(view.entity),
            _ => None,
        })
        .collect();
    assert_eq!(clones.len(), 3);
    for &clone in &clones {
        let size = told.iter().find_map(|(_, event)| match event {
            WorldEvent::Scaled { entity, scale, .. } if *entity == clone => Some(*scale),
            _ => None,
        });
        assert!(size.is_some_and(|size| size < boss.scale), "{size:?}");
    }
}
