//! Prints the Igneous Islands' parity report: a recorded visit's world (level 15) as trvd makes it
//! beside what four visits' maps hold. A report, not a check, as the Skylands'
//! ([`super::sky_parity`], which says how to run it):
//!
//! ```text
//! TRV_INSTALL=... TRV_DUNGEONS=... TRV_DUNGEON_ARCHIVE=... \
//! nice -n 39 cargo test -p libretrv-world --lib igneous_parity -- --nocapture
//! ```

use std::collections::BTreeMap;

use super::AdventureGround;
use super::ore::Place;
use super::pools::LandPools;
use super::sky_parity::{Report, built, columns, hexes, of_ground, on_threads, quantile, share};
use crate::data::Data;
use crate::dungeon_runs::KitPlan;
use crate::dungeons::KitClass;
use crate::worlds::adventure2::IGNEOUS;
use crate::worlds::{Biome, ZoneRole};
use crate::zones::Hex;

/// A visit's seed (world f4), the one of 33,000 map columns, and level.
const SEED: u32 = 2_786_856_479;
const LEVEL: u8 = 15;

/// Sand, stone and grass, the land's caps.
const CAPS: [(u16, u32); 3] = [(20, 2), (3, 4), (2, 5)];

/// The lava's top.
const SEA: i32 = 60;

/// How many of each decoration stand on each cap, any other's last.
type Decor = BTreeMap<String, [usize; 4]>;

/// What a hex's ground shows on every fifth block column each way, its kits' and lots' aside.
#[derive(Default)]
struct Ground {
    tops: Vec<i32>,
    /// Dry tops by cap: tops, grass and bushes, dragon skulls.
    caps: [[usize; 3]; 3],
    /// Tops at 67 and at 79, and those under each line's cap.
    lines: [[usize; 2]; 2],
    /// Tops of 86 and more, and those over a cave.
    high: [usize; 2],
    floors: Vec<i32>,
    roofs: Vec<i32>,
}

impl Ground {
    fn of(g: &AdventureGround, hex: Hex) -> Self {
        let mut seen = Self::default();
        for (x, z) in columns(g, hex, 200, 5) {
            if g.lot_of(x, z).is_some() || !g.dungeons_covering(x, z, 0).is_empty() {
                continue;
            }
            let top = g.natural_at(x, z).height;
            seen.tops.push(top);
            if top < SEA {
                continue;
            }
            let (cell, over) = (g.cell(x, top, z), g.cell(x, top + 1, z));
            let Some(cap) = CAPS.iter().position(|&cap| cap == (cell.kind, cell.data)) else {
                continue;
            };
            let [tops, plants, skulls] = &mut seen.caps[cap];
            *tops += 1;
            *plants += usize::from(over.kind == 34);
            *skulls += usize::from(over.kind == 63);
            for (line, (at, under)) in [(67, 0), (79, 1)].into_iter().enumerate() {
                if top == at {
                    seen.lines[line][0] += 1;
                    seen.lines[line][1] += usize::from(cap <= under);
                }
            }
            if top >= 86 {
                seen.high[0] += 1;
                let air: Vec<i32> = (62..86).filter(|&y| g.cell(x, y, z).kind == 0).collect();
                if let (Some(low), Some(high)) = (air.first(), air.last()) {
                    seen.high[1] += 1;
                    seen.floors.push(low - 1);
                    seen.roofs.push(high + 1);
                }
            }
        }
        seen
    }

    fn add(&mut self, other: Self) {
        self.tops.extend(other.tops);
        self.floors.extend(other.floors);
        self.roofs.extend(other.roofs);
        let pairs = (self.caps.iter_mut().flatten()).zip(other.caps.into_iter().flatten());
        pairs.for_each(|(own, more)| *own += more);
        let pairs = (self.lines.iter_mut().flatten()).zip(other.lines.into_iter().flatten());
        pairs.for_each(|(own, more)| *own += more);
        (self.high.iter_mut().zip(other.high)).for_each(|(own, more)| *own += more);
    }
}

#[test]
fn igneous_parity_report_prints_all_rows() {
    let Some(g) = built(IGNEOUS, LEVEL, SEED) else {
        return;
    };
    let data = Data::builtin();
    let catalog = super::sky_parity::blocks().expect("the install's blocks");
    let g = &g.with_pools(LandPools::of(data, &catalog));
    let all = hexes(g);
    let land = of_ground(&all, Biome::LavaFlows);
    let mut report = Report::default();

    // The ground, over the 96 innermost hexes of the Lava Flows.
    let near: Vec<Hex> = land.iter().copied().take(96).collect();
    let mut ground = Ground::default();
    let parts: Vec<&[Hex]> = near.chunks(12).collect();
    for part in on_threads(&parts, |hexes| {
        let mut sum = Ground::default();
        hexes.iter().for_each(|&hex| sum.add(Ground::of(g, hex)));
        sum
    }) {
        ground.add(part);
    }
    let dry = ground.tops.iter().filter(|&&top| top >= SEA).count();
    let columns_read = ground.tops.len();
    report.near(
        "ground",
        "land share",
        (0.397, 0.08),
        share(dry, columns_read),
    );
    for (name, p, want, by) in [
        ("top q50 (the lava's floor)", 0.5, 56.0, 1.0),
        ("top q75", 0.75, 62.0, 3.0),
        ("top q90", 0.9, 83.0, 5.0),
        ("top q95", 0.95, 91.0, 4.0),
        ("top q99", 0.99, 100.0, 5.0),
    ] {
        report.near("ground", name, (want, by), quantile(&mut ground.tops, p));
    }
    let [sand, grass] = ground.lines.map(|[tops, under]| share(under, tops));
    report.near("blocks", "sand on the tops at 67", (0.533, 0.1), sand);
    report.near(
        "blocks",
        "sand and stone on the tops at 79",
        (0.476, 0.1),
        grass,
    );
    let tops: usize = ground.caps.iter().map(|cap| cap[0]).sum();
    for (at, (name, want, plants)) in [
        ("sand", 0.486, 42.6),
        ("stone", 0.199, 218.6),
        ("grass", 0.316, 211.3),
    ]
    .into_iter()
    .enumerate()
    {
        let [own, grown, _] = ground.caps[at];
        report.near(
            "blocks",
            &format!("{name} of the dry tops"),
            (want, 0.08),
            share(own, tops),
        );
        let name = format!("grass and bushes per 10k {name} tops");
        report.near(
            "plants",
            &name,
            (plants, plants * 0.15),
            share(grown, own) * 10_000.0,
        );
    }
    let skulls: usize = ground.caps.iter().map(|cap| cap[2]).sum();
    report.near(
        "plants",
        "harvest per 10k dry tops",
        (4.4, 1.5),
        share(skulls, tops) * 10_000.0,
    );
    let [high, caved] = ground.high;
    report.near(
        "caves",
        "tops of 86 and more over one",
        (0.433, 0.03),
        share(caved, high),
    );
    let (floor, roof) = (
        quantile(&mut ground.floors, 0.5),
        quantile(&mut ground.roofs, 0.5),
    );
    report.near("caves", "floor's median y", (71.0, 1.0), floor);
    report.near("caves", "roof's median y", (78.0, 1.0), roof);

    // What stands on it: decorations, ore and pools, by those hexes' boxes.
    let boxed = |hex: Hex| {
        let [x, z] = g.layout().site(hex).map(|v| v.floor() as i32);
        ([x - 200, z - 200], [x + 200, z + 200])
    };
    let counted = on_threads(&parts, |hexes| {
        let (mut decor, mut ore, mut pools) = (Decor::new(), [[0; 2]; 2], 0);
        for &hex in *hexes {
            let (low, high) = boxed(hex);
            let own = |x: i32, z: i32| g.layout().column_hex(x, z) == hex;
            for placed in g.decorations_in(low, high) {
                let [x, _, z] = placed.origin;
                if own(x, z) {
                    let cap = g.surface(x, z);
                    let cap = CAPS.iter().position(|&at| at == (cap.kind, cap.data));
                    let held = decor.entry(placed.name).or_default();
                    held[cap.unwrap_or(CAPS.len())] += 1;
                }
            }
            for node in g.ore_nodes_near(low, high) {
                let [x, _, z] = node.seed;
                if own(x, z) {
                    let under = usize::from(node.place == Place::Floor);
                    ore[usize::from(node.value == 3)][under] += 1;
                }
            }
            pools += (g.pools_in(low, high).iter())
                .filter(|pool| own(pool.at[0], pool.at[2]))
                .count();
        }
        (decor, ore, pools)
    });
    let (mut decor, mut ore, mut pools) = (Decor::new(), [[0; 2]; 2], 0);
    for (names, nodes, laid) in counted {
        for (name, caps) in names {
            let held = decor.entry(name).or_default();
            (held.iter_mut().zip(caps)).for_each(|(own, more)| *own += more);
        }
        for (own, more) in ore.iter_mut().flatten().zip(nodes.into_iter().flatten()) {
            *own += more;
        }
        pools += laid;
    }
    // Every fifth column each way was read.
    let (dry, wet) = (dry * 25, (columns_read - dry) * 25);
    let objects: usize = decor.values().flatten().sum();
    report.near(
        "decor",
        "rocks per 10k land columns",
        (8.2, 1.6),
        share(objects, dry) * 10_000.0,
    );
    // Each one's share, and those on sand and on stone.
    for (name, seen, sand, stone) in [
        ("e_dragon_pillar_01", 0.258, 0.61, 0.20),
        ("e_dragon_spike_02", 0.247, 0.16, 0.43),
        ("e_dragon_spike_01", 0.184, 0.15, 0.38),
        ("e_dragon_pillar_02", 0.169, 0.56, 0.22),
        ("e_dragon_pillar_03", 0.038, 0.02, 0.11),
    ] {
        let caps = decor.get(name).copied().unwrap_or_default();
        let own: usize = caps.iter().sum();
        let rows = [
            ("of them", seen, 0.05, share(own, objects)),
            ("on sand", sand, 0.1, share(caps[0], own)),
            ("on stone", stone, 0.1, share(caps[1], own)),
        ];
        for (what, want, by, ours) in rows {
            report.near("decor", &format!("{name} {what}"), (want, by), ours);
        }
    }
    let rates = [
        ("common ore, on top", 0, 0, 0.20),
        ("common ore, under", 0, 1, 0.37),
        ("fire ore, on top", 1, 0, 0.19),
        ("fire ore, under", 1, 1, 0.54),
    ];
    for (name, kind, under, want) in rates {
        let name = format!("{name}, nodes per 1k land columns");
        report.near(
            "ore",
            &name,
            (want, want * 0.35),
            share(ore[kind][under], dry) * 1_000.0,
        );
    }
    report.near(
        "pools",
        "per 10k lava columns",
        (1.55, 0.3),
        share(pools, wet) * 10_000.0,
    );

    // The dungeons of every hex of the Lava Flows within the rings.
    let odd = |hex: &Hex| hex.q.rem_euclid(2) == 1 && hex.r.rem_euclid(2) == 1;
    let (mut larges, mut kits) = ((0, 0), BTreeMap::<String, usize>::new());
    let (mut lairs, mut outposts, mut most, mut elsewhere) = (0, 0, 0, 0);
    let (mut crewed, mut crews) = (0, 0);
    let (mut dry_hexes, mut wet_hexes) = ((0, 0), (0, 0));
    for hex in &land {
        let found = g.dungeons_of(*hex);
        let of = |class: KitClass| found.iter().filter(move |d| d.class == class);
        let own = of(KitClass::Large).count();
        if odd(hex) {
            larges = (larges.0 + usize::from(own == 1), larges.1 + 1);
        } else {
            elsewhere += own;
        }
        let here = of(KitClass::Lair).count();
        (lairs, most) = (lairs + here, most.max(here));
        outposts += of(KitClass::Outpost).count();
        let read = columns(g, *hex, 200, 16);
        let dry = read
            .iter()
            .filter(|&&(x, z)| g.natural_at(x, z).height >= SEA)
            .count();
        let share = share(dry, read.len());
        for (held, sum) in [
            (share < 0.25, &mut wet_hexes),
            (share >= 0.7, &mut dry_hexes),
        ] {
            if held {
                *sum = (sum.0 + here, sum.1 + 1);
            }
        }
        for dungeon in of(KitClass::Large).chain(of(KitClass::Lair)) {
            *kits.entry(dungeon.kit.name.clone()).or_default() += 1;
            crews += 1;
            let plan = KitPlan::of_ground(g, dungeon, Biome::LavaFlows);
            crewed +=
                usize::from(plan.is_some_and(|plan| {
                    plan.boss.as_ref().is_some_and(|boss| boss.quest.is_some())
                }));
        }
    }
    let hexes = land.len();
    report.rule(
        "dungeons",
        "odd-odd hexes with one Large",
        "all (27 of 27 seen)",
        larges,
    );
    report.near(
        "dungeons",
        "Larges in other hexes",
        (0.0, 0.0),
        elsewhere as f64,
    );
    report.near("dungeons", "lairs a hex", (2.51, 0.5), share(lairs, hexes));
    report.near(
        "dungeons",
        "lairs a hex under a quarter land",
        (0.57, 0.5),
        share(wet_hexes.0, wet_hexes.1),
    );
    report.near(
        "dungeons",
        "lairs a hex over seven tenths land",
        (5.0, 1.2),
        share(dry_hexes.0, dry_hexes.1),
    );
    report.near(
        "dungeons",
        "the most lairs in a hex",
        (8.0, 3.0),
        most as f64,
    );
    report.near(
        "dungeons",
        "outposts a hex",
        (0.40, 0.12),
        share(outposts, hexes),
    );
    report.rule(
        "dungeons",
        "Larges and lairs whose controller runs a quest",
        "all",
        (crewed, crews),
    );
    let lair_kits = kits.keys().filter(|name| name.starts_with("lair/")).count();
    report.rule("dungeons", "lair kits standing", "15", (lair_kits, 15));
    report.rule(
        "dungeons",
        "Large kits standing",
        "8",
        (kits.len() - lair_kits, 8),
    );

    // The creatures' points and their mix, of the innermost hexes.
    let mobs = super::sky_parity::points(g, LEVEL, SEED, &near[..24]);
    let total: usize = mobs.values().sum();
    let near_land = |hexes: &[Hex]| -> usize {
        (hexes.iter().flat_map(|&hex| columns(g, hex, 200, 5)))
            .filter(|&(x, z)| g.natural_at(x, z).height >= SEA)
            .count()
            * 25
    };
    let name = "points per 256 land columns";
    report.near(
        "creatures",
        name,
        (2.45, 0.5),
        share(total * 256, near_land(&near[..24])),
    );
    for (name, seen) in [
        ("firebug", 0.278),
        ("crab_lava", 0.233),
        ("lava_skeleton", 0.152),
        ("bee_stingdrake", 0.131),
        ("iguana_mana_fire", 0.097),
        ("bat_dragonwhelp", 0.081),
    ] {
        let own = mobs.get(name).copied().unwrap_or(0);
        report.near(
            "creatures",
            &format!("{name} of them"),
            (seen, 0.05),
            share(own, total),
        );
    }
    let start = (g.recipe().zones.iter()).position(|zone| zone.role == ZoneRole::Start);
    let pads = (g.shrines().iter())
        .filter(|shrine| {
            let [x, y, z] = shrine.record_spot();
            shrine.pad == "shrine/floodlava/spawn_pad_ship_start" && [x, y, z] == [-1216, 81, 62]
        })
        .count();
    report.rule(
        "start",
        "the start's ship, its record at (-1216, 81, 62)",
        "4 of 4 visits",
        (pads, usize::from(start.is_some())),
    );

    report.print(&format!("The Igneous Islands, seed {SEED}, level {LEVEL}"));
    let unmeasured = report.unmeasured();
    assert!(unmeasured.is_empty(), "measured nothing: {unmeasured:?}");
}
