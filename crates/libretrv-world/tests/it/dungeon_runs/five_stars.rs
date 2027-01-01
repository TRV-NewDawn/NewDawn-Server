//! A five-star dungeon's run (`libretrv_world::five_star`), played whole: won waves, a lost one,
//! one left alone and one come back to. A made-up kit under the ship's name, its console in the
//! middle, its boss's place and six rooms around it, and one under the name of Uber 12's colosseum
//! and of Geode Topside's flower each, whose bosses stand in their rooms.

use std::collections::BTreeMap;

use libretrv_content::tables::{ItemCatalog, ItemDef, LootSpec, Prefab, Prefabs, item_rarity};
use libretrv_store::AccountId;
use libretrv_world::dungeon_runs::ChestRole;
use libretrv_world::five_star::{MasterChange, Part, Phase};
use libretrv_world::inventory::ItemData;
use libretrv_world::kill_quests::{KillQuest, Objective, QuestRole};
use libretrv_world::zones::Hex;
use libretrv_world::{Act, ItemStack, WorldContent};

use super::drowned_world::archive_kits;
use super::*;

/// The seconds of a wave.
const WAVE: u64 = 120;
/// What opens the boss's chest.
const KEY: &str = "item/key/giantlands_01";
/// What opens the chest of Uber 12's.
const LURE_KEY: &str = "item/key/rune_vault_key_01";

fn ship() -> Kits {
    let tags = [(4, [20, 1, 0]), (1, [-10, 1, 0])];
    five_star_kit("fivestar_spacecraft", &tags)
}

const COLOSSEUM: &str = "colosseum_of_despair";

/// Its mob spots, three more than hold a creature.
const SPOTS: i32 = 43;

fn colosseum() -> Kits {
    let spots = (0..SPOTS).map(|n| (1, [-21 + n, 1, 10]));
    let tags = [(8, [2, 1, 3]), (11, [-23, 1, 0])];
    let tags: Vec<_> = spots.chain(tags).collect();
    five_star_kit(COLOSSEUM, &tags)
}

const FLOWER: &str = "geode/dungeon_fivestar/flower";

fn flower() -> Kits {
    let spots: Vec<_> = (0..SPOTS).map(|n| (1, [-21 + n, 1, 10])).collect();
    five_star_kit(FLOWER, &spots)
}

/// The world of Geode Topside at the zone level of `world`.
fn topside(world: TierWorld) -> TierWorld {
    use libretrv_world::worlds::adventure2::{TOPSIDE, WorldKey};
    TierWorld::adventure2(WorldKey::of(TOPSIDE).unwrap(), world.tier, world.seed)
}

fn five_star_kit(name: &str, tags: &[(u8, [i32; 3])]) -> Kits {
    let console = [(77, [0, 1, 0])];
    let tags: Vec<_> = console.iter().chain(tags).copied().collect();
    made(&[(name.into(), "made".into(), 0, tags)])
}

/// The five-star kits `fives`, each with how far it reaches below its plug, and a large dungeon for
/// each ordinary land and Geode Topside's, which no console makes a five-star's.
fn with_larges(fives: &[(&str, i32)]) -> Kits {
    let lands = [
        "highlands",
        "undead",
        "fae",
        "frontier",
        "tundra",
        "candy",
        "dragon",
        "dino",
        "giantlands",
        "isletreasure",
        "neoncity",
        "spires",
        "geode",
    ];
    let larges = lands.map(|land| {
        let name = format!("large_{land}");
        (name, land.into(), 0, vec![(4, [0, 1, 0])])
    });
    let fives = fives.iter().map(|&(name, deep)| {
        let console = vec![(77, [0, 1, 0])];
        (name.into(), "made".into(), deep, console)
    });
    let all: Vec<_> = larges.into_iter().chain(fives).collect();
    made(&all)
}

/// A kit, its folder, how far its box reaches below its plug, and its tags beside its six rooms'.
type MadeUp = (String, String, i32, Vec<(u8, [i32; 3])>);

/// `kits`, each one floor with six rooms' places.
fn made(kits: &[MadeUp]) -> Kits {
    let path = PathBuf::from("floor.blueprint");
    let floor = (-24..=24).flat_map(|x| (-24..=24).map(move |z| (x, z)));
    let cells = floor.filter(|&at| at != (0, 0)).map(|(x, z)| PieceCell {
        pos: [x, 0, z],
        kind: 21,
        data: 0x30_4050,
    });
    let mut source = MemoryPieces::new();
    let cells: Vec<PieceCell> = cells.collect();
    let count = cells.len();
    let floor = PieceCells {
        cells,
        ..PieceCells::default()
    };
    source.insert(path.clone(), floor);
    let tag = |number, pos| Joint {
        number,
        turns: 0,
        pos,
    };
    let rooms = [
        [-20, 1, -20],
        [0, 1, -20],
        [20, 1, -20],
        [-20, 1, 20],
        [0, 1, 20],
        [20, 1, 20],
    ];
    let kits = kits.iter().map(|(name, folder, deep, tags)| {
        let shape = PieceShape {
            name: "floor".into(),
            path: path.clone(),
            plug: tag(0, [0, 0, 0]),
            sockets: Vec::new(),
            tags: (tags.iter().map(|&(number, at)| tag(number, at)))
                .chain(rooms.map(|at| tag(3, at)))
                .collect(),
            bounds: BoundingBox {
                min: [-24, -deep, -24],
                max: [24, 8, 24],
            },
            collisions: Vec::new(),
            cells: count,
        };
        Kit {
            name: name.clone(),
            kind: KitKind::Dungeon,
            pieces: vec![KitPiece {
                shape: Arc::new(shape),
                quantity: 1,
                weight: 1.0,
            }],
            bounds: None,
            skipped: Vec::new(),
            folder: format!("{folder}/{name}"),
            captured: false,
        }
    });
    Kits::new(kits.collect(), Arc::new(source), &[])
}

/// The content with the keys, their loot items with the install's 0x4E, and a hat to drop. The
/// Uplands' has a tag whose gear row always hits, too.
fn keyed() -> Arc<WorldContent> {
    let key = |key: &str| ItemDef {
        category: "Items".into(),
        channel: Some(2.0),
        ..ItemDef::new(key)
    };
    let loot = |key: &str, tag: &str, count, floor| Prefab {
        path: format!("{key}_loot"),
        tags: vec![tag.into()],
        loot: Some(LootSpec {
            factor: 1.0,
            count,
            floor,
            reach: 45.0,
        }),
        ..Prefab::default()
    };
    let prefabs = Prefabs::from_prefabs([
        libretrv_world::mobs::firefly_bullet(),
        loot(KEY, "shadowchest", 3.0, 0),
        loot(LURE_KEY, "", 2.0, item_rarity::RELIC),
    ]);
    let items = ItemCatalog::from_items(vec![key(KEY), key(LURE_KEY), loot_hat()]);
    let content = Arc::unwrap_or_clone(content()).with_items(items);
    Arc::new(content.with_prefabs(prefabs))
}

/// An Uber 10 or 12 world with a five-star dungeon, the players and the clock.
struct Played {
    kind: &'static str,
    /// How far from her a quest's creatures fall.
    reach: f32,
    t: Harness,
    world: WorldId,
    dungeon: Arc<libretrv_world::dungeons::PlacedDungeon>,
    now: Instant,
    alice: AccountId,
    /// What session 1 was told since the last look.
    told: Vec<WorldEvent>,
    acts: Vec<(SessionId, Act)>,
}

impl Played {
    fn new() -> Self {
        Self::of("uplands", 13, ship)
    }

    fn of(kind: &'static str, level: u8, kits: fn() -> Kits) -> Self {
        Self::made(kind, level, (|world| world, kits))
    }

    /// Alice by the console, Bob in the dungeon's far corner and Carol outside its box, in the
    /// world `made.0` makes of an adventure one.
    fn made(kind: &'static str, level: u8, made: Made) -> Self {
        let mut t = harness_made(Store::open_in_memory().unwrap(), keyed(), made, None);
        let level = ZoneLevel::new(level).unwrap();
        let world = t.registry.fixed_tier_world(&mut t.store, level).unwrap();
        let row = t.store.worlds().get(world).unwrap().unwrap();
        let ground = ground_of(made.0(TierWorld::of_row(&row).unwrap()), made.1());
        let mut mapped = ground.mapped_dungeons().into_iter();
        let found = mapped.find(|(_, dungeon)| dungeon.class == KitClass::FiveStar);
        let (_, dungeon) = found.expect("the world holds a five-star dungeon");
        let players = ["Alice", "Bob", "Carol"].map(|name| t.account(name));
        for (session, &account) in (1..).zip(&players) {
            let seed = PlayerSeed::new(account);
            (t.registry
                .join(&mut t.store, world, SessionId(session), seed))
            .unwrap();
        }
        let mut played = Self {
            kind,
            reach: 9.0,
            t,
            world,
            dungeon,
            now: Instant::now(),
            alice: players[0],
            told: Vec::new(),
            acts: Vec::new(),
        };
        let console = stand(played.console_at());
        played.put(2, [console[0] + 20.0, console[1], console[2] + 10.0]);
        played.put(3, [console[0] + 40.0, console[1], console[2]]);
        played.put(1, console);
        played.pass(1);
        played
    }

    fn console_at(&self) -> [i32; 3] {
        self.dungeon.master_spot().unwrap().0
    }

    /// The land the dungeon stands in.
    fn land(&self) -> Biome {
        let ground = self.t.registry.instance(self.world).unwrap();
        let ground = ground.adventure_ground().unwrap();
        let [x, _, z] = self.dungeon.origin;
        ground.recipe().zones[ground.zone_at(x, z).unwrap()].biome
    }

    fn put(&mut self, session: u64, at: [f32; 3]) {
        put(&mut self.t, session, at);
    }

    /// `seconds` go by, a tick each half.
    fn pass(&mut self, seconds: u64) {
        for _ in 0..seconds * 2 {
            self.now += Duration::from_millis(500);
            let told = self.t.registry.tick(self.now);
            self.told.extend(to(&told, 1));
            self.acts.extend(self.t.registry.take_acts());
        }
    }

    /// The Loot key at `at`, whether it started anything.
    fn uses(&mut self, at: [i32; 3]) -> bool {
        self.put(1, stand(at));
        let used = self.t.registry.use_skulls(SessionId(1), None, self.now);
        let begun = used.as_ref().is_some_and(|told| !told.is_empty());
        self.told.extend(used.iter().flat_map(|told| to(told, 1)));
        begun
    }

    /// The quests alice was told of last, by their entity: as they stand now.
    fn quests(&self) -> Vec<KillQuest> {
        let mut quests: Vec<KillQuest> = Vec::new();
        for event in &self.told {
            if let WorldEvent::KillQuestShown(quest)
            | WorldEvent::KillQuestTurned(quest)
            | WorldEvent::KillQuestEnded { quest, .. } = event
            {
                quests.retain(|known| known.quest != quest.quest);
                quests.push((**quest).clone());
            }
        }
        quests
    }

    /// The run as the world quest service has it now.
    fn run(&self) -> libretrv_world::five_star::MasterQuest {
        let run = self.told.iter().rev().find_map(|event| match event {
            WorldEvent::MasterQuestListed(master)
            | WorldEvent::MasterQuestChanged { master, .. } => Some((**master).clone()),
            _ => None,
        });
        run.expect("the service lists the run")
    }

    /// Does the open quest at `at`: its skull used and its swarm killed as it comes, or its
    /// creature.
    fn does(&mut self, quest: &KillQuest) {
        self.put(1, stand(quest.at));
        if let Objective::Swarm(_) | Objective::Skulls(_) = &quest.objective {
            assert!(self.uses(quest.at), "its skull starts it");
        }
        for _ in 0..12 {
            (self.t.registry)
                .kill_mobs(SessionId(1), self.reach, false, self.now)
                .unwrap();
            self.pass(1);
            let done = |known: &KillQuest| known.quest == quest.quest && !open(known);
            if self.quests().iter().any(done) {
                return;
            }
        }
        panic!("the quest at {:?} is not done", quest.at);
    }

    /// The open quests of the wave that runs.
    fn asked(&self) -> Vec<KillQuest> {
        self.quests().into_iter().filter(open).collect()
    }

    /// Alice opens the locked chest at `at` with a `key` of hers, which it takes: the rarities of
    /// the gear it gives her.
    fn opens(&mut self, at: [i32; 3], key: &str) -> Vec<i64> {
        self.put(1, stand(at));
        let (t, alice) = (&mut self.t, SessionId(1));
        let given = [ItemStack::new(key, 1)];
        (t.registry
            .grant_items(&mut t.store, self.alice, &given, &[]))
        .unwrap();
        let held = |t: &Harness| {
            let bag = t.registry.inventory(alice).unwrap();
            let slot = bag.items().find(|(.., slot)| slot.item.prefab == key);
            slot.map(|(.., slot)| slot.item.id)
        };
        let item = held(t).expect("the key in the bag");
        assert!(t.registry.use_key(alice, item, 1, self.now), "it takes one");
        let before = self.told.len();
        self.pass(5);
        assert_eq!(held(&self.t), None, "the key is spent");
        let fell = self.told[before..].iter();
        let gear = fell.filter_map(|event| match event {
            WorldEvent::LootSpawned(cube) => match &cube.data {
                ItemData::Gear(gear) => Some(gear.rarity),
                _ => None,
            },
            _ => None,
        });
        gear.collect()
    }

    /// The world stops for want of players and is loaded again, where Alice comes back alone.
    fn stops_and_loads(&mut self) {
        for session in [1, 2, 3] {
            let (t, session) = (&mut self.t, SessionId(session));
            t.registry.leave(&mut t.store, session).unwrap();
        }
        let give_up = self.now + Duration::from_secs(900);
        while self.t.registry.rest(self.now) == libretrv_world::Rest::Busy && self.now < give_up {
            self.now += Duration::from_secs(1);
            self.t.registry.tick(self.now);
        }
        let (t, world, now) = (&mut self.t, self.world, self.now);
        assert!(t.registry.stop_idle(&mut t.store, world, now), "it stops");
        t.registry.load(&mut t.store, world).unwrap();
        let seed = PlayerSeed::new(self.alice);
        (t.registry.join(&mut t.store, world, SessionId(1), seed)).unwrap();
        self.put(1, stand(self.console_at()));
        self.pass(1);
        self.told = to(
            &self.t.registry.show_mobs(SessionId(1), self.now).unwrap(),
            1,
        );
    }

    /// How many quest portals she was shown.
    fn portals(&self) -> usize {
        let portals = self.told.iter().filter(|event| {
            matches!(event, WorldEvent::PropSpawned { prop, .. }
                if matches!(prop, Prop::Completion | Prop::Outside))
        });
        portals.count()
    }

    /// Plays the wave that the console starts next to its end.
    fn wins(&mut self) {
        assert!(self.uses(self.console_at()), "the console starts a wave");
        for quest in self.asked() {
            self.does(&quest);
        }
        assert!(
            matches!(self.run().phase, Phase::Pause(..)),
            "the wave is won"
        );
    }

    /// The creatures alive in the dungeon's five-star quests.
    fn creatures(&self) -> usize {
        let instance = self.t.registry.instance(self.world).unwrap();
        let mobs = instance.mobs();
        let asked = |tags: &[String]| tags.iter().any(|tag| tag == "5star_npc");
        mobs.filter(|mob| asked(&mob.tags)).count()
    }

    fn cleared(&self) -> bool {
        let instance = self.t.registry.instance(self.world).unwrap();
        instance.dungeon_cleared(self.dungeon.origin)
    }

    fn standing(&self, part: Part) -> usize {
        let mut standing = Vec::new();
        for event in &self.told {
            match event {
                WorldEvent::PropSpawned { entity, prop, .. }
                    if *prop == Prop::FiveStar(self.kind, part) =>
                {
                    standing.push(*entity);
                }
                WorldEvent::PropRemoved { entity, .. } => standing.retain(|id| id != entity),
                _ => {}
            }
        }
        standing.len()
    }
}

fn open(quest: &KillQuest) -> bool {
    !quest.ended && quest.five_star.is_some_and(|part| !part.rests)
}

/// The dungeon hangs at its recorded height, and stands with five rooms' quests and its boss's, all
/// at rest. The console's first wave asks the five, and ends with the fifth, not the fourth. Each
/// pays everybody in the box and nobody outside. A prime wave is the boss alone, whose chest is
/// locked for those in the box and goes after 32 s, the next wave going on. A wave not done in its
/// 120 s ends the run for good: the players there are paid, with the bosses beaten, and the console
/// stays down.
#[test]
fn run_won_and_lost() {
    let mut p = Played::new();
    assert_eq!(p.dungeon.origin[1], 105);
    let quests = p.quests();
    let boss: Vec<_> = quests
        .iter()
        .filter(|q| q.role == QuestRole::Boss)
        .collect();
    assert_eq!((quests.len(), boss.len()), (6, 1));
    assert!(!quests.iter().any(open) && p.run().phase == Phase::Idle);
    assert_eq!(p.standing(Part::Console), 1);
    // Wave 1.
    assert!(p.uses(p.console_at()));
    let rooms = p.asked();
    assert_eq!((rooms.len(), p.standing(Part::Console)), (5, 0));
    for (n, quest) in rooms.iter().enumerate() {
        assert!(matches!(p.run().phase, Phase::Wave(..)), "after {n} quests");
        p.does(quest);
    }
    let run = p.run();
    let Phase::Pause(_, pause) = run.phase else {
        panic!("{run:?}");
    };
    assert_eq!((run.wave, pause.as_secs()), (1, 30));
    assert_eq!((p.standing(Part::Console), p.standing(Part::Chest)), (1, 5));
    let paid: Vec<_> = p
        .acts
        .drain(..)
        .filter(|(_, act)| is_five_star(act))
        .collect();
    let wave = Act::FiveStarWave { wave: 1 };
    assert_eq!(paid, [(SessionId(1), wave.clone()), (SessionId(2), wave)]);
    // Wave 2, the boss's.
    assert!(p.uses(p.console_at()));
    let asked = p.asked();
    assert_eq!((asked.len(), asked[0].role), (1, QuestRole::Boss));
    p.does(&asked[0]);
    let run = p.run();
    let Phase::Pause(_, pause) = run.phase else {
        panic!("{run:?}");
    };
    assert_eq!((run.wave, pause.as_secs()), (2, 60));
    let lock = p.told.iter().find_map(|event| match event {
        WorldEvent::PropSpawned {
            prop: Prop::FiveStar(_, Part::Vault),
            lock,
            ..
        } => lock.as_deref(),
        _ => None,
    });
    let lock = lock.expect("the boss leaves a locked chest");
    assert_eq!(
        (lock.keys.clone(), lock.reserved.len()),
        (vec![KEY.into()], 2)
    );
    // The three pieces of its key's loot item, and one of its tag's gear row, not three more.
    assert_eq!(p.opens(asked[0].at, KEY).len(), 4);
    // Wave 3 runs while the chest goes, and is lost.
    assert!(p.uses(p.console_at()));
    p.pass(25);
    assert_eq!(p.standing(Part::Vault), 1);
    p.pass(3);
    assert_eq!(p.standing(Part::Vault), 0);
    assert!(p.creatures() > 0 && !p.cleared());
    p.acts.clear();
    p.put(1, stand(p.console_at()));
    p.pass(WAVE - 28);
    assert!(matches!(p.run().phase, Phase::Over(..)));
    assert_eq!((p.standing(Part::Console), p.cleared()), (0, true));
    let paid: Vec<_> = p
        .acts
        .drain(..)
        .filter(|(_, act)| is_five_star(act))
        .collect();
    let over = Act::FiveStarCleared {
        kind: "uplands",
        land: p.land(),
        level: 13,
        in_time: false,
        bosses: vec![2],
    };
    assert_eq!(paid, [(SessionId(1), over.clone()), (SessionId(2), over)]);
    p.pass(1);
    assert!(!p.uses(p.console_at()), "the run is over for good");
}

fn is_five_star(act: &Act) -> bool {
    matches!(act, Act::FiveStarWave { .. } | Act::FiveStarCleared { .. })
}

/// The console used and nothing done: the run is over after its time and pays nothing.
#[test]
fn nothing_done_pays_nothing() {
    let mut p = Played::new();
    assert!(p.uses(p.console_at()));
    p.pass(WAVE + 1);
    assert!(matches!(p.run().phase, Phase::Over(..)) && p.cleared());
    assert!(
        !p.acts.iter().any(|(_, act)| is_five_star(act)),
        "{:?}",
        p.acts
    );
    let paid = |event: &WorldEvent| {
        matches!(
            event,
            WorldEvent::QuestCompleted { .. } | WorldEvent::ExperienceGained { .. }
        )
    };
    assert!(!p.told.iter().any(paid));
    let chest = |event: &WorldEvent| matches!(event, WorldEvent::PropSpawned { prop, .. } if prop.is_reward());
    assert!(!p.told.iter().any(chest));
}

/// Everybody leaves in the boss's wave: the run's clock goes on without them and ends it, the boss
/// with it. Then the dungeon sleeps with nothing left of it, and who comes back finds no console.
#[test]
fn left_alone_in_the_bosses_wave() {
    let mut p = Played::new();
    p.wins();
    assert!(p.uses(p.console_at()));
    let boss = p.asked().remove(0);
    let Objective::Kill {
        born: Some(born), ..
    } = &boss.objective
    else {
        panic!("the boss is born: {boss:?}");
    };
    let boss = born.boss;
    let lives = |p: &Played| {
        let instance = p.t.registry.instance(p.world).unwrap();
        instance.mobs().any(|mob| mob.entity == boss)
    };
    let [x, y, z] = stand(p.console_at());
    for session in [1, 2, 3] {
        p.put(session, [x + 600.0, y, z]);
    }
    // Longer than a dungeon nobody is near stays awake otherwise.
    p.pass(90);
    assert!(lives(&p) && !p.cleared());
    p.pass(WAVE - 90);
    assert!(!lives(&p) && p.cleared());
    let over = p.told.iter().filter(|event| {
        let over = MasterChange::Over;
        matches!(event, WorldEvent::MasterQuestChanged { change, .. } if *change == over)
    });
    assert_eq!(over.count(), 1, "its clock goes from every screen");
    assert!(
        !p.acts
            .iter()
            .any(|(_, act)| matches!(act, Act::FiveStarCleared { .. }))
    );
    p.pass(65);
    assert_eq!(p.creatures(), 0, "the dungeon sleeps");
    p.put(1, [x, y, z]);
    p.pass(2);
    assert!(!p.uses(p.console_at()));
}

/// Who leaves in a wave and comes back in its time finds it as it was, with the quests done, and
/// wins it. Another who joins the world then is listed the run with its clock and is shown its
/// quests.
#[test]
fn left_and_come_back() {
    let mut p = Played::new();
    assert!(p.uses(p.console_at()));
    let rooms = p.asked();
    p.does(&rooms[0]);
    let done = p.run().done;
    let [x, y, z] = stand(p.console_at());
    for session in [1, 2] {
        p.put(session, [x + 600.0, y, z]);
    }
    p.pass(70);
    p.put(1, [x, y, z]);
    p.pass(1);
    assert_eq!((p.run().wave, p.run().done), (1, done));
    let dora = p.t.account("Dora");
    (p.t.registry)
        .join(&mut p.t.store, p.world, SessionId(4), PlayerSeed::new(dora))
        .unwrap();
    let shown: Vec<WorldEvent> = to(&p.t.registry.show_mobs(SessionId(4), p.now).unwrap(), 4);
    let listed = shown.iter().find_map(|event| match event {
        WorldEvent::MasterQuestListed(master) => Some(master),
        _ => None,
    });
    let listed = listed.expect("the run is listed for who joins");
    assert!(matches!(listed.phase, Phase::Wave(..)) && listed.active.len() == 5);
    let quests = (shown.iter()).filter(|event| matches!(event, WorldEvent::KillQuestShown(_)));
    assert_eq!(quests.count(), 6);
    // A creature may have walked off the floor meanwhile.
    p.reach = 60.0;
    for quest in &rooms[1..] {
        p.does(quest);
    }
    assert!(matches!(p.run().phase, Phase::Pause(..)));
}

/// A dungeon nobody began sleeps and wakes with the same quests and its console. A pause whose time
/// runs out ends the run as a wave does, and pays what was won.
#[test]
fn idle_sleeps_and_pause_runs_out() {
    let mut p = Played::new();
    let known = |p: &Played| {
        let mut quests: Vec<_> = p
            .quests()
            .iter()
            .map(|q| (q.quest, q.name.clone()))
            .collect();
        quests.sort();
        quests
    };
    let before = known(&p);
    let [x, y, z] = stand(p.console_at());
    for session in [1, 2, 3] {
        p.put(session, [x + 600.0, y, z]);
    }
    p.pass(65);
    p.put(1, [x, y, z]);
    p.put(2, [x + 5.0, y, z]);
    p.pass(1);
    assert_eq!((known(&p), p.standing(Part::Console)), (before, 1));
    p.wins();
    p.pass(31);
    assert!(matches!(p.run().phase, Phase::Over(..)));
    let paid = p
        .acts
        .iter()
        .filter(|(_, act)| matches!(act, Act::FiveStarCleared { .. }));
    assert_eq!(paid.count(), 2);
}

/// A room's chest that nobody breaks stands until the room's next one takes its place.
#[test]
fn unbroken_chests_do_not_pile_up() {
    let mut p = Played::new();
    // The rooms' waves are 1 and 4, the boss's 2 and 3.
    for wave in 1..=4 {
        p.wins();
        assert_eq!((p.run().wave, p.standing(Part::Chest)), (wave, 5));
    }
}

/// A run that is over stays over when its world stopped idle since and is loaded again: no console
/// stands to begin another.
#[test]
fn over_across_an_idle_stop() {
    use libretrv_world::Rest;
    let mut p = Played::new();
    p.wins();
    p.pass(31);
    assert!(matches!(p.run().phase, Phase::Over(..)) && p.cleared());
    for session in [1, 2, 3] {
        (p.t.registry.leave(&mut p.t.store, SessionId(session))).unwrap();
    }
    let left = p.now;
    while p.t.registry.rest(p.now) == Rest::Busy && p.now < left + Duration::from_secs(300) {
        p.pass(1);
    }
    assert!((p.t.registry).stop_idle(&mut p.t.store, p.world, p.now));
    (p.t.registry).load(&mut p.t.store, p.world).unwrap();
    let alice = PlayerSeed::new(p.alice);
    (p.t.registry
        .join(&mut p.t.store, p.world, SessionId(1), alice))
    .unwrap();
    p.told.clear();
    p.put(1, stand(p.console_at()));
    p.pass(2);
    assert!(matches!(p.run().phase, Phase::Over(..)) && p.cleared());
    assert_eq!(p.standing(Part::Console), 0);
    assert!(!p.uses(p.console_at()));
}

/// The five-star sites: some three in ten of the Uplands' large ones at Uber 10, none below it, and
/// the others stay as they were.
#[test]
fn stands_by_its_share() {
    let count = |level: u8| {
        let mut stands = (0, 0);
        for seed in 0..12 {
            let world = TierWorld::new(ZoneLevel::new(level).unwrap(), 7_919 * (seed + 1));
            let ground = ground_of(world, ship());
            let uplands = |at: [i32; 3]| {
                let zone = ground.zone_at(at[0], at[2]);
                zone.is_some_and(|zone| ground.recipe().zones[zone].biome == Biome::Giantlands)
            };
            for (_, dungeon) in ground.mapped_dungeons() {
                assert_eq!(dungeon.class, KitClass::FiveStar);
                assert!(uplands(dungeon.origin) && dungeon.origin[1] == 105);
                stands.0 += 1;
            }
            stands.1 += 1;
        }
        stands
    };
    assert_eq!(count(12).0, 0);
    let (found, worlds) = count(13);
    assert!(found >= worlds, "{found} in {worlds} worlds");
}

/// The seconds of a run of Uber 12's.
const LURE: u64 = 300;

fn lure() -> Played {
    Played::of("depths", 15, colosseum)
}

/// What Alice and Bob got for the run's end, and nobody else.
fn cleared_acts(p: &mut Played) -> Vec<(SessionId, Act)> {
    let acts = p.acts.drain(..);
    acts.filter(|(_, act)| matches!(act, Act::FiveStarCleared { .. }))
        .collect()
}

/// Uber 12's, on the ground: its lure asks two bosses and three rooms at once, 40 creatures of the
/// depths in its mob spots. The fifth of them done wins the run: the locked chest stands where the
/// lure was, for those in the box alone, takes its key and stays, and the lure doesn't come back.
/// Each boss leaves a small chest as a room does, and the first of them the dungeon's portals.
#[test]
fn lure_won() {
    let mut p = lure();
    let quests = p.quests();
    let bosses = quests.iter().filter(|q| q.role == QuestRole::Boss);
    assert_eq!((quests.len(), bosses.count()), (5, 2));
    assert!(!quests.iter().any(open) && p.run().phase == Phase::Idle);
    assert_eq!((p.standing(Part::Console), p.creatures()), (1, 40));
    assert!(p.uses(p.console_at()));
    let asked = p.asked();
    assert_eq!((asked.len(), p.standing(Part::Console)), (5, 0));
    let Phase::Wave(_, lasts) = p.run().phase else {
        panic!("{:?}", p.run());
    };
    assert_eq!(lasts.as_secs(), LURE);
    for (n, quest) in asked.iter().enumerate() {
        assert!(matches!(p.run().phase, Phase::Wave(..)), "after {n} quests");
        p.does(quest);
    }
    let run = p.run();
    assert!(run.won && matches!(run.phase, Phase::Over(..)), "{run:?}");
    assert_eq!(run.done.len(), 5, "the service names the last one, too");
    assert_eq!((p.standing(Part::Chest), p.standing(Part::Console)), (5, 0));
    let left = p.told.iter().find_map(|event| match event {
        WorldEvent::PropSpawned {
            prop: Prop::FiveStar(_, Part::Vault),
            position,
            lock,
            ..
        } => Some((*position, lock.clone()?)),
        _ => None,
    });
    let (at, lock) = left.expect("the run leaves its locked chest");
    let [x, y, z] = p.console_at().map(|v| v as f32);
    assert_eq!(at, [x + 0.5, y, z - 0.5]);
    let second = "item/key/rune_vault_key_02".to_owned();
    assert_eq!(lock.keys, [LURE_KEY.to_owned(), second]);
    assert_eq!(lock.reserved.len(), 2);
    assert_eq!(p.portals(), 2);
    let over = Act::FiveStarCleared {
        kind: "depths",
        land: p.land(),
        level: 15,
        in_time: true,
        bosses: Vec::new(),
    };
    let paid = cleared_acts(&mut p);
    assert_eq!(paid, [(SessionId(1), over.clone()), (SessionId(2), over)]);
    // What each end pays goes by its role: a room's, a boss's, and the run's own.
    let ended = |role| {
        let ended = p.told.iter();
        let ended = ended.filter(|event| {
            matches!(event, WorldEvent::QuestCompleted { chest, .. } if *chest == Some(role))
        });
        ended.count()
    };
    let roles = [ChestRole::Room, ChestRole::Large, ChestRole::FiveStar];
    assert_eq!(roles.map(ended), [3, 2, 1]);
    let gear = p.opens(p.console_at(), LURE_KEY);
    let from_relic = gear.iter().all(|&rarity| rarity >= item_rarity::RELIC);
    assert!(gear.len() == 2 && from_relic, "{gear:?}");
    p.pass(LURE);
    assert_eq!((p.standing(Part::Vault), p.cleared()), (1, true));
    assert!(!p.uses(p.console_at()), "the lure is used up");
}

/// Four of five done when the time is up lose the run for good. Nobody is paid for it, no locked
/// chest comes, and its last boss goes.
#[test]
fn lure_lost() {
    let mut p = lure();
    assert!(p.uses(p.console_at()));
    let asked = p.asked();
    let boss = asked.iter().position(|q| q.role == QuestRole::Boss);
    let boss = boss.unwrap();
    for (n, quest) in asked.iter().enumerate() {
        if n != boss {
            p.does(quest);
        }
    }
    p.put(1, stand(p.console_at()));
    p.pass(LURE);
    let run = p.run();
    assert!(!run.won && matches!(run.phase, Phase::Over(..)), "{run:?}");
    assert_eq!((run.done.len(), p.cleared()), (4, true));
    assert_eq!((p.standing(Part::Vault), p.standing(Part::Console)), (0, 0));
    assert!(cleared_acts(&mut p).is_empty());
    let instance = p.t.registry.instance(p.world).unwrap();
    // Not a wild creature with a quest of its own.
    let quests = |tags: &[String]| {
        ["killquest", "dungeon"]
            .iter()
            .all(|tag| tags.iter().any(|t| t == tag))
    };
    assert!(!instance.mobs().any(|mob| quests(&mob.tags)));
    p.pass(1);
    assert!(!p.uses(p.console_at()));
}

/// Who leaves a run finds it as it was, its clock gone on, and wins it. Who joins the world later is
/// shown its quests done.
#[test]
fn lure_left_and_come_back() {
    let mut p = lure();
    assert!(p.uses(p.console_at()));
    let asked = p.asked();
    p.does(&asked[0]);
    let [x, y, z] = stand(p.console_at());
    // Up where nothing hunts them.
    for session in [1, 2] {
        p.put(session, [x + 600.0, y + 150.0, z]);
    }
    p.pass(70);
    let run = p.run();
    assert_eq!((run.done.len(), run.wave), (1, 1));
    assert!(matches!(run.phase, Phase::Wave(since, _) if p.now - since > Duration::from_secs(70)));
    // The single creatures first, wherever they went meanwhile, before they kill her.
    let (kills, assaults): (Vec<_>, Vec<_>) = asked[1..]
        .iter()
        .partition(|quest| matches!(quest.objective, Objective::Kill { .. }));
    p.reach = 60.0;
    for quest in kills.into_iter().chain(assaults) {
        p.does(quest);
    }
    assert!(p.run().won);
    // Longer than a dungeon nobody is near stays awake.
    for session in [1, 2] {
        p.put(session, [x + 600.0, y + 150.0, z]);
    }
    p.pass(65);
    let dora = p.t.account("Dora");
    (p.t.registry)
        .join(&mut p.t.store, p.world, SessionId(4), PlayerSeed::new(dora))
        .unwrap();
    put(&mut p.t, 4, [x, y, z]);
    p.now += Duration::from_secs(1);
    p.t.registry.tick(p.now);
    let shown = to(&p.t.registry.show_mobs(SessionId(4), p.now).unwrap(), 4);
    let ended = shown.iter().filter(
        |event| matches!(event, WorldEvent::KillQuestShown(quest) if quest.ended && !open(quest)),
    );
    assert_eq!(ended.count(), 5);
    assert!(!p.uses(p.console_at()));
}

/// A run stays over when its world stops for want of players and is loaded again: no lure offers it
/// anew. The locked chest and the portals of one won stand, and a lost one, whose bosses lived, has
/// neither.
#[test]
fn lure_stays_over_after_a_stop() {
    for won in [true, false] {
        let mut p = lure();
        assert!(p.uses(p.console_at()));
        if won {
            for quest in p.asked() {
                p.does(&quest);
            }
        } else {
            p.pass(LURE);
        }
        assert_eq!(p.run().won, won);
        p.stops_and_loads();
        let stands = [Part::Vault, Part::Console].map(|part| p.standing(part));
        let left = if won { ([1, 0], 2) } else { ([0, 0], 0) };
        assert_eq!((stands, p.portals()), left);
        assert!(p.cleared() && !p.uses(p.console_at()));
    }
}

/// Uber 12's sites by the recordings: 62 of 89 large ones of the Uplands and 337 of 623 of the other
/// lands, and none a level below.
#[test]
fn lure_stands_by_its_share() {
    let count = |level: u8| {
        let mut sites = BTreeMap::new();
        for seed in 0..120 {
            // Each in the next turn of the lands.
            let world = TierWorld {
                turn: seed,
                ..TierWorld::new(ZoneLevel::new(level).unwrap(), 7_919 * (seed + 1))
            };
            let ground = ground_of(world, with_larges(&[(COLOSSEUM, 0)]));
            for (_, dungeon) in ground.mapped_dungeons() {
                let zone = ground
                    .zone_at(dungeon.origin[0], dungeon.origin[2])
                    .unwrap();
                let uplands = ground.recipe().zones[zone].biome == Biome::Giantlands;
                let sites: &mut [f64; 2] = sites.entry(uplands).or_default();
                match dungeon.class {
                    KitClass::FiveStar => sites[0] += 1.0,
                    KitClass::Large => sites[1] += 1.0,
                    _ => {}
                }
            }
        }
        sites
    };
    let sites = count(15);
    let share = |uplands| {
        let [five_star, large] = sites[&uplands];
        assert!(five_star + large > 150.0, "{sites:?}");
        five_star / (five_star + large)
    };
    let (uplands, others) = (share(true), share(false));
    assert!((uplands - 62.0 / 89.0).abs() < 0.1, "{sites:?}");
    assert!((others - 337.0 / 623.0).abs() < 0.05, "{sites:?}");
    assert!(count(12).values().all(|&[five_star, _]| five_star == 0.0));
}

/// No site stays empty for a lure that can't stand in it. The colosseum, 61 cells deep, stands with
/// its lowest cell at 0 on the sea. One too deep for a site gives way to the other kit there, and
/// where that is none to a large dungeon.
#[test]
fn lure_leaves_no_site_empty() {
    // Each site: whether a five-star dungeon is in it, and its lowest cell.
    let sites = |fives: &[(&str, i32)]| {
        let mut sites: BTreeMap<(u32, Hex), (bool, i32)> = BTreeMap::new();
        for seed in 0..12 {
            let world = TierWorld {
                turn: seed,
                ..TierWorld::new(ZoneLevel::new(15).unwrap(), 7_919 * (seed + 1))
            };
            for (hex, dungeon) in ground_of(world, with_larges(fives)).mapped_dungeons() {
                let five_star = dungeon.class == KitClass::FiveStar;
                if five_star || dungeon.class == KitClass::Large {
                    let (low, _) = dungeon.union_box();
                    sites.insert((seed, hex), (five_star, low[1]));
                }
            }
        }
        sites
    };
    let fives = |sites: &BTreeMap<(u32, Hex), (bool, i32)>| -> Vec<(u32, Hex)> {
        let fives = sites.iter().filter(|(_, (five_star, _))| *five_star);
        fives.map(|(&site, _)| site).collect()
    };
    let larges = sites(&[]);
    let recorded = sites(&[(COLOSSEUM, 61)]);
    let deeper = sites(&[(COLOSSEUM, 66)]);
    let beside = sites(&[(COLOSSEUM, 66), ("kraken_zephyr", 0)]);
    for with in [&recorded, &deeper, &beside] {
        assert!(with.keys().eq(larges.keys()));
    }
    assert_eq!(recorded.values().map(|&(_, low)| low).min(), Some(0));
    assert!(fives(&deeper).len() < fives(&recorded).len());
    assert_eq!(fives(&beside), fives(&sites(&[(COLOSSEUM, 0)])));
}

/// With the archive: its kraken and its colosseum stand in boxes of their recorded sizes, the lure at
/// its recorded height there, as deep in the ground as recorded and the kraken on the sea, too. They
/// hold more than half of Uber 12's large sites (399 of 712 recorded).
#[test]
fn archive_lures_as_recorded() {
    let Some(kits) = archive_kits() else {
        return;
    };
    let (mut lures, mut larges, mut at_sea, mut low_down) = (0.0_f64, 0.0, 0, 0);
    for seed in 0..14 {
        let world = TierWorld {
            turn: seed,
            ..TierWorld::new(ZoneLevel::new(15).unwrap(), 7_919 * (seed + 1))
        };
        for (_, dungeon) in ground_of(world, kits.clone()).mapped_dungeons() {
            let (size, up, plug) = match dungeon.kit.name.as_str() {
                "kraken_zephyr" => ([110, 109, 110], 44, 56),
                COLOSSEUM => ([125, 100, 125], 10, 61),
                _ if dungeon.class == KitClass::Large => {
                    larges += 1.0;
                    continue;
                }
                _ => continue,
            };
            assert_eq!(dungeon.class, KitClass::FiveStar);
            lures += 1.0;
            let (low, high) = dungeon.union_box();
            assert_eq!([0, 1, 2].map(|axis| high[axis] - low[axis]), size);
            let (lure, _) = dungeon.master_spot().unwrap();
            assert_eq!((lure[1] - low[1], dungeon.origin[1] - low[1]), (up, plug));
            let rooms = dungeon.spots().into_iter();
            let rooms = rooms.filter(|(spot, _)| *spot == Spot::Quest).count();
            assert!(rooms >= 5, "{rooms} rooms");
            at_sea += u32::from(size[0] == 110 && low[1] == 5);
            low_down += u32::from(size[0] == 125 && low[1] < 4);
        }
    }
    let share = lures / (lures + larges);
    assert!((share - 399.0 / 712.0).abs() < 0.08, "{lures} {larges}");
    // Seen: 15 of 70 krakens with their lowest cell at 5, none lower.
    assert!(at_sea > 10, "{at_sea} at sea");
    // Seen: 4 of 42 colosseums with their lowest cell at 0, 2, 2 and 3.
    assert!(low_down > 0);
}

/// The seconds of a run of Geode Topside's flower.
const PETALS: u64 = 180;

/// Geode Topside's: two bosses and three rooms at once in its own time, forty of its four kinds in
/// its mob spots. All five done win it: a boss leaves a large chest and a room a small one, open to
/// all, nothing is locked, and each of its creatures and quests has its kind's tag and its zone's.
#[test]
fn flower_won() {
    let mut p = Played::made("topside", 13, (topside, flower));
    let quests = p.quests();
    let bosses = quests.iter().filter(|q| q.role == QuestRole::Boss);
    assert_eq!((quests.len(), bosses.count()), (5, 2));
    assert_eq!((p.standing(Part::Console), p.creatures()), (1, 40));
    assert!(p.uses(p.console_at()));
    let Phase::Wave(_, lasts) = p.run().phase else {
        panic!("{:?}", p.run());
    };
    assert_eq!((lasts.as_secs(), p.run().wave_s), (PETALS, PETALS));
    let instance = p.t.registry.instance(p.world).unwrap();
    let mut kinds = BTreeMap::new();
    for mob in instance.mobs() {
        let tagged = |tag: &str| mob.tags.iter().any(|own| own == tag);
        if tagged("5star_npc") {
            assert!(tagged("topsideFivestarNPC") && tagged("geode_surface"));
            *kinds.entry(mob.kind.clone()).or_insert(0) += 1;
        }
    }
    assert!(
        kinds.len() == 4 && kinds.values().sum::<i32>() == 42,
        "{kinds:?}"
    );
    for quest in p.asked() {
        if let Objective::Kill { adds, .. } = &quest.objective {
            assert_eq!(adds, &["npc/foxspirit_shadowfish"; 2]);
        }
        p.does(&quest);
    }
    let run = p.run();
    assert!(run.won && matches!(run.phase, Phase::Over(..)), "{run:?}");
    let left = [Part::Chest, Part::BossChest, Part::Vault, Part::Console];
    assert_eq!(left.map(|part| p.standing(part)), [3, 2, 0, 0]);
    let over = Act::FiveStarCleared {
        kind: "topside",
        land: p.land(),
        level: 13,
        in_time: true,
        bosses: Vec::new(),
    };
    let paid = cleared_acts(&mut p);
    assert_eq!(paid, [(SessionId(1), over.clone()), (SessionId(2), over)]);
    p.pass(1);
    assert!(p.cleared() && !p.uses(p.console_at()));
}

/// A run whose time is up is lost for good and pays nobody (seen once, at 180.0 s, with four of its
/// five quests done).
#[test]
fn flower_lost() {
    let mut p = Played::made("topside", 13, (topside, flower));
    assert!(p.uses(p.console_at()));
    let asked = p.asked();
    for quest in asked.iter().filter(|quest| quest.role != QuestRole::Boss) {
        p.does(quest);
    }
    p.put(1, stand(p.console_at()));
    p.pass(PETALS);
    let run = p.run();
    assert!(!run.won && matches!(run.phase, Phase::Over(..)), "{run:?}");
    assert_eq!((run.done.len(), p.cleared()), (3, true));
    assert_eq!(
        (p.standing(Part::BossChest), p.standing(Part::Console)),
        (0, 0)
    );
    assert!(cleared_acts(&mut p).is_empty());
}

/// Geode Topside's large sites by the recordings: 236 of 351 at 11 to 14 hold one of its own kits,
/// and at 15 some 242 of 801 one and 408 one of the depths'. No large site stays empty.
#[test]
fn topside_stands_by_its_share() {
    let kits = || with_larges(&[(FLOWER, 0), (COLOSSEUM, 0)]);
    let share = |level: u8| {
        let mut sites = [0.0; 3];
        for seed in 0..60 {
            let world = TierWorld::new(ZoneLevel::new(level).unwrap(), 7_919 * (seed + 1));
            let ground = ground_of(topside(world), kits());
            for (_, dungeon) in ground.mapped_dungeons() {
                let [x, _, z] = dungeon.origin;
                let zone = ground.zone_at(x, z).unwrap();
                if ground.recipe().zones[zone].biome == Biome::VugWorldBoss {
                    continue;
                }
                match dungeon.kit.name.as_str() {
                    FLOWER => sites[0] += 1.0,
                    COLOSSEUM => sites[1] += 1.0,
                    _ if dungeon.class == KitClass::Large => sites[2] += 1.0,
                    _ => {}
                }
            }
        }
        let all: f64 = sites.iter().sum();
        assert!(all > 800.0, "{sites:?}");
        sites.map(|n| n / all)
    };
    let near = |ours: [f64; 3], seen: [f64; 3]| {
        let far = ours
            .iter()
            .zip(seen)
            .any(|(ours, seen)| (ours - seen).abs() > 0.04);
        assert!(!far, "{ours:?} for {seen:?}");
    };
    near(share(13), [236.0 / 351.0, 0.0, 115.0 / 351.0]);
    near(share(15), [242.0 / 801.0, 408.0 / 801.0, 149.0 / 801.0]);
}
