//! The looks of players' names end to end: an admin gives one, and a client that asked before its entry gets it.

mod support;

use std::time::Duration;

use libretrv_admin::Request;
use libretrvd::protocol::{NAME_STYLE, NAMED_STYLE};
use serde_json::{Value, json};
use support::*;

const GLYPH: u64 = 900_000_000_000_981;
const EMAIL: &str = "zqstyled@example.invalid";

async fn call(harness: &Harness, method: &str, params: Value) -> Result<Value, String> {
    let request = json!({"method": method, "params": params});
    let request: Request = serde_json::from_value(request).unwrap();
    let mut admin = harness.admin().await;
    admin
        .call(&request)
        .await
        .map_err(|error| error.to_string())
}

/// The next look the client gets: its entity, HTML and CSS.
async fn look(player: &mut Player) -> (i128, String, String) {
    let found = async {
        loop {
            let message = player.world.next().await;
            if message.type_id != NAME_STYLE {
                continue;
            }
            let text = |num| {
                let bytes = message.field(num).unwrap().value.as_bytes().unwrap();
                String::from_utf8(bytes.to_vec()).unwrap()
            };
            let entity = message.field(0).unwrap().value.as_int().unwrap();
            return (entity, text(1), text(2));
        }
    };
    tokio::time::timeout(Duration::from_secs(10), found)
        .await
        .expect("a look")
}

/// The next look by name the client gets: the name and the CSS.
async fn named(player: &mut Player) -> (String, String) {
    let found = async {
        loop {
            let message = player.world.next().await;
            if message.type_id != NAMED_STYLE {
                continue;
            }
            let text = |num| {
                let bytes = message.field(num).unwrap().value.as_bytes().unwrap();
                String::from_utf8(bytes.to_vec()).unwrap()
            };
            return (text(0), text(2));
        }
    };
    tokio::time::timeout(Duration::from_secs(10), found)
        .await
        .expect("a look by name")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_admin_styles_a_name() {
    let mut harness = Harness::start_with(Options::default()).await;
    harness.asks_name_styles = true;
    let id = harness.allow_and_skip(GLYPH, "Zqstyled").await;
    let switch = async |on: bool| {
        let params = json!({"on": on, "features": ["name_styles"]});
        call(&harness, "feature.set", params).await.unwrap();
    };
    switch(false).await;
    let style = json!({"account": id, "markup": "<b>Zqstyled</b>", "css": ".name { color: gold }"});
    let off = call(&harness, "account.name_style_set", style.clone()).await;
    assert!(off.is_err(), "switched off");

    switch(true).await;
    let wrong = json!({"account": id, "markup": "<b>Another</b>", "css": ""});
    for method in ["account.name_style_check", "account.name_style_set"] {
        let refused = call(&harness, method, wrong.clone()).await;
        assert!(refused.unwrap_err().contains("name"), "{method}");
    }
    let shown = call(&harness, "account.name_style_check", style.clone()).await;
    assert!(
        shown.unwrap()["markup"]
            .as_str()
            .unwrap()
            .contains("Zqstyled")
    );
    let set = call(&harness, "account.name_style_set", style.clone()).await;
    assert_eq!(set.unwrap()["online"], json!(false));
    let kept = call(&harness, "account.name_style", json!({"account": id})).await;
    assert_eq!(kept.unwrap()["css"], style["css"]);
    // The worlds look at the features every 2 s.
    tokio::time::sleep(Duration::from_secs(3)).await;

    let mut player = enter(&harness, GLYPH, EMAIL, 91).await;
    let own = i128::from(player.entity);
    let text = |key: &str| style[key].as_str().unwrap().to_owned();
    assert_eq!(look(&mut player).await, (own, text("markup"), text("css")));
    let listed = named(&mut player).await;
    assert_eq!(listed, ("Zqstyled".to_owned(), text("css")));

    let plain = json!({"account": id, "markup": "", "css": ""});
    let set = call(&harness, "account.name_style_set", plain)
        .await
        .unwrap();
    assert_eq!(
        (&set["online"], &set["plain"]),
        (&json!(true), &json!(true))
    );
    assert_eq!(look(&mut player).await, (own, String::new(), String::new()));
    let listed = named(&mut player).await;
    assert_eq!(listed, ("Zqstyled".to_owned(), String::new()));
}
