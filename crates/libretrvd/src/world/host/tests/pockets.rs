//! Pockets through the world host (`libretrv_world::pockets`): a move into another space is
//! answered with where its player is and is no strike, a crossing tells who sees whom, and no
//! portal leads in.

use super::hub_dressing::teleport_of;
use super::*;
use libretrv_admin::PocketAction;
use libretrv_content::tables::PortalBook;
use libretrv_world::pockets::Corner;

use crate::world::content::CapturedPlot;

const BLUE: &str = "placeable/portal/linked_blue_interactive";
const ORIGIN: [i32; 2] = [96, 64];
const FLOOR: i32 = 41;

/// A streamed hub of one lot, Alice's cornerstone on it and her slot 1 in a pocket, Bob and Carol
/// beside: the outboxes and the pocket's lot.
fn pocketed() -> (Fixture, AccountId, [OutboxReader; 3], [i32; 2]) {
    let mut content = Arc::unwrap_or_clone(tables::placeholder());
    let linked = [(BLUE.to_owned(), 1)];
    content.portals = PortalBook::from_portals(Vec::<(String, _)>::new()).with_linked(linked);
    let plot = CapturedPlot {
        spec: libretrv_world::PlotSpec {
            origin: ORIGIN,
            floor: FLOOR,
            facing: 0,
        },
        sign: None,
        claimed: false,
    };
    let (entry, _) = synthetic().with_plots(&[plot]);
    let model = columns::HubModel::from_entry(&columns::tests::sample_entry()).unwrap();
    let block_entities = model.block_entities();
    let terrain = model.terrain(&content.blocks).unwrap();
    let map = Some(MapStream {
        terrain,
        block_entities,
        settings: Some(MapStreamSettings::default()),
        objects: Vec::new(),
    });
    let mut f =
        Fixture::start_with_content(map, Arc::new(entry), None, FIRST_ID, Arc::new(content));
    f.host.set_stream_pacing(StreamPacing::SERVED);
    let accounts = ["Alice", "Bob", "Carol"].map(|name| f.account(name));
    let mut outboxes = [(1, 41), (2, 42), (3, 43)]
        .map(|(session, entity)| f.join(session, accounts[session as usize - 1], entity).0);
    for session in 1..=3 {
        f.step(session, [4.0, 0.0, 2.0 * session as f32]);
    }
    let hub = f.host.registry().instance(f.hub).unwrap();
    let id = hub.plots().next().unwrap().id;
    f.host.claim_plot(&mut f.store, SessionId(1), id).unwrap();
    let now = Instant::now();
    f.host.think(&mut f.store, now + Duration::from_secs(30));
    let place = (f.host.registry).stand_pocket(&mut f.store, accounts[0], 1, now);
    let place = place.unwrap();
    let bounds = f.host.registry().instance(f.hub).unwrap().config().bounds;
    let lot = Corner::of(&bounds).unwrap().lot(place);
    outboxes.iter_mut().for_each(|to| _ = drain(to));
    (f, accounts[0], outboxes, lot)
}

/// `session`'s player taken into Alice's pocket as an admin's command does it.
fn enter(f: &mut Fixture, session: u64, owner: AccountId) -> [f32; 3] {
    let session = SessionId(session);
    let entered = (f.host.registry).enter_pocket(session, owner, 1, Instant::now());
    let (to, events) = entered.unwrap();
    let to = to.to_array();
    f.host.route(events, None);
    f.host.send_burst(session, to);
    to
}

fn place(f: &Fixture, session: u64) -> [f32; 3] {
    let at = f.host.registry().place_of(SessionId(session));
    at.unwrap().to_array()
}

/// `session`'s `MovementUpdate` to `to`, arrived `ms` after its client was last sent somewhere.
fn moves(f: &mut Fixture, session: u64, to: [f32; 3], ms: u64) {
    let gate = TickGate::default();
    let mut tick = gate.tick(SessionId(session), &update(to)).unwrap();
    let sent = f.host.members[&SessionId(session)].moves.sent;
    tick.arrived = sent.unwrap_or(tick.arrived) + Duration::from_millis(ms);
    f.host.tick(tick);
}

/// Where the `TeleportTo`s among `messages` lead.
fn teleports(messages: &[RawMessage]) -> Vec<[f32; 3]> {
    let each = messages.iter().map(std::slice::from_ref);
    each.filter_map(teleport_of).collect()
}

#[test]
fn a_move_into_another_space_is_sent_back() {
    let (mut f, _, [_, mut to_bob, mut to_carol], lot) = pocketed();
    let stood = place(&f, 2);
    let into = [lot[0] as f32 + 8.5, 60.0, lot[1] as f32 + 8.5];
    moves(&mut f, 2, into, 0);
    assert_eq!(teleports(&drain(&mut to_bob)), [stood]);
    // Those on their way are passed over, one that goes on is told again, always.
    for _ in 0..3 {
        for after in [100, 1900] {
            moves(&mut f, 2, into, after);
            assert!(drain(&mut to_bob).is_empty());
        }
        moves(&mut f, 2, into, 2100);
        assert_eq!(teleports(&drain(&mut to_bob)), [stood]);
    }
    assert_eq!(place(&f, 2), stood);
    assert_eq!(f.host.move_strikes(SessionId(2)), 0);
    assert!(drain(&mut to_carol).is_empty(), "nobody saw him move");
    let near = [stood[0] + 1.0, stood[1], stood[2]];
    moves(&mut f, 2, near, 200);
    assert_eq!(place(&f, 2), near);
    assert_eq!(f.host.move_strikes(SessionId(2)), 0);
}

#[test]
fn a_crossing_is_told_and_no_strike() {
    let (mut f, alice, [mut to_alice, mut to_bob, mut to_carol], lot) = pocketed();
    let stood = place(&f, 1);
    drain_frames(f.maps.get_mut(&1).unwrap());
    let inside = enter(&mut f, 1, alice);
    let columns = drain_frames(f.maps.get_mut(&1).unwrap());
    let columns = (columns.iter().flatten()).map(|m| wire::WorldMapData::from_raw(m).unwrap());
    let mut at = columns.map(|column| [column.x, column.z].map(Option::unwrap_or_default));
    assert!(at.any(|at| at == lot));
    // Its plot stands there, hers.
    assert!(spawned(&drain(&mut to_alice), protocol::PLOT_PREFAB) == 1);
    for to in [&mut to_bob, &mut to_carol] {
        let left: Vec<_> = (drain(to).iter())
            .filter_map(reading::parse_player_removed)
            .collect();
        assert_eq!(left, [41]);
    }
    // What her client sent before it heard counts for nothing; what it sends from there does.
    moves(&mut f, 1, stood, 300);
    assert_eq!(place(&f, 1), inside);
    assert!(teleports(&drain(&mut to_alice)).is_empty());
    let on = [inside[0] + 2.0, inside[1], inside[2] + 2.0];
    f.moved(1, on);
    assert_eq!(place(&f, 1), on);
    assert_eq!(f.host.move_strikes(SessionId(1)), 0);
    assert!(drain(&mut to_bob).is_empty() && drain(&mut to_carol).is_empty());
    // A login within ten minutes goes to where she went in.
    assert_eq!(f.host.position_of(SessionId(1)), Some(stood));

    // Bob comes too: he is shown her and then sees her go; Carol sees neither.
    enter(&mut f, 2, alice);
    assert_eq!(arrivals(&drain(&mut to_bob)), 1);
    drain(&mut to_carol);
    drain(&mut to_alice);
    f.moved(1, [on[0] + 3.0, on[1], on[2]]);
    assert!(!drain(&mut to_bob).is_empty());
    assert!(drain(&mut to_carol).is_empty());
    let bob = f.host.members[&SessionId(2)].entity;
    assert!(f.host.shown_to(bob.0, SessionId(1)) && !f.host.shown_to(bob.0, SessionId(3)));

    // Any teleport of the server's leads out: she is seen again.
    drain(&mut to_carol);
    let spawn = f.spawn;
    assert!(f.host.teleport(alice, spawn));
    assert_eq!(place(&f, 1), spawn);
    assert_eq!(arrivals(&drain(&mut to_carol)), 1);
    f.moved(1, [spawn[0] + 1.0, spawn[1], spawn[2]]);
    assert_eq!(f.host.move_strikes(SessionId(1)), 0);

    // None leads in.
    let entity = 43;
    let carol = f.host.members[&SessionId(3)].account;
    let stood = place(&f, 3);
    assert!(f.host.teleport(carol, inside));
    assert_eq!(
        teleports(&drain(&mut to_carol)),
        [inside, stood],
        "{entity}"
    );
    assert_eq!(place(&f, 3), stood);
}

/// How many entities of the prefab `path` `messages` spawn.
fn spawned(messages: &[RawMessage], path: &str) -> usize {
    let shown = messages.iter().filter_map(reading::parse_object_spawn);
    shown
        .filter(|shown| shown.asset_path.as_deref() == Some(path))
        .count()
}

/// How many players `messages` show.
fn arrivals(messages: &[RawMessage]) -> usize {
    let full = |message: &&RawMessage| message.type_id == wire::WorldPlayerFullData::TYPE_ID;
    messages.iter().filter(full).count()
}

/// Linked portals pair within one space: those of a pocket with each other, those outside too.
#[test]
fn linked_portals_stay_in_their_space() {
    let (mut f, alice, _, lot) = pocketed();
    let put = |f: &mut Fixture, cell: [i32; 3]| {
        let cell = build::block_pos(cell);
        let placed = (f.host.registry).place_object(&mut f.store, SessionId(1), BLUE, cell, 0);
        let entity = placed.unwrap().object.entity.unwrap();
        let at = protocol::placed_object_position(cell.to_array());
        (i64::try_from(entity.0).unwrap(), at)
    };
    let (home, _) = put(&mut f, [ORIGIN[0] + 3, FLOOR, ORIGIN[1] + 3]);
    enter(&mut f, 1, alice);
    let floor = place(&f, 1)[1] as i32;
    let (one, at_one) = put(&mut f, [lot[0] + 3, floor, lot[1] + 3]);
    let leads = |f: &Fixture, portal| f.host.linked_portal(SessionId(1), portal);
    assert_eq!((leads(&f, home), leads(&f, one)), (None, None));
    let (two, at_two) = put(&mut f, [lot[0] + 9, floor, lot[1] + 9]);
    assert_eq!(leads(&f, home), None);
    assert_eq!(leads(&f, one), Some(at_two));
    assert_eq!(leads(&f, two), Some(at_one));
}

/// An admin stands a player's other slots, takes it into one to build there, which goes into that
/// slot alone, and out again to where it was.
#[test]
fn an_admin_takes_a_player_to_build_in_its_slot() {
    let (mut f, alice, [mut to_alice, _, mut to_carol], _) = pocketed();
    let stood = place(&f, 1);
    let act = |f: &mut Fixture, action, slot| {
        let done = f.host.pocket(&mut f.store, (alice, alice), action, slot);
        let done = done.unwrap();
        (done.home, done.pockets)
    };
    assert_eq!(act(&mut f, PocketAction::Show, None), (Some(0), vec![1]));
    let all = (Some(0), vec![1, 2, 3, 4]);
    assert_eq!(act(&mut f, PocketAction::Stand, None), all);
    drain(&mut to_carol);
    assert_eq!(act(&mut f, PocketAction::Enter, Some(3)), all);
    let inside = place(&f, 1);
    assert_eq!(teleports(&drain(&mut to_alice)), [inside]);
    f.moved(1, inside);
    // Her map tells her what she holds no more; Carol hears nothing of what she builds.
    drain_frames(f.maps.get_mut(&1).unwrap());
    drain_frames(f.maps.get_mut(&3).unwrap());
    let floor = inside.map(|v| v.floor() as i32);
    let dug = [floor[0], floor[1] - 1, floor[2] + 2];
    let request = BuildRequest::Destroy { pos: dug };
    let now = Instant::now();
    f.host.build(&mut f.store, SessionId(1), request, now);
    let hub = f.host.registry().instance(f.hub).unwrap();
    let cell = build::block_pos(dug);
    assert!(hub.block_at(cell).is_air());
    let build = hub.cornerstone_at(cell).unwrap();
    assert_eq!((build.owner, build.slot, build.blocks), (alice, 3, 1));
    assert_eq!(hub.cornerstone(alice).unwrap().blocks, 0);
    let seen = |f: &mut Fixture, session| drain_frames(f.maps.get_mut(&session).unwrap()).len();
    assert!(seen(&mut f, 1) > 0 && seen(&mut f, 3) == 0);

    assert_eq!(act(&mut f, PocketAction::Leave, None), all);
    assert_eq!(teleports(&drain(&mut to_alice)), [stood]);
    assert_eq!(place(&f, 1), stood);
    let less = (Some(0), vec![1, 2, 4]);
    assert_eq!(act(&mut f, PocketAction::Close, Some(3)), less);
    let rows = |f: &mut Fixture, slot| {
        let row = f.store.cornerstones().latest(alice, slot).unwrap();
        row.is_some()
    };
    assert_eq!([0, 1, 2, 3, 4].map(|slot| rows(&mut f, slot)), {
        [false, false, false, true, false]
    });
    assert_eq!(act(&mut f, PocketAction::Close, None), (Some(0), vec![]));
    assert_eq!(act(&mut f, PocketAction::Leave, None), (Some(0), vec![]));
    assert!(
        teleports(&drain(&mut to_alice)).is_empty(),
        "she is in none"
    );
}
