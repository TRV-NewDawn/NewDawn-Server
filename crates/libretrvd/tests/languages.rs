//! The website and the mails in the reader's language, end to end.

mod support;

use libretrv_admin::Request;
use libretrv_store::auth::{Admission, SignUp};
use libretrv_store::{AccountId, Actor, Store};
use serde_json::json;
use support::mail::MailSink;
use support::web::{Answer, Browser, get, get_with, post_with};
use support::*;

const COOKIE: &str = "__Host-trv-language";

fn prepare(store: &mut Store) {
    use argon2::PasswordHasher;

    let hash = argon2::Argon2::default()
        .hash_password_with_salt(b"old horse 1", &[7; 16])
        .unwrap()
        .to_string();
    let sign_up = SignUp {
        player_name: None,
        login_name: "Newbie",
        password_hash: &hash,
        code: None,
        email: None,
        admission: Admission {
            open: true,
            invites: false,
            approval: false,
        },
    };
    let mut auth = store.auth();
    let account = auth.sign_up(Actor::server(), &sign_up).unwrap().account();
    (auth.set_email(Actor::server(), account, "newbie@example.org")).unwrap();
    let named = (store.accounts()).choose_name(Actor::server(), account, "Newbie");
    named.unwrap().unwrap();
}

async fn start() -> (Harness, MailSink) {
    let mail = MailSink::start().await;
    let port = mail.port;
    let auth = libretrvd::AuthSettings::libre(&[9; libretrv_codec::SIGNING_KEY_LEN]);
    let harness = Harness::start_with(Options {
        auth: Some(auth.with_web_signup().with_api("https://trv.example.org")),
        prepare: Some(Box::new(move |store: &mut Store| {
            prepare(store);
            MailSink::prove(port, store);
        })),
        ..Options::default()
    });
    (harness.await, mail)
}

async fn admin(harness: &Harness, method: &str, params: serde_json::Value) {
    let request = Request::from_method_params(method, Some(params)).unwrap();
    harness.admin().await.call(&request).await.unwrap();
}

async fn switch(harness: &Harness, on: bool) {
    let set = json!({"on": on, "features": ["languages"]});
    admin(harness, "feature.set", set).await;
}

/// The language that the page says it is in, which its answer may not be kept for others.
fn language(page: &Answer) -> &str {
    let varies = page.header("vary").unwrap();
    assert!(varies.contains("Cookie") && varies.contains("Accept-Language"));
    assert_eq!(page.header("cache-control"), Some("no-store"));
    let (_, rest) = page.body.split_once("<html lang=\"").unwrap();
    rest.split('"').next().unwrap()
}

/// The text of a quoted-printable mail.
fn read(mail: &str) -> String {
    let mail = mail.replace("=\r\n", "");
    let bytes = mail.as_bytes();
    let (mut text, mut at) = (Vec::new(), 0);
    while at < bytes.len() {
        let hex = (bytes[at] == b'=')
            .then(|| mail.get(at + 1..at + 3))
            .flatten();
        match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            Some(byte) => {
                text.push(byte);
                at += 3;
            }
            None => {
                text.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&text).into_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_the_feature_all_is_english() {
    let (mut harness, _mail) = start().await;
    let addr = harness.auth_addr();
    switch(&harness, false).await;
    let cookie = format!("{COOKIE}=de");
    let asks = [
        ("Accept", "text/html"),
        ("Accept-Language", "de"),
        ("Cookie", cookie.as_str()),
    ];
    for path in ["/", "/join", "/forgot", "/leaderboards", "/nothing"] {
        let page = get_with(addr, path, &asks).await;
        assert!(page.body.contains("<html lang=\"en\""), "{path}");
        assert!(!page.body.contains("/language"), "{path}");
        assert!(page.header("vary").is_none(), "{path}");
    }
    let mut browser = Browser::new(addr);
    let pick = browser.post("/language", "language=de&back=/").await;
    assert_eq!(pick.status, 404);
    assert!(pick.header("set-cookie").is_none());
    harness.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pick_comes_before_the_account_and_the_browser() {
    let (mut harness, _mail) = start().await;
    let addr = harness.auth_addr();
    switch(&harness, true).await;
    assert_eq!(language(&get(addr, "/").await), "en");
    for (asked, answered) in [
        ("fr-CA, en;q=0.8", "fr"),
        ("pt-BR", "pt-PT"),
        ("nl, ja;q=0.5", "ja"),
        ("nl", "en"),
    ] {
        let page = get_with(addr, "/", &[("Accept-Language", asked)]).await;
        assert_eq!(language(&page), answered, "{asked}");
    }

    let mut browser = Browser::new(addr);
    let picked = browser
        .post("/language", "language=ru&back=%2Fforgot%3Fa%3Db")
        .await;
    assert_eq!(picked.status, 303);
    assert_eq!(picked.header("location"), Some("/forgot?a=b"));
    let kept = picked.header("set-cookie").unwrap();
    assert!(kept.starts_with(&format!("{COOKIE}=ru;")), "{kept}");
    for part in ["Secure", "HttpOnly", "SameSite=", "Path=/"] {
        assert!(kept.contains(part), "{kept}");
    }
    assert_eq!(language(&browser.get("/forgot").await), "ru");
    let missing = [("Accept", "text/html"), ("Cookie", browser.cookie.as_str())];
    let missing = get_with(addr, "/nothing", &missing).await;
    assert_eq!((missing.status, language(&missing)), (404, "ru"));

    // Neither an unknown language, another site's form nor an address elsewhere does anything.
    let mut other = Browser::new(addr);
    let unknown = other
        .post("/language", "language=xx&back=%2F%2Fexample.org")
        .await;
    assert_eq!(unknown.header("location"), Some("/"));
    assert!(unknown.header("set-cookie").is_none());
    let foreign = [("Sec-Fetch-Site", "cross-site")];
    let foreign = post_with(addr, "/language", &foreign, "language=de&back=/").await;
    assert_eq!(foreign.status, 403);

    // Signed in, the account keeps the pick and another browser of it reads the same.
    let mut browser = Browser::signed_in(addr, "Newbie", "old+horse+1").await;
    browser.post("/language", "language=th&back=/").await;
    let mut second = Browser::signed_in(addr, "Newbie", "old+horse+1").await;
    let page = second.get("/").await;
    assert_eq!(language(&page), "th");
    assert!(
        page.body
            .contains("<option value=\"th\" lang=\"th\" selected>")
    );
    second.post("/language", "language=ko&back=/").await;
    assert_eq!(language(&browser.get("/").await), "th", "its own pick");
    assert_eq!(language(&second.get("/").await), "ko");
    harness.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mails_are_in_the_language_of_their_reader() {
    let (mut harness, mut mail) = start().await;
    let addr = harness.auth_addr();
    switch(&harness, true).await;

    let open = json!({"mode": "open", "approval": false});
    admin(&harness, "auth.signup", open).await;

    // Before there is an account: the page's.
    let mut guest = Browser::new(addr);
    guest.post("/language", "language=de&back=/").await;
    let form = "name=Zqname&login=Zqlogin&email=zq%40example.org&password=correct+horse&\
                password2=correct+horse";
    let asked = guest.post("/register", form).await;
    assert_eq!(
        asked.header("location"),
        Some("/join/code"),
        "{}",
        asked.body
    );
    let told = read(&mail.next().await.text);
    assert!(told.contains("<html lang=\"de\""), "{told}");
    let (_, rest) = told.split_once("Code ist ").unwrap();
    let code = format!("code={}", &rest[..6]);
    assert_eq!(guest.post("/join/code", &code).await.status, 303);
    let mut store = Store::open(&harness.db_path).unwrap();
    let theirs = store.auth().language(AccountId(2)).unwrap();
    assert_eq!(theirs.as_deref(), Some("de"));

    // After that: the account's, whoever asks.
    let mut newbie = Browser::signed_in(addr, "Newbie", "old+horse+1").await;
    newbie.post("/language", "language=ja&back=/").await;
    let mut other = Browser::new(addr);
    other.post("/language", "language=fr&back=/").await;
    let asked = other.post("/forgot", "who=Newbie").await;
    assert!(asked.body.contains("lang=\"fr\"") || asked.status == 303);
    let told = mail.next().await;
    assert_eq!(told.to, "newbie@example.org");
    assert!(read(&told.text).contains("<html lang=\"ja\""));

    switch(&harness, false).await;
    newbie
        .submit("/delete", "password=old+horse+1&name=Newbie")
        .await;
    let told = read(&mail.next().await.text);
    assert!(told.contains("<html lang=\"en\""), "{told}");
    harness.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_players_type_stays_text_in_every_language() {
    let (mut harness, _mail) = start().await;
    let addr = harness.auth_addr();
    switch(&harness, true).await;
    for tag in [
        "en", "de", "es", "fr", "ja", "ko", "pt-PT", "ru", "th", "zh-CN",
    ] {
        let mut browser = Browser::new(addr);
        let pick = format!("language={tag}&back=/");
        browser.post("/language", &pick).await;
        let typed = "%3Cb%3Ezq%22%7Bname%7D%3C%2Fb%3E";
        let signin = format!("login={typed}&password=x");
        for page in [
            browser.post("/signin", &signin).await,
            browser.get(&format!("/players?name={typed}")).await,
            browser.get(&format!("/market?name={typed}")).await,
        ] {
            assert_eq!(language(&page), tag);
            assert!(!page.body.contains("<b>zq"), "{tag}");
            assert!(!page.body.contains("zq\"{"), "{tag}");
        }
    }
    harness.stop().await;
}
