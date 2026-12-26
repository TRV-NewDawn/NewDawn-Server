//! The stream overlay: a player makes its link on the account page, and the page behind it shows what the player picked.

mod support;

use std::sync::Arc;
use std::time::Duration;

use libretrv_admin::Request;
use libretrv_content::tables::{ItemCatalog, ItemDef};
use libretrv_store::auth::{Admission, SignUp};
use libretrv_store::{AccountId, Actor, EventKind, Store};
use libretrv_world::WorldContent;
use serde_json::{Value, json};
use support::web::{Browser, get};
use support::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const SITE: &str = "https://trv.example.org";
const HAT: &str = "item/zq_hat";

/// "Newbie", account 1, whose profile is private, with a rare drop.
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
    let drop = json!({"item": HAT, "source": "boss"});
    let mut events = store.events();
    (events.record(EventKind::RareDrop, Some(AccountId(1)), &drop)).unwrap();
}

fn content() -> Arc<WorldContent> {
    let hat = ItemDef::new(HAT);
    let name = hat.name_key.clone();
    let mut content = Arc::unwrap_or_clone(libretrvd::world::tables::placeholder())
        .with_items(ItemCatalog::from_items(vec![hat]));
    content.names.insert(name, "Zq Hat".to_owned());
    Arc::new(content)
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

    /// What the page is told to show next.
    async fn shows(&mut self) -> Value {
        let told = self.until("event: show\n").await;
        let (_, data) = told.rsplit_once("data: ").unwrap();
        serde_json::from_str(data.trim()).unwrap()
    }
}

/// The overlay's path, as the account page of `browser` gives it.
async fn path_of(browser: &Browser) -> String {
    let page = browser.get("/").await.body;
    let (_, rest) = page.split_once(&format!("{SITE}/overlay/")).unwrap();
    format!("/overlay/{}", rest.split('"').next().unwrap())
}

async fn switch(harness: &Harness, on: bool) {
    let params = json!({"on": on, "features": ["stream_overlay"]});
    let request = Request::from_method_params("feature.set", Some(params)).unwrap();
    harness.admin().await.call(&request).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_overlay_shows_what_its_player_picked() {
    let auth = libretrvd::AuthSettings::libre(&[9; libretrv_codec::SIGNING_KEY_LEN]);
    let mut harness = Harness::start_with(Options {
        auth: Some(auth.with_api(SITE)),
        prepare: Some(Box::new(prepare)),
        world_content: Some(content()),
        ..Options::default()
    })
    .await;
    let addr = harness.auth_addr();
    let mut browser = Browser::signed_in(addr, "zqlogin", "old+horse+1").await;
    switch(&harness, false).await;
    assert!(!browser.get("/").await.body.contains("stream-overlay"));
    assert_eq!(
        browser.submit("/stream-overlay", "drops=1").await.status,
        404
    );
    assert_eq!(get(addr, "/overlay.js").await.status, 404);
    switch(&harness, true).await;
    assert_eq!(get(addr, "/overlay.js").await.status, 200);
    let none = browser.submit("/stream-overlay", "text=dark").await;
    assert_eq!(none.status, 400, "it shows something");
    let other = browser.post("/stream-overlay", "csrf=no&drops=1").await;
    assert_eq!(other.status, 403);

    let made = "mastery=1&power_rank=1&drops=1&timers=1&text=dark&size=large";
    assert_eq!(browser.submit("/stream-overlay", made).await.status, 303);
    let path = path_of(&browser).await;
    let page = get(addr, &path).await;
    assert_eq!(page.status, 200);
    let policy = page.header("content-security-policy").unwrap();
    assert!(policy.contains("frame-ancestors 'none'"));
    assert!(page.header("set-cookie").is_none());
    assert!(page.body.contains("background: transparent"));

    let mut stream = Stream::open(&harness, &path).await;
    let first = stream.until("event: clock\n").await;
    assert!(!first.to_ascii_lowercase().contains("set-cookie"));
    let shows = stream.shows().await;
    assert_eq!(
        (&shows["dark"], &shows["size"]),
        (&json!(true), &json!("large"))
    );
    assert_eq!(shows["mastery"], 1);
    assert_eq!(shows["drops"][0]["item"], "Zq Hat");
    let timers = shows["timers"].as_array().unwrap();
    assert!(
        timers
            .iter()
            .any(|timer| timer["name"].as_str().unwrap().starts_with("Daily reset"))
    );
    let told = shows.to_string();
    assert!(!told.contains("zqlogin") && !told.contains("Newbie") && !told.contains("account"));

    // Another choice reaches the open page at once, and its link stays.
    browser
        .submit("/stream-overlay", "drops=1&text=light&size=nonsense")
        .await;
    let shows = stream.shows().await;
    let keys: Vec<_> = shows.as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["dark", "drops", "size"]);
    assert_eq!(shows["size"], "medium");
    assert_eq!(path_of(&browser).await, path);

    // Another link ends the one before, and the end ends all.
    browser.submit("/stream-overlay/link", "").await;
    stream.until("event: end\n").await;
    assert_eq!(get(addr, &path).await.status, 404);
    let path = path_of(&browser).await;
    let mut stream = Stream::open(&harness, &path).await;
    stream.shows().await;
    browser.submit("/stream-overlay/end", "").await;
    stream.until("event: end\n").await;
    let gone = get(addr, &path).await;
    assert_eq!(gone.status, 404);
    assert!(gone.body.contains("background: transparent"));
    assert_eq!(get(addr, &format!("{path}/live")).await.status, 404);
    assert_eq!(browser.submit("/stream-overlay/link", "").await.status, 409);
    harness.stop().await;
}
