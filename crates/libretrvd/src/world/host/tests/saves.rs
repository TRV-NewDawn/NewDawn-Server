//! What a used item gives is stored with the item's use. A stop is the store read without a last
//! flush.

use super::*;
use libretrv_content::tables::{
    BARE_EFFECT_COMPONENT as BARE, EffectDetail, ExperienceCoin, ItemCatalog, ItemDef, Prefabs,
    lockbox_rule, prefab_key,
};
use libretrv_world::inventory::ContainerKind;

const S: SessionId = SessionId(1);

/// Alice in a world of `content` with one stored `prefab`, and that item's id.
fn holding(content: libretrv_world::WorldContent, prefab: &str) -> (Fixture, AccountId, i64) {
    let mut f = Fixture::start_with_content(None, synthetic(), None, FIRST_ID, Arc::new(content));
    let alice = f.account("Alice");
    let held = libretrv_store::ItemRow {
        container: ContainerKind::Adventure.index(),
        slot: 0,
        prefab: prefab.into(),
        count: 1,
        data: None,
    };
    f.store.items().write(alice, &[held], &[]).unwrap();
    f.join(1, alice, 41);
    let item = {
        let held = f.host.registry().inventory(S).unwrap();
        let mut found = held.items().filter(|(.., slot)| slot.item.prefab == prefab);
        found.next().unwrap().2.item.id.0 as i64
    };
    (f, alice, item)
}

fn stored(f: &mut Fixture, account: AccountId, prefab: &str) -> u32 {
    let rows = f.store.items().load(account).unwrap().into_iter();
    rows.filter(|row| row.prefab == prefab)
        .map(|row| row.count)
        .sum()
}

#[test]
fn coin_is_stored_with_its_levels() {
    const COIN: &str = "item/consumable/zq_coin";
    let coin = ItemDef {
        category: "Items".into(),
        stackable: true,
        experience_coin: Some(ExperienceCoin {
            experience: 10_000,
            below_level: 0,
        }),
        ..ItemDef::new(COIN)
    };
    let content =
        Arc::unwrap_or_clone(tables::placeholder()).with_items(ItemCatalog::from_items(vec![coin]));
    let (mut f, alice, item) = holding(content, COIN);
    f.host.use_box(&mut f.store, S, item, 7);
    let classes = f.store.profile().characters(alice).unwrap();
    assert!(classes.iter().any(|class| class.level == 10));
    assert_eq!(stored(&mut f, alice, COIN), 0);
}

#[test]
fn boost_is_stored_with_its_item() {
    const POTION: &str = "item/consumable/zq_boost";
    let effect = prefab_key("effects/zq/boost");
    let mut boost = effect_prefab(&effect, vec![BARE, 0x2C], 3_600.0, EffectDetail::Bare);
    boost.effect.as_mut().unwrap().base.unique = true;
    let potion = ItemDef {
        category: "Items".into(),
        stackable: true,
        spawns: vec![effect],
        ..ItemDef::new(POTION)
    };
    let content = Arc::unwrap_or_clone(tables::placeholder());
    let prefabs = Prefabs::from_prefabs(content.prefabs.iter().cloned().chain([boost]));
    let content = content
        .with_items(ItemCatalog::from_items(vec![potion]))
        .with_prefabs(prefabs);
    let (mut f, alice, item) = holding(content, POTION);
    assert!(f.host.registry().boost_of(S, item).is_some());
    f.host.use_box(&mut f.store, S, item, 7);
    let kept = f.store.profile().extra(alice, "boosts").unwrap();
    assert!(kept.is_some_and(|kept| kept.as_object().is_some_and(|kept| !kept.is_empty())));
    assert_eq!(stored(&mut f, alice, POTION), 0);
}

#[test]
fn box_is_stored_with_its_karma() {
    let mut f = heap_fixture_with(synthetic(), Vec::new(), |content| {
        let mut items: Vec<ItemDef> = content.items.under("").cloned().collect();
        for item in items.iter_mut().filter(|item| item.path == HEAP) {
            let rules = &mut item.lockbox.as_mut().unwrap().rules;
            let mut karma = rules[0].clone();
            (karma.kind, karma.step) = (lockbox_rule::KARMA, 10);
            rules[0].kind = lockbox_rule::FREE;
            rules.push(karma);
        }
        *content = content.clone().with_items(ItemCatalog::from_items(items));
    });
    let alice = f.account("Alice");
    f.join(1, alice, 41);
    let stack = [libretrv_world::ItemStack::new(HEAP, 1)];
    (f.host)
        .grant_items(&mut f.store, Actor::server(), "test", alice, &stack, "test")
        .unwrap();
    f.host.flush_all(&mut f.store).unwrap();
    assert_eq!(stored(&mut f, alice, HEAP), 1);
    let (heap, bag) = signals::stack_of(&f, S, HEAP);
    (f.host)
        .open_box(&mut f.store, S, heap, bag, lockbox_rule::FREE)
        .unwrap();
    let karma = f.store.profile().extra(alice, "lootbox_karma").unwrap();
    assert!(karma.is_some());
    assert_eq!(stored(&mut f, alice, HEAP), 0);
}

#[test]
fn unlock_is_stored_with_its_cost() {
    let mut f = crafting_fixture(bench(&["recipe_zq_mage"]));
    let (station, _to_alice, _to_bob) = at_station(&mut f, 5);
    let alice = f.host.members[&S].account;
    f.host.registry.write_items(&mut f.store, alice).unwrap();
    let stored = held(&mut f, alice, ZQ_ORE);
    let at = Instant::now();
    f.host
        .begin_craft(&mut f.store, S, "recipe_zq_mage", 1, station as i64, at);
    f.host.think(&mut f.store, at);
    let owned = f.store.profile().owned_classes(alice).unwrap();
    assert!(owned.iter().any(|class| class == "icemage"));
    let left = f.host.registry().inventory(S).unwrap().count_of(ZQ_ORE);
    assert!(left < u64::from(stored));
    assert_eq!(u64::from(held(&mut f, alice, ZQ_ORE)), left);
}

#[test]
fn craft_is_stored_with_its_cost() {
    let mut f = crafting_fixture(bench(&["recipe_zq_ring"]));
    let (station, _to_alice, _to_bob) = at_station(&mut f, 5);
    let alice = f.host.members[&S].account;
    f.host.registry.write_items(&mut f.store, alice).unwrap();
    let at = Instant::now();
    f.host
        .begin_craft(&mut f.store, S, "recipe_zq_ring", 1, station as i64, at);
    f.host.think(&mut f.store, at);
    let kept = f.store.profile().extra(alice, "crafting").unwrap();
    assert!(kept.is_some());
    assert_eq!(held(&mut f, alice, ZQ_ORE), 3);
    assert_eq!(held(&mut f, alice, ZQ_RING), 1);
}

#[test]
fn refused_items_hold_back_their_owner_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trvd.db");
    let (mut store, mut host, hub) = unsaved::host_on(&path, true);
    let admin = Actor::Admin { uid: 1, pid: 1 };
    let [alice, bob] = ["alice", "bob"].map(|name| {
        let glyph = format!("test-glyph-{name}");
        (store.accounts().allow(admin, &glyph, Some(name)))
            .unwrap()
            .id
    });
    for (session, account) in [(1, alice), (2, bob)] {
        unsaved::join(&mut host, &mut store, hub.unwrap(), session, account);
        unsaved::swap(&mut host, session, 0, 53);
        let progress = libretrv_world::Progress {
            level: 7,
            ..Default::default()
        };
        host.progress_later(account, 1, progress);
    }
    let refuse = format!(
        "CREATE TRIGGER zq_refuse BEFORE INSERT ON items WHEN NEW.account_id = {} \
         BEGIN SELECT RAISE(ABORT, 'zq refused'); END;",
        alice.0
    );
    let side = rusqlite::Connection::open(&path).unwrap();
    side.execute_batch(&refuse).unwrap();
    host.write_progress(&mut store, None);
    let mut kept = |account| {
        let classes = store.profile().characters(account).unwrap();
        classes.iter().any(|class| class.level == 7)
    };
    assert!(kept(bob));
    assert!(!kept(alice));
}
