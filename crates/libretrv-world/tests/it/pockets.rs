//! Pockets (`libretrv_world::pockets`): the hidden corner another slot's build stands in, who gets
//! in and out of it, and what the world goes on doing around who is in one.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use libretrv_content::tables::{ItemCatalog, ItemDef};
use libretrv_store::{Aabb, AccountId, Store, WorldId, WorldKind};
use libretrv_world::inventory::{Container, ContainerKind, Inventory};
use libretrv_world::pockets::{Corner, PLACES, Space};
use libretrv_world::stream::{StreamSettings, within_reach};
use libretrv_world::wear::BlockTool;
use libretrv_world::worlds::adventure2::{DROWNED, SKYLANDS};
use libretrv_world::worlds::{TierWorld, WorldKey, ZoneLevel};
use libretrv_world::{
    AdventureGround, Block, BlockChange, BlockPos, ColumnSet, ColumnTerrain, CornerstoneRejection,
    CornerstoneSettings, ItemStack, LootDrop, Outgoing, PlayerSeed, PlayerView, PlotSpec, Position,
    RejectReason, Rotation, SessionId, WorldContent, WorldError, WorldEvent, WorldFactory,
    WorldSpec, column_origin,
};

use crate::common::*;

/// The facing of the plot at [`EAST`], [`WEST`] and [`HIGH`], and of one more, [`SOUTH`].
const FACINGS: [([i32; 2], u8); 4] = [(EAST, 0), (WEST, 1), (HIGH, 2), (SOUTH, 3)];
const SOUTH: [i32; 2] = [112, -112];

pub fn wide() -> Aabb {
    Aabb::from_corners([-4096, 0, -4096], [4095, 255, 4095])
}

/// The hub's hidden corner.
pub fn corner() -> Corner {
    Corner::of(&wide()).unwrap()
}

/// The plots of the hub, a floor of 60 at [`HIGH`].
fn plots() -> Vec<PlotSpec> {
    let plot = |(origin, facing)| PlotSpec {
        origin,
        floor: if origin == HIGH { 60 } else { SURFACE + 1 },
        facing,
    };
    FACINGS.map(plot).to_vec()
}

/// A hub as wide as trvd's with a plot of each facing, of map columns where `stream` streams them;
/// adventure worlds stand on their own ground with its lots.
pub fn harness_on(store: Store, stream: Option<StreamSettings>) -> Harness {
    let content = content();
    let factory = factory(&content, stream);
    Harness::with_factory(store, content, factory)
}

pub fn factory(content: &WorldContent, stream: Option<StreamSettings>) -> Box<dyn WorldFactory> {
    let mut flat = flat_worlds(&content.blocks);
    flat.hub.config.bounds = wide();
    flat.hub.config.plots = plots();
    let blocks = content.blocks.clone();
    let hub = crate::columns::terrain();
    Box::new(move |spec: &WorldSpec<'_>| {
        let mut setup = flat.setup(spec)?;
        if spec.kind == WorldKind::Hub && stream.is_some() {
            setup.generator = Box::new(hub.clone());
            setup.config.stream = stream;
        }
        if let Some(world) = spec.tier.filter(|_| spec.kind == WorldKind::Adventure) {
            let ground = AdventureGround::new(world, crate::worlds::template())?
                .with_lots(libretrv_world::data::Data::builtin());
            let spawn = ground.spawn_column();
            let set = ColumnSet::adventure(ground, [column_origin(spawn[0], spawn[1])])?;
            setup.generator = Box::new(ColumnTerrain::from_set(set, &blocks, spawn)?);
        }
        Ok(setup)
    })
}

fn harness() -> Harness {
    harness_on(Store::open_in_memory().unwrap(), None)
}

const ALICE: SessionId = SessionId(1);
const BOB: SessionId = SessionId(2);

/// Alice and Bob in the hub, Alice's cornerstone on [`EAST`] and her slot 1 in a pocket: her
/// account, and the pocket's lot.
fn pocketed(t: &mut Harness) -> (AccountId, PlotSpec) {
    let (alice, bob) = (t.account("Alice"), t.account("Bob"));
    t.join(1, alice);
    t.join(2, bob);
    t.place(1, EAST).unwrap();
    let place = stand(t, alice, 1);
    (alice, corner().plot(place, &plots()[0]))
}

fn stand(t: &mut Harness, owner: AccountId, slot: u8) -> u8 {
    let stood = (t.registry).stand_pocket(&mut t.store, owner, slot, Instant::now());
    stood.unwrap()
}

fn go(t: &mut Harness, session: SessionId, to: Position) -> Result<Vec<Outgoing>, WorldError> {
    (t.registry).move_player(session, to, Rotation::default(), [0.0; 3])
}

fn view(t: &Harness, session: SessionId) -> PlayerView {
    let world = t.registry.world_of(session).unwrap();
    t.instance(world).player(session).unwrap()
}

fn at(t: &Harness, session: SessionId) -> Position {
    view(t, session).position
}

/// The middle of the cell `(x, y, z)` from the least corner of the lot of `lot`, `y` over its floor.
fn on(lot: &PlotSpec, [x, y, z]: [i32; 3]) -> BlockPos {
    BlockPos::new(lot.origin[0] + x, lot.floor + y, lot.origin[1] + z)
}

/// Feet on the floor of `lot` over the cell `(x, z)` from its least corner.
fn feet(lot: &PlotSpec, [x, z]: [i32; 2]) -> Position {
    let [ox, oz] = [lot.origin[0] + x, lot.origin[1] + z].map(|v| v as f32 + 0.5);
    Position::new(ox, lot.floor as f32, oz)
}

#[test]
fn corner_holds_256_places_of_their_own() {
    let small = Aabb::from_corners([-256, 0, -256], [255, 255, 255]);
    assert_eq!(Corner::of(&small), None);
    let worlds = [
        wide(),
        Aabb::from_corners([-8192, 0, -8192], [8191, 255, 8191]),
    ];
    for bounds in worlds {
        let corner = Corner::of(&bounds).unwrap();
        let least = bounds.max()[0] + 1 - 2048;
        assert_eq!(corner.space_of(least - 1, least), Space::World);
        assert_eq!(corner.space_of(least, least - 1), Space::World);
        // Past the edge, where a move may still end, is no way round.
        let past = bounds.max()[0] + 60;
        assert_ne!(corner.space_of(past, past), Space::World);
        let mut lots: BTreeSet<[i32; 2]> = BTreeSet::new();
        for place in 0..=u8::MAX {
            let [x, z] = corner.lot(place);
            assert!(bounds.contains(x, 0, z) && bounds.contains(x + 15, 255, z + 15));
            assert_eq!([x, z].map(|v| v.rem_euclid(16)), [0, 0]);
            for (dx, dz) in [(0, 0), (15, 15), (-48, -48), (63, 63)] {
                assert_eq!(corner.space_of(x + dx, z + dz), Space::Pocket(place));
            }
            lots.insert([x, z]);
        }
        assert_eq!(lots.len(), PLACES);
    }
    // As high as its home, but where some of a build would not show there.
    let home = |floor| PlotSpec {
        origin: EAST,
        floor,
        facing: 3,
    };
    let floors = [32, 51, 60, 106, 107, 230].map(|floor| corner().plot(9, &home(floor)).floor);
    assert_eq!(floors, [51, 51, 60, 106, 106, 106]);
    assert_eq!(corner().plot(9, &home(60)).facing, 3);
}

/// No plain move goes into the corner or out of a pocket, however often it is asked; only the
/// server takes anybody across.
#[test]
fn a_plain_move_stays_in_its_space() {
    let mut t = harness();
    let (alice, lot) = pocketed(&mut t);
    let away = Position::new(20.0, (SURFACE + 1) as f32, 40.0);
    go(&mut t, BOB, away).unwrap();
    let inside = feet(&lot, [8, 8]);
    let empty = corner().lot(200);
    let nowhere = Position::new(empty[0] as f32, 80.0, empty[1] as f32);
    for to in [inside, nowhere, inside, inside] {
        let refused = go(&mut t, BOB, to);
        assert!(
            matches!(refused, Err(WorldError::OtherSpace(_))),
            "{refused:?}"
        );
        assert_eq!(at(&t, BOB), away);
    }

    let now = Instant::now();
    let (landed, _) = t.registry.enter_pocket(BOB, alice, 1, now).unwrap();
    assert_eq!(at(&t, BOB), landed);
    assert!(t.hub().same_space(landed.to_array(), inside.to_array()));
    go(&mut t, BOB, inside).unwrap();
    // Neither home nor into the next pocket.
    let next = stand(&mut t, alice, 2);
    let next = corner().plot(next, &plots()[0]);
    for to in [away, feet(&next, [8, 8])] {
        assert!(matches!(
            go(&mut t, BOB, to),
            Err(WorldError::OtherSpace(_))
        ));
        assert_eq!(at(&t, BOB), inside);
    }
    // From one pocket into the next and out: where he went in from first.
    t.registry.enter_pocket(BOB, alice, 2, now).unwrap();
    let (out, _) = t.registry.leave_pocket(BOB, now).unwrap().unwrap();
    assert_eq!((out, at(&t, BOB)), (away, away));
    assert_eq!(t.registry.leave_pocket(BOB, now).unwrap(), None);
    let none = t.registry.enter_pocket(BOB, alice, 3, now);
    assert!(matches!(
        none,
        Err(WorldError::Cornerstone(CornerstoneRejection::NotPlaced))
    ));
}

/// A `TeleportTo` that knows nothing of pockets leads out of one, never into one.
#[test]
fn a_teleport_leads_out_only() {
    let mut t = harness();
    let (alice, lot) = pocketed(&mut t);
    let inside = feet(&lot, [8, 8]);
    let now = Instant::now();
    let away = at(&t, BOB);
    assert_eq!(t.registry.follow_teleport(BOB, inside, now), None);
    assert_eq!(at(&t, BOB), away);
    t.registry.enter_pocket(BOB, alice, 1, now).unwrap();
    let spawn = t.hub().spawn();
    assert!(t.registry.follow_teleport(BOB, spawn, now).is_some());
    assert_eq!(at(&t, BOB), spawn);
    // Within its space the client makes the move itself.
    let near = Position::new(spawn.x + 5.0, spawn.y, spawn.z);
    assert_eq!(t.registry.follow_teleport(BOB, near, now), Some(Vec::new()));
    assert_eq!(at(&t, BOB), spawn);
}

/// Who is in a pocket is gone for those outside and there for those inside; what is built and
/// placed there is told inside alone.
#[test]
fn a_pocket_is_told_to_those_in_it() {
    let mut t = harness();
    let (alice, lot) = pocketed(&mut t);
    let carol = t.account("Carol");
    t.join(3, carol);
    let entity = |t: &Harness, session| view(t, SessionId(session)).entity;
    let gone = |entity| WorldEvent::PlayerDespawned { entity };
    let now = Instant::now();
    let (_, events) = t.registry.enter_pocket(ALICE, alice, 1, now).unwrap();
    let hers = entity(&t, 1);
    for other in [2, 3] {
        assert_eq!(to(&events, other), [gone(hers)]);
    }
    assert!(to(&events, 1).is_empty(), "the world outside is still hers");
    let (_, events) = t.registry.enter_pocket(BOB, alice, 1, now).unwrap();
    let entities = [1, 2, 3].map(|session| entity(&t, session));
    let shown = |events: &[Outgoing], to_whom, of: usize| {
        let of = entities[of - 1];
        (to(events, to_whom).iter())
            .any(|event| matches!(event, WorldEvent::PlayerSpawned(view) if view.entity == of))
    };
    // She saw him outside already.
    assert!(shown(&events, 2, 1) && to(&events, 1).is_empty());
    assert_eq!(to(&events, 3), [gone(entity(&t, 2))]);

    let told = |t: &Harness, events: &[Outgoing]| -> BTreeSet<u64> {
        let told = events
            .iter()
            .filter(|out| t.registry.tells(out.to, &out.event));
        told.map(|out| out.to.0).collect()
    };
    let cell = on(&lot, [4, 0, 4]);
    let built = t.edit(1, cell, RED).unwrap();
    assert_eq!(recipients(&built.events), [2].into());
    let thing = on(&lot, [6, 0, 4]);
    let placed = (t.registry).place_object(&mut t.store, ALICE, "placeable/zq", thing, 0);
    assert_eq!(recipients(&placed.unwrap().events), [1, 2].into());
    let taken = (t.registry).remove_object(&mut t.store, ALICE, thing, now);
    assert_eq!(recipients(&taken.unwrap().events), [1, 2].into());
    // A move, which only the host sends on, and a home's edit, which everybody gets.
    let moved = go(&mut t, ALICE, Position::centre_of(cell)).unwrap();
    assert_eq!(told(&t, &moved), [2].into());
    let home = t.edit(1, on(&plots()[0], [4, 0, 4]), RED).unwrap();
    assert_eq!(told(&t, &home.events), [2, 3].into());
    assert!(t.registry.sees(BOB, ALICE) && !t.registry.sees(SessionId(3), ALICE));

    // Out again: Carol is shown her, and Bob, who stays, still sees her outside.
    let (_, events) = t.registry.leave_pocket(ALICE, now).unwrap().unwrap();
    assert!(shown(&events, 3, 1));
    assert!(to(&events, 2).is_empty());
    assert_eq!(to(&events, 1), [gone(entities[1])]);
    assert_eq!(told(&t, &events), [1, 3].into());
}

/// Nothing is built, placed or stamped in the corner but its pockets, and in one by its owner alone.
#[test]
fn the_corner_takes_no_edits_of_the_world() {
    let mut t = harness();
    let (alice, lot) = pocketed(&mut t);
    let now = Instant::now();
    for session in [ALICE, BOB] {
        t.registry.enter_pocket(session, alice, 1, now).unwrap();
    }
    let reason = |result: Result<libretrv_world::EditApplied, WorldError>| match result {
        Err(WorldError::EditRejected(rejection)) => rejection.reason,
        other => panic!("not refused: {other:?}"),
    };
    let own = on(&lot, [4, 0, 4]);
    let beside = on(&lot, [-1, 0, 4]);
    let under = BlockPos::new(own.x, 0, own.z);
    assert_eq!(reason(t.edit(1, beside, RED)), RejectReason::OutOfBounds);
    let plot = plot_at(t.hub(), lot.origin);
    assert_eq!(reason(t.edit(1, under, RED)), RejectReason::Lot(plot));
    assert_eq!(reason(t.edit(2, own, RED)), RejectReason::Lot(plot));
    t.edit(1, own, RED).unwrap();
    // A hit of type 31 passes for anybody on a plot of the world; not here.
    let hit = BlockTool {
        power: 300,
        damage: 100,
        damage_type: 31,
    };
    let broken = t.registry.break_block(BOB, own, hit, now);
    assert_eq!(reason(broken), RejectReason::Lot(plot));
    let home = on(&plots()[0], [4, 0, 4]);
    t.edit(1, home, RED).unwrap();
    t.registry.break_block(BOB, home, hit, now).unwrap();

    let stamp = [own, beside].map(|pos| BlockChange { pos, block: STONE });
    let stamped = (t.registry).admin_stamp(&mut t.store, admin(), t.hub, &stamp, None);
    let stamped = stamped.unwrap();
    assert_eq!((stamped.changed, stamped.refused), (0, 2));
    assert_eq!(t.hub().block_at(own), RED);
    assert_eq!(t.hub().edit_count(), 0);
}

/// What was built or placed in the corner before it was the pockets', and a plot there, is left
/// aside at a load and stays in the store.
#[test]
fn what_stood_in_the_corner_stays_in_the_store() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trvd.db");
    let [x, z] = corner().lot(0);
    let cells = [BlockPos::new(x, 90, z), BlockPos::new(100, 90, 100)];
    let rows = |t: &mut Harness| {
        let objects = t.store.objects().list(t.hub).unwrap().len();
        (
            t.store.chunk_edits().load_all(t.hub).unwrap().len(),
            objects,
        )
    };
    let before = {
        // A hub without plots has no corner.
        let content = content();
        let mut flat = flat_worlds(&content.blocks);
        flat.hub.config.bounds = wide();
        let store = Store::open(&path).unwrap();
        let mut t = Harness::with_factory(store, content, Box::new(flat));
        let alice = t.account("Alice");
        t.join(1, alice);
        for cell in cells {
            t.edit(1, cell, RED).unwrap();
            let beside = BlockPos::new(cell.x + 1, cell.y, cell.z);
            (t.registry)
                .place_object(&mut t.store, ALICE, "placeable/zq", beside, 0)
                .unwrap();
        }
        t.registry.flush_all(&mut t.store).unwrap();
        rows(&mut t)
    };
    assert_eq!(before, (2, 2));
    let mut t = harness_on(Store::open(&path).unwrap(), None);
    assert_eq!(cells.map(|cell| t.hub().block_at(cell)), [Block::Air, RED]);
    assert_eq!((t.hub().edit_count(), t.hub().object_count()), (1, 1));
    let alice = t.store.accounts().list().unwrap()[0].id;
    t.join(1, alice);
    t.edit(1, BlockPos::new(101, 91, 100), RED).unwrap();
    t.registry.flush_all(&mut t.store).unwrap();
    assert_eq!(rows(&mut t), before);
}

/// The columns `session` is due, all of them.
fn streamed(t: &mut Harness, session: SessionId) -> Vec<[i32; 2]> {
    let mut all = Vec::new();
    loop {
        let events = t.registry.columns_due(session, 64);
        let due = events.iter().find_map(|out| match &out.event {
            WorldEvent::ColumnsDue { origins, .. } => Some(origins.clone()),
            _ => None,
        });
        match due {
            Some(due) => all.extend(due),
            None => return all,
        }
    }
}

/// Every column of the hub's `session` holds, of those within 40 columns of `of` or the corner's
/// lots.
fn held(t: &Harness, session: SessionId, of: [i32; 2]) -> BTreeSet<[i32; 2]> {
    let around = (-40..=40).flat_map(|x| (-40..=40).map(move |z| [x, z]));
    let around = around.map(|[x, z]| [of[0] + 16 * x, of[1] + 16 * z]);
    let lots = (0..=u8::MAX).map(|place| corner().lot(place));
    around
        .chain(lots)
        .filter(|&[x, z]| t.hub().has_column(session, BlockPos::new(x, 0, z)))
        .collect()
}

/// Who knows portals keeps the columns outside and holds its pocket's lot besides, there at once
/// though it stands still. Any other client drops what is far, so that its circle goes along, and
/// holds nothing of the pocket next door.
#[test]
fn columns_of_who_is_in_a_pocket() {
    let radius = 192;
    let stream = Some(StreamSettings { radius });
    let mut t = harness_on(Store::open_in_memory().unwrap(), stream);
    let (alice, bob) = (t.account("Alice"), t.account("Bob"));
    let seed = PlayerSeed::new(alice).with_portals(true);
    (t.registry.join_hub(&mut t.store, ALICE, seed)).unwrap();
    t.join(2, bob);
    t.place(1, EAST).unwrap();
    let places = [1, 2].map(|slot| stand(&mut t, alice, slot));
    let [lot, next] = places.map(|place| corner().lot(place));
    let spawn = t.hub().spawn().block().unwrap();
    let here = column_origin(spawn.x, spawn.z);
    for session in [ALICE, BOB] {
        streamed(&mut t, session);
        assert!(streamed(&mut t, session).is_empty());
    }
    let outside = held(&t, ALICE, here);
    assert!(outside.contains(&here) && !outside.contains(&lot));
    assert_eq!(held(&t, BOB, here), outside);

    let now = Instant::now();
    for session in [ALICE, BOB] {
        t.registry.enter_pocket(session, alice, 1, now).unwrap();
    }
    assert_eq!(streamed(&mut t, ALICE), [lot]);
    let mut with_lot = outside.clone();
    with_lot.insert(lot);
    assert_eq!(held(&t, ALICE, here), with_lot);

    let his: BTreeSet<[i32; 2]> = streamed(&mut t, BOB).into_iter().collect();
    assert!(his.contains(&lot) && !his.contains(&next));
    for &[x, z] in &his {
        assert_eq!(corner().space_of(x, z), Space::Pocket(places[0]));
        assert!(within_reach(lot, [x, z], radius));
    }
    let around = held(&t, BOB, here);
    assert_eq!(around, [lot].into(), "nothing outside, nor the next one's");

    // Back out nothing is due to who kept it; the other's circle comes anew.
    for session in [ALICE, BOB] {
        t.registry.leave_pocket(session, now).unwrap();
    }
    assert!(streamed(&mut t, ALICE).is_empty());
    assert_eq!(held(&t, ALICE, here), outside);
    assert!(streamed(&mut t, BOB).contains(&here));
    assert_eq!(held(&t, BOB, here), outside);
}

/// The corner is open air, seen from outside it isn't there, and a pocket's column shows its build
/// and its base alone.
#[test]
fn the_corner_is_open_air() {
    let stream = Some(StreamSettings { radius: 192 });
    let mut t = harness_on(Store::open_in_memory().unwrap(), stream);
    let (alice, lot) = pocketed(&mut t);
    let now = Instant::now();
    t.registry.enter_pocket(ALICE, alice, 1, now).unwrap();
    let cell = on(&lot, [3, 2, 3]);
    t.edit(1, cell, RED).unwrap();
    for (origin, blocks) in [(lot.origin, 1), ([lot.origin[0] + 16, lot.origin[1]], 0)] {
        let column = t.hub().column(origin, false).unwrap().unwrap();
        let column = crate::columns::decoded(&column.column);
        let solid = |y: i32| {
            let cells = (0..16).flat_map(|x| (0..16).map(move |z| (x, z)));
            let cells = cells.filter_map(|(x, z)| column.cell(x, y as usize, z));
            cells.filter(|cell| cell.is_solid()).count()
        };
        let base = if blocks == 1 {
            lot.floor - 51
        } else {
            lot.floor
        };
        for y in 0..256 {
            let want = match y {
                y if (base..lot.floor).contains(&y) => 256,
                y if y == cell.y => blocks,
                _ => 0,
            };
            assert_eq!(solid(y), want, "{origin:?} at {y}");
        }
    }
    // At the border, a stroll from the corner: nothing of it is due.
    let edge = Position::new(2047.0, 40.0, 2100.0);
    go(&mut t, BOB, edge).unwrap();
    let due = streamed(&mut t, BOB);
    assert!(due.contains(&[2032, 2096]));
    assert!(
        due.iter()
            .all(|&[x, z]| corner().space_of(x, z) == Space::World)
    );
}

/// A fall out of a pocket ends where its player last stood, or before the plot, in a world whose
/// plane kills too.
#[test]
fn a_fall_in_a_pocket_is_harmless() {
    let mut t = harness();
    let (alice, lot) = pocketed(&mut t);
    let skylands = t
        .registry
        .adventure2_world(
            &mut t.store,
            WorldKey::of(SKYLANDS).unwrap(),
            ZoneLevel::new(8).unwrap(),
            0,
            7,
        )
        .unwrap();
    let fall = |t: &mut Harness, lot: PlotSpec, stood: bool| {
        let (plate, _) = (t.registry)
            .enter_pocket(ALICE, alice, 1, Instant::now())
            .unwrap();
        let standing = feet(&lot, [8, 8]);
        let back = if stood { standing } else { plate };
        if stood {
            go(t, ALICE, standing).unwrap();
        }
        let over = Position::new(plate.x, -120.0, plate.z);
        let over = Position::new(over.x - 20.0, over.y, over.z - 20.0);
        let events = go(t, ALICE, over).unwrap();
        let entity = view(t, ALICE).entity;
        let taken = WorldEvent::PlayerTaken {
            entity,
            spawn: back,
        };
        assert!(to(&events, 1).contains(&taken), "{events:?}");
        assert_eq!(at(t, ALICE), back);
        assert!(t.registry.player_health(ALICE).unwrap().now > 0.0);
        t.registry.leave_pocket(ALICE, Instant::now()).unwrap();
    };
    fall(&mut t, lot, false);
    t.registry.leave(&mut t.store, ALICE).unwrap();
    let lot = enter_world(&mut t, skylands, alice);
    fall(&mut t, lot, true);
    let below = Position::new(at(&t, ALICE).x, -120.0, at(&t, ALICE).z);
    go(&mut t, ALICE, below).unwrap();
    let dead = t.registry.player_health(ALICE).unwrap().now;
    assert!(dead <= 0.0, "the plane kills outside: {dead}");
}

/// `account`, session 1, joins the adventure world `world`, claims the plot nearest to its spawn
/// and has its slot 1 stand: its pocket's lot. It stands beside its home.
fn enter_world(t: &mut Harness, world: WorldId, account: AccountId) -> PlotSpec {
    (t.registry
        .join(&mut t.store, world, ALICE, PlayerSeed::new(account)))
    .unwrap();
    let spawn = t.instance(world).spawn();
    let away = |spec: &PlotSpec| {
        let [x, _, z] = spec.stand();
        Position::new(x, spawn.y, z).distance_squared(spawn)
    };
    let specs = t.instance(world).plots().map(|plot| plot.spec);
    let home = specs.min_by(|a, b| away(a).total_cmp(&away(b))).unwrap();
    t.place(1, home.origin).unwrap();
    let [x, y, z] = home.stand();
    go(t, ALICE, Position::new(x, y, z)).unwrap();
    let place = stand(t, account, 1);
    let bounds = t.instance(world).config().bounds;
    Corner::of(&bounds).unwrap().plot(place, &home)
}

/// Who is in a pocket counts as standing before it: the residents about its home stay awake and in
/// its sight, no fog lifts over the corner, the zone is its home's, and the ground ahead of it is
/// laid where it went in.
#[test]
fn the_world_goes_on_outside() {
    let install = install_root();
    let mut t = harness();
    let alice = t.account("Alice");
    let level = ZoneLevel::new(1).unwrap();
    let world = t.registry.fixed_tier_world(&mut t.store, level).unwrap();
    enter_world(&mut t, world, alice);
    let home = at(&t, ALICE);
    let biome = t.registry.biome_of(ALICE);
    assert!(biome.is_some());
    let mut now = Instant::now() + Duration::from_secs(30);
    let mut run = |t: &mut Harness, seconds: u64| {
        let mut events = Vec::new();
        for _ in 0..seconds * 5 {
            now += Duration::from_millis(200);
            events.extend(t.registry.tick(now));
        }
        events
    };
    run(&mut t, 20);
    let laid = t.instance(world).laid_columns();
    let awake = t.instance(world).awake_count();

    let (_, events) = (t.registry)
        .enter_pocket(ALICE, alice, 1, Instant::now())
        .unwrap();
    let explored = |events: &[Outgoing]| {
        (events.iter()).any(|out| matches!(out.event, WorldEvent::Explored { .. }))
    };
    assert!(!explored(&events));
    let inside = at(&t, ALICE);
    let moved = go(
        &mut t,
        ALICE,
        Position::new(inside.x + 1.0, inside.y, inside.z),
    )
    .unwrap();
    assert!(!explored(&moved));
    assert_eq!(t.registry.biome_of(ALICE), biome);
    assert_eq!(t.registry.outside_of(ALICE), Some(home));
    let events = run(&mut t, 40);
    let gone = |event: &WorldEvent| matches!(event, WorldEvent::MobRemoved { .. });
    assert_eq!(t.instance(world).laid_columns(), laid);
    if install.is_some() && awake > 0 {
        assert!(
            t.instance(world).awake_count() > 0,
            "asleep behind her back"
        );
        let left = to(&events, 1).iter().filter(|event| gone(event)).count();
        assert!(left < awake, "{left} of {awake} out of her sight");
    }
    assert!(t.registry.leave_pocket(ALICE, now).unwrap().is_some());
    assert_eq!(at(&t, ALICE), home);
}

/// The corner of every world with lots is free of what its ground grows: no lot and no dungeon.
#[test]
fn nothing_grows_in_the_corner() {
    let data = libretrv_world::data::Data::builtin();
    let mut worlds = Vec::new();
    for (level, seed) in [(0, 11), (5, 12), (12, 13)] {
        worlds.push(TierWorld::new(ZoneLevel::new(level).unwrap(), seed));
    }
    for key in [SKYLANDS, DROWNED] {
        let level = ZoneLevel::new(8).unwrap();
        worlds.push(TierWorld::adventure2(WorldKey::of(key).unwrap(), level, 14));
    }
    let (low, high) = libretrv_world::provisional::ADVENTURE_BOUNDS;
    let bounds = Aabb::from_corners(low, high);
    let corner = Corner::of(&bounds).unwrap();
    for world in worlds {
        let ground = AdventureGround::new(world, crate::worlds::template()).unwrap();
        let ground = ground.with_lots(data);
        let lots = ground.plots();
        eprintln!("{world:?}: {} lots", lots.len());
        let hidden = (lots.iter())
            .filter(|lot| corner.space_of(lot.origin[0], lot.origin[1]) != Space::World)
            .count();
        assert_eq!(hidden, 0, "{world:?}");
    }
}

/// A build of `things` objects, glass under each, saved as `account`'s `slot`.
fn save_things(t: &mut Harness, account: AccountId, slot: u8, things: usize) {
    let dims = libretrv_world::LOT_DIMS;
    let cells = (0..things as u32).map(|n| [n % 16, 60 + n / 256, n / 16 % 16]);
    let cells: Vec<[u32; 3]> = cells.collect();
    let fixtures: Vec<_> = (cells.iter())
        .map(|cell| serde_json::json!({"path": "placeable/zq", "cell": cell, "turn": 0}))
        .collect();
    let index = |[x, y, z]: [u32; 3]| x + dims[0] * (z + dims[2] * y);
    let voxels = cells
        .iter()
        .map(|&cell| (index(cell), Block::Air))
        .collect();
    let blocks = &t.registry.content().blocks;
    let blob = libretrv_world::voxels::encode(dims, &voxels, blocks).unwrap();
    let fixtures = serde_json::Value::Array(fixtures);
    let mut cornerstones = t.store.cornerstones();
    cornerstones
        .save(account, slot, None, &blob, Some(&fixtures))
        .unwrap();
}

/// A pocket's things are apart from the 4,096 of the world and have a cap of their own; those its
/// build brings along all stand.
#[test]
fn a_pocket_has_its_own_cap() {
    let mut t = harness();
    let alice = t.account("Alice");
    t.join(1, alice);
    let cap = tuning().cornerstones.pocket_objects;
    save_things(&mut t, alice, 0, 4000);
    save_things(&mut t, alice, 1, cap + 100);
    save_things(&mut t, alice, 2, cap - 1);
    t.place(1, EAST).unwrap();
    let home = plots()[0];
    let mut lots = [1, 2].map(|slot| {
        let place = stand(&mut t, alice, slot);
        corner().plot(place, &home)
    });
    assert_eq!(t.hub().object_count(), 4000 + cap + 100 + cap - 1);
    let put = |t: &mut Harness, lot: &PlotSpec, x| {
        let cell = on(lot, [x, 0, 1]);
        let put = (t.registry).place_object(&mut t.store, ALICE, "placeable/zq", cell, 0);
        match put {
            Ok(_) => None,
            Err(WorldError::EditRejected(rejection)) => Some(rejection.reason),
            Err(error) => panic!("{error}"),
        }
    };
    let full = Some(RejectReason::TooManyObjects);
    assert_eq!(put(&mut t, &home, 1), None, "the pockets' don't count");
    let [over, under] = &mut lots;
    assert_eq!(put(&mut t, over, 1), full);
    assert_eq!([1, 2].map(|x| put(&mut t, under, x)), [None, full]);
}

/// Another slot takes the plot once in five seconds, however often it is asked; other settings and
/// a player who left meanwhile don't wait.
#[test]
fn one_switch_in_five_seconds() {
    let mut t = harness();
    let alice = t.account("Alice");
    t.join(1, alice);
    t.place(1, EAST).unwrap();
    let start = Instant::now();
    let switch = |t: &mut Harness, slot, damageable, seconds| {
        let settings = CornerstoneSettings { slot, damageable };
        let now = start + Duration::from_secs(seconds);
        let set = (t.registry).set_cornerstone_settings(&mut t.store, ALICE, settings, now);
        match set {
            Ok(_) => None,
            Err(WorldError::Cornerstone(rejection)) => Some(rejection),
            Err(error) => panic!("{error}"),
        }
    };
    let soon = Some(CornerstoneRejection::TooSoon);
    assert_eq!(switch(&mut t, 1, false, 0), None);
    assert_eq!(switch(&mut t, 2, false, 1), soon);
    assert_eq!(switch(&mut t, 0, false, 4), soon);
    assert_eq!(t.hub().cornerstone(alice).unwrap().slot, 1);
    let kept = CornerstoneSettings::load(&mut t.store, alice).unwrap();
    assert_eq!(kept.slot, 1);
    assert_eq!(switch(&mut t, 1, true, 4), None);
    assert_eq!(switch(&mut t, 2, true, 5), None);
    t.registry.leave(&mut t.store, ALICE).unwrap();
    t.join(1, alice);
    t.place(1, EAST).unwrap();
    assert_eq!(switch(&mut t, 0, true, 6), None);
}

/// Pockets go with their home, whatever takes it: its owner's claim elsewhere, a switch, a clear, a
/// leave. Who is in one is put out beside its lot, on ground, and shielded; what lies there for
/// somebody goes along.
#[test]
fn pockets_go_with_their_home() {
    let goes = |goes: fn(&mut Harness, AccountId) -> Vec<Outgoing>| {
        let stream = Some(StreamSettings { radius: 192 });
        let mut t = harness_on(Store::open_in_memory().unwrap(), stream);
        let (alice, _) = pocketed(&mut t);
        let place = stand(&mut t, alice, 2);
        let lot = corner().plot(place, &plots()[0]);
        let now = Instant::now();
        for (session, slot) in [(ALICE, 2), (BOB, 1)] {
            t.registry.enter_pocket(session, alice, slot, now).unwrap();
        }
        t.edit(1, on(&lot, [4, 0, 4]), RED).unwrap();
        let events = goes(&mut t, alice);
        let bob = view(&t, BOB);
        let taken = WorldEvent::PlayerTaken {
            entity: bob.entity,
            spawn: bob.position,
        };
        assert!(to(&events, 2).contains(&taken));
        let [x, _, z] = plots()[0].stand();
        assert!((bob.position.x - x).hypot(bob.position.z - z) < 8.0);
        assert!(t.hub().plots().all(|plot| !plot.pocket));
        assert!(t.registry.standing_slots(alice).0.len() <= 1);
        let saved = t.store.cornerstones().latest(alice, 2).unwrap();
        assert!(saved.is_some(), "slot 2 was saved");
        assert_eq!(t.hub().object_count(), 0);
        t
    };
    goes(|t, _| t.place(1, SOUTH).unwrap().events);
    goes(|t, _| {
        let settings = CornerstoneSettings {
            slot: 3,
            damageable: false,
        };
        let now = Instant::now();
        (t.registry)
            .set_cornerstone_settings(&mut t.store, ALICE, settings, now)
            .unwrap()
    });
    goes(|t, _| {
        let now = Instant::now();
        (t.registry)
            .clear_cornerstone_slot(&mut t.store, ALICE, 1, now)
            .unwrap()
    });
    goes(|t, _| t.registry.leave(&mut t.store, ALICE).unwrap().events);
}

/// Loot that waits in a pocket for room in the bag waits beside the home once the pocket goes.
#[test]
fn waiting_loot_comes_out() {
    let potion = ItemDef {
        category: "Item".into(),
        ..ItemDef::new("item/zq_potion")
    };
    let content = Arc::unwrap_or_clone(content()).with_items(ItemCatalog::from_items(vec![potion]));
    let content = Arc::new(content);
    let factory = factory(&content, None);
    let mut t = Harness::with_factory(Store::open_in_memory().unwrap(), content, factory);
    let (alice, now) = (t.account("Alice"), Instant::now());
    let none = Container::new(ContainerKind::Adventure, 0);
    let seed = PlayerSeed::new(alice).with_inventory(Inventory::empty().with(none));
    t.registry.join_hub(&mut t.store, ALICE, seed).unwrap();
    t.place(1, EAST).unwrap();
    stand(&mut t, alice, 1);
    (t.registry.enter_pocket(ALICE, alice, 1, now)).unwrap();
    let drop = LootDrop {
        owner: ALICE,
        at: at(&t, ALICE),
        items: vec![ItemStack::new("item/zq_potion", 1)],
    };
    let world = t.registry.world_of(ALICE).unwrap();
    let left = t.registry.drop_loot(world, drop, now).unwrap();
    let cube = left.waiting[0].clone();
    let events = (t.registry.close_pocket(&mut t.store, alice, 1)).unwrap();
    let told: Vec<&WorldEvent> = events.iter().map(|out| &out.event).collect();
    let shown = told.iter().find_map(|event| match event {
        WorldEvent::LootSpawned(shown) => Some(shown),
        _ => None,
    });
    let shown = shown.expect("it lies outside");
    assert_eq!(
        corner().space_of(shown.at.x as i32, shown.at.z as i32),
        Space::World
    );
    assert_eq!(shown.cube, cube.cube);
    let gone = |event: &&&WorldEvent| matches!(event, WorldEvent::LootGone { cube: gone, .. } if *gone == cube.cube);
    assert_eq!(told.iter().filter(gone).count(), 1);
}
