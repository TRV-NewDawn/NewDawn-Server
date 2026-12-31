//! Addresses in chat end to end: players only write those at the listed sites, a developer any, and a client that asked
//! is told of both.

mod support;

use std::time::Duration;

use libretrv_admin::Request;
use libretrv_codec::generated::exe_103_457 as wire;
use libretrv_codec::{Blob, Message, RawField, RawMessage, Secret};
use libretrv_store::{AccountId, Actor, NewClub, Store};
use libretrvd::protocol::{CHAT_LINK_REFUSED, CHAT_LINKS, CHAT_LINKS_REQUEST};
use libretrvd::world::net_event::{self, Param};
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

fn text(message: &RawMessage, num: u32) -> String {
    let bytes = message.field(num).unwrap().value.as_bytes().unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

/// The next message of the type on the world connection.
async fn next(player: &mut Player, type_id: u32) -> RawMessage {
    let found = async {
        loop {
            let message = player.world.next().await;
            if message.type_id == type_id {
                return message;
            }
        }
    };
    let found = tokio::time::timeout(Duration::from_secs(10), found).await;
    found.expect("the message")
}

/// The next sites and developers the client is told.
async fn told(player: &mut Player) -> (String, String) {
    let message = next(player, CHAT_LINKS).await;
    (text(&message, 0), text(&message, 1))
}

async fn toast(player: &mut Player) -> String {
    text(&next(player, CHAT_LINK_REFUSED).await, 0)
}

fn ask() -> RawMessage {
    RawMessage {
        type_id: CHAT_LINKS_REQUEST,
        fields: vec![RawField::int(0, 1)],
    }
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
    let refused = "That link isn't allowed here.";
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
    // A client that did not ask gets a line, one that did a toast.
    beta.world.send(&say("see c.org/x")).await;
    assert_eq!(line(&mut beta.as_conn).await, refused);
    beta.world.send(&ask()).await;
    let rules = ("a.org b.org/in".to_owned(), "Alpha".to_owned());
    assert_eq!(told(&mut beta).await, rules);

    beta.world.send(&say("or c.org/x")).await;
    assert_eq!(toast(&mut beta).await, refused);
    beta.as_conn.send(&whisper("Alpha", "https://c.org")).await;
    assert_eq!(toast(&mut beta).await, refused);
    // Alpha hears none of them.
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
    assert_eq!(toast(&mut beta).await, refused);
    let usual = call(&harness, "site.chat_links", json!({})).await.unwrap();
    assert!(
        usual["chat_links"]
            .as_array()
            .unwrap()
            .contains(&json!("trovesaurus.com"))
    );
    assert!(told(&mut beta).await.0.contains("discord.gg"));
}

/// Alpha's account and club.
fn seed(store: &mut Store) {
    let admin = Actor::Admin { uid: 1, pid: 1 };
    let glyph = ALPHA.to_string();
    let account = store.accounts().allow(admin, &glyph, Some("Zqa")).unwrap();
    store.import().skip(admin, account.id).unwrap();
    let club = NewClub {
        name: "Zq Crew".to_owned(),
        kind: 0,
        creator: AccountId(1),
        primary: true,
        position: 0,
        joined_at: 1_000,
        template: 2,
    };
    store.clubs().create(Actor::server(), &club).unwrap();
}

fn motd(own: u64, club: i64, text: &str) -> RawMessage {
    let params = [Param::Int64(club), Param::text(text)];
    wire::WorldNetEvent {
        entity_id: own,
        params: Blob::new("NetEventParams", net_event::encode_params(&params)),
        event_name: "SetMOTD".to_owned(),
        event_constant: Some(net_event::CLUB_COMPONENT_ID),
        ..Default::default()
    }
    .to_raw()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_invites_only_go_in_clubs() {
    let refused = "That link isn't allowed here.";
    let harness = Harness::start_with(Options {
        prepare: Some(Box::new(seed)),
        ..Options::default()
    })
    .await;
    let on = json!({"on": true, "features": ["chat_links"]});
    call(&harness, "feature.set", on).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let mut alpha = enter(&harness, ALPHA, "zqalpha@example.invalid", 1).await;
    let club = loop {
        let message = alpha.as_conn.expect(wire::NetNm::TYPE_ID).await;
        let nm = wire::NetNm::from_raw(&message).unwrap();
        if let Ok(wire::NetNmInner::ClubState(state)) = nm.inner() {
            break state.club_id.unwrap();
        }
    };
    alpha.world.send(&ask()).await;
    assert!(told(&mut alpha).await.0.contains("club:discord.gg"));

    let ours = "discord.gg/trv-newdawn and https://discord.gg/libretrv";
    alpha.world.send(&say(ours)).await;
    assert_eq!(line(&mut alpha.as_conn).await, ours);
    alpha.world.send(&say("join discord.gg/other")).await;
    assert_eq!(toast(&mut alpha).await, refused);
    let whispered = whisper("Zqa", "join discord.gg/other");
    alpha.as_conn.send(&whispered).await;
    assert_eq!(toast(&mut alpha).await, refused);

    let channel = format!("club|{club}");
    let crew = |text: &str| chat_line_on(text, &channel);
    alpha.as_conn.send(&crew("crew: discord.gg/other")).await;
    assert_eq!(line(&mut alpha.as_conn).await, "crew: discord.gg/other");
    alpha.as_conn.send(&crew("crew: evil.com")).await;
    assert_eq!(toast(&mut alpha).await, refused);

    let own = alpha.entity;
    alpha.world.send(&motd(own, club, "see evil.com")).await;
    assert_eq!(toast(&mut alpha).await, refused);
    let good = "see discord.gg/other";
    alpha.world.send(&motd(own, club, good)).await;
    let kept = async {
        loop {
            let message = alpha.as_conn.expect(wire::NetNm::TYPE_ID).await;
            let nm = wire::NetNm::from_raw(&message).unwrap();
            if let Ok(wire::NetNmInner::ClubState(state)) = nm.inner() {
                let state = state.club.unwrap();
                let bytes = state.expose();
                assert!(!bytes.windows(8).any(|part| part == b"evil.com"));
                if bytes
                    .windows(good.len())
                    .any(|part| part == good.as_bytes())
                {
                    return;
                }
            }
        }
    };
    let kept = tokio::time::timeout(Duration::from_secs(10), kept).await;
    kept.expect("the club's message");
}
