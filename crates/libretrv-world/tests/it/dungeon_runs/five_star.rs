//! A five-star dungeon's waves.

use super::*;

/// A player beside the console of the five-star `kit`, a made-up room of `rooms` side rooms, in a
/// world of level `level`; and the time.
fn at_console(kit: &'static str, rooms: &[[i32; 3]], level: u8) -> (Harness, Instant) {
    use libretrv_world::dungeons::MASTER_QUEST;
    let cells = rooms.iter().map(|&at| (3, at));
    let extra: Vec<(u8, [i32; 3])> = cells.chain([(MASTER_QUEST, [5, 1, 1])]).collect();
    let kits = move || kits_called(kit, KitKind::Dungeon, &extra);
    let level = ZoneLevel::new(level).unwrap();
    let placed_ship = move |world: TierWorld| {
        let ground = AdventureGround::new(world, template())
            .unwrap()
            .with_dungeons(kits());
        let mut hexes = (1..=6).flat_map(|ring| libretrv_world::zones::Hex::ORIGIN.ring(ring));
        let placed = |hex| ground.clone().with_placed([(hex, kit.to_owned())]);
        let hex = hexes.find(|&hex| !placed(hex).dungeons_of(hex).is_empty());
        (placed(hex.expect("a hex stands it")), hex.unwrap())
    };
    let content = content_with_chest();
    let flat = flat_worlds(&content.blocks);
    let blocks = content.blocks.clone();
    let made = placed_ship.clone();
    let factory: Box<dyn WorldFactory> = Box::new(move |spec: &WorldSpec<'_>| {
        let mut setup = flat.setup(spec)?;
        if spec.kind == WorldKind::Adventure
            && let Some(world) = spec.tier
        {
            let (ground, _) = made(world);
            let spawn = ground.spawn_column();
            let set =
                ColumnSet::adventure(ground, [libretrv_world::column_origin(spawn[0], spawn[1])])?;
            setup.generator = Box::new(ColumnTerrain::from_set(set, &blocks, spawn)?);
        }
        Ok(setup)
    });
    let store = Store::open_in_memory().unwrap();
    let mut t = Harness::with_options(store, content, factory, options());
    let world = t.registry.fixed_tier_world(&mut t.store, level).unwrap();
    let row = t.store.worlds().get(world).unwrap().unwrap();
    let (ground, hex) = placed_ship(TierWorld::of_row(&row).unwrap());
    let dungeon = ground.dungeons_of(hex)[0].clone();
    assert!(dungeon.five_star());
    let alice = t.account("Alice");
    t.registry
        .join(&mut t.store, world, SessionId(1), PlayerSeed::new(alice))
        .unwrap();
    let here = stand(dungeon.master_spot().unwrap().0);
    step(&mut t, here);
    let now = Instant::now() + Duration::from_secs(1);
    t.registry.tick(now);
    (t, now)
}

/// Its first wave is its five side rooms, all begun at once: 10 swarm mobs or one mini boss each.
/// Once cleared, the console begins the second, a prime, whose boss is alone and darker.
#[test]
fn rooms_begin_at_once_then_boss_wave() {
    use libretrv_world::combat::{DARK, OUTGOING_DAMAGE};
    const KIT: &str = "fivestar_spacecraft";
    const ROOMS: [[i32; 3]; 5] = [[1, 1, 7], [7, 1, 7], [3, 1, 2], [2, 1, 5], [7, 1, 4]];
    let (mut t, mut now) = at_console(KIT, &ROOMS, 13);
    let born = |told: &[WorldEvent]| -> Vec<MobView> {
        let waved = |view: &MobView| view.tags.iter().any(|tag| tag == "5star_npc");
        let born = told.iter().filter_map(|event| match event {
            WorldEvent::MobSpawned(view) if waved(view) => Some((**view).clone()),
            _ => None,
        });
        born.collect()
    };
    let hud = |told: &[WorldEvent]| {
        let mut shown = told.iter().filter_map(|event| match event {
            WorldEvent::MasterQuestChanged {
                quests,
                done,
                wave,
                duration_s,
                ..
            } => Some((*wave, quests.len(), done.len(), *duration_s)),
            _ => None,
        });
        shown.next_back()
    };
    now += Duration::from_millis(100);
    let told = to(&t.registry.use_skulls(SessionId(1), None, now).unwrap(), 1);
    assert_eq!(hud(&told), Some((1, 5, 0, 120.0)));
    let first = born(&told);
    let fish = first
        .iter()
        .filter(|view| view.kind == "foxspirit_radiantfish");
    let fish = fish.count();
    let minis = first.len() - fish;
    assert_eq!(fish % 10, 0);
    assert_eq!(fish / 10 + minis, 5, "every room began: {fish} and {minis}");
    let mut cleared = None;
    for _ in 0..6 {
        t.registry
            .kill_mobs(SessionId(1), 64.0, false, now)
            .unwrap();
        let mut told = Vec::new();
        for _ in 0..15 {
            now += Duration::from_millis(40);
            told.extend(to(&t.registry.tick(now), 1));
        }
        cleared = hud(&told).or(cleared);
        if cleared.is_some_and(|(_, _, _, left)| left == 30.0) {
            break;
        }
    }
    assert_eq!(
        cleared,
        Some((1, 5, 5, 30.0)),
        "all five done, 30 s to go on"
    );
    now += Duration::from_millis(100);
    let told = to(&t.registry.use_skulls(SessionId(1), None, now).unwrap(), 1);
    assert_eq!(hud(&told), Some((2, 1, 0, 120.0)));
    let second = born(&told);
    let [boss] = &second[..] else {
        panic!("the boss alone: {second:?}");
    };
    let told = |stat: usize| boss.told.iter().find(|(at, _)| *at == stat).unwrap().1;
    assert_eq!(told(DARK).round(), 8382.0);
    assert_eq!(told(OUTGOING_DAMAGE).round(), 13_050.0);
    let tag = "gl_5star_wavebuff_prime_01";
    assert!(boss.tags.iter().any(|held| held == tag));
}

/// The depths' run: its rooms begin at once, two of them bosses, and it has five minutes. Each room
/// leaves a small chest, and the last one the Rune Vault in the console's place, once.
#[test]
fn depths_run_ends_in_a_vault() {
    const ROOMS: [[i32; 3]; 6] = [
        [1, 1, 7],
        [7, 1, 7],
        [3, 1, 2],
        [2, 1, 5],
        [7, 1, 4],
        [4, 1, 6],
    ];
    let (mut t, mut now) = at_console("kraken_zephyr", &ROOMS, 15);
    let quests = |told: &[WorldEvent]| {
        let mut shown = told.iter().filter_map(|event| match event {
            WorldEvent::MasterQuestChanged {
                quests,
                duration_s,
                remove,
                ..
            } => Some((quests.len(), *duration_s, *remove)),
            _ => None,
        });
        shown.next_back()
    };
    now += Duration::from_millis(100);
    let told = to(&t.registry.use_skulls(SessionId(1), None, now).unwrap(), 1);
    assert_eq!(quests(&told), Some((5, 300.0, false)));
    let tagged = |tag: &str| {
        let born = told.iter().filter_map(|event| match event {
            WorldEvent::MobSpawned(view) => Some(view),
            _ => None,
        });
        born.filter(|view| view.tags.iter().any(|held| held == tag))
            .count()
    };
    assert_eq!(tagged("boss"), 2);
    assert!(tagged("5star_npc") >= 2);
    assert_eq!(tagged("assaultquest"), 0, "until its skulls are struck");
    let skulls = told.iter().filter_map(|event| match event {
        WorldEvent::PropSpawned { prop, position, .. } if *prop == Prop::Skulls => Some(*position),
        _ => None,
    });
    let skulls: Vec<[f32; 3]> = skulls.collect();
    assert!(!skulls.is_empty());
    let mut told = Vec::new();
    for turn in 0..24 {
        step(&mut t, skulls[turn % skulls.len()]);
        if let Some(called) = t.registry.use_skulls(SessionId(1), None, now) {
            told.extend(to(&called, 1));
        }
        for _ in 0..15 {
            // At once, before they kill the player, of level 1.
            t.registry
                .kill_mobs(SessionId(1), 64.0, false, now)
                .unwrap();
            now += Duration::from_millis(40);
            told.extend(to(&t.registry.tick(now), 1));
        }
    }
    let props = |prop: Prop| {
        let stood = told.iter().filter(
            |event| matches!(event, WorldEvent::PropSpawned { prop: stood, .. } if *stood == prop),
        );
        stood.count()
    };
    assert_eq!(props(Prop::DepthsSubChest), 5);
    assert_eq!(props(Prop::RuneVault), 1);
    assert_eq!(props(Prop::DepthsConsole), 0);
    assert!(quests(&told).unwrap().2, "its clock goes");
}

/// The Topside's own run: two bosses with a large chest each and a small one for each other room,
/// and at its end the tiny quest's offer with no vault.
#[test]
fn topside_run_ends_without_a_vault() {
    const ROOMS: [[i32; 3]; 6] = [
        [1, 1, 7],
        [7, 1, 7],
        [3, 1, 2],
        [2, 1, 5],
        [7, 1, 4],
        [4, 1, 6],
    ];
    let (mut t, mut now) = at_console("geode/dungeon_fivestar/biodomes", &ROOMS, 11);
    now += Duration::from_millis(100);
    let told = to(&t.registry.use_skulls(SessionId(1), None, now).unwrap(), 1);
    let clock = told.iter().find_map(|event| match event {
        WorldEvent::MasterQuestChanged {
            quests, duration_s, ..
        } => Some((quests.iter().map(|q| q.1).collect::<Vec<_>>(), *duration_s)),
        _ => None,
    });
    assert_eq!(clock, Some((vec![5, 5, 4, 4, 4], 200.0)));
    let tagged = |tag: &str| {
        let born = told.iter().filter_map(|event| match event {
            WorldEvent::MobSpawned(view) => Some(view),
            _ => None,
        });
        born.filter(|view| view.tags.iter().any(|held| held == tag))
            .count()
    };
    assert_eq!(tagged("boss"), 2);
    assert!(tagged("topsideFivestarNPC") >= 2);
    assert_eq!(tagged("assaultquest"), 0, "until its skulls are struck");
    let skulls = told.iter().filter_map(|event| match event {
        WorldEvent::PropSpawned { prop, position, .. } if *prop == Prop::Skulls => Some(*position),
        _ => None,
    });
    let skulls: Vec<[f32; 3]> = skulls.collect();
    assert_eq!(skulls.len(), 3);
    let mut told = Vec::new();
    for turn in 0..24 {
        step(&mut t, skulls[turn % 3]);
        if let Some(called) = t.registry.use_skulls(SessionId(1), None, now) {
            told.extend(to(&called, 1));
        }
        t.registry
            .kill_mobs(SessionId(1), 64.0, false, now)
            .unwrap();
        for _ in 0..15 {
            now += Duration::from_millis(40);
            told.extend(to(&t.registry.tick(now), 1));
        }
    }
    let props = |prop: Prop| {
        let stood = told.iter().filter(
            |event| matches!(event, WorldEvent::PropSpawned { prop: stood, .. } if *stood == prop),
        );
        stood.count()
    };
    let done = told.iter().filter_map(|event| match event {
        WorldEvent::QuestCompleted { name, .. } => name.as_deref(),
        _ => None,
    });
    let done: Vec<&str> = done.collect();
    assert_eq!(done.len(), 6, "{done:?}");
    assert_eq!(done[5], "quest_geode_fivestar_biodomes");
    assert_eq!(props(Prop::TopsideBossChest), 2);
    assert_eq!(props(Prop::DepthsSubChest), 3);
    assert_eq!(props(Prop::RuneVault), 0);
    assert_eq!(props(Prop::TopsideConsole), 0);
}
