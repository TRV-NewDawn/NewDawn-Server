//! The Rally Blade in the world host (`super::super::rally_blade`).

use super::*;
use libretrv_world::ObjectSpec;

/// The blade's key let go early takes its player to another one of the world, or says that there is
/// none to be found. Held for a second it switches whether the others' blades find its player,
/// told to it in the original's words and to everybody in its entity.
#[test]
fn blade_takes_to_a_player_who_may_be_found() {
    let mut f = Fixture::new();
    let (alice, bob) = (f.account("Alice"), f.account("Bob"));
    let (mut to_alice, _) = f.join(1, alice, 41);
    let blade = ObjectSpec {
        path: "placeable/friendstone_interactive".into(),
        cell: BlockPos::new(60, 85, 60),
        rotation: 0,
        tilt: 0,
    };
    let stood = f.host.registry.stand_object(&mut f.store, f.hub, &blade);
    f.host.route(stood, None);
    let hub = f.host.registry().instance(f.hub).unwrap();
    let blade = (hub.objects()).find(|object| object.path == blade.path);
    let blade = blade.unwrap().entity.unwrap().0.cast_signed();
    // The key pressed, or `held` for more than a second, and the world's tick after it.
    let press = |f: &mut Fixture, session, held: bool, counter| {
        let session = SessionId(session);
        (f.host).world_interaction(&mut f.store, session, blade, counter);
        if !held {
            f.host.end_key(&mut f.store, session, counter);
        }
        let ms = if held { 1100 } else { 400 };
        let after = Instant::now() + Duration::from_millis(ms);
        f.host.think(&mut f.store, after);
        f.host.end_key(&mut f.store, session, counter);
    };
    // The events among `messages`, an ability's by its own name.
    let said = |messages: &[RawMessage]| -> Vec<(String, Vec<Param>)> {
        let events = messages
            .iter()
            .filter_map(|m| wire::WorldNetEvent::from_raw(m).ok());
        let events = events.filter_map(|event| {
            let params = net_event::parse_params(&event.params.bytes).unwrap();
            match (event.event_name.as_str(), &params[..]) {
                ("TeleportTo", _) => Some((event.event_name, params)),
                ("ReceiveItemRPC", [_, name, Param::Int(238), payload]) => {
                    let text = |param: &Param| param.as_text().unwrap().to_vec();
                    let (name, mut payload) = (text(name), text(payload));
                    assert_eq!(payload.pop(), Some(0));
                    let name = String::from_utf8(name).unwrap();
                    Some((name, net_event::parse_params(&payload).unwrap()))
                }
                _ => None,
            }
        });
        events.collect()
    };
    let none = ("OnNoTargetsFound".to_owned(), Vec::new());
    let switched = |on| ("OnActiveChanged".to_owned(), vec![Param::Uint(on)]);

    drain(&mut to_alice);
    press(&mut f, 1, false, 1);
    assert_eq!(said(&drain(&mut to_alice)), std::slice::from_ref(&none));

    let (mut to_bob, _) = f.join(2, bob, 42);
    f.step(2, [30.0, 0.0, 0.0]);
    drain(&mut to_alice);
    press(&mut f, 1, false, 2);
    let told = said(&drain(&mut to_alice));
    let to = [f.spawn[0] + 30.0, f.spawn[1], f.spawn[2]];
    assert_eq!(
        told,
        [(
            "TeleportTo".to_owned(),
            vec![Param::Vec3f(to), Param::F32(0.0)]
        )]
    );

    // Bob holds the key: his blade is off for Alice, and on again.
    drain(&mut to_bob);
    press(&mut f, 2, true, 3);
    assert_eq!(said(&drain(&mut to_bob)), [switched(0)]);
    assert!(f.host.members[&SessionId(2)].flags.unfindable);
    press(&mut f, 1, false, 4);
    assert_eq!(said(&drain(&mut to_alice)), [none]);
    press(&mut f, 2, true, 5);
    assert_eq!(said(&drain(&mut to_bob)), [switched(1)]);
    assert!(!f.host.members[&SessionId(2)].flags.unfindable);
}
