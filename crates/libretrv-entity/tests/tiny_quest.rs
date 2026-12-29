//! A running Tiny Quest in the player's list (0x83E), as the server sends it.

use libretrv_entity::{Delta, Obj, UpdateBuilder, UpdateView, Val};

#[test]
fn running_quest_reads_back() {
    let reward = Obj::new()
        .with(0, Val::Int(2))
        .with(1, Val::Str("zq_box".into()));
    let quest = Obj::new()
        .with(0, Val::Str("zq_errand".into()))
        .with(1, Val::I64(4))
        .with(2, Val::I64(1_700_000_000_000))
        .with(3, Val::F32(600.0))
        .with(4, Val::F32(0.0))
        .with(5, Val::Int(0))
        .with(
            6,
            Val::List(vec![Val::Str("collections/pet/zq_ally".into())]),
        )
        .with(7, Val::List(Vec::new()))
        .with(8, Val::List(vec![Val::Obj(reward)]))
        .with(12, Val::Str("$zq_name".into()))
        .with(13, Val::Str("$zq_desc".into()))
        .with(14, Val::F32(7.5))
        .with(16, Val::Str("item/zq".into()));
    let mut delta = Delta::new(0x83E).unwrap();
    delta
        .set(0, Val::List(vec![Val::Obj(quest.clone())]))
        .unwrap();
    delta.set(1, Val::I64(5)).unwrap();
    let mut run = UpdateBuilder::new();
    run.push_delta(&delta);
    let bytes = run.bytes();
    let update = UpdateView::parse(&bytes).unwrap();
    let list = update.component(0x83E).unwrap();
    assert_eq!(list.get(0, 0), Some(Val::List(vec![Val::Obj(quest)])));

    let mut delta = Delta::new(0x83E).unwrap();
    let left = Val::Obj(Obj::new().with(4, Val::F32(9.5)));
    assert!(delta.set_index(0, 3, 1, left).is_ok());
}
