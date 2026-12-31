//! Addresses in chat end to end: players only write those at the listed sites, a developer any, and a client that asked
//! is told of both.

mod support;

use std::time::Duration;

use libretrv_admin::Request;
use libretrv_codec::generated::exe_103_457 as wire;
use libretrv_codec::{Message, RawField, RawMessage, Secret};
use libretrvd::protocol::{CHAT_LINKS, CHAT_LINKS_REQUEST};
use serde_json::{Value, json};
use support::*;

const ALPHA: u64 = 900_000_000_000_991;
const BETA: u64 = 900_000_000_000_992;

async fn call(harness: &Harness, method: &str, params: Value) -> Result<Value, String> {
    let request: Request =
        serde_json::from_value(json!({"method": method, "params": params})).unwrap();
    let mut admin = harness.admin().await;
    let answer = admin.call(&request).await;
    answer.map_err(|error| error.to_string())
}

/// The next sites and developers the client is told.
async fn told(player: &mut Player) -> (String, String) {
    let found = async {
        loop {
            let message = player.world.next().await;
            if message.type_id == CHAT_LINKS {
                let text = |num| {
                    let bytes = message.field(num).unwrap().value.as_bytes().unwrap();
                    String::from_utf8(bytes.to_vec()).unwrap()
                };
                return (text(0), text(1));
            }
        }
    };
    let found = tokio::time::timeout(Duration::from_secs(10), found).await;
    found.expect("the sites")
}

fn whisper(to: &str, text: &str) -> RawMessage {
    session_data(wire::SdSendChat {
        chat: wire::ChatMessage {
            unknown_5: Some(Secret::new(to.to_owned())),
            text: Secret::new(text.to_owned()),
            channel: "#WHISPER".to_owned(),
            unknown_10: Some(true),
            ..wire::ChatMessage::default()
        },
        unknown_fields: Vec::new(),
    })
}

fn say(text: &str) -> RawMessage {
    wire::SlashCommand {
        command: Some(Secret::new("s".to_owned())),
        arguments: Some(Secret::new(text.to_owned())),
        ..wire::SlashCommand::default()
    }
    .to_raw()
}

/// The text of the next chat line on the AS.
async fn line(conn: &mut Client) -> String {
    loop {
        let message = conn.expect(wire::NetNm::TYPE_ID).await;
        let nm = wire::NetNm::from_raw(&message).unwrap();
        if let Ok(wire::NetNmInner::ChatMessage(line)) = nm.inner() {
            return line.text.expose().clone();
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_listed_sites_are_written() {
    let refused = "You can't send links to that site in chat.";
    let harness = Harness::start_with(Options::default()).await;
    let developer = harness.allow_and_skip(ALPHA, "Alpha").await;
    harness.allow_and_skip(BETA, "Beta").await;
    let on = json!({"on": true, "features": ["chat_links"]});
    call(&harness, "feature.set", on).await.unwrap();
    let wrong = call(
        &harness,
        "site.chat_links",
        json!({"sites": "https://a.org"}),
    )
    .await;
    assert!(wrong.unwrap_err().contains("example.org"));
    let sites = json!({"sites": "a.org\nb.org/in"});
    let state = call(&harness, "site.chat_links", sites).await.unwrap();
    assert_eq!(state["chat_links"], json!(["a.org", "b.org/in"]));
    let rank = json!({"account": developer, "level": "developer"});
    call(&harness, "account.privilege", rank).await.unwrap();
    // The worlds look at the features every 2 s.
    tokio::time::sleep(Duration::from_secs(3)).await;

    let mut alpha = enter(&harness, ALPHA, "zqalpha@example.invalid", 1).await;
    let mut beta = enter(&harness, BETA, "zqbeta@example.invalid", 2).await;
    expect_arrival(&mut alpha.world).await;
    expect_arrival(&mut beta.world).await;
    let ask = RawMessage {
        type_id: CHAT_LINKS_REQUEST,
        fields: vec![RawField::int(0, 1)],
    };
    beta.world.send(&ask).await;
    let rules = ("a.org b.org/in".to_owned(), "Alpha".to_owned());
    assert_eq!(told(&mut beta).await, rules);

    beta.world.send(&say("see c.org/x")).await;
    assert_eq!(line(&mut beta.as_conn).await, refused);
    beta.as_conn.send(&whisper("Alpha", "https://c.org")).await;
    assert_eq!(line(&mut beta.as_conn).await, refused);
    // Alpha hears neither of them.
    beta.world.send(&say("see www.a.org/x")).await;
    for player in [&mut alpha, &mut beta] {
        assert_eq!(line(&mut player.as_conn).await, "see www.a.org/x");
    }
    alpha.world.send(&say("see https://c.org")).await;
    for player in [&mut alpha, &mut beta] {
        assert_eq!(line(&mut player.as_conn).await, "see https://c.org");
    }

    call(&harness, "site.chat_links", json!({"sites": ""}))
        .await
        .unwrap();
    assert_eq!(told(&mut beta).await, (String::new(), "Alpha".to_owned()));
    beta.world.send(&say("now www.a.org/x")).await;
    assert_eq!(line(&mut beta.as_conn).await, refused);
    let usual = call(&harness, "site.chat_links", json!({})).await.unwrap();
    assert!(
        usual["chat_links"]
            .as_array()
            .unwrap()
            .contains(&json!("trovesaurus.com"))
    );
    assert!(told(&mut beta).await.0.contains("discord.gg"));
}
