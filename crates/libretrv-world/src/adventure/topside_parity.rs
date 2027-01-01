//! Geode Topside beside what 14 recordings show of it (41 visits, 76,000 map columns, 26 to 28
//! December 2026): a table, and a check that holds the ground to it. With `TRV_INSTALL` and
//! `TRV_DUNGEON_ARCHIVE` set its rocks, its lairs and its large dungeons join the table.
//!
//! ```text
//! cargo test -p libretrv-world --lib topside_parity -- --nocapture
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use libretrv_content::dungeon::{KitLimits, load_archive};
use libretrv_content::kiwi::Cell;

use super::{AdventureGround, Decorations};
use crate::columns::ColumnData;
use crate::data::{Data, KitData};
use crate::dungeons::{FilePieces, KitClass, Kits};
use crate::worlds::adventure2::TOPSIDE;
use crate::worlds::{Biome, TierWorld, WorldKey, ZoneLevel};
use crate::zones::Hex;

const LANDS: [Biome; 3] = [Biome::VugWeathered, Biome::VugCerise, Biome::VugHollow];

/// The level its counts are of: Long Shade, whose ores and plants lie there too.
const LEVEL: u8 = 15;

/// How many hexes of each land are read, in each of [`SEEDS`].
const HEXES: usize = 3;
const SEEDS: [u32; 2] = [3_572_199_442, 692_560_565];

/// What a row is held to: seen, and how far ours may be from it (`None`: printed only).
type Want = (f64, Option<f64>);

/// The rows of a land: seen in the Weathered Wastelands, the Cerise Sandsea, the Hollow Dunes.
const ROWS: [(&str, [Want; 3]); 25] = [
    (
        "top, 5 %",
        [(97.0, Some(1.0)), (98.0, Some(1.0)), (90.0, Some(5.0))],
    ),
    (
        "top, median",
        [(100.0, Some(1.0)), (127.0, Some(10.0)), (103.0, Some(2.0))],
    ),
    (
        "top, 95 %",
        [(103.0, Some(1.0)), (157.0, Some(8.0)), (122.0, Some(8.0))],
    ),
    (
        "columns over a cavern, %",
        [(0.0, Some(3.0)), (0.0, Some(1.0)), (70.8, Some(12.0))],
    ),
    (
        "cavern's floor, median",
        [(0.0, None), (0.0, None), (70.0, Some(2.0))],
    ),
    (
        "cavern's ceiling, median",
        [(0.0, None), (0.0, None), (96.0, Some(2.0))],
    ),
    (
        "glowing pools, %",
        [(18.0, Some(4.0)), (0.0, Some(0.1)), (19.0, Some(4.0))],
    ),
    (
        "grass 34:39, per 10,000",
        [(41.0, Some(8.0)), (40.9, Some(8.0)), (41.4, Some(8.0))],
    ),
    (
        "grass 8:27, per 10,000",
        [(19.4, Some(5.0)), (19.7, Some(5.0)), (20.5, Some(5.0))],
    ),
    (
        "dust, per 10,000",
        [(37.1, Some(9.0)), (37.2, Some(9.0)), (38.2, Some(9.0))],
    ),
    (
        "fog, per 10,000",
        [(0.0, Some(0.0)), (0.0, Some(0.0)), (43.8, Some(14.0))],
    ),
    (
        "corals at 15, per 10,000",
        [(12.2, Some(4.0)), (13.2, Some(4.0)), (8.9, Some(4.0))],
    ),
    (
        "Veridium on top, per 1,000",
        [(0.55, Some(0.25)), (0.63, Some(0.25)), (0.62, Some(0.25))],
    ),
    (
        "Veridium under, per 1,000",
        [(0.15, None), (0.48, None), (2.08, Some(1.0))],
    ),
    (
        "Nitro-Glitterine on top",
        [(0.32, Some(0.2)), (0.33, Some(0.2)), (0.36, Some(0.2))],
    ),
    (
        "Nitro-Glitterine under",
        [(0.11, None), (0.34, None), (1.24, Some(0.7))],
    ),
    (
        "Lichenstone on top at 15",
        [(0.37, Some(0.25)), (0.36, Some(0.25)), (0.24, Some(0.2))],
    ),
    (
        "Lichenstone under at 15",
        [(0.02, None), (0.15, None), (0.83, Some(0.6))],
    ),
    (
        "rocks and trees, per 10,000",
        [(10.2, None), (10.2, None), (15.7, None)],
    ),
    // Of 519, 315 and 450 hexes well inside a player's map; six are too few to hold ours to
    // ([`lairs_as_recorded`]).
    ("lairs a hex", [(2.7, None), (2.7, None), (2.7, None)]),
    (
        "landing pads a hex",
        [(0.36, None), (0.36, None), (0.35, None)],
    ),
    (
        "creatures' points, per 100 map columns at 15",
        [(15.5, Some(4.0)), (17.8, Some(4.0)), (21.3, Some(5.0))],
    ),
    (
        "stiltstitchers of them, %",
        [(36.6, Some(9.0)), (0.0, Some(0.1)), (0.0, Some(0.1))],
    ),
    (
        "crab warriors of them, %",
        [(0.0, Some(0.1)), (39.8, Some(9.0)), (27.5, Some(9.0))],
    ),
    (
        "clams of them, %",
        [(0.0, Some(0.1)), (0.0, Some(0.1)), (25.5, Some(9.0))],
    ),
];

/// The rows of what stands on the ground: the dungeons take their share of it, so that these hold
/// only where the dungeons are read ([`built`]).
const STANDING: [std::ops::Range<usize>; 2] = [7..12, 21..25];

/// Whether the kits and rocks are there to read.
fn built() -> bool {
    let set = |name| std::env::var_os(name).is_some();
    set("TRV_INSTALL") && set("TRV_DUNGEON_ARCHIVE")
}

/// What a land's columns hold.
#[derive(Default)]
struct Count {
    columns: usize,
    tops: Vec<i32>,
    floors: Vec<i32>,
    ceilings: Vec<i32>,
    pools: usize,
    /// Cells one over a natural top, by kind and value.
    grown: BTreeMap<(u16, u32), usize>,
    motes: usize,
    /// Ore cells by place: their value and whether they lie at the ground's top.
    ore: BTreeMap<[i32; 3], (u32, bool)>,
    decorations: usize,
    lairs: Vec<usize>,
    pads: Vec<usize>,
    /// The map columns read, and the creatures' points in them by their kind's name.
    maps: usize,
    points: BTreeMap<String, usize>,
}

fn ground(seed: u32) -> AdventureGround {
    let key = WorldKey::of(TOPSIDE).unwrap();
    let world = TierWorld::adventure2(key, ZoneLevel::new(LEVEL).unwrap(), seed);
    let ground = AdventureGround::new(world, super::tests::template()).unwrap();
    let var = |name| std::env::var_os(name).map(PathBuf::from);
    let (Some(install), Some(archive)) = (var("TRV_INSTALL"), var("TRV_DUNGEON_ARCHIVE")) else {
        return ground;
    };
    let install = libretrv_content::Install::open(install).expect("the install opens");
    let decorations = Decorations::load(&install).expect("the blueprints read");
    let (limits, data) = (KitLimits::DEFAULT, KitData::builtin());
    let pieces = Arc::new(FilePieces::new(limits));
    let (kits, _) = load_archive(&archive, &data.kinds, &limits).expect("the archive reads");
    let lone = Data::builtin().outposts().filter_map(|(biome, outpost)| {
        let kit = outpost.read(&archive, &limits);
        Some((outpost.name(), kit.ok()?, biome))
    });
    let kits = Kits::archive(kits, Arc::clone(&pieces) as _, &[])
        .join(Kits::outposts(lone.collect(), pieces));
    ground
        .with_decorations(Arc::new(decorations))
        .with_dungeons(kits)
}

/// Whether `cell` is ground: earth, a pool's glow, ore.
fn earth(cell: Cell) -> bool {
    matches!(
        (cell.kind, cell.data),
        (1, 16 | 17) | (55, 4_651_738) | (27, _)
    )
}

/// Counts the block column at `(x, z)` of `column`, if it is natural ground alone.
fn read(count: &mut Count, column: &ColumnData, [ox, oz]: [i32; 2], [x, z]: [usize; 2]) {
    let at = |y: i32| column.cell(x, y as usize, z).unwrap_or(super::AIR_CELL);
    let Some(top) = (4..200).rev().find(|&y| at(y).kind == 1 || earth(at(y))) else {
        return;
    };
    if (top + 1..200).any(|y| !matches!(at(y).kind, 0 | 8 | 34 | 63 | 107)) || !earth(at(top)) {
        return;
    }
    count.columns += 1;
    count.tops.push(top);
    for y in top + 1..=top + 2 {
        let cell = at(y);
        if cell.kind != 0 {
            *(count.grown.entry((cell.kind, cell.data & 0xFFFF))).or_default() += 1;
        }
    }
    let voids: Vec<i32> = (70..top).filter(|&y| at(y).kind == 0).collect();
    if let (Some(&low), Some(&high)) = (voids.first(), voids.last())
        && high - low >= 3
        && low < 95
    {
        let floor = (60..=low).rev().find(|&y| earth(at(y))).unwrap_or(low);
        count.floors.push(floor);
        count.ceilings.push(high + 1);
    }
    count.pools += usize::from([66, 97].iter().any(|&y| at(y).kind == 55));
    count.motes += (66..top).filter(|&y| at(y).kind == 107).count();
    for y in 4..=top + 2 {
        let cell = at(y);
        if cell.kind == 27 {
            let place = [ox + x as i32, y, oz + z as i32];
            count.ore.insert(place, (cell.data & 0xFFFF, y >= top - 1));
        }
    }
}

/// The nodes of the ore `value` in `ore`, those that reach a top and the others.
fn nodes(ore: &BTreeMap<[i32; 3], (u32, bool)>, value: u32) -> [usize; 2] {
    let mut left: BTreeSet<[i32; 3]> = (ore.iter())
        .filter(|(_, (of, _))| *of == value)
        .map(|(&at, _)| at)
        .collect();
    let mut found = [0; 2];
    while let Some(first) = left.pop_first() {
        let (mut open, mut on_top) = (vec![first], false);
        while let Some(at) = open.pop() {
            on_top |= ore[&at].1;
            for step in 0..27 {
                let d = [step % 3 - 1, step / 3 % 3 - 1, step / 9 - 1];
                let next = [at[0] + d[0], at[1] + d[1], at[2] + d[2]];
                if left.remove(&next) {
                    open.push(next);
                }
            }
        }
        found[usize::from(!on_top)] += 1;
    }
    found
}

/// The hexes of `land` nearest the centre, those of two odd coordinates aside (a large
/// dungeon's).
fn hexes(g: &AdventureGround, land: Biome, most: usize) -> Vec<Hex> {
    let near = (2..20).flat_map(|ring| Hex::ORIGIN.ring(ring));
    near.filter(|&hex| !super::dungeons::odd(hex))
        .filter(|&hex| {
            let of = g.recipe().zone_of_hex(g.layout(), hex);
            of.is_some_and(|of| of.ground == land)
        })
        .take(most)
        .collect()
}

fn count(g: &AdventureGround, land: Biome) -> Count {
    let mut count = Count::default();
    for hex in hexes(g, land, HEXES) {
        let [sx, sz] = g.layout().site(hex).map(|v| v.floor() as i32 & !15);
        let origins: Vec<[i32; 2]> = (-5..5)
            .flat_map(|i| (-5..5).map(move |j| [sx + 16 * i, sz + 16 * j]))
            .filter(|&[x, z]| {
                let corners = [(0, 0), (15, 0), (0, 15), (15, 15)];
                (corners.iter()).all(|&(a, b)| g.layout().column_hex(x + a, z + b) == hex)
            })
            .collect();
        let made: Vec<ColumnData> = std::thread::scope(|scope| {
            let made = origins
                .chunks(origins.len().div_ceil(8).max(1))
                .map(|some| {
                    scope.spawn(|| {
                        (some.iter())
                            .map(|&at| g.column(at).unwrap())
                            .collect::<Vec<_>>()
                    })
                });
            let made: Vec<_> = made.collect();
            (made.into_iter())
                .flat_map(|made| made.join().unwrap())
                .collect()
        });
        for (&origin, column) in origins.iter().zip(&made) {
            for at in 0..256 {
                read(&mut count, column, origin, [at & 15, at >> 4]);
            }
        }
        let inside = |[x, _, z]: [i32; 3]| origins.contains(&crate::columns::column_origin(x, z));
        let (low, high) = ([sx - 80, sz - 80], [sx + 80, sz + 80]);
        g.visit_placed(low, high, |placed| {
            count.decorations += usize::from(inside(placed.origin));
        });
        let kits = g.dungeons_of(hex);
        let of = |class| kits.iter().filter(|kit| kit.class == class).count();
        count.lairs.push(of(KitClass::Lair));
        count.pads.push(of(KitClass::Outpost));
    }
    count_points(&mut count, g, land);
    count
}

/// Counts the creatures' points of `land`'s nearest hexes, whole map columns alone.
fn count_points(count: &mut Count, g: &AdventureGround, land: Biome) {
    let (data, recipe) = (Data::builtin(), g.recipe());
    let open = crate::spawner::OpenGround {
        ground: g,
        bounds: &libretrv_store::Aabb::new([-4096, 0, -4096], [4096, 256, 4096]).unwrap(),
    };
    let search = |_| Some(14.0);
    let laying = crate::spawner::Laying {
        starts: &[],
        seed: u64::from(g.world().seed),
        spawn: [0.0, 0.0, 0.0],
        level: LEVEL,
        npc_tags: true,
        quest_elites: recipe.promotes_quest_elites(),
        world_boss: recipe.world_boss_share(),
        invasion: false,
        data,
        search: &search,
    };
    for hex in hexes(g, land, 20) {
        let [sx, sz] = g.layout().site(hex).map(|v| v.floor() as i32 & !15);
        for at in 0..144 {
            let origin = [sx + 16 * (at % 12 - 6), sz + 16 * (at / 12 - 6)];
            let corners = [(0, 0), (15, 0), (0, 15), (15, 15)];
            let whole =
                |&(a, b): &(i32, i32)| g.layout().column_hex(origin[0] + a, origin[1] + b) == hex;
            if !corners.iter().all(whole) {
                continue;
            }
            count.maps += 1;
            for resident in crate::spawner::populate(origin, &open, &laying) {
                let kind = data.mob(resident.kind).name.clone();
                *count.points.entry(kind).or_default() += 1;
            }
        }
    }
}

fn quantile(values: &mut [i32], p: f64) -> f64 {
    values.sort_unstable();
    let at = ((values.len() as f64 - 1.0) * p).round() as usize;
    values.get(at).map_or(0.0, |&v| f64::from(v))
}

/// Our numbers of a land, in [`ROWS`]' order.
fn ours(mut all: Count) -> [f64; 25] {
    let columns = all.columns as f64;
    let per = |n: usize, of: f64| n as f64 * of / columns;
    let grown = |kind: u16, value: Option<u32>| {
        let held =
            (all.grown.iter()).filter(|((k, v), _)| *k == kind && value.is_none_or(|w| w == *v));
        per(held.map(|(_, n)| n).sum(), 10_000.0)
    };
    let points: usize = all.points.values().sum();
    let creature = |name: &str| {
        let of = all.points.get(name).copied().unwrap_or_default();
        of as f64 * 100.0 / points.max(1) as f64
    };
    let mean = |counts: &[usize]| counts.iter().sum::<usize>() as f64 / counts.len().max(1) as f64;
    let [[v_top, v_under], [n_top, n_under], [l_top, l_under]] =
        [27, 26, 31].map(|value| nodes(&all.ore, value).map(|n| per(n, 1_000.0)));
    let tail = [
        per(all.floors.len(), 100.0),
        quantile(&mut all.floors, 0.5),
        quantile(&mut all.ceilings, 0.5),
        per(all.pools, 100.0),
        grown(34, Some(39)),
        grown(8, Some(27)),
        grown(107, None),
        per(all.motes, 10_000.0),
        grown(63, None),
        v_top,
        v_under,
        n_top,
        n_under,
        l_top,
        l_under,
        per(all.decorations, 10_000.0),
        mean(&all.lairs),
        mean(&all.pads),
        points as f64 * 100.0 / all.maps.max(1) as f64,
        creature("stiltstitcher_undertow"),
        creature("crabwarrior"),
        creature("clam_shadow"),
    ];
    let mut row = [0.0; 25];
    row[0] = quantile(&mut all.tops, 0.05);
    row[1] = quantile(&mut all.tops, 0.5);
    row[2] = quantile(&mut all.tops, 0.95);
    row[3..].copy_from_slice(&tail);
    row
}

#[test]
fn topside_ground_as_recorded() {
    let grounds = SEEDS.map(ground);
    let mut table = Vec::new();
    for land in LANDS {
        let mut both = Count::default();
        for g in &grounds {
            let one = count(g, land);
            both.columns += one.columns;
            both.tops.extend(one.tops);
            both.floors.extend(one.floors);
            both.ceilings.extend(one.ceilings);
            both.pools += one.pools;
            both.motes += one.motes;
            for (cell, n) in one.grown {
                *both.grown.entry(cell).or_default() += n;
            }
            // Another world's cells lie far off, so that no node joins one of the first's.
            let far = 100_000 * i32::try_from(both.lairs.len()).unwrap();
            let moved = one
                .ore
                .into_iter()
                .map(|([x, y, z], v)| ([x + far, y, z], v));
            both.ore.extend(moved);
            both.decorations += one.decorations;
            both.lairs.extend(one.lairs);
            both.pads.extend(one.pads);
            both.maps += one.maps;
            for (kind, n) in one.points {
                *both.points.entry(kind).or_default() += n;
            }
        }
        table.push(ours(both));
    }
    println!(
        "{:44} {:>19} {:>19} {:>19}",
        "seen / ours", "Wastelands", "Cerise", "Hollow"
    );
    let mut off = Vec::new();
    for (at, (name, wants)) in ROWS.iter().enumerate() {
        let mut line = format!("{name:44}");
        for ((want, by), ours) in wants.iter().zip(&table) {
            let held = built() || !STANDING.iter().any(|rows| rows.contains(&at));
            let far = held && by.is_some_and(|by| (ours[at] - want).abs() > by);
            line += &format!(
                " {want:8.2} /{:8.2}{}",
                ours[at],
                if far { "!" } else { " " }
            );
            if far {
                off.push(format!("{name}: {want} seen, {:.2} ours", ours[at]));
            }
        }
        println!("{line}");
    }
    assert!(off.is_empty(), "{off:#?}");
}

/// Its lairs, and Uber 12's in four lands, stand as many to a hex and as far from one another as the
/// recorded ones (26 to 28 December 2026: 1,290 hexes and 5,400 lairs of Geode Topside well inside
/// what a player's map holds, some 560 hexes of the four lands). The hexes of two odd coordinates
/// have about half, their large dungeon standing on four of their squares.
#[test]
fn lairs_as_recorded() {
    if !built() {
        eprintln!("TRV_INSTALL or TRV_DUNGEON_ARCHIVE is not set: skipped");
        return;
    }
    let topside = SEEDS.map(ground);
    let uber_12 = |turn: u32| {
        let world = TierWorld {
            turn,
            ..TierWorld::new(ZoneLevel::new(LEVEL).unwrap(), 7_919 * (turn + 1))
        };
        let ground = AdventureGround::new(world, super::tests::template()).unwrap();
        ground.with_dungeons(topside[0].kits().clone())
    };
    let uber_12: Vec<_> = [5, 7, 8, 13].map(uber_12).into();
    let seen = [
        (Biome::VugWeathered, 2.74),
        (Biome::VugCerise, 2.70),
        (Biome::VugHollow, 2.70),
        (Biome::Highlands, 2.36),
        (Biome::Fae, 2.41),
        (Biome::Tundra, 2.67),
        (Biome::Candy, 2.58),
    ];
    let mut far = Vec::new();
    for (grounds, odd) in [(&topside[..], Some(1.34)), (&uber_12[..], None)] {
        // Lairs by land and parity, and each one's record with the ground it is of.
        let mut counts: BTreeMap<(Biome, bool), Vec<f64>> = BTreeMap::new();
        let mut nearest = Vec::new();
        for g in grounds {
            let mut records = Vec::new();
            for hex in (1..=12).flat_map(|ring| Hex::ORIGIN.ring(ring)) {
                let Some(zone) = g.zone_of(hex).map(|zone| &g.recipe().zones[zone]) else {
                    continue;
                };
                let lairs = g.dungeons_of(hex);
                let lairs = lairs
                    .iter()
                    .filter(|kit| matches!(kit.class, KitClass::Lair | KitClass::Recipe));
                let before = records.len();
                records.extend(lairs.map(|kit| kit.record_spot()));
                if zone.role == crate::worlds::ZoneRole::Biome {
                    let held = counts.entry((zone.biome, super::dungeons::odd(hex)));
                    held.or_default().push((records.len() - before) as f64);
                }
            }
            let between =
                |a: &[i32; 3], b: &[i32; 3]| f64::from(a[0] - b[0]).hypot(f64::from(a[2] - b[2]));
            nearest.extend((records.iter().enumerate()).map(|(n, at)| {
                let others = records.iter().enumerate().filter(|&(m, _)| m != n);
                let near = others.map(|(_, other)| between(at, other));
                near.fold(f64::INFINITY, f64::min) as i32
            }));
        }
        let mean = |counts: &[f64]| counts.iter().sum::<f64>() / counts.len().max(1) as f64;
        for (land, want) in seen {
            let Some(held) = counts.get(&(land, false)).filter(|held| held.len() >= 60) else {
                continue;
            };
            let ours = mean(held);
            println!(
                "{land:?}: {want} lairs a hex seen, {ours:.2} ours in {}",
                held.len()
            );
            if (ours - want).abs() > 0.35 {
                far.push(format!("{land:?}: {want} seen, {ours:.2} ours"));
            }
        }
        if let Some(want) = odd {
            let held = counts
                .iter()
                .filter(|((land, odd), _)| *odd && LANDS.contains(land));
            let held: Vec<f64> = held.flat_map(|(_, held)| held.clone()).collect();
            let ours = mean(&held);
            println!(
                "beside a large dungeon: {want} seen, {ours:.2} ours in {}",
                held.len()
            );
            if (ours - want).abs() > 0.2 {
                far.push(format!("beside a large one: {want} seen, {ours:.2} ours"));
            }
        }
        // The nearest other lair at 5, 25, 50 and 75 %; none nearer than the recorded ones.
        let wants = [33.0, 48.0, 63.0, 74.0];
        let ours = [0.05, 0.25, 0.5, 0.75].map(|p| quantile(&mut nearest, p));
        println!("nearest other lair: {wants:?} seen, {ours:?} ours");
        let off = wants
            .iter()
            .zip(ours)
            .any(|(want, ours)| (ours - want).abs() > 14.0);
        if off || quantile(&mut nearest, 0.0) < 20.0 {
            far.push(format!("nearest other lair: {ours:?}"));
        }
    }
    assert!(far.is_empty(), "{far:#?}");
}

/// The starts and the leviathans' vale are flat at 98, and the vale is one hex, three to six
/// from the centre.
#[test]
fn starts_and_vale_lie_flat() {
    let g = ground(SEEDS[0]);
    let of = |hex: Hex| g.recipe().zone_of_hex(g.layout(), hex).map(|of| of.ground);
    let all = || (0..30).flat_map(|ring| Hex::ORIGIN.ring(ring));
    let vale: Vec<Hex> = all()
        .filter(|&hex| of(hex) == Some(Biome::VugWorldBoss))
        .collect();
    assert_eq!(vale.len(), 1, "{vale:?}");
    assert!((3..=6).contains(&vale[0].distance(Hex::ORIGIN)), "{vale:?}");
    let vale_hex = vale[0];
    let starts: Vec<Hex> = all()
        .filter(|&hex| of(hex) == Some(Biome::VugStart))
        .collect();
    assert_eq!(starts.len(), 5);
    for hex in starts.into_iter().chain(vale) {
        let [x, z] = g.layout().site(hex).map(|v| v.floor() as i32);
        assert_eq!(g.natural_at(x + 30, z).height, 98, "{hex:?}");
    }
    // Its arena, with the sign of the world's leviathans, where the kits are read.
    let arena: Vec<_> = (g.dungeons_of(vale_hex).iter())
        .map(|kit| kit.kit.name.clone())
        .collect();
    if built() {
        assert_eq!(
            arena,
            ["geode/dungeon_worldboss/vug_world_boss_dungeon+sign_all"]
        );
        // Its hall under the ground is clear of it (seen: no earth in four, some 1,950 cells of air
        // in each layer from 35 to 71).
        let [x, y, z] = g.dungeons_of(vale_hex)[0].boss_spot().unwrap().0;
        let hall = (x - 12..=x + 12).flat_map(|x| (z - 12..=z + 12).map(move |z| (x, z)));
        let air = |&(x, z): &(i32, i32)| (y + 5..y + 25).all(|y| g.cell(x, y, z).kind != 1);
        assert!(hall.clone().all(|at| air(&at)));
    }
}

/// Every world has its arena, on the vale's own ground: in these its neighbours' hills or large
/// dungeons are so near that it once stood seven blocks up, or not at all.
#[test]
fn every_vale_holds_its_arena() {
    if !built() {
        return;
    }
    for seed in [4, 14, 16, 34, 36, 41, 48, 59] {
        let g = ground(seed * 7_919);
        let of = |hex: Hex| g.recipe().zone_of_hex(g.layout(), hex).map(|of| of.ground);
        let mut hexes = (0..30).flat_map(|ring| Hex::ORIGIN.ring(ring));
        let vale = hexes.find(|&hex| of(hex) == Some(Biome::VugWorldBoss));
        let arena = g.dungeons_of(vale.expect("its vale"));
        let at: Vec<i32> = arena.iter().map(|arena| arena.origin[1]).collect();
        assert_eq!(at, [99], "{seed}");
    }
}

/// Its lairs run its lands' five quests, a sixth in Snowfest, and hold five residents. A large dungeon has its boss, two
/// rooms and residents of its own draw. The vale's leviathan goes by the world's level, and so does its chest.
#[test]
fn dungeons_run_its_quests() {
    use crate::dungeon_runs::KitBook;
    use crate::world_quests::WorldQuests;
    let quests = WorldQuests::builtin();
    let book: &KitBook = (g_file().kits.as_ref()).expect("its kits");
    for land in [Biome::VugCerise, Biome::VugWeathered, Biome::VugHollow] {
        assert_eq!(quests.pools[&land].len(), 6, "{land:?}");
        let row = book.row("any", crate::dungeons::KitClass::Large, land);
        let row = row.expect("a large dungeon's row");
        assert_eq!((row.bosses.len(), row.residents.len()), (2, 4));
    }
    assert_eq!(book.lair_residents, 5);
    let drawn = |level| {
        let all = ["lobster", "manta", "jellyfish"];
        let name = |boss: &&&str| format!("geode_worldboss_{boss}");
        (all.iter()
            .filter(|boss| quests.drawn_at(&name(boss), &[], level)))
        .copied()
        .collect::<Vec<_>>()
    };
    assert_eq!(drawn(11), ["lobster"]);
    assert_eq!(drawn(13), ["jellyfish"]);
    assert_eq!(drawn(15).len(), 3);
    let lobster = quests.kill(true, "npc/worldboss/lobster").expect("its row");
    assert_eq!(
        lobster.chest(11),
        Some("gameplay/chest_quest_worldboss_lobster")
    );
    assert_eq!(
        lobster.chest(14),
        Some("gameplay/chest_quest_worldboss_all")
    );
}

fn g_file() -> &'static crate::worlds::adventure2::Adventure2 {
    (crate::worlds::adventure2::WorldKey::of("topside").expect("its file")).file()
}

/// Uber 12's worlds hold Geode's lands at their turns, on the ground they have in Geode Topside.
#[test]
fn uber_12_takes_its_lands_in_turn() {
    let rotation = &crate::worlds::official::AdventureWorlds::builtin().rotation;
    let mut held = BTreeSet::new();
    for turn in 0..14 {
        let world = TierWorld::new(ZoneLevel::new(15).unwrap(), SEEDS[0]);
        let world = world.made_at(rotation.from + turn * 3 * 3_600);
        let g = AdventureGround::new(world, super::tests::template()).unwrap();
        for land in LANDS {
            let Some(&hex) = hexes(&g, land, 1).first() else {
                continue;
            };
            held.insert(land);
            let [x, z] = g.layout().site(hex).map(|v| v.floor() as i32);
            let tops: Vec<i32> = (-30..30)
                .map(|d| g.natural_at(x + 2 * d, z).height)
                .collect();
            assert!(
                tops.iter().all(|top| (60..180).contains(top)),
                "{turn} {land:?}: {tops:?}"
            );
            assert_eq!(land.row().ground.surface.data, 16, "{land:?}");
        }
    }
    assert_eq!(held.len(), LANDS.len(), "{held:?}");
}
