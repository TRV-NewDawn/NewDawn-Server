//! The live map of a world: what the admins see, and what a public link shows until it ends.

mod support;

use std::time::Duration;

use libretrv_admin::Request;
use libretrv_admin::world_map::{MapLinks, WorldMap};
use libretrv_store::auth::{Admission, SignUp};
use libretrv_store::{Actor, Store};
use serde_json::{Value, json};
use support::web::{Browser, get, get_with};
use support::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const SITE: &str = "https://trv.example.org";

/// "Newbie", account 1, who can sign in to the site.
fn prepare(store: &mut Store) {
    use argon2::PasswordHasher;

    let hash = argon2::Argon2::default()
        .hash_password_with_salt(b"old horse 1", &[7; 16])
        .unwrap()
        .to_string();
    let sign_up = SignUp {
        player_name: None,
        login_name: "zqlogin",
        password_hash: &hash,
        code: None,
        email: None,
        admission: Admission {
            open: true,
            invites: true,
            approval: false,
        },
    };
    let made = store.auth().sign_up(Actor::server(), &sign_up).unwrap();
    let named = store
        .accounts()
        .choose_name(Actor::server(), made.account(), "Newbie");
    named.unwrap().unwrap();
}

async fn call(harness: &Harness, method: &str, params: Value) -> Result<Value, String> {
    let params = (!params.is_null()).then_some(params);
    let request = Request::from_method_params(method, params).unwrap();
    let mut admin = harness.admin().await;
    let answer = admin.call(&request).await;
    answer.map_err(|error| error.rpc().unwrap().message.clone())
}

async fn done(harness: &Harness, method: &str, params: Value) -> Value {
    let answer = call(harness, method, params).await;
    answer.unwrap_or_else(|why| panic!("{method}: {why}"))
}

struct Stream(TcpStream, String);

impl Stream {
    async fn open(harness: &Harness, path: &str) -> Self {
        let mut stream = TcpStream::connect(harness.auth_addr()).await.unwrap();
        let ask = format!("GET {path}/live HTTP/1.1\r\nHost: trv.example.org\r\n\r\n");
        stream.write_all(ask.as_bytes()).await.unwrap();
        Self(stream, String::new())
    }

    /// Reads until `text` came, and gives what came up to its line's end.
    async fn until(&mut self, text: &str) -> String {
        let read = async {
            loop {
                if let Some(at) = self.1.find(text)
                    && let Some(end) = self.1[at..].find("\n\n")
                {
                    return self.1.drain(..at + end + 2).collect();
                }
                let mut buffer = [0; 65536];
                let n = self.0.read(&mut buffer).await.unwrap();
                assert!(n > 0, "it closed before {text}: {}", self.1);
                self.1.push_str(&String::from_utf8_lossy(&buffer[..n]));
            }
        };
        let read = tokio::time::timeout(Duration::from_secs(60), read);
        read.await.unwrap_or_else(|_| panic!("{text} never came"))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_shows_the_map_until_it_ends() {
    let auth = libretrvd::AuthSettings::libre(&[9; libretrv_codec::SIGNING_KEY_LEN]);
    let mut harness = Harness::start_with(Options {
        auth: Some(auth.with_api(SITE)),
        prepare: Some(Box::new(prepare)),
        ..Options::default()
    })
    .await;
    let addr = harness.auth_addr();
    let world = json!({"kind": "adventure", "seed": 7, "tier": 0});
    done(&harness, "world.create", world).await;
    let other = harness.allow_and_skip(900_000_000_000_901, "Zqshy").await;
    for account in [1, other] {
        let puppet = json!({"account": account, "world": "novice", "visible": true});
        done(&harness, "puppet.add", puppet).await;
    }

    let on = json!({"on": true, "features": ["world_map"]});
    let off = json!({"on": false, "features": ["world_map"]});
    let ask = json!({"world": "novice"});
    done(&harness, "feature.set", off.clone()).await;
    assert!(call(&harness, "world.map", ask.clone()).await.is_err());
    assert_eq!(get(addr, "/worldmap.js").await.status, 404);
    let mut browser = Browser::signed_in(addr, "zqlogin", "old+horse+1").await;
    assert!(!browser.get("/").await.body.contains("on_maps"));
    done(&harness, "feature.set", on.clone()).await;
    assert_eq!(get(addr, "/worldmap.js").await.status, 200);
    assert_eq!(get(addr, "/map.js").await.status, 200);

    let map: WorldMap =
        serde_json::from_value(done(&harness, "world.map", ask.clone()).await).unwrap();
    let ground = map.ground.as_ref().unwrap();
    assert!(map.mapped);
    assert_eq!(ground.rows.len(), ground.across as usize);
    for row in &ground.rows {
        assert_eq!(
            row.iter().map(|[_, cells]| cells).sum::<u32>(),
            ground.across
        );
        assert!(
            row.iter()
                .all(|[at, _]| (*at as usize) < ground.biomes.len())
        );
    }
    assert_eq!(map.players.len(), 2);
    assert!(map.players.iter().all(|player| !player.public));
    let places = json!({"world": "novice", "places_only": true});
    assert!(done(&harness, "world.map", places).await["ground"].is_null());

    let hours = json!({"world": "novice", "hours": 2});
    let made: MapLinks =
        serde_json::from_value(done(&harness, "world.map_link", hours).await).unwrap();
    let link = &made.links[0];
    let path = link.url.strip_prefix(SITE).unwrap().to_owned();
    let key = path.strip_prefix("/map/").unwrap().to_owned();
    let audit = done(&harness, "audit.tail", json!({"n": 50}))
        .await
        .to_string();
    assert!(audit.contains("world.map_link") && !audit.contains(&key));

    let page = get(addr, &path).await;
    assert_eq!(page.status, 200);
    let policy = page.header("content-security-policy").unwrap();
    assert!(policy.contains("frame-ancestors 'none'") && policy.contains("script-src 'self'"));
    assert!(page.header("set-cookie").is_none());
    assert!(!page.body.contains("Newbie"));
    let wrong = format!("/map/{}", "0".repeat(64));
    assert_eq!(get(addr, &wrong).await.status, 404);
    assert_eq!(get(addr, &format!("{wrong}/live")).await.status, 404);

    let mut stream = Stream::open(&harness, &path).await;
    let first = stream.until("event: players\n").await;
    assert!(first.contains("event: ground\n") && first.contains("event: dungeons\n"));
    assert!(first.contains(r#"{"others":2,"players":[]}"#), "{first}");
    assert!(!first.contains("Newbie") && !first.contains("Zqshy") && !first.contains("account"));

    // One agrees, which the page says at once; a form that does not ask leaves it so.
    assert!(browser.get("/").await.body.contains("name=\"on_maps\""));
    browser.submit("/privacy", "asks_maps=1&on_maps=1").await;
    let agreed = stream.until("event: players\n").await;
    assert!(agreed.contains(r#""others":1"#) && agreed.contains("Newbie"));
    assert!(!agreed.contains("event: ground"), "{agreed}");
    assert!(!agreed.contains("Zqshy"));
    browser.submit("/privacy", "public_profile=1").await;
    let map = done(&harness, "world.map", ask.clone()).await;
    assert_eq!(map["players"][0]["public"], true);
    browser.submit("/privacy", "asks_maps=1").await;
    let left = stream.until("event: players\n").await;
    assert!(left.contains(r#""others":2"#) && !left.contains("Newbie"));

    // Few from one address.
    let mut more = Vec::new();
    for _ in 0..3 {
        let mut one = Stream::open(&harness, &path).await;
        one.until("event: players\n").await;
        more.push(one);
    }
    let live = format!("{path}/live");
    assert_eq!(get(addr, &live).await.status, 429);
    drop(more);
    let another = [("X-Forwarded-For", "203.0.113.9")];
    assert_eq!(get_with(addr, &wrong, &another).await.status, 404);

    // The feature going off, the link's end and the world's close each end it.
    done(&harness, "feature.set", off).await;
    stream.until("event: end\n").await;
    assert_eq!(get(addr, &path).await.status, 404);
    done(&harness, "feature.set", on).await;
    let mut stream = Stream::open(&harness, &path).await;
    stream.until("event: players\n").await;
    done(&harness, "world.map_end", json!({"id": link.id})).await;
    stream.until("event: end\n").await;
    assert_eq!(get(addr, &path).await.status, 404);
    assert_eq!(get(addr, &live).await.status, 404);
    let links = done(&harness, "world.map_links", Value::Null).await;
    assert_eq!(links["links"], json!([]));
    harness.stop().await;
}
