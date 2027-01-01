//! The official tutorial for new accounts (`world.tutorial`). A brand-new account names itself at
//! its first login and is sent to a tutorial world, `$Tutorial`, world kind 0, until its tutorial
//! is done. An account made before goes where it always went.

mod support;

use std::sync::Arc;

use libretrv_client::{ClientConfig, Event, TestIdentity};
use libretrv_codec::generated::exe_103_457 as wire;
use libretrv_codec::{Message, RawField, RawMessage, Secret};
use libretrv_content::tables::{Activities, Activity, Objective};
use libretrv_store::auth::{CodeKind, NewCode, digest};
use libretrv_store::{Actor, Store};
use libretrv_world::new_start::NewStart;
use libretrvd::protocol;
use libretrvd::world::net_event::Param;

use support::e2e::{client_config, config_for, login_with};
use support::web::post;
use support::*;

/// The synthetic hub entry with the new-account start and the tutorial on, as trvd.yaml's
/// `world.new_account_start` and `world.tutorial` make it.
fn tutorial_entry() -> Arc<libretrvd::HubEntry> {
    let mut start = NewStart::builtin().clone();
    (start.tutorial, start.tutorial_skip) = (true, true);
    let items = &libretrvd::world::tables::placeholder().items;
    let entry = libretrvd::HubEntry::synthetic(None).unwrap();
    Arc::new(entry.with_new_start(start, items))
}

const TICKET_KEY: [u8; libretrv_codec::SIGNING_KEY_LEN] = [9; libretrv_codec::SIGNING_KEY_LEN];

/// The events the session holds now.
async fn held(player: &mut libretrv_client::Session) -> Vec<Event> {
    let mut events = Vec::new();
    while let Ok(Some(event)) = player.poll_event(tokio::time::Instant::now()).await {
        events.push(event);
    }
    events
}

/// `glyph`'s client, typing `names` in turn at the name prompt.
fn naming(glyph: u64, names: &[&str]) -> ClientConfig {
    let mut config = client_config(glyph);
    config.names = names.iter().map(|name| (*name).to_owned()).collect();
    config
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_account_starts_in_tutorial() {
    let (newcomer, veteran) = (900_000_000_000_901, 900_000_000_000_902);
    // The veteran was made before the tutorial: it holds an item, so it is no fresh account.
    let prepare: Prepare = Box::new(move |store: &mut Store| {
        let admin = Actor::Admin { uid: 1, pid: 1 };
        let account = store
            .accounts()
            .allow(admin, &veteran.to_string(), Some("Veteran"))
            .unwrap();
        store.import().skip(admin, account.id).unwrap();
        let block = libretrv_store::ItemRow {
            container: 3,
            slot: 0,
            prefab: "placeable/block/primal/grey".to_owned(),
            count: 1,
            data: None,
        };
        store.items().write(account.id, &[block], &[]).unwrap();
    });
    let harness = Harness::start_with(Options {
        content: Some(tutorial_entry()),
        prepare: Some(prepare),
        ..Options::default()
    })
    .await;

    // The newcomer holds nothing: its login goes to a tutorial world, no kind on the assignment,
    // kind 0.
    harness.allow_unnamed(newcomer).await;
    let player = login_with(harness.as_addr(), naming(newcomer, &["Newbie"])).await;
    assert_eq!(player.world_kind(), None, "a tutorial world");
    let tutorials: Vec<_> = (harness.server().worlds().into_iter())
        .filter(|world| world.kind == libretrv_store::WorldKind::Tutorial)
        .collect();
    assert_eq!(tutorials.len(), 1, "one tutorial world, made for the login");
    assert_eq!(
        player.world_id(),
        Some(libretrvd::protocol::wire_world_id(tutorials[0].id))
    );
    player.close().await;

    // Its tutorial still pending, its next login goes back there.
    let again = login_with(harness.as_addr(), client_config(newcomer)).await;
    assert_eq!(again.world_kind(), None, "the tutorial again");
    again.close().await;

    // The veteran keeps its name and goes to the hub, as before.
    let hub = login_with(harness.as_addr(), client_config(veteran)).await;
    assert_eq!(hub.world_kind(), Some(10), "the hub");
    hub.close().await;
}

/// A player without a class stays in the tutorial; once it owns one, the menu's hub entry takes it
/// to the hub.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn leaves_tutorial_with_class() {
    let newcomer = 900_000_000_000_906;
    let mut start = NewStart::builtin().clone();
    start.tutorial = true;
    let items = &libretrvd::world::tables::placeholder().items;
    let entry = libretrvd::HubEntry::synthetic(Some(0)).unwrap();
    let harness = Harness::start_with(Options {
        content: Some(Arc::new(entry.with_new_start(start, items))),
        ..Options::default()
    })
    .await;
    let id = harness.allow_unnamed(newcomer).await;
    let mut player = login_with(harness.as_addr(), naming(newcomer, &["Newbie"])).await;
    assert_eq!(player.world_kind(), None, "a tutorial world");
    let answer = |event: &Event| {
        matches!(
            event,
            Event::WorldChangeRefused { .. } | Event::WorldTransfer { .. }
        )
    };
    player.request_hub().await.unwrap();
    let refused = player.wait_for_event(TIMEOUT, answer).await.unwrap();
    assert_eq!(refused, Event::WorldChangeRefused { code: 9 });

    let mut store = Store::open(&harness.db_path).unwrap();
    let account = libretrv_store::AccountId(id as i64);
    store
        .profile()
        .grant_class_local(account, "knight")
        .unwrap();
    player.request_hub().await.unwrap();
    let left = player.wait_for_event(TIMEOUT, answer).await.unwrap();
    assert!(matches!(left, Event::WorldTransfer { .. }), "{left:?}");
    player.close().await;
}

/// The placeholder content with a golden thread of a ride, the hub's arrival and a talk.
fn short_tutorial() -> Arc<libretrv_world::WorldContent> {
    let step = |id: &str, kind: &str, world: Option<&str>| Activity {
        id: format!("golden_thread_{id}"),
        category: 1,
        objective: Objective {
            kind: kind.to_owned(),
            count: 1,
            world: world.map(str::to_owned),
            ..Objective::default()
        },
        ..Activity::default()
    };
    let steps = [
        step("adventureworld_mount", "mounttype", None),
        step("adventureworld_hub", "requestWorld", Some("Hub")),
        step("00_interact", "interacted", None),
    ];
    let mut book = Activities::default();
    let order = steps.iter().map(|step| step.id.clone()).collect();
    book.threads.insert("golden_thread".to_owned(), order);
    for step in steps {
        book.by_id.insert(step.id.clone(), step);
    }
    let mut content = Arc::unwrap_or_clone(libretrvd::world::tables::placeholder());
    content.activities = Arc::new(book);
    Arc::new(content)
}

/// The question whether it has played before reaches a new account's OpenTRV as an invitation, and
/// the invitation's JOIN takes it to the hub.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_to_played_before_leads_to_the_hub() {
    let newcomer = 900_000_000_000_906;
    let harness = Harness::start_with(Options {
        content: Some(tutorial_entry()),
        world_content: Some(short_tutorial()),
        ..Options::default()
    })
    .await;
    harness.allow_unnamed(newcomer).await;
    let email = "newbie@example.invalid";
    let login = as_login_naming(&harness, newcomer, email, Some("Newbie")).await;
    let Ok(mut login) = login else {
        panic!("login refused");
    };
    let at = ([127, 0, 0, 1], login.assignment.port).into();
    let Ok(world) = world_login_flow(at, newcomer, email, login.resp1, 1).await else {
        panic!("world login refused");
    };
    let map = mapdata_flow(at, newcomer, 1, world.login_finished).await;
    assert!(map.is_ok());
    let mut world = world.conn;
    // Field 1 is OpenTRV's own.
    let draws = wire::WorldChannelJoin2 {
        draw_distance: 192,
        unknown_fields: vec![RawField::uint(1, 1)],
    };
    let channel = wire::WorldChannelJoin {
        channel_id: Some(login.assignment.world_id),
        unknown_fields: Vec::new(),
    };
    world.send(&channel.to_raw()).await;
    world.send(&draws.to_raw()).await;
    world
        .send(&RawMessage::empty(wire::WorldReady::TYPE_ID))
        .await;
    let loaded = until(&mut world, wire::WorldLocalPlayerLoaded::TYPE_ID).await;
    let entity = libretrvd::reading::parse_local_player_loaded(&loaded).unwrap();
    let moves = movement_update(entity, [0.5, 90.0, 0.5], 1.0);
    world.send(&moves).await;

    let asked = login.conn.expect(wire::NetNm::TYPE_ID).await;
    let asked = wire::NetNm::from_raw(&asked).unwrap().inner().unwrap();
    let wire::NetNmInner::WorldInvite(invite) = asked else {
        panic!("not an invitation");
    };
    let text = |text: Option<Secret<String>>| text.unwrap().expose().clone();
    let question = text(invite.unknown_3);
    assert!(
        question.starts_with("Have you played this game before?"),
        "{question}"
    );
    let join = [Param::text(text(invite.inviter_name))];
    let join = protocol::net_event_message(entity, "JoinPlayer", &join, 376);
    world.send(&join).await;
    let transfer = until(&mut world, wire::WorldTransfer::TYPE_ID).await;
    let to = transfer.field(4).and_then(|kind| kind.value.as_int());
    assert_eq!(to, Some(10), "the hub");
}

/// The next message of the type `type_id` on `conn`, others skipped.
async fn until(conn: &mut Client, type_id: u32) -> RawMessage {
    loop {
        let message = conn.next().await;
        if message.type_id == type_id {
            return message;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_account_names_itself() {
    let newcomer = 900_000_000_000_903;
    let prepare: Prepare = Box::new(|store: &mut Store| {
        let admin = Actor::Admin { uid: 1, pid: 1 };
        let account = store
            .accounts()
            .allow(admin, "900000000000904", Some("Veteran"));
        store.import().skip(admin, account.unwrap().id).unwrap();
    });
    let harness = Harness::start_with(Options {
        content: Some(tutorial_entry()),
        prepare: Some(prepare),
        ..Options::default()
    })
    .await;

    // A name another account holds is refused, letter case aside; the next is taken, and the login
    // goes on to the tutorial world (the name prompt before the world assignment).
    let id = harness.allow_unnamed(newcomer).await;
    let mut player = login_with(harness.as_addr(), naming(newcomer, &["veteran", "Newbie"])).await;
    let events = held(&mut player).await;
    let refused = events
        .iter()
        .position(|e| matches!(e, Event::NameRefused { code: 1 }));
    let taken = events.iter().position(|e| *e == Event::NameAccepted);
    assert!(refused.is_some() && taken > refused, "{events:?}");
    assert_eq!(player.world_kind(), None, "a tutorial world");
    let mut store = Store::open(&harness.db_path).unwrap();
    let named = store.accounts().get(libretrv_store::AccountId(id as i64));
    assert_eq!(
        named.unwrap().unwrap().display_name.as_deref(),
        Some("Newbie")
    );
    player.close().await;

    // Named now, it is not asked again.
    let mut again = login_with(harness.as_addr(), client_config(newcomer)).await;
    assert!(!held(&mut again).await.contains(&Event::NameAccepted));
    again.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn name_box_takes_code_first() {
    // An invite, and a Glyph-era account with a setup code that holds an item (no fresh account).
    let veteran = 900_000_000_000_905;
    let prepare: Prepare = Box::new(move |store: &mut Store| {
        let admin = Actor::Admin { uid: 1, pid: 1 };
        let code = |kind, text, account| NewCode {
            kind,
            code: digest(text),
            account,
            uses: 1,
            expires_at: None,
            note: None,
            inviter: None,
            claim: None,
        };
        let invite = code(CodeKind::Invite, "ABCDE23456", None);
        store.auth().create_code(admin, &invite).unwrap();
        let account = store
            .accounts()
            .allow(admin, &veteran.to_string(), Some("Veteran"))
            .unwrap();
        store.import().skip(admin, account.id).unwrap();
        let block = libretrv_store::ItemRow {
            container: 3,
            slot: 0,
            prefab: "placeable/block/primal/grey".to_owned(),
            count: 1,
            data: None,
        };
        store.items().write(account.id, &[block], &[]).unwrap();
        let setup = code(CodeKind::Setup, "WXYZ234567", Some(account.id));
        store.auth().create_code(admin, &setup).unwrap();
    });
    let harness = Harness::start_with(Options {
        content: Some(tutorial_entry()),
        auth: Some(libretrvd::AuthSettings::libre(&TICKET_KEY)),
        prepare: Some(prepare),
        ..Options::default()
    })
    .await;
    let endpoint = harness.auth_addr();
    let first_login = |name: &str, entries: &[&str]| {
        let body = format!("username={name}&password=correct+horse&channel=131");
        let entries: Vec<String> = entries.iter().map(|entry| (*entry).to_owned()).collect();
        async move {
            let asked = post(endpoint, "/auth/v1_2", &body).await;
            assert_eq!(asked.status, 200, "a new name begins a sign-up");
            let mut config = config_for(TestIdentity::issued(&asked.body).unwrap());
            config.names = entries;
            config
        }
    };

    // The box opens with its text; a wrong code is told; the invite is taken and the box asks for
    // the name, and the login goes on to the tutorial. The test client types its next entry at
    // the prompt and at every text, so it runs one entry ahead of the answers.
    let config = first_login("Newbie", &["NOPE", "abcde23456", "Newbie", "spare"]).await;
    let mut player = login_with(harness.as_addr(), config).await;
    let events = held(&mut player).await;
    let named = (events.into_iter())
        .filter(|e| matches!(e, Event::NameRefused { .. } | Event::NameAccepted));
    let refused = Event::NameRefused { code: 1 };
    assert_eq!(
        named.collect::<Vec<_>>(),
        [
            refused.clone(),
            refused.clone(),
            refused,
            Event::NameAccepted
        ],
        "the opening text, the wrong code, the invite taken, the name taken"
    );
    assert_eq!(player.world_kind(), None, "a tutorial world");
    let mut store = Store::open(&harness.db_path).unwrap();
    let login = store.auth().login("Newbie").unwrap().unwrap();
    assert!(!login.is_provisional());
    let named = store.accounts().get(login.account).unwrap().unwrap();
    assert_eq!(named.display_name.as_deref(), Some("Newbie"));
    player.close().await;

    // A setup code in the box moves a new login onto the veteran, which keeps its name and
    // profile and goes to the hub; the sign-up's own account is gone.
    let config = first_login("OldHand", &["wxyz234567", "spare"]).await;
    let begun = store.auth().login("OldHand").unwrap().unwrap().account;
    let mut player = login_with(harness.as_addr(), config).await;
    assert!(held(&mut player).await.contains(&Event::NameAccepted));
    assert_eq!(player.world_kind(), Some(10), "the hub");
    let login = store.auth().login("OldHand").unwrap().unwrap();
    assert_eq!(login.wire_id, veteran);
    assert!(store.accounts().get(begun).unwrap().is_none());
    player.close().await;
}
