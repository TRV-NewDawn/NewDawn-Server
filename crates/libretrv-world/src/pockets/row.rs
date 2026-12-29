//! The long random row: two owners build in their five slots each, in two worlds that are threads
//! of their own as trvd's are, claim, switch, clear, stand slots in pockets, leave and come back,
//! while the store refuses to write now and then and the server crashes. After each step every slot
//! is compared, wherever it is, with a plain model of what its owner built. Each run plays a few
//! known rows and a new one; `POCKETS_SEED=<seed>` plays one alone, `POCKETS_ROWS=<n>` that many
//! new ones.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use libretrv_store::{Aabb, AccountId, Actor, Store, WorldId, WorldKind};

use super::*;
use crate::block::BlockId;
use crate::cornerstone::{Change, CornerstoneSettings, SLOTS, fixtures_of};
use crate::cornerstone_file::LotBuild;
use crate::garden::GardenEntry;
use crate::geom::local_of_index;
use crate::guard::EditCause;
use crate::test_rig::{account, class, flat_hub, palette, registry};
use crate::voxels;
use crate::{Block, BlockCatalog, ClassCatalog, PlayerSeed, Registry, WorldContent};

/// A cell in the lot's frame.
type At = [u32; 3];

/// A build as its owner knows it, in the lot's frame.
#[derive(Clone, Debug, Default, PartialEq)]
struct Build {
    /// The cells built or dug, each with its quarter turns.
    cells: BTreeMap<At, (Block, u8)>,
    /// The objects standing in it, each with its quarter turns.
    things: BTreeMap<At, (String, u8)>,
    /// The plants, each with its seed and when it was planted, Unix ms.
    plants: BTreeMap<At, (String, i64)>,
}

impl Build {
    /// Read as a save holds it.
    fn read(blob: &[u8], fixtures: Option<&serde_json::Value>, blocks: &BlockCatalog) -> Self {
        let set = voxels::decode(blob, blocks).unwrap();
        assert_eq!((set.dims, set.unresolved), (crate::LOT_DIMS, 0));
        let (things, garden, left_out) = fixtures_of(fixtures, &set.voxels);
        assert_eq!(left_out, 0);
        let turns = |index| {
            set.words
                .get(index)
                .map_or(0, |word| (word >> 27) as u8 & 3)
        };
        let cells = set.voxels.iter().map(|(index, &block)| {
            let at = local_of_index(*index, set.dims).unwrap();
            (at, (block, turns(index)))
        });
        let count = things.len();
        let things = things.into_iter().map(|f| (f.cell, (f.path, f.turn)));
        let things: BTreeMap<_, _> = things.collect();
        assert_eq!(things.len(), count, "two things on one cell");
        let plant = |entry: GardenEntry| (entry.cell, (entry.seed, entry.planted));
        Self {
            cells: cells.collect(),
            things,
            plants: garden.into_values().map(plant).collect(),
        }
    }

    /// The block it shows at `at`.
    fn block(&self, at: At) -> Block {
        let base = if at[1] < FLOOR { STONE } else { Block::Air };
        self.cells.get(&at).map_or(base, |(block, _)| *block)
    }
}

/// The floor's height in the lot's frame.
const FLOOR: u32 = crate::BAND_BELOW as u32;
/// The ground, as which a base is solid.
const STONE: Block = Block::Palette(BlockId(3));

/// Where a build stands: on this plot of its world, or in a pocket.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Home(usize),
    Pocket,
}

#[derive(Clone, Debug)]
struct Standing {
    place: Place,
    build: Build,
    change: Change,
}

/// What becomes of one slot.
#[derive(Clone, Debug, Default)]
struct Slot {
    /// The store's latest revision.
    saved: Build,
    /// A failed save, and the thread that keeps it.
    pending: Option<(usize, Build)>,
    standing: Option<Standing>,
    /// The world it last stood in, if in a pocket.
    last: Option<usize>,
}

#[derive(Clone, Debug)]
struct Owner {
    account: AccountId,
    session: SessionId,
    slots: [Slot; SLOTS],
    selected: usize,
    /// The world it is in.
    world: Option<usize>,
    /// The pocket it is in, by its owner and slot.
    inside: Option<(usize, usize)>,
    switched: Option<Instant>,
}

impl Owner {
    fn home(&self) -> Option<(usize, usize)> {
        let mut slots = self.slots.iter().enumerate();
        slots.find_map(|(slot, of)| match of.standing.as_ref()?.place {
            Place::Home(plot) => Some((slot, plot)),
            Place::Pocket => None,
        })
    }

    fn stands(&self, slot: usize) -> bool {
        self.slots[slot].standing.is_some()
    }
}

/// The thread that writes what a leave could not: trvd's store thread.
const DESK: usize = 2;
/// The plots of each world, by origin and facing.
const PLOTS: [[([i32; 2], u8); 3]; 2] = [
    [([512, 512], 0), ([544, 512], 1), ([512, 560], 2)],
    [([512, 512], 3), ([576, 512], 0), ([512, 640], 1)],
];

fn spec((origin, facing): ([i32; 2], u8)) -> PlotSpec {
    PlotSpec {
        origin,
        floor: crate::provisional::FLAT_SURFACE_Y + 1,
        facing,
    }
}

/// The cells all builds use, the same ones: two layers over the floor and two under it.
const WINDOW: [[u32; 2]; 3] = [[7, 8], [FLOOR - 2, FLOOR + 1], [7, 8]];
const BLOCKS: u32 = 4;
/// The things: a post, a chest and a decoration, all alike to a lot.
const THINGS: [&str; 3] = [
    "placeable/zq_post",
    "placeable/zq_chest",
    "placeable/zq_deco",
];

/// A splitmix64 row.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn cell(&mut self) -> At {
        WINDOW.map(|[low, high]| low + self.below((high - low + 1) as usize) as u32)
    }
}

/// One step of a row. `works` is whether the store takes a build then.
#[derive(Clone, Debug)]
enum Step {
    Join {
        who: usize,
        world: usize,
    },
    Leave {
        who: usize,
        works: bool,
    },
    Claim {
        who: usize,
        plot: usize,
        works: bool,
    },
    Switch {
        who: usize,
        slot: usize,
        works: bool,
    },
    Clear {
        who: usize,
        slot: usize,
        works: bool,
    },
    PickUp {
        who: usize,
        works: bool,
    },
    Stand {
        who: usize,
        slot: usize,
    },
    Close {
        who: usize,
        slot: usize,
        works: bool,
    },
    Enter {
        who: usize,
        of: usize,
        slot: usize,
    },
    GoOut {
        who: usize,
    },
    /// `who` builds in `of`'s slot.
    Edit {
        who: usize,
        of: usize,
        slot: usize,
        at: At,
        block: Block,
        turns: u8,
    },
    Put {
        who: usize,
        of: usize,
        slot: usize,
        at: At,
        thing: usize,
        turns: u8,
    },
    Take {
        who: usize,
        of: usize,
        slot: usize,
        at: At,
    },
    Plant {
        who: usize,
        slot: usize,
        at: At,
        block: Block,
    },
    Age {
        who: usize,
        ms: i64,
    },
    Import {
        who: usize,
        slot: usize,
        at: At,
        block: Block,
    },
    /// One thread's timer, or its last write at a stop.
    Flush {
        thread: usize,
        stops: bool,
        works: bool,
    },
    Crash,
    Restart,
}

struct Row {
    dice: Dice,
    _dir: tempfile::TempDir,
    path: PathBuf,
    content: Arc<WorldContent>,
    stores: [Store; 3],
    threads: [Registry; 3],
    worlds: [WorldId; 2],
    owners: [Owner; 2],
    now: Instant,
    /// The time of the next plant, Unix ms.
    planted: i64,
    /// How often each of [`TOLD`] came about.
    told: [usize; TOLD.len()],
}

/// What a row is there for: one in which it never came about proves nothing.
const TOLD: [&str; 9] = [
    "an owner leaves with pockets standing",
    "a slot that was a pocket stands in the other world next",
    "a pocket's save fails",
    "a failed save is placed again",
    "blocks on one cell of two standing builds",
    "things on one cell of two standing builds",
    "plants on one cell of two standing builds",
    "a line breaks in a pocket",
    "a guest is put out",
];

/// Three registries over one database, each with a connection of its own: two that hold a world
/// each, and the desk.
fn threads(
    path: &std::path::Path,
    content: &Arc<WorldContent>,
) -> ([Store; 3], [Registry; 3], [WorldId; 2]) {
    let mut stores = [0, 1, 2].map(|_| Store::open(path).unwrap());
    let mut threads = PLOTS.iter().chain([&PLOTS[0]]).map(|plots| {
        let mut flat = flat_hub(&content.blocks);
        let bounds = Aabb::from_corners([-4096, 0, -4096], [4095, 255, 4095]);
        for config in [&mut flat.hub.config, &mut flat.adventure.config] {
            config.bounds = bounds;
            config.plots = plots.map(spec).to_vec();
        }
        registry(Arc::clone(content), flat)
    });
    let mut threads = [(); 3].map(|()| threads.next().unwrap());
    let hub = threads[0].ensure_hub(&mut stores[0]).unwrap();
    let there = stores[1].worlds().get_by_name("zq").unwrap();
    let there = match there {
        Some(world) => world.id,
        None => {
            let kind = WorldKind::Adventure;
            let made = threads[1].create_world(&mut stores[1], "zq", kind, Some(1));
            made.unwrap().id
        }
    };
    threads[1].load(&mut stores[1], there).unwrap();
    (stores, threads, [hub, there])
}

impl Row {
    fn new(seed: u64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trvd.db");
        // Each a block of kind 1 with a colour of its own, which a turn shows on.
        let mut palette = palette();
        for (value, entry) in (1..).zip(&mut palette.entries) {
            entry.raw = [Some(2), Some(0), Some(value)];
        }
        let blocks = BlockCatalog::from_palette(&palette).unwrap();
        let classes = ClassCatalog::from_classes(&[class("knight")]).unwrap();
        // The model knows no wait between two clears of a slot.
        let mut tuning = crate::data::Data::builtin().tuning().clone();
        tuning.cornerstones.clear_cooldown_s = 0;
        let data = (**crate::data::Data::builtin()).clone().with_tuning(tuning);
        let content = Arc::new(WorldContent {
            data: Arc::new(data),
            ..WorldContent::new(blocks, classes)
        });
        let (mut stores, threads, worlds) = threads(&path, &content);
        let owners = [1, 2].map(|session| Owner {
            account: account(&mut stores[0], session),
            session: SessionId(session),
            slots: Default::default(),
            selected: 0,
            world: None,
            inside: None,
            switched: None,
        });
        Self {
            dice: Dice(seed),
            _dir: dir,
            path,
            content,
            stores,
            threads,
            worlds,
            owners,
            now: Instant::now(),
            planted: 1_000_000_000_000,
            told: Default::default(),
        }
    }

    fn tells(&mut self, what: &str) {
        let at = TOLD.iter().position(|told| *told == what);
        self.told[at.unwrap()] += 1;
    }

    /// From now on the store refuses every build, or takes them again.
    fn store_works(&self, works: bool) {
        let conn = rusqlite::Connection::open(&self.path).unwrap();
        // As the store's own commits: no wait for the disk.
        conn.pragma_update(None, "synchronous", "OFF").unwrap();
        let each = ["INSERT", "UPDATE"].map(|on| {
            if works {
                format!("DROP TRIGGER IF EXISTS zq_{on};")
            } else {
                format!(
                    "CREATE TRIGGER zq_{on} BEFORE {on} ON cornerstones
                     BEGIN SELECT RAISE(ABORT, 'zq'); END;"
                )
            }
        });
        conn.execute_batch(&each.concat()).unwrap();
    }

    fn draw(&mut self) -> Step {
        let dice = &mut self.dice;
        let who = dice.below(2);
        let of = if dice.below(8) == 0 { 1 - who } else { who };
        let works = dice.below(3) != 0;
        // Mostly a slot that stands, for what needs one; any, for what mustn't.
        let any = dice.below(SLOTS);
        let standing = |of: usize| {
            let standing = (0..SLOTS).filter(|&slot| self.owners[of].stands(slot));
            standing.collect::<Vec<usize>>()
        };
        let picks = [0, 1].map(|of| match &standing(of)[..] {
            [] => any,
            _ if dice.below(8) == 0 => any,
            some => some[dice.below(some.len())],
        });
        let (slot, its) = (picks[who], picks[of]);
        // Mostly where the other one is.
        let world = dice.below(2);
        let world = (self.owners[1 - who].world.filter(|_| dice.below(2) == 0)).unwrap_or(world);
        if self.owners[who].world.is_none() && dice.below(3) != 0 {
            return Step::Join { who, world };
        }
        if self.owners[who].home().is_none() && dice.below(2) != 0 {
            return Step::Claim {
                who,
                plot: dice.below(3),
                works,
            };
        }
        let at = dice.cell();
        let block = match dice.below(BLOCKS as usize + 2) as u32 {
            n if n < BLOCKS => Block::Palette(BlockId(n)),
            _ => Block::Air,
        };
        let solid = Block::Palette(BlockId(dice.below(BLOCKS as usize) as u32));
        let turns = dice.below(4) as u8;
        match dice.below(100) {
            0..3 => Step::Join { who, world },
            3..6 => Step::Leave { who, works },
            6..9 => Step::Claim {
                who,
                plot: dice.below(3),
                works,
            },
            9..12 => Step::Switch {
                who,
                slot: any,
                works,
            },
            12 => Step::Clear { who, slot, works },
            13 => Step::PickUp { who, works },
            14..26 => Step::Stand { who, slot: any },
            26..28 => Step::Close { who, slot, works },
            28..34 => {
                let there = self.owners[0].world == self.owners[1].world;
                let of = if there { dice.below(2) } else { who };
                let slot = picks[of];
                Step::Enter { who, of, slot }
            }
            34..36 => Step::GoOut { who },
            36..62 => Step::Edit {
                who,
                of,
                slot: its,
                at,
                block,
                turns,
            },
            62..73 => Step::Put {
                who,
                of,
                slot: its,
                at,
                thing: dice.below(3),
                turns,
            },
            73..79 => Step::Take {
                who,
                of,
                slot: its,
                at,
            },
            79..86 => Step::Plant {
                who,
                slot,
                at,
                block: solid,
            },
            86..88 => Step::Age {
                who,
                ms: 1 + dice.below(5000) as i64,
            },
            88..90 => Step::Import {
                who,
                slot: any,
                at,
                block: solid,
            },
            90..98 => Step::Flush {
                thread: dice.below(3),
                stops: dice.below(2) == 0,
                works,
            },
            98 => Step::Crash,
            _ => Step::Restart,
        }
    }

    /// The spec of the lot `of`'s build of `slot` stands on.
    fn lot(&self, of: usize, slot: usize) -> Option<(usize, PlotSpec)> {
        let owner = &self.owners[of];
        let world = owner.world?;
        owner.slots[slot].standing.as_ref()?;
        let instance = self.threads[world].instance(self.worlds[world]).unwrap();
        let plot = instance.plots.of(owner.account, slot as u8);
        let plot = plot.unwrap_or_else(|| panic!("slot {slot} of {of} does not stand"));
        Some((world, plot.spec))
    }

    // the model

    /// Every standing build of `who`, or its build of `only`, is taken up: saved if it changed,
    /// kept by the thread of its world if the store refuses. Who was in a pocket of it is out.
    fn taken_up(&mut self, who: usize, only: Option<usize>, works: bool) {
        let thread = self.owners[who].world.unwrap();
        for slot in 0..SLOTS {
            if only.is_some_and(|only| only != slot) {
                continue;
            }
            let of = &mut self.owners[who].slots[slot];
            let Some(standing) = of.standing.take() else {
                continue;
            };
            let pocket = standing.place == Place::Pocket;
            of.last = pocket.then_some(thread);
            if standing.change != Change::None {
                if works {
                    of.saved = standing.build;
                } else {
                    of.pending = Some((thread, standing.build));
                    if pocket {
                        self.tells("a pocket's save fails");
                    }
                }
            }
            for guest in 0..2 {
                let inside = &mut self.owners[guest].inside;
                if *inside == Some((who, slot)) {
                    *inside = None;
                    if guest != who {
                        self.tells("a guest is put out");
                    }
                }
            }
        }
    }

    /// `who`'s claim of `plot`, which is free: its cornerstone moves there, or its selected slot's
    /// build comes from a failed save, else from the store.
    fn claimed(&mut self, who: usize, plot: usize, works: bool) {
        let moves = self.owners[who].home().map(|(slot, _)| slot);
        let slot = moves.unwrap_or(self.owners[who].selected);
        let its = self.owners[who].slots[slot].standing.as_ref();
        let change = its.map_or(Change::None, |standing| standing.change);
        self.taken_up(who, None, works);
        self.stood(who, slot, Place::Home(plot));
        // What moves is no older for a save that failed on the way.
        if let Some(standing) = &mut self.owners[who].slots[slot].standing
            && moves.is_some()
            && standing.change == Change::Built
        {
            standing.change = change;
        }
    }

    fn stood(&mut self, who: usize, slot: usize, place: Place) {
        let world = self.owners[who].world;
        let of = &mut self.owners[who].slots[slot];
        let (moved, again) = (of.last.take(), of.pending.is_some());
        if moved.is_some() && moved != world {
            self.tells("a slot that was a pocket stands in the other world next");
        }
        if again {
            self.tells("a failed save is placed again");
        }
        let of = &mut self.owners[who].slots[slot];
        let (build, change) = match of.pending.take() {
            Some((_, build)) => (build, Change::Built),
            None => (of.saved.clone(), Change::None),
        };
        of.standing = Some(Standing {
            place,
            build,
            change,
        });
    }

    /// Whether the plot `plot` of `world` is free.
    fn is_free(&self, world: usize, plot: usize) -> bool {
        !(self.owners.iter()).any(|owner| {
            owner.world == Some(world) && owner.home().is_some_and(|(_, on)| on == plot)
        })
    }

    /// `who`'s build of `slot` stands and it changes.
    fn builds(&mut self, who: usize, slot: usize) -> &mut Build {
        let standing = self.owners[who].slots[slot].standing.as_mut().unwrap();
        standing.change = Change::Built;
        &mut standing.build
    }

    // a step, in the game and in the model

    fn play(&mut self, step: &Step) {
        self.now += Duration::from_secs(1);
        let now = self.now;
        let works = match step {
            Step::Leave { works, .. }
            | Step::Claim { works, .. }
            | Step::Switch { works, .. }
            | Step::Clear { works, .. }
            | Step::PickUp { works, .. }
            | Step::Close { works, .. }
            | Step::Flush { works, .. } => *works,
            _ => true,
        };
        if !works {
            self.store_works(false);
        }
        self.happens(step, now);
        if !works {
            self.store_works(true);
        }
    }

    fn happens(&mut self, step: &Step, now: Instant) {
        match *step {
            Step::Join { who, world } => self.join(who, world),
            Step::Leave { who, works } => self.leave(who, works),
            Step::Claim { who, plot, works } => self.claim(who, plot, works),
            Step::Switch { who, slot, works } => self.switch(who, slot, works),
            Step::Clear { who, slot, works } => self.clear(who, slot, works),
            Step::PickUp { who, works } => {
                let Some(world) = self.owners[who].world else {
                    return;
                };
                let session = self.owners[who].session;
                let removed =
                    self.threads[world].remove_cornerstone(&mut self.stores[world], session);
                let stands = self.owners[who].home().is_some();
                let unsaved = (self.owners[who].slots.iter())
                    .filter_map(|slot| slot.standing.as_ref())
                    .any(|standing| standing.change != Change::None);
                assert_eq!(removed.is_ok(), stands && (works || !unsaved));
                if removed.is_ok() {
                    self.taken_up(who, None, true);
                }
            }
            Step::Stand { who, slot } => {
                let Some(world) = self.owners[who].world else {
                    return;
                };
                let account = self.owners[who].account;
                let stood = self.threads[world].stand_pocket(
                    &mut self.stores[world],
                    account,
                    slot as u8,
                    now,
                );
                let may = self.owners[who].home().is_some() && !self.owners[who].stands(slot);
                assert_eq!(stood.is_ok(), may, "{stood:?}");
                if may {
                    self.stood(who, slot, Place::Pocket);
                }
            }
            Step::Close { who, slot, works } => {
                let Some(world) = self.owners[who].world else {
                    return;
                };
                let account = self.owners[who].account;
                let closed =
                    self.threads[world].close_pocket(&mut self.stores[world], account, slot as u8);
                let standing = self.owners[who].slots[slot].standing.as_ref();
                let may = standing.is_some_and(|standing| standing.place == Place::Pocket);
                assert_eq!(closed.is_ok(), may, "{closed:?}");
                if may {
                    self.taken_up(who, Some(slot), works);
                }
            }
            Step::Enter { who, of, slot } => {
                let Some(world) = self.owners[who].world else {
                    return;
                };
                let account = self.owners[of].account;
                let session = self.owners[who].session;
                let entered = self.threads[world].enter_pocket(session, account, slot as u8, now);
                let standing = self.owners[of].slots[slot].standing.as_ref();
                let may = self.owners[of].world == Some(world)
                    && standing.is_some_and(|standing| standing.place == Place::Pocket);
                assert_eq!(entered.is_ok(), may, "{entered:?}");
                if may {
                    self.owners[who].inside = Some((of, slot));
                }
            }
            Step::GoOut { who } => {
                let Some(world) = self.owners[who].world else {
                    return;
                };
                let left = self.threads[world].leave_pocket(self.owners[who].session, now);
                let inside = self.owners[who].inside.take();
                assert_eq!(left.unwrap().is_some(), inside.is_some());
            }
            Step::Edit {
                who,
                of,
                slot,
                at,
                block,
                turns,
            } => {
                self.edit(who, (of, slot), at, (block, turns));
            }
            Step::Put {
                who,
                of,
                slot,
                at,
                thing,
                turns,
            } => {
                self.put(who, (of, slot), at, (thing, turns));
            }
            Step::Take { who, of, slot, at } => self.take(who, (of, slot), at),
            Step::Plant {
                who,
                slot,
                at,
                block,
            } => self.plant(who, slot, at, block),
            Step::Age { who, ms } => {
                let Some(world) = self.owners[who].world else {
                    return;
                };
                let aged = self.threads[world].age_garden(self.owners[who].account, ms);
                assert_eq!(aged.is_ok(), self.owners[who].home().is_some());
                for slot in &mut self.owners[who].slots {
                    let Some(standing) = &mut slot.standing else {
                        continue;
                    };
                    for (_, planted) in standing.build.plants.values_mut() {
                        *planted -= ms;
                    }
                    if !standing.build.plants.is_empty() {
                        standing.change = standing.change.max(Change::Grown);
                    }
                }
            }
            Step::Import {
                who,
                slot,
                at,
                block,
            } => self.import(who, slot, at, block),
            Step::Flush {
                thread,
                stops,
                works,
            } => self.flush(thread, stops, works),
            Step::Crash => self.starts_anew(),
            Step::Restart => {
                for thread in 0..3 {
                    self.flush(thread, true, true);
                }
                self.starts_anew();
            }
        }
    }

    fn join(&mut self, who: usize, world: usize) {
        let owner = &self.owners[who];
        // Its seat is given back once what its leave could not write is written.
        let waits = self.threads[DESK].holds_unsaved_cornerstones(owner.account);
        assert_eq!(
            waits,
            owner.slots.iter().any(|slot| slot.pending.is_some()) && owner.world.is_none()
        );
        if owner.world.is_some() || waits {
            return;
        }
        let seed = PlayerSeed::new(owner.account).with_portals(true);
        let store = &mut self.stores[world];
        (self.threads[world].join(store, self.worlds[world], owner.session, seed)).unwrap();
        self.owners[who].world = Some(world);
    }

    fn leave(&mut self, who: usize, works: bool) {
        let owner = &self.owners[who];
        let Some(world) = owner.world else {
            return;
        };
        let (session, account) = (owner.session, owner.account);
        let standing = owner.slots.iter().filter(|slot| slot.standing.is_some());
        let (standing, inside) = (standing.count(), owner.inside);
        if standing > 1 {
            self.tells("an owner leaves with pockets standing");
        }
        if inside.is_some() {
            self.tells("a line breaks in a pocket");
        }
        let left = self.threads[world].leave(&mut self.stores[world], session);
        left.unwrap();
        self.taken_up(who, None, works);
        // As trvd hands it over (`world_threads::leave_job`).
        if let Some(unsaved) = self.threads[world].take_unsaved_cornerstones(account) {
            let store = &mut self.stores[DESK];
            self.threads[DESK].carry_unsaved_cornerstones(store, account, unsaved);
        }
        let owner = &mut self.owners[who];
        (owner.world, owner.inside, owner.switched) = (None, None, None);
        let mut carried = false;
        for (at, _) in (owner.slots.iter_mut()).filter_map(|slot| slot.pending.as_mut()) {
            (*at, carried) = (DESK, true);
        }
        if carried && works {
            self.written(DESK);
        }
    }

    /// What waits on `thread` is written.
    fn written(&mut self, thread: usize) {
        for slot in self.owners.iter_mut().flat_map(|owner| &mut owner.slots) {
            if let Some((_, build)) = slot.pending.take_if(|(at, _)| *at == thread) {
                slot.saved = build;
            }
        }
    }

    fn plot_id(&self, world: usize, plot: usize) -> EntityId {
        let instance = self.threads[world].instance(self.worlds[world]).unwrap();
        let mut plots = instance.plots();
        let at = |view: &crate::PlotView| view.spec.origin == PLOTS[world][plot].0;
        plots.find(at).unwrap().id
    }

    /// Time enough for a claim's build to rise.
    fn rise(&mut self) {
        self.now += Duration::from_secs(30);
        for thread in &mut self.threads {
            thread.tick(self.now);
        }
    }

    fn claim(&mut self, who: usize, plot: usize, works: bool) {
        let Some(world) = self.owners[who].world else {
            return;
        };
        let (id, session) = (self.plot_id(world, plot), self.owners[who].session);
        let store = &mut self.stores[world];
        let claimed = self.threads[world].claim_plot(store, session, id, self.now);
        let free = self.is_free(world, plot);
        assert_eq!(claimed.is_ok(), free, "{:?}", claimed.err());
        if free {
            self.claimed(who, plot, works);
            self.rise();
        }
    }

    fn switch(&mut self, who: usize, slot: usize, works: bool) {
        let owner = &self.owners[who];
        let Some(world) = owner.world else {
            return;
        };
        let settings = CornerstoneSettings {
            slot: slot as u8,
            damageable: false,
        };
        let store = &mut self.stores[world];
        let set =
            self.threads[world].set_cornerstone_settings(store, owner.session, settings, self.now);
        let home = owner.home().filter(|&(stands, _)| stands != slot);
        let soon = owner
            .switched
            .is_some_and(|last| self.now - last < Duration::from_secs(5));
        assert_eq!(set.is_ok(), home.is_none() || !soon, "{:?}", set.err());
        if home.is_some() && soon {
            return;
        }
        self.owners[who].selected = slot;
        if let Some((_, plot)) = home {
            self.owners[who].switched = Some(self.now);
            self.taken_up(who, None, works);
            self.stood(who, slot, Place::Home(plot));
            self.rise();
        }
    }

    fn clear(&mut self, who: usize, slot: usize, works: bool) {
        let owner = &self.owners[who];
        let Some(world) = owner.world else {
            return;
        };
        let store = &mut self.stores[world];
        let cleared =
            self.threads[world].clear_cornerstone_slot(store, owner.session, slot as u8, self.now);
        let (stands, home) = (owner.stands(slot), owner.home());
        let unsaved = (owner.slots[slot].standing.as_ref())
            .is_some_and(|standing| standing.change != Change::None);
        assert_eq!(cleared.is_ok(), works || stands && !unsaved);
        if cleared.is_err() {
            return;
        }
        if stands {
            self.taken_up(who, None, works);
        }
        if works {
            let of = &mut self.owners[who].slots[slot];
            (of.saved, of.pending) = (Build::default(), None);
        }
        if let Some((_, plot)) = home.filter(|_| stands) {
            let selected = self.owners[who].selected;
            self.stood(who, selected, Place::Home(plot));
            self.rise();
        }
    }

    /// The cell `at` of the frame of the lot of `spec`, in the world.
    fn cell(spec: &PlotSpec, at: At) -> BlockPos {
        spec.world_of(at).unwrap()
    }

    fn edit(
        &mut self,
        who: usize,
        (of, slot): (usize, usize),
        at: At,
        (block, turns): (Block, u8),
    ) {
        let Some((world, spec)) = self.lot(of, slot) else {
            return;
        };
        if self.owners[who].world != Some(world) {
            return;
        }
        let session = self.owners[who].session;
        let blocks = &self.content.blocks;
        let own = crate::columns::block_cell(blocks, block);
        let word = own.filter(|_| turns > 0 && !block.is_air());
        let word = word.map(|cell| cell.data | u32::from(turns) << 27);
        let instance = self.threads[world]
            .instance_mut(self.worlds[world])
            .unwrap();
        let pos = Self::cell(&spec, at);
        let edited = instance.edit_worded(session, pos, block, word, EditCause::Place);
        if of != who {
            assert!(edited.is_err(), "a stranger built");
            return;
        }
        let build = &self.owners[who].slots[slot]
            .standing
            .as_ref()
            .unwrap()
            .build;
        let taken = !block.is_air() && build.things.contains_key(&at);
        assert_eq!(edited.is_ok(), !taken, "{:?}", edited.err());
        let same = build.block(at) == block;
        if taken || same {
            assert!(edited.is_err() || edited.unwrap().change.is_none());
            return;
        }
        let turns = if block.is_air() {
            0
        } else {
            (turns + 4 - spec.facing) % 4
        };
        let build = self.builds(who, slot);
        build.cells.insert(at, (block, turns));
        build.plants.remove(&at);
    }

    fn put(&mut self, who: usize, (of, slot): (usize, usize), at: At, (thing, turns): (usize, u8)) {
        let Some((world, spec)) = self.lot(of, slot) else {
            return;
        };
        if self.owners[who].world != Some(world) {
            return;
        }
        let session = self.owners[who].session;
        let (store, pos) = (&mut self.stores[world], Self::cell(&spec, at));
        let path = THINGS[thing];
        let put = self.threads[world].place_object(store, session, path, pos, turns);
        if of != who {
            assert!(put.is_err(), "a stranger placed a thing");
            return;
        }
        let build = &self.owners[who].slots[slot]
            .standing
            .as_ref()
            .unwrap()
            .build;
        let free = build.block(at).is_air() && !build.things.contains_key(&at);
        assert_eq!(put.is_ok(), free, "{:?}", put.err());
        if free {
            let turn = (turns + spec.facing) % 4;
            let build = self.builds(who, slot);
            build.things.insert(at, (path.to_owned(), turn));
            build.cells.entry(at).or_insert((Block::Air, 0));
        }
    }

    fn take(&mut self, who: usize, (of, slot): (usize, usize), at: At) {
        let Some((world, spec)) = self.lot(of, slot) else {
            return;
        };
        if self.owners[who].world != Some(world) {
            return;
        }
        let session = self.owners[who].session;
        let (store, pos) = (&mut self.stores[world], Self::cell(&spec, at));
        let taken = self.threads[world].remove_object(store, session, pos, self.now);
        let build = &self.owners[of].slots[slot].standing.as_ref().unwrap().build;
        let there = of == who && build.things.contains_key(&at);
        assert_eq!(taken.is_ok(), there, "{:?}", taken.err());
        if there {
            self.builds(who, slot).things.remove(&at);
        }
    }

    fn plant(&mut self, who: usize, slot: usize, at: At, block: Block) {
        let Some((world, spec)) = self.lot(who, slot) else {
            return;
        };
        self.planted += 1;
        let (session, pos) = (self.owners[who].session, Self::cell(&spec, at));
        let instance = self.threads[world]
            .instance_mut(self.worlds[world])
            .unwrap();
        let planted = instance.plant(session, pos, block, ("zq_seed", 0), self.planted);
        let build = &self.owners[who].slots[slot]
            .standing
            .as_ref()
            .unwrap()
            .build;
        let taken = build.things.contains_key(&at);
        assert_eq!(planted.is_ok(), !taken, "{:?}", planted.err());
        if !taken && build.block(at) != block {
            let entry = ("zq_seed".to_owned(), self.planted);
            let build = self.builds(who, slot);
            build.cells.insert(at, (block, 0));
            build.plants.insert(at, entry);
        }
    }

    fn import(&mut self, who: usize, slot: usize, at: At, block: Block) {
        let owner = &self.owners[who];
        let thread = owner.world.unwrap_or(DESK);
        let index = crate::geom::linear_index(at, crate::LOT_DIMS);
        let own = crate::columns::block_cell(&self.content.blocks, block).unwrap();
        let build = LotBuild {
            voxels: BTreeMap::from([(index, block)]),
            words: BTreeMap::from([(index, own.data)]),
            ..LotBuild::default()
        };
        let imported = self.threads[thread].import_cornerstone(
            &mut self.stores[thread],
            Actor::Admin { uid: 1000, pid: 1 },
            owner.account,
            Some(slot as u8),
            &build,
            "zq",
        );
        let may = !owner.stands(slot) && owner.slots[slot].pending.is_none();
        assert_eq!(imported.is_ok(), may, "{:?}", imported.err());
        if may {
            self.owners[who].slots[slot].saved = Build {
                cells: BTreeMap::from([(at, (block, 0))]),
                ..Build::default()
            };
        }
    }

    fn flush(&mut self, thread: usize, stops: bool, works: bool) {
        let (store, registry) = (&mut self.stores[thread], &mut self.threads[thread]);
        let saves = (self.owners.iter())
            .flat_map(|owner| owner.slots.iter().map(move |slot| (owner.world, slot)))
            .any(|(world, slot)| {
                let changed = |standing: &Standing| standing.change != Change::None;
                slot.pending.as_ref().is_some_and(|(at, _)| *at == thread)
                    || world == Some(thread) && slot.standing.as_ref().is_some_and(changed)
            });
        let flushed = if stops {
            registry.flush_all(store)
        } else {
            // Seen changed now, due five seconds on.
            let _ = registry.flush_due(store, self.now);
            self.now += Duration::from_secs(6);
            registry.flush_due(store, self.now)
        };
        assert_eq!(flushed.is_ok(), works || !saves, "{flushed:?}");
        if !works {
            return;
        }
        for owner in &mut self.owners {
            for slot in &mut owner.slots {
                if let Some(standing) = &mut slot.standing
                    && owner.world == Some(thread)
                    && standing.change != Change::None
                {
                    slot.saved = standing.build.clone();
                    standing.change = Change::None;
                }
            }
        }
        self.written(thread);
    }

    /// The server is gone without a word, and another starts over the same database.
    fn starts_anew(&mut self) {
        (self.stores, self.threads, self.worlds) = threads(&self.path, &self.content);
        for owner in &mut self.owners {
            (owner.world, owner.inside, owner.switched) = (None, None, None);
            for slot in &mut owner.slots {
                (slot.pending, slot.standing) = (None, None);
            }
        }
    }

    // the comparison

    /// Every slot of both owners against the model: what stands, where and once; what the world
    /// shows of it; what waits; what the store holds.
    fn check(&mut self) {
        self.tell_alike();
        let blocks = &self.content.blocks;
        let mut standing = BTreeSet::new();
        for (thread, registry) in self.threads.iter().enumerate() {
            for instance in registry.instances() {
                let mut things = 0;
                for plot in instance.plots.standing() {
                    let build = plot.cornerstone.as_deref().unwrap();
                    let owner = (self.owners.iter())
                        .position(|owner| owner.account == build.owner())
                        .unwrap();
                    let slot = usize::from(build.slot());
                    let key = (owner, slot);
                    assert!(standing.insert(key), "{key:?} stands twice");
                    let owner = &self.owners[owner];
                    assert_eq!(
                        owner.world,
                        Some(thread),
                        "{key:?} stands without its owner"
                    );
                    let model = (owner.slots[slot].standing.as_ref())
                        .unwrap_or_else(|| panic!("{key:?} stands"));
                    assert_eq!(plot.pocket, model.place == Place::Pocket, "{key:?}");
                    if let Place::Home(on) = model.place {
                        assert_eq!(plot.spec, spec(PLOTS[thread][on]), "{key:?}");
                    }
                    let saving = build.saving(blocks).unwrap();
                    assert_eq!(usize::from(saving.slot), slot);
                    let read = Build::read(&saving.blob, saving.fixtures.as_ref(), blocks);
                    assert_eq!(read, model.build, "{key:?} standing");
                    assert_eq!(build.change(), model.change, "{key:?}");
                    Self::check_shown(instance, &plot.spec, &model.build, key);
                    things += model.build.things.len();
                }
                assert_eq!(instance.object_count(), things, "things of no build");
                self.check_players(thread, instance);
            }
        }
        for (who, owner) in self.owners.iter().enumerate() {
            for (slot, of) in owner.slots.iter().enumerate() {
                let key = (who, slot);
                assert_eq!(of.standing.is_some(), standing.contains(&key), "{key:?}");
                for (thread, registry) in self.threads.iter().enumerate() {
                    let waits = registry.pending_save(owner.account, slot as u8);
                    let waits = waits.map(|(blob, fixtures)| Build::read(blob, fixtures, blocks));
                    let model = of.pending.as_ref().filter(|(at, _)| *at == thread);
                    assert_eq!(
                        waits.as_ref(),
                        model.map(|(_, build)| build),
                        "{key:?} waits"
                    );
                }
                let row = self.stores[DESK].cornerstones();
                let row = row.latest(owner.account, slot as u8).unwrap();
                let row =
                    row.map(|row| Build::read(&row.voxel_blob, row.fixtures.as_ref(), blocks));
                assert_eq!(row.unwrap_or_default(), of.saved, "{key:?} saved");
            }
            let settings = CornerstoneSettings::load(&mut self.stores[DESK], owner.account);
            assert_eq!(usize::from(settings.unwrap().slot), owner.selected);
        }
    }

    /// Counts what two standing builds of one owner hold on the same cell.
    fn tell_alike(&mut self) {
        let mut alike = [false; 3];
        for owner in &self.owners {
            let builds = owner.slots.iter().filter_map(|slot| slot.standing.as_ref());
            let builds: Vec<&Build> = builds.map(|standing| &standing.build).collect();
            for (n, a) in builds.iter().enumerate() {
                for b in &builds[n + 1..] {
                    let solid = |(at, (block, _)): (&At, &(Block, u8))| {
                        !block.is_air() && b.cells.get(at).is_some_and(|(b, _)| !b.is_air())
                    };
                    alike[0] |= a.cells.iter().any(solid);
                    alike[1] |= a.things.keys().any(|at| b.things.contains_key(at));
                    alike[2] |= a.plants.keys().any(|at| b.plants.contains_key(at));
                }
            }
        }
        for (what, alike) in ["blocks", "things", "plants"].into_iter().zip(alike) {
            if alike {
                self.tells(&format!("{what} on one cell of two standing builds"));
            }
        }
    }

    /// The world shows `build` on the lot of `spec`, cell by cell.
    fn check_shown(instance: &Instance, spec: &PlotSpec, build: &Build, key: (usize, usize)) {
        let [xs, ys, zs] = WINDOW.map(|[low, high]| low..=high);
        let cells = xs.flat_map(|x| {
            let zs = zs.clone();
            ys.clone()
                .flat_map(move |y| zs.clone().map(move |z| [x, y, z]))
        });
        for at in cells {
            let pos = Self::cell(spec, at);
            assert_eq!(instance.block_at(pos), build.block(at), "{key:?} at {at:?}");
            if let Some((block, turns)) = build.cells.get(&at)
                && !block.is_air()
                && !build.plants.contains_key(&at)
            {
                let shown = instance.cell_at(pos, false).unwrap().data >> 27 & 3;
                let turned = u32::from((turns + spec.facing) % 4);
                assert_eq!(shown, turned, "{key:?} at {at:?}");
            }
            let thing = instance
                .object_at(pos)
                .map(|object| (object.path.clone(), (object.rotation + spec.facing) % 4));
            assert_eq!(thing.as_ref(), build.things.get(&at), "{key:?} at {at:?}");
        }
    }

    /// Who is in a pocket is in one that stands.
    fn check_players(&self, thread: usize, instance: &Instance) {
        for owner in self
            .owners
            .iter()
            .filter(|owner| owner.world == Some(thread))
        {
            let player = instance.player_state(owner.session).unwrap();
            let space = instance.sim.space_at(player.position.to_array());
            let lot = owner.inside.map(|(of, slot)| {
                let account = self.owners[of].account;
                instance.pocket_of(account, slot as u8).unwrap().0
            });
            assert_eq!(space, lot.map_or(Space::World, Space::Pocket));
            assert_eq!(player.entered_from.is_some(), lot.is_some());
            let refused = instance.stays(player, instance.spawn());
            assert_eq!(refused, lot.is_none());
        }
        let pockets = instance.plots().filter(|plot| plot.pocket).count();
        assert_eq!(instance.sim.homes.len(), pockets);
    }
}

/// Plays `steps` steps of the row `seed`, how often each of [`TOLD`] came about; what happened is
/// told when a step fails.
fn play(seed: u64, steps: usize) -> [usize; TOLD.len()] {
    let mut row = Row::new(seed);
    let mut played: Vec<Step> = Vec::new();
    for at in 0..steps {
        let step = row.draw();
        played.push(step.clone());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            row.play(&step);
            row.check();
        }));
        if let Err(panic) = result {
            let last = played.len().saturating_sub(24);
            let lines = played[last..].iter().map(|step| format!("  {step:?}\n"));
            let lines: String = lines.collect();
            eprintln!("POCKETS_SEED={seed} fails at step {at}, the last of these:\n{lines}");
            std::panic::resume_unwind(panic);
        }
    }
    row.told
}

/// Five builds of two owners each through a long row of all that can happen to them: none is ever
/// lost, mixed up or doubled.
#[test]
fn five_builds_through_a_long_row() {
    if let Some(seed) = std::env::var_os("POCKETS_SEED") {
        let seed = seed.to_str().and_then(|seed| seed.parse().ok());
        let told = play(seed.expect("POCKETS_SEED is a number"), 4000);
        return eprintln!("{:#?}", TOLD.iter().zip(told).collect::<Vec<_>>());
    }
    let fresh = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos() as u64;
    if let Some(rows) = std::env::var_os("POCKETS_ROWS") {
        let rows = rows.to_str().and_then(|rows| rows.parse().ok());
        let rows: u64 = rows.expect("POCKETS_ROWS is a number");
        let next = std::sync::atomic::AtomicU64::new(0);
        let more = || Some(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        return std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    while let Some(n) = more().filter(|n| *n < rows) {
                        play(fresh + n, 4000);
                    }
                });
            }
        });
    }
    eprintln!("a new row: POCKETS_SEED={fresh}");
    let seeds = [1, 2, 3, 4, 5, fresh];
    let told = std::thread::scope(|scope| {
        let rows = seeds.map(|seed| scope.spawn(move || play(seed, 2000)));
        rows.map(|row| {
            row.join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })
    });
    for (at, what) in TOLD.iter().enumerate() {
        let known = told[..seeds.len() - 1].iter().map(|row| row[at]);
        let times: usize = known.sum();
        eprintln!("{times:5} times {what}");
        assert!(times >= 10, "{what}: {times} times");
    }
}
