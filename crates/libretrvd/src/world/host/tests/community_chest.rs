//! The community chest.

use super::*;

/// A community chest is shared and shown to a newcomer with what it holds.
#[test]
fn chest_shows_shared_contents() {
    use libretrv_content::tables::{ItemCatalog, ItemDef};
    use libretrv_world::chests::ChestMove;
    use libretrv_world::inventory::ContainerKind;

    const POTION: &str = "item/zq_potion";
    let items = ItemCatalog::from_items(vec![ItemDef {
        category: "Items".into(),
        stackable: true,
        ..ItemDef::new(POTION)
    }]);
    let content = Arc::new(Arc::unwrap_or_clone(tables::placeholder()).with_items(items));
    let entry = Arc::new(HubEntry::synthetic(None).unwrap());
    let mut f = Fixture::start_with_content(None, entry, None, FIRST_ID, content);
    let (alice, bob, carol) = (f.account("Alice"), f.account("Bob"), f.account("Carol"));
    let (mut to_alice, _) = f.join(1, alice, 41);
    let (mut to_bob, _) = f.join(2, bob, 42);
    f.step(1, [40.0, 0.0, 0.0]);
    f.step(2, [40.0, 0.0, 2.0]);
    drain(&mut to_alice);
    drain(&mut to_bob);
    let now = Instant::now();
    let chest_item = tables::PLACEHOLDER_OBJECTS[2].0;
    let cell = [f.spawn[0] as i32 + 41, 85, f.spawn[2] as i32];
    f.host.build(
        &mut f.store,
        SessionId(1),
        place_object(chest_item, cell, 0),
        now,
    );
    let (spawns, _) = objects_in(&drain(&mut to_alice));
    let chest = EntityId(spawns[0].entity);
    drain(&mut to_bob);
    f.host
        .grant_items(
            &mut f.store,
            Actor::server(),
            "inventory.grant",
            alice,
            &[libretrv_world::ItemStack::new(POTION, 5)],
            "test",
        )
        .unwrap();
    drain(&mut to_alice);
    let chest_updates = |frames: &[Vec<RawMessage>]| -> usize {
        frames
            .iter()
            .flatten()
            .filter(|m| m.type_id == wire::WorldEntityUpdate::TYPE_ID)
            .filter(|m| m.field(0).and_then(|f| f.value.as_int()) == Some(i128::from(chest.0)))
            .count()
    };
    f.host
        .chest_move(
            &mut f.store,
            SessionId(1),
            chest,
            ChestMove::Deposit {
                from: ContainerKind::Adventure,
                at: 0,
                count: 3,
                target: None,
            },
            now,
        )
        .unwrap();
    assert_eq!(chest_updates(&drain_frames(&mut to_alice)), 1);
    assert_eq!(chest_updates(&drain_frames(&mut to_bob)), 1);
    f.host
        .chest_move(
            &mut f.store,
            SessionId(2),
            chest,
            ChestMove::Withdraw {
                at: 0,
                count: 1,
                // A right click: to its category's bag.
                to: None,
                target: None,
            },
            now,
        )
        .unwrap();
    assert_eq!(
        f.host
            .registry()
            .inventory(SessionId(2))
            .unwrap()
            .count_of(POTION),
        1
    );
    drain(&mut to_alice);
    // A refused move changes nothing and tells nobody.
    assert!(
        f.host
            .chest_move(
                &mut f.store,
                SessionId(2),
                chest,
                ChestMove::Withdraw {
                    at: 5,
                    count: 1,
                    to: Some(ContainerKind::Adventure),
                    target: None,
                },
                now,
            )
            .is_err()
    );
    assert!(drain(&mut to_alice).is_empty());
    // Carol is shown the chest holding its two potions: its ServiceInventory (0x822).
    let (_, direct) = f.join(3, carol, 43);
    let shown = direct
        .iter()
        .find(|m| {
            m.type_id == wire::WorldSpawnEntity::TYPE_ID
                && m.field(0).and_then(|f| f.value.as_int()) == Some(i128::from(chest.0))
        })
        .expect("the chest's spawn");
    let run = shown.field(1).unwrap().value.as_bytes().unwrap();
    let held = libretrv_entity::UpdateView::parse(run)
        .unwrap()
        .component(0x822)
        .map(|c| c.body().to_vec())
        .expect("its ServiceInventory");
    let held = libretrv_entity::ComponentView::parse(0x822, &held).unwrap();
    let Some(libretrv_entity::Val::List(slots)) = held.get(0, 0) else {
        panic!("its slots");
    };
    assert_eq!(slots.len(), tables::placeholder().chest_slots());
    // Its interaction stands; another world entity's is cancelled for the player and the others.
    drain(&mut to_alice);
    drain(&mut to_bob);
    f.host.world_interaction(
        &mut f.store,
        SessionId(1),
        i64::try_from(chest.0).unwrap(),
        7,
    );
    assert!(drain(&mut to_alice).is_empty());
    f.host
        .world_interaction(&mut f.store, SessionId(1), 99_999, 8);
    let cancel = protocol::cancel_interaction(41, 8);
    assert_eq!(drain(&mut to_alice), std::slice::from_ref(&cancel));
    assert_eq!(drain(&mut to_bob), [cancel]);
}

/// A community chest is used through the `gmworldinventory` service.
#[test]
fn chest_uses_chest_service() {
    use libretrv_content::tables::{ItemCatalog, ItemDef};
    use libretrv_world::chests::ChestMove;
    use libretrv_world::inventory::ContainerKind;

    const POTION: &str = "item/zq_potion";
    const SERVICE: u64 = 35;
    let items = ItemCatalog::from_items(vec![ItemDef {
        category: "Items".into(),
        stackable: true,
        ..ItemDef::new(POTION)
    }]);
    let content = Arc::new(Arc::unwrap_or_clone(tables::placeholder()).with_items(items));
    let entry = Arc::new(
        HubEntry::synthetic(None)
            .unwrap()
            .with_service(SERVICE, "gmworldinventory"),
    );
    let mut f = Fixture::start_with_content(None, entry, None, FIRST_ID, content);
    let (alice, bob) = (f.account("Alice"), f.account("Bob"));
    let (mut to_alice, _) = f.join(1, alice, 41);
    let (mut to_bob, _) = f.join(2, bob, 42);
    f.step(1, [40.0, 0.0, 0.0]);
    f.step(2, [40.0, 0.0, 2.0]);
    drain(&mut to_alice);
    drain(&mut to_bob);
    let now = Instant::now();
    let cell = [f.spawn[0] as i32 + 41, 85, f.spawn[2] as i32];
    f.host.build(
        &mut f.store,
        SessionId(1),
        place_object(tables::PLACEHOLDER_OBJECTS[2].0, cell, 0),
        now,
    );
    let (spawns, _) = objects_in(&drain(&mut to_alice));
    let chest = spawns[0].entity;
    drain(&mut to_bob);
    f.host
        .grant_items(
            &mut f.store,
            Actor::server(),
            "inventory.grant",
            alice,
            &[libretrv_world::ItemStack::new(POTION, 5)],
            "test",
        )
        .unwrap();
    drain(&mut to_alice);
    let service_slots = |frames: &[RawMessage]| -> Vec<usize> {
        frames
            .iter()
            .filter(|m| m.type_id == wire::WorldEntityUpdate::TYPE_ID)
            .filter(|m| m.field(0).and_then(|f| f.value.as_int()) == Some(i128::from(SERVICE)))
            .filter_map(|m| {
                let run = m.field(1)?.value.as_bytes()?;
                let update = libretrv_entity::UpdateView::parse(run).ok()?;
                let body = update.component(0x822)?.body().to_vec();
                Some(body.len())
            })
            .collect()
    };
    let deposit = ChestMove::Deposit {
        from: ContainerKind::Adventure,
        at: 0,
        count: 3,
        target: None,
    };
    // Nothing open: a move naming the service is refused.
    assert!(
        f.host
            .chest_move(&mut f.store, SessionId(1), EntityId(SERVICE), deposit, now)
            .is_err()
    );
    // Opening the chest shows its slots in the service's ServiceInventory.
    f.host
        .world_interaction(&mut f.store, SessionId(1), i64::try_from(chest).unwrap(), 7);
    assert_eq!(service_slots(&drain(&mut to_alice)).len(), 1);
    // A deposit naming the service goes to the open chest; only Alice, who has it open, is told.
    f.host
        .chest_move(&mut f.store, SessionId(1), EntityId(SERVICE), deposit, now)
        .unwrap();
    assert_eq!(service_slots(&drain(&mut to_alice)).len(), 1);
    assert!(service_slots(&drain(&mut to_bob)).is_empty());
    // Bob opens it, sees it, and takes one out through the service.
    f.host
        .world_interaction(&mut f.store, SessionId(2), i64::try_from(chest).unwrap(), 9);
    assert_eq!(service_slots(&drain(&mut to_bob)).len(), 1);
    let (_, held) = f
        .host
        .registry
        .chest(&mut f.store, SessionId(2), EntityId(chest))
        .unwrap()
        .unwrap();
    assert_eq!(held.get(0).map(|slot| slot.count), Some(3));
    f.host
        .chest_move(
            &mut f.store,
            SessionId(2),
            EntityId(SERVICE),
            ChestMove::Withdraw {
                at: 0,
                count: 1,
                to: Some(ContainerKind::Adventure),
                target: None,
            },
            now,
        )
        .unwrap();
    assert_eq!(service_slots(&drain(&mut to_alice)).len(), 1);
    assert_eq!(service_slots(&drain(&mut to_bob)).len(), 1);
}

/// The server's own chest stands in the hub for everybody, and what it holds is kept apart from the
/// hub.
#[test]
fn the_hub_stands_one_for_everybody() {
    use libretrv_content::tables::{ItemCatalog, ItemDef};
    use libretrv_world::chests::{COMMUNITY_CHESTS, ChestError, ChestMove};
    use libretrv_world::inventory::ContainerKind;

    const POTION: &str = "item/zq_potion";
    const SERVICE: u64 = 35;
    let items = ItemCatalog::from_items(vec![ItemDef {
        category: "Items".into(),
        stackable: true,
        ..ItemDef::new(POTION)
    }]);
    let content = Arc::new(Arc::unwrap_or_clone(tables::placeholder()).with_items(items));
    let entry = HubEntry::synthetic(None).unwrap();
    let entry = Arc::new(entry.with_service(SERVICE, "gmworldinventory"));
    let mut f = Fixture::start_with_content(None, entry, None, FIRST_ID, content);
    f.host.set_commons_takes(2);
    // Something beside its place does not send it elsewhere.
    let at = (f.host.registry().content().data.tuning().commons).at;
    let own = f.host.on_ground(f.hub, at);
    let beside = libretrv_world::ObjectSpec {
        path: "npc/zq_vendor".to_owned(),
        cell: BlockPos::new(own.x + 1, own.y, own.z),
        rotation: 0,
        tilt: 0,
    };
    (f.host.registry).stand_object(&mut f.store, f.hub, &beside);
    f.host.follow_commons(&mut f.store);
    f.host.follow_commons(&mut f.store);
    let chests = |f: &Fixture| -> Vec<(Option<EntityId>, BlockPos)> {
        let instance = f.host.registry().instance(f.hub).unwrap();
        (instance.objects())
            .filter(|object| object.path == COMMUNITY_CHESTS[0])
            .map(|object| (object.entity, object.cell))
            .collect()
    };
    assert_eq!(chests(&f).len(), 1);
    let (alice, bob) = (f.account("Alice"), f.account("Bob"));
    let (mut to_alice, _) = f.join(1, alice, 41);
    let (mut to_bob, shown) = f.join(2, bob, 42);
    let (chest, cell) = chests(&f)[0];
    let chest = chest.expect("it is shown");
    assert_eq!(cell, own);
    let spawn = shown.iter().find(|m| {
        m.type_id == wire::WorldSpawnEntity::TYPE_ID
            && m.field(0).and_then(|f| f.value.as_int()) == Some(i128::from(chest.0))
    });
    let run = spawn.expect("its spawn").field(1).unwrap();
    let run = libretrv_entity::UpdateView::parse(run.value.as_bytes().unwrap()).unwrap();
    assert!(
        run.component(0x1de).is_some(),
        "nothing is asked of its users"
    );
    for session in [1, 2] {
        let at = cell.to_array().map(|at| at as f32);
        f.step(session, [at[0] + 1.0 - f.spawn[0], 0.0, at[2] - f.spawn[2]]);
        let subject = i64::try_from(chest.0).unwrap();
        (f.host).world_interaction(&mut f.store, SessionId(session), subject, 7);
    }
    f.host
        .grant_items(
            &mut f.store,
            Actor::server(),
            "inventory.grant",
            alice,
            &[libretrv_world::ItemStack::new(POTION, 5)],
            "test",
        )
        .unwrap();
    drain(&mut to_alice);
    drain(&mut to_bob);
    let shows = |frames: Vec<RawMessage>| {
        let of = |m: &&RawMessage| {
            m.type_id == wire::WorldEntityUpdate::TYPE_ID
                && m.field(0).and_then(|f| f.value.as_int()) == Some(i128::from(SERVICE))
        };
        frames.iter().filter(of).count()
    };
    let now = Instant::now();
    let put = ChestMove::Deposit {
        from: ContainerKind::Adventure,
        at: 0,
        count: 5,
        target: None,
    };
    (f.host
        .chest_move(&mut f.store, SessionId(1), EntityId(SERVICE), put, now))
    .unwrap();
    assert_eq!(shows(drain(&mut to_bob)), 1, "whoever has it open sees it");
    let take = ChestMove::Withdraw {
        at: 0,
        count: 1,
        to: None,
        target: None,
    };
    let takes = |f: &mut Fixture| {
        f.host
            .chest_move(&mut f.store, SessionId(2), EntityId(SERVICE), take, now)
    };
    takes(&mut f).unwrap();
    takes(&mut f).unwrap();
    drain(&mut to_bob);
    let third = takes(&mut f);
    assert!(matches!(third, Err(ChestError::Share(2))), "{third:?}");
    assert_eq!(drain(&mut to_bob).len(), 1, "it is told why");
    let has = |f: &Fixture, session| {
        let inventory = f.host.registry().inventory(SessionId(session));
        inventory.unwrap().count_of(POTION)
    };
    assert_eq!((has(&f, 1), has(&f, 2)), (0, 2));
    // The store has both sides already, and the chest's isn't the hub's.
    let held = f.store.commons().load().unwrap();
    assert_eq!((held.len(), held[0].count), (1, 3));
    let bag = f.store.items().load(bob).unwrap();
    assert!(bag.iter().any(|row| row.prefab == POTION && row.count == 2));
    // A server without it takes it away, and keeps what was in it.
    f.host.set_commons_takes(0);
    f.host.commons = Default::default();
    f.host.follow_commons(&mut f.store);
    assert!(chests(&f).is_empty());
    assert_eq!(f.store.commons().load().unwrap().len(), 1);
}
