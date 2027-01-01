//! The hubs' Community Chest.

use libretrv_store::{ChestRow, CommonsSlot, CommonsTake, ItemRow, Store, StoreError};

use crate::common::{GLYPH_ID, admin};

fn row(slot: u32, count: u32) -> ChestRow {
    ChestRow {
        slot,
        prefab: "item/zq_potion".to_owned(),
        count,
        data: None,
    }
}

fn slot(slot: u32, before: Option<u32>, after: Option<u32>) -> CommonsSlot {
    CommonsSlot {
        slot,
        before: before.map(|count| row(slot, count)),
        after: after.map(|count| row(slot, count)),
    }
}

fn taken(count: u32) -> ItemRow {
    ItemRow {
        container: 117,
        slot: 0,
        prefab: "item/zq_potion".to_owned(),
        count,
        data: None,
    }
}

/// Two hubs' threads that read the same slot: one of them gets what is in it.
#[test]
fn a_thing_is_taken_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trvd.db");
    let (mut one, mut two) = (Store::open(&path).unwrap(), Store::open(&path).unwrap());
    let account = (one.accounts()).allow(admin(), GLYPH_ID, None).unwrap().id;
    let put = [slot(3, None, Some(5))];
    one.commons()
        .commit(account, (&[], &[]), &put, None)
        .unwrap();
    assert_eq!(two.commons().load().unwrap(), [row(3, 5)]);
    let take = [slot(3, Some(5), None)];
    one.commons()
        .commit(account, (&[taken(5)], &[]), &take, None)
        .unwrap();
    let late = two
        .commons()
        .commit(account, (&[taken(10)], &[]), &take, None);
    assert!(matches!(late, Err(StoreError::CommonsChanged)), "{late:?}");
    let held = two.items().load(account).unwrap();
    assert_eq!((held.len(), held[0].count), (1, 5), "nothing twice");
    assert!(two.commons().load().unwrap().is_empty());
}

#[test]
fn a_day_has_its_share() {
    let (mut store, account) = crate::common::store_with_account();
    let mut take = |left: u32, day: i64| {
        let slots = [slot(0, (left < 9).then_some(left + 1), Some(left))];
        let take = CommonsTake { day, most: 2 };
        (store.commons()).commit(account, (&[], &[]), &slots, Some(take))
    };
    take(9, 20_000).unwrap();
    take(8, 20_000).unwrap();
    let third = take(7, 20_000);
    assert!(matches!(third, Err(StoreError::CommonsTaken)), "{third:?}");
    take(7, 20_001).unwrap();
    assert_eq!(store.commons().load().unwrap(), [row(0, 7)]);
}
