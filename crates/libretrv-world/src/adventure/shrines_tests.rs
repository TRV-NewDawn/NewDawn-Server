//! A shrine's objects stand where the official server's do, and a mining pit's ore breaks.

use std::path::PathBuf;
use std::sync::Arc;

use libretrv_content::blueprint::{Blueprint, BlueprintEntity, Colour, Voxel};
use libretrv_content::dungeon::{Kit, KitKind, KitPiece, PLUG, piece_cells, piece_shape};

use super::ShrinePads;
use crate::adventure::AdventureGround;
use crate::adventure::tests::template;
use crate::block_kinds::{self, RESOURCE_KIND};
use crate::columns::{HARD_PLAZA_KIND, NO_ITEM_CELL_BIT, PROTECTED_CELL_BIT, is_protected_cell};
use crate::data::KitData;
use crate::dungeons::MemoryPieces;
use crate::geom::BlockPos;
use crate::worlds::TierWorld;

const MINING_SIGN: &str = "placeable/sign/tutorial_mining_interactive";

fn voxel(pos: [i32; 3], block_type: u16, flags: u8) -> Voxel {
    Voxel {
        pos,
        block_type,
        colour: Colour {
            r: 0x39,
            g: 0x37,
            b: 0x2F,
        },
        flags,
    }
}

/// A one-piece pad named `name` of `voxels` and the anchors `(cell, kind, prefab)`, its cells
/// kept in `source`.
fn pad(
    name: &str,
    mut voxels: Vec<Voxel>,
    anchors: &[([i32; 3], u16, &str)],
    source: &mut MemoryPieces,
) -> Arc<Kit> {
    let mut entities = Vec::new();
    for &(pos, kind, prefab) in anchors {
        voxels.push(voxel(pos, kind, 0));
        let mut data = vec![0x08, u8::try_from(prefab.len()).unwrap()];
        data.extend_from_slice(prefab.as_bytes());
        data.push(0x1e);
        entities.push(BlueprintEntity { pos, data });
    }
    let blueprint = Blueprint::from_voxels(voxels, entities);
    let path = PathBuf::from(format!("{name}.blueprint"));
    let shape = piece_shape(name, &path, &blueprint).unwrap();
    source.insert(path, piece_cells(&blueprint));
    Arc::new(Kit {
        name: name.into(),
        kind: KitKind::Lair,
        pieces: vec![KitPiece {
            shape: Arc::new(shape),
            quantity: 1,
            weight: 1.0,
        }],
        bounds: None,
        skipped: Vec::new(),
        folder: String::new(),
        captured: true,
    })
}

/// The tutorial's start village as the archive lays it out. It is grass on two layers of dirt,
/// with its plug in the dirt facing 2 and its stations on the grass. The Qubesly's kind-76 anchor
/// is in the dirt under it. And a mining rock (shapestone around Shapestone ore, its sign on top,
/// its plug in it) for every point of interest of the peaceful tutorial zone.
fn tutorial_pads() -> ShrinePads {
    let mut source = MemoryPieces::new();
    let qubesly = [0, 12, 0];
    let plug = [0, 12, -23];
    let mut ground = Vec::new();
    for x in -8..=8 {
        for z in -30..=8 {
            ground.push(voxel([x, 13, z], 2, 0));
            for y in 11..=12 {
                if [x, y, z] != qubesly && [x, y, z] != plug {
                    ground.push(voxel([x, y, z], 1, 0));
                }
            }
        }
    }
    ground.push(voxel(plug, PLUG, 2 << 3));
    let village = pad(
        "e_g_start_adventure_tutorial",
        ground,
        &[
            ([4, 14, 6], 5, "placeable/crafting/home_novice_interactive"),
            (
                [-4, 14, -10],
                5,
                "placeable/sign/static/tutorial_sunstatue_interactive",
            ),
            (
                [6, 15, -4],
                5,
                "placeable/sign/static/howto_adv_world_interactive",
            ),
            (
                qubesly,
                76,
                "npc/tutorial/startingzone_qubesly_scriptable_01",
            ),
            ([-2, 14, 4], 76, "npc/tutorial/rooster_immobile_01"),
        ],
        &mut source,
    );
    let mut rock = Vec::new();
    for x in -2..=2 {
        for z in -2..=2 {
            for y in 0..=3 {
                let ore = (x + z + y) % 3 == 0;
                if [x, y, z] != [0, 2, 0] {
                    rock.push(voxel([x, y, z], if ore { RESOURCE_KIND } else { 21 }, 0));
                }
            }
        }
    }
    rock.push(voxel([0, 2, 0], PLUG, 0));
    let rock = pad(
        "mining_pit_rock",
        rock,
        &[([-1, 4, 0], 5, MINING_SIGN)],
        &mut source,
    );
    let data = KitData::builtin().spawn_shrines.clone();
    let mut kits = vec![("tutorial/e_g_start_adventure_tutorial".to_owned(), village)];
    for target in data.target_pads("peaceful_tutorial_sebastian") {
        kits.push((target.pad.clone(), Arc::clone(&rock)));
    }
    ShrinePads::new(kits, Arc::new(source), data)
}

fn tutorial_ground() -> AdventureGround {
    let g = AdventureGround::new(TierWorld::tutorial(7), template()).unwrap();
    g.with_shrines(&tutorial_pads())
}

/// Uber 12 starts at sea: each of its nine starting hexes has its pad afloat, the plug a block over
/// the water, as in the recorded world (seed 4248257127: the armorforge, bench and signs in the
/// same places). Its land is what a column holds, read alone or whole.
#[test]
fn uber_12_pads_float() {
    let mut source = MemoryPieces::default();
    let deck = (-20..=20).flat_map(|x| (-20..=20).map(move |z| voxel([x, 8, z], 3, 0)));
    let deck = deck.chain([voxel([0, 0, 0], PLUG, 0)]).collect();
    let deck = pad("maxuber", deck, &[], &mut source);
    let data = KitData::builtin().spawn_shrines.clone();
    let name = data.pad_of("maxuber").to_owned();
    assert_eq!(name, "shrine/maxuber/spawn_pad_01_startingzone");
    let pads = ShrinePads::new(vec![(name.clone(), deck)], Arc::new(source), data);
    for seed in [4_248_257_127, 7, 99] {
        let world = TierWorld::new(crate::worlds::ZoneLevel::MAX, seed);
        let g = AdventureGround::new(world, template()).unwrap();
        let g = g.with_shrines(&pads);
        assert_eq!(g.shrines().len(), 9, "{seed}");
        let sea = g.sea_level();
        for shrine in g.shrines() {
            assert_eq!(shrine.pad, name);
            let [x, y, z] = shrine.dungeon.origin;
            assert_eq!(y, sea + 1, "{:?}", shrine.hex);
            // Water under the deck and round it.
            let column = g.column(crate::columns::column_origin(x, z)).unwrap();
            let [lx, lz] = [x, z].map(|v| v.rem_euclid(16) as usize);
            let kind = |y: i32| column.cell(lx, y as usize, lz).map(|cell| cell.kind);
            assert_eq!(kind(y + 8), Some(51), "{seed}: {:?}", shrine.hex);
            // The arrival's stands on its column, an islet's or not.
            let dry = g.solid(x, sea, z);
            assert!(
                !dry || shrine.hex == g.spawn_hex,
                "{seed}: {:?}",
                shrine.hex
            );
        }
        let [x, z] = g.spawn_column();
        assert_eq!(g.plateau(), sea);
        for (x, z) in [(x, z), (x + 90, z), (x - 230, z + 170)] {
            let origin = crate::columns::column_origin(x, z);
            let column = g.column(origin).unwrap();
            for (lx, lz) in (0..16).flat_map(|lx| (0..16).map(move |lz| (lx, lz))) {
                let (x, z) = (origin[0] + lx, origin[1] + lz);
                for y in 1..140 {
                    let held = column.cell(lx as usize, y as usize, lz as usize);
                    let held = held.unwrap_or(crate::columns::AIR_CELL);
                    assert_eq!(g.cell(x, y, z), held, "({x}, {y}, {z})");
                }
            }
        }
    }
}

/// The gem worlds' start ships float too: their sea runs under them down to its bed, no ground
/// drawn up to the hull.
#[test]
fn gem_world_ships_float() {
    for (key, word, kind) in [
        ("drowned", "flood_start", 19),
        ("igneous", "lava_start", 67),
    ] {
        let mut source = MemoryPieces::default();
        let deck = (-20..=20).flat_map(|x| (-20..=20).map(move |z| voxel([x, 8, z], 3, 0)));
        let deck = deck.chain([voxel([0, 0, 0], PLUG, 0)]).collect();
        let deck = pad(word, deck, &[], &mut source);
        let data = KitData::builtin().spawn_shrines.clone();
        let name = data.pad_of(word).to_owned();
        let pads = ShrinePads::new(vec![(name, deck)], Arc::new(source), data);
        let level = crate::worlds::ZoneLevel::new(12).unwrap();
        let world = TierWorld::adventure2(crate::worlds::WorldKey::of(key).unwrap(), level, 7);
        let g = AdventureGround::new(world, template()).unwrap();
        let g = g.with_shrines(&pads);
        let sea = g.sea_level();
        let [x, y, z] = g.shrines()[0].dungeon.origin;
        assert_eq!((y, g.plateau()), (sea + 1, sea), "{key}");
        for (x, z) in [(x, z), (x + 9, z - 4), (x - 18, z + 18)] {
            let bed = (0..sea).rev().find(|&y| g.solid(x, y, z)).unwrap();
            assert!(bed < sea - 3, "{key} {x} {z}: a bed at {bed}");
            for y in bed + 1..=sea {
                assert_eq!(g.cell(x, y, z).kind, kind, "{key} {x} {y} {z}");
            }
        }
    }
}

/// The mining pits the ground stands.
fn pits(g: &AdventureGround) -> impl Iterator<Item = &super::Shrine> {
    (g.shrines().iter()).filter(|shrine| shrine.pad.starts_with("tutorial/mining_pit/"))
}

/// The tutorial village's bench and signs stand on its grass, in their anchors' cells. The how-to
/// sign is anchored a cell over it, as the official one hangs. The Qubesly, born over its anchor
/// in the dirt, stands on the grass. The rooster, over its anchor left out, drops onto it. Each
/// mining sign stands on its rock (the new-account capture's spawns over its columns).
#[test]
fn shrine_parts_stand_on_blocks() {
    let g = tutorial_ground();
    let ([sx, sz], floor) = (g.spawn_column(), g.plateau());
    // The village unturned, its plug on the spawn's column a cell over the plateau.
    let world = |[x, y, z]: [i32; 3]| BlockPos::new(sx + x, floor + 1 + y - 12, sz + z + 23);
    let at = |path: &str| {
        let object = (g.shrine_objects().iter()).find(|object| object.path == path);
        object.unwrap().cell
    };
    let grass = [
        ("placeable/crafting/home_novice_interactive", [4, 14, 6]),
        (
            "placeable/sign/static/tutorial_sunstatue_interactive",
            [-4, 14, -10],
        ),
        (
            "npc/tutorial/startingzone_qubesly_scriptable_01",
            [0, 14, 0],
        ),
        ("npc/tutorial/rooster_immobile_01", [-2, 14, 4]),
    ];
    for (path, cell) in grass {
        let BlockPos { x, y, z } = at(path);
        assert_eq!(BlockPos::new(x, y, z), world(cell), "{path}");
        assert_eq!(g.cell(x, y - 1, z).kind, 2, "{path} on the grass");
        assert!(!g.solid(x, y, z), "{path}");
    }
    let howto = "placeable/sign/static/howto_adv_world_interactive";
    assert_eq!(at(howto), world([6, 15, -4]));

    let mut signs = 0;
    for pit in pits(&g) {
        let ([x0, z0], [x1, z1]) = pit.dungeon.extent();
        let inside = |o: &&crate::objects::ObjectSpec| {
            (x0..=x1).contains(&o.cell.x) && (z0..=z1).contains(&o.cell.z)
        };
        let sign = (g.shrine_objects().iter().filter(inside)).find(|o| o.path == MINING_SIGN);
        let BlockPos { x, y, z } = sign.unwrap().cell;
        assert_eq!(y, pit.dungeon.origin[1] + 2, "its anchor's cell");
        assert!(g.solid(x, y - 1, z) && !g.solid(x, y, z), "on its rock");
        signs += 1;
    }
    assert!(signs >= 3, "{signs} mining pits");
}

/// A mining pit's Shapestone ore breaks under the block tool and gives its ore, while the
/// shapestone around it stays whole, as the official pits' do (their ore with neither
/// mark, their rock with both).
#[test]
fn pit_ore_breaks_rock_stays() {
    let g = tutorial_ground();
    let (mut ore, mut rock) = (0, 0);
    for pit in pits(&g) {
        let ([x0, z0], [x1, z1]) = pit.dungeon.extent();
        let floor = pit.dungeon.floor();
        for (x, z) in (x0..=x1).flat_map(|x| (z0..=z1).map(move |z| (x, z))) {
            for y in floor - 2..=floor + 4 {
                let cell = g.cell(x, y, z);
                if cell.kind == RESOURCE_KIND {
                    let variant = block_kinds::variant(cell.data);
                    assert!(block_kinds::hardness(cell.kind, variant) <= 300);
                    assert!(!is_protected_cell(cell));
                    assert_eq!(cell.data & NO_ITEM_CELL_BIT, 0, "gives its ore");
                    ore += 1;
                } else if cell.kind == HARD_PLAZA_KIND {
                    assert!(is_protected_cell(cell));
                    let marks = NO_ITEM_CELL_BIT | PROTECTED_CELL_BIT;
                    assert_eq!(cell.data & marks, marks);
                    rock += 1;
                }
            }
        }
    }
    assert!(ore >= 3 && rock > ore, "{ore} ore, {rock} rock");
}
