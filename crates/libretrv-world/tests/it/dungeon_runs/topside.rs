//! Geode Topside's dungeons, of the archive with the install: who stands in them, and what the
//! leviathan of its vale is and leaves.

use super::*;

/// Alice in a world of Geode Topside of zone level `level`, and its dungeons within nine hexes of
/// its centre; `None` (after a note) without the install and the archive.
fn topside(
    level: u8,
) -> Option<(
    Harness,
    WorldId,
    Vec<Arc<libretrv_world::dungeons::PlacedDungeon>>,
)> {
    use libretrv_content::dungeon::{KitLimits, load_archive};
    use libretrv_world::data::{Data, KitData};
    use libretrv_world::dungeons::FilePieces;
    use libretrv_world::worlds::adventure2::{TOPSIDE, WorldKey};
    let (Some(install), Some(archive)) = (install_root(), std::env::var_os("TRV_DUNGEON_ARCHIVE"))
    else {
        eprintln!("TRV_INSTALL or TRV_DUNGEON_ARCHIVE is not set: skipped");
        return None;
    };
    let archive = PathBuf::from(archive);
    let level = ZoneLevel::new(level).unwrap();
    let ground = move |world: TierWorld| {
        let world = TierWorld::adventure2(WorldKey::of(TOPSIDE).unwrap(), level, world.seed);
        let limits = KitLimits::DEFAULT;
        let pieces = Arc::new(FilePieces::new(limits));
        let (kits, _) = load_archive(&archive, &KitData::builtin().kinds, &limits).unwrap();
        let lone = Data::builtin().outposts().filter_map(|(biome, outpost)| {
            let kit = outpost.read(&archive, &limits).ok()?;
            Some((outpost.name(), kit, biome))
        });
        let kits = Kits::archive(kits, Arc::clone(&pieces) as _, &[])
            .join(Kits::outposts(lone.collect(), pieces));
        ground_of(world, kits)
    };
    let install = libretrv_content::Install::open(install).unwrap();
    let content = Arc::new(libretrv_world::WorldContent::from_install(&install, "en").unwrap());
    let flat = flat_worlds(&content.blocks);
    let (blocks, made) = (content.blocks.clone(), ground.clone());
    let factory: Box<dyn WorldFactory> = Box::new(move |spec: &WorldSpec<'_>| {
        let mut setup = flat.setup(spec)?;
        if let Some(world) = spec.tier {
            let ground = made(world);
            let spawn = ground.spawn_column();
            let origin = libretrv_world::column_origin(spawn[0], spawn[1]);
            let set = ColumnSet::adventure(ground, [origin])?;
            setup.generator = Box::new(ColumnTerrain::from_set(set, &blocks, spawn)?);
        }
        Ok(setup)
    });
    let store = Store::open_in_memory().unwrap();
    let mut t = Harness::with_options(store, content, factory, options());
    let world = t.registry.fixed_tier_world(&mut t.store, level).unwrap();
    let row = t.store.worlds().get(world).unwrap().unwrap();
    let ground = ground(TierWorld::of_row(&row).unwrap());
    let alice = PlayerSeed::new(t.account("Alice"));
    let joined = t.registry.join(&mut t.store, world, SessionId(1), alice);
    joined.unwrap();
    let hexes = (1..=9).flat_map(|ring| libretrv_world::zones::Hex::ORIGIN.ring(ring));
    let dungeons = hexes.flat_map(|hex| ground.dungeons_of(hex).to_vec());
    Some((t, world, dungeons.collect()))
}

/// The mobs born in `dungeon` as Alice steps beside it at `now`.
fn woken(
    t: &mut Harness,
    world: WorldId,
    dungeon: &libretrv_world::dungeons::PlacedDungeon,
    now: Instant,
) -> Vec<MobView> {
    let ([_, z0], [x1, z1]) = dungeon.extent();
    let z = (z0 + z1) as f32 / 2.0;
    step(t, [(x1 + 8) as f32 + 0.5, dungeon.origin[1] as f32, z]);
    t.registry.tick(now);
    let mobs = t.instance(world).mobs();
    mobs.filter(|mob| dungeon.covers(mob.home[0], mob.home[2], 0))
        .cloned()
        .collect()
}

/// The leviathan of `vale` and when it was born: not as Alice comes near, but once she starts the
/// skulls on its spot.
fn called(
    t: &mut Harness,
    world: WorldId,
    vale: &libretrv_world::dungeons::PlacedDungeon,
    mut now: Instant,
) -> (MobView, Instant) {
    let is_boss = |mob: &MobView| mob.kind.starts_with("leviathan");
    assert!(!woken(t, world, vale, now).iter().any(is_boss), "too early");
    let ([x, y, z], _) = vale.boss_spot().expect("the leviathan's spot");
    step(t, [x as f32 + 2.0, y as f32, z as f32 + 0.5]);
    for _ in 0..50 {
        now += Duration::from_millis(40);
        t.registry.tick(now);
    }
    assert!(!t.instance(world).mobs().any(is_boss), "nobody called it");
    let started = t.registry.use_skulls(SessionId(1), None, now);
    assert!(started.is_some(), "the skulls are at hand");
    for _ in 0..100 {
        if let Some(boss) = t.instance(world).mobs().find(|mob| is_boss(mob)) {
            return (boss.clone(), now);
        }
        now += Duration::from_millis(40);
        t.registry.tick(now);
    }
    panic!("no leviathan came");
}

/// A lair's five residents and a large dungeon's one on every NPC cell, of the four kinds seen,
/// beside its quests' own.
#[test]
fn topside_dungeons_are_lived_in() {
    let Some((mut t, world, dungeons)) = topside(15) else {
        return;
    };
    let mut now = Instant::now();
    let mut kinds = std::collections::BTreeMap::new();
    for (class, most, looked) in [(KitClass::Lair, 5, 12), (KitClass::Large, usize::MAX, 3)] {
        let vale = |d: &&Arc<libretrv_world::dungeons::PlacedDungeon>| {
            d.class == class && !d.kit.name.contains("worldboss")
        };
        let looked: Vec<_> = dungeons.iter().filter(vale).take(looked).collect();
        assert!(looked.len() >= 3, "{class:?}: {}", looked.len());
        for dungeon in looked {
            now += Duration::from_secs(1);
            let mobs = woken(&mut t, world, dungeon, now);
            let spots = dungeon.spots();
            let cells: Vec<[i32; 3]> = (spots.iter())
                .filter(|(spot, _)| *spot == Spot::Enemy)
                .map(|&(_, at)| at)
                .collect();
            let stood = mobs.iter().filter(|mob| {
                let on = |cell: &&[i32; 3]| cell[0] == mob.home[0] && cell[2] == mob.home[2];
                cells.iter().any(|cell| on(&cell))
            });
            let stood: Vec<_> = stood.collect();
            assert_eq!(stood.len(), cells.len().min(most), "{}", dungeon.kit.name);
            for mob in stood {
                *kinds.entry(mob.kind.clone()).or_insert(0) += 1;
            }
        }
    }
    let seen = [
        "crabwarrior",
        "foxspirit_shadowfish",
        "moray_shadowmage",
        "pentapod_shadowcaster",
    ];
    assert_eq!(kinds.keys().collect::<Vec<_>>(), seen, "{kinds:?}");
}

/// Its own five-star kits, of the archive, stand with the crew seen in each, thirty or forty, of
/// its four kinds, each creature with the kind's tag and the zone's.
#[test]
fn five_star_kits_have_their_crews() {
    let Some((mut t, world, dungeons)) = topside(13) else {
        return;
    };
    let row = libretrv_world::five_star::FiveStarData::builtin().kind("topside");
    let kits = &row.unwrap().kits;
    let mut now = Instant::now();
    let mut met = std::collections::BTreeSet::new();
    for dungeon in dungeons.iter().filter(|d| d.class == KitClass::FiveStar) {
        if !met.insert(dungeon.kit.name.clone()) {
            continue;
        }
        now += Duration::from_secs(1);
        let mobs = woken(&mut t, world, dungeon, now);
        let tagged = |mob: &&MobView| mob.tags.iter().any(|tag| tag == "5star_npc");
        let crew: Vec<_> = mobs.iter().filter(tagged).collect();
        let seen = kits[&dungeon.kit.name].residents;
        assert_eq!(Some(crew.len()), seen, "{}", dungeon.kit.name);
        for tag in ["topsideFivestarNPC", "geode_surface"] {
            let has = |mob: &&MobView| mob.tags.iter().any(|own| own == tag);
            assert!(crew.iter().all(has), "{tag} in {}", dungeon.kit.name);
        }
    }
    assert!(met.len() >= 6, "{met:?}");
}

/// The leviathan of a level 13 vale is born with the damage seen, bare of boss
/// modifications. Its chest, which has no loot of its own, pays by the leviathan's loot item.
#[test]
fn leviathan_and_its_chest_as_recorded() {
    let Some((mut t, world, dungeons)) = topside(13) else {
        return;
    };
    let vale = dungeons.iter().find(|d| d.kit.name.contains("worldboss"));
    let vale = vale.expect("the leviathans' arena");
    let (boss, mut now) = called(&mut t, world, vale, Instant::now());
    assert_eq!(boss.kind, "leviathan_jellyfish");
    let dealt = boss.told.iter().find(|(stat, _)| *stat == 12);
    assert_eq!(dealt.map(|(_, dealt)| dealt.round()), Some(10_800.0));
    assert!(boss.affixes.is_empty() && !boss.tags.iter().any(|tag| tag == "affixes"));
    let [x, y, z] = boss.position;
    step(&mut t, [x + 1.5, y, z]);
    t.registry
        .kill_mobs(SessionId(1), 64.0, false, now)
        .unwrap();
    // Its chest, once it stands, breaks at a few hits.
    let (mut told, mut at) = (Vec::new(), boss.position);
    for _ in 0..50 {
        now += Duration::from_millis(40);
        step(&mut t, [at[0] + 1.5, at[1], at[2]]);
        let struck =
            (t.registry).strike(SessionId(1), Strike::Ability, Some(&BLOW), now, &everyone);
        let mut new = to(&struck.unwrap().events, 1);
        new.extend(to(&t.registry.tick(now), 1));
        let chest = new.iter().find_map(|event| match event {
            WorldEvent::PropSpawned { prop, position, .. } if prop.is_chest() => Some(*position),
            _ => None,
        });
        if let Some(chest) = chest {
            at = chest;
            told.clear();
        }
        told.extend(new);
        if told
            .iter()
            .any(|event| matches!(event, WorldEvent::PropRemoved { .. }))
        {
            break;
        }
    }
    let mut left = std::collections::BTreeMap::new();
    for event in &told {
        if let WorldEvent::LootSpawned(cube) | WorldEvent::LootCollected(cube) = event {
            *left.entry(cube.prefab.as_str()).or_insert(0) += cube.count;
        }
    }
    let of = |item: &str| {
        let held = left.iter().filter(|(prefab, _)| prefab.contains(item));
        held.map(|(_, count)| *count).sum::<u32>()
    };
    assert_eq!(of("item/lootbox/geode/geodevug_lesser"), 1, "{left:?}");
    assert_eq!(of("banner/worldbosstorch_03_daily"), 1, "{left:?}");
    assert!((3..=4).contains(&of("nitro_concentrated")), "{left:?}");
}

/// Each level's leviathan has the health seen, and no more: its own effect's, once. A blow of a
/// player beside it takes some, or none past the player's Light.
#[test]
fn leviathans_hold_the_seen_health() {
    for (level, seen) in [(11, 1.5e9), (13, 1.65e9), (14, 1.485e9), (15, 3e8)] {
        let Some((mut t, world, dungeons)) = topside(level) else {
            return;
        };
        let vale = dungeons.iter().find(|d| d.kit.name.contains("worldboss"));
        let vale = vale.expect("the leviathans' arena");
        let (boss, now) = called(&mut t, world, vale, Instant::now());
        let [x, y, z] = boss.position;
        step(&mut t, [x + 1.0, y, z]);
        let now = now + Duration::from_millis(700);
        t.registry.tick(now);
        let struck =
            (t.registry).strike(SessionId(1), Strike::Ability, Some(&BLOW), now, &everyone);
        let left = struck
            .unwrap()
            .events
            .iter()
            .find_map(|told| match &told.event {
                WorldEvent::MobHit { health_after, .. } => Some(*health_after),
                _ => None,
            });
        let left = left.expect("the blow lands");
        assert!(
            (0.99..=1.000_001).contains(&(left / seen)),
            "{level}: {left}"
        );
    }
}

/// The leviathan's key opens its chest: it pays the key's user once, and nothing more once the
/// chest is broken.
#[test]
fn a_key_opens_the_leviathans_chest() {
    const KEY: &str = "item/key/worldboss_01";
    let Some((mut t, world, dungeons)) = topside(13) else {
        return;
    };
    assert!(
        t.registry
            .content()
            .vault_keys
            .iter()
            .any(|key| key.eq_ignore_ascii_case(KEY)),
        "the host takes its use"
    );
    let vale = dungeons.iter().find(|d| d.kit.name.contains("worldboss"));
    let vale = vale.expect("the leviathans' arena");
    let (boss, mut now) = called(&mut t, world, vale, Instant::now());
    let [x, y, z] = boss.position;
    step(&mut t, [x + 1.5, y, z]);
    let killed = (t.registry)
        .kill_mobs(SessionId(1), 64.0, false, now)
        .unwrap();
    let mut told = to(&killed.events, 1);
    let stands = |told: &[WorldEvent]| {
        told.iter().find_map(|event| match event {
            WorldEvent::PropSpawned { prop, position, .. } if prop.is_chest() => Some(*position),
            _ => None,
        })
    };
    for _ in 0..100 {
        if stands(&told).is_some() {
            break;
        }
        now += Duration::from_millis(40);
        told.extend(to(&t.registry.tick(now), 1));
    }
    let [x, y, z] = stands(&told).expect("its chest");
    step(&mut t, [x + 1.5, y, z]);

    let player = t.instance(world).player(SessionId(1)).unwrap().account;
    let given = [libretrv_world::ItemStack::new(KEY, 1)];
    (t.registry.grant_items(&mut t.store, player, &given, &[])).unwrap();
    let bag = t.registry.inventory(SessionId(1)).unwrap();
    let slot = bag.items().find(|(.., slot)| slot.item.prefab == KEY);
    let item = slot.expect("the key in the bag").2.item.id;
    assert!(t.registry.use_key(SessionId(1), item, 1, now));
    let boxes = |told: &[WorldEvent]| {
        let cubes = told.iter().filter_map(|event| match event {
            WorldEvent::LootSpawned(cube) => Some(cube),
            _ => None,
        });
        let boxes = cubes.filter(|cube| cube.prefab.contains("geodevug_lesser"));
        boxes.map(|cube| cube.count).sum::<u32>()
    };
    let mut opened = Vec::new();
    for _ in 0..100 {
        now += Duration::from_millis(40);
        opened.extend(to(&t.registry.tick(now), 1));
    }
    assert_eq!(boxes(&opened), 1, "{opened:?}");
    let left = t.registry.inventory(SessionId(1)).unwrap().count_of(KEY);
    assert_eq!(left, 0, "the key is used up");

    let mut broken = Vec::new();
    for _ in 0..50 {
        now += Duration::from_millis(40);
        let struck =
            (t.registry).strike(SessionId(1), Strike::Ability, Some(&BLOW), now, &everyone);
        broken.extend(to(&struck.unwrap().events, 1));
        broken.extend(to(&t.registry.tick(now), 1));
    }
    let is_gone = |event: &WorldEvent| matches!(event, WorldEvent::PropRemoved { .. });
    assert!(broken.iter().any(is_gone), "the chest breaks");
    assert_eq!(boxes(&broken), 0, "it pays once");
}
