//! trvd's HTTP API as an app and a browser use it: the public addresses, a player's consent, the tokens that come of
//! it and what ends them.

mod support;

use libretrv_admin::{ApiApp, ApiAppIssued, ApiStatus, Request};
use libretrv_store::auth::{Admission, SignUp};
use libretrv_store::{Actor, Store};
use serde_json::{Value, json};
use support::web::{
    Answer, BACK, Browser, VERIFIER, asks, consent, encoded, get, get_with, led_to, post, post_with,
};
use support::*;

const SITE: &str = "https://trv.example.org";

/// "Newbie", account 1, whose login name is another; and account 2, which has no name yet.
fn prepare(store: &mut Store) {
    use argon2::PasswordHasher;

    let hash = argon2::Argon2::default()
        .hash_password_with_salt(b"old horse 1", &[7; 16])
        .unwrap()
        .to_string();
    for login_name in ["zqlogin", "zqnameless"] {
        let sign_up = SignUp {
            player_name: None,
            login_name,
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
        if login_name == "zqlogin" {
            let named = store
                .accounts()
                .choose_name(Actor::server(), made.account(), "Newbie");
            named.unwrap().unwrap();
        }
    }
}

/// [`prepare`], with account 1's profile public.
fn prepare_public(store: &mut Store) {
    prepare(store);
    let shows = libretrv_store::Shows {
        profile: true,
        off_boards: false,
        ..libretrv_store::Shows::default()
    };
    let one = libretrv_store::AccountId(1);
    store.visibility().choose(one, shows).unwrap();
}

async fn server(on: bool) -> Harness {
    let auth = libretrvd::AuthSettings::libre(&[9; libretrv_codec::SIGNING_KEY_LEN]);
    let auth = if on { auth.with_api(SITE) } else { auth };
    Harness::start_with(Options {
        auth: Some(auth),
        prepare: Some(Box::new(prepare_public)),
        ..Options::default()
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn community_goals_are_told_while_they_are_on() {
    let harness = server(true).await;
    let addr = harness.auth_addr();
    let call = async |method: &str, params: Value| {
        let request = libretrv_admin::Request::from_method_params(method, Some(params)).unwrap();
        let answer: Result<Value, _> = harness.admin().await.call_as(&request).await;
        answer.unwrap()
    };
    let goal =
        json!({"title": "Zq", "counts": "ore", "target": 10, "ends": "2099-01-01T00:00:00Z"});
    call("goals.save", goal).await;
    let told = json(&get(addr, "/api/v1/goals").await);
    let goal = &told["goals"][0];
    assert_eq!(
        (&goal["state"], &goal["percent"]),
        (&json!("running"), &json!(0))
    );
    assert!(get(addr, "/api").await.body.contains("/api/v1/goals"));
    let off = json!({"on": false, "features": ["community_goals"]});
    call("feature.set", off).await;
    assert_eq!(get(addr, "/api/v1/goals").await.status, 404);
    for page in ["/api", "/api/v1/openapi.json"] {
        assert!(
            !get(addr, page).await.body.contains("/api/v1/goals"),
            "{page}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_page_sends_requests_while_that_is_on() {
    let harness = server(true).await;
    let addr = harness.auth_addr();
    let policy = "content-security-policy";
    let page = get(addr, "/api").await;
    assert!(
        page.header(policy)
            .unwrap()
            .contains("script-src 'self'; connect-src 'self';")
    );
    assert_eq!(page.body.matches("<script").count(), 1);
    assert!(
        page.body
            .contains("curl &#39;https://trv.example.org/api/v1/status&#39;")
    );
    for language in ["JavaScript", "Python", "C#", "Rust"] {
        assert!(
            page.body
                .contains(&format!("<summary>{language}</summary>"))
        );
    }
    assert!(
        page.body.contains("<option data-fields=\"[{"),
        "{}",
        page.body
    );
    assert!(!page.body.contains("/api/v1/live</option>"));
    let script = get(addr, "/api/try.js").await;
    assert_eq!(script.status, 200);
    assert!(
        script
            .header("content-type")
            .unwrap()
            .starts_with("text/javascript")
    );

    let off = json!({"on": false, "features": ["api_try"]});
    let _: Value = admin(&harness, "feature.set", off).await;
    let page = get(addr, "/api").await;
    assert_eq!(page.status, 200);
    assert!(!page.header(policy).unwrap().contains("script-src"));
    assert!(!page.body.contains("try.js") && !page.body.contains("Try it"));
    assert_eq!(get(addr, "/api/try.js").await.status, 404);
}

async fn admin<T: serde::de::DeserializeOwned>(
    harness: &Harness,
    method: &str,
    params: Value,
) -> T {
    let request = Request::from_method_params(method, Some(params)).unwrap();
    harness.admin().await.call_as(&request).await.unwrap()
}

async fn register(harness: &Harness, public: bool) -> ApiAppIssued {
    let app = json!({
        "name": "Zq <app>",
        "about": "Shows things.",
        "redirects": [BACK],
        "scopes": ["profile", "currencies", "inventory", "playtime", "claims", "collections", "stats", "clubs", "items", "friends", "trades", "listings"],
        "public": public,
    });
    admin(harness, "api.app_add", app).await
}

fn json(answer: &Answer) -> Value {
    serde_json::from_str(&answer.body).unwrap_or_else(|_| panic!("{}", answer.body))
}

/// An app's way to the tokens.
struct App<'a> {
    harness: &'a Harness,
    id: String,
    secret: String,
}

impl App<'_> {
    async fn send(&self, path: &str, fields: &str) -> Answer {
        let body = format!(
            "client_id={}&client_secret={}&{fields}",
            self.id, self.secret
        );
        post(self.harness.auth_addr(), path, &body).await
    }

    async fn redeem(&self, code: &str) -> Answer {
        let fields = format!(
            "grant_type=authorization_code&code={code}&redirect_uri={}&code_verifier={VERIFIER}",
            encoded(BACK)
        );
        self.send("/oauth/token", &fields).await
    }

    async fn refresh(&self, token: &str) -> Answer {
        let fields = format!("grant_type=refresh_token&refresh_token={token}");
        self.send("/oauth/token", &fields).await
    }

    async fn read(&self, path: &str, token: &str) -> Answer {
        let bearer = format!("Bearer {token}");
        let headers = [("Authorization", bearer.as_str())];
        get_with(self.harness.auth_addr(), path, &headers).await
    }
}

fn tokens(answer: &Answer) -> (String, String) {
    assert_eq!(answer.status, 200, "{}", answer.body);
    let answer = json(answer);
    let token = |name: &str| answer[name].as_str().unwrap().to_owned();
    (token("access_token"), token("refresh_token"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn api_is_off_until_switched_on() {
    let harness = server(false).await;
    let endpoint = harness.auth_addr();
    for path in [
        "/api",
        "/api/v1/status",
        "/oauth/authorize",
        "/.well-known/oauth-authorization-server",
    ] {
        let answer = get(endpoint, path).await;
        assert_eq!(
            (answer.status, json(&answer)["error"].as_str()),
            (404, Some("not_found")),
            "{path}"
        );
    }
    let status: ApiStatus = admin(&harness, "api.set", json!({"on": true})).await;
    assert!(status.on && status.switched);
    assert_eq!(get(endpoint, "/api/v1/status").await.status, 200);
    let status: ApiStatus = admin(&harness, "api.set", json!({"on": false})).await;
    assert!(!status.on);
    assert_eq!(get(endpoint, "/api/v1/status").await.status, 404);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn anyone_reads_what_players_see_of_each_other() {
    let harness = server(true).await;
    let endpoint = harness.auth_addr();

    let answer = get(endpoint, "/api/v1/status").await;
    assert_eq!(answer.status, 200);
    assert_eq!(answer.header("access-control-allow-origin"), Some("*"));
    assert_eq!(answer.header("cache-control"), Some("public, max-age=60"));
    let status = json(&answer);
    assert_eq!(status["players_online"], 0);
    let tag = answer.header("etag").unwrap();
    let again = get_with(endpoint, "/api/v1/status", &[("If-None-Match", tag)]).await;
    assert_eq!((again.status, again.body.as_str()), (304, ""));

    let player = get(endpoint, "/api/v1/players/nEwbie").await;
    assert_eq!(player.status, 200, "{}", player.body);
    assert!(!player.body.contains("zqlogin"), "{}", player.body);
    let player = json(&player);
    assert_eq!(
        (&player["id"], &player["name"]),
        (&json!(1), &json!("Newbie"))
    );
    assert_eq!(player["mastery"]["trv"], 1);
    let by_id = json(&get(endpoint, "/api/v1/players/by-id/1").await);
    assert_eq!(by_id, player);
    let places = json(&get(endpoint, "/api/v1/players/Newbie/boards").await);
    assert_eq!(places["name"], "Newbie");
    for path in [
        "players/zqlogin",
        "players/by-id/2",
        "players/Player2",
        "players/by-id/99",
        "players/by-id/x",
        "players/%ff",
        "boards/999999",
        "boards/x",
        "nothing",
        "",
    ] {
        let answer = get(endpoint, &format!("/api/v1/{path}")).await;
        assert_eq!(
            (answer.status, json(&answer)["error"].as_str()),
            (404, Some("not_found")),
            "{path}"
        );
    }

    let boards = json(&get(endpoint, "/api/v1/boards").await);
    if let Some(board) = boards["boards"].as_array().unwrap().first() {
        let path = format!("/api/v1/boards/{}", board["id"]);
        let page = json(&get(endpoint, &format!("{path}?page=2&per_page=500")).await);
        assert_eq!((&page["page"], &page["per_page"]), (&json!(2), &json!(100)));
        for wrong in ["page=0", "page=x", "per_page=-1", "period=first"] {
            assert_eq!(
                get(endpoint, &format!("{path}?{wrong}")).await.status,
                400,
                "{wrong}"
            );
        }
    }
    let scopes = json(&get(endpoint, "/api/v1/scopes").await);
    assert_eq!(scopes["scopes"].as_array().unwrap().len(), 13);
    let described = get(endpoint, "/api/v1/openapi.json").await;
    assert!(
        described
            .body
            .contains("https://trv.example.org/oauth/token")
    );
    assert!(
        get(endpoint, "/api")
            .await
            .body
            .contains("/api/v1/me/inventory")
    );
    let answer = post(endpoint, "/api/v1/status", "").await;
    assert_eq!((answer.status, answer.header("allow")), (405, Some("GET")));
    let answer = get(endpoint, "/oauth/token").await;
    assert_eq!((answer.status, answer.header("allow")), (405, Some("POST")));

    let mut answers = Vec::new();
    for _ in 0..60 {
        answers.push(get(endpoint, "/api/v1/status").await);
    }
    let last = answers.last().unwrap();
    assert_eq!(
        (last.status, last.header("ratelimit-remaining")),
        (429, Some("0"))
    );
    let wait: u64 = last.header("retry-after").unwrap().parse().unwrap();
    assert!((1..=60).contains(&wait), "{wait}");
}

/// [`prepare_public`], with a club of account 1 and of an invited account 2, and a vault club.
fn prepare_clubs(store: &mut Store) {
    prepare_public(store);
    for (kind, name) in ["Zq Crew", "Zq Vault"].into_iter().enumerate() {
        let club = libretrv_store::NewClub {
            name: name.to_owned(),
            kind: u8::try_from(kind).unwrap(),
            creator: libretrv_store::AccountId(1),
            primary: kind == 0,
            position: i64::try_from(kind).unwrap(),
            joined_at: 1_000,
            template: 2,
        };
        store.clubs().create(Actor::server(), &club).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn anyone_reads_clubs_prices_winners_events_and_finds_players() {
    let auth = libretrvd::AuthSettings::libre(&[9; libretrv_codec::SIGNING_KEY_LEN]);
    let harness = Harness::start_with(Options {
        auth: Some(auth.with_api(SITE)),
        prepare: Some(Box::new(prepare_clubs)),
        ..Options::default()
    })
    .await;
    let endpoint = harness.auth_addr();
    let read = async |path: &str| {
        let answer = get(endpoint, &format!("/api/v1/{path}")).await;
        (answer.status, json(&answer))
    };

    let (_, clubs) = read("clubs?name=ZQ").await;
    assert_eq!(clubs["total"], 1, "a vault club is not listed: {clubs}");
    let crew = &clubs["items"][0];
    assert_eq!(
        (&crew["name"], &crew["members"]),
        (&json!("Zq Crew"), &json!(1))
    );
    let page = format!("clubs/{}", crew["id"]);
    let (_, club) = read(&page).await;
    let newbie = json!([{"id": 1, "name": "Newbie", "rank": "President"}]);
    assert_eq!(club["public_members"], newbie);
    let mut browser = Browser::signed_in(endpoint, "zqlogin", "old+horse+1").await;
    let (_, found) = read("players?name=new").await;
    assert_eq!(found, json!({"items": [{"id": 1, "name": "Newbie"}]}));
    browser.submit("/privacy", "").await;
    let (_, club) = read(&page).await;
    assert_eq!(
        (&club["public_members"], &club["members"]),
        (&json!([]), &json!(1))
    );
    let (_, found) = read("players?name=new").await;
    assert_eq!(found, json!({"items": []}));

    for (path, status) in [
        ("clubs/999", 404),
        ("clubs/x", 404),
        ("players", 400),
        ("players?name=%20ne%20", 400),
        ("winners/1", 404),
        ("events?days=0", 400),
        ("market?page=0", 400),
    ] {
        assert_eq!(read(path).await.0, status, "{path}");
    }
    for (path, field) in [
        ("market", "items"),
        ("market?name=zq&item=zq", "items"),
        ("winners", "contests"),
        ("events?days=500", "items"),
    ] {
        let (status, answer) = read(path).await;
        assert!(
            status == 200 && answer[field].is_array(),
            "{path}: {answer}"
        );
    }

    let parts = json!({"on": false, "parts": ["club_list"]});
    let _: ApiStatus = admin(&harness, "api.set", parts).await;
    assert_eq!(read("clubs").await.1["error"], "off");

    let mut last = 0;
    for _ in 0..20 {
        last = read("players?name=new").await.0;
    }
    assert_eq!(last, 429);
    assert_eq!(read("status").await.0, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_player_hides_and_shows_its_profile() {
    let harness = server(true).await;
    let endpoint = harness.auth_addr();
    let mut browser = Browser::signed_in(endpoint, "zqlogin", "old+horse+1").await;
    let page = browser.get("/").await.body;
    assert!(page.contains("name=\"public_profile\" value=\"1\" checked"));
    assert!(page.contains("name=\"off_boards\" value=\"1\">"));
    assert_eq!(browser.post("/privacy", "").await.status, 403);
    assert_eq!(get(endpoint, "/api/v1/players/Newbie").await.status, 200);

    let hidden = browser.submit("/privacy", "off_boards=1").await;
    assert_eq!(hidden.header("location"), Some("/?done=privacy"));
    let nobody = get(endpoint, "/api/v1/players/ZqNobody").await;
    assert_eq!(nobody.status, 404);
    for path in ["Newbie", "by-id/1", "Newbie/boards", "by-id/1/boards"] {
        let answer = get(endpoint, &format!("/api/v1/players/{path}")).await;
        assert_eq!((answer.status, &answer.body), (404, &nobody.body), "{path}");
    }
    let page = browser.get("/").await.body;
    assert!(page.contains("name=\"public_profile\" value=\"1\">"));
    assert!(page.contains("name=\"off_boards\" value=\"1\" checked"));

    browser.submit("/privacy", "public_profile=1").await;
    assert_eq!(get(endpoint, "/api/v1/players/Newbie").await.status, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_player_lets_an_app_see_what_it_ticks() {
    let harness = server(true).await;
    let endpoint = harness.auth_addr();
    let issued = register(&harness, false).await;
    let app = App {
        harness: &harness,
        id: issued.app.client_id.clone(),
        secret: issued.secret.clone().unwrap(),
    };
    let asked = asks(&app.id, "profile+currencies+inventory");
    let page = format!("/oauth/authorize?{asked}");

    // From the app's site the browser keeps the sign-in's cookie back; the page leads on to itself.
    let from_app = [("Sec-Fetch-Site", "cross-site")];
    let bounced = get_with(endpoint, &page, &from_app).await;
    let onward = bounced
        .header("refresh")
        .unwrap()
        .strip_prefix("0; url=")
        .unwrap();
    assert_eq!(onward, format!("{page}&sent_on=1"));
    assert_eq!(bounced.header("access-control-allow-origin"), None);
    let sign_in = get_with(endpoint, onward, &from_app).await;
    assert!(sign_in.body.contains("name=\"next\""), "{}", sign_in.body);

    let mut browser = Browser::new(endpoint);
    let form = format!(
        "login=zqlogin&password=old+horse+1&next={}",
        encoded(&asked)
    );
    let signed_in = browser.post("/signin", &form).await;
    assert_eq!(signed_in.header("location"), Some(page.as_str()));

    let shown = browser.get(&page).await;
    assert_eq!(shown.status, 200);
    assert!(shown.body.contains("Zq &lt;app&gt; asks to see your data"));
    assert!(shown.body.contains("signed in as Newbie"));
    assert!(shown.body.contains("name=\"see_currencies\"") && !shown.body.contains("see_stats"));
    let policy = shown.header("content-security-policy").unwrap();
    assert!(
        policy.contains("form-action 'self' https://app.example.org;"),
        "{policy}"
    );
    assert!(policy.contains("frame-ancestors 'none'"));

    // Another site's form, one without the page's own word, and one with nothing ticked allow nothing.
    let allow = format!("answer=allow&see_profile=1&request={}", encoded(&asked));
    let elsewhere = [
        ("Cookie", browser.cookie.as_str()),
        ("Sec-Fetch-Site", "cross-site"),
    ];
    let answer = post_with(endpoint, "/oauth/authorize", &elsewhere, &allow).await;
    assert_eq!(answer.status, 403);
    assert_eq!(browser.post("/oauth/authorize", &allow).await.status, 403);
    let nothing = format!("answer=allow&request={}", encoded(&asked));
    assert_eq!(
        browser.submit("/oauth/authorize", &nothing).await.status,
        400
    );
    let refused = format!("answer=refuse&see_profile=1&request={}", encoded(&asked));
    let refused = browser.submit("/oauth/authorize", &refused).await;
    let location = refused.header("location").unwrap();
    assert!(
        location.starts_with(&format!("{BACK}&error=access_denied&")),
        "{location}"
    );
    assert_eq!(led_to(&refused, "state").as_deref(), Some("s%26t"));
    assert_eq!(
        led_to(&refused, "iss").as_deref(),
        Some("https%3A%2F%2Ftrv.example.org")
    );

    // A scope that was not asked for is not given, ticked or not.
    let code = consent(&mut browser, &asked, &["profile", "currencies", "stats"]).await;
    let answer = app.redeem(&code).await;
    assert_eq!(json(&answer)["scope"], "profile currencies");
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    let (access, refresh) = tokens(&answer);
    let me = app.read("/api/v1/me", &access).await;
    assert_eq!(me.header("cache-control"), Some("no-store"));
    assert!(!me.body.contains("zqlogin"), "{}", me.body);
    let me = json(&me);
    assert_eq!((&me["id"], &me["name"]), (&json!(1), &json!("Newbie")));
    let held = json(&app.read("/api/v1/me/currencies", &access).await);
    assert!(
        held["credits"].is_i64() && held["cubits"].is_i64(),
        "{held}"
    );
    let answer = app.read("/api/v1/me/inventory", &access).await;
    assert_eq!(answer.status, 403);
    let lacks = answer.header("www-authenticate").unwrap();
    assert_eq!(
        lacks,
        "Bearer error=\"insufficient_scope\", scope=\"inventory\""
    );
    assert_eq!(app.read("/api/v1/me", &refresh).await.status, 401);
    assert_eq!(
        get(endpoint, "/api/v1/me").await.header("www-authenticate"),
        Some("Bearer")
    );

    // A refresh token's second use ends the consent's tokens; the player's next consent works.
    let (second, _) = tokens(&app.refresh(&refresh).await);
    assert_eq!(app.read("/api/v1/me", &second).await.status, 200);
    let again = app.refresh(&refresh).await;
    assert_eq!(
        (again.status, json(&again)["error"].as_str()),
        (400, Some("invalid_grant"))
    );
    assert_eq!(app.read("/api/v1/me", &second).await.status, 401);

    // Withdrawn on the account page.
    let code = consent(&mut browser, &asked, &["profile"]).await;
    let (access, refresh) = tokens(&app.redeem(&code).await);
    let account = browser.get("/").await.body;
    assert!(account.contains("Zq &lt;app&gt;") && account.contains("action=\"/apps/withdraw\""));
    let form = format!("app={}", issued.app.id);
    let withdrawn = browser.submit("/apps/withdraw", &form).await;
    assert_eq!(withdrawn.header("location"), Some("/?done=withdrawn"));
    assert_eq!(app.read("/api/v1/me", &access).await.status, 401);
    assert_eq!(app.refresh(&refresh).await.status, 400);

    // Withdrawn in the launcher.
    let code = consent(&mut browser, &asked, &["profile"]).await;
    let (access, _) = tokens(&app.redeem(&code).await);
    let open = "username=zqlogin&password=old+horse+1";
    let opened = json(&post(endpoint, "/launcher/account/open", open).await);
    let grant = &opened["account"]["apps"][0];
    assert_eq!(
        (&grant["name"], &grant["app"]),
        (&"Zq <app>".into(), &issued.app.id.into())
    );
    assert_eq!(grant["sees"].as_array().unwrap().len(), 1);
    let form = format!(
        "app={}&session={}",
        issued.app.id,
        opened["session"].as_str().unwrap()
    );
    let withdrawn = json(&post(endpoint, "/launcher/account/apps/withdraw", &form).await);
    assert_eq!(withdrawn["did"], "withdrawn");
    assert!(withdrawn["account"]["apps"].as_array().unwrap().is_empty());
    assert_eq!(app.read("/api/v1/me", &access).await.status, 401);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_scope_reads_its_own_data() {
    let harness = server(true).await;
    let issued = register(&harness, true).await;
    assert!(issued.secret.is_none());
    let id = &issued.app.client_id;
    let all = [
        "profile",
        "inventory",
        "currencies",
        "playtime",
        "claims",
        "collections",
        "stats",
        "clubs",
        "items",
        "friends",
        "trades",
        "listings",
    ];
    let mut browser = Browser::signed_in(harness.auth_addr(), "zqlogin", "old+horse+1").await;
    let code = consent(&mut browser, &asks(id, &all.join("+")), &all).await;
    let form = |secret: &str| {
        format!(
            "grant_type=authorization_code&code={code}&redirect_uri={}&code_verifier={VERIFIER}&client_id={id}{secret}",
            encoded(BACK)
        )
    };
    let endpoint = harness.auth_addr();
    let answer = post(endpoint, "/oauth/token", &form("&client_secret=x")).await;
    assert_eq!(answer.status, 401, "a public app has no secret");
    let (access, _) = tokens(&post(endpoint, "/oauth/token", &form("")).await);
    let app = App {
        harness: &harness,
        id: id.clone(),
        secret: String::new(),
    };
    for (scope, field) in [
        ("inventory", "items"),
        ("currencies", "credits"),
        ("playtime", "seconds"),
        ("claims", "claims"),
        ("collections", "kinds"),
        ("stats", "stats"),
        ("clubs", "clubs"),
        ("items", "items"),
        ("friends", "friends"),
        ("trades", "trades"),
        ("listings", "listings"),
    ] {
        let answer = app.read(&format!("/api/v1/me/{scope}"), &access).await;
        assert_eq!(answer.status, 200, "{scope}: {}", answer.body);
        assert!(
            json(&answer).get(field).is_some(),
            "{scope}: {}",
            answer.body
        );
    }
}

/// [`prepare_public`]; account 2 is a friend of account 1 and named "Zq_Friend", with a private profile, account 1
/// asked account 3 to be one, and gave account 2 a piece of gear for a fish.
fn prepare_friends(store: &mut Store) {
    prepare_public(store);
    let [one, two, three] = [1, 2, 3].map(libretrv_store::AccountId);
    let third = SignUp {
        player_name: Some("Zq_Third"),
        login_name: "zqthird",
        password_hash: "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaGhhc2hoYXNoaGFzaA",
        code: None,
        email: None,
        admission: Admission {
            open: true,
            invites: true,
            approval: false,
        },
    };
    let made = store.auth().sign_up(Actor::server(), &third).unwrap();
    assert_eq!(made.account(), three);
    let named = store
        .accounts()
        .choose_name(Actor::server(), two, "Zq_Friend");
    named.unwrap().unwrap();
    store.friends().request(one, two, 900).unwrap();
    assert!(store.friends().accept(two, one, 1_000).unwrap());
    store.friends().request(one, three, 1_000).unwrap();
    let stack = |prefab: &str, data| libretrv_store::MovedStack {
        prefab: prefab.to_owned(),
        count: 1,
        data: Some(data),
    };
    let gear = json!({"gear": {"rarity": 0, "level": 7, "rolls": [], "stats": [], "look": null}});
    let fish = json!({"fish": {"weight": 250, "size": 3, "version": 1}});
    let gave: [&[_]; 2] = [
        &[stack("zq/gear", json!({"item": gear, "locked": true}))],
        &[stack("zq/fish", fish)],
    ];
    (store.trades())
        .commit(&libretrv_store::Held::default(), [one, two], gave)
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn friends_and_trades_name_only_players_that_may_be_seen() {
    let auth = libretrvd::AuthSettings::libre(&[9; libretrv_codec::SIGNING_KEY_LEN]);
    let harness = Harness::start_with(Options {
        auth: Some(auth.with_api(SITE)),
        prepare: Some(Box::new(prepare_friends)),
        ..Options::default()
    })
    .await;
    let issued = register(&harness, false).await;
    let app = App {
        harness: &harness,
        id: issued.app.client_id.clone(),
        secret: issued.secret.unwrap(),
    };
    let mut browser = Browser::signed_in(harness.auth_addr(), "zqlogin", "old+horse+1").await;
    let asked = asks(&app.id, "friends+trades");
    let code = consent(&mut browser, &asked, &["friends", "trades"]).await;
    let (access, _) = tokens(&app.redeem(&code).await);
    let read = async |scope: &str| {
        let answer = app.read(&format!("/api/v1/me/{scope}"), &access).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        json(&answer)[scope].clone()
    };
    let friend = json!([{"name": "Zq_Friend", "since": "1970-01-01T00:16:40Z"}]);
    assert_eq!(read("friends").await, friend, "a request is no friend");
    let trades = read("trades").await;
    let trade = &trades[0];
    assert_eq!(trade["with"], "Zq_Friend");
    let gear = &trade["gave"][0]["details"];
    assert_eq!((&gear["kind"], &gear["level"]), (&json!("gear"), &json!(7)));
    let fish = json!({"kind": "fish", "pounds": 2.5, "size": "gold"});
    assert_eq!(trade["got"][0]["details"], fish);

    let ban = json!({"account": 2, "reason": "zq"});
    admin::<Value>(&harness, "account.ban", ban).await;
    assert_eq!(read("friends").await, json!([]));
    assert_eq!(read("trades").await[0]["with"], Value::Null);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_app_reads_its_limit_and_may_have_its_own() {
    let harness = server(true).await;
    let endpoint = harness.auth_addr();
    let issued = register(&harness, false).await;
    let app = App {
        harness: &harness,
        id: issued.app.client_id.clone(),
        secret: issued.secret.unwrap(),
    };
    let mut browser = Browser::signed_in(endpoint, "zqlogin", "old+horse+1").await;
    let code = consent(&mut browser, &asks(&app.id, "profile"), &["profile"]).await;
    let answer = app.redeem(&code).await;
    assert_eq!(answer.header("ratelimit-limit"), Some("120"));
    let (access, _) = tokens(&answer);
    let me = app.read("/api/v1/me", &access).await;
    let stands = |answer: &Answer| {
        ["ratelimit-limit", "ratelimit-remaining"]
            .map(|name| answer.header(name).unwrap().to_owned())
    };
    assert_eq!(stands(&me), ["120", "119"]);
    let limit = |per_minute: Value| {
        let params = json!({"id": issued.app.id, "per_minute": per_minute});
        admin::<ApiApp>(&harness, "api.app_limit", params)
    };
    assert_eq!(limit(json!(3)).await.per_minute, Some(3));
    let answer = app.read("/api/v1/me/clubs", &access).await;
    assert_eq!(
        (answer.status, stands(&answer)),
        (403, ["3", "1"].map(str::to_owned))
    );
    assert_eq!(app.read("/api/v1/me", &access).await.status, 200);
    let answer = app.read("/api/v1/me", &access).await;
    assert_eq!(
        (answer.status, stands(&answer)),
        (429, ["3", "0"].map(str::to_owned))
    );
    assert_eq!(
        answer.header("retry-after"),
        answer.header("ratelimit-reset")
    );
    let answer = app.send("/oauth/revoke", "token=x").await;
    assert_eq!(answer.header("ratelimit-limit"), Some("120"));
    assert_eq!(limit(json!(500)).await.per_minute, Some(500));
    assert_eq!(
        stands(&app.read("/api/v1/me", &access).await),
        ["500", "496"]
    );
    let answer = app.send("/oauth/revoke", "token=x").await;
    assert_eq!(answer.header("ratelimit-limit"), Some("500"));

    // Five reads, one of them without its scope and one past the limit, and three calls with the secret.
    let numbers = json!({"requests": 8, "errors": 1, "limited": 1});
    let used: libretrv_admin::ApiAppUsage =
        admin(&harness, "api.app_usage", json!({"id": issued.app.id})).await;
    let day = json!(used.days[0]);
    for (name, count) in numbers.as_object().unwrap() {
        assert_eq!(&day[name], count, "{name}: {day}");
    }
    let basic = |secret: &str| {
        use base64ct::Encoding;
        let pair = format!("{}:{secret}", app.id);
        format!("Basic {}", base64ct::Base64::encode_string(pair.as_bytes()))
    };
    let own = async |secret: &str, query: &str| {
        let basic = basic(secret);
        let path = format!("/api/v1/app/usage{query}");
        get_with(endpoint, &path, &[("Authorization", &basic)]).await
    };
    let answer = own(&app.secret, "").await;
    assert_eq!(json(&answer)["days"], json!([day]));
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    assert_eq!(own(&app.secret, "?days=91").await.status, 400);
    assert_eq!(own("x", "").await.status, 401);
    assert_eq!(get(endpoint, "/api/v1/app/usage").await.status, 401);
    assert_eq!(limit(Value::Null).await.per_minute, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_app_is_changed_and_its_old_secret_works_for_a_while() {
    let harness = server(true).await;
    let endpoint = harness.auth_addr();
    let issued = register(&harness, false).await;
    let mut app = App {
        harness: &harness,
        id: issued.app.client_id.clone(),
        secret: issued.secret.unwrap(),
    };
    let mut browser = Browser::signed_in(endpoint, "zqlogin", "old+horse+1").await;
    let asked = asks(&app.id, "profile+stats");
    let code = consent(&mut browser, &asked, &["profile", "stats"]).await;
    let (access, refresh) = tokens(&app.redeem(&code).await);
    let edit = json!({"id": issued.app.id, "name": "Zq next", "scopes": ["profile"]});
    let edited: ApiApp = admin(&harness, "api.app_edit", edit).await;
    assert_eq!((edited.name.as_str(), edited.players), ("Zq next", 1));
    assert_eq!(edited.about, "Shows things.");
    assert_eq!(app.read("/api/v1/me", &access).await.status, 200);
    assert_eq!(app.read("/api/v1/me/stats", &access).await.status, 403);
    assert!(browser.get("/").await.body.contains("Zq next"));

    let renew = async |keep: u32| {
        let params = json!({"id": issued.app.id, "keep_hours": keep});
        admin::<ApiAppIssued>(&harness, "api.app_secret", params).await
    };
    let second = renew(24).await;
    assert!(second.app.old_secret_until.is_some());
    let (_, refresh) = tokens(&app.refresh(&refresh).await);
    let first = std::mem::replace(&mut app.secret, second.secret.unwrap());
    let (access, _) = tokens(&app.refresh(&refresh).await);
    let third = renew(0).await;
    assert_eq!(third.app.old_secret_until, None);
    assert_eq!(app.read("/api/v1/me", &access).await.status, 401);
    for (secret, status) in [
        (first, 401),
        (app.secret.clone(), 401),
        (third.secret.unwrap(), 200),
    ] {
        app.secret = secret;
        assert_eq!(app.send("/oauth/revoke", "token=x").await.status, status);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_player_allows_an_app_on_another_device() {
    let harness = server(true).await;
    let endpoint = harness.auth_addr();
    let issued = register(&harness, false).await;
    let app = App {
        harness: &harness,
        id: issued.app.client_id.clone(),
        secret: issued.secret.unwrap(),
    };
    let start = async || {
        let answer = app
            .send("/oauth/device_authorization", "scope=profile+stats")
            .await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        let codes = json(&answer);
        let text = |name: &str| codes[name].as_str().unwrap().to_owned();
        assert_eq!(text("verification_uri"), format!("{SITE}/oauth/device"));
        assert_eq!(
            (&codes["interval"], &codes["expires_in"]),
            (&json!(5), &json!(600))
        );
        (text("device_code"), text("user_code"))
    };
    let poll = async |device: &str| {
        let grant = encoded("urn:ietf:params:oauth:grant-type:device_code");
        let fields = format!("grant_type={grant}&device_code={device}");
        app.send("/oauth/token", &fields).await
    };
    let error = |answer: &Answer| {
        assert_eq!(answer.status, 400, "{}", answer.body);
        json(answer)["error"].as_str().unwrap().to_owned()
    };
    for scope in ["", "scope=", "scope=profile+nothing"] {
        let answer = app.send("/oauth/device_authorization", scope).await;
        assert_eq!(error(&answer), "invalid_scope", "{scope}");
    }

    let (device, user) = start().await;
    assert_eq!(error(&poll("x").await), "invalid_grant");
    let waiting = poll(&device).await;
    assert_eq!(error(&waiting), "authorization_pending");
    assert_eq!(waiting.header("ratelimit-limit"), Some("600"));
    assert_eq!(error(&poll(&device).await), "slow_down");
    let used: libretrv_admin::ApiAppUsage =
        admin(&harness, "api.app_usage", json!({"id": issued.app.id})).await;
    assert_eq!(
        (used.days[0].requests, used.days[0].errors),
        (7, 4),
        "waiting is no error"
    );

    // From another site, then signed in, with the code kept on the way.
    let page = format!("/oauth/device?user_code={user}");
    let bounced = get_with(endpoint, &page, &[("Sec-Fetch-Site", "cross-site")]).await;
    let onward = format!("0; url={page}&sent_on=1");
    assert_eq!(bounced.header("refresh"), Some(onward.as_str()));
    assert_eq!(bounced.header("access-control-allow-origin"), None);
    let next = encoded(&format!("user_code={user}"));
    let mut browser = Browser::new(endpoint);
    let form = format!("login=zqlogin&password=old+horse+1&next={next}");
    let signed_in = browser.post("/signin", &form).await;
    assert_eq!(signed_in.header("location"), Some(page.as_str()));
    let filled = browser.get(&page).await;
    assert!(
        filled.body.contains(&format!("value=\"{user}\"")),
        "{}",
        filled.body
    );
    assert!(
        !filled.body.contains("Zq &lt;app&gt;"),
        "a link alone asks nothing"
    );

    let typed = format!("user_code={}", user.to_lowercase().replace('-', ""));
    assert_eq!(browser.post("/oauth/device", &typed).await.status, 403);
    let asked = browser.submit("/oauth/device", &typed).await;
    assert_eq!(asked.status, 200);
    for part in [
        "Zq &lt;app&gt; asks",
        "Only go on if you started this yourself",
        "see_stats",
        &user,
    ] {
        assert!(asked.body.contains(part), "{part}: {}", asked.body);
    }
    let nothing = browser
        .submit("/oauth/device", &format!("{typed}&answer=allow"))
        .await;
    assert_eq!(nothing.status, 400);
    let allow = format!("{typed}&answer=allow&see_profile=1&see_clubs=1");
    let done = browser.submit("/oauth/device", &allow).await;
    assert_eq!(
        (done.status, done.header("location")),
        (200, None),
        "{}",
        done.body
    );
    assert_eq!(
        browser.submit("/oauth/device", &allow).await.status,
        400,
        "once"
    );
    assert!(browser.get("/").await.body.contains("Zq &lt;app&gt;"));

    // Two more, one refused and one allowed.
    let (second, user) = start().await;
    let refuse = format!("user_code={user}&answer=refuse&see_profile=1");
    assert_eq!(browser.submit("/oauth/device", &refuse).await.status, 200);
    assert_eq!(error(&poll(&second).await), "access_denied");
    let (third, user) = start().await;
    let allow = format!("user_code={user}&answer=allow&see_profile=1&see_clubs=1");
    assert_eq!(browser.submit("/oauth/device", &allow).await.status, 200);
    let answer = poll(&third).await;
    assert_eq!(json(&answer)["scope"], "profile");
    let (access, _) = tokens(&answer);
    assert_eq!(app.read("/api/v1/me", &access).await.status, 200);
    assert_eq!(error(&poll(&third).await), "invalid_grant");

    // Guesses run out, for a right code too. One was noted above for the code used twice.
    let (_, user) = start().await;
    for _ in 0..9 {
        let answer = browser.submit("/oauth/device", "user_code=BCDF-GHJK").await;
        assert_eq!(answer.status, 400);
    }
    let right = format!("user_code={user}");
    assert_eq!(browser.submit("/oauth/device", &right).await.status, 429);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_part_is_switched_alone() {
    let harness = server(true).await;
    let endpoint = harness.auth_addr();
    let issued = register(&harness, false).await;
    let app = App {
        harness: &harness,
        id: issued.app.client_id.clone(),
        secret: issued.secret.unwrap(),
    };
    let asked = asks(&app.id, "profile+inventory+collections");
    let mut browser = Browser::signed_in(endpoint, "zqlogin", "old+horse+1").await;
    let code = consent(
        &mut browser,
        &asked,
        &["profile", "inventory", "collections"],
    )
    .await;
    let (access, _) = tokens(&app.redeem(&code).await);
    assert_eq!(app.read("/api/v1/me/inventory", &access).await.status, 200);
    let one = json(&app.read("/api/v1/me/collections?kind=mount", &access).await);
    assert!(
        one["kinds"].as_array().unwrap().len() <= 1 && one.get("titles").is_none(),
        "{one}"
    );
    let wrong = app.read("/api/v1/me/collections?kind=zq", &access).await;
    assert_eq!(wrong.status, 400);

    let entries = "/api/v1/me/collections/entries";
    let all = json(&app.read(entries, &access).await);
    let first = &all["items"][0];
    assert!(
        first["have"].is_boolean() && first["sources"].is_array(),
        "{all}"
    );
    let kind = first["kind"].as_str().unwrap();
    let one = json(&app.read(&format!("{entries}?kind={kind}"), &access).await);
    assert_eq!(one["items"][0], *first);
    assert!(one["groups"][0]["total"].as_u64() > Some(0), "{one}");
    assert!(get(endpoint, "/api").await.body.contains(entries));
    let wrong = app.read(&format!("{entries}?from=zq"), &access).await;
    assert_eq!(wrong.status, 400);
    let page = json(&get(endpoint, "/api/v1/openapi.json").await);
    assert!(page["paths"].get(entries).is_some());
    let off = json!({"on": false, "features": ["collection_tracker"]});
    let _: Value = admin(&harness, "feature.set", off).await;
    assert_eq!(app.read(entries, &access).await.status, 404);
    let page = json(&get(endpoint, "/api/v1/openapi.json").await);
    assert!(page["paths"].get(entries).is_none());

    let off = json!({"on": false, "parts": ["inventory", "boards"]});
    let status: ApiStatus = admin(&harness, "api.set", off).await;
    let off: Vec<_> = status.parts.iter().filter(|part| !part.on).collect();
    assert!(status.on && off.len() == 2);
    for (path, on) in [
        ("status", true),
        ("players/Newbie", true),
        ("players/Newbie/boards", false),
        ("boards", false),
        ("boards/1100", false),
    ] {
        let answer = get(endpoint, &format!("/api/v1/{path}")).await;
        assert_eq!(answer.status, if on { 200 } else { 404 }, "{path}");
        assert!(on || json(&answer)["error"] == "off", "{path}");
    }
    assert_eq!(app.read("/api/v1/me/inventory", &access).await.status, 404);
    assert_eq!(app.read("/api/v1/me", &access).await.status, 200);
    for path in ["/api", "/api/v1/openapi.json", "/api/v1/scopes"] {
        let body = get(endpoint, path).await.body;
        assert!(
            !body.contains("/me/inventory") && !body.contains("/v1/boards"),
            "{path}"
        );
    }
    let page = browser.get(&format!("/oauth/authorize?{asked}")).await.body;
    assert!(page.contains("see_profile") && !page.contains("see_inventory"));
    let alone = browser
        .get(&format!("/oauth/authorize?{}", asks(&app.id, "inventory")))
        .await;
    assert_eq!(led_to(&alone, "error").as_deref(), Some("invalid_scope"));

    let on = json!({"on": true, "parts": ["inventory", "boards"]});
    let status: ApiStatus = admin(&harness, "api.set", on).await;
    assert!(status.parts.iter().all(|part| part.on));
    assert_eq!(app.read("/api/v1/me/inventory", &access).await.status, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_question_goes_nowhere_or_back_to_the_app() {
    let harness = server(true).await;
    let endpoint = harness.auth_addr();
    let issued = register(&harness, false).await;
    let id = issued.app.client_id.as_str();
    let good = asks(id, "profile");
    let ask =
        |query: String| async move { get(endpoint, &format!("/oauth/authorize?{query}")).await };

    let back = encoded(BACK);
    for wrong in [
        good.replace(id, "trv-other"),
        good.replace(&back, &encoded("https://app.example.org/back")),
        good.replace(&back, &encoded("https://evil.example.org/back?from=trv")),
        good.replace(&back, &encoded(&format!("{BACK}&x=1"))),
        good.replace(&format!("&redirect_uri={back}"), ""),
        format!("{good}&redirect_uri={back}"),
        format!("{good}&client_id={id}"),
        String::new(),
    ] {
        let answer = ask(wrong.clone()).await;
        assert_eq!(
            (answer.status, answer.header("location")),
            (400, None),
            "{wrong}"
        );
        assert_eq!(answer.header("refresh"), None);
    }
    for (wrong, code) in [
        (
            good.replace("=code&", "=token&"),
            "unsupported_response_type",
        ),
        (good.replace("S256", "plain"), "invalid_request"),
        (
            good.replace("&code_challenge_method=S256", ""),
            "invalid_request",
        ),
        (good.replace("E9Melhoa", "E9"), "invalid_request"),
        (
            good.replace("scope=profile", "scope=email"),
            "invalid_scope",
        ),
        (good.replace("scope=profile", "scope="), "invalid_scope"),
    ] {
        let answer = ask(wrong.clone()).await;
        assert_eq!(answer.status, 303, "{wrong}");
        assert!(
            answer.header("location").unwrap().starts_with(BACK),
            "{wrong}"
        );
        assert_eq!(led_to(&answer, "error").as_deref(), Some(code), "{wrong}");
        assert_eq!(led_to(&answer, "state").as_deref(), Some("s%26t"));
    }

    // Only the app itself redeems, with the address and the verifier it began with.
    let mut browser = Browser::signed_in(endpoint, "zqlogin", "old+horse+1").await;
    let secret = issued.secret.as_deref().unwrap();
    let whole = |code: &str| {
        format!(
            "grant_type=authorization_code&code={code}&redirect_uri={back}&code_verifier={VERIFIER}\
             &client_id={id}&client_secret={secret}"
        )
    };
    let code = consent(&mut browser, &good, &["profile"]).await;
    let token = |form: String| async move { post(endpoint, "/oauth/token", &form).await };
    let answer = token(whole(&code).replace(secret, "trvs_other")).await;
    assert_eq!(
        (answer.status, json(&answer)["error"].as_str()),
        (401, Some("invalid_client"))
    );
    let answer = token(format!("{}&code={code}", whole(&code))).await;
    assert_eq!(json(&answer)["error"], "invalid_request");
    let answer = token(whole(&code).replace("authorization_code", "password")).await;
    assert_eq!(json(&answer)["error"], "unsupported_grant_type");
    let answer = token(whole(&code).replace(VERIFIER, &"x".repeat(43))).await;
    assert_eq!(json(&answer)["error"], "invalid_grant");
    assert_eq!(
        token(whole(&code)).await.status,
        400,
        "a wrong verifier spends the code"
    );

    let code = consent(&mut browser, &good, &["profile"]).await;
    let first = token(whole(&code)).await;
    let (access, _) = tokens(&first);
    assert_eq!(token(whole(&code)).await.status, 400);
    let app = App {
        harness: &harness,
        id: id.to_owned(),
        secret: secret.to_owned(),
    };
    assert_eq!(
        app.read("/api/v1/me", &access).await.status,
        401,
        "a code used twice ends its tokens"
    );

    // Revoked by the app, then the app switched off by an admin.
    let code = consent(&mut browser, &good, &["profile"]).await;
    let (access, refresh) = tokens(&app.redeem(&code).await);
    assert_eq!(app.send("/oauth/revoke", "token=other").await.status, 200);
    assert_eq!(app.read("/api/v1/me", &access).await.status, 200);
    let ended = app.send("/oauth/revoke", &format!("token={refresh}")).await;
    assert_eq!(ended.status, 200);
    assert_eq!(app.read("/api/v1/me", &access).await.status, 401);
    let code = consent(&mut browser, &good, &["profile"]).await;
    let (access, _) = tokens(&app.redeem(&code).await);
    let off: ApiApp = admin(
        &harness,
        "api.app_switch",
        json!({"id": issued.app.id, "on": false}),
    )
    .await;
    assert!(!off.on);
    assert_eq!(app.read("/api/v1/me", &access).await.status, 401);
    assert_eq!(
        browser
            .get(&format!("/oauth/authorize?{good}"))
            .await
            .status,
        400
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_of_any_site_may_call_and_an_app_finds_its_way() {
    let harness = server(true).await;
    let endpoint = harness.auth_addr();
    let answer = support::web::options(endpoint, "/api/v1/me").await;
    assert_eq!(answer.status, 204);
    assert_eq!(answer.header("access-control-allow-origin"), Some("*"));
    assert!(
        answer
            .header("access-control-allow-headers")
            .unwrap()
            .contains("Authorization")
    );
    let answer = support::web::options(endpoint, "/oauth/authorize").await;
    assert_eq!(
        (answer.status, answer.header("access-control-allow-origin")),
        (405, None)
    );

    let found = json(&get(endpoint, "/.well-known/oauth-authorization-server").await);
    assert_eq!(found["issuer"], SITE);
    assert_eq!(found["code_challenge_methods_supported"], json!(["S256"]));

    // HTTP Basic names the app too; from another site's page, whose origin is no matter here.
    let issued = register(&harness, false).await;
    let pair = format!("{}:{}", issued.app.client_id, issued.secret.unwrap());
    let basic = format!("Basic {}", support::base64(pair.as_bytes()));
    let headers = [
        ("Authorization", basic.as_str()),
        ("Sec-Fetch-Site", "cross-site"),
    ];
    let answer = post_with(endpoint, "/oauth/revoke", &headers, "token=x").await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let headers = [("Authorization", "Basic x")];
    let answer = post_with(endpoint, "/oauth/revoke", &headers, "token=x").await;
    assert_eq!(answer.status, 401);

    let mut last = None;
    for _ in 0..30 {
        last = Some(post(endpoint, "/oauth/token", "grant_type=x").await.status);
    }
    assert_eq!(last, Some(429));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_feed_is_one_apps_and_names_no_hidden_player() {
    use libretrv_store::auth::digest;
    use libretrv_store::oauth::NewApp;
    use libretrv_store::{AccountId, EventKind};

    let kinds = [
        EventKind::RareDrop,
        EventKind::PlayerReport,
        EventKind::ServerUp,
    ];
    let auth = libretrvd::AuthSettings::libre(&[9; libretrv_codec::SIGNING_KEY_LEN])
        .with_api(SITE)
        .with_feed("zqbot", &kinds)
        .with_discord_at("http://127.0.0.1:9");
    let harness = Harness::start_with(Options {
        auth: Some(auth),
        prepare: Some(Box::new(|store| {
            prepare_public(store);
            for client_id in ["zqbot", "zqother"] {
                let app = NewApp {
                    client_id,
                    name: client_id,
                    about: "Tells the staff.",
                    homepage: None,
                    secret: Some(digest("zqsecret")),
                    redirects: &[BACK.to_owned()],
                    scopes: &["profile".to_owned()],
                };
                store.oauth().add_app(Actor::server(), &app).unwrap();
            }
        })),
        ..Options::default()
    })
    .await;
    let endpoint = harness.auth_addr();
    let ask = async |app: &str, query: &str| {
        use base64ct::Encoding;
        let pair = base64ct::Base64::encode_string(format!("{app}:zqsecret").as_bytes());
        let basic = format!("Basic {pair}");
        let path = format!("/api/v1/app/events{query}");
        get_with(endpoint, &path, &[("Authorization", &basic)]).await
    };
    assert_eq!(get(endpoint, "/api/v1/app/events").await.status, 401);
    assert_eq!(ask("zqother", "").await.status, 403);
    assert_eq!(ask("zqbot", "?after=-1").await.status, 400);

    let here = json(&ask("zqbot", "").await);
    assert_eq!(here["events"], json!([]));
    assert_eq!(here["next"], here["newest"]);
    let mut store = Store::open(&harness.db_path).unwrap();
    let (open, hidden) = (Some(AccountId(1)), Some(AccountId(2)));
    let drop = json!({"item": "zq/none", "source": "zq/chest"});
    for (kind, account, details) in [
        (EventKind::RareDrop, open, &drop),
        (EventKind::RareDrop, hidden, &drop),
        (EventKind::PasswordChanged, open, &json!({"how": "page"})),
        (EventKind::PlayerReport, hidden, &json!({"report": 7})),
    ] {
        store.events().record(kind, account, details).unwrap();
    }
    let read = json(&ask("zqbot", &format!("?after={}", here["next"])).await);
    let events = read["events"].as_array().unwrap();
    let kinds: Vec<_> = events.iter().map(|event| &event["kind"]).collect();
    assert_eq!(kinds, ["rare_drop", "player_report"]);
    assert_eq!(events[0]["player"], json!({"id": 1, "name": "Newbie"}));
    assert_eq!(events[0]["details"], drop);
    assert_eq!(events[1]["player"], json!({"id": 2, "name": null}));
    let read = json(&ask("zqbot", &format!("?after={}", read["next"])).await);
    assert_eq!(read["events"], json!([]));

    // The same app alone learns who connected a Discord account.
    let discord = libretrv_store::discord_accounts::DiscordAccount {
        id: "77".to_owned(),
        name: "zq".to_owned(),
    };
    let now = time::OffsetDateTime::now_utc();
    let mut auth = store.auth();
    assert!(auth.connect_discord(AccountId(1), &discord, now).unwrap());
    let who = async |app: &str, user: &str| {
        use base64ct::Encoding;
        let pair = base64ct::Base64::encode_string(format!("{app}:zqsecret").as_bytes());
        let basic = format!("Basic {pair}");
        let path = format!("/api/v1/app/discord?user={user}");
        get_with(endpoint, &path, &[("Authorization", &basic)]).await
    };
    assert_eq!(who("zqother", "77").await.status, 403);
    assert_eq!(who("zqbot", "78").await.status, 404);
    assert_eq!(json(&who("zqbot", "77").await), json!({"id": 1}));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_sites_pages_follow_the_apis_switches() {
    let harness = server(true).await;
    let endpoint = harness.auth_addr();
    let front = get(endpoint, "/").await;
    let events = get(endpoint, "/events").await;
    assert_eq!(events.status, 200);
    assert!(events.body.contains("data-every=\"86400000\""));
    let policy = events.header("content-security-policy").unwrap();
    assert!(policy.contains("script-src 'self'") && !policy.contains("script-src 'unsafe"));
    for page in [&front, &events] {
        assert!(page.body.contains("href=\"/events\""));
    }
    for page in [
        "/leaderboards",
        "/winners",
        "/winners/hall",
        "/market",
        "/status",
    ] {
        let answer = get(endpoint, page).await;
        assert_eq!(answer.status, 200, "{page}");
        assert!(answer.body.contains("<select id=\"look\""), "{page}");
    }
    for page in [
        "/leaderboards/999999",
        "/leaderboards/x",
        "/winners/1",
        "/winners/past",
    ] {
        assert_eq!(get(endpoint, page).await.status, 404, "{page}");
    }
    assert_eq!(get(endpoint, "/market/item").await.status, 400);
    assert_eq!(get(endpoint, "/market/item?item=zq").await.status, 404);
    let off = json!({"on": false, "parts": ["events", "winners"]});
    let _: ApiStatus = admin(&harness, "api.set", off).await;
    for page in ["/events", "/winners", "/winners/hall"] {
        assert_eq!(get(endpoint, page).await.status, 404, "{page}");
    }
    let boards = get(endpoint, "/leaderboards").await;
    assert_eq!(boards.status, 200);
    assert!(!boards.body.contains("\"/events\"") && !boards.body.contains("\"/winners\""));
    let on = json!({"on": true, "parts": ["events", "winners"]});
    let _: ApiStatus = admin(&harness, "api.set", on).await;
    assert_eq!(get(endpoint, "/events?page=0").await.status, 400);
    assert_eq!(get(endpoint, "/events/x").await.status, 404);
    assert_eq!(get(endpoint, "/times.js").await.status, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_an_api_the_site_has_no_such_pages() {
    let harness = server(false).await;
    let endpoint = harness.auth_addr();
    assert!(!get(endpoint, "/").await.body.contains("href=\"/events\""));
    let answer = get(endpoint, "/events").await;
    assert_eq!(answer.status, 404);
    assert!(!answer.body.contains("data-every"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hidden_player_has_no_page_and_no_link() {
    let auth = libretrvd::AuthSettings::libre(&[9; libretrv_codec::SIGNING_KEY_LEN]);
    let harness = Harness::start_with(Options {
        auth: Some(auth.with_api(SITE)),
        prepare: Some(Box::new(prepare_clubs)),
        ..Options::default()
    })
    .await;
    let off = json!({"on": false, "features": ["languages"]});
    let _: Value = admin(&harness, "feature.set", off).await;
    let endpoint = harness.auth_addr();
    let clubs = json(&get(endpoint, "/api/v1/clubs").await);
    let club = format!("/clubs/{}", clubs["items"][0]["id"]);
    let link = "<a href=\"/players/Newbie\">Newbie</a>";

    let page = get(endpoint, "/players/newbie").await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(page.body.contains("<h1>Newbie</h1>") && page.body.contains("Zq Crew"));
    assert!(!page.body.contains("Zq Vault") && !page.body.contains("zqlogin"));
    for path in ["/players?name=new", club.as_str()] {
        assert!(get(endpoint, path).await.body.contains(link), "{path}");
    }
    let list = get(endpoint, "/clubs?name=zq").await.body;
    assert!(list.contains("Zq Crew") && !list.contains("Zq Vault"));
    assert_eq!(get(endpoint, "/players?name=ne").await.status, 400);

    let mut browser = Browser::signed_in(endpoint, "zqlogin", "old+horse+1").await;
    browser.submit("/privacy", "").await;
    let nobody = get(endpoint, "/players/ZqNobody").await;
    let hidden = get(endpoint, "/players/Newbie").await;
    assert_eq!((hidden.status, &hidden.body), (404, &nobody.body));
    let nobody = get(endpoint, "/players?name=zqn").await.body;
    let hidden = get(endpoint, "/players?name=new").await.body;
    assert_eq!(hidden.replace("\"new\"", "\"zqn\""), nobody);
    let page = get(endpoint, &club).await.body;
    assert!(page.contains("Zq Crew") && !page.contains("Newbie"));

    let off = json!({"on": false, "parts": ["players"]});
    let _: ApiStatus = admin(&harness, "api.set", off).await;
    for path in ["/players", "/players/Newbie"] {
        assert_eq!(get(endpoint, path).await.status, 404, "{path}");
    }
}

/// What `token` says, once the key of `keys` that it names is found to have signed it.
fn claims(token: &str, keys: &Value) -> Option<Value> {
    use base64ct::{Base64UrlUnpadded, Encoding};
    use rsa::BoxedUint;
    use rsa::pkcs1v15::{Signature, VerifyingKey};
    use rsa::signature::Verifier;

    let read = |part: &str| Base64UrlUnpadded::decode_vec(part).unwrap();
    let (text, signed) = token.rsplit_once('.').unwrap();
    let (head, body) = text.split_once('.').unwrap();
    let head: Value = serde_json::from_slice(&read(head)).unwrap();
    assert_eq!(head["alg"], "RS256");
    let keys = keys["keys"].as_array().unwrap();
    let key = keys.iter().find(|key| key["kid"] == head["kid"])?;
    let number = |name: &str| BoxedUint::from_be_slice_vartime(&read(key[name].as_str().unwrap()));
    let key = rsa::PublicKey::new(number("n"), number("e")).unwrap();
    let signed = Signature::try_from(&*read(signed)).unwrap();
    let key = VerifyingKey::<sha2::Sha256>::new(key);
    key.verify(text.as_bytes(), &signed).ok()?;
    Some(serde_json::from_slice(&read(body)).unwrap())
}

async fn website<'h>(harness: &'h Harness, scopes: &[&str]) -> App<'h> {
    let app = json!({
        "name": "Zq forum",
        "about": "A forum.",
        "redirects": [BACK],
        "scopes": scopes,
        "public": false,
    });
    let issued: ApiAppIssued = admin(harness, "api.app_add", app).await;
    App {
        harness,
        id: issued.app.client_id,
        secret: issued.secret.unwrap(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_website_signs_a_player_in() {
    let harness = server(true).await;
    let endpoint = harness.auth_addr();
    let app = website(&harness, &["openid", "profile"]).await;
    let other = website(&harness, &["openid"]).await;
    let found = json(&get(endpoint, "/.well-known/openid-configuration").await);
    let plain = json(&get(endpoint, "/.well-known/oauth-authorization-server").await);
    assert_eq!(
        (&found["issuer"], &plain["issuer"]),
        (&json!(SITE), &json!(SITE))
    );
    assert_eq!(found["jwks_uri"], format!("{SITE}/oauth/jwks"));
    assert_eq!(found["userinfo_endpoint"], format!("{SITE}/oauth/userinfo"));
    assert_eq!(
        found["id_token_signing_alg_values_supported"],
        json!(["RS256"])
    );
    assert_eq!(found["code_challenge_methods_supported"], json!(["S256"]));
    let keys = async || json(&get(endpoint, "/oauth/jwks").await);
    let first = keys().await;
    assert_eq!(first["keys"].as_array().unwrap().len(), 1);
    assert!(first["keys"][0].get("d").is_none());

    // The player reads that it is a sign-in, and has nothing to tick for it.
    let mut browser = Browser::signed_in(endpoint, "zqlogin", "old+horse+1").await;
    let asked = format!("{}&nonce=zq%26nonce", asks(&app.id, "openid+profile"));
    let page = browser.get(&format!("/oauth/authorize?{asked}")).await.body;
    assert!(page.contains("Zq forum wants to sign you in"), "{page}");
    assert!(page.contains("name=\"see_profile\"") && !page.contains("see_openid"));
    let code = consent(&mut browser, &asked, &[]).await;
    let stolen = other.redeem(&code).await;
    assert_eq!(json(&stolen)["error"], "invalid_grant");
    let answer = app.redeem(&code).await;
    assert_eq!(json(&answer)["scope"], "openid");
    let (access, refresh) = tokens(&answer);
    let token = json(&answer)["id_token"].as_str().unwrap().to_owned();
    let mut says = claims(&token, &first).unwrap();
    let number = |says: &Value, name: &str| says[name].as_i64().unwrap();
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    assert_eq!(number(&says, "exp") - number(&says, "iat"), 600);
    assert!((now - 60..=now).contains(&number(&says, "iat")));
    assert!((now - 60..=now).contains(&number(&says, "auth_time")));
    for name in ["exp", "iat", "auth_time"] {
        says.as_object_mut().unwrap().remove(name);
    }
    let who = json!({"sub": "1", "name": "Newbie", "preferred_username": "Newbie"});
    let mut whole = who.clone();
    whole["iss"] = json!(SITE);
    whole["aud"] = json!(app.id);
    whole["nonce"] = json!("zq&nonce");
    assert_eq!(says, whole, "and nothing else");

    // Its token reads who the player is and no more.
    assert_eq!(json(&app.read("/oauth/userinfo", &access).await), who);
    let bearer = format!("Bearer {access}");
    let headers = [("Authorization", bearer.as_str())];
    let posted = post_with(endpoint, "/oauth/userinfo", &headers, "").await;
    assert_eq!(json(&posted), who);
    assert_eq!(app.read("/api/v1/me", &access).await.status, 403);
    assert_eq!(app.read("/api/v1/me/openid", &access).await.status, 404);
    assert_eq!(get(endpoint, "/oauth/userinfo").await.status, 401);
    let turned = app.refresh(&refresh).await;
    assert!(json(&turned).get("id_token").is_none());
    let again = app.redeem(&code).await;
    assert_eq!(json(&again)["error"], "invalid_grant");
    assert!(json(&again).get("id_token").is_none());
    let (access, _) = tokens(&turned);
    let ended = app.read("/oauth/userinfo", &access).await;
    assert_eq!(ended.status, 401, "a code used twice ends what came of it");

    // Another key: what the old one signed counts for a while, or not at all.
    let made: Value = admin(&harness, "api.openid_key", json!({})).await;
    let both = keys().await;
    assert_eq!(both["keys"].as_array().unwrap().len(), 2);
    assert_eq!(both["keys"][0]["kid"], made["key"]);
    assert!(made["old_until"].is_string() && claims(&token, &both).is_some());
    let plain = asks(&app.id, "openid");
    let code = consent(&mut browser, &plain, &[]).await;
    let second = json(&app.redeem(&code).await);
    let second = second["id_token"].as_str().unwrap();
    assert!(claims(second, &first).is_none());
    assert!(claims(second, &both).unwrap().get("nonce").is_none());
    let made: Value = admin(&harness, "api.openid_key", json!({"drop_old": true})).await;
    let last = keys().await;
    assert_eq!(last["keys"].as_array().unwrap().len(), 1);
    assert!(made.get("old_until").is_none() && claims(second, &last).is_none());

    // Without an In-Game Name there is only the number.
    let mut browser = Browser::signed_in(endpoint, "zqnameless", "old+horse+1").await;
    let code = consent(&mut browser, &plain, &[]).await;
    let answer = json(&app.redeem(&code).await);
    let says = claims(answer["id_token"].as_str().unwrap(), &last).unwrap();
    assert_eq!(says["sub"], "2");
    assert!(!says.to_string().contains("name"), "{says}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_website_may_ask_for_a_new_sign_in() {
    let harness = server(true).await;
    // The pick of a language at the foot names the page's address.
    let off = json!({"on": false, "features": ["languages"]});
    let _: Value = admin(&harness, "feature.set", off).await;
    let endpoint = harness.auth_addr();
    let app = website(&harness, &["openid", "stats"]).await;
    let asked = asks(&app.id, "openid");
    let mut browser = Browser::signed_in(endpoint, "zqlogin", "old+horse+1").await;
    let ask = |more: &str| format!("/oauth/authorize?{asked}&{more}");

    // Whether somebody is signed in stays unsaid.
    let none = browser.get(&ask("prompt=none")).await;
    assert_eq!(
        led_to(&none, "error").as_deref(),
        Some("interaction_required")
    );
    let stranger = get(endpoint, &ask("prompt=none")).await;
    assert_eq!(stranger.header("location"), none.header("location"));
    let twice = browser.get(&ask("nonce=a&nonce=b")).await;
    assert_eq!(twice.status, 400);
    let long = browser
        .get(&ask(&format!("nonce={}", "a".repeat(1001))))
        .await;
    assert_eq!(led_to(&long, "error").as_deref(), Some("invalid_request"));

    let page = browser.get(&ask("max_age=600")).await.body;
    assert!(page.contains("wants to sign you in"));
    for again in ["prompt=login", "max_age=0"] {
        let page = browser.get(&ask(again)).await.body;
        assert!(page.contains("name=\"next\"") && page.contains("name=\"password\""));
        assert!(!page.contains(again), "{again} is done with the sign-in");
    }

    // What a library asks for by itself is left out, but not for an app that signs nobody in.
    let forum = website(&harness, &["openid"]).await;
    let usual = asks(&forum.id, "openid+profile+email");
    let page = browser.get(&format!("/oauth/authorize?{usual}")).await.body;
    assert!(page.contains("wants to sign you in") && !page.contains("see_profile"));
    let code = consent(&mut browser, &usual, &["profile"]).await;
    let answer = json(&forum.redeem(&code).await);
    assert_eq!(answer["scope"], "openid");
    assert!(answer["id_token"].is_string());
    let usual = forum
        .send("/oauth/device_authorization", "scope=openid+profile+email")
        .await;
    assert_eq!(usual.status, 200, "{}", usual.body);
    let reader = website(&harness, &["stats"]).await;
    for scope in ["openid+stats", "stats+email"] {
        let asked = format!("/oauth/authorize?{}", asks(&reader.id, scope));
        let refused = browser.get(&asked).await;
        assert_eq!(led_to(&refused, "error").as_deref(), Some("invalid_scope"));
    }

    // A sign-in older than the app takes is made again.
    tokio::time::sleep(std::time::Duration::from_millis(2100)).await;
    let page = browser.get(&ask("max_age=1")).await.body;
    assert!(page.contains("name=\"password\"") && page.contains("max_age=1"));

    // On another device the player reads the same, and there is no nonce to hand on.
    let start = app
        .send("/oauth/device_authorization", "scope=openid")
        .await;
    let codes = json(&start);
    let typed = format!("user_code={}", codes["user_code"].as_str().unwrap());
    let page = browser.submit("/oauth/device", &typed).await.body;
    assert!(page.contains("they would be signed in as you"), "{page}");
    let allow = format!("{typed}&answer=allow");
    assert_eq!(browser.submit("/oauth/device", &allow).await.status, 200);
    let grant = encoded("urn:ietf:params:oauth:grant-type:device_code");
    let device = codes["device_code"].as_str().unwrap();
    let fields = format!("grant_type={grant}&device_code={device}");
    let answer = json(&app.send("/oauth/token", &fields).await);
    let keys = json(&get(endpoint, "/oauth/jwks").await);
    let says = claims(answer["id_token"].as_str().unwrap(), &keys).unwrap();
    assert_eq!((&says["sub"], &says["aud"]), (&json!("1"), &json!(app.id)));
    assert!(says.get("nonce").is_none() && says.get("auth_time").is_none());

    // Without openid the words mean nothing, as before.
    let plain = format!("/oauth/authorize?{}&prompt=none", asks(&app.id, "stats"));
    let page = browser.get(&plain).await.body;
    assert!(page.contains("asks to see your data"), "{page}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_its_feature_nothing_tells_of_openid() {
    let harness = server(true).await;
    let endpoint = harness.auth_addr();
    let app = website(&harness, &["openid", "profile"]).await;
    let mut browser = Browser::signed_in(endpoint, "zqlogin", "old+horse+1").await;
    let asked = asks(&app.id, "openid+profile");
    let code = consent(&mut browser, &asked, &["profile"]).await;
    let (access, _) = tokens(&app.redeem(&code).await);
    let pages = ["/api", "/api/v1/scopes", "/api/v1/openapi.json"];
    for page in pages {
        assert!(get(endpoint, page).await.body.contains("openid"), "{page}");
    }

    let off = json!({"on": false, "features": ["openid"]});
    let _: Value = admin(&harness, "feature.set", off).await;
    for path in [
        "/.well-known/openid-configuration",
        "/oauth/jwks",
        "/oauth/userinfo",
    ] {
        assert_eq!(app.read(path, &access).await.status, 404, "{path}");
    }
    for page in pages
        .into_iter()
        .chain(["/.well-known/oauth-authorization-server"])
    {
        let body = get(endpoint, page).await.body;
        for word in ["openid", "id_token", "nonce", "jwks"] {
            assert!(!body.contains(word), "{page} has {word}");
        }
    }
    let status: ApiStatus = admin(&harness, "api.status", json!({})).await;
    assert!(status.parts.iter().all(|part| part.name != "openid"));
    let page = browser.get(&format!("/oauth/authorize?{asked}")).await.body;
    assert!(page.contains("asks to see your data"), "{page}");
    let code = consent(&mut browser, &asked, &["profile", "openid"]).await;
    let answer = json(&app.redeem(&code).await);
    assert_eq!(answer["scope"], "profile");
    assert!(answer.get("id_token").is_none());
    let request = Request::from_method_params("api.openid_key", Some(json!({}))).unwrap();
    let refused = harness.admin().await.call(&request).await;
    assert!(refused.is_err());

    // A part switched meanwhile leaves the scope as it was.
    let parts = json!({"on": false, "parts": ["stats"]});
    let _: ApiStatus = admin(&harness, "api.set", parts).await;
    let on = json!({"on": true, "features": ["openid"]});
    let _: Value = admin(&harness, "feature.set", on).await;
    assert_eq!(app.read("/oauth/userinfo", &access).await.status, 200);
}
