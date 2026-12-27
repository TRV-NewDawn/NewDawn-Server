//! The cooldowns a player takes from world to world.

use super::*;

/// The cooldowns `messages` start on `own`'s 0x112: each by path with its whole time, the time it
/// has left and its charges.
fn told(messages: &[RawMessage], own: u64) -> Vec<(String, f64, f64, i64)> {
    use libretrv_entity::{Change, ComponentView, Val};
    let patch = |body: Vec<u8>| {
        ComponentView::parse_delta(0x112, &body)
            .unwrap()
            .named_patch(0, 2)
    };
    let entries = deltas(messages, own, 0x112).into_iter().filter_map(patch);
    let entries = entries.flat_map(|patch| patch.entries);
    let started = entries.filter_map(|(path, change)| match change {
        Change::Replace(Val::Obj(entry)) => {
            let number = |field| match entry.get(0, field) {
                Some(Val::F64(number)) => *number,
                other => panic!("not a number: {other:?}"),
            };
            let Some(Val::Int(charges)) = entry.get(0, 6) else {
                panic!("no charges");
            };
            Some((path, number(2), number(5), *charges))
        }
        _ => None,
    });
    started.collect()
}

/// A world change and a login tell the player its running cooldown whole, less the time since, and
/// what it has left once its client has loaded; its begin is refused there. An admin's reset of the
/// profile takes it.
#[test]
fn next_world_tells_running_cooldown() {
    use libretrv_content::tables::{AbilityUses, Prefabs, UseKind, prefab_key};
    let (mut f, _to_alice, _to_bob, item, path) = engine_fixture_with(|path, content| {
        let mut cast = engine_cast(path);
        if let UseKind::SelfCast(own) = &mut cast.kind {
            own.cooldown = 40.0;
        }
        content.abilities = AbilityUses::from_uses([cast]).with_readiness(&Prefabs::default());
    });
    let alice = f.host.members[&SessionId(1)].account;
    let began = Instant::now();
    push(&f, begin(item, 1, &path), began);
    f.host.drain_inbox(&mut f.store, SessionId(1));
    f.host.think(&mut f.store, began);

    for entity in [43, 44] {
        f.host.leave(&mut f.store, SessionId(1));
        std::thread::sleep(Duration::from_millis(50));
        let left = || 40.0 - began.elapsed().as_secs_f64();
        let most = left();
        let (mut to_alice, joined) = f.join(1, alice, entity);
        let told = told(&joined, entity);
        let [(cooled, whole, remaining, 0)] = &told[..] else {
            panic!("{told:?}");
        };
        assert_eq!((cooled, *whole), (&prefab_key(&path), 40.0));
        let between = (left()..=most).contains(remaining);
        assert!(between, "{remaining}, {most} before the join");
        let loaded = pickers::cooldown_changes(&drain(&mut to_alice), entity);
        assert_eq!(loaded, [(cooled.clone(), Some(*remaining), Some(0))]);
        let bar = f.host.ability_bar(SessionId(1)).unwrap();
        push(&f, begin(bar[0].1, 1, &path), Instant::now());
        f.host.drain_inbox(&mut f.store, SessionId(1));
        let spent = protocol::set_combat_energy_local(entity, 90);
        assert!(!drain(&mut to_alice).contains(&spent), "refused");
    }

    f.host.leave(&mut f.store, SessionId(1));
    f.host.discard_unsaved(alice);
    assert_eq!(told(&f.join(1, alice, 45).1, 45), []);
}

/// A class switch does the same before and after a world change: what the class left waited for
/// is gone, and the slots of the one taken cool down, in the next world too.
#[test]
fn class_switch_cools_across_worlds() {
    use libretrv_content::tables::{AbilityUse, UseKind, prefab_key};
    const ULTIMATE: &str = "abilities/zq/ultimate";
    let mut ultimate = AbilityUse {
        slot_type: Some(3),
        ..engine_cast(ULTIMATE)
    };
    if let UseKind::SelfCast(cast) = &mut ultimate.kind {
        cast.cooldown = 40.0;
    }
    let (mut f, mut to_alice, _) = bare_picker_kit_with(vec![ultimate], vec![], |_| {});
    let session = SessionId(1);
    let alice = f.host.members[&session].account;
    f.host
        .purchase_class(&mut f.store, session, "knight")
        .unwrap();
    let change = |f: &mut Fixture, entity| {
        f.host.leave(&mut f.store, session);
        let (reader, joined) = f.join(1, alice, entity);
        let told = told(&joined, entity).into_iter();
        (
            reader,
            told.map(|(path, whole, ..)| (path, whole))
                .collect::<Vec<_>>(),
        )
    };
    // The knight's slots have nothing the engine runs.
    f.host.switch_class(&mut f.store, session, 0).unwrap();
    drain(&mut to_alice);
    let cooled = [(prefab_key(ULTIMATE), 40.0)];
    let (_reader, waits) = change(&mut f, 43);
    assert_eq!(waits, []);
    f.host.switch_class(&mut f.store, session, 16).unwrap();
    let (_reader, waits) = change(&mut f, 44);
    assert_eq!(waits, cooled);
    f.host.switch_class(&mut f.store, session, 0).unwrap();
    let (_reader, waits) = change(&mut f, 45);
    assert_eq!(waits, []);
}
