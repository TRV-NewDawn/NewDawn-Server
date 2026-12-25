//! Whole-account operations (`crate::operations`, `crate::ledger`): the item ledger, a restore,
//! an export and an erasure.

use libretrv_store::{
    Actor, Currency, ERASE_ACTION, ItemRow, NameRefusal, NewSanction, RESTORE_ACTION, SanctionKind,
    Store,
};

use crate::common::*;

fn bag(slot: u32, prefab: &str, count: u32) -> ItemRow {
    ItemRow {
        container: 203,
        slot,
        prefab: prefab.into(),
        count,
        data: None,
    }
}

#[test]
fn trace_restore_export_erase() {
    let (mut store, account) = store_with_account();
    first_import(&mut store, account);
    let other = store.accounts().allow(admin(), "5647382910", Some("Other"));
    let other = other.unwrap().id;
    store.profile().grant_class_local(other, "knight").unwrap();
    let other_before = store.profile().canonical_json(other).unwrap();

    // Five come, move to another slot (nothing nets), and three go.
    let items = &mut store.items();
    items.write(account, &[bag(1, "item/a", 5)], &[]).unwrap();
    items
        .write(account, &[bag(2, "item/a", 5)], &[(203, 1)])
        .unwrap();
    items.write(account, &[bag(2, "item/a", 2)], &[]).unwrap();
    store
        .wallets()
        .grant(admin(), account, Currency::Credits, 100)
        .unwrap();
    let flows = store.ledger().flows(account, None, 10).unwrap();
    let items: Vec<_> = flows
        .items
        .iter()
        .map(|f| (f.delta, f.source.as_str()))
        .collect();
    assert_eq!(items, [(-3, "world"), (5, "world")]);
    assert_eq!(flows.wallet[0].delta, 100);

    // A reset, then the restore of its snapshot: the profile as it was, the reset undoable.
    let before = store.profile().canonical_json(account).unwrap();
    let reset = store.profile().reset(admin(), account).unwrap();
    let restored = store
        .profile()
        .restore(admin(), account, reset.snapshot)
        .unwrap();
    assert_eq!(store.profile().canonical_json(account).unwrap(), before);
    assert_eq!(restored.after_hash, reset.before_hash);
    let replaced = store.profile().snapshots(account).unwrap();
    assert_eq!(replaced.last().unwrap().id, restored.replaced);
    assert_eq!(
        audit_rows(&mut store).last().unwrap().action,
        RESTORE_ACTION
    );
    let newest = &store.ledger().flows(account, None, 1).unwrap().items[0];
    assert_eq!((newest.delta, newest.source.as_str()), (2, "restore"));

    // The export holds the account's rows, never its full Glyph id.
    let export = store.export_account(account).unwrap();
    assert!(export["tables"]["items.account_id"].is_array());
    assert!(!export.to_string().contains(GLYPH_ID));

    // The erasure: its rows gone, its ledger kept under the id, the other account untouched.
    let erased = store.erase_account(admin(), account).unwrap();
    assert!(erased.deleted > 0 && erased.kept > 0);
    assert!(store.profile().load(account).unwrap().is_empty());
    let left = store.accounts().get(account).unwrap().unwrap();
    assert!(left.display_name.is_none() && !left.allowed);
    let export = store.export_account(account).unwrap();
    let tables: Vec<&String> = export["tables"].as_object().unwrap().keys().collect();
    assert_eq!(tables, ["wallet_ledger.account_id"]);
    assert_eq!(store.profile().canonical_json(other).unwrap(), other_before);
    assert_eq!(audit_rows(&mut store).last().unwrap().action, ERASE_ACTION);
}

/// What the account page does with an account: a rename, a download and an erasure.
#[test]
fn player_renames_downloads_and_erases_itself() {
    let (mut store, account) = store_with_account();
    first_import(&mut store, account);
    let other = store.accounts().allow(admin(), "5647382910", Some("Other"));
    let other = other.unwrap().id;

    let refused = store.accounts().rename_on_page(account, "other").unwrap();
    assert_eq!(refused, Err(NameRefusal::Taken));
    store
        .accounts()
        .rename_on_page(account, "Zq_New")
        .unwrap()
        .unwrap();
    let soon = store.accounts().rename_on_page(account, "Zq_Next").unwrap();
    assert_eq!(soon, Err(NameRefusal::TooSoon));
    assert!(store.accounts().next_rename(account).unwrap().is_some());
    let audited = audit_rows(&mut store).pop().unwrap();
    assert_eq!(audited.action, "account.rename");
    let note = "renamed by its player on the account page";
    assert_eq!(audited.note.as_deref(), Some(note));

    // The download: its own rows, never its Glyph id, a note on it or who is its friend.
    store
        .items()
        .write(account, &[bag(1, "item/a", 5)], &[])
        .unwrap();
    store
        .moderation()
        .note(admin(), account, "uid 1", "zq secret note")
        .unwrap();
    store.friends().request(account, other, 1_000).unwrap();
    let export = store.export_for_player(account).unwrap();
    assert_eq!(export["account"]["display_name"], "Zq_New");
    assert!(export["tables"]["items"].is_array());
    for table in ["account_notes", "friends"] {
        assert!(export["tables"].get(table).is_none(), "{table}");
    }
    assert!(!export.to_string().contains("zq secret note"));
    assert!(!export.to_string().contains(GLYPH_ID));

    // No erasure while a mute holds; then one, audited as the player's.
    let mute = NewSanction {
        kind: SanctionKind::Mute,
        channel: None,
        reason: "zq",
        ends_at: None,
        told: None,
    };
    store
        .moderation()
        .sanction(admin(), account, &mute)
        .unwrap();
    let now = time::OffsetDateTime::now_utc();
    assert!(!store.ask_erasure(account, now).unwrap());
    assert!(!store.profile().load(account).unwrap().is_empty());
    store
        .moderation()
        .lift(admin(), account, SanctionKind::Mute)
        .unwrap();
    // It waits a week, in which the player may change its mind.
    let later = now + libretrv_store::MIND_CHANGE;
    assert!(store.erase_own_account(account, later).unwrap().is_none());
    assert!(store.ask_erasure(account, now).unwrap());
    assert!(store.keep_account(account).unwrap() && !store.keep_account(account).unwrap());
    assert_eq!(store.erasures_due(later).unwrap(), []);
    assert!(store.ask_erasure(account, now).unwrap());
    assert!(store.ask_erasure(account, later).unwrap());
    assert_eq!(store.erasures_due(later).unwrap(), [account]);
    let early = later - time::Duration::SECOND;
    assert!(store.erase_own_account(account, early).unwrap().is_none());
    let erased = store.erase_own_account(account, later).unwrap().unwrap();
    assert_eq!(store.erasures_due(later).unwrap(), []);
    assert!(erased.deleted > 0);
    assert!(store.profile().load(account).unwrap().is_empty());
    let audited = audit_rows(&mut store).pop().unwrap();
    assert_eq!(audited.action, ERASE_ACTION);
    assert!(matches!(audited.actor, Actor::Server { .. }));
    assert!(audited.note.unwrap().starts_with("by its player"));
}

/// The load test's accounts are the same from one test to the next, in no list, and hold nothing
/// once wiped.
#[test]
fn bench_accounts_come_back_empty() {
    let (mut store, account) = store_with_account();
    let first = store.bench_accounts(3).unwrap();
    assert_eq!(store.accounts().list().unwrap().len(), 1);
    let allowed = |store: &mut Store| store.accounts().get(first[1]).unwrap().unwrap().allowed;
    assert!(allowed(&mut store));
    assert!(store.visibility().of(first[1]).unwrap().is_none());
    let empty = store.profile().canonical_json(first[1]).unwrap();
    store
        .profile()
        .grant_class_local(first[1], "knight")
        .unwrap();
    store
        .items()
        .write(first[1], &[bag(1, "item/a", 5)], &[])
        .unwrap();
    store
        .wallets()
        .grant(admin(), first[1], Currency::Cubits, 100)
        .unwrap();
    let before = store.profile().canonical_json(account).unwrap();
    assert_eq!(store.wipe_bench_accounts().unwrap(), 1);
    assert!(!allowed(&mut store));
    assert_eq!(store.profile().canonical_json(first[1]).unwrap(), empty);
    assert_eq!(store.profile().canonical_json(account).unwrap(), before);
    let second = store.bench_accounts(4).unwrap();
    assert_eq!(second[..3], first);
}
