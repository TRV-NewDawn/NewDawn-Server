//! What all players work toward together, end to end: it is told in the game, counted once, and its gift given once.

mod support;

use std::sync::Arc;
use std::time::Duration;

use libretrv_admin::{ClientError, Request};
use libretrv_store::{AccountId, Store};
use serde_json::{Value, json};

use support::*;

/// The placeholder content with an item to give.
fn content() -> Arc<libretrv_world::WorldContent> {
    use libretrv_content::tables::{ItemCatalog, ItemDef};
    let placeholder = libretrvd::world::tables::placeholder();
    let mut items = placeholder.items.items.clone();
    items.push(ItemDef::new("item/zq"));
    Arc::new(Arc::unwrap_or_clone(placeholder).with_items(ItemCatalog::from_items(items)))
}

async fn call(harness: &Harness, method: &str, params: Value) -> Result<Value, String> {
    let request = Request::from_method_params(method, Some(params)).map_err(|e| e.to_string())?;
    match harness.admin().await.call_for(None, &request).await {
        Ok(value) => Ok(value),
        Err(ClientError::Rpc(error)) => Err(error.message),
        Err(other) => panic!("{other}"),
    }
}

async fn goal(harness: &Harness) -> Value {
    let list = call(harness, "goals.list", json!({})).await.unwrap();
    list["goals"][0].clone()
}

/// Waits until `field` of the goal is `value`.
async fn until(harness: &Harness, field: &str, value: Value) -> Value {
    for _ in 0..200 {
        let now = goal(harness).await;
        if now[field] == value {
            return now;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{field} never was {value}: {}", goal(harness).await);
}

async fn line_with(player: &mut Player, text: &str) {
    for _ in 0..20 {
        let line = expect_system_line(&mut player.as_conn).await;
        if line.contains(text) {
            return;
        }
    }
    panic!("nobody said {text}");
}

fn thrown(harness: &Harness, account: u64, value: i64) {
    let metric = libretrv_content::tables::player_metric("PinatasThrown").unwrap();
    let mut store = Store::open(&harness.db_path).unwrap();
    let rows = [(AccountId(account.cast_signed()), vec![(metric, value)])];
    store.metrics().upsert(&rows, &[]).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_is_told_counted_and_rewarded_once() {
    let mut harness = Harness::start_with(Options {
        world_content: Some(content()),
        ..Options::default()
    })
    .await;
    let switch = |on: bool| json!({"on": on, "features": ["community_goals"]});
    call(&harness, "feature.set", switch(true)).await.unwrap();
    let account = harness.allow_and_skip(71, "Zq Ann").await;
    let mut player = enter(&harness, 71, "zq.ann@example.invalid", 1).await;

    let set = json!({
        "title": "Zq pinatas", "counts": "pinatas", "target": 100, "ends": "2099-01-01T00:00:00Z",
        "gift": {"items": [{"item": "item/nothing", "count": 1}]},
    });
    let unknown = call(&harness, "goals.save", set.clone()).await;
    assert!(unknown.is_err(), "a gift of nothing the game has");
    let mut set = set;
    set["gift"]["items"][0]["item"] = json!("item/zq");
    let mut wrong = set.clone();
    wrong["counts"] = json!("zq");
    assert!(call(&harness, "goals.save", wrong).await.is_err());
    call(&harness, "goals.save", set.clone()).await.unwrap();
    line_with(
        &mut player,
        "Community goal: Zq pinatas. All players together: 100 pinatas thrown.",
    )
    .await;

    thrown(&harness, account, 30);
    line_with(&mut player, "25% done, 30 of 100").await;
    let cheat = json!({"account": account, "metric": "BlocksPlaced", "value": 5000});
    call(&harness, "metrics.set", cheat).await.unwrap();
    assert_eq!(goal(&harness).await["counted"], 30);
    let mut moved = set.clone();
    moved["id"] = json!(1);
    moved["counts"] = json!("fish");
    assert!(call(&harness, "goals.save", moved).await.is_err());

    thrown(&harness, account, 130);
    line_with(&mut player, "Community goal reached: Zq pinatas").await;
    let paid = until(&harness, "paid", json!(true)).await;
    assert_eq!(
        (&paid["gifts"], &paid["state"]),
        (&json!(1), &json!("reached"))
    );
    let claims = json!({"account": account});
    let had = call(&harness, "claims.list", claims.clone()).await.unwrap();

    harness.restart().await;
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(call(&harness, "claims.list", claims).await.unwrap(), had);
    assert_eq!(goal(&harness).await["counted"], 130);

    call(&harness, "feature.set", switch(false)).await.unwrap();
    assert!(call(&harness, "goals.list", json!({})).await.is_err());
}
