use std::path::Path;

use libretrv_content::blueprint::BoundingBox;
use libretrv_content::dungeon::{KitPiece, PieceCell};

use super::*;

fn joint(number: u8, turns: u8, pos: [i32; 3]) -> Joint {
    Joint { number, turns, pos }
}

/// A piece: a row of solid cells from x 1 to `length` (from `-length` to -1 for a negative one),
/// its plug, its sockets and tags.
fn piece(
    name: &str,
    plug: Joint,
    length: i32,
    sockets: Vec<Joint>,
    tags: Vec<Joint>,
    source: &mut MemoryPieces,
) -> Arc<PieceShape> {
    let xs = if length >= 0 { 1..=length } else { length..=-1 };
    let cells: Vec<PieceCell> = xs
        .map(|x| PieceCell {
            pos: [x, 0, 0],
            kind: 21,
            data: 0x10_2030,
        })
        .collect();
    let path = Path::new(name).to_owned();
    let mut max = [length.max(1), 0, 0];
    let mut min = [length.min(0), 0, 0];
    for j in sockets.iter().chain(&tags) {
        for axis in 0..3 {
            max[axis] = max[axis].max(j.pos[axis]);
            min[axis] = min[axis].min(j.pos[axis]);
        }
    }
    let shape = PieceShape {
        name: name.to_owned(),
        path: path.clone(),
        plug,
        sockets,
        tags,
        bounds: BoundingBox { min, max },
        collisions: Vec::new(),
        cells: cells.len(),
    };
    source.insert(
        path,
        PieceCells {
            cells,
            ..PieceCells::default()
        },
    );
    Arc::new(shape)
}

fn kit(kind: KitKind, pieces: Vec<(Arc<PieceShape>, u32, f32)>) -> Kit {
    Kit {
        name: "test".into(),
        kind,
        pieces: pieces
            .into_iter()
            .map(|(shape, quantity, weight)| KitPiece {
                shape,
                quantity,
                weight,
            })
            .collect(),
        bounds: None,
        skipped: Vec::new(),
        folder: String::new(),
        captured: false,
    }
}

#[test]
fn quarter_turn_matches_client() {
    assert_eq!(turn([1, 2, 3], 0), [1, 2, 3]);
    assert_eq!(turn([1, 2, 3], 1), [3, 2, -1]);
    assert_eq!(turn([1, 2, 3], 2), [-1, 2, -3]);
    assert_eq!(turn([1, 2, 3], 3), [-3, 2, 1]);
    for turns in 0..4 {
        assert_eq!(turn(turn([5, -1, 7], turns), inverse(turns)), [5, -1, 7]);
        assert_eq!((turns + inverse(turns)) & 3, 0);
    }
}

/// A piece's objects face as the official server's. An anchor's turns are quarters of +90 degrees from
/// a yaw of 180 degrees, turned with the piece. In the spawn shrines, the wall sign, unturned on its
/// anchor, faced 0 degrees on a pad turned 180 degrees. On a pad turned a quarter, turn-1 and turn-3 stations
/// faced 180 degrees and 0 degrees. An object's rotation counts quarters of -90 degrees.
#[test]
fn objects_turn_with_piece() {
    use libretrv_content::dungeon::PieceObject;
    let mut source = MemoryPieces::new();
    let shape = piece("pad", joint(0, 0, [0; 3]), 1, vec![], vec![], &mut source);
    let objects = (0..4u8)
        .map(|turns| PieceObject {
            pos: [i32::from(turns), 1, 0],
            prefab: format!("o{turns}"),
            turns,
            tilt: 0,
        })
        .collect();
    let cells = PieceCells {
        objects,
        ..PieceCells::default()
    };
    source.insert(shape.path.clone(), cells);
    let kit = Arc::new(kit(KitKind::Lair, vec![(shape, 1, 1.0)]));
    let facing = |turns| {
        let placed = vec![Placed {
            piece: 0,
            turns,
            offset: [0; 3],
        }];
        let layout = Layout { placed, queries: 0 };
        let dungeon = PlacedDungeon::new(Arc::clone(&kit), layout, [0; 3]);
        let objects = dungeon.objects(&source).unwrap();
        objects.iter().map(|o| o.rotation).collect::<Vec<_>>()
    };
    // Unturned: 180 degrees, 270 degrees, 0 degrees and 90 degrees. Turned 180 degrees: 0 degrees, 90 degrees, 180 degrees and 270 degrees. Turned (x, z) to
    // (-z, x): 90 degrees, 180 degrees, 270 degrees and 0 degrees.
    assert_eq!(facing(0), [2, 1, 0, 3]);
    assert_eq!(facing(2), [0, 3, 2, 1]);
    assert_eq!(facing(3), [3, 2, 1, 0]);
}

#[test]
fn child_plug_meets_socket() {
    let mut source = MemoryPieces::new();
    let root = piece(
        "root",
        joint(0, 0, [0, 0, 0]),
        4,
        vec![joint(1, 1, [5, 0, 0])],
        vec![joint(4, 0, [2, 1, 0])],
        &mut source,
    );
    let hall = piece(
        "hall",
        joint(1, 1, [0, 0, 0]),
        3,
        vec![],
        vec![joint(1, 0, [3, 1, 0])],
        &mut source,
    );
    let kit = kit(KitKind::Dungeon, vec![(root, 1, 1.0), (hall, 1, 1.0)]);
    for seed in 0..16 {
        let layout = assemble(&kit, seed).unwrap();
        assert_eq!(layout.placed.len(), 2);
        let (r, h) = (layout.placed[0], layout.placed[1]);
        assert_eq!(r.at([0, 0, 0]), [0, 0, 0], "the root's plug at the origin");
        let socket = r.at([5, 0, 0]);
        assert_eq!(
            h.at([0, 0, 0]),
            socket,
            "the hall's plug on the root's socket"
        );
        assert_eq!(h.turns, (1 + r.turns + inverse(1)) & 3);
        assert_eq!(h.turns, r.turns);
        // The hall's cells run on from the socket the way the socket faces.
        let tags = layout.tags(&kit);
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[0], (4, r.at([2, 1, 0])));
    }
}

#[test]
fn carve_spares_indestructible_blocks() {
    // The root: a row of blocks at x 1 to 4, the last indestructible (26), and a carve over its
    // middle. A cave plugs in on top and carves down into the row (as a spire lair's boss room
    // cuts its spire). It has a block on the root's carve.
    let mut source = MemoryPieces::new();
    let root = piece(
        "root",
        joint(0, 0, [0, 0, 0]),
        4,
        vec![joint(1, 0, [2, 1, 0])],
        vec![],
        &mut source,
    );
    let cave = piece(
        "cave",
        joint(1, 0, [0, 0, 0]),
        0,
        vec![],
        vec![],
        &mut source,
    );
    let block = |pos: [i32; 3]| PieceCell {
        pos,
        kind: if pos[0] == 4 { 26 } else { 21 },
        data: 0x10_2030,
    };
    source.insert(
        root.path.clone(),
        PieceCells {
            cells: (1..=4).map(|x| block([x, 0, 0])).collect(),
            carves: vec![[2, 1, 1]],
            ..PieceCells::default()
        },
    );
    source.insert(
        cave.path.clone(),
        PieceCells {
            cells: vec![block([0, 0, 1])],
            carves: vec![[-1, -1, 0], [0, -1, 0], [2, -1, 0]],
            ..PieceCells::default()
        },
    );
    let kit = Arc::new(kit(KitKind::Dungeon, vec![(root, 1, 1.0), (cave, 1, 1.0)]));
    for seed in 0..8 {
        let layout = assemble(&kit, seed).unwrap();
        let r = layout.placed[0];
        let dungeon = PlacedDungeon::new(kit.clone(), layout, [100, 60, 100]);
        let cells = dungeon.cells(&source, false).unwrap();
        let kind = |pos| {
            let [x, y, z] = dungeon.world(r.at(pos));
            cells.at(x, y, z).map(|cell| cell.map(|cell| cell.kind))
        };
        assert_eq!(kind([1, 0, 0]), Some(None), "the cave's carve cuts the row");
        assert_eq!(kind([2, 0, 0]), Some(None), "the cave's carve cuts the row");
        assert_eq!(kind([3, 0, 0]), Some(Some(HARD_PLAZA_KIND)), "uncut");
        assert_eq!(
            kind([4, 0, 0]),
            Some(Some(26)),
            "an indestructible block stands"
        );
        assert_eq!(
            kind([2, 1, 1]),
            Some(Some(HARD_PLAZA_KIND)),
            "the cave's block fills the root's carve"
        );
    }
}

#[test]
fn used_up_pieces_return() {
    let mut source = MemoryPieces::new();
    let root = piece(
        "root",
        joint(0, 0, [0, 0, 0]),
        1,
        vec![
            joint(1, 0, [0, 0, 10]),
            joint(1, 0, [0, 0, 20]),
            joint(1, 0, [0, 0, 30]),
        ],
        vec![],
        &mut source,
    );
    let a = piece("a", joint(1, 0, [0, 0, 0]), 2, vec![], vec![], &mut source);
    let b = piece("b", joint(1, 0, [0, 0, 0]), 2, vec![], vec![], &mut source);
    let kit = kit(
        KitKind::Dungeon,
        vec![(root, 1, 1.0), (a, 1, 1.0), (b, 1, 1.0)],
    );
    let layout = assemble(&kit, 7).unwrap();
    let mut used = [0; 3];
    for placed in &layout.placed {
        used[placed.piece] += 1;
    }
    // a and b once each while they had uses, then one of them again.
    assert_eq!(used[0], 1);
    assert_eq!(used[1] + used[2], 3);
    assert!(used[1] >= 1 && used[2] >= 1, "{used:?}");
}

/// `shape` with collision volumes.
fn with_volumes(shape: &Arc<PieceShape>, volumes: Vec<([i32; 3], i32)>) -> Arc<PieceShape> {
    let mut shape = (**shape).clone();
    shape.collisions = volumes;
    Arc::new(shape)
}

#[test]
fn overlapping_candidate_gives_way() {
    let mut source = MemoryPieces::new();
    // The root's volume, radius 2, stands 10 blocks along its socket; a long piece's volume lands
    // on it, a short one's does not. Cells do not collide, only volumes.
    let root = piece(
        "root",
        joint(0, 0, [0, 0, 0]),
        1,
        vec![joint(1, 0, [0, 0, 0])],
        vec![],
        &mut source,
    );
    let root = with_volumes(&root, vec![([10, 0, 0], 2)]);
    let long = piece(
        "long",
        joint(1, 0, [0, 0, 0]),
        12,
        vec![],
        vec![],
        &mut source,
    );
    let long = with_volumes(&long, vec![([7, 4, 0], 2)]);
    let short = piece(
        "short",
        joint(1, 0, [0, 0, 0]),
        12,
        vec![],
        vec![],
        &mut source,
    );
    let short = with_volumes(&short, vec![([7, 8, 0], 2)]);
    // The long one weighs far more, so it is tried first.
    let kit = kit(
        KitKind::Dungeon,
        vec![(root, 1, 1.0), (long, 1, 1e6), (short, 1, 1e-6)],
    );
    for seed in 0..8 {
        let (layout, stats) = assemble_with_stats(&kit, seed);
        let pieces: Vec<usize> = layout.unwrap().placed.iter().map(|p| p.piece).collect();
        assert_eq!(pieces, [0, 2], "seed {seed}");
        assert_eq!(stats.collisions, 1);
        assert_eq!(stats.queries, 3);
    }
}

#[test]
fn out_of_bounds_piece_fails() {
    let mut source = MemoryPieces::new();
    let root = piece(
        "root",
        joint(0, 0, [0, 0, 0]),
        -1,
        vec![joint(1, 0, [0, 0, 0])],
        vec![],
        &mut source,
    );
    let long = piece(
        "long",
        joint(1, 0, [0, 0, 0]),
        30,
        vec![],
        vec![],
        &mut source,
    );
    let lair = kit(
        KitKind::Lair,
        vec![(Arc::clone(&root), 1, 1.0), (Arc::clone(&long), 1, 1.0)],
    );
    assert_eq!(assemble(&lair, 1), None);
    let dungeon = kit(KitKind::Dungeon, vec![(root, 1, 1.0), (long, 1, 1.0)]);
    assert!(assemble(&dungeon, 1).is_some());
    // A socket no plug answers: no layout.
    let lone = piece(
        "lone",
        joint(0, 0, [0, 0, 0]),
        -1,
        vec![joint(9, 0, [0, 0, 0])],
        vec![],
        &mut source,
    );
    assert_eq!(
        assemble(&kit(KitKind::Dungeon, vec![(lone, 1, 1.0)]), 1),
        None
    );
}

#[test]
fn layout_is_seed_stable() {
    let mut source = MemoryPieces::new();
    // A chain that always ends in a socket nothing fills: every branch fails, so the cap ends it.
    let root = piece(
        "root",
        joint(0, 0, [0, 0, 0]),
        1,
        vec![joint(1, 0, [0, 0, 0])],
        vec![],
        &mut source,
    );
    let link = piece(
        "link",
        joint(1, 0, [0, 0, 0]),
        0,
        vec![joint(1, 1, [0, 0, 0]), joint(7, 0, [0, 9, 0])],
        vec![],
        &mut source,
    );
    let k = kit(
        KitKind::Dungeon,
        vec![(root, 1, 1.0), (link, u32::MAX, 1.0)],
    );
    assert_eq!(assemble(&k, 3), None);
    let mut source = MemoryPieces::new();
    let root = piece(
        "root",
        joint(0, 0, [0, 0, 0]),
        1,
        (0..4)
            .map(|i| joint(1, i, [0, 0, 4 * i32::from(i)]))
            .collect(),
        vec![],
        &mut source,
    );
    let a = piece("a", joint(1, 0, [0, 0, 0]), 2, vec![], vec![], &mut source);
    let b = piece("b", joint(1, 2, [0, 0, 0]), 1, vec![], vec![], &mut source);
    let k = kit(
        KitKind::Dungeon,
        vec![(root, 1, 1.0), (a, 2, 1.0), (b, 2, 1.0)],
    );
    let one = assemble(&k, 42);
    assert_eq!(one, assemble(&k, 42));
    assert!(one.is_some());
}

#[test]
fn own_lair_on_lowest_layer() {
    use libretrv_content::blueprint::{Blueprint, Colour, Voxel};
    let voxels = (0..10)
        .flat_map(|x| (0..6).map(move |z| (x, z)))
        .map(|(x, z)| Voxel {
            pos: [x, 2, z],
            block_type: 21,
            colour: Colour { r: 1, g: 2, b: 3 },
            flags: 0,
        })
        .collect();
    let blueprint = Blueprint {
        version: 5,
        origin: Some([0, 0, 0]),
        bounds: None,
        voxels,
        entities: Vec::new(),
    };
    let (kit, cells) = own_lair("base", "blueprints/base.blueprint", &blueprint).unwrap();
    assert_eq!(kit.name, "own/base");
    assert_eq!(kit.kind, KitKind::Lair);
    assert_eq!(cells.cells.len(), 60);
    let shape = &kit.pieces[0].shape;
    assert_eq!(shape.plug.pos, [4, 2, 2]);
    let layout = assemble(&kit, 5).unwrap();
    let spots: Vec<Spot> = layout
        .tags(&kit)
        .iter()
        .filter_map(|(t, _)| Spot::of(*t))
        .collect();
    assert_eq!(spots.iter().filter(|s| **s == Spot::Boss).count(), 1);
    assert_eq!(spots.iter().filter(|s| **s == Spot::Completion).count(), 1);
    assert_eq!(spots.iter().filter(|s| **s == Spot::Enemy).count(), 4);
    // Every spot on the plug's level: the ground the lair stands on.
    assert!(layout.tags(&kit).iter().all(|(_, at)| at[1] == 0));
    let empty = Blueprint {
        voxels: Vec::new(),
        ..blueprint
    };
    assert!(own_lair("none", "x", &empty).is_err());
}

#[test]
fn unassemblable_kit_never_drawn() {
    // Frontier kits by name: one whole, one whose root holds a socket no plug answers, one whose
    // root leaves the dungeon's bounds.
    let mut source = MemoryPieces::new();
    let boss = || vec![joint(4, 0, [1, 1, 0])];
    let mut root = |name: &str, length: i32, sockets: Vec<Joint>| {
        let shape = piece(
            name,
            joint(0, 0, [0, 0, 0]),
            length,
            sockets,
            boss(),
            &mut source,
        );
        Kit {
            name: name.into(),
            ..kit(KitKind::Dungeon, vec![(shape, 1, 1.0)])
        }
    };
    let kits = vec![
        root("wildwest", 2, vec![]),
        root("desert", 2, vec![joint(16, 0, [0, 1, 0])]),
        root("gulch", 70, vec![]),
    ];
    let kits = Kits::new(kits, Arc::new(source), &[]);
    let drawn: Vec<&str> = (kits.in_draw(Biome::Frontier, KitClass::Large))
        .map(|kit| kit.name.as_str())
        .collect();
    assert_eq!(drawn, ["wildwest"]);
    for (kit, draw) in kits.draws() {
        let none = kit.name != "wildwest";
        assert_eq!(draw.out == Some(OutOfDraw::NoLayout), none, "{}", kit.name);
    }
}

/// A kit holding the master quest's tag (77) is a five-star one: never drawn, its draw's class
/// its kind's, and its placed dungeon says so for the world map's record; a kit without the tag
/// is not.
#[test]
fn five_star_kit_never_drawn() {
    let mut source = MemoryPieces::new();
    let mut root = |name: &str, tags: Vec<Joint>| {
        let shape = piece(name, joint(0, 0, [0, 0, 0]), 2, vec![], tags, &mut source);
        Kit {
            name: name.into(),
            ..kit(KitKind::Dungeon, vec![(shape, 1, 1.0)])
        }
    };
    let boss = joint(4, 0, [1, 1, 0]);
    let master = joint(MASTER_QUEST, 0, [2, 1, 0]);
    let kits = vec![
        root("wildwest", vec![boss]),
        root("fivestar_cactus", vec![boss, master]),
    ];
    let kits = Kits::new(kits, Arc::new(source), &[]);
    for (kit, draw) in kits.draws() {
        let five_star = kit.name.starts_with("fivestar");
        let out = draw.out == Some(OutOfDraw::FiveStar);
        assert_eq!(
            (out, draw.class),
            (five_star, KitClass::Large),
            "{}",
            kit.name
        );
        let layout = assemble(kit, 7).expect("a layout");
        let placed = PlacedDungeon::new(Arc::clone(kit), layout, [0, 70, 0]);
        assert_eq!(placed.five_star(), five_star);
    }
}

/// The Uplands' two five-star kits, whose runs data/five_star.yaml knows, are drawn for their land's
/// five-star sites alone: in no draw of a large dungeon.
#[test]
fn uplands_five_stars_drawn_apart() {
    let names = [
        "fivestar_spacecraft",
        "fivestar_miningdrones/dungeon_miningdrones",
    ];
    let mut source = MemoryPieces::new();
    let kits = names.map(|name| {
        let (boss, master) = (joint(4, 0, [1, 1, 0]), joint(MASTER_QUEST, 0, [2, 1, 0]));
        let tags = vec![boss, master];
        let shape = piece(name, joint(0, 0, [0, 0, 0]), 2, vec![], tags, &mut source);
        Kit {
            name: name.into(),
            folder: format!("giantlands/{}", name.split('/').next().unwrap()),
            ..kit(KitKind::Dungeon, vec![(shape, 1, 1.0)])
        }
    });
    let kits = Kits::new(kits.into(), Arc::new(source), &[]);
    let drawn = |class| {
        let kits = kits.in_draw(Biome::Giantlands, class);
        kits.map(|kit| kit.name.as_str()).collect::<Vec<_>>()
    };
    assert_eq!(drawn(KitClass::FiveStar), [names[1], names[0]]);
    assert!(drawn(KitClass::Large).is_empty());
    let (kit, _) = kits.draws().next().unwrap();
    let layout = assemble(kit, 7).expect("a layout");
    let placed = PlacedDungeon::new(Arc::clone(kit), layout, [0, 70, 0]);
    // Twice as far out as the boss's, whichever way the kit is turned.
    let [x, _, z] = placed.boss_spot().unwrap().0;
    assert_eq!(placed.master_spot().unwrap().0, [2 * x, 71, 2 * z]);
}

/// A world.dungeons kit stands in its official land by its exact name (data/kits.yaml
/// `kit_biomes`), whatever words its name holds. The Forbidden Spires' Dragon Keep stands in the
/// Spires, not the Dragonfire Peaks. The Arcanium Museum stands in the Desert Frontier, not Neon
/// City. The Cloud Dungeon stands in Permafrost, not the Peaceful Hills. The Hydrotech Lab, which
/// no word named, stands in Neon City. A kit the table lacks goes by its words, and one neither
/// names stands in no draw.
#[test]
fn kit_biome_by_name_first() {
    let mut source = MemoryPieces::new();
    let names = [
        "arcanium",
        "cloudislands",
        "dino_rock",
        "hydrotechlab",
        "neonpagoda",
        "spires_dragon_castle",
    ];
    let kits: Vec<Kit> = names
        .iter()
        .map(|name| {
            let tags = vec![joint(4, 0, [1, 1, 0])];
            let root = piece(name, joint(0, 0, [0, 0, 0]), 2, vec![], tags, &mut source);
            Kit {
                name: (*name).into(),
                ..kit(KitKind::Dungeon, vec![(root, 1, 1.0)])
            }
        })
        .collect();
    let kits = Kits::new(kits, Arc::new(source), &[]);
    let draws: Vec<(&str, &[Biome], Option<OutOfDraw>)> = kits
        .draws()
        .map(|(kit, draw)| (kit.name.as_str(), draw.biomes.as_slice(), draw.out))
        .collect();
    let unseen = Some(OutOfDraw::Unseen);
    assert_eq!(
        draws,
        [
            ("arcanium", &[Biome::Frontier][..], unseen),
            ("cloudislands", &[Biome::Tundra], unseen),
            ("dino_rock", &[Biome::Dino], None),
            ("hydrotechlab", &[Biome::NeonCity], None),
            ("neonpagoda", &[], Some(OutOfDraw::NoBiome)),
            ("spires_dragon_castle", &[Biome::Spires], None),
        ]
    );
}

/// A kit of the archive's folder of old drafts is never drawn, a kit of the same name elsewhere is.
#[test]
fn old_drafts_are_not_drawn() {
    let out = |folder: &str| {
        let mut source = MemoryPieces::new();
        let tags = vec![joint(4, 0, [1, 1, 0])];
        let root = piece("a", joint(0, 0, [0, 0, 0]), 2, vec![], tags, &mut source);
        let kit = Kit {
            name: "castle".into(),
            folder: folder.into(),
            ..kit(KitKind::Dungeon, vec![(root, 1, 1.0)])
        };
        let kits = Kits::new(vec![kit], Arc::new(source), &[]);
        kits.draws().next().unwrap().1.out
    };
    assert_eq!(out("archive/castle"), Some(OutOfDraw::Unseen));
    assert_eq!(out("castle"), None);
}

#[test]
fn kit_takes_yaml_pieces() {
    use libretrv_content::blueprint::{self, Blueprint, Colour, Voxel};
    use libretrv_content::dungeon::{CARVE, PLUG, SOCKET, TAG, load_kits};
    // darktemple's manifest names its root, whose socket 16 takes only the fake roof, a piece it
    // leaves out (data/kits.yaml `pieces_added`).
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("DarkTemple");
    std::fs::create_dir(&folder).unwrap();
    let voxel = |pos, block_type, b| Voxel {
        pos,
        block_type,
        colour: Colour { r: 0, g: 0, b },
        flags: 0,
    };
    let write = |name: &str, voxels: Vec<Voxel>| {
        let bytes = blueprint::encode(&Blueprint::from_voxels(voxels, Vec::new())).unwrap();
        std::fs::write(folder.join(format!("{name}.blueprint")), bytes).unwrap();
    };
    let root = vec![
        voxel([0, 0, 0], PLUG, 0),
        voxel([1, 0, 0], 21, 30),
        voxel([2, 0, 0], 21, 30),
        voxel([2, 1, 0], TAG, 4),
        voxel([1, 3, 0], SOCKET, 16),
    ];
    write("Opened", root);
    write(
        "darktemple_fakeroof",
        vec![voxel([0, 0, 0], PLUG, 16), voxel([0, 1, 0], CARVE, 0)],
    );
    let manifest = "[Dungeon]\nType = Dungeon\n[Piece0]\nBlueprint = Opened\nQuantity = 1\n";
    std::fs::write(folder.join("muradin.dungeon"), manifest).unwrap();
    let (found, failed) = load_kits(dir.path(), &KitLimits::DEFAULT).unwrap();
    assert!(failed.is_empty(), "{failed:?}");
    let kits = Kits::new(found, Arc::new(FilePieces::new(KitLimits::DEFAULT)), &[]);
    let (kit, draw) = kits.draws().next().unwrap();
    let pieces: Vec<&str> = kit.pieces.iter().map(|p| p.shape.name.as_str()).collect();
    assert_eq!(pieces, ["opened", "darktemple_fakeroof"]);
    assert!(kit.skipped.is_empty(), "{:?}", kit.skipped);
    // In the Fae Wilds' draw, where the official stands it, and assembled with its roof.
    assert_eq!(draw.biomes, [Biome::Fae]);
    assert_eq!(draw.out, None);
    assert_eq!(assemble(kit, 1).unwrap().placed.len(), 2);
}

#[test]
fn shadow_tower_kit_never_drawn() {
    let tower = [
        "shadowdungeon_frozencavern",
        "shadowdungeon_cityofbones",
        "shadowdungeon_titan",
    ];
    let mut source = MemoryPieces::new();
    let kits: Vec<Kit> = tower
        .iter()
        .chain(&["iceglobe"])
        .map(|name| {
            let tags = vec![joint(4, 0, [1, 1, 0])];
            let root = piece(name, joint(0, 0, [0, 0, 0]), 2, vec![], tags, &mut source);
            Kit {
                name: (*name).into(),
                ..kit(KitKind::Dungeon, vec![(root, 1, 1.0)])
            }
        })
        .collect();
    let kits = Kits::new(kits, Arc::new(source), &[]);
    let names = |drawn: Vec<&Arc<Kit>>| -> Vec<String> {
        drawn.iter().map(|kit| kit.name.clone()).collect()
    };
    for biome in Biome::ALL {
        let drawn = names(kits.in_biome(biome).collect());
        assert!(
            tower.iter().all(|name| !drawn.iter().any(|d| d == name)),
            "{biome:?} draws a tower kit: {drawn:?}"
        );
    }
    let tundra = names(kits.in_draw(Biome::Tundra, KitClass::Large).collect());
    assert_eq!(tundra, ["iceglobe"]);
    for (kit, draw) in kits.draws() {
        let (out, tower_kit) = (draw.out, tower.contains(&kit.name.as_str()));
        assert_eq!(out == Some(OutOfDraw::Tower), tower_kit, "{}", kit.name);
    }
    // A guard for the tower's pool, which reads `list()`: it holds today too.
    assert_eq!(kits.list().len(), 4);
}

#[test]
fn piece_cache_evicts_lru() {
    let cells = |n: usize| {
        Arc::new(PieceCells {
            carves: vec![[0; 3]; n],
            ..PieceCells::default()
        })
    };
    let mut cache = PieceCache::default();
    let path = |name: &str| Path::new(name).to_owned();
    cache.put(path("a"), &cells(4), 10);
    cache.put(path("b"), &cells(4), 10);
    assert!(cache.get(&path("a")).is_some());
    // c's 4 cells pass the 10: b, read longest ago, goes.
    cache.put(path("c"), &cells(4), 10);
    assert!(cache.get(&path("b")).is_none());
    assert!(cache.get(&path("a")).is_some() && cache.get(&path("c")).is_some());
    assert_eq!(cache.cells, 8);
    // A piece over the whole budget is read each time, never kept.
    cache.put(path("d"), &cells(11), 10);
    assert!(cache.get(&path("d")).is_none());
    assert_eq!(cache.cells, 8);
}

/// A dungeon with a stem that carries a floating slab, a bare slab around it on the ground and a
/// room under it: the land takes the bare slab's place, stays under the floating one and covers the
/// room.
#[test]
fn foot_is_where_it_stands() {
    let mut source = MemoryPieces::new();
    let shape = piece(
        "mushroom",
        joint(0, 0, [0, 0, 0]),
        0,
        Vec::new(),
        Vec::new(),
        &mut source,
    );
    let mut cells: Vec<PieceCell> = Vec::new();
    let mut lay = |pos: [i32; 3]| {
        cells.push(PieceCell {
            pos,
            kind: 21,
            data: 0x10_2030,
        })
    };
    // A stem 3 wide and 12 high.
    for (x, z) in (-1..=1).flat_map(|x| (-1..=1).map(move |z| (x, z))) {
        (0..12).for_each(|y| lay([x, y, z]));
    }
    for (x, z) in (-30..=30).flat_map(|x| (-30..=30).map(move |z| (x, z))) {
        lay([x, 12, z]);
        if (x, z) != (0, 0) {
            lay([x, -1, z]);
        }
    }
    // A mound 4 high in a corner goes with the slab.
    for (x, z) in (-29..=-25).flat_map(|x| (-29..=-25).map(move |z| (x, z))) {
        (0..4).for_each(|y| lay([x, y, z]));
    }
    // Pits 5 deep beside the stem on each side, for the piece may be turned: their floor and a cell
    // of air over the slab, all between is air.
    let sides = [(24, 0), (-24, 0), (0, 24), (0, -24)];
    cells.retain(|cell| cell.pos[1] != -1 || !sides.contains(&(cell.pos[0], cell.pos[2])));
    cells.extend(sides.map(|(x, z)| PieceCell {
        pos: [x, -6, z],
        kind: 21,
        data: 0x10_2030,
    }));
    // A room 6 to 9 under the plug in each quarter.
    let quarters = [(1, 1), (1, -1), (-1, 1), (-1, -1)].into_iter();
    // Its ceiling lies at 5 under: over it, up to the slab, the land may lie.
    for (i, k) in quarters.clone() {
        let ceiling = (10..=20).flat_map(|x| (10..=20).map(move |z| (x, z)));
        cells.extend(ceiling.map(|(x, z)| PieceCell {
            pos: [i * x, -5, k * z],
            kind: 21,
            data: 0x10_2030,
        }));
    }
    let room = quarters.flat_map(|(i, k)| {
        (10..=20).flat_map(move |x| {
            (10..=20).flat_map(move |z| (-9..=-6).map(move |y| [i * x, y, k * z]))
        })
    });
    let bounds = BoundingBox {
        min: [-30, -9, -30],
        max: [30, 12, 30],
    };
    let held = PieceCells {
        cells,
        carves: room.collect(),
        ..PieceCells::default()
    };
    source.insert(shape.path.clone(), held);
    let kit = kit(
        KitKind::Dungeon,
        vec![(
            Arc::new(PieceShape {
                bounds,
                ..(*shape).clone()
            }),
            1,
            1.0,
        )],
    );
    let layout = assemble(&kit, 1).expect("one piece");
    let foot = foot::Foot::of(&kit, &layout, &source, false).expect("a foot");
    assert_eq!([foot.reach(0, 0), foot.reach(1, -1)], [Some(0); 2]);
    assert_eq!([foot.reach(5, 0), foot.reach(20, -7)], [Some(4), Some(7)]);
    assert_eq!([foot.roof(20, 20), foot.roof(30, 0)], [Some(10); 2]);
    // The bare slab is left out, the one overhead and the room with its walls are kept.
    assert_eq!(foot.open(0, 0), None);
    assert_eq!(
        [foot.open(0, 20), foot.open(15, 15)],
        [Some([-1_000, 12]), Some([-4, 12])]
    );
    assert_eq!([foot.cover(15, 15), foot.cover(25, 15)], [Some(3), Some(5)]);
    for (x, z) in [(27, 27), (27, -27), (-27, 27), (-27, -27)] {
        assert_eq!(foot.open(x, z), Some([-1_000, 12]));
    }
    for (x, z) in sides {
        assert_eq!(foot.open(x, z), None);
        // The land comes down to the pit's floor, a block a block at least.
        let out = [x + x.signum(), z + z.signum()];
        assert_eq!(foot.pit(out[0], out[1]), Some(-4));
    }
    // Rock around the room, 9 deep, less by two a block beside it.
    assert_eq!(
        [foot.root(15, 15), foot.root(22, 15), foot.root(0, 0)],
        [Some(12), Some(8), None]
    );
    // Beside the slab it may rise a block a block, and far off nothing holds it down.
    assert_eq!(foot.roof(33, 0), Some(13));
    assert_eq!(foot.reach(400, 0), None);
    let placed = PlacedDungeon::new(Arc::new(kit), layout, [100, 71, 200])
        .with_foot(Some(foot::Footing::Held(Arc::new(foot))));
    assert_eq!([placed.floor(), placed.reach(105, 200)], [70, 4]);
    assert_eq!(placed.roof(120, 220), Some(80));
}
