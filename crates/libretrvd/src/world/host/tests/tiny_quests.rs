//! Tiny Quests' list: done by time or tokens, claimed, called off and kept over a logout.

use libretrv_content::tables::{ItemCatalog, ItemDef, TinyQuests};
use libretrv_entity::{ComponentView, Obj, Val};
use libretrv_store::ItemRow;
use libretrv_world::inventory::ContainerKind;

use super::*;
use crate::world::host::geode::Call;
use crate::world::host::tiny_quests::{TINY_COMPONENT, call};
use crate::world::net_event::Param;

const TOKEN: &str = "item/zq/token";
const BOX: &str = "item/zq/box";
const ALLY: &str = "collections/pet/zq_ally";

/// A quest as the store keeps it, `left` seconds before its end at `now`.
fn kept(id: i64, now: i64, left: i64) -> serde_json::Value {
    serde_json::json!({
        "id": id, "quest": "zq_errand", "began": now - 1000, "ends": now + left * 1000,
        "done": false, "allies": [ALLY], "items": [], "claims": {"zq_box": 2},
        "special": null, "experience": 7.5,
    })
}

fn ask(name: &str, id: i64) -> Call {
    Call {
        name: name.into(),
        component: Some(TINY_COMPONENT),
        item: None,
        params: vec![Param::Int64(id)],
        in_cave: false,
    }
}

/// The list last shown to Alice: each quest's id, state and time left.
fn list(messages: &[RawMessage]) -> Option<Vec<(i64, i64, f32)>> {
    let bodies = deltas(messages, 41, 0x83E);
    let view = ComponentView::parse_delta(0x83E, bodies.last()?).unwrap();
    let Some(Val::List(quests)) = view.get(0, 0) else {
        return None;
    };
    let one = |quest: &Obj| match (quest.get(0, 1), quest.get(0, 5), quest.get(0, 4)) {
        (Some(Val::I64(id)), Some(Val::Int(state)), Some(Val::F32(left))) => {
            Some((*id, *state, *left))
        }
        _ => None,
    };
    let quests = quests.iter().map(|quest| match quest {
        Val::Obj(quest) => one(quest),
        _ => None,
    });
    quests.collect()
}

#[test]
fn tiny_quests_end_pay_and_stay() {
    let item = |path: &str| ItemDef {
        category: "Items".into(),
        stackable: true,
        ..ItemDef::new(path)
    };
    let ally = ItemDef {
        name_key: "$zq_ally_name".into(),
        ..ItemDef::new(ALLY)
    };
    let items = ItemCatalog::from_items(vec![item(TOKEN), item(BOX), ally]);
    let mut content = Arc::unwrap_or_clone(tables::placeholder()).with_items(items);
    let mut rules = TinyQuests::default();
    rules.token = TOKEN.into();
    rules.token_seconds = 120.0;
    rules.items = [("zq_box".to_owned(), BOX.to_owned())].into();
    rules.names = [("$zq_ally_name".to_owned(), "Zed".to_owned())].into();
    content.tiny_quests = Arc::new(rules);
    let on = Arc::clone(&content.tiny_quests_on);
    on.store(true, std::sync::atomic::Ordering::Relaxed);
    let entry = Arc::new(HubEntry::synthetic(None).unwrap());
    let mut f = Fixture::start_with_content(None, entry, None, FIRST_ID, Arc::new(content));
    let alice = f.account("Alice");
    let tokens = ItemRow {
        container: ContainerKind::Adventure.index(),
        slot: 0,
        prefab: TOKEN.into(),
        count: 5,
        data: None,
    };
    f.store.items().write(alice, &[tokens], &[]).unwrap();
    let start = Instant::now();
    let now = f.host.registry.wall_ms(start);
    // One over while she was away, one of 5 minutes, two of an hour.
    let quests = [(1, -10), (2, 300), (3, 3600), (4, 3600)].map(|(id, left)| kept(id, now, left));
    let book = serde_json::json!({"next": 5, "quests": quests, "experience": {ALLY: 3275.0}});
    let extras = [("tiny_quests", &book)];
    (f.store.profile())
        .set_extras_with_items(alice, &extras, (&[], &[]))
        .unwrap();
    let (mut to_alice, _) = f.join(1, alice, 41);
    f.host.think(&mut f.store, start);
    let states = |told: &[RawMessage]| -> Vec<(i64, i64)> {
        let list = list(told).expect("a list");
        list.iter().map(|(id, state, _)| (*id, *state)).collect()
    };
    assert_eq!(
        states(&drain(&mut to_alice)),
        [(1, 1), (2, 0), (3, 0), (4, 0)]
    );
    let held = |f: &Fixture, item: &str| {
        let inventory = f.host.registry().inventory(SessionId(1)).unwrap();
        inventory.count_of(item)
    };
    let session = SessionId(1);
    // A running one is not claimed, the one done gives its two boxes once.
    for id in [2, 1, 1] {
        let ask = ask("ClaimQuestRewards", id);
        call(&mut f.host, &mut f.store, session, &ask, start);
    }
    assert_eq!(held(&f, BOX), 2);
    // Five minutes take 3 tokens; an hour's 30 she does not hold.
    for id in [2, 3] {
        let ask = ask("ReduceQuestDuration", id);
        call(&mut f.host, &mut f.store, session, &ask, start);
    }
    assert_eq!(held(&f, TOKEN), 2);
    let cancel = ask("CancelQuest", 4);
    call(&mut f.host, &mut f.store, session, &cancel, start);
    let told = drain(&mut to_alice);
    assert_eq!(states(&told), [(2, 1), (3, 0)]);
    // The claim tells what the ally gained and its new level.
    let lines: Vec<String> = (told.iter())
        .filter_map(|own| wire::WorldLocNotification::from_raw(own).ok())
        .map(|own| own.key)
        .collect();
    assert_eq!(lines, ["Zed gained 8 EXP!", "Zed leveled up!"]);
    let levels = deltas(&told, 41, 0x1BC);
    let view = ComponentView::parse_delta(0x1BC, levels.last().unwrap()).unwrap();
    let own = Obj::new().with(0, Val::I64(2)).with(1, Val::I64(3282));
    let levels = view.named_patch(0, 25).unwrap();
    let own = libretrv_entity::Change::Update(Val::Obj(own));
    assert_eq!(levels.entries, [(ALLY.to_owned(), own)]);
    let stored = f.store.profile().extra(alice, "tiny_quests").unwrap();
    let stored = stored.expect("kept");
    assert_eq!(stored["quests"].as_array().unwrap().len(), 2);
    assert_eq!(stored["experience"][ALLY], 3282.5);
}
