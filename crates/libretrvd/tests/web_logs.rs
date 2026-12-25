//! What the account page logs of a refusal: the address and, for a login trvd has, its account;
//! never the login name, the password or the code typed. And of a sign-up: neither its address nor
//! its code, nor the secrets it is sent and checked with.

mod support;

use libretrv_store::{Actor, SiteSecret, SiteSetting, Store};
use support::mail::{MailSink, human_check};
use support::web::{Browser, asks, consent, post};
use support::*;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// An account with the login "Zqlogin" and the password "old horse 1".
fn prepare(store: &mut Store) {
    use argon2::PasswordHasher;
    use libretrv_store::auth::{Admission, SignUp};

    let hash = argon2::Argon2::default()
        .hash_password_with_salt(b"old horse 1", &[7; 16])
        .unwrap()
        .to_string();
    let sign_up = SignUp {
        player_name: None,
        login_name: "Zqlogin",
        password_hash: &hash,
        code: None,
        email: None,
        admission: Admission {
            open: true,
            invites: true,
            approval: false,
        },
    };
    store.auth().sign_up(Actor::server(), &sign_up).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusals_log_the_address_and_nothing_typed() {
    let captured = Captured::default();
    let sink = captured.clone();
    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::new("trace"))
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(move || sink.clone()),
        )
        .init();

    let key = [9; libretrv_codec::SIGNING_KEY_LEN];
    let mut mail = MailSink::start().await;
    let port = mail.port;
    let verify = human_check("play.example.org").await;
    let auth = libretrvd::AuthSettings::libre(&key)
        .with_api("https://trv.example.org")
        .with_web_signup()
        .with_open_sign_up()
        .with_captcha_at(&verify);
    let harness = Harness::start_with(Options {
        auth: Some(auth),
        prepare: Some(Box::new(move |store| {
            prepare(store);
            MailSink::prove(port, store);
            let site_key = [(SiteSetting::CaptchaKey, Some("site"))];
            let secret = [(SiteSecret::CaptchaSecret, Some("zq-secret"))];
            let mut site = store.moderation();
            site.set_site(Actor::server(), &site_key, &secret).unwrap();
        })),
        ..Options::default()
    })
    .await;
    let endpoint = harness.auth_addr();

    let mut browser = Browser::signed_in(endpoint, "Zqlogin", "old+horse+1").await;
    let unknown = "login=Zqtypedname&password=Zqtypedword";
    assert_eq!(post(endpoint, "/signin", unknown).await.status, 401);
    let wrong = "login=Zqlogin&password=Zqtypedword";
    assert_eq!(post(endpoint, "/signin", wrong).await.status, 401);
    let form = "password=Zqtypedword&new_password=Zqnewword1&new_password2=Zqnewword1";
    assert_eq!(browser.submit("/password", form).await.status, 401);
    let code = "code=ZQTYPEDCODE&login=Zqother&password=Zqnewword1&password2=Zqnewword1";
    assert_eq!(post(endpoint, "/code", code).await.status, 400);
    let made_up = "code=ZQZQ-ZQZQ-ZQZQ-ZQZQ&login=Zqother&password=Zqnewword1&password2=Zqnewword1";
    assert_eq!(post(endpoint, "/code", made_up).await.status, 400);

    let form = "name=Zqplayer&login=Zqjoined&email=zqaddress%40example.org&password=Zqnewword1&\
                password2=Zqnewword1&cf-turnstile-response=human";
    let asked = browser.post("/register", form).await;
    assert_eq!(asked.header("location"), Some("/join/code"));
    let arrived = mail.next().await;
    let mailed = arrived.code().unwrap().to_owned();
    let made = browser.post("/join/code", &format!("code={mailed}")).await;
    assert_eq!(made.header("location"), Some("/?done=made"));

    let mut browser = Browser::signed_in(endpoint, "Zqlogin", "old+horse+1").await;
    let asked = post(
        endpoint,
        "/forgot",
        "who=Zqjoined&cf-turnstile-response=human-forgot",
    )
    .await;
    assert_eq!(asked.header("location"), Some("/forgot?done=sent"));
    let key = mail.next().await.key().unwrap();
    assert_eq!(
        post(endpoint, "/reset", &format!("token={key}"))
            .await
            .status,
        200
    );
    let form = format!("token={key}&password=Zqthirdword1&password2=Zqthirdword1");
    let set = post(endpoint, "/reset/password", &form).await;
    assert_eq!(set.header("location"), Some("/?done=reset"));
    mail.next().await;
    let app = serde_json::json!({
        "name": "Zq app", "about": "Shows things.", "redirects": [support::web::BACK], "scopes": ["profile"],
    });
    let app = libretrv_admin::Request::from_method_params("api.app_add", Some(app)).unwrap();
    let app: libretrv_admin::ApiAppIssued = harness.admin().await.call_as(&app).await.unwrap();
    let (client, secret) = (app.app.client_id, app.secret.unwrap());
    let given = consent(&mut browser, &asks(&client, "profile"), &["profile"]).await;
    let form = format!(
        "grant_type=authorization_code&code={given}&redirect_uri={}&code_verifier={}&client_id={client}\
         &client_secret={secret}",
        support::web::encoded(support::web::BACK),
        support::web::VERIFIER,
    );
    let tokens = post(endpoint, "/oauth/token", &form).await.body;
    let tokens: serde_json::Value = serde_json::from_str(&tokens).unwrap();
    let (access, refresh) = (&tokens["access_token"], &tokens["refresh_token"]);

    let log = captured.text();
    let lines = |what: &str| -> Vec<&str> {
        let lines = log.lines().filter(|line| line.contains(what));
        lines.collect()
    };
    let refused = lines("account page: a password refused");
    assert_eq!(refused.len(), 3, "{refused:#?}");
    for (line, account, form) in [
        (refused[0], false, "signin"),
        (refused[1], true, "signin"),
        (refused[2], true, "password"),
    ] {
        assert!(
            line.contains(" INFO ") && line.contains("peer=127.0.0.1"),
            "{line}"
        );
        assert_eq!(line.contains("account=1"), account, "{line}");
        assert!(line.contains(&format!("form=\"{form}\"")), "{line}");
    }
    let allowed = lines("account page: an app allowed");
    assert!(
        allowed.len() == 1 && allowed[0].contains("app=1"),
        "{allowed:#?}"
    );
    assert_eq!(lines("API: tokens issued").len(), 1);
    let refused = lines("account page: a sign-up refused");
    assert_eq!(refused.len(), 2, "{refused:#?}");
    for line in refused {
        assert!(
            line.contains("peer=127.0.0.1") && line.contains("field=\"code\""),
            "{line}"
        );
    }
    let log = log.to_ascii_lowercase();
    for typed in [
        "zqtypedname",
        "zqtypedword",
        "zqnewword1",
        "zqtypedcode",
        "zqzq",
        "zqlogin",
        "zqjoined",
        "zqaddress",
        "zq-secret",
        "zqthirdword1",
        &key,
        &mailed,
        &secret[5..],
        &given[5..],
        &access.as_str().unwrap()[5..],
        &refresh.as_str().unwrap()[5..],
        "s%26t",
    ] {
        assert!(!log.contains(typed), "{typed}");
    }
}
