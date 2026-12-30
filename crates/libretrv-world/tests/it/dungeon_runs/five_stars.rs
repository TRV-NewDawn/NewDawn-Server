//! A five-star dungeon's run (`libretrv_world::five_star`), played whole: won waves, a lost one,
//! one left alone and one come back to. A made-up kit under the ship's name, its console in the
//! middle, its boss's place and six rooms around it.

use libretrv_content::tables::{ItemCatalog, ItemDef};
use libretrv_store::AccountId;
use libretrv_world::five_star::{FiveStarData, MasterChange, Part, Phase};
use libretrv_world::kill_quests::{KillQuest, Objective, QuestRole};
use libretrv_world::{Act, ItemStack, WorldContent};

use super::*;

/// The seconds of a wave.
const WAVE: u64 = 120;
/// What opens the boss's chest.
const KEY: &str = "item/key/giantlands_01";

fn ship() -> Kits {
    let path = PathBuf::from("ship.blueprint");
    let floor = (-24..=24).flat_map(|x| (-24..=24).map(move |z| (x, z)));
    let cells = floor.filter(|&at| at != (0, 0)).map(|(x, z)| PieceCell {
        pos: [x, 0, z],
        kind: 21,
        data: 0x30_4050,
    });
    let mut source = MemoryPieces::new();
    let cells: Vec<PieceCell> = cells.collect();
    let count = cells.len();
    let made = PieceCells {
        cells,
        ..PieceCells::default()
    };
    source.insert(path.clone(), made);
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
    let tags = [tag(77, [0, 1, 0]), tag(4, [20, 1, 0]), tag(1, [-10, 1, 0])];
    let shape = PieceShape {
        name: "hull".into(),
        path,
        plug: tag(0, [0, 0, 0]),
        sockets: Vec::new(),
        tags: (tags.into_iter())
            .chain(rooms.map(|at| tag(3, at)))
            .collect(),
        bounds: BoundingBox {
            min: [-24, 0, -24],
            max: [24, 8, 24],
        },
        collisions: Vec::new(),
        cells: count,
    };
    let kit = Kit {
        name: "fivestar_spacecraft".into(),
        kind: KitKind::Dungeon,
        pieces: vec![KitPiece {
            shape: Arc::new(shape),
            quantity: 1,
            weight: 1.0,
        }],
        bounds: None,
        skipped: Vec::new(),
        folder: "giantlands/fivestar_spacecraft".into(),
        captured: false,
    };
    Kits::new(vec![kit], Arc::new(source), &[])
}

fn keyed() -> Arc<WorldContent> {
    let key = ItemDef {
        category: "Items".into(),
        channel: Some(2.0),
        ..ItemDef::new(KEY)
    };
    let items = ItemCatalog::from_items(vec![key]);
    Arc::new(Arc::unwrap_or_clone(content()).with_items(items))
}

/// An Uber 10 world with a five-star dungeon, the players and the clock.
struct Played {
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
    /// Alice by the console, Bob in the dungeon's far corner and Carol outside its box.
    fn new() -> Self {
        let mut t = harness_of(Store::open_in_memory().unwrap(), keyed(), ship);
        let uber10 = ZoneLevel::new(13).unwrap();
        let world = t.registry.fixed_tier_world(&mut t.store, uber10).unwrap();
        let row = t.store.worlds().get(world).unwrap().unwrap();
        let ground = ground_of(TierWorld::of_row(&row).unwrap(), ship());
        let mut mapped = ground.mapped_dungeons().into_iter();
        let found = mapped.find(|(_, dungeon)| dungeon.class == KitClass::FiveStar);
        let (_, dungeon) = found.expect("an Uber 10 world holds a five-star dungeon");
        let players = ["Alice", "Bob", "Carol"].map(|name| t.account(name));
        for (session, &account) in (1..).zip(&players) {
            let seed = PlayerSeed::new(account);
            (t.registry
                .join(&mut t.store, world, SessionId(session), seed))
            .unwrap();
        }
        let mut played = Self {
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
        if let Objective::Swarm(swarm) = &quest.objective {
            assert!(self.uses(quest.at), "its skull starts it");
            assert_eq!(swarm.kills, 30);
        }
        for _ in 0..8 {
            (self.t.registry)
                .kill_mobs(SessionId(1), 9.0, false, self.now)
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

    /// Alice opens the locked chest at `at` with a key of hers, which it takes.
    fn opens(&mut self, at: [i32; 3]) {
        self.put(1, stand(at));
        let (t, alice) = (&mut self.t, SessionId(1));
        let given = [ItemStack::new(KEY, 1)];
        (t.registry
            .grant_items(&mut t.store, self.alice, &given, &[]))
        .unwrap();
        let held = |t: &Harness| {
            let bag = t.registry.inventory(alice).unwrap();
            let slot = bag.items().find(|(.., slot)| slot.item.prefab == KEY);
            slot.map(|(.., slot)| slot.item.id)
        };
        let item = held(t).expect("the key in the bag");
        assert!(t.registry.use_key(alice, item, 1, self.now), "it takes one");
        self.pass(5);
        assert_eq!(held(&self.t), None, "the key is spent");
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
                    if *prop == Prop::FiveStar(Biome::Giantlands, part) =>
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
    p.opens(asked[0].at);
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
    assert!(FiveStarData::builtin().land(Biome::Giantlands).is_some());
}
