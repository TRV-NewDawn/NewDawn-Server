//! The build showcase, end to end: a player sends a build, the server draws it, a moderator lets it, others vote, and
//! the round ends with its winner on the front page.

mod support;

use std::collections::BTreeMap;

use libretrv_admin::{AdminClient, ClientError, Request};
use libretrv_store::auth::{Admission, SignUp};
use libretrv_store::clubs::NewClub;
use libretrv_store::{AccountId, Actor, Store};
use libretrv_world::{Block, BlockCatalog, LOT_DIMS, voxels};
use serde_json::{Value, json};

use support::web::{Answer, Browser, get};
use support::*;

const TICKET_KEY: [u8; libretrv_codec::SIGNING_KEY_LEN] = [9; libretrv_codec::SIGNING_KEY_LEN];

fn player(store: &mut Store, name: &str, minutes: i64) -> AccountId {
    use argon2::PasswordHasher;

    let hash = argon2::Argon2::default()
        .hash_password_with_salt(b"old horse 1", &[7; 16])
        .unwrap()
        .to_string();
    let sign_up = SignUp {
        player_name: None,
        login_name: name,
        password_hash: &hash,
        code: None,
        email: None,
        admission: Admission {
            open: true,
            invites: true,
            approval: false,
        },
    };
    let account = store
        .auth()
        .sign_up(Actor::server(), &sign_up)
        .unwrap()
        .account();
    let shown = format!("Zq_{name}");
    let named = store
        .accounts()
        .choose_name(Actor::server(), account, &shown);
    named.unwrap().unwrap();
    let metric = libretrv_content::tables::player_metric("SecondsLoggedIn").unwrap();
    let rows = [(account, vec![(metric, minutes * 60)])];
    store.metrics().upsert(&rows, &[]).unwrap();
    account
}

/// A box of `dims` with a row of blocks at height `y`.
fn row_of_blocks(blocks: &BlockCatalog, dims: [u32; 3], y: u32) -> Vec<u8> {
    let id = blocks.iter().next().unwrap().id;
    let plane = dims[0] * dims[2];
    let row: BTreeMap<u32, Block> = (0..5)
        .map(|x| (y * plane + x, Block::Palette(id)))
        .collect();
    voxels::encode(dims, &row, blocks).unwrap()
}

/// Ann with a cornerstone, Bob with an empty one, Cat with a club world that Dan is a member of.
fn prepare(store: &mut Store) {
    let content = libretrvd::world::tables::placeholder();
    let [ann, bob, cat, dan] = ["Ann", "Bob", "Cat", "Dan"].map(|name| player(store, name, 400));
    player(store, "New", 10);
    let saves = [
        (ann, row_of_blocks(&content.blocks, LOT_DIMS, 60)),
        (bob, row_of_blocks(&content.blocks, LOT_DIMS, 3)),
    ];
    for (account, blob) in saves {
        store
            .cornerstones()
            .save(account, 0, None, &blob, None)
            .unwrap();
    }
    let club = NewClub {
        name: "Zq club".to_owned(),
        kind: 0,
        creator: cat,
        primary: true,
        position: 0,
        joined_at: 1_700_000_000,
        template: 1,
    };
    let made = store.clubs().create(Actor::server(), &club).unwrap();
    let member = libretrv_store::clubs::MemberRow {
        account: dan,
        rank: 3,
        ..made.members[0].clone()
    };
    store
        .clubs()
        .write(
            Actor::server(),
            None,
            &[libretrv_store::clubs::ClubChange::Member(member)],
        )
        .unwrap();
    let blob = row_of_blocks(&content.blocks, [32; 3], 5);
    store
        .chunk_edits()
        .upsert(made.club.world, 2, 3, 4, &blob)
        .unwrap();
}

async fn ask(admin: &mut AdminClient, method: &str, params: Value) -> Result<Value, String> {
    let request = Request::from_method_params(method, Some(params)).map_err(|e| e.to_string())?;
    match admin.call_for(None, &request).await {
        Ok(value) => Ok(value),
        Err(ClientError::Rpc(error)) => Err(error.message),
        Err(other) => panic!("{other}"),
    }
}

async fn send(browser: &mut Browser, build: &str, title: &str) -> Answer {
    let form = format!("build={build}&title={title}&text=Zq+text&agree=1");
    browser.submit("/showcase/send", &form).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_build_is_sent_let_voted_for_and_wins() {
    let harness = Harness::start_with(Options {
        auth: Some(libretrvd::AuthSettings::libre(&TICKET_KEY)),
        prepare: Some(Box::new(prepare)),
        ..Options::default()
    })
    .await;
    let addr = harness.auth_addr();
    let (mut admin, mut moderator) = (harness.admin().await, harness.moderator().await);
    let mut browsers = Vec::new();
    for name in ["Ann", "Bob", "Cat", "Dan", "New"] {
        browsers.push(Browser::signed_in(addr, name, "old+horse+1").await);
    }
    let [ann, bob, cat, dan, new] = browsers.as_mut_slice() else {
        unreachable!()
    };

    assert_eq!(send(ann, "cornerstone-0", "Zq").await.status, 409);
    let open = json!({"title": "Zq towers"});
    let refused = ask(&mut moderator, "showcase.open", open.clone()).await;
    assert!(refused.is_err(), "a moderator opens none");
    let got = ask(&mut admin, "showcase.open", open.clone())
        .await
        .unwrap();
    assert_eq!(got["rounds"][0]["minutes"], 300);
    assert!(ask(&mut admin, "showcase.open", open).await.is_err());

    let form = ann.get("/showcase/send").await.body;
    assert!(form.contains("In-Game Name") && form.contains("cornerstone-0"));
    let silent = "build=cornerstone-0&title=Zq";
    let refused = ann.submit("/showcase/send", silent).await;
    assert_eq!(refused.status, 400, "without the name's consent");
    let forged = ann
        .post(
            "/showcase/send",
            "csrf=zq&build=cornerstone-0&title=Zq&agree=1",
        )
        .await;
    assert_eq!(forged.status, 403);
    assert_eq!(send(ann, "club-1", "Zq").await.status, 400, "not its club");
    assert_eq!(send(dan, "club-1", "Zq").await.status, 400, "no officer");
    assert_eq!(send(bob, "cornerstone-0", "Zq").await.status, 400);
    let sent = send(ann, "cornerstone-0", "Zq+%3Cb%3Ecastle").await;
    assert_eq!(sent.header("location"), Some("/showcase/send?done=sent"));
    assert_eq!(send(ann, "cornerstone-0", "Zq").await.status, 409);
    let sent = send(cat, "club-1", "Zq+club+town").await;
    assert_eq!(sent.status, 303, "{}", sent.body);

    let public = get(addr, "/showcase").await.body;
    assert!(!public.contains("castle") && !public.contains("Zq_Ann"));
    assert_eq!(get(addr, "/showcase/picture/1.png").await.status, 404);
    assert_eq!(bob.get("/showcase/picture/1.png").await.status, 404);
    assert_eq!(ann.get("/showcase/picture/1.png").await.status, 200);
    let picture = ask(&mut moderator, "showcase.picture", json!({"id": 1})).await;
    assert!(
        picture.unwrap()["png"]
            .as_str()
            .unwrap()
            .starts_with("iVBOR")
    );
    for id in [1, 2] {
        let show = json!({"id": id, "show": true});
        ask(&mut moderator, "showcase.decide", show).await.unwrap();
    }
    let shown = get(addr, "/showcase/picture/1.png").await;
    assert_eq!(shown.header("content-type"), Some("image/png"));
    let public = get(addr, "/showcase").await.body;
    assert!(public.contains("Zq &lt;b&gt;castle") && public.contains("Cornerstone of Zq_Ann"));
    assert!(public.contains("Club world of Zq club, sent by Zq_Cat"));

    assert_eq!(ann.submit("/showcase/vote", "build=1").await.status, 403);
    assert_eq!(dan.submit("/showcase/vote", "build=2").await.status, 403);
    let early = new.submit("/showcase/vote", "build=1").await;
    assert!(early.status == 403 && early.body.contains("played for 5 hours"));
    assert_eq!(
        Browser::new(addr)
            .post("/showcase/vote", "build=1")
            .await
            .status,
        401
    );
    for _ in 0..2 {
        let voted = bob.submit("/showcase/vote", "build=1").await;
        assert_eq!(voted.header("location"), Some("/showcase?done=voted"));
    }
    assert_eq!(dan.submit("/showcase/vote", "build=1").await.status, 303);

    let closed = ask(&mut admin, "showcase.close", json!({"id": 1}))
        .await
        .unwrap();
    let builds = closed["builds"].as_array().unwrap();
    assert_eq!(
        (&builds[0]["place"], &builds[0]["votes"]),
        (&json!(1), &json!(2))
    );
    assert!(builds[1].get("place").is_none());
    let front = get(addr, "/").await.body;
    assert!(front.contains("id=\"showcase\"") && front.contains("castle"));
    assert!(!front.contains("Zq club town"));
    assert_eq!(bob.submit("/showcase/vote", "build=1").await.status, 404);

    let away = json!({"id": 1, "show": false, "reason": "Zq copied"});
    ask(&mut moderator, "showcase.decide", away).await.unwrap();
    assert!(!get(addr, "/").await.body.contains("castle"));
    assert!(ann.get("/showcase/send").await.body.contains("Zq copied"));
    assert_eq!(
        ann.submit("/showcase/withdraw", "build=2").await.status,
        404
    );
    assert_eq!(
        cat.submit("/showcase/withdraw", "build=2").await.status,
        303
    );

    let off = json!({"on": false, "features": ["showcase"]});
    ask(&mut admin, "feature.set", off).await.unwrap();
    assert_eq!(get(addr, "/showcase").await.status, 404);
    assert_eq!(ann.get("/showcase/picture/1.png").await.status, 404);
    assert_eq!(ann.submit("/showcase/vote", "build=1").await.status, 404);
    assert!(!get(addr, "/").await.body.contains("/showcase"));
    assert!(ask(&mut admin, "showcase.list", json!({})).await.is_err());
}
