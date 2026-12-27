//! What standing builds cost, told by `POCKETS_NUMBERS=1 cargo test --release -p libretrv-world
//! --lib pockets::numbers -- --nocapture`, or `=hut`, `=large`, `=full` for one size; without it
//! nothing is measured.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use libretrv_content::kiwi::Cell;
use libretrv_store::{Aabb, AccountId, Store, WorldId};
use serde_json::json;

use super::*;
use crate::block::BlockId;
use crate::cornerstone::SLOTS;
use crate::geom::linear_index;
use crate::test_rig::{account, class, flat_hub, palette, registry};
use crate::{Block, BlockCatalog, ClassCatalog, LOT_DIMS, PlayerSeed, Registry, WorldContent};

/// A build of `cells` cells in every colour and turn, `things` objects and `plants` planted cells.
#[derive(Clone, Copy)]
struct Size {
    name: &'static str,
    cells: u32,
    things: u32,
    plants: u32,
}

const SIZES: [Size; 3] = [
    Size {
        name: "a hut",
        cells: 1_500,
        things: 20,
        plants: 10,
    },
    Size {
        name: "a large build",
        cells: 15_000,
        things: 200,
        plants: 200,
    },
    Size {
        name: "a full lot",
        cells: 51_200,
        things: 1_024,
        plants: 1_024,
    },
];

/// The hub's owners, 64, as trvd takes them.
const OWNERS: usize = 64;

struct Bench {
    store: Store,
    registry: Registry,
    hub: WorldId,
    owners: Vec<AccountId>,
    _dir: tempfile::TempDir,
}

impl Bench {
    /// `present` owners with their five slots saved as builds of `size`, their homes standing.
    fn new(size: Size, present: usize) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().join("trvd.db")).unwrap();
        let mut palette = palette();
        for (value, entry) in (1..).zip(&mut palette.entries) {
            entry.raw = [Some(2), Some(0), Some(value)];
        }
        let blocks = BlockCatalog::from_palette(&palette).unwrap();
        let classes = ClassCatalog::from_classes(&[class("knight")]).unwrap();
        let content = Arc::new(WorldContent::new(blocks, classes));
        let mut flat = flat_hub(&content.blocks);
        flat.hub.config.bounds = Aabb::from_corners([-4096, 0, -4096], [4095, 255, 4095]);
        let homes = (0..OWNERS as i32).map(|n| PlotSpec {
            origin: [512 + 32 * (n % 8), 512 + 32 * (n / 8)],
            floor: 60,
            facing: (n % 4) as u8,
        });
        flat.hub.config.plots = homes.collect();
        let (blob, fixtures) = saved(size, &content.blocks);
        // Map columns, flat with their top at 59.
        let template = crate::ShellTemplate::blank();
        let ground = crate::ColumnData::generated([0, 0], &template, None, |_, y, _| {
            let ground = Cell {
                kind: 1,
                ..crate::AIR_CELL
            };
            if y < 60 { ground } else { crate::AIR_CELL }
        });
        let set = crate::ColumnSet::flat_ground(ground.unwrap(), [], template).unwrap();
        let terrain = crate::ColumnTerrain::from_set(set, &content.blocks, [400, 400]).unwrap();
        let mut registry = registry(content, move |spec: &crate::WorldSpec<'_>| {
            let mut setup = crate::WorldFactory::setup(&flat, spec)?;
            setup.generator = Box::new(terrain.clone());
            Ok(setup)
        });
        let hub = registry.ensure_hub(&mut store).unwrap();
        let owners: Vec<AccountId> = (1..=present as u64)
            .map(|session| account(&mut store, session))
            .collect();
        for &owner in &owners {
            for slot in 0..SLOTS as u8 {
                let mut cornerstones = store.cornerstones();
                (cornerstones.save(owner, slot, None, &blob, Some(&fixtures))).unwrap();
            }
        }
        let plots: Vec<EntityId> = registry
            .instance(hub)
            .unwrap()
            .plots()
            .map(|plot| plot.id)
            .collect();
        // As a world's thread has it.
        store.stop_auto_checkpoints().unwrap();
        let now = Instant::now();
        for (n, &owner) in owners.iter().enumerate() {
            let session = SessionId(n as u64 + 1);
            (registry.join(&mut store, hub, session, PlayerSeed::new(owner))).unwrap();
            registry
                .claim_plot(&mut store, session, plots[n], now)
                .unwrap();
        }
        Self {
            store,
            registry,
            hub,
            owners,
            _dir: dir,
        }
    }

    fn stand(&mut self, pockets: usize) -> Vec<Duration> {
        let each = (0..pockets).map(|n| (self.owners[n / 4], (n % 4) as u8 + 1));
        let each: Vec<(AccountId, u8)> = each.collect();
        let stood = each.into_iter().map(|(owner, slot)| {
            let began = Instant::now();
            (self
                .registry
                .stand_pocket(&mut self.store, owner, slot, began))
            .unwrap();
            began.elapsed()
        });
        stood.collect()
    }
}

/// `size` as a save holds it.
fn saved(size: Size, blocks: &BlockCatalog) -> (Vec<u8>, serde_json::Value) {
    let at = |n: u32| [n % 16, n / 256, n / 16 % 16];
    let index = |n| linear_index(at(n), LOT_DIMS);
    // A colour and a turn that repeat nowhere near.
    let mix = |n: u32| n.wrapping_mul(2_654_435_761) >> 16;
    let voxels = (0..size.cells).map(|n| (index(n), Block::Palette(BlockId(mix(n) % 4))));
    let mut voxels: BTreeMap<u32, Block> = voxels.collect();
    let words = voxels.iter().map(|(&index, &block)| {
        let own = crate::columns::block_cell(blocks, block).unwrap().data;
        (index, own | (mix(index) / 7 % 4) << 27)
    });
    let words: BTreeMap<u32, u32> = words.collect();
    let mut fixtures = Vec::new();
    for n in 0..size.things {
        let n = 7 * n;
        voxels.insert(index(n), Block::Air);
        fixtures.push(
            json!({"path": "placeable/zq/interactive_thing", "cell": at(n), "turn": n % 4,
            "item": "placeable/zq/thing"}),
        );
    }
    for n in 0..size.plants {
        let n = 11 * n + 3;
        if voxels.get(&index(n)).is_some_and(|block| !block.is_air()) {
            let planted = json!({"cell": at(n), "seed": "placeable/zq/seed", "planted": 1});
            fixtures.push(json!({ "garden": planted }));
        }
    }
    let words = (words.into_iter()).filter(|(index, _)| !voxels[index].is_air());
    let blob = crate::voxels::encode_lot(LOT_DIMS, &voxels, &words.collect(), blocks);
    (blob.unwrap(), serde_json::Value::Array(fixtures))
}

/// The process' resident memory, in bytes.
fn resident() -> u64 {
    let status = std::fs::read_to_string("/proc/self/statm").unwrap();
    let pages: u64 = status.split(' ').nth(1).unwrap().parse().unwrap();
    pages * 4096
}

fn told(what: &str, mut times: Vec<Duration>) {
    times.sort_unstable();
    let ms = |at: usize| times[at].as_secs_f64() * 1e3;
    let (middle, last) = (times.len() / 2, times.len() - 1);
    eprintln!("| {what} | {:.3} | {:.3} |", ms(middle), ms(last));
}

fn times(n: usize, mut each: impl FnMut(usize)) -> Vec<Duration> {
    let each = |n| {
        let began = Instant::now();
        each(n);
        began.elapsed()
    };
    (0..n).map(each).collect()
}

#[test]
fn numbers_of_standing_builds() {
    let Ok(which) = std::env::var("POCKETS_NUMBERS") else {
        return;
    };
    for size in SIZES {
        if which != "1" && !size.name.contains(&which) {
            continue;
        }
        let (cells, things, plants) = (size.cells, size.things, size.plants);
        eprintln!(
            "\n{}: {cells} cells, {things} things, {plants} plants",
            size.name
        );
        let mut b = Bench::new(size, OWNERS);
        let row = b
            .store
            .cornerstones()
            .latest(b.owners[0], 1)
            .unwrap()
            .unwrap();
        let fixtures = row.fixtures.map_or(0, |f| f.to_string().len());
        eprintln!(
            "saved: {} bytes of blocks, {fixtures} of things",
            row.voxel_blob.len()
        );
        eprintln!("\n| ms | median | most |\n|---|---|---|");

        let now = Instant::now();
        let later = std::cell::Cell::new(now);
        let on = |seconds| {
            later.set(later.get() + Duration::from_secs(seconds));
            later.get()
        };
        let step = || on(2);
        let think = |b: &mut Bench, what| {
            // Every build risen and every garden grown first.
            for _ in 0..30 {
                b.registry.tick(step());
            }
            told(what, times(200, |_| drop(b.registry.tick(step()))));
        };
        think(&mut b, "a think with 64 homes alone");
        let before = resident();
        told("read a slot and stand it", b.stand(PLACES));
        let taken = (resident() - before) as f64 / PLACES as f64 / 1024.0;

        // The parts of one.
        let owner = b.owners[0];
        told(
            "- of it the store's read",
            times(50, |_| {
                b.store.cornerstones().latest(owner, 1).unwrap();
            }),
        );
        let row = b.store.cornerstones().latest(owner, 1).unwrap().unwrap();
        let blocks = b.registry.content().blocks.clone();
        told(
            "- of it unpacking the blocks",
            times(50, |_| {
                crate::voxels::decode(&row.voxel_blob, &blocks).unwrap();
            }),
        );

        think(&mut b, "a think with 64 homes and 256 pockets");
        told(
            "the save timer with nothing changed",
            times(200, |_| {
                b.registry.flush_due(&mut b.store, step()).unwrap();
            }),
        );

        let instance = b.registry.instance(b.hub).unwrap();
        let pockets = instance.plots().filter(|plot| plot.pocket);
        let lots: Vec<[i32; 2]> = pockets.map(|plot| plot.spec.origin).collect();
        let homes = instance.plots().filter(|plot| !plot.pocket);
        let homes: Vec<[i32; 2]> = homes.map(|plot| plot.spec.origin).collect();
        for (what, lots) in [
            ("a home's column made", &homes),
            ("a pocket's column made", &lots),
        ] {
            let made = times(lots.len(), |n| {
                instance.column(lots[n], false).unwrap().unwrap();
            });
            told(what, made);
        }
        let bytes = instance
            .column(lots[0], false)
            .unwrap()
            .unwrap()
            .column
            .len();
        eprintln!("| ({bytes} bytes each) | | |");

        // What one who goes in is sent, the lot's column and the empty ones about it.
        let circle = |[x, z]: [i32; 2]| {
            (-5..=5).flat_map(move |i| (-5..=5).map(move |j| [x + 16 * i, z + 16 * j]))
        };
        let sent = times(lots.len(), |n| {
            for at in circle(lots[n]) {
                instance.column(at, false).unwrap().unwrap();
            }
        });
        told("the 121 columns about a pocket made", sent);

        for changed in [1, 5, 256] {
            let mut most = Duration::ZERO;
            let mut whole = Duration::ZERO;
            let mut calls = 0;
            for n in 0..changed {
                let (owner, slot) = (b.owners[n / 4], (n % 4) as u8 + 1);
                let instance = b.registry.instance_mut(b.hub).unwrap();
                instance.plots.touch(owner, slot);
            }
            let start = step();
            b.registry.flush_due(&mut b.store, start).unwrap();
            for second in 5..400 {
                let began = Instant::now();
                let report = b
                    .registry
                    .flush_due(&mut b.store, start + Duration::from_secs(second));
                let took = began.elapsed();
                if report.unwrap().cornerstones_saved == 0 {
                    break;
                }
                (most, whole, calls) = (most.max(took), whole + took, calls + 1);
            }
            on(400);
            let each = whole.as_secs_f64() * 1e3 / changed as f64;
            let most = most.as_secs_f64() * 1e3;
            eprintln!(
                "| saving {changed} changed, in {calls} calls: each, most a call | {each:.3} | {most:.3} |"
            );
        }

        let closed = times(64, |n| {
            let (owner, slot) = (b.owners[63 - n / 4], (n % 4) as u8 + 1);
            (b.registry.close_pocket(&mut b.store, owner, slot)).unwrap();
        });
        told("a pocket taken up, nothing changed", closed);
        for (what, owners, changed) in [
            ("an owner leaves with its home alone", 48..64, false),
            ("- with four pockets", 0..8, false),
            ("- with all five changed", 8..16, true),
        ] {
            for (owner, slot) in owners
                .clone()
                .flat_map(|n| (0..5).map(move |slot| (n, slot)))
            {
                if changed {
                    let instance = b.registry.instance_mut(b.hub).unwrap();
                    instance.plots.touch(b.owners[owner], slot);
                }
            }
            let left = owners.map(|n| {
                let began = Instant::now();
                let session = SessionId(n as u64 + 1);
                let left = b.registry.leave(&mut b.store, session).unwrap();
                assert!(left.saved.is_ok());
                began.elapsed()
            });
            told(what, left.collect());
        }
        eprintln!("\n{taken:.0} KiB of memory a pocket");
    }
}

/// The timer saves a few of the fullest lots a call, whoever waits longest first: those the store
/// refuses, as many as go in a call, hold nobody up.
#[test]
fn a_timer_saves_a_few_full_lots_a_call() {
    let mut b = Bench::new(SIZES[2], 1);
    b.stand(4);
    let owner = b.owners[0];
    let plants = b.registry.age_garden(owner, 0).unwrap();
    assert!(plants > 4_000, "{plants} plants stand");
    let refused = "CREATE TRIGGER refused BEFORE INSERT ON cornerstones WHEN NEW.slot < 3
                   BEGIN SELECT RAISE(ABORT, 'refused'); END";
    let path = b._dir.path().join("trvd.db");
    let sql = |text| {
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(text)
    };
    sql(refused).unwrap();
    let instance = b.registry.instance_mut(b.hub).unwrap();
    for slot in 0..SLOTS as u8 {
        instance.plots.touch(owner, slot);
    }
    let start = Instant::now();
    let mut at = 0;
    let mut call = |b: &mut Bench| {
        at += 1;
        let now = start + Duration::from_secs(60 * at);
        let _ = b.registry.flush_due(&mut b.store, now);
        let instance = b.registry.instance(b.hub).unwrap();
        let unsaved = instance.plots.owned(owner).filter_map(|plot| {
            let build = plot.cornerstone.as_deref()?;
            build.is_unsaved().then(|| build.slot())
        });
        unsaved.collect::<Vec<u8>>()
    };
    assert_eq!(call(&mut b).len(), 5, "the first sees them");
    assert_eq!(call(&mut b), [0, 1, 2, 3, 4], "the refused go first");
    assert_eq!(call(&mut b), [0, 1, 2], "and behind the others after");
    sql("DROP TRIGGER refused").unwrap();
    assert!(call(&mut b).is_empty());
    for slot in 0..SLOTS as u8 {
        let instance = b.registry.instance_mut(b.hub).unwrap();
        instance.plots.touch(owner, slot);
    }
    call(&mut b);
    assert_eq!(call(&mut b).len(), 2, "three a call");
    assert!(call(&mut b).is_empty());
}
