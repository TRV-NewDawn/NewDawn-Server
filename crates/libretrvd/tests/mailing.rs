//! The mail that admins write to players, end to end: opted in on the account page, shown before it goes, and ended
//! with the link in it.

mod support;

use std::time::Duration;

use libretrv_admin::{AdminError, ClientError, Request};
use libretrv_store::auth::{Admission, SignUp};
use libretrv_store::{Actor, Store};
use serde_json::{Value, json};

use support::mail::MailSink;
use support::web::{Browser, get, post};
use support::*;

const TICKET_KEY: [u8; libretrv_codec::SIGNING_KEY_LEN] = [9; libretrv_codec::SIGNING_KEY_LEN];

async fn call(harness: &Harness, method: &str, params: Value) -> Result<Value, AdminError> {
    let request = Request::from_method_params(method, Some(params).filter(|p| !p.is_null()));
    match harness.admin().await.call(&request.unwrap()).await {
        Ok(value) => Ok(value),
        Err(ClientError::Rpc(error)) => Err(error),
        Err(other) => panic!("{other}"),
    }
}

async fn switch(harness: &Harness, on: bool) {
    let set = json!({"on": on, "features": ["player_mail"]});
    call(harness, "feature.set", set).await.unwrap();
}

/// A server with "Newbie" and "Quiet", each with a confirmed address and the password "old horse 1", and "Bare"
/// without one.
async fn start() -> (Harness, MailSink) {
    use argon2::PasswordHasher;

    let mail = MailSink::start().await;
    let port = mail.port;
    let prepare = move |store: &mut Store| {
        let hash = argon2::Argon2::default()
            .hash_password_with_salt(b"old horse 1", &[7; 16])
            .unwrap()
            .to_string();
        for name in ["Newbie", "Quiet", "Bare"] {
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
            let mut auth = store.auth();
            let account = auth.sign_up(Actor::server(), &sign_up).unwrap().account();
            if name != "Bare" {
                let address = format!("{name}@example.org");
                let set = auth.set_email(Actor::server(), account, &address);
                set.unwrap();
            }
            let named = (store.accounts()).choose_name(Actor::server(), account, name);
            named.unwrap().unwrap();
        }
        MailSink::prove(port, store);
    };
    let auth = libretrvd::AuthSettings::libre(&TICKET_KEY)
        .with_web_signup()
        .with_api("https://trv.example.org");
    let options = Options {
        auth: Some(auth),
        prepare: Some(Box::new(prepare)),
        ..Options::default()
    };
    (Harness::start_with(options).await, mail)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn news_goes_to_who_agreed_and_ends_with_its_link() {
    let (harness, mut mail) = start().await;
    let site = harness.auth_addr();
    let mut newbie = Browser::signed_in(site, "Newbie", "old+horse+1").await;
    let words = json!({"title": "Zq news", "text": "One.\n\nTwo & three."});
    let news = |receivers: u32| json!({"title": "Zq news", "text": "One.\n\nTwo & three.", "receivers": receivers});

    switch(&harness, false).await;
    assert!(!newbie.get("/").await.body.contains("/news-mail"));
    assert_eq!(newbie.submit("/news-mail", "news=1").await.status, 404);
    let off = call(&harness, "mail.preview", words.clone()).await;
    assert_eq!(off.unwrap_err().code, AdminError::INVALID_STATE);

    switch(&harness, true).await;
    let page = newbie.get("/").await.body;
    assert!(page.contains("name=\"news\" value=\"1\">"), "unticked");
    let nobody = call(&harness, "mail.preview", words.clone()).await.unwrap();
    assert_eq!(nobody["receivers"], 0);
    assert!(call(&harness, "mail.send", news(0)).await.is_err());

    let agreed = newbie.submit("/news-mail", "news=1").await;
    assert_eq!(agreed.header("location"), Some("/?done=news-mail"));
    assert!(newbie.get("/").await.body.contains("value=\"1\" checked>"));
    let mut bare = Browser::signed_in(site, "Bare", "old+horse+1").await;
    assert!(!bare.get("/").await.body.contains("/news-mail"));
    bare.submit("/news-mail", "news=1").await;

    let shown = call(&harness, "mail.preview", words).await.unwrap();
    assert_eq!(shown["receivers"], 1, "no address, no mail");
    assert!(shown["subject"].as_str().unwrap().ends_with(": Zq news"));
    assert!(shown["text"].as_str().unwrap().contains("Two & three."));
    let changed = call(&harness, "mail.send", news(2)).await;
    assert_eq!(changed.unwrap_err().code, AdminError::INVALID_STATE);
    let started = call(&harness, "mail.send", news(1)).await.unwrap();
    assert!(!started.to_string().contains("example.org"), "{started}");

    let arrived = mail.next().await;
    assert_eq!(arrived.to, "Newbie@example.org");
    let key = arrived.key_at("/unsubscribe?key=").unwrap();
    let header = format!("List-Unsubscribe: <https://trv.example.org/unsubscribe?key={key}>");
    assert!(arrived.text.contains(&header), "{}", arrived.text);
    assert!((arrived.text).contains("List-Unsubscribe-Post: List-Unsubscribe=One-Click"));

    // A scanner that opens the link ends nothing; the button, or a mail program's own post, does.
    let link = format!("/unsubscribe?key={key}");
    let opened = get(site, &link).await;
    assert!(opened.status == 200 && opened.body.contains("Mail me no more news"));
    let left = call(&harness, "mail.mailings", Value::Null).await.unwrap();
    assert_eq!(
        (&left["receivers"], &left["mailings"][0]["sent"]),
        (&json!(1), &json!(1))
    );
    let wrong = format!("/unsubscribe?key={}", "0".repeat(64));
    for (path, status) in [("/unsubscribe", 404), (wrong.as_str(), 404), (&link, 200)] {
        // Off, an old mail's link still works.
        switch(&harness, false).await;
        let ended = post(site, path, "List-Unsubscribe=One-Click").await;
        assert_eq!(ended.status, status, "{path}");
    }
    switch(&harness, true).await;
    let left = call(&harness, "mail.mailings", Value::Null).await.unwrap();
    assert_eq!(left["receivers"], 0);
    assert!(mail.is_quiet());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_player_is_written_to_a_few_times() {
    let (harness, mut mail) = start().await;
    switch(&harness, true).await;
    let to = |account: &str| json!({"title": "Zq", "text": "Hello.", "account": account});
    let bare = call(&harness, "mail.preview", to("Bare")).await.unwrap();
    assert_eq!(bare["receivers"], 0);
    let bare = call(&harness, "mail.send", to("Bare")).await;
    assert_eq!(bare.unwrap_err().code, AdminError::INVALID_STATE);
    for _ in 0..5 {
        call(&harness, "mail.send", to("Quiet")).await.unwrap();
        let arrived = mail.next().await;
        assert_eq!(arrived.to, "Quiet@example.org");
        assert!(!arrived.text.contains("List-Unsubscribe"));
    }
    let more = call(&harness, "mail.send", to("Quiet")).await;
    assert_eq!(more.unwrap_err().code, AdminError::INVALID_STATE);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(mail.is_quiet());
}
