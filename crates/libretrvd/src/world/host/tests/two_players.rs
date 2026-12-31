//! Two-player features through the world host: a tether group made by invite, its kill credit
//! and its end (`tether`), a private PvP matchmaker pairing two players (`duel`), and a team
//! match seating PvP team mates together (`pvp`).

use libretrv_world::Act;

use super::adventures::{ID, content, pebble_host};
use super::*;

/// The params of the net events named `name` on `entity`'s 0x33A among `messages`.
fn on_tether(messages: &[RawMessage], entity: u64, name: &str) -> Vec<Vec<Param>> {
    (messages.iter())
        .filter_map(|m| wire::WorldNetEvent::from_raw(m).ok())
        .filter(|e| e.entity_id == entity && e.event_name == name)
        .filter(|e| e.event_constant == Some(net_event::TETHER_COMPONENT_ID))
        .map(|e| net_event::parse_params(&e.params.bytes).unwrap())
        .collect()
}

/// Alice invites Bob within reach, Bob accepts: a group led by Alice, each 0x33A shown. A kill of
/// Alice's moves Bob's adventure while he stands near, not once he is far. Carol, declining twice,
/// holds Alice's third invite back; Bob's leave disbands a group of two.
#[test]
fn tether_group_lifecycle() {
    let giver = 900_010_u64;
    let (mut f, mut to_alice) = pebble_host(giver, content());
    let (bob, carol) = (f.account("Bob"), f.account("Carol"));
    let (mut to_bob, _) = f.join(2, bob, 42);
    let (mut to_carol, _) = f.join(3, carol, 43);
    for (session, at) in [(1, 0.0), (2, 3.0), (3, 6.0)] {
        f.step(session, [at, 0.0, 0.0]);
    }
    let (alice_s, bob_s, carol_s) = (SessionId(1), SessionId(2), SessionId(3));
    let subject = i64::try_from(giver).unwrap();
    f.host.request_adventure(&mut f.store, bob_s, ID, subject);
    f.host.track_objective(&mut f.store, bob_s, ID);
    drain(&mut to_alice);
    drain(&mut to_bob);
    drain(&mut to_carol);
    let now = Instant::now();
    let event = |f: &mut Fixture, session, name: &str, params: &[Param]| {
        f.host.tether_event(session, name, params, now);
    };

    // The invite: Bob is offered a group to be made (-1) by Alice's entity.
    event(&mut f, alice_s, "Invite", &[Param::Int64(42)]);
    let offered = on_tether(&drain(&mut to_bob), 42, net_event::ON_INVITED);
    assert_eq!(offered, [vec![Param::Int(-1), Param::Int64(41)]]);
    // The accept: group 0, Alice its leader, both shown to everyone.
    event(&mut f, bob_s, net_event::ON_ACCEPT_INVITATION, &[]);
    assert_eq!(f.host.tether_group(bob_s), Some((0, vec![alice_s, bob_s])));
    let seen = drain(&mut to_carol);
    assert_eq!(deltas(&seen, 41, 0x33A).len(), 1);
    assert_eq!(deltas(&seen, 42, 0x33A).len(), 1);
    drain(&mut to_alice);
    drain(&mut to_bob);

    // Party credit: Alice's kills move Bob's adventure near her, not far away.
    let objectives = |messages: &[RawMessage]| {
        deltas(messages, 42, protocol::objectives::OBJECTIVES_COMPONENT).len()
    };
    let kill = || Act::Killed {
        prefab: "npc/critter".into(),
        tags: vec!["cavecritter".into()],
    };
    f.host.registry.note_act(alice_s, kill());
    f.host.count_acts(&mut f.store);
    assert_eq!(objectives(&drain(&mut to_bob)), 1);
    f.step(2, [90.0, 0.0, 0.0]);
    drain(&mut to_bob);
    f.host.registry.note_act(alice_s, kill());
    f.host.count_acts(&mut f.store);
    assert_eq!(objectives(&drain(&mut to_bob)), 0);
    f.step(2, [3.0, 0.0, 0.0]);

    // Carol declines twice; Alice's third invite is held back (5), each decline told (4).
    for _ in 0..2 {
        event(&mut f, alice_s, "Invite", &[Param::Int64(43)]);
        let offered = on_tether(&drain(&mut to_carol), 43, net_event::ON_INVITED);
        assert_eq!(offered, [vec![Param::Int(0), Param::Int64(41)]]);
        event(&mut f, carol_s, net_event::ON_DECLINE_INVITATION, &[]);
        let told = on_tether(&drain(&mut to_alice), 41, net_event::ON_TETHER_ERROR);
        assert_eq!(told, [vec![Param::Int(4)]]);
    }
    event(&mut f, alice_s, "Invite", &[Param::Int64(43)]);
    assert!(on_tether(&drain(&mut to_carol), 43, net_event::ON_INVITED).is_empty());
    let told = on_tether(&drain(&mut to_alice), 41, net_event::ON_TETHER_ERROR);
    assert_eq!(told, [vec![Param::Int(5)]]);

    // Bob leaves a group of two: disbanded, both shown out of it.
    event(&mut f, bob_s, "Leave", &[Param::Int64(42)]);
    assert_eq!(f.host.tether_group(alice_s), None);
    let seen = drain(&mut to_carol);
    assert_eq!(deltas(&seen, 41, 0x33A).len(), 1);
    assert_eq!(deltas(&seen, 42, 0x33A).len(), 1);
}

/// Crossed invites: Bob's accept makes Alice a leader, which voids Carol's invite to her, so her
/// accept of it changes nothing.
#[test]
fn latecomers_see_tether_group() {
    let mut f = Fixture::start(None);
    let (alice, bob, carol, dave) = (
        f.account("Alice"),
        f.account("Bob"),
        f.account("Carol"),
        f.account("Dave"),
    );
    let (mut to_alice, _) = f.join(1, alice, 41);
    let (_to_bob, _) = f.join(2, bob, 42);
    let (_to_carol, _) = f.join(3, carol, 43);
    for (session, at) in [(1, 0.0), (2, 3.0), (3, 6.0)] {
        f.step(session, [at, 0.0, 0.0]);
    }
    let [alice_s, bob_s, carol_s, dave_s] = [1, 2, 3, 4].map(SessionId);
    let now = Instant::now();
    let event = |f: &mut Fixture, session, name: &str, params: &[Param]| {
        f.host.tether_event(session, name, params, now);
    };

    event(&mut f, alice_s, "Invite", &[Param::Int64(42)]);
    event(&mut f, carol_s, "Invite", &[Param::Int64(41)]);
    event(&mut f, bob_s, net_event::ON_ACCEPT_INVITATION, &[]);
    drain(&mut to_alice);
    event(&mut f, alice_s, net_event::ON_ACCEPT_INVITATION, &[]);
    let group = f.host.tether_group(alice_s);
    assert_eq!(group, Some((0, vec![alice_s, bob_s])));
    assert_eq!(f.host.tether_group(carol_s), None);
    assert!(on_tether(&drain(&mut to_alice), 41, net_event::ON_TETHER_ERROR).is_empty());

    // Dave's join: both members' 0x33A after the spawns.
    let (mut to_dave, direct) = f.join(4, dave, 44);
    assert_eq!(deltas(&direct, 41, 0x33A).len(), 1);
    assert_eq!(deltas(&direct, 42, 0x33A).len(), 1);
    assert!(deltas(&direct, 43, 0x33A).is_empty());
    f.step(4, [6.0, 0.0, 3.0]);
    drain(&mut to_dave);

    event(&mut f, carol_s, "Invite", &[Param::Int64(44)]);
    let offered = on_tether(&drain(&mut to_dave), 44, net_event::ON_INVITED);
    assert_eq!(offered.len(), 1);
    f.host.leave(&mut f.store, carol_s);
    event(&mut f, dave_s, net_event::ON_ACCEPT_INVITATION, &[]);
    assert_eq!(f.host.tether_group(dave_s), None);
    assert!(on_tether(&drain(&mut to_dave), 44, net_event::ON_TETHER_ERROR).is_empty());

    f.host.leave(&mut f.store, alice_s);
    assert_eq!(f.host.tether_group(bob_s), None);
    assert!(!f.host.holds_tethers(f.hub));
}

/// A placed Private 1v1 Deathmatch Queue: Alice's use queues her and a second takes her out,
/// Bob's and hers again fill it, and the last to queue asks for a private match of `dm_2` with
/// the other.
#[test]
fn matchmaker_pairs_two_players() {
    use libretrv_content::tables::{
        ItemCatalog, ItemDef, PlaceableItem, PlaceableItems, PlacementMaterial,
    };
    use libretrv_world::ItemStack;

    const DEVICE: &str = "placeable/matchmaker/pvp/dm_1v1";
    const SPAWN: &str = "placeable/matchmaker/pvp/dm_1v1_interactive";
    let mut content = Arc::unwrap_or_clone(tables::placeholder());
    let items = PlaceableItems {
        items: vec![PlaceableItem {
            path: DEVICE.into(),
            material: PlacementMaterial {
                block_type: 5,
                flags: 0,
                value: 0,
            },
            places: Some(SPAWN.into()),
            record: Vec::new(),
        }],
    };
    content.objects = libretrv_world::ObjectCatalog::from_items(&items, &content.blocks, |_| true);
    let def = ItemDef {
        category: "Building".into(),
        stackable: true,
        ..ItemDef::new(DEVICE)
    };
    content.items = ItemCatalog::from_items(vec![def]).into();
    let mut f = Fixture::start_with_content(None, synthetic(), None, FIRST_ID, Arc::new(content));
    let data = crate::world::content::MinigamesData::builtin();
    let minigames = crate::world::content::Minigames::new(
        data,
        std::path::Path::new("/nonexistent"),
        &Default::default(),
        &[],
    );
    f.host.set_minigames(Some(Arc::new(minigames)));
    let (trips, mut asked) = tokio::sync::mpsc::unbounded_channel();
    f.host.set_trips(trips);
    let (alice, bob) = (f.account("Alice"), f.account("Bob"));
    let (mut to_alice, _) = f.join(1, alice, 41);
    let (mut to_bob, _) = f.join(2, bob, 42);
    f.step(1, [40.0, 0.0, 0.0]);
    f.step(2, [40.0, 0.0, 2.0]);
    let device = [ItemStack::new(DEVICE, 1)];
    let grant = "inventory.grant";
    (f.host)
        .grant_items(&mut f.store, Actor::server(), grant, alice, &device, "test")
        .unwrap();
    let now = Instant::now();
    f.host.build(
        &mut f.store,
        SessionId(1),
        place_object(DEVICE, [105, 85, 66], 0),
        now,
    );
    let subject = objects_in(&drain(&mut to_bob)).0[0].entity as i64;
    drain(&mut to_alice);

    // Alice in and out again: no trip.
    for counter in [7, 8] {
        (f.host).world_interaction(&mut f.store, SessionId(1), subject, counter);
    }
    assert!(asked.try_recv().is_err());
    // Bob in, Alice in: the queue full, Alice's trip with Bob to dm_2.
    (f.host).world_interaction(&mut f.store, SessionId(2), subject, 9);
    assert!(asked.try_recv().is_err());
    (f.host).world_interaction(&mut f.store, SessionId(1), subject, 10);
    let mode = data.pvp.modes.keys().position(|key| key == "dm_2").unwrap();
    let private = crate::travel::Trip {
        account: alice,
        to: crate::travel::Destination::Private {
            mode: u8::try_from(mode).unwrap(),
            with: bob,
        },
    };
    assert_eq!(asked.try_recv().ok(), Some(private));
    // Each use's interaction ends.
    let cancelled = names(&drain(&mut to_alice));
    assert!(cancelled.contains(&"CancelInteractionRPC".to_owned()));
}

/// A team match seats a PvP team's players on one side while it has room. Alice and Bob go on
/// the first team of a match of two a side. Carol, their mate too, goes on the second once the
/// first is full.
#[test]
fn team_match_seats_mates_together() {
    let mut f = Fixture::start(None);
    let minigames = crate::world::content::Minigames::new(
        crate::world::content::MinigamesData::builtin(),
        std::path::Path::new("/nonexistent"),
        &Default::default(),
        &[],
    );
    f.host.set_minigames(Some(Arc::new(minigames)));
    f.host.open_test_match(f.hub, "teamdm_3v3", 4, f.spawn);
    let team = ["Alice", "Bob", "Carol"].map(|name| f.account(name));
    let mut readers = Vec::new();
    for (n, &account) in (1..).zip(&team) {
        let mates = team.iter().copied().filter(|&mate| mate != account);
        let hold = Duration::from_secs(60);
        assert!(f.host.pvp_seat(f.hub, account, mates.collect(), hold));
        readers.push(f.join(n, account, 40 + n).0);
    }
    let teams = [1, 2, 3].map(|n| f.host.pvp_team(SessionId(n)));
    assert_eq!(teams, [Some(11), Some(11), Some(12)]);
}

/// Capture the Flag: Alice brings the middle flag home for 1 point and dies with Bob's team's flag,
/// which goes back to its stand at his touch.
#[test]
fn flags_are_taken_scored_and_returned() {
    let mut f = Fixture::start(None);
    let minigames = crate::world::content::Minigames::new(
        crate::world::content::MinigamesData::builtin(),
        std::path::Path::new("/nonexistent"),
        &Default::default(),
        &[],
    );
    f.host.set_minigames(Some(Arc::new(minigames)));
    f.host.open_test_match(f.hub, "ctf_5v5", 4, f.spawn);
    let (alice, bob) = (f.account("Alice"), f.account("Bob"));
    let (mut to_alice, _) = f.join(1, alice, 41);
    let (mut to_bob, _) = f.join(2, bob, 42);
    let cell = |x: i32| {
        let at = [f.spawn[0] + x as f32, f.spawn[1], f.spawn[2]];
        at.map(|v| v.floor() as i32)
    };
    let (middle, theirs, home) = (cell(4), cell(8), cell(-6));
    let far = cell(60);
    f.host.play_test_flags(
        f.hub,
        &[(10, middle), (12, theirs)],
        &[(11, home), (12, far)],
    );
    let flags = |reader: &mut _| -> Vec<String> {
        let mut said = names(&drain(reader));
        said.retain(|name| name.starts_with("Flag"));
        said
    };
    // Each flag for each player.
    assert_eq!(flags(&mut to_bob), ["FlagSpawned"; 4]);

    f.step(1, [4.0, 0.0, 0.0]);
    assert_eq!(flags(&mut to_bob), ["FlagPickedUp"]);
    f.step(1, [0.0, 0.0, 0.0]);
    f.step(1, [-6.0, 0.0, 0.0]);
    assert_eq!(flags(&mut to_bob), ["FlagCaptured"]);
    assert_eq!(f.host.pvp_score(SessionId(1)), Some(1));

    // Bob's own flag stays at its stand for him.
    f.step(2, [8.0, 0.0, 0.0]);
    f.step(2, [16.0, 0.0, 0.0]);
    assert_eq!(flags(&mut to_bob), Vec::<String>::new());
    f.step(1, [1.0, 0.0, 0.0]);
    f.step(1, [8.0, 0.0, 0.0]);
    f.step(1, [2.0, 0.0, 0.0]);
    f.host.pvp_died(SessionId(1), EntityId(42));
    let dropped = ["FlagPickedUp", "FlagSpawned", "FlagSpawned", "FlagDropped"];
    assert_eq!(flags(&mut to_bob), dropped);
    f.step(2, [9.0, 0.0, 0.0]);
    f.step(2, [2.0, 0.0, 0.0]);
    let mut back = flags(&mut to_bob);
    back.truncate(1);
    assert_eq!(back, ["FlagReturned"]);
    assert_eq!(f.host.pvp_score(SessionId(2)), Some(0));
    drain(&mut to_alice);
}

/// A powerup's box: Alice takes it and holds its item in the first free slot of her bar, the next one
/// takes its place in the next slot, and only the one she holds can be used, once. The box is back
/// after its time and goes to who still stands there.
#[test]
fn powerups_are_taken_swapped_and_used() {
    use crate::protocol::ABILITY_BAR_COMPONENT;
    use libretrv_entity::{Change, UpdateView, Val};

    let mut f = Fixture::start(None);
    let minigames = crate::world::content::Minigames::new(
        crate::world::content::MinigamesData::builtin(),
        std::path::Path::new("/nonexistent"),
        &Default::default(),
        &[],
    );
    f.host.set_minigames(Some(Arc::new(minigames)));
    f.host.open_test_match(f.hub, "dm_2", 4, f.spawn);
    let (alice, bob) = (f.account("Alice"), f.account("Bob"));
    let (mut to_alice, _) = f.join(1, alice, 41);
    let (mut to_bob, _) = f.join(2, bob, 42);
    let cell = |x: i32| {
        let at = [f.spawn[0] + x as f32, f.spawn[1], f.spawn[2]];
        at.map(|v| v.floor() as i32)
    };
    f.host.play_test_powerups(f.hub, &[cell(6), cell(12)]);
    // Each slot of the bars told, with the id of the item it now holds.
    let slots = |messages: &[RawMessage]| -> Vec<(u64, Option<i64>)> {
        let mut told = Vec::new();
        for message in messages {
            let run = message.field(1).and_then(|field| field.value.as_bytes());
            let Some(Ok(update)) = run.map(|run| UpdateView::parse(run)) else {
                continue;
            };
            let bar = update.component(ABILITY_BAR_COMPONENT);
            for (slot, change) in bar
                .and_then(|bar| bar.patch(0, 0))
                .into_iter()
                .flat_map(|p| p.entries)
            {
                let Change::Update(Val::Obj(held)) = change else {
                    continue;
                };
                let id = match held.get(0, 0) {
                    Some(Val::Entity(item)) => Some(item.id),
                    Some(Val::Prefab { id, .. }) => Some(*id),
                    _ => None,
                };
                told.push((slot, id));
            }
        }
        told
    };
    let taken = f.host.taken_slots(SessionId(1)).unwrap();
    let first = (0..).find(|slot| !taken.contains(slot)).unwrap() as u64;
    let second = (first + 1..)
        .find(|&slot| !taken.contains(&(slot as usize)))
        .unwrap();

    f.step(1, [1.0, 0.0, 0.0]);
    drain(&mut to_alice);
    drain(&mut to_bob);
    f.step(1, [6.0, 0.0, 0.0]);
    let own = drain(&mut to_alice);
    assert!(names(&own).contains(&"NotifyPowerupChange".to_owned()));
    let [(slot, Some(old))] = slots(&own)[..] else {
        panic!("{:?}", slots(&own));
    };
    assert_eq!(slot, first);
    let seen = drain(&mut to_bob);
    assert_eq!(slots(&seen), [(first, Some(old))]);
    assert!(!names(&seen).contains(&"NotifyPowerupChange".to_owned()));

    f.step(1, [12.0, 0.0, 0.0]);
    let [(emptied, None), (slot, Some(new))] = slots(&drain(&mut to_alice))[..] else {
        panic!("one slot emptied, the next filled");
    };
    assert_eq!((emptied, slot), (first, second));

    // The replaced item is not hers any more; nor is the new one Bob's.
    assert!(!f.host.use_powerup(SessionId(1), old, 7));
    assert!(!f.host.use_powerup(SessionId(2), new, 7));
    f.host.use_box(&mut f.store, SessionId(1), new, 8);
    let used = drain(&mut to_alice);
    assert_eq!(slots(&used), [(second, None)]);
    assert!(!names(&used).contains(&"CancelInteractionRPC".to_owned()));
    assert!(!f.host.use_powerup(SessionId(1), new, 9));

    let later = Instant::now() + Duration::from_secs(9);
    f.host.follow_powerups(f.hub, later);
    assert_eq!(slots(&drain(&mut to_alice)), [(second, None)]);
    f.host
        .follow_powerups(f.hub, later + Duration::from_secs(2));
    let [(slot, Some(_))] = slots(&drain(&mut to_alice))[..] else {
        panic!("the box came back where she stands");
    };
    assert_eq!(slot, first);

    // A dead player neither takes nor uses one.
    f.host.pvp_died(SessionId(2), EntityId(41));
    drain(&mut to_bob);
    f.step(2, [6.0, 0.0, 0.0]);
    assert_eq!(slots(&drain(&mut to_bob)), []);
}

/// A death no player dealt costs a lone player a point.
#[test]
fn an_undealt_death_costs_a_point() {
    let mut f = Fixture::start(None);
    let minigames = crate::world::content::Minigames::new(
        crate::world::content::MinigamesData::builtin(),
        std::path::Path::new("/nonexistent"),
        &Default::default(),
        &[],
    );
    f.host.set_minigames(Some(Arc::new(minigames)));
    f.host.open_test_match(f.hub, "dm_2", 4, f.spawn);
    let (alice, bob) = (f.account("Alice"), f.account("Bob"));
    let (_to_alice, _) = f.join(1, alice, 41);
    let (_to_bob, _) = f.join(2, bob, 42);
    f.host.play_test_powerups(f.hub, &[]);
    f.host.pvp_died(SessionId(1), EntityId(0));
    assert_eq!(f.host.pvp_score(SessionId(1)), Some(-1));
    assert_eq!(f.host.pvp_score(SessionId(2)), Some(0));
}

/// Capture the Flag ends at the capture that reaches the points that win.
#[test]
fn a_capture_wins_the_match() {
    let mut f = Fixture::start(None);
    let minigames = crate::world::content::Minigames::new(
        crate::world::content::MinigamesData::builtin(),
        std::path::Path::new("/nonexistent"),
        &Default::default(),
        &[],
    );
    f.host.set_minigames(Some(Arc::new(minigames)));
    f.host.open_test_match(f.hub, "ctf_5v5", 4, f.spawn);
    f.host.win_test_match_at(f.hub, 2);
    let (alice, bob) = (f.account("Alice"), f.account("Bob"));
    let (_to_alice, _) = f.join(1, alice, 41);
    let (mut to_bob, _) = f.join(2, bob, 42);
    let cell = |x: i32| {
        let at = [f.spawn[0] + x as f32, f.spawn[1], f.spawn[2]];
        at.map(|v| v.floor() as i32)
    };
    let (theirs, middle, home) = (cell(8), cell(4), cell(-6));
    f.host
        .play_test_flags(f.hub, &[(10, middle), (12, theirs)], &[(11, home)]);
    let won = |reader: &mut _| names(&drain(reader)).contains(&"TeamVictory".to_owned());
    for x in [4.0, 0.0, -6.0] {
        f.step(1, [x, 0.0, 0.0]);
    }
    assert_eq!(f.host.pvp_score(SessionId(1)), Some(1));
    assert!(!won(&mut to_bob), "one point does not win");
    for x in [0.0, 8.0, 0.0, -6.0] {
        f.step(1, [x, 0.0, 0.0]);
    }
    assert!(won(&mut to_bob), "four points do");
    for x in [0.0, 8.0, 0.0, -6.0] {
        f.step(1, [x, 0.0, 0.0]);
    }
    assert!(!won(&mut to_bob), "a match is won once");
}

/// The only player of the first team leaves at 0 to 0: the one who stayed wins.
#[test]
fn a_left_team_does_not_win() {
    let mut f = Fixture::start(None);
    let minigames = crate::world::content::Minigames::new(
        crate::world::content::MinigamesData::builtin(),
        std::path::Path::new("/nonexistent"),
        &Default::default(),
        &[],
    );
    f.host.set_minigames(Some(Arc::new(minigames)));
    f.host.open_test_match(f.hub, "ctf_5v5", 4, f.spawn);
    let (alice, bob) = (f.account("Alice"), f.account("Bob"));
    let (_to_alice, _) = f.join(1, alice, 41);
    let (mut to_bob, _) = f.join(2, bob, 42);
    f.host.play_test_flags(f.hub, &[], &[]);
    let stayed = f.host.pvp_team(SessionId(2)).unwrap();
    assert_ne!(f.host.pvp_team(SessionId(1)), Some(stayed));
    drain(&mut to_bob);
    f.host.pvp_left(SessionId(1));
    let won: Vec<_> = (drain(&mut to_bob).iter())
        .filter_map(|m| wire::WorldNetEvent::from_raw(m).ok())
        .filter(|e| e.event_name == "TeamVictory")
        .map(|e| net_event::parse_params(&e.params.bytes).unwrap())
        .collect();
    assert!(!won.is_empty());
    assert!(won.iter().all(|params| params[0] == Param::Int64(stayed)));
}

/// A free-for-all's end names the winner's own team as the recorded 1v1's did, and tells every player's
/// row its place, from the winner's 1.
#[test]
fn free_for_alls_end_places_its_players() {
    use crate::protocol::minigames::{SCOREBOARD_COMPONENT, row_key};
    use libretrv_entity::{Change, UpdateView, Val};

    let mut f = Fixture::start(None);
    let minigames = crate::world::content::Minigames::new(
        crate::world::content::MinigamesData::builtin(),
        std::path::Path::new("/nonexistent"),
        &Default::default(),
        &[],
    );
    f.host.set_minigames(Some(Arc::new(minigames)));
    f.host.open_test_match(f.hub, "dm_2", 3, f.spawn);
    let players = ["Alice", "Bob", "Carol"].map(|name| f.account(name));
    let mut readers = Vec::new();
    for (n, &account) in (1..).zip(&players) {
        readers.push(f.join(n, account, 40 + n).0);
    }
    drain(&mut readers[0]);
    f.host.end_test_match(f.hub);
    let ended = drain(&mut readers[0]);
    let won: Vec<_> = (ended.iter())
        .filter_map(|m| wire::WorldNetEvent::from_raw(m).ok())
        .filter(|e| e.event_name.ends_with("Victory"))
        .map(|e| {
            (
                e.event_name,
                net_event::parse_params(&e.params.bytes).unwrap(),
            )
        })
        .collect();
    let first = ("TeamVictory".to_owned(), vec![Param::Int64(21)]);
    assert_eq!(won, [first.clone(), first.clone(), first]);
    let mut places = BTreeMap::new();
    for message in ended {
        let Some(run) = message.field(1).and_then(|field| field.value.as_bytes()) else {
            continue;
        };
        let Ok(update) = UpdateView::parse(run) else {
            continue;
        };
        let board = update.component(SCOREBOARD_COMPONENT);
        let Some(rows) = board.and_then(|board| board.patch(0, 4)) else {
            continue;
        };
        for (key, change) in rows.entries {
            if let Change::Update(Val::Obj(row)) = change {
                places.insert(key, row.get(0, 26).cloned());
            }
        }
    }
    let want = [1, 2, 3].map(|place| Some(Val::Int(place)));
    let want = (players.iter().map(|account| row_key(account.0))).zip(want);
    assert_eq!(places, want.collect());
}
