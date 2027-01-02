//! trvd's login endpoint in libre mode: the client's `/auth/v1_2`, sign-up by first login, and
//! the account page.

mod support;

use libretrv_client::TestIdentity;
use libretrv_codec::{LocalTicket, verify_signed_ticket};
use libretrv_store::auth::{CodeKind, NewCode, digest};
use libretrv_store::{AccountId, Actor, EventKind, LIBRE_ID_BASE, MailOutcome, Store};
use support::e2e::{config_for, login_with};
use support::mail::{MailSink, human_check};
use support::web::{Answer, Browser, get, get_with, post, post_with};
use support::*;

const TICKET_KEY: [u8; libretrv_codec::SIGNING_KEY_LEN] = [9; libretrv_codec::SIGNING_KEY_LEN];

/// The fields of the sign-up form, with a code or, as open sign-up has it, without one; and
/// those of the form for a setup code, which has no address.
fn sign_up(code: &str, login: &str) -> String {
    let code = match code {
        "" => String::new(),
        code => format!("code={code}&"),
    };
    format!(
        "{code}name={login}&login={login}&email={login}%40example.org&password=correct+horse&\
         password2=correct+horse"
    )
}

/// Signs up on the page: posts `form`, then the code in the mail that comes.
async fn join(browser: &mut Browser, mail: &mut MailSink, form: &str) -> Answer {
    let asked = browser.post("/register", form).await;
    assert_eq!(
        asked.header("location"),
        Some("/join/code"),
        "{}",
        asked.body
    );
    let page = browser.get("/join/code").await;
    assert!(page.body.contains("A code is on its way to"));
    let arrived = mail.next().await;
    let code = format!("code={}", arrived.code().unwrap());
    browser.post("/join/code", &code).await
}

/// What the login window posts.
fn window(login: &str, password: &str) -> String {
    format!("username={login}&password={password}&channel=131")
}

/// A whole account of login name and name `name`, with the password "old horse 1"; its invite
/// `code` first, when it signs up with one.
fn whole_account(store: &mut Store, name: &str, code: Option<[u8; 32]>) -> AccountId {
    use argon2::PasswordHasher;
    use libretrv_store::auth::{Admission, SignUp};

    let hash = argon2::Argon2::default()
        .hash_password_with_salt(b"old horse 1", &[7; 16])
        .unwrap()
        .to_string();
    let sign_up = SignUp {
        player_name: None,
        login_name: name,
        password_hash: &hash,
        code,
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
        .choose_name(Actor::server(), made.account(), name);
    named.unwrap().unwrap();
    made.account()
}

/// A server with the account page and, account 1, "Newbie" of [`whole_account`].
async fn with_newbie() -> Harness {
    with_newbie_and_mail().await.0
}

/// [`with_newbie`] and the mail server it sends through.
async fn with_newbie_and_mail() -> (Harness, MailSink) {
    let mail = MailSink::start().await;
    let port = mail.port;
    let prepare = move |store: &mut Store| {
        whole_account(store, "Newbie", None);
        MailSink::prove(port, store);
    };
    (with_page(prepare).await, mail)
}

/// A server with the account page, its store prepared by `prepare`.
async fn with_page(prepare: impl FnOnce(&mut Store) + Send + 'static) -> Harness {
    Harness::start_with(Options {
        auth: Some(libretrvd::AuthSettings::libre(&TICKET_KEY).with_web_signup()),
        prepare: Some(Box::new(prepare)),
        ..Options::default()
    })
    .await
}

/// "Newbie" in the game, through the login window.
async fn play(harness: &Harness) -> libretrv_client::Session {
    let answer = post(
        harness.auth_addr(),
        "/auth/v1_2",
        &window("Newbie", "old+horse+1"),
    )
    .await;
    let config = config_for(TestIdentity::issued(&answer.body).unwrap());
    login_with(harness.as_addr(), config).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_endpoint_matches_client() {
    let mut mail = MailSink::start().await;
    let port = mail.port;
    let harness = with_page(move |store| {
        MailSink::prove(port, store);
        let invite = NewCode {
            kind: CodeKind::Invite,
            code: digest("7KQ2M9XD4RTV8WZ1"),
            account: None,
            uses: 1,
            expires_at: None,
            note: None,
            inviter: None,
            claim: None,
        };
        store.auth().create_code(Actor::server(), &invite).unwrap();
    })
    .await;
    let endpoint = harness.auth_addr();

    // Sign-up with the invite as typed (lower case, spaces, an L for a 1); the password holds
    // the form's specials.
    let password = "p%26ss%2Bw0rd+1";
    let form = format!(
        "code=7kq2+m9xd+4rtv+8wzl&name=Hero&login=Newbie&email=new%40example.org&\
         password={password}&password2={password}"
    );
    let signed_up = join(&mut Browser::new(endpoint), &mut mail, &form).await;
    assert_eq!(signed_up.status, 303, "{}", signed_up.body);
    assert_eq!(signed_up.header("location"), Some("/?done=made"));
    let page = get(endpoint, "/?done=made").await;
    assert!(
        page.body
            .contains("Your account is made. Log in to the game with your login name")
    );

    // The login window's post: a ticket trvd signed, its email the login name, bound to the
    // asker's address, that logs in to a world.
    let login = format!("username=newbie&password={password}&channel=131");
    let answer = post(endpoint, "/auth/v1_2", &login).await;
    assert_eq!(answer.status, 200);
    let ticket = LocalTicket::from_text(&answer.body).unwrap();
    let (xml, signature) = (ticket.xml().expose(), ticket.signature().expose());
    let identity = verify_signed_ticket(xml, signature, &TICKET_KEY).unwrap();
    assert_eq!(identity.account_id, LIBRE_ID_BASE + 1);
    assert_eq!(identity.email.expose(), "Newbie");
    assert_eq!(identity.ip_address.as_deref(), Some("127.0.0.1"));
    // Named on the page, it is asked for no name at its first login.
    let player = config_for(TestIdentity::issued(&answer.body).unwrap());
    assert!(player.names.is_empty());
    let mut named = Store::open(&harness.db_path).unwrap();
    let account = named.accounts().get(AccountId(1)).unwrap().unwrap();
    assert_eq!(account.display_name.as_deref(), Some("Hero"));
    drop(login_with(harness.as_addr(), player).await);

    // A wrong password: 401 and LOGIN_FAILED, counted. Past five a minute the address is refused
    // without a check, the right password too, and the account's count stays.
    let wrong = "username=Newbie&password=wrong-horse&channel=131";
    for _ in 0..5 {
        let refused = post(endpoint, "/auth/v1_2", wrong).await;
        assert_eq!(refused.status, 401);
        assert_eq!(refused.header("x-trionworlds-error"), Some("LOGIN_FAILED"));
    }
    let right = post(endpoint, "/auth/v1_2", &login).await;
    assert_eq!(right.status, 401, "the address is past its limit");
    let mut reader = Store::open(&harness.db_path).unwrap();
    assert_eq!(reader.auth().login("Newbie").unwrap().unwrap().failures, 5);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invite_spent_once_and_audited() {
    use libretrv_admin::results::{
        AccountSummary, AuditEntry, AuthStatus, CodeIssued, PendingLogin,
    };
    use libretrv_admin::{
        AccountRef, AllowPendingParams, AuditTailParams, AuthSignupParams, InviteCreateParams,
        PendingToken, Request, SetupCodeParams, SignupMode,
    };

    let mut mail = MailSink::start().await;
    let port = mail.port;
    let mut harness = with_page(move |store| MailSink::prove(port, store)).await;
    let endpoint = harness.auth_addr();
    let mut browser = Browser::new(endpoint);
    let mut admin = harness.admin().await;

    // An invite of one use takes one sign-up.
    let invite: CodeIssued = admin
        .call_as(&Request::InviteCreate(InviteCreateParams {
            uses: 1,
            days: Some(7),
            note: Some("a friend".into()),
            inviter: None,
        }))
        .await
        .unwrap();
    let first = join(&mut browser, &mut mail, &sign_up(&invite.code, "First")).await;
    assert_eq!(first.header("location"), Some("/?done=made"));
    let again = post(endpoint, "/register", &sign_up(&invite.code, "Second")).await;
    assert_eq!(again.status, 400);
    assert!(again.body.contains("The code is not valid."));
    assert!(mail.is_quiet(), "no mail for a code that is spent");

    // Open sign-up with approval: a sign-up waits, its right password gets a ticket whose AS login
    // waits in the pending queue (crate::signup), and allow-pending lets it in.
    let status: AuthStatus = admin
        .call_as(&Request::AuthSignup(AuthSignupParams {
            mode: Some(SignupMode::Open),
            approval: Some(true),
            web: None,
        }))
        .await
        .unwrap();
    assert_eq!((status.signup.as_str(), status.approval), ("open", true));
    let waiting = join(&mut browser, &mut mail, &sign_up("", "Waiting")).await;
    assert_eq!(waiting.header("location"), Some("/?done=waiting"));
    let login = "username=Waiting&password=correct+horse&channel=131";
    let held = post(endpoint, "/auth/v1_2", login).await;
    assert_eq!(held.status, 200);
    assert!(held.body.contains("<accountStatus>ACTIVE</accountStatus>"));
    let pending: Vec<PendingLogin> = admin.call_as(&Request::AccountPending).await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].token, "signup-2");
    assert_eq!(pending[0].display_name.as_deref(), Some("Waiting"));
    let _: AccountSummary = admin
        .call_as(&Request::AccountAllowPending(AllowPendingParams {
            token: PendingToken::new("signup-2").unwrap(),
            display_name: None,
        }))
        .await
        .unwrap();
    let let_in = post(endpoint, "/auth/v1_2", login).await;
    assert!(
        let_in
            .body
            .contains("<accountStatus>ACTIVE</accountStatus>")
    );

    // A Glyph-era account's setup code sets its login; it keeps its client id.
    let veteran = harness.allow_and_skip(900_000_000_000_301, "Veteran").await;
    let setup: CodeIssued = admin
        .call_as(&Request::AccountSetupCode(SetupCodeParams {
            account: AccountRef::Id(libretrv_admin::AccountId(veteran)),
            days: None,
        }))
        .await
        .unwrap();
    let set = post(endpoint, "/code", &sign_up(&setup.code, "OldHand")).await;
    assert_eq!(set.header("location"), Some("/?done=set"), "{}", set.body);
    let accounts: Vec<AccountSummary> = admin.call_as(&Request::AccountList).await.unwrap();
    let veteran = accounts
        .iter()
        .find(|account| account.id.0 == veteran)
        .unwrap();
    assert_eq!(veteran.login.as_deref(), Some("OldHand"));
    assert_eq!(veteran.masked_glyph_id, "***301");

    // Each change is audited, and the switch outlives a restart.
    let audit: Vec<AuditEntry> = admin
        .call_as(&Request::AuditTail(AuditTailParams {
            n: 50,
            action_prefix: None,
        }))
        .await
        .unwrap();
    let actions: Vec<&str> = audit.iter().map(|entry| entry.action.as_str()).collect();
    for action in [
        "invite.create",
        "auth.signup",
        "auth.signup_mode",
        "auth.approve",
        "account.setup_code",
        "auth.setup",
    ] {
        assert!(actions.contains(&action), "{action} not in {actions:?}");
    }
    drop(admin);
    harness.restart().await;
    let mut admin = harness.admin().await;
    let status: AuthStatus = admin.call_as(&Request::AuthStatus).await.unwrap();
    assert_eq!((status.signup.as_str(), status.approval), ("open", true));
    assert_eq!(status.logins, 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lapsed_sign_up_frees_name() {
    use libretrv_admin::results::AuthStatus;
    use libretrv_admin::{AuthSignupParams, Request, SignupMode};

    let harness = Harness::start_with(Options {
        auth: Some(libretrvd::AuthSettings::libre(&TICKET_KEY)),
        ..Options::default()
    })
    .await;
    let endpoint = harness.auth_addr();
    let login =
        |name: &str, password: &str| format!("username={name}&password={password}&channel=131");

    // By invite (the default), a name trvd does not know begins a sign-up: a ticket for a new
    // account whose login is provisional and whose profile holds nothing.
    let begun = post(endpoint, "/auth/v1_2", &login("Newbie", "correct+horse")).await;
    assert_eq!(begun.status, 200);
    let ticket = LocalTicket::from_text(&begun.body).unwrap();
    let (xml, signature) = (ticket.xml().expose(), ticket.signature().expose());
    let identity = verify_signed_ticket(xml, signature, &TICKET_KEY).unwrap();
    assert_eq!(identity.account_id, LIBRE_ID_BASE + 1);
    let mut reader = Store::open(&harness.db_path).unwrap();
    let held = reader.auth().login("newbie").unwrap().unwrap();
    assert!(held.is_provisional());
    assert!(libretrv_world::new_start::is_fresh(&mut reader, held.account).unwrap());

    // The name is held: another password is a wrong one, the right one gets a ticket again.
    let other = post(endpoint, "/auth/v1_2", &login("newbie", "other+horse")).await;
    assert_eq!(other.status, 401);
    let again = post(endpoint, "/auth/v1_2", &login("Newbie", "correct+horse")).await;
    assert_eq!(again.status, 200);

    // Past auth.signup_window it lapses, its account and tickets with it: the name is free.
    let later = time::OffsetDateTime::now_utc() + time::Duration::minutes(16);
    assert_eq!(reader.auth().purge_provisional(later).unwrap(), 1);
    assert!(reader.accounts().get(held.account).unwrap().is_none());
    let anew = post(endpoint, "/auth/v1_2", &login("Newbie", "another+horse")).await;
    assert_eq!(anew.status, 200);

    // With sign-up off, a name trvd does not know is a wrong password.
    let mut admin = harness.admin().await;
    let _: AuthStatus = admin
        .call_as(&Request::AuthSignup(AuthSignupParams {
            mode: Some(SignupMode::Off),
            approval: None,
            web: None,
        }))
        .await
        .unwrap();
    let off = post(endpoint, "/auth/v1_2", &login("Stranger", "correct+horse")).await;
    assert_eq!(off.status, 401);
    assert_eq!(off.header("x-trionworlds-error"), Some("LOGIN_FAILED"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reset_code_sets_password() {
    use libretrv_admin::results::CodeIssued;
    use libretrv_admin::{AccountRef, Request, SetupCodeParams};
    use libretrv_client::Event;

    let harness = Harness::start_with(Options {
        auth: Some(libretrvd::AuthSettings::libre(&TICKET_KEY)),
        prepare: Some(Box::new(|store| {
            whole_account(store, "Newbie", None);
        })),
        ..Options::default()
    })
    .await;
    let endpoint = harness.auth_addr();

    // auth.web_signup is off by default: the page signs in and does not sign up.
    let front = get(endpoint, "/").await;
    assert!(
        front.body.contains("Nobody new can join on this site now.")
            && !front.body.contains("/join")
    );
    let page = get(endpoint, "/signin").await;
    assert_eq!(page.status, 200);
    assert!(page.body.contains("action=\"/signin\""));
    assert!(!page.body.contains("/join"));
    assert_eq!(get(endpoint, "/join").await.status, 404);
    let form = sign_up("", "Other");
    assert_eq!(post(endpoint, "/register", &form).await.status, 404);

    // `trvctl account password-reset`: with its code live, the login name and a new password get
    // a ticket whose login waits for the code in the name box, which sets the new password.
    let mut admin = harness.admin().await;
    let reset: CodeIssued = admin
        .call_as(&Request::AccountSetupCode(SetupCodeParams {
            account: AccountRef::Id(libretrv_admin::AccountId(1)),
            days: Some(1),
        }))
        .await
        .unwrap();
    let new = "username=Newbie&password=new+horse+2&channel=131";
    let asked = post(endpoint, "/auth/v1_2", new).await;
    assert_eq!(asked.status, 200);
    let mut config = config_for(TestIdentity::issued(&asked.body).unwrap());
    config.names = vec![reset.code.replace('-', ""), "spare".to_owned()];
    let mut player = login_with(harness.as_addr(), config).await;
    let mut events = Vec::new();
    while let Ok(Some(event)) = player.poll_event(tokio::time::Instant::now()).await {
        if matches!(event, Event::NameRefused { .. } | Event::NameAccepted) {
            events.push(event);
        }
    }
    assert_eq!(
        events,
        [Event::NameRefused { code: 1 }, Event::NameAccepted],
        "the box's text, then the code taken"
    );
    player.close().await;
    let again = post(endpoint, "/auth/v1_2", new).await;
    assert!(again.body.contains("<accountStatus>ACTIVE</accountStatus>"));
    let old = "username=Newbie&password=old+horse+1&channel=131";
    assert_eq!(post(endpoint, "/auth/v1_2", old).await.status, 401);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn page_signs_in_and_guards_its_forms() {
    let harness = with_newbie().await;
    let endpoint = harness.auth_addr();

    let mut browser = Browser::new(endpoint);
    let wrong = "login=Newbie&password=wrong+horse";
    let refused = browser.post("/signin", wrong).await;
    assert_eq!(refused.status, 401);
    assert!(refused.body.contains("id=\"signin-password-error\""));
    assert!(refused.header("set-cookie").is_none());
    let unknown = browser.post("/signin", "login=Zq&password=wrong+horse");
    assert_eq!(unknown.await.status, 401);

    let right = "login=newbie&password=old+horse+1";
    let answer = browser.post("/signin", right).await;
    assert_eq!((answer.status, answer.header("location")), (303, Some("/")));
    let cookie = answer.header("set-cookie").unwrap();
    let (value, attributes) = cookie.split_once("; ").unwrap();
    assert_eq!(value.strip_prefix("__Host-trv=").unwrap().len(), 64);
    assert_eq!(attributes, "Path=/; Secure; HttpOnly; SameSite=Strict");
    let page = browser.get("/").await;
    assert_eq!(page.status, 200);
    assert!(page.body.contains("<h1>Newbie</h1>"));
    assert!(page.body.contains("Not playing"));
    assert!(!page.body.contains("<script") && !page.body.contains("Forgot your password?"));

    // A form without the page's token, or with another one, changes nothing.
    for body in ["name=Renamed", "csrf=00&name=Renamed"] {
        let refused = browser.post("/name", body).await;
        assert_eq!(refused.status, 403, "{body}");
    }
    // Nor does a form another site posts, a sign-in among them; the game's login window sends no
    // such header and is not asked.
    let csrf = browser.csrf().await;
    let form = format!("csrf={csrf}&name=Renamed");
    for site in ["cross-site", "same-site"] {
        let headers = [
            ("Cookie", browser.cookie.as_str()),
            ("Sec-Fetch-Site", site),
        ];
        for (path, body) in [
            ("/name", form.as_str()),
            ("/signin", right),
            ("/register", ""),
        ] {
            let refused = post_with(endpoint, path, &headers, body).await;
            assert_eq!(refused.status, 403, "{site} {path}");
        }
        let game = window("Newbie", "old+horse+1");
        let answer = post_with(endpoint, "/auth/v1_2", &headers, &game).await;
        assert_eq!(answer.status, 200);
    }
    let mut store = Store::open(&harness.db_path).unwrap();
    let account = store.accounts().get(AccountId(1)).unwrap().unwrap();
    assert_eq!(account.display_name.as_deref(), Some("Newbie"));

    // What a form did is told by trvd's own words, and not for a link on another site.
    let told = browser.get("/?done=name").await;
    assert!(told.body.contains("Your In-Game Name is changed."));
    let made_up = browser.get("/?done=Zq%20made%20up").await;
    assert!(!made_up.body.contains("class=\"notice"));
    let from_elsewhere = [("Sec-Fetch-Site", "cross-site")];
    let linked = get_with(endpoint, "/?done=deleted", &from_elsewhere).await;
    assert!(!linked.body.contains("Your account is deleted"));

    // Signing out ends the sign-in, not just the cookie.
    let before = browser.cookie.clone();
    let out = browser.submit("/signout", "").await;
    assert_eq!(out.header("location"), Some("/?done=signed-out"));
    assert!(out.header("set-cookie").unwrap().contains("Max-Age=0"));
    browser.cookie = before;
    assert!(!browser.is_signed_in().await);
    let late = browser.post("/name", &form).await;
    assert_eq!(late.status, 401);
    assert!(late.body.contains("action=\"/signin\""));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sign_ins_end_with_the_password_a_revoke_and_a_deny() {
    use libretrv_admin::{AccountParams, AccountRef, Request};

    let harness = with_newbie().await;
    let endpoint = harness.auth_addr();
    let newbie = AccountParams {
        account: AccountRef::Id(libretrv_admin::AccountId(1)),
    };

    // A password change keeps its browser under a new sign-in and ends the other browser, the
    // tickets and the session in the game.
    let mut here = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let there = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let player = play(&harness).await;
    harness.wait_for_sessions(1).await;
    let page = here.get("/").await.body;
    assert!(page.contains("class=\"plate in\""), "{page}");
    assert!(page.contains("now in the hub"), "{page}");
    assert!(
        page.contains("<td data-label=\"What\"><span>The game, ends <time"),
        "{page}"
    );
    for (fields, field) in [
        ("new_password=short&new_password2=short", "new_password"),
        (
            "new_password=new+horse+2&new_password2=new+horse+3",
            "new_password2",
        ),
        (
            "new_password=new+horse+2&new_password2=new+horse+2",
            "password",
        ),
    ] {
        let form = format!("password=wrong+horse&{fields}");
        let refused = here.submit("/password", &form).await;
        assert!(matches!(refused.status, 400 | 401));
        let error = format!("id=\"password-{field}-error\"");
        assert!(refused.body.contains(&error), "{field}");
        assert!(refused.body.contains("<details class=\"change\" open>"));
    }
    let before = here.cookie.clone();
    let form = "password=old+horse+1&new_password=new+horse+2&new_password2=new+horse+2";
    let changed = here.submit("/password", form).await;
    assert_eq!(changed.header("location"), Some("/?done=password"));
    assert_ne!(here.cookie, before);
    assert!(here.is_signed_in().await);
    assert!(!there.is_signed_in().await);
    let mut old = Browser::new(endpoint);
    old.cookie = before;
    assert!(!old.is_signed_in().await);
    harness.wait_for_sessions(0).await;
    drop(player);
    let page = here.get("/").await.body;
    assert!(!page.contains("The game, ends"), "{page}");

    // Signing out everywhere ends the other browser and the tickets, not this one.
    let there = Browser::signed_in(endpoint, "Newbie", "new+horse+2").await;
    let game = window("Newbie", "new+horse+2");
    assert_eq!(post(endpoint, "/auth/v1_2", &game).await.status, 200);
    let out = here.submit("/signout-everywhere", "").await;
    assert_eq!(out.header("location"), Some("/?done=everywhere"));
    assert!(here.is_signed_in().await && !there.is_signed_in().await);
    let mut store = Store::open(&harness.db_path).unwrap();
    let now = time::OffsetDateTime::now_utc();
    let live = store.auth().live_tickets(Some(AccountId(1)), now).unwrap();
    assert!(live.is_empty());

    // Each of the two is in the audit log as the player's.
    for action in ["auth.password", "auth.revoke"] {
        let audit = store.audit().tail(1, Some(action)).unwrap();
        assert_eq!(audit[0].target.as_deref(), Some("account:1"));
        let note = audit[0].note.as_deref().unwrap();
        assert!(note.contains("by its player on the account page"), "{note}");
    }

    // A password set out of the page's sight (a reset code's, say) ends every sign-in.
    let hash = store.auth().login("Newbie").unwrap().unwrap().password_hash;
    store
        .auth()
        .set_password(Actor::server(), AccountId(1), &hash.replace("m=", "m=0"))
        .unwrap();
    assert!(!here.is_signed_in().await);
    store
        .auth()
        .set_password(Actor::server(), AccountId(1), &hash)
        .unwrap();
    assert!(!here.is_signed_in().await, "ended, not paused");

    // So do an admin's revoke and deny, and a denied player does not sign in again.
    let mut admin = harness.admin().await;
    let here = Browser::signed_in(endpoint, "Newbie", "new+horse+2").await;
    let revoke = Request::AuthRevoke(newbie.clone());
    admin.call(&revoke).await.unwrap();
    assert!(!here.is_signed_in().await);
    let here = Browser::signed_in(endpoint, "Newbie", "new+horse+2").await;
    admin.call(&Request::AccountDeny(newbie)).await.unwrap();
    assert!(!here.is_signed_in().await);
    let form = "login=Newbie&password=new+horse+2";
    let refused = Browser::new(endpoint).post("/signin", form).await;
    assert_eq!(refused.status, 403);
    assert!(refused.body.contains("This account is turned off"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn player_renames_itself() {
    let harness = with_newbie().await;
    harness.allow_and_skip(900_000_000_000_301, "Veteran").await;
    let mut browser = Browser::signed_in(harness.auth_addr(), "Newbie", "old+horse+1").await;
    let player = play(&harness).await;
    harness.wait_for_sessions(1).await;
    for (name, why) in [
        ("Zq", "too short"),
        ("Zq+name", "only letters"),
        ("veteran", "another player"),
        ("Newbie", "yours already"),
    ] {
        let refused = browser.submit("/name", &format!("name={name}")).await;
        assert_eq!(refused.status, 400, "{name}");
        assert!(refused.body.contains("id=\"name-name-error\""), "{name}");
        assert!(refused.body.contains(why), "{name}");
    }
    harness.wait_for_sessions(1).await;
    let renamed = browser.submit("/name", "name=Zq_Renamed").await;
    assert_eq!(renamed.header("location"), Some("/?done=name"));
    let page = browser.get("/").await.body;
    assert!(page.contains("<h1>Zq_Renamed</h1>"));
    assert!(page.contains("You can change it again <time"));
    let soon = browser.submit("/name", "name=Zq_Again").await;
    assert_eq!(soon.status, 400);
    harness.wait_for_sessions(0).await;
    drop(player);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn player_downloads_its_data_alone() {
    // A veteran whose invite "Newbie" came by, who reported it and is its friend; and a note.
    let harness = Harness::start_with(Options {
        auth: Some(libretrvd::AuthSettings::libre(&TICKET_KEY)),
        prepare: Some(Box::new(|store| {
            let admin = Actor::Admin { uid: 1, pid: 1 };
            let veteran = store
                .accounts()
                .allow(admin, "900000000000301", Some("Zq_Veteran"))
                .unwrap()
                .id;
            let invite = NewCode {
                kind: CodeKind::Invite,
                code: digest("zq invite"),
                account: None,
                uses: 1,
                expires_at: None,
                note: None,
                inviter: Some(veteran),
                claim: None,
            };
            store.auth().create_code(admin, &invite).unwrap();
            let newbie = whole_account(store, "Newbie", Some(digest("zq invite")));
            store.friends().request(newbie, veteran, 1_000).unwrap();
            let mut moderation = store.moderation();
            moderation.report(admin, veteran, newbie).unwrap();
            moderation
                .note(admin, newbie, "uid 1", "zq secret note")
                .unwrap();
        })),
        ..Options::default()
    })
    .await;
    let mut browser = Browser::signed_in(harness.auth_addr(), "Newbie", "old+horse+1").await;
    let file = browser.submit("/data", "").await;
    assert_eq!(file.status, 200);
    assert_eq!(
        file.header("content-disposition"),
        Some("attachment; filename=\"libretrv-Newbie.json\"")
    );
    let data: serde_json::Value = serde_json::from_str(&file.body).unwrap();
    assert_eq!(data["account"]["display_name"], "Newbie");
    assert_eq!(data["tables"]["account_logins"][0]["login_name"], "Newbie");
    assert!(data["tables"]["referrals"][0]["signed_up_at"].is_string());
    for hidden in [
        "zq secret note",
        "argon2",
        "inviter_id",
        "reporter_id",
        "other_id",
        "Zq_Veteran",
        "spam_reports",
    ] {
        assert!(!file.body.contains(hidden), "{hidden}");
    }
    let mut store = Store::open(&harness.db_path).unwrap();
    let audit = store.audit().tail(1, Some("account.export")).unwrap();
    assert!(audit[0].target.as_deref().unwrap().starts_with("account:"));
    let note = audit[0].note.as_deref().unwrap();
    assert!(note.contains("by its player"), "{note}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn player_deletes_its_account() {
    use libretrv_admin::{AccountParams, AccountRef, MuteParams, Request};

    let harness = with_newbie().await;
    let endpoint = harness.auth_addr();
    let account = AccountRef::Id(libretrv_admin::AccountId(1));
    let mut admin = harness.admin().await;
    let mut browser = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let right = "password=old+horse+1&name=Newbie";

    let other_name = "password=old+horse+1&name=newbie";
    let refused = browser.submit("/delete", other_name).await;
    assert_eq!(refused.status, 400);
    assert!(refused.body.contains("id=\"delete-name-error\""));
    let refused = browser
        .submit("/delete", "password=wrong+horse&name=Newbie")
        .await;
    assert_eq!(refused.status, 401);
    assert!(refused.body.contains("id=\"delete-password-error\""));

    let mute = MuteParams {
        account: account.clone(),
        reason: "zq secret reason".into(),
        minutes: Some(120),
        channel: None,
    };
    admin.call(&Request::AccountMute(mute)).await.unwrap();
    let page = browser.get("/").await.body;
    assert!(page.contains("No chat, ends <time"), "{page}");
    assert!(!page.contains("zq secret reason"));
    assert!(page.contains("once your restrictions end") && !page.contains("action=\"/delete\""));
    assert_eq!(browser.submit("/delete", right).await.status, 409);
    let unmute = Request::AccountUnmute(AccountParams { account });
    admin.call(&unmute).await.unwrap();

    let asked = browser.submit("/delete", right).await;
    assert_eq!(asked.header("location"), Some("/?done=delete-asked"));
    let page = browser.get("/").await.body;
    assert!(page.contains("Your account will be deleted <time") && page.contains("in the game"));
    let store = Store::open(&harness.db_path).unwrap();
    let due = store.erasure_of(AccountId(1)).unwrap().unwrap();
    let left = due - time::OffsetDateTime::now_utc();
    assert_eq!(left.whole_hours(), 7 * 24 - 1);
    assert_eq!(
        browser.submit("/keep", "").await.header("location"),
        Some("/?done=kept")
    );
    assert_eq!(store.erasure_of(AccountId(1)).unwrap(), None);
    assert!(browser.get("/").await.body.contains("action=\"/delete\""));
}

/// An account is erased once its week is over, and one asks for its 2FA code first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deletion_comes_after_a_week() {
    let (harness, mut mail, mut store) = with_way_back(|store| {
        let week = time::Duration::days(8);
        let asked = time::OffsetDateTime::now_utc() - week;
        assert!(store.ask_erasure(AccountId(1), asked).unwrap());
        whole_account(store, "Other", None);
    })
    .await;
    let told = mail.next().await;
    assert_eq!(told.to, "newbie@example.org");
    assert!(told.words().contains("your account was deleted"));
    assert!(store.auth().login("Newbie").unwrap().is_none());
    let left = store.accounts().get(AccountId(1)).unwrap().unwrap();
    assert!(left.display_name.is_none() && !left.allowed);
    let audit = store.audit().tail(1, Some("account.delete")).unwrap();
    let note = audit[0].note.as_deref().unwrap();
    assert!(note.starts_with("by its player"), "{note}");

    let other = store.auth().login("Other").unwrap().unwrap().account;
    let mut auth = store.auth();
    auth.set_email(Actor::server(), other, "other@example.org")
        .unwrap();
    auth.set_two_factor(Actor::server(), other, None, &[])
        .unwrap();
    switch_two_factor(&harness, true).await;
    let mut browser = Browser::new(harness.auth_addr());
    browser
        .post("/signin", "login=Other&password=old+horse+1")
        .await;
    let code = mail.next().await.code().unwrap().to_owned();
    browser.post("/signin/code", &format!("code={code}")).await;
    assert!(browser.is_signed_in().await);
    let form = "password=old+horse+1&name=Other";
    let refused = browser.submit("/delete", form).await;
    assert_eq!(refused.status, 401);
    assert!(refused.body.contains("id=\"delete-code-error\""));
    assert!(refused.body.contains("action=\"/delete/code\""));
    assert_eq!(store.erasure_of(other).unwrap(), None);
}

/// Switches sign-up over the admin socket, as `trvctl auth signup` does.
/// The launcher's sign-in gives the game's ticket, and a kept one gives more until the player
/// signs out, changes its password or is denied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launcher_signs_in_and_keeps_it() {
    use serde_json::Value;

    let harness = with_newbie().await;
    let endpoint = harness.auth_addr();
    assert_eq!(get(endpoint, "/launcher.json").await.status, 404);
    let sign_in = async |form: &str| {
        let answer = post(endpoint, "/launcher/signin", form).await;
        let body = serde_json::from_str::<Value>(&answer.body).unwrap_or(Value::Null);
        (answer.status, body)
    };
    let resume = async |token: &str| {
        let form = format!("token={token}");
        post(endpoint, "/launcher/resume", &form).await
    };
    let token = async || {
        let (status, body) = sign_in("username=newbie&password=old+horse+1&keep=1").await;
        assert_eq!(status, 200);
        body["token"].as_str().unwrap().to_owned()
    };

    let (status, body) = sign_in("username=newbie&password=old+horse+1").await;
    assert_eq!(
        (status, &body["name"], &body["token"]),
        (200, &"Newbie".into(), &Value::Null)
    );
    assert_eq!(body["shown"], "Newbie", "its In-Game Name");
    let ticket = body["ticket"].as_str().unwrap();
    let config = config_for(TestIdentity::issued(ticket).unwrap());
    drop(login_with(harness.as_addr(), config).await);
    assert_eq!(
        sign_in("username=newbie&password=wrong+horse&keep=1")
            .await
            .0,
        401
    );

    let kept = token().await;
    for _ in 0..2 {
        let again = resume(&kept).await;
        assert!(again.status == 200 && again.body.contains("authTicket"));
    }
    assert_eq!(resume("").await.status, 401);
    assert_eq!(resume(&"0".repeat(64)).await.status, 401);
    let elsewhere = [("Sec-Fetch-Site", "cross-site")];
    let form = format!("token={kept}");
    let refused = post_with(endpoint, "/launcher/resume", &elsewhere, &form).await;
    assert_eq!(refused.status, 403);
    let out = post(endpoint, "/launcher/signout", &form).await;
    assert_eq!((out.status, resume(&kept).await.status), (200, 401));

    let kept = token().await;
    let mut browser = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let everywhere = browser.submit("/signout-everywhere", "").await;
    assert_eq!((everywhere.status, resume(&kept).await.status), (303, 401));

    let kept = token().await;
    let mut store = Store::open(&harness.db_path).unwrap();
    let hash = store.auth().login("newbie").unwrap().unwrap().password_hash;
    (store
        .auth()
        .set_password(Actor::server(), AccountId(1), &hash))
    .unwrap();
    assert_eq!(resume(&kept).await.status, 401);
}

async fn switch(harness: &Harness, mode: libretrv_admin::SignupMode, approval: bool) {
    let params = libretrv_admin::AuthSignupParams {
        mode: Some(mode),
        approval: Some(approval),
        web: None,
    };
    let request = libretrv_admin::Request::AuthSignup(params);
    let status: libretrv_admin::results::AuthStatus =
        harness.admin().await.call_as(&request).await.unwrap();
    assert!(status.web_signup);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn join_page_follows_the_switch() {
    use libretrv_admin::SignupMode;

    let (harness, mut mail) = with_newbie_and_mail().await;
    let endpoint = harness.auth_addr();
    let mut browser = Browser::new(endpoint);
    let register = |login: &'static str| async move {
        let form = sign_up("", login);
        post(endpoint, "/register", &form).await
    };
    let approved = |login: &str| {
        let mut store = Store::open(&harness.db_path).unwrap();
        let login = store.auth().login(login).unwrap();
        login.map(|login| login.approved)
    };
    let link = "<a href=\"/join\">Create an account</a>";

    // The name for the game is asked for, and another player's is refused with the rest kept.
    switch(&harness, SignupMode::Open, false).await;
    let form = sign_up("", "Fresh").replace("name=Fresh", "name=nEWBIE");
    let refused = post(endpoint, "/register", &form).await;
    assert_eq!(refused.status, 400);
    assert!(refused.body.contains("Another player has that name"));
    assert!(refused.body.contains("id=\"signup-name-error\""));
    for kept in ["nEWBIE", "Fresh", "Fresh@example.org"] {
        assert!(
            refused.body.contains(&format!("value=\"{kept}\"")),
            "{kept}"
        );
    }
    assert!(refused.body.contains("src=\"/join.js\""));
    let ask = |typed: &'static str| async move {
        let answer = post(endpoint, "/join/free", typed).await;
        assert_eq!(answer.status, 200);
        serde_json::from_str::<serde_json::Value>(&answer.body).unwrap()
    };
    for free in ["name=Fresh", "login=Fresh"] {
        assert_eq!(
            ask(free).await,
            serde_json::json!({"why": null, "others": []})
        );
    }
    assert_eq!(
        ask("name=newbie").await,
        serde_json::json!({
            "why": "Another player has that name; choose another.",
            "others": ["newbie_", "Thenewbie", "newbie7"],
        })
    );
    assert_eq!(ask("login=NEWBIE").await["why"], "The login name is taken.");
    let bad = ask("name=no+spaces").await;
    assert_eq!(bad["why"], "Use only letters, digits and underscores.");
    assert_eq!(approved("Fresh"), None);
    switch(&harness, SignupMode::Off, false).await;
    assert_eq!(post(endpoint, "/join/free", "name=Fresh").await.status, 403);
    switch(&harness, SignupMode::Invite, false).await;

    // By invite, the default: a required code, a setup code in a form of its own.
    let page = get(endpoint, "/join").await;
    assert_eq!(page.status, 200);
    assert!(page.body.contains("id=\"signup-code\""));
    assert!(page.body.contains("id=\"code-code\""));
    assert!(!page.body.contains("lets each new player in"));
    assert!(page.body.contains("Or sign up in the game"));
    assert!(get(endpoint, "/signin").await.body.contains(link));
    let refused = register("First").await;
    assert_eq!(refused.status, 400);
    assert!(refused.body.contains("id=\"signup-code-error\""));
    assert!(refused.body.contains("value=\"First\""));
    assert_eq!(approved("First"), None);

    let front = get(endpoint, "/").await;
    assert_eq!(front.status, 200);
    for part in [
        "href=\"/join\"",
        "href=\"/signin\"",
        "need an invite code",
        "Nobody is in the game",
    ] {
        assert!(front.body.contains(part), "{part}");
    }
    let policy = front.header("content-security-policy").unwrap();
    assert!(policy.contains("img-src 'self' https:") && !policy.contains("script-src"));

    // Open: no code asked.
    switch(&harness, SignupMode::Open, false).await;
    let page = get(endpoint, "/join").await.body;
    assert!(!page.contains("id=\"signup-code\""));
    assert!(page.contains("<details class=\"change\" id=\"code\"><summary>"));
    assert!(page.contains("id=\"code-code\""));
    assert!(page.contains("Your first login in the game") && !page.contains(link));
    let made = join(&mut browser, &mut mail, &sign_up("", "First")).await;
    assert_eq!(made.header("location"), Some("/?done=made"));
    assert_eq!(approved("First"), Some(true));
    let mut store = Store::open(&harness.db_path).unwrap();
    let audit = store.audit().tail(1, Some("auth.signup")).unwrap();
    let note = "signed up on the account page by open sign-up";
    assert!(audit[0].note.as_deref().unwrap().starts_with(note));
    let first = store.auth().login("First").unwrap().unwrap().account;
    let email = store.auth().email(first).unwrap();
    assert_eq!(email.as_deref(), Some("First@example.org"));

    // With approval the new login waits.
    switch(&harness, SignupMode::Open, true).await;
    let page = get(endpoint, "/join").await.body;
    assert!(page.contains("lets each new player in"));
    let waits = join(&mut browser, &mut mail, &sign_up("", "Second")).await;
    assert_eq!(waits.header("location"), Some("/?done=waiting"));
    assert_eq!(approved("Second"), Some(false));
    let browser = Browser::signed_in(endpoint, "Second", "correct+horse").await;
    let page = browser.get("/").await.body;
    assert!(page.contains("Your account waits for the admin to let you in."));

    // Off: only a setup code.
    switch(&harness, SignupMode::Off, false).await;
    let page = get(endpoint, "/join").await.body;
    assert!(page.contains("Sign-ups are closed"));
    assert!(!page.contains("id=\"signup-login\""));
    assert!(page.contains("id=\"code-code\""));
    assert!(!get(endpoint, "/signin").await.body.contains(link));
    let refused = register("Third").await;
    assert_eq!(refused.status, 403);
    assert_eq!(approved("Third"), None);

    // Three sign-ups counted so far: open sign-up mails seven more codes this hour. Without its code
    // none makes an account.
    switch(&harness, SignupMode::Open, false).await;
    for at in 0..10 {
        let form = sign_up("", &format!("Burst{at}"));
        let answer = post(endpoint, "/register", &form).await;
        assert_eq!(answer.status, if at < 7 { 303 } else { 429 }, "{at}");
    }
    assert_eq!(approved("Burst0"), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn notice_shows_until_cleared() {
    use libretrv_admin::Request;
    use libretrv_admin::results::ServerState;
    use serde_json::json;

    let mut harness = with_newbie().await;
    let set = async |harness: &Harness, params| {
        let request = Request::from_method_params("server.notice", Some(params)).unwrap();
        let state: ServerState = harness.admin().await.call_as(&request).await.unwrap();
        state.notice
    };
    for page in ["/signin", "/join"] {
        let page = get(harness.auth_addr(), page).await.body;
        assert!(!page.contains("aria-label=\"Notice\""));
    }

    let notice = "Test phase: <b>accounts</b>\n\nmay be wiped & \"reset\"";
    let kept = set(&harness, json!({"text": notice})).await;
    assert_eq!(kept.as_deref(), Some(notice));
    let shown = "<section class=\"site-notice\" aria-label=\"Notice\">\
<p>Test phase: &lt;b&gt;accounts&lt;/b&gt;</p>\
<p>may be wiped &amp; &quot;reset&quot;</p></section><section id=\"sign";
    for page in ["/signin", "/join"] {
        assert!(get(harness.auth_addr(), page).await.body.contains(shown));
    }
    let wrong = "login=Newbie&password=wrong+horse";
    let refused = post(harness.auth_addr(), "/signin", wrong).await;
    assert!(refused.body.contains(shown));
    let browser = Browser::signed_in(harness.auth_addr(), "Newbie", "old+horse+1").await;
    assert!(!browser.get("/").await.body.contains("Test phase"));

    // Kept over a restart, until it is cleared.
    harness.restart().await;
    let state: ServerState = (harness.admin().await)
        .call_as(&Request::ServerState)
        .await
        .unwrap();
    assert_eq!(state.notice.as_deref(), Some(notice));
    assert!(
        get(harness.auth_addr(), "/signin")
            .await
            .body
            .contains(shown)
    );
    assert_eq!(set(&harness, json!({})).await, None);
    for page in ["/signin", "/join"] {
        let page = get(harness.auth_addr(), page).await.body;
        assert!(!page.contains("aria-label=\"Notice\""));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn written_pages_show_only_with_text() {
    use libretrv_admin::results::SitePages;
    use libretrv_admin::{PageText, Request, SignupMode, SitePage, SitePageParams};

    let harness = with_newbie().await;
    let endpoint = harness.auth_addr();
    switch(&harness, SignupMode::Open, false).await;
    let mut admin = harness.admin().await;
    assert_eq!(get(endpoint, "/rules").await.status, 404);
    for path in ["/", "/signin", "/join"] {
        let page = get(endpoint, path).await.body;
        assert!(!page.contains("href=\"/rules\""), "{path}");
    }
    let set = |text: Option<&str>| {
        Request::SitePageSet(SitePageParams {
            page: SitePage::Rules,
            text: text.map(|text| PageText::new(text).unwrap()),
        })
    };
    let text = "# Zq heading\n- <b>zq</b>\n[mail us](https://example.org/)";
    let set_to: SitePages = admin.call_as(&set(Some(text))).await.unwrap();
    assert_eq!((set_to.rules.as_deref(), set_to.terms), (Some(text), None));
    let page = get(endpoint, "/rules").await;
    assert_eq!(page.status, 200);
    assert!(page.body.contains("<h2>Zq heading</h2>") && page.body.contains("&lt;b&gt;zq"));
    assert!(
        page.body
            .contains("<a href=\"https://example.org/\">mail us</a>")
    );
    assert_eq!(get(endpoint, "/terms").await.status, 404);
    for path in ["/", "/signin", "/join"] {
        let page = get(endpoint, path).await.body;
        assert!(
            page.contains("href=\"/rules\"") && !page.contains("/terms"),
            "{path}"
        );
    }
    let form = get(endpoint, "/join").await.body;
    assert!(form.contains("before you sign up"));
    let browser = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    assert!(browser.get("/").await.body.contains("href=\"/rules\""));
    let mut store = Store::open(&harness.db_path).unwrap();
    let kept = store
        .moderation()
        .site_setting(libretrv_store::SiteSetting::Rules);
    assert_eq!(kept.unwrap().as_deref(), Some(text));
    let gone: SitePages = admin.call_as(&set(None)).await.unwrap();
    assert_eq!(gone.rules, None);
    assert_eq!(get(endpoint, "/rules").await.status, 404);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn news_show_on_the_site_until_deleted() {
    use libretrv_admin::Request;
    use libretrv_admin::results::NewsPosts;
    use serde_json::{Value, json};

    let harness = with_newbie().await;
    let endpoint = harness.auth_addr();
    let ask = async |method: &str, params: Value| {
        let request = Request::from_method_params(method, Some(params)).unwrap();
        let answer: Result<NewsPosts, _> = harness.admin().await.call_as(&request).await;
        answer.map(|news| news.posts)
    };
    assert!(!get(endpoint, "/").await.body.contains("href=\"/news\""));
    assert_eq!(get(endpoint, "/news").await.status, 200);
    let post = json!({"title": "<i>Zq</i>", "text": "# One\n- <b>two</b>"});
    let posts = ask("news.save", post).await.unwrap();
    assert_eq!((posts.len(), posts[0].number), (1, 1));
    assert!(get(endpoint, "/").await.body.contains("href=\"/news\""));
    let list = get(endpoint, "/news").await.body;
    assert!(
        list.contains("<a href=\"/news/1\">&lt;i&gt;Zq&lt;/i&gt;</a>") && !list.contains("<b>")
    );
    assert!(list.contains("&lt;b&gt;two"));
    let page = get(endpoint, "/news/1").await;
    assert_eq!(page.status, 200);
    assert!(page.body.contains("<li>&lt;b&gt;two&lt;/b&gt;</li>"));
    let change = json!({"number": 1, "kind": "patch_notes", "title": "Zq 2", "text": "x"});
    ask("news.save", change).await.unwrap();
    let page = get(endpoint, "/news/1").await.body;
    assert!(page.contains("Patch notes") && page.contains("Changed"));
    for wrong in [
        json!({"title": " ", "text": "x"}),
        json!({"title": "x", "text": ""}),
    ] {
        assert!(Request::from_method_params("news.save", Some(wrong)).is_err());
    }
    let missing = json!({"number": 9, "title": "x", "text": "x"});
    assert!(ask("news.save", missing).await.is_err());
    assert!(
        ask("news.delete", json!({"number": 1}))
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(get(endpoint, "/news/1").await.status, 404);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn community_goals_show_on_the_site_and_in_the_api() {
    use libretrv_admin::Request;
    use serde_json::{Value, json};

    let harness = with_newbie().await;
    let endpoint = harness.auth_addr();
    let ask = async |method: &str, params: Value| {
        let request = Request::from_method_params(method, Some(params)).unwrap();
        let answer: Result<Value, _> = harness.admin().await.call_as(&request).await;
        answer.unwrap()
    };
    let front = get(endpoint, "/").await;
    assert!(!front.body.contains("/goals") && !front.body.contains("<script"));
    let of = |title: &str, starts: &str| json!({"title": title, "counts": "ore", "target": 10_000_000, "starts": starts, "ends": "2099-01-01T00:00:00Z"});
    ask("goals.save", of("<i>Zq</i>", "2026-01-01T00:00:00Z")).await;
    ask("goals.save", of("Zq later", "2098-01-01T00:00:00Z")).await;
    let front = get(endpoint, "/").await;
    assert!(front.body.contains("&lt;i&gt;Zq&lt;/i&gt;") && !front.body.contains("Zq later"));
    assert!(front.body.contains("href=\"/goals\"") && front.body.contains("src=\"/goals.js\""));
    assert_eq!(get(endpoint, "/goals.js").await.status, 200);
    let page = get(endpoint, "/goals").await;
    assert_eq!(page.status, 200);
    assert!(
        page.header("content-security-policy")
            .unwrap()
            .contains("connect-src 'self'")
    );
    assert!(
        page.body.contains("<b>0</b> of 10,000,000 ore mined (0%)")
            && page.body.contains("Zq later")
    );
    let launcher = get(endpoint, "/launcher.json").await;
    if launcher.status == 200 {
        let told: Value = serde_json::from_str(&launcher.body).unwrap();
        assert_eq!(told["goals"].as_array().unwrap().len(), 1);
    }

    ask(
        "feature.set",
        json!({"on": false, "features": ["community_goals"]}),
    )
    .await;
    for path in ["/goals", "/goals.js", "/api/v1/goals"] {
        assert_eq!(get(endpoint, path).await.status, 404, "{path}");
    }
    assert!(!get(endpoint, "/").await.body.contains("/goals"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launcher_banner_is_kept_until_cleared() {
    use libretrv_admin::Request;
    use libretrv_admin::results::ServerState;
    use serde_json::json;

    let mut harness = with_newbie().await;
    let set = async |harness: &Harness, params| {
        let request = Request::from_method_params("server.banner", Some(params)).unwrap();
        let state: ServerState = harness.admin().await.call_as(&request).await.unwrap();
        (state.banner, state.banner_link)
    };
    let (picture, link) = ("https://example.org/a.png", "https://example.org/news");
    let both = (Some(picture.to_owned()), Some(link.to_owned()));
    let given = json!({"picture": picture, "link": link});
    assert_eq!(set(&harness, given).await, both);
    harness.restart().await;
    let state: ServerState = (harness.admin().await)
        .call_as(&Request::ServerState)
        .await
        .unwrap();
    assert_eq!((state.banner, state.banner_link), both);
    let alone = set(&harness, json!({"picture": picture})).await;
    assert_eq!(alone, (Some(picture.to_owned()), None));
    assert_eq!(set(&harness, json!({})).await, (None, None));
    let alone = Some(json!({"link": link}));
    let alone = Request::from_method_params("server.banner", alone).unwrap();
    assert!(alone.validate().is_err());
    for bad in [
        "http://example.org/a.png",
        "https://",
        "https://a b",
        "javascript:alert(1)",
    ] {
        let params = Some(json!({"picture": bad}));
        assert!(
            Request::from_method_params("server.banner", params).is_err(),
            "{bad}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_window_signs_up_by_the_mode() {
    use libretrv_admin::results::CodeIssued;
    use libretrv_admin::{AccountRef, InviteCreateParams, Request, SetupCodeParams, SignupMode};

    let harness = with_newbie().await;
    let endpoint = harness.auth_addr();
    let mut admin = harness.admin().await;
    let begun = |login: &str| {
        let mut store = Store::open(&harness.db_path).unwrap();
        let login = store.auth().login(login).unwrap();
        login.is_some_and(|login| login.is_provisional())
    };

    // By invite, the web page's sign-up on: the login window begins one, as ever.
    let invite = Request::InviteCreate(InviteCreateParams {
        uses: 1,
        days: Some(7),
        note: None,
        inviter: None,
    });
    let _: CodeIssued = admin.call_as(&invite).await.unwrap();
    let answer = post(endpoint, "/auth/v1_2", &window("Zq_One", "correct+horse")).await;
    assert_eq!(answer.status, 200);
    assert!(begun("Zq_One"));

    // Open, on the web page alone: an unknown name is a wrong password, and leaves no account.
    switch(&harness, SignupMode::Open, false).await;
    let unknown = post(endpoint, "/auth/v1_2", &window("Zq_Two", "correct+horse")).await;
    let wrong = post(endpoint, "/auth/v1_2", &window("Newbie", "wrong+horse")).await;
    assert_eq!(unknown.status, 401);
    assert_eq!(
        (unknown.status, &unknown.headers, &unknown.body),
        (wrong.status, &wrong.headers, &wrong.body)
    );
    let mut store = Store::open(&harness.db_path).unwrap();
    assert!(store.auth().login("Zq_Two").unwrap().is_none());
    assert!(store.accounts().get(AccountId(3)).unwrap().is_none());

    // A setup code still works there: it moves the login typed onto its account.
    let veteran = harness.allow_and_skip(900_000_000_000_301, "Veteran").await;
    let setup: CodeIssued = admin
        .call_as(&Request::AccountSetupCode(SetupCodeParams {
            account: AccountRef::Id(libretrv_admin::AccountId(veteran)),
            days: None,
        }))
        .await
        .unwrap();
    let answer = post(endpoint, "/auth/v1_2", &window("OldHand", "correct+horse")).await;
    assert_eq!(answer.status, 200);
    let mut config = config_for(TestIdentity::issued(&answer.body).unwrap());
    // The test client answers each text of the box; the name typed first is refused.
    config.names = vec!["Zq_Name".into(), setup.code.clone(), "spare".into()];
    drop(login_with(harness.as_addr(), config).await);
    let moved = store.auth().login("OldHand").unwrap().unwrap();
    assert_eq!(moved.account.0.unsigned_abs(), veteran);
    assert!(!moved.is_provisional());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_sign_up_stays_in_game_without_the_web_page() {
    let harness = Harness::start_with(Options {
        auth: Some(libretrvd::AuthSettings::libre(&TICKET_KEY).with_open_sign_up()),
        ..Options::default()
    })
    .await;
    let form = window("Newbie", "correct+horse");
    let begun = post(harness.auth_addr(), "/auth/v1_2", &form).await;
    assert_eq!(begun.status, 200);
    let mut config = config_for(TestIdentity::issued(&begun.body).unwrap());
    config.names = vec!["Zq_Newbie".to_owned()];
    drop(login_with(harness.as_addr(), config).await);
    let mut store = Store::open(&harness.db_path).unwrap();
    let login = store.auth().login("Newbie").unwrap().unwrap();
    assert!(!login.is_provisional());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_sign_up_waits_for_its_setup() {
    use libretrv_admin::results::{AccountEmail, AuditEntry, AuthStatus, SignupNumbers};
    use libretrv_admin::{AuditTailParams, Request};
    use serde_json::json;

    let mut mail = MailSink::start().await;
    let verify = human_check("play.example.org").await;
    let mut harness = Harness::start_with(Options {
        auth: Some(libretrvd::AuthSettings::libre(&TICKET_KEY).with_captcha_at(&verify)),
        ..Options::default()
    })
    .await;
    let endpoint = harness.auth_addr();
    let mut admin = harness.admin().await;
    let request = |method: &str, params: serde_json::Value| -> Request {
        serde_json::from_value(json!({"method": method, "params": params})).unwrap()
    };
    let open = request("auth.signup", json!({"mode": "open"}));

    // Nothing opens without a mail server that works.
    let refused = admin.call(&open).await.unwrap_err().to_string();
    assert!(refused.contains("set a mail server first"), "{refused}");
    assert_eq!(get(endpoint, "/join").await.status, 404);
    let relay = json!({"host": "127.0.0.1", "port": mail.port, "security": "none",
        "from": "no-reply@example.org"});
    let set = request("mail.set", relay.clone());
    let status: AuthStatus = admin.call_as(&set).await.unwrap();
    assert!(status.setup.mail.is_some() && !status.setup.mail_proven);
    assert!(admin.call(&open).await.is_err());

    // The code of the test mail proves it.
    let test = request("mail.test", json!({"to": "admin@example.org"}));
    let status: AuthStatus = admin.call_as(&test).await.unwrap();
    assert_eq!(status.setup.testing.as_deref(), Some("admin@example.org"));
    let arrived = mail.next().await;
    assert_eq!(arrived.to, "admin@example.org");
    let code = arrived.code().unwrap().to_owned();
    let other = if code == "000000" { "111111" } else { "000000" };
    let wrong = request("mail.confirm", json!({"code": other}));
    assert!(admin.call(&wrong).await.is_err());
    let right = request("mail.confirm", json!({"code": code}));
    let status: AuthStatus = admin.call_as(&right).await.unwrap();
    assert!(status.setup.mail_proven && status.setup.testing.is_none());
    let status: AuthStatus = admin.call_as(&set).await.unwrap();
    assert!(status.setup.mail_proven, "the same server stays proven");

    // The human check's secret key is one Cloudflare knows.
    let keys = |secret: &str| json!({"site_key": "zq-site", "secret": secret});
    let unknown = request("captcha.set", keys("zq-other"));
    let refused = admin.call(&unknown).await.unwrap_err().to_string();
    assert!(
        refused.contains("does not know that secret key"),
        "{refused}"
    );
    let known = request("captcha.set", keys("zq-secret"));
    let status: AuthStatus = admin.call_as(&known).await.unwrap();
    assert_eq!(status.setup.captcha.as_deref(), Some("zq-site"));
    assert!(!status.setup.joins, "the page is off still");

    // Open sign-up turns the page on, which cannot go off under it.
    let status: AuthStatus = admin.call_as(&open).await.unwrap();
    assert!(status.web_signup && status.setup.joins);
    let off = request("auth.signup", json!({"web": false}));
    assert!(admin.call(&off).await.is_err());

    // The form has the check, under a policy that lets it in; no other page has.
    let page = get(endpoint, "/join").await;
    assert!(page.body.contains("data-sitekey=\"zq-site\""));
    let policy = |answer: &Answer| {
        let policy = answer.header("content-security-policy").unwrap();
        policy.contains("https://challenges.cloudflare.com")
    };
    assert!(policy(&page) && !policy(&get(endpoint, "/").await));
    assert_eq!(page.header("referrer-policy"), Some("strict-origin"));
    let mut browser = Browser::new(endpoint);
    let form = sign_up("", "Newbie");
    for answer in ["", "&cf-turnstile-response=robot"] {
        let refused = browser.post("/register", &format!("{form}{answer}")).await;
        assert_eq!(refused.status, 400);
        assert!(
            refused
                .body
                .contains("The check that you are human did not pass")
        );
    }
    assert!(mail.is_quiet());
    let form = format!("{form}&cf-turnstile-response=human");
    let made = join(&mut browser, &mut mail, &form).await;
    assert_eq!(made.header("location"), Some("/?done=made"));
    let numbers: SignupNumbers = admin.call_as(&Request::SignupsNumbers).await.unwrap();
    let week = &numbers.weeks[0];
    assert_eq!((week.started, week.proven, week.joined), (1, 1, 1));
    assert_eq!((week.played, week.stayed), (0, None));
    let email = request("account.email", json!({"account": "1"}));
    let email: AccountEmail = admin.call_as(&email).await.unwrap();
    assert_eq!(email.email.as_deref(), Some("Newbie@example.org"));

    // It all outlives a restart, and each step is audited.
    let tail = Request::AuditTail(AuditTailParams {
        n: 50,
        action_prefix: None,
    });
    let audit: Vec<AuditEntry> = admin.call_as(&tail).await.unwrap();
    for action in [
        "mail.set",
        "mail.test",
        "mail.confirm",
        "captcha.set",
        "auth.signup_mode",
        "auth.signup_web",
    ] {
        assert!(audit.iter().any(|entry| entry.action == action), "{action}");
    }
    drop(admin);
    harness.restart().await;
    let mut admin = harness.admin().await;
    let status: AuthStatus = admin.call_as(&Request::AuthStatus).await.unwrap();
    assert!(status.web_signup && status.setup.joins);
    assert_eq!(status.setup.captcha.as_deref(), Some("zq-site"));

    // Another mail server is to be proven again: until then nobody new signs up.
    let mut other = relay;
    other["from"] = json!("other@example.org");
    let status: AuthStatus = admin.call_as(&request("mail.set", other)).await.unwrap();
    assert!(!status.setup.mail_proven && !status.setup.joins);
    let endpoint = harness.auth_addr();
    let page = get(endpoint, "/join").await.body;
    assert!(page.contains("Nobody new can join now."), "{page}");
    assert_eq!(post(endpoint, "/register", &form).await.status, 403);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn taken_address_reads_as_a_free_one() {
    use libretrv_admin::SignupMode;

    let (harness, mut mail) = with_newbie_and_mail().await;
    let endpoint = harness.auth_addr();
    switch(&harness, SignupMode::Open, false).await;
    let mut store = Store::open(&harness.db_path).unwrap();
    let mut auth = store.auth();
    let set = auth.set_email(Actor::server(), AccountId(1), "newbie@example.org");
    assert_eq!(set.unwrap(), None);

    let mut browser = Browser::new(endpoint);
    let form = sign_up("", "Other").replace("Other%40", "NEWBIE%40");
    let asked = browser.post("/register", &form).await;
    assert_eq!(asked.header("location"), Some("/join/code"));
    let page = browser.get("/join/code").await.body;
    assert!(page.contains("A code is on its way to NEWBIE@example.org"));
    let arrived = mail.next().await;
    assert!(arrived.text.contains("you already have an account"));
    assert_eq!(arrived.code(), None);
    for left in (0..5).rev() {
        let wrong = browser.post("/join/code", "code=123456").await;
        assert_eq!(wrong.status, 400);
        let says = if left == 0 {
            "Too many wrong codes"
        } else {
            "That is not the code in the mail"
        };
        assert!(wrong.body.contains(says), "{left}");
    }
    assert!(store.auth().login("Other").unwrap().is_none());
    let ended = browser.get("/join/code").await;
    assert_eq!(ended.header("location"), Some("/join"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn player_proves_its_address() {
    let (harness, mut mail) = with_newbie_and_mail().await;
    let mut browser = Browser::signed_in(harness.auth_addr(), "Newbie", "old+horse+1").await;
    let mut store = Store::open(&harness.db_path).unwrap();
    let mut kept = || store.auth().email(AccountId(1)).unwrap();
    assert!(browser.get("/").await.body.contains("has no address yet"));

    let wrong = "email=one%40example.org&password=wrong+horse";
    assert_eq!(browser.submit("/email", wrong).await.status, 401);
    let bad = "email=one&password=old+horse+1";
    assert_eq!(browser.submit("/email", bad).await.status, 400);
    assert!(mail.is_quiet());
    for (address, before) in [("one", None), ("two", Some("one@example.org"))] {
        let form = format!("email={address}%40example.org&password=old+horse+1");
        let asked = browser.submit("/email", &form).await;
        assert_eq!(asked.header("location"), Some("/?done=email-sent"));
        let arrived = mail.next().await;
        assert_eq!(arrived.to, format!("{address}@example.org"));
        assert_eq!(
            kept().as_deref(),
            before,
            "nothing changes without the code"
        );
        let code = format!("code={}", arrived.code().unwrap());
        let done = browser.submit("/email/code", &code).await;
        assert_eq!(done.header("location"), Some("/?done=email"));
    }
    assert_eq!(kept().as_deref(), Some("two@example.org"));
    let told = mail.next().await;
    assert_eq!(told.to, "one@example.org");
    assert!(!told.text.contains("two@example.org"));
}

/// A mail that waited goes out as trvd starts, and only what became of it stays, as it
/// does of a code sent at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mails_wait_in_the_store_and_leave_a_note() {
    let mut mail = MailSink::start().await;
    let port = mail.port;
    let harness = with_page(move |store| {
        whole_account(store, "Newbie", None);
        MailSink::prove(port, store);
        let says = r#"{"title":"zq title","lines":["Zq line."],"unasked":"Zq end."}"#;
        let now = time::OffsetDateTime::now_utc();
        let mut mails = store.mails();
        for (to, says) in [("one@example.org", says), ("two@example.org", "{}")] {
            mails
                .queue("zq", Some(AccountId(1)), to, says, now)
                .unwrap();
        }
    })
    .await;
    let arrived = mail.next().await;
    assert_eq!(arrived.to, "one@example.org");
    assert!(arrived.text.contains("zq title") && arrived.text.contains("Zq line."));
    let store = std::sync::Mutex::new(Store::open(&harness.db_path).unwrap());
    let outcomes = || {
        let rows = store.lock().unwrap().mails().recent(9).unwrap();
        let rows = rows
            .iter()
            .map(|row| (row.kind.clone(), row.outcome, row.tries));
        rows.collect::<Vec<_>>()
    };
    let row = |kind: &str, outcome, tries| (kind.to_owned(), outcome, tries);
    let noted = [
        row("zq", MailOutcome::Waiting, 1),
        row("zq", MailOutcome::Sent, 1),
    ];
    while outcomes() != noted {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    let mut browser = Browser::signed_in(harness.auth_addr(), "Newbie", "old+horse+1").await;
    let form = "email=one%40example.org&password=old+horse+1";
    let asked = browser.submit("/email", form).await;
    assert_eq!(asked.header("location"), Some("/?done=email-sent"));
    assert_eq!(outcomes()[0], row("new-address", MailOutcome::Sent, 1));
}

/// [`with_newbie_and_mail`] at a public address, "Newbie" with the address newbie@example.org and
/// `prepare` run on its store.
async fn with_way_back(
    prepare: impl FnOnce(&mut Store) + Send + 'static,
) -> (Harness, MailSink, Store) {
    with_way_back_and(prepare, None).await
}

/// [`with_way_back`] with `admin.address_days`.
async fn with_way_back_and(
    prepare: impl FnOnce(&mut Store) + Send + 'static,
    address_days: Option<u32>,
) -> (Harness, MailSink, Store) {
    let mail = MailSink::start().await;
    let port = mail.port;
    let auth = libretrvd::AuthSettings::libre(&TICKET_KEY)
        .with_api("https://trv.example.org")
        .with_proxies("127.0.0.1/32".parse().unwrap())
        .with_web_signup();
    let harness = Harness::start_with(Options {
        auth: Some(auth),
        prepare: Some(Box::new(move |store| {
            whole_account(store, "Newbie", None);
            MailSink::prove(port, store);
            let mut auth = store.auth();
            auth.set_email(Actor::server(), AccountId(1), "newbie@example.org")
                .unwrap();
            prepare(store);
        })),
        address_days,
        ..Options::default()
    })
    .await;
    let store = Store::open(&harness.db_path).unwrap();
    (harness, mail, store)
}

const NEW_PASSWORD: &str = "password=new+horse+2&password2=new+horse+2";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forgotten_login_comes_back_by_mail() {
    let (harness, mut mail, store) = with_way_back(|_| {}).await;
    let endpoint = harness.auth_addr();
    let browser = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    assert!(
        get(endpoint, "/signin")
            .await
            .body
            .contains("href=\"/forgot\"")
    );
    assert_eq!(post(endpoint, "/forgot", "who=a+b").await.status, 400);

    // Whether there is such an account does not show.
    let mut answers = Vec::new();
    for who in [
        "nobody",
        "nobody%40example.org",
        "newbie",
        "NEWBIE%40example.org",
    ] {
        let asked = post(endpoint, "/forgot", &format!("who={who}")).await;
        assert_eq!(asked.header("location"), Some("/forgot?done=sent"));
        answers.push((asked.status, asked.body));
    }
    answers.dedup();
    assert_eq!(answers.len(), 1);
    let mut keys = Vec::new();
    for _ in 0..2 {
        let arrived = mail.next().await;
        assert_eq!(arrived.to, "newbie@example.org");
        let words = arrived.words();
        assert!(words.contains("is Newbie.") && words.contains("https://trv.example.org/reset#"));
        keys.push(arrived.key().unwrap());
    }
    let key = &keys[0];
    let now = time::OffsetDateTime::now_utc();
    let mut store = store;
    assert!(store.auth().reset_of(&digest(key), now).unwrap().is_some());
    let late = now + time::Duration::minutes(31);
    assert!(store.auth().reset_of(&digest(key), late).unwrap().is_none());

    let page = get(endpoint, "/reset").await;
    assert_eq!(page.header("referrer-policy"), Some("no-referrer"));
    assert!(page.body.contains("src=\"/reset.js\""));
    assert_eq!(get(endpoint, "/reset.js").await.status, 200);
    let opened = post(endpoint, "/reset", &format!("token={key}")).await;
    assert!(opened.body.contains("<strong>Newbie</strong>"));
    for (weak, why) in [
        ("short", "8 to 128 characters"),
        ("Passw0rd!", "too common"),
        ("newbie%40example.org", "too close to your name"),
    ] {
        let form = format!("token={key}&password={weak}&password2={weak}");
        let refused = post(endpoint, "/reset/password", &form).await;
        assert!(
            refused.status == 400 && refused.body.contains(why),
            "{weak}"
        );
    }
    assert!(browser.is_signed_in().await, "nothing changed yet");

    let form = format!("token={key}&{NEW_PASSWORD}");
    let set = post(endpoint, "/reset/password", &form).await;
    assert_eq!(set.header("location"), Some("/?done=reset"));
    assert!(set.header("set-cookie").is_none(), "nobody is signed in");
    assert!(!browser.is_signed_in().await);
    let again = Browser::signed_in(endpoint, "Newbie", "new+horse+2").await;
    assert!(again.is_signed_in().await);
    for spent in &keys {
        let form = format!("token={spent}&{NEW_PASSWORD}");
        let gone = post(endpoint, "/reset/password", &form).await;
        assert_eq!(gone.status, 400);
        assert!(gone.body.contains("That link no longer works"));
    }
    let told = mail.next().await;
    assert!(told.words().contains("your password was changed") && told.key().is_none());

    // The sixth question of an address in an hour; the account got no more than its mails.
    let asked = post(endpoint, "/forgot", "who=newbie").await;
    assert_eq!(asked.status, 303);
    assert_eq!(post(endpoint, "/forgot", "who=newbie").await.status, 429);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mailed_link_asks_for_the_second_step() {
    let (harness, mut mail, mut store) = with_way_back(|_| {}).await;
    let endpoint = harness.auth_addr();
    switch_two_factor(&harness, true).await;
    let mut browser = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let start = "how=app&password=old+horse+1";
    let page = browser.submit("/two-factor", start).await;
    assert_eq!(page.status, 303, "{}", page.body);
    let page = browser.get("/").await.body;
    let code = format!("code={}", app_code(&page, 0));
    let codes = recovery_codes(&browser.submit("/two-factor/code", &code).await.body);

    post(endpoint, "/forgot", "who=newbie").await;
    let mut key = None;
    while key.is_none() {
        key = mail.next().await.key();
    }
    let form = format!("token={}&{NEW_PASSWORD}", key.unwrap());
    let before = store.auth().login("newbie").unwrap().unwrap().password_hash;
    for code in ["", "&code=000000"] {
        let refused = post(endpoint, "/reset/password", &format!("{form}{code}")).await;
        assert_eq!(refused.status, 401);
    }
    let kept = store.auth().login("newbie").unwrap().unwrap().password_hash;
    assert_eq!(before, kept);
    let right = format!("{form}&code={}", codes[0]);
    let set = post(endpoint, "/reset/password", &right).await;
    assert_eq!(set.header("location"), Some("/?done=reset"));
    let still = Browser::signed_in(endpoint, "Newbie", "new+horse+2").await;
    assert!(!still.is_signed_in().await, "2FA is asked");
}

/// What happens to an account is mailed to its address: what, when and what to do.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn player_is_told_of_changes_by_mail() {
    let (harness, mut mail, store) = with_way_back(|store| {
        let code = NewCode {
            kind: CodeKind::Setup,
            code: digest("ZQZQZQZQZQZQZQZQ"),
            account: Some(AccountId(1)),
            uses: 1,
            expires_at: None,
            note: None,
            inviter: None,
            claim: None,
        };
        store.auth().create_code(Actor::server(), &code).unwrap();
    })
    .await;
    let endpoint = harness.auth_addr();
    switch_two_factor(&harness, true).await;
    let mut told = async |what: &str| {
        let arrived = mail.next().await;
        let words = arrived.words();
        assert_eq!(arrived.to, "newbie@example.org");
        for says in [what, "When: ", " UTC.", "If "] {
            assert!(words.contains(says), "{says}: {words}");
        }
    };

    let set = "code=ZQZQ-ZQZQ-ZQZQ-ZQZQ&login=Newbie&password=old+horse+1&password2=old+horse+1";
    let set = post(endpoint, "/code", set).await;
    assert_eq!(set.status, 303, "{}", set.body);
    told("a code from an admin").await;

    let mut browser = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let form = "password=old+horse+1&new_password=new+horse+2&new_password2=new+horse+2";
    assert_eq!(browser.submit("/password", form).await.status, 303);
    told("your password was changed").await;

    let start = "how=app&password=new+horse+2";
    browser.submit("/two-factor", start).await;
    let page = browser.get("/").await.body;
    let code = format!("code={}", app_code(&page, 0));
    let codes = recovery_codes(&browser.submit("/two-factor/code", &code).await.body);
    told("2FA is on").await;

    let mut second = Browser::new(endpoint);
    second
        .post("/signin", "login=newbie&password=new+horse+2")
        .await;
    second
        .post("/signin/code", &format!("code={}", codes[0]))
        .await;
    assert!(second.is_signed_in().await);
    told("a recovery code was used").await;

    let off = "password=new+horse+2";
    assert_eq!(browser.submit("/two-factor/off", off).await.status, 303);
    told("2FA is off").await;

    let form = "name=Newbie&password=new+horse+2";
    let asked = browser.submit("/delete", form).await;
    assert_eq!(asked.header("location"), Some("/?done=delete-asked"));
    told("your account will be deleted").await;
    drop(store);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn denied_account_gets_no_way_back() {
    let (harness, mut mail, store) = with_way_back(|store| {
        let admin = Actor::Admin { uid: 1000, pid: 1 };
        store.accounts().deny(admin, AccountId(1)).unwrap();
    })
    .await;
    let asked = post(harness.auth_addr(), "/forgot", "who=newbie").await;
    assert_eq!(asked.header("location"), Some("/forgot?done=sent"));
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(mail.is_quiet());
    let mut store = store;
    assert!(store.mails().recent(9).unwrap().is_empty());
}

/// The code an authenticator app shows for the key on the set-up page, `later` steps from now.
fn app_code(page: &str, later: u64) -> String {
    use hmac::{Hmac, KeyInit, Mac};

    let (_, rest) = page.split_once("class=\"key\">").unwrap();
    let key = rest.split('<').next().unwrap().replace(' ', "");
    let (mut bits, mut held, mut secret) = (0u32, 0, Vec::new());
    for c in key.bytes() {
        let value = if c.is_ascii_uppercase() {
            c - b'A'
        } else {
            c - b'2' + 26
        };
        bits = bits << 5 | u32::from(value);
        held += 5;
        if held >= 8 {
            held -= 8;
            secret.push(u8::try_from(bits >> held & 255).unwrap());
        }
    }
    let now = std::time::SystemTime::UNIX_EPOCH
        .elapsed()
        .unwrap()
        .as_secs();
    let mut mac = Hmac::<sha1::Sha1>::new_from_slice(&secret).unwrap();
    mac.update(&(now / 30 + later).to_be_bytes());
    let sum = mac.finalize().into_bytes();
    let at = usize::from(sum[19] & 15);
    let word = u32::from_be_bytes(sum[at..at + 4].try_into().unwrap()) & 0x7fff_ffff;
    format!("{:06}", word % 1_000_000)
}

fn recovery_codes(page: &str) -> Vec<String> {
    let (_, rest) = page.split_once("class=\"codes\">").unwrap();
    let list = rest.split("</ul>").next().unwrap();
    let codes = list.split("<li>").skip(1);
    codes
        .map(|code| code.trim_end_matches("</li>").to_owned())
        .collect()
}

async fn switch_two_factor(harness: &Harness, on: bool) {
    let request = libretrv_admin::Request::AuthTwoFactor(libretrv_admin::TwoFactorParams { on });
    let status: libretrv_admin::results::AuthStatus =
        harness.admin().await.call_as(&request).await.unwrap();
    assert_eq!(status.two_factor, on);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn app_code_is_asked_everywhere() {
    use libretrv_client::Event;

    let harness = with_newbie().await;
    let endpoint = harness.auth_addr();
    let mut browser = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let start = "how=app&password=old+horse+1";
    assert!(!browser.get("/").await.body.contains("2FA"));
    assert_eq!(browser.submit("/two-factor", start).await.status, 403);
    switch_two_factor(&harness, true).await;

    // Nothing is asked until the app proved its key; then what signed in before is signed out.
    let form = "username=newbie&password=old+horse+1&keep=1";
    let kept = post(endpoint, "/launcher/signin", form).await;
    let kept: serde_json::Value = serde_json::from_str(&kept.body).unwrap();
    let kept = format!("token={}", kept["token"].as_str().unwrap());
    let other = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let wrong = "how=app&password=wrong+horse";
    assert_eq!(browser.submit("/two-factor", wrong).await.status, 401);
    let begun = browser.submit("/two-factor", start).await;
    assert_eq!(begun.header("location"), Some("/#two-factor"));
    let page = browser.get("/").await.body;
    assert!(page.contains("<svg class=\"scan\""));
    assert_eq!(
        browser.submit("/two-factor/code", "code=12").await.status,
        400
    );
    assert!(other.is_signed_in().await);
    let code = format!("code={}", app_code(&page, 0));
    let shown = browser.submit("/two-factor/code", &code).await;
    assert_eq!(shown.status, 200, "{}", shown.body);
    let codes = recovery_codes(&shown.body);
    assert_eq!(codes.len(), 8);
    assert!(browser.is_signed_in().await && !other.is_signed_in().await);
    assert_eq!(post(endpoint, "/launcher/resume", &kept).await.status, 401);
    let account = browser.get("/").await.body;
    assert!(account.contains("2FA is on") && !account.contains("class=\"key\""));

    // The page: a code works once, a recovery code too.
    let mut second = Browser::new(endpoint);
    let password = "login=newbie&password=old+horse+1";
    let asks = second.post("/signin", password).await;
    assert_eq!(asks.header("location"), Some("/signin/code"));
    assert!(!second.is_signed_in().await);
    let ask = second.get("/signin/code").await.body;
    assert!(ask.contains("authenticator app shows"));
    assert_eq!(second.post("/signin/code", &code).await.status, 401);
    let next = format!("code={}", app_code(&page, 1));
    let entered = second.post("/signin/code", &next).await;
    assert_eq!(entered.header("location"), Some("/"));
    assert!(second.is_signed_in().await);
    let used = format!("code={}", codes[0]);
    for signs_in in [true, false] {
        let mut third = Browser::new(endpoint);
        third.post("/signin", password).await;
        third.post("/signin/code", &used).await;
        assert_eq!(third.is_signed_in().await, signs_in);
    }

    // The launcher.
    let asks = post(endpoint, "/launcher/signin", form).await;
    assert_eq!(
        (asks.status, asks.header("x-libretrv-code")),
        (403, Some("app"))
    );
    let refused = post(endpoint, "/launcher/signin", &format!("{form}&{used}")).await;
    assert_eq!(
        (refused.status, refused.header("x-libretrv-code")),
        (401, Some("app"))
    );
    let right = format!("{form}&code={}", codes[1].to_lowercase());
    let signed = post(endpoint, "/launcher/signin", &right).await;
    assert_eq!(signed.status, 200);
    let signed: serde_json::Value = serde_json::from_str(&signed.body).unwrap();
    let ticket = signed["ticket"].as_str().unwrap();
    let config = config_for(TestIdentity::issued(ticket).unwrap());
    login_with(harness.as_addr(), config).await.close().await;

    // The game's login window: its ticket waits for the code in the box, once.
    let window = post(endpoint, "/auth/v1_2", &window("newbie", "old+horse+1")).await;
    let identity = || TestIdentity::issued(&window.body).unwrap();
    let mut config = config_for(identity());
    config.names = vec![
        "nothing".to_owned(),
        codes[2].replace('-', ""),
        "spare".to_owned(),
    ];
    let mut player = login_with(harness.as_addr(), config).await;
    let mut events = Vec::new();
    while let Ok(Some(event)) = player.poll_event(tokio::time::Instant::now()).await {
        if matches!(event, Event::NameRefused { .. } | Event::NameAccepted) {
            events.push(event);
        }
    }
    let refused = Event::NameRefused { code: 1 };
    assert_eq!(events, [refused.clone(), refused, Event::NameAccepted]);
    player.close().await;
    login_with(harness.as_addr(), config_for(identity()))
        .await
        .close()
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mailed_code_is_asked_until_it_is_turned_off() {
    let (harness, mut mail) = with_newbie_and_mail().await;
    let endpoint = harness.auth_addr();
    switch_two_factor(&harness, true).await;
    let mut browser = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let start = "how=email&password=old+horse+1";
    assert_eq!(browser.submit("/two-factor", start).await.status, 400);
    let mut store = Store::open(&harness.db_path).unwrap();
    let set = |store: &mut Store| {
        let mut auth = store.auth();
        auth.set_email(Actor::server(), AccountId(1), "newbie@example.org")
            .unwrap();
    };
    set(&mut store);
    assert_eq!(browser.submit("/two-factor", start).await.status, 303);
    let arrived = mail.next().await;
    assert_eq!(arrived.to, "newbie@example.org");
    assert!(arrived.text.contains("text/html") && arrived.text.contains("text/plain"));
    let code = format!("code={}", arrived.code().unwrap());
    let shown = browser.submit("/two-factor/code", &code).await;
    let codes = recovery_codes(&shown.body);

    // The minute between two mails is not over: the sign-in says so, and a recovery code helps.
    let mut second = Browser::new(endpoint);
    let password = "login=newbie&password=old+horse+1";
    let asks = second.post("/signin", password).await;
    assert_eq!(asks.header("location"), Some("/signin/code?done=unsent"));
    assert!(
        second
            .get("/signin/code")
            .await
            .body
            .contains("newbie@example.org")
    );
    second
        .post("/signin/code", &format!("code={}", codes[0]))
        .await;
    assert!(second.is_signed_in().await);

    // New recovery codes end the old ones.
    let shown = second
        .submit("/two-factor/recovery", "password=old+horse+1")
        .await;
    let newer = recovery_codes(&shown.body);
    let form = |code: &str| format!("username=newbie&password=old+horse+1&code={code}");
    let old = post(endpoint, "/launcher/signin", &form(&codes[1])).await;
    let new = post(endpoint, "/launcher/signin", &form(&newer[1])).await;
    assert_eq!((old.status, new.status), (401, 200));

    // Off for all, the password is enough; on again, the accounts that set it need it again.
    switch_two_factor(&harness, false).await;
    let mut third = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    assert!(third.is_signed_in().await);
    switch_two_factor(&harness, true).await;
    assert!(!third.is_signed_in().await);
    third.post("/signin", password).await;
    assert!(!third.is_signed_in().await);

    // Too many wrong codes end the tries, the right one's too.
    for _ in 0..10 {
        third.post("/signin/code", "code=2222222222").await;
    }
    let locked = third
        .post("/signin/code", &format!("code={}", newer[2]))
        .await;
    assert!(locked.body.contains("Too many wrong codes"));

    // An admin takes it away from who lost it.
    let mut admin = harness.admin().await;
    let off = libretrv_admin::Request::AccountTwoFactorOff(libretrv_admin::AccountParams {
        account: libretrv_admin::AccountRef::Id(libretrv_admin::AccountId(1)),
    });
    admin.call(&off).await.unwrap();
    assert!(admin.call(&off).await.is_err());
    let again = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    assert!(again.is_signed_in().await);
}

/// Turns 2FA on for "Newbie" in `browser`; its recovery codes.
async fn with_app(harness: &Harness, browser: &mut Browser) -> Vec<String> {
    switch_two_factor(harness, true).await;
    browser
        .submit("/two-factor", "how=app&password=old+horse+1")
        .await;
    let page = browser.get("/").await.body;
    let code = format!("code={}", app_code(&page, 0));
    let shown = browser.submit("/two-factor/code", &code).await;
    assert_eq!(shown.status, 200, "{}", shown.body);
    recovery_codes(&shown.body)
}

/// Signs `browser` out and in again as "Newbie"; whether a code was asked.
async fn asks_again(browser: &mut Browser, password: &str) -> bool {
    if browser.is_signed_in().await {
        browser.submit("/signout", "").await;
    }
    let form = format!("login=newbie&password={password}");
    let answer = browser.post("/signin", &form).await;
    assert_eq!(answer.status, 303, "{}", answer.body);
    answer.header("location") == Some("/signin/code")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trusted_browser_skips_the_code() {
    let harness = with_page(|store| {
        whole_account(store, "Newbie", None);
        whole_account(store, "Other", None);
    })
    .await;
    let endpoint = harness.auth_addr();
    let mut first = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let codes = with_app(&harness, &mut first).await;
    let mut codes = codes.iter().map(|code| format!("code={code}"));
    let switch = async |on: bool| {
        let set = serde_json::json!({"method": "feature.set", "params": {"on": on, "features": ["trusted_browsers"]}});
        let set = serde_json::from_value(set).unwrap();
        harness.admin().await.call(&set).await.unwrap();
    };

    // Only the tick makes a trust, and only the right code.
    let mut browser = Browser::new(endpoint);
    assert!(asks_again(&mut browser, "old+horse+1").await);
    let ask = browser.get("/signin/code").await.body;
    assert!(ask.contains("name=\"trust\""));
    let wrong = browser
        .post("/signin/code", "code=2222222222&trust=1")
        .await;
    assert_eq!(wrong.status, 401);
    assert!(!browser.cookie.contains("trust"));
    browser.post("/signin/code", &codes.next().unwrap()).await;
    assert!(asks_again(&mut browser, "old+horse+1").await);
    let ticked = format!("{}&trust=1", codes.next().unwrap());
    browser.post("/signin/code", &ticked).await;
    assert!(browser.cookie.contains("__Host-trv-trust-1="));
    assert!(!asks_again(&mut browser, "old+horse+1").await);
    let wrong = browser
        .post("/signin", "login=newbie&password=wrong+horse")
        .await;
    assert_eq!(wrong.status, 401, "the password is asked all the same");

    // The store keeps no token, another browser and another account's cookie skip nothing.
    let (_, token) = browser.cookie.split_once("trust-1=").unwrap();
    let token = token[..64].to_owned();
    let file = std::fs::read(&harness.db_path).unwrap();
    assert!(!file.windows(64).any(|part| part == token.as_bytes()));
    assert!(asks_again(&mut Browser::new(endpoint), "old+horse+1").await);
    let mut other = Browser::new(endpoint);
    other.cookie = format!("__Host-trv-trust-2={token}");
    assert!(asks_again(&mut other, "old+horse+1").await);

    // The switch.
    switch(false).await;
    assert!(asks_again(&mut browser, "old+horse+1").await);
    let ask = browser.get("/signin/code").await.body;
    assert!(!ask.contains("name=\"trust\""));
    let ticked = format!("{}&trust=1", codes.next().unwrap());
    let entered = browser.post("/signin/code", &ticked).await;
    let set = entered
        .headers
        .iter()
        .filter(|(key, _)| key == "set-cookie");
    assert!(set.clone().count() > 0 && !set.clone().any(|(_, value)| value.contains("trust")));
    assert!(
        !browser
            .get("/")
            .await
            .body
            .contains(", which skips the 2FA code")
    );
    let mut listed = Store::open(&harness.db_path).unwrap();
    let trusts = listed
        .auth()
        .trusts_of(AccountId(1), time::OffsetDateTime::now_utc());
    let form = format!("device=trust-{}", trusts.unwrap()[0].id);
    assert_eq!(browser.submit("/devices/end", &form).await.status, 404);
    switch(true).await;
    assert!(!asks_again(&mut browser, "old+horse+1").await);

    // The list ends it, for its own player alone.
    let page = browser.get("/").await.body;
    assert!(page.contains("Firefox on Linux, which skips the 2FA code"));
    assert!(page.contains(&form["device=".len()..]));
    let mut stranger = Browser::signed_in(endpoint, "Other", "old+horse+1").await;
    assert_eq!(stranger.submit("/devices/end", &form).await.status, 404);
    let ended = browser.submit("/devices/end", &form).await;
    assert_eq!(ended.header("location"), Some("/?done=untrusted"));
    assert!(asks_again(&mut browser, "old+horse+1").await);

    // So do a sign-out everywhere, a new password and turning 2FA off.
    for (path, fields, password) in [
        ("/signout-everywhere", "", "old+horse+1"),
        (
            "/password",
            "password=old+horse+1&new_password=new+horse+2&new_password2=new+horse+2",
            "new+horse+2",
        ),
    ] {
        let ticked = format!("{}&trust=1", codes.next().unwrap());
        browser.post("/signin/code", &ticked).await;
        let done = browser.submit(path, fields).await;
        assert_eq!(done.status, 303, "{path}: {}", done.body);
        assert!(asks_again(&mut browser, password).await, "{path}");
    }
    let ticked = format!("{}&trust=1", codes.next().unwrap());
    browser.post("/signin/code", &ticked).await;
    let off = browser
        .submit("/two-factor/off", "password=new+horse+2")
        .await;
    assert_eq!(off.header("location"), Some("/?done=two-factor-off"));
    let trusts = listed
        .auth()
        .trusts_of(AccountId(1), time::OffsetDateTime::now_utc());
    assert_eq!(trusts.unwrap(), []);
}

/// The account page as the launcher speaks to it.
struct LauncherPage {
    endpoint: std::net::SocketAddr,
    session: String,
}

impl LauncherPage {
    /// Opens the page of "Newbie" with its password, form-encoded.
    async fn open(endpoint: std::net::SocketAddr, password: &str) -> Self {
        let mut page = Self {
            endpoint,
            session: String::new(),
        };
        let form = format!("username=newbie&password={password}");
        let (status, opened) = page.ask("/open", &form).await;
        assert_eq!(status, 200, "{opened}");
        page.session = opened["session"].as_str().unwrap().to_owned();
        page
    }

    async fn ask(&self, path: &str, fields: &str) -> (u16, serde_json::Value) {
        let form = format!("session={}&{fields}", self.session);
        let answer = post(self.endpoint, &format!("/launcher/account{path}"), &form).await;
        let body = serde_json::from_str(&answer.body);
        (
            answer.status,
            body.unwrap_or_else(|_| panic!("{path}: {}", answer.body)),
        )
    }

    /// Asserts that `path` with `fields` is refused with `status`, `outcome` and the field `at`.
    async fn refused(&self, path: &str, fields: &str, status: u16, outcome: &str, at: &str) {
        let (got, body) = self.ask(path, fields).await;
        assert_eq!(
            (got, body["outcome"].as_str()),
            (status, Some(outcome)),
            "{path} {fields}: {body}"
        );
        assert_eq!(body["field"].as_str().unwrap_or_default(), at, "{body}");
        let why = body["why"].as_str().unwrap();
        assert!(why.ends_with('.'), "{why}");
    }

    async fn refused_signed_out(&self, path: &str, fields: &str) {
        self.refused(path, fields, 401, "signed_out", "").await;
    }

    async fn done(&self, path: &str, fields: &str, did: &str) -> serde_json::Value {
        let (status, body) = self.ask(path, fields).await;
        assert_eq!(
            (status, body["did"].as_str()),
            (200, Some(did)),
            "{path} {fields}: {body}"
        );
        body
    }
}

/// A kept sign-in of the launcher; `more` is a code when one is asked for.
async fn kept_sign_in(endpoint: std::net::SocketAddr, password: &str, more: &str) -> String {
    let form = format!("username=newbie&password={password}&keep=1{more}");
    let answer = post(endpoint, "/launcher/signin", &form).await;
    let body: serde_json::Value = serde_json::from_str(&answer.body).unwrap();
    body["token"].as_str().unwrap().to_owned()
}

async fn resumes(endpoint: std::net::SocketAddr, token: &str) -> bool {
    let form = format!("token={token}");
    post(endpoint, "/launcher/resume", &form).await.status == 200
}

/// Every way of the launcher's account page, but the first, that needs its sign-in.
const LAUNCHER_PAGE: [&str; 19] = [
    "",
    "/name",
    "/name/free",
    "/password",
    "/email",
    "/email/code",
    "/data",
    "/apps/withdraw",
    "/devices/end",
    "/privacy",
    "/signout-everywhere",
    "/delete",
    "/delete/code",
    "/keep",
    "/two-factor",
    "/two-factor/code",
    "/two-factor/recovery",
    "/two-factor/off",
    "/close",
];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launcher_page_opens_with_the_password_alone() {
    let harness = with_newbie().await;
    let endpoint = harness.auth_addr();
    let kept = kept_sign_in(endpoint, "old+horse+1", "").await;
    let nobody = |session: &str| LauncherPage {
        endpoint,
        session: session.to_owned(),
    };

    // Neither nothing, nor a made up key, nor the token of a kept sign-in is a sign-in here.
    let filled = format!("token={kept}&password=old+horse+1&name=Zq_Renamed&how=app");
    for session in ["", &"0".repeat(64), &kept] {
        for path in LAUNCHER_PAGE {
            let page = nobody(session);
            page.refused_signed_out(path, &filled).await;
        }
    }
    let token_alone = format!("username=newbie&token={kept}");
    nobody("")
        .refused("/open", &token_alone, 401, "wrong_password", "password")
        .await;
    let wrong = "username=newbie&password=wrong+horse";
    nobody("")
        .refused("/open", wrong, 401, "wrong_password", "password")
        .await;

    let page = LauncherPage::open(endpoint, "old+horse+1").await;
    let (status, shown) = page.ask("", "").await;
    let account = &shown["account"];
    assert_eq!((status, shown["outcome"].as_str()), (200, Some("done")));
    assert_eq!(
        (&account["name"], &account["login_name"]),
        (&"Newbie".into(), &"Newbie".into())
    );
    assert_eq!(
        (&account["number"], &account["approved"]),
        (&1.into(), &true.into())
    );
    assert!(account["member_since"].is_i64() && account["next_rename"].is_null());
    for list in [
        "restrictions",
        "clubs",
        "logins",
        "devices",
        "history",
        "apps",
        "pages",
    ] {
        assert!(account[list].is_array(), "{list}");
    }
    assert!(
        account["logins"][0]["ends"].is_i64(),
        "the kept sign-in's ticket"
    );
    page.refused("/nothing", "", 404, "unknown", "").await;
    assert_eq!(account["public_profile"], false);
    let shown = page.done("/privacy", "public_profile=1", "privacy").await;
    assert_eq!(shown["account"]["public_profile"], true);
    assert_eq!(shown["account"]["off_boards"], false);

    // Another site's page may not post here, and its own page's sign-in is not a launcher's.
    let elsewhere = [("Sec-Fetch-Site", "cross-site")];
    let form = format!("session={}", page.session);
    let refused = post_with(endpoint, "/launcher/account", &elsewhere, &form).await;
    assert_eq!(refused.status, 403);
    let mut browser = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    assert_eq!(browser.post("/launcher/account", "").await.status, 401);

    let (status, closed) = page.ask("/close", "").await;
    assert_eq!((status, closed["did"].as_str()), (200, Some("closed")));
    page.refused_signed_out("", "").await;
    assert!(resumes(endpoint, &kept).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launcher_page_stops_guesses_and_the_denied() {
    let harness = with_newbie().await;
    let endpoint = harness.auth_addr();
    let page = LauncherPage::open(endpoint, "old+horse+1").await;
    let wrong = "password=wrong+horse&how=app&email=a%40example.org&name=Newbie\
                 &new_password=new+horse+2&new_password2=new+horse+2";
    switch_two_factor(&harness, true).await;
    for path in [
        "/password",
        "/delete",
        "/two-factor",
        "/two-factor/recovery",
        "/two-factor/off",
    ] {
        page.refused(path, wrong, 401, "wrong_password", "password")
            .await;
    }
    let right = "password=old+horse+1";
    page.refused("/two-factor/off", right, 429, "too_many", "")
        .await;
    let open = "username=newbie&password=old+horse+1";
    page.refused("/open", open, 429, "too_many", "").await;

    let newbie = libretrv_admin::AccountParams {
        account: libretrv_admin::AccountRef::Id(libretrv_admin::AccountId(1)),
    };
    let deny = libretrv_admin::Request::AccountDeny(newbie);
    harness.admin().await.call(&deny).await.unwrap();
    page.refused_signed_out("", "").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launcher_page_does_not_open_for_the_denied() {
    let harness = with_page(|store| {
        let account = whole_account(store, "Newbie", None);
        let admin = Actor::Admin { uid: 1000, pid: 1 };
        store.accounts().deny(admin, account).unwrap();
    })
    .await;
    let page = LauncherPage {
        endpoint: harness.auth_addr(),
        session: String::new(),
    };
    let open = "username=newbie&password=old+horse+1";
    page.refused("/open", open, 403, "turned_off", "").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launcher_page_changes_the_name() {
    let harness = with_newbie().await;
    harness.allow_and_skip(900_000_000_000_301, "Veteran").await;
    let page = LauncherPage::open(harness.auth_addr(), "old+horse+1").await;
    let free = async |name: &str| {
        let (status, body) = page.ask("/name/free", &format!("name={name}")).await;
        assert_eq!(status, 200, "{body}");
        let others = body["others"].as_array().unwrap().len();
        (body["free"].as_bool().unwrap(), others)
    };
    assert_eq!(free("Zq_Renamed").await, (true, 0));
    assert_eq!(free("veteran").await, (false, 3));
    assert_eq!(free("Zq").await, (false, 0));
    assert_eq!(free("Newbie").await, (false, 0));
    assert_eq!(free("newbie").await, (true, 0));
    for name in ["Zq", "veteran", "Newbie"] {
        let form = format!("name={name}");
        page.refused("/name", &form, 400, "refused", "name").await;
    }
    let renamed = page.done("/name", "name=Zq_Renamed", "name").await;
    assert_eq!(renamed["account"]["name"], "Zq_Renamed");
    assert!(renamed["account"]["next_rename"].is_i64());
    let again = "name=Zq_Again";
    page.refused("/name", again, 400, "refused", "name").await;
    for _ in 0..40 {
        page.ask("/name/free", "name=Zq").await;
    }
    page.refused("/name/free", "name=Zq", 429, "too_many", "")
        .await;
}

/// What ends every sign-in gives the launcher that asked another kept one, when it had one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launcher_page_replaces_its_kept_sign_in() {
    let harness = with_newbie().await;
    let endpoint = harness.auth_addr();
    let mut page = LauncherPage::open(endpoint, "old+horse+1").await;
    let browser = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let kept = kept_sign_in(endpoint, "old+horse+1", "").await;
    let other = kept_sign_in(endpoint, "old+horse+1", "").await;

    let new = "password=old+horse+1&new_password=new+horse+2&new_password2=";
    let differs = format!("{new}new+horse+3");
    page.refused("/password", &differs, 400, "refused", "new_password2")
        .await;
    let short = "password=old+horse+1&new_password=short&new_password2=short";
    page.refused("/password", short, 400, "refused", "new_password")
        .await;
    let form = format!("{new}new+horse+2&token={kept}");
    let changed = page.done("/password", &form, "password").await;
    page.refused_signed_out("", "").await;
    page.session = changed["session"].as_str().unwrap().to_owned();
    assert_eq!(page.ask("", "").await.0, 200);
    let renewed = changed["token"].as_str().unwrap();
    assert!(!resumes(endpoint, &kept).await && !resumes(endpoint, &other).await);
    assert!(resumes(endpoint, renewed).await && !browser.is_signed_in().await);

    // One that shows no kept sign-in gets none.
    for token in ["", &format!("token={kept}")] {
        let out = page.done("/signout-everywhere", token, "everywhere").await;
        assert!(out["token"].is_null(), "{out}");
        assert_eq!(out["account"]["logins"].as_array().unwrap().len(), 0);
    }
    assert!(!resumes(endpoint, renewed).await);
    let kept = kept_sign_in(endpoint, "new+horse+2", "").await;
    let form = format!("token={kept}");
    let out = page.done("/signout-everywhere", &form, "everywhere").await;
    assert!(resumes(endpoint, out["token"].as_str().unwrap()).await);
    assert!(!resumes(endpoint, &kept).await);
    assert_eq!(page.ask("", "").await.0, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launcher_page_proves_an_address() {
    let (harness, mut mail) = with_newbie_and_mail().await;
    let page = LauncherPage::open(harness.auth_addr(), "old+horse+1").await;
    let wrong = "email=one%40example.org&password=wrong+horse";
    page.refused("/email", wrong, 401, "wrong_password", "password")
        .await;
    let bad = "email=one&password=old+horse+1";
    page.refused("/email", bad, 400, "refused", "email").await;
    assert!(mail.is_quiet());
    let form = "email=one%40example.org&password=old+horse+1";
    let sent = page.done("/email", form, "email-sent").await;
    assert_eq!(sent["account"]["proving"], "one@example.org");
    assert!(sent["account"]["email"].is_null());
    let code = mail.next().await.code().unwrap().to_owned();
    page.refused("/email/code", "code=12", 400, "wrong_code", "code")
        .await;
    let other = LauncherPage::open(harness.auth_addr(), "old+horse+1").await;
    let form = format!("code={code}");
    other
        .refused("/email/code", &form, 400, "refused", "")
        .await;
    let done = page.done("/email/code", &form, "email").await;
    assert_eq!(done["account"]["email"], "one@example.org");
    assert!(done["account"]["proving"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launcher_page_sets_up_an_app() {
    let harness = with_newbie().await;
    let endpoint = harness.auth_addr();
    let page = LauncherPage::open(endpoint, "old+horse+1").await;
    let start = "how=app&password=old+horse+1";
    page.refused("/two-factor", start, 403, "refused", "").await;
    switch_two_factor(&harness, true).await;
    let other = LauncherPage::open(endpoint, "old+horse+1").await;
    let kept = kept_sign_in(endpoint, "old+horse+1", "").await;

    let begun = page.done("/two-factor", start, "two-factor-begun").await;
    let setting_up = &begun["setting_up"];
    let key = setting_up["key"].as_str().unwrap();
    let address = setting_up["address"].as_str().unwrap();
    assert!(address.starts_with("otpauth://totp/"), "{address}");
    assert!(address.contains(&key.replace(' ', "")));
    let (_, shown) = page.ask("", "").await;
    assert!(!shown.to_string().contains(key), "shown once");
    page.refused("/two-factor/code", "code=12", 400, "wrong_code", "code")
        .await;
    let shows = format!("class=\"key\">{key}<");
    let right = format!("code={}&token={kept}", app_code(&shows, 0));
    let on = page.done("/two-factor/code", &right, "two-factor-on").await;
    let codes: Vec<&str> = on["codes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c.as_str())
        .collect();
    assert_eq!(codes.len(), 8);
    assert_eq!(on["account"]["two_factor"]["from"], "app");
    assert!(!resumes(endpoint, &kept).await);
    assert!(resumes(endpoint, on["token"].as_str().unwrap()).await);
    other.refused_signed_out("", "").await;

    // From now on the page opens with a code too.
    let open = "username=newbie&password=old+horse+1";
    let (status, asks) = page.ask("/open", open).await;
    assert_eq!(
        (status, asks["outcome"].as_str()),
        (403, Some("code_needed"))
    );
    assert_eq!(asks["from"], "app");
    assert!(asks["session"].is_null() && asks["account"].is_null());
    let wrong = format!("{open}&code=2222222222");
    page.refused("/open", &wrong, 401, "wrong_code", "code")
        .await;
    let right = format!("{open}&code={}", codes[0]);
    let (status, opened) = page.ask("/open", &right).await;
    assert_eq!(
        (status, &opened["account"]["two_factor"]["recovery"]),
        (200, &7.into())
    );

    // So does deleting, whose week the player can call off.
    let form = "password=old+horse+1&name=Newbie";
    page.refused("/delete", form, 401, "wrong_code", "code")
        .await;
    let other_name = "password=old+horse+1&name=Other";
    page.refused("/delete", other_name, 400, "refused", "name")
        .await;
    let right = format!("{form}&code={}", codes[1]);
    let asked = page.done("/delete", &right, "delete-asked").await;
    assert!(asked["account"]["deleted_at"].is_i64());
    let kept = page.done("/keep", "", "kept").await;
    assert!(kept["account"]["deleted_at"].is_null());

    let password = "password=old+horse+1";
    let wrong = "password=wrong+horse";
    for path in ["/two-factor/recovery", "/two-factor/off"] {
        page.refused(path, wrong, 401, "wrong_password", "password")
            .await;
    }
    let newer = page
        .done("/two-factor/recovery", password, "recovery")
        .await;
    assert_eq!(newer["account"]["two_factor"]["recovery"], 8);
    let old = format!("{open}&code={}", codes[2]);
    page.refused("/open", &old, 401, "wrong_code", "code").await;
    let off = page
        .done("/two-factor/off", password, "two-factor-off")
        .await;
    assert!(off["account"]["two_factor"].is_null());

    page.done("/two-factor", start, "two-factor-begun").await;
    for _ in 0..10 {
        page.ask("/two-factor/code", "code=000").await;
    }
    page.refused("/two-factor/code", "code=000", 400, "too_many", "code")
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launcher_page_takes_mailed_codes() {
    let (harness, mut mail) = with_newbie_and_mail().await;
    let endpoint = harness.auth_addr();
    switch_two_factor(&harness, true).await;
    let page = LauncherPage::open(endpoint, "old+horse+1").await;
    let start = "how=email&password=old+horse+1";
    page.refused("/two-factor", start, 400, "refused", "").await;
    let mut store = Store::open(&harness.db_path).unwrap();
    store
        .auth()
        .set_email(Actor::server(), AccountId(1), "newbie@example.org")
        .unwrap();
    page.done("/delete/code", "", "nothing").await;
    let begun = page.done("/two-factor", start, "two-factor-begun").await;
    assert_eq!(begun["setting_up"]["to"], "newbie@example.org");
    let code = mail.next().await.code().unwrap().to_owned();
    let form = format!("code={code}");
    let on = page.done("/two-factor/code", &form, "two-factor-on").await;
    assert_eq!(on["account"]["two_factor"]["from"], "email");
    assert!(on["token"].is_null());
    // The minute between two mails is not over.
    while !mail.next().await.words().contains("2FA is on") {}
    page.refused("/delete/code", "", 429, "too_many", "").await;
    let open = "username=newbie&password=old+horse+1";
    let (status, asks) = page.ask("/open", open).await;
    assert_eq!((status, asks["from"].as_str()), (403, Some("email")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launcher_page_downloads_the_data() {
    let harness = with_newbie().await;
    let endpoint = harness.auth_addr();
    let page = LauncherPage::open(endpoint, "old+horse+1").await;
    let form = format!("session={}", page.session);
    let file = post(endpoint, "/launcher/account/data", &form).await;
    assert_eq!(
        (file.status, file.header("content-disposition")),
        (200, Some("attachment; filename=\"libretrv-Newbie.json\""))
    );
    let data: serde_json::Value = serde_json::from_str(&file.body).unwrap();
    assert_eq!(data["account"]["display_name"], "Newbie");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_launcher_hears_of_banned_mods() {
    use libretrv_admin::Request;
    use libretrv_admin::results::BannedMods;
    use serde_json::{Value, json};

    let harness = with_newbie().await;
    let ask = async |method: &str, params: Value| {
        let request = Request::from_method_params(method, Some(params)).unwrap();
        let answer: Result<BannedMods, _> = harness.admin().await.call_as(&request).await;
        answer.map(|banned| banned.mods)
    };
    let hash = "AB".repeat(32);
    let one = json!({"name": " Walls ", "why": "", "sha256": hash, "path": "ui\\a.swf"});
    let list = ask("mods.ban", one.clone()).await.unwrap();
    assert_eq!((list[0].number, list[0].name.as_str()), (1, "Walls"));
    assert_eq!(
        (list[0].sha256.as_deref(), list[0].path.as_deref()),
        (Some(&*hash.to_lowercase()), Some("ui/a.swf"))
    );
    assert_eq!(list[0].why, None);
    for wrong in [
        one,
        json!({"name": "x"}),
        json!({"name": "", "path": "a"}),
        json!({"name": "x", "sha256": "ab"}),
        json!({"name": "x", "mod": "no-owner"}),
        json!({"name": "x", "mod": "a/b/c"}),
    ] {
        assert!(ask("mods.ban", wrong.clone()).await.is_err(), "{wrong}");
    }
    let list = ask("mods.ban", json!({"name": "Hat", "mod": "amy/hat"})).await;
    assert_eq!(list.unwrap().len(), 2);
    assert!(ask("mods.allow", json!({"number": 9})).await.is_err());
    let list = ask("mods.allow", json!({"number": 1})).await.unwrap();
    assert_eq!((list.len(), list[0].number), (1, 2));

    let kept = Store::open(&harness.db_path).unwrap();
    let mut kept = kept;
    let setting = libretrv_store::SiteSetting::BannedMods;
    let json = kept.moderation().site_setting(setting).unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&json).unwrap(),
        json!([{"number": 2, "name": "Hat", "mod": "amy/hat"}])
    );
    assert!(
        ask("mods.allow", json!({"number": 2}))
            .await
            .unwrap()
            .is_empty()
    );
}

/// A report from the launcher is kept without a name, answered by an admin, and seen by its key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_launcher_reports_a_bug() {
    use libretrv_admin::results::BugReport;
    use libretrv_admin::{BugParams, BugSetParams, BugStateName, BugsListParams, Request};
    use serde_json::{Value, json};

    let harness = with_newbie().await;
    let endpoint = harness.auth_addr();
    let send = async |report: Value| post(endpoint, "/launcher/bugs", &report.to_string()).await;
    let stands = async |keys: &[&str]| -> Value {
        let asked = json!({ "keys": keys }).to_string();
        let answer = post(endpoint, "/launcher/bugs/state", &asked).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        serde_json::from_str::<Value>(&answer.body).unwrap()["reports"].clone()
    };
    for (bad, status) in [
        (json!({}), 400),
        (json!({"said": " \n"}), 400),
        (json!({"said": "a\u{1b}[2J"}), 400),
        (json!({"said": "a", "details": "\u{0}"}), 400),
        (json!({"said": "a".repeat(2001)}), 413),
        (
            json!({"said": "a", "details": "a".repeat(32 * 1024 + 1)}),
            413,
        ),
    ] {
        assert_eq!(send(bad.clone()).await.status, status, "{bad:.60}");
    }
    let elsewhere = [("Sec-Fetch-Site", "cross-site")];
    let refused = post_with(endpoint, "/launcher/bugs", &elsewhere, r#"{"said":"a"}"#).await;
    assert_eq!(refused.status, 403);

    let said = format!("It stops.\n{}", "é".repeat(300));
    let sent = send(json!({"said": said, "details": "Launcher 1\nline"})).await;
    assert_eq!(sent.status, 200, "{}", sent.body);
    let key = serde_json::from_str::<Value>(&sent.body).unwrap()["key"].clone();
    let key = key.as_str().unwrap();
    assert_eq!(key.len(), 64);
    assert_eq!(
        stands(&[key, "another"]).await,
        json!([{"state": "open"}, {"state": "gone"}])
    );

    let mut admin = harness.admin().await;
    let list = Request::BugsList(BugsListParams::default());
    let open: Vec<BugReport> = admin.call_as(&list).await.unwrap();
    assert_eq!((open.len(), &open[0].details), (1, &None));
    assert_eq!(open[0].said.chars().count(), 203, "its first words");
    let id = open[0].id;
    let show = Request::BugsShow(BugParams { id });
    let whole: BugReport = admin.call_as(&show).await.unwrap();
    assert_eq!(whole.said, said);
    assert_eq!(whole.details.as_deref(), Some("Launcher 1\nline"));
    let set = Request::BugsSet(BugSetParams {
        id,
        state: BugStateName::Fixed,
        answer: Some("Update the launcher.".to_owned()),
    });
    let _: BugReport = admin.call_as(&set).await.unwrap();
    assert_eq!(
        stands(&[key]).await,
        json!([{"state": "fixed", "answer": "Update the launcher."}])
    );
    assert!(
        admin
            .call_as::<Vec<BugReport>>(&list)
            .await
            .unwrap()
            .is_empty()
    );
    let _: Vec<BugReport> = admin
        .call_as(&Request::BugsDelete(BugParams { id }))
        .await
        .unwrap();
    assert_eq!(stands(&[key]).await, json!([{"state": "gone"}]));
    assert!(admin.call(&show).await.is_err());

    for _ in 0..4 {
        assert_eq!(send(json!({"said": "again"})).await.status, 200);
    }
    assert_eq!(send(json!({"said": "again"})).await.status, 429);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pages_wear_a_theme() {
    use libretrv_admin::Request;
    use libretrv_admin::results::ServerState;
    use serde_json::{Value, json};

    let harness = with_newbie().await;
    let endpoint = harness.auth_addr();
    let set = async |params: Value| {
        let request = Request::from_method_params("site.theme", Some(params)).unwrap();
        let state: ServerState = harness.admin().await.call_as(&request).await.unwrap();
        state.theme
    };
    let page = get(endpoint, "/").await.body;
    assert!(page.contains("action=\"/look\"") && page.contains("/icon-32.png"));
    assert!(!page.contains("<!--"));
    assert_eq!(
        set(json!({"theme": "lunar"})).await.as_deref(),
        Some("lunar")
    );
    let lunar = "--board:#5a1a1c";
    assert!(get(endpoint, "/signin").await.body.contains(lunar));

    let same = [("Sec-Fetch-Site", "same-origin")];
    let picked = post_with(endpoint, "/look", &same, "theme=winter&back=%2Fsignin").await;
    assert_eq!(picked.header("location"), Some("/signin"));
    let cookie = picked
        .header("set-cookie")
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let own = get_with(endpoint, "/", &[("Cookie", cookie)]).await.body;
    assert!(own.contains("--land-1:#b4cfe0") && !own.contains(lunar));
    let away = post_with(
        endpoint,
        "/look",
        &same,
        "theme=x&back=https%3A%2F%2Fexample.org",
    )
    .await;
    assert_eq!(away.header("location"), Some("/"));
    assert!(away.header("set-cookie").unwrap().contains("Max-Age=0"));

    assert_eq!(set(json!({})).await, None);
    let wrong = Some(json!({"theme": "x"}));
    assert!(Request::from_method_params("site.theme", wrong).is_err());

    let browser = [("Accept", "text/html,*/*")];
    let lost = get_with(endpoint, "/nowhere", &browser).await;
    assert_eq!(lost.status, 404);
    assert!(lost.body.contains("Page not found"));
    assert_eq!(get(endpoint, "/nowhere").await.body, "not found");
    let icon = get(endpoint, "/icon-512.png").await;
    assert_eq!(
        (icon.status, icon.header("content-type")),
        (200, Some("image/png"))
    );
}

const PASSWORD: &str = "login=newbie&password=old+horse+1";

/// A browser signed in as "Newbie" from the address `from`.
async fn signed_in_from(endpoint: std::net::SocketAddr, from: &'static str) -> Browser {
    let mut browser = Browser::new(endpoint);
    browser.from = from;
    let answer = browser.post("/signin", PASSWORD).await;
    assert_eq!(answer.status, 303, "{}", answer.body);
    browser
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_device_is_mailed_about_once() {
    let (harness, mut mail, mut store) = with_way_back(|_| {}).await;
    let endpoint = harness.auth_addr();
    let mut home = signed_in_from(endpoint, "192.0.2.1").await;
    let quiet = std::time::Duration::from_millis(300);
    tokio::time::sleep(quiet).await;
    assert!(mail.is_quiet(), "the first is no news");

    let _away = signed_in_from(endpoint, "192.0.2.2").await;
    let arrived = mail.next().await;
    let words = arrived.words();
    assert_eq!(arrived.to, "newbie@example.org");
    for says in ["new device", "Firefox on Linux", "When: "] {
        assert!(words.contains(says), "{says}: {words}");
    }
    assert!(!words.contains("192.0.2.2"));
    assert!(arrived.key_at("https://trv.example.org/not-me#").is_some());

    // The same address again, or the same browser from another one, is no news.
    signed_in_from(endpoint, "192.0.2.2").await;
    home.submit("/signout", "").await;
    home.from = "192.0.2.3";
    assert_eq!(home.post("/signin", PASSWORD).await.status, 303);
    // The launcher from a known address, twice in a row; then from another one.
    let known = [("X-Forwarded-For", "192.0.2.3")];
    let other = [("X-Forwarded-For", "192.0.2.4")];
    let form = "username=newbie&password=old+horse+1";
    for path in ["/launcher/signin", "/launcher/account/open", "/auth/v1_2"] {
        let answer = post_with(endpoint, path, &known, form).await;
        assert_eq!(answer.status, 200, "{path}: {}", answer.body);
    }
    tokio::time::sleep(quiet).await;
    assert!(mail.is_quiet());
    for path in ["/launcher/signin", "/launcher/account/open", "/auth/v1_2"] {
        post_with(endpoint, path, &other, form).await;
    }
    let arrived = mail.next().await;
    assert!(arrived.words().contains("the New Dawn Launcher"));
    tokio::time::sleep(quiet).await;
    assert!(mail.is_quiet(), "one mail of the three");

    let new = store.events().of(AccountId(1), 99).unwrap();
    let new = new
        .iter()
        .filter(|event| event.kind == EventKind::NewDevice);
    assert_eq!(new.count(), 2);
    let page = home.get("/").await.body;
    assert!(page.contains("A new device signed in: the New Dawn Launcher."));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_kept_addresses_a_browser_is_known_by_its_cookie_alone() {
    let (harness, mut mail, _store) = with_way_back_and(|_| {}, Some(0)).await;
    let endpoint = harness.auth_addr();
    let mut home = signed_in_from(endpoint, "192.0.2.1").await;
    home.submit("/signout", "").await;
    home.from = "192.0.2.2";
    assert_eq!(home.post("/signin", PASSWORD).await.status, 303);
    let elsewhere = [("X-Forwarded-For", "192.0.2.3")];
    let form = "username=newbie&password=old+horse+1";
    let answer = post_with(endpoint, "/launcher/signin", &elsewhere, form).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(mail.is_quiet());
    let _same_line = signed_in_from(endpoint, "192.0.2.1").await;
    let arrived = mail.next().await;
    assert!(arrived.words().contains("Firefox on Linux"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn this_was_not_me_signs_everyone_out() {
    let (harness, mut mail, _store) = with_way_back(|_| {}).await;
    let endpoint = harness.auth_addr();
    let mine = signed_in_from(endpoint, "192.0.2.1").await;
    let kept = kept_sign_in(endpoint, "old+horse+1", "").await;
    let mut key = None;
    while key.is_none() {
        key = mail.next().await.key_at("/not-me#");
    }
    let key = key.unwrap();
    let player = play(&harness).await;
    harness.wait_for_sessions(1).await;
    let mut thief = signed_in_from(endpoint, "192.0.2.9").await;

    // Opening the link does nothing, and the thief cannot end it.
    let page = get(endpoint, "/not-me").await;
    assert_eq!(page.header("referrer-policy"), Some("no-referrer"));
    assert!(page.body.contains("src=\"/not-me.js\"") && page.body.contains("action=\"/not-me\""));
    let script = get(endpoint, "/not-me.js").await.body;
    assert!(
        !script.contains("ubmit"),
        "a scanner that runs it sends nothing"
    );
    thief.submit("/signout-everywhere", "").await;
    assert!(thief.is_signed_in().await && !mine.is_signed_in().await);
    let wrong = post(endpoint, "/not-me", &format!("token={}", "0".repeat(64))).await;
    assert_eq!(wrong.status, 400);
    assert!(thief.is_signed_in().await);

    let done = post(endpoint, "/not-me", &format!("token={key}")).await;
    assert_eq!(done.status, 200, "{}", done.body);
    assert!(done.body.contains("Everyone is signed out"));
    assert!(!thief.is_signed_in().await && !resumes(endpoint, &kept).await);
    harness.wait_for_sessions(0).await;
    drop(player);
    assert_eq!(thief.post("/signin", PASSWORD).await.status, 401);
    let again = post(endpoint, "/not-me", &format!("token={key}")).await;
    assert_eq!(again.status, 400, "once");

    let (_, rest) = (done.body).split_once("name=\"token\" value=\"").unwrap();
    let form = format!("token={}&{NEW_PASSWORD}", &rest[..64]);
    let set = post(endpoint, "/reset/password", &form).await;
    assert_eq!(set.header("location"), Some("/?done=reset"));
    let back = Browser::signed_in(endpoint, "Newbie", "new+horse+2").await;
    let page = back.get("/").await.body;
    assert!(page.contains("You said that a sign-in was not yours"));

    // Its device is strange again, though it was signed in before.
    let form = "login=newbie&password=new+horse+2";
    assert_eq!(thief.post("/signin", form).await.status, 303);
    assert_eq!(store_events(&harness)[0].kind, EventKind::NewDevice);
}

/// The ids of the devices of `account` (the launcher's JSON) of the kind `kind`, but its own.
fn device_ids(account: &serde_json::Value, kind: &str) -> Vec<String> {
    let devices = account["devices"].as_array().unwrap().iter();
    let others = devices.filter(|device| device["kind"] == kind && device["here"] == false);
    others
        .map(|device| device["device"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_device_signs_out_by_itself() {
    let harness = with_page(|store| {
        whole_account(store, "Newbie", None);
        whole_account(store, "Other", None);
    })
    .await;
    let endpoint = harness.auth_addr();
    let mut mine = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let there = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let mut other = Browser::signed_in(endpoint, "Other", "old+horse+1").await;
    let kept = kept_sign_in(endpoint, "old+horse+1", "").await;
    let player = play(&harness).await;
    harness.wait_for_sessions(1).await;
    let page = LauncherPage::open(endpoint, "old+horse+1").await;
    let account = page.ask("", "").await.1["account"].clone();
    let games = device_ids(&account, "game");
    let (browsers, launchers) = (
        device_ids(&account, "browser"),
        device_ids(&account, "launcher"),
    );
    assert_eq!((browsers.len(), launchers.len(), games.len()), (2, 1, 2));

    // Another player's page ends none of them.
    for id in browsers.iter().chain(&launchers).chain(&games) {
        let refused = other.submit("/devices/end", &format!("device={id}")).await;
        assert_eq!(refused.status, 404, "{id}");
    }
    let shown = mine.get("/").await.body;
    assert!(shown.contains("id=\"devices\"") && shown.contains("Firefox on Linux"));
    let own = account["devices"].as_array().unwrap();
    assert_eq!(
        own.iter().filter(|device| device["here"] == true).count(),
        1
    );

    // Each browser is the one that its own page does not offer to sign out.
    let theirs = browsers.iter().find(|id| shown.contains(id.as_str()));
    let ended = mine
        .submit("/devices/end", &format!("device={}", theirs.unwrap()))
        .await;
    assert_eq!(ended.header("location"), Some("/?done=device"));
    assert!(mine.is_signed_in().await && !there.is_signed_in().await);

    assert!(resumes(endpoint, &kept).await);
    let form = format!("device={}", launchers[0]);
    page.done("/devices/end", &form, "device").await;
    assert!(!resumes(endpoint, &kept).await);
    page.refused("/devices/end", &form, 404, "unknown", "")
        .await;

    for game in &games {
        let form = format!("device={game}");
        page.done("/devices/end", &form, "device").await;
    }
    harness.wait_for_sessions(0).await;
    drop(player);
    let account = page.ask("", "").await.1["account"].clone();
    let said: Vec<&str> = (account["history"].as_array().unwrap().iter())
        .map(|event| event["says"].as_str().unwrap())
        .collect();
    let expected = [
        "A game was signed out.",
        "A game was signed out.",
        "A launcher was signed out.",
        "A browser was signed out.",
        "Your account was made.",
    ];
    assert_eq!(said, expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_banned_player_reads_why_and_appeals_once() {
    use libretrv_admin::appeals::{AppealAnswerParams, AppealInfo, AppealsListParams};
    use libretrv_admin::{AccountId, AccountRef, BanParams, Request};

    let harness = with_page(|store| {
        whole_account(store, "Newbie", None);
        whole_account(store, "Other", None);
    })
    .await;
    let endpoint = harness.auth_addr();
    let mut admin = harness.admin().await;
    let mut other = Browser::signed_in(endpoint, "Other", "old+horse+1").await;
    let mut page = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    assert!(!page.get("/").await.body.contains("id=\"bans\""));
    let ban = Request::AccountBan(BanParams {
        account: AccountRef::Id(AccountId(1)),
        reason: "zq internal".to_owned(),
        minutes: Some(60),
        told: Some("Zq <b>told</b>".to_owned()),
    });
    let ban = admin.call(&ban).await.unwrap()["sanction"]["id"]
        .as_u64()
        .unwrap();
    let shown = page.get("/").await.body;
    assert!(shown.contains("Zq &lt;b&gt;told&lt;/b&gt;") && shown.contains("action=\"/appeal\""));
    assert!(!shown.contains("zq internal"));

    let form = format!("ban={ban}&text=One%0D%0A%3Ci%3Etwo");
    assert_eq!(other.submit("/appeal", &form).await.status, 409);
    let blank = page.submit("/appeal", &format!("ban={ban}&text=+")).await;
    assert_eq!(blank.status, 400);
    assert!(blank.body.contains("id=\"appeal-text-error\""));
    let sent = page.submit("/appeal", &form).await;
    assert_eq!(sent.header("location"), Some("/?done=appeal"));
    let again = page.submit("/appeal", &form).await;
    assert_eq!(again.status, 409);
    assert!(again.body.contains("&lt;i&gt;two") && !again.body.contains("action=\"/appeal\""));

    let list = Request::AppealsList(AppealsListParams::default());
    let open: Vec<AppealInfo> = admin.call_as(&list).await.unwrap();
    assert_eq!((open.len(), open[0].text.as_str()), (1, "One\n<i>two"));
    let answer = Request::AppealsAnswer(AppealAnswerParams {
        id: open[0].id,
        text: "Zq reply".to_owned(),
        lift: true,
    });
    admin.call(&answer).await.unwrap();
    assert!(admin.call(&answer).await.is_err());
    let shown = page.get("/").await.body;
    assert!(shown.contains("Zq reply") && shown.contains("The ban was lifted."));
    assert!(!shown.contains("uid ") && !shown.contains("Reason and appeal"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_player_asks_for_an_app_and_makes_its_secret() {
    use libretrv_admin::app_requests::{ApiRequestAnswerParams, ApiRequestsParams, AppRequestInfo};
    use libretrv_admin::{ApiSetParams, Request};

    let harness = with_page(|store| {
        whole_account(store, "Newbie", None);
        whole_account(store, "Other", None);
    })
    .await;
    let endpoint = harness.auth_addr();
    let mut admin = harness.admin().await;
    let on = Request::ApiSet(ApiSetParams {
        on: true,
        parts: Vec::new(),
    });
    admin.call(&on).await.unwrap();
    let mut page = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let mut other = Browser::signed_in(endpoint, "Other", "old+horse+1").await;
    assert!(page.get("/developer").await.body.contains("id=\"ask\""));

    let form =
        "name=Zq+%3Cb%3E&about=Shows+zq.&homepage=&redirects=https%3A%2F%2Fapp.example.org%2Fback";
    let none = page.submit("/developer", form).await;
    assert_eq!(none.status, 400);
    assert!(none.body.contains("id=\"app-scopes-error\"") && none.body.contains("Zq &lt;b&gt;"));
    let form = format!("{form}&see_profile=1");
    let sent = page.submit("/developer", &form).await;
    assert_eq!(sent.header("location"), Some("/developer"));
    assert_eq!(page.submit("/developer", &form).await.status, 409);

    let list = Request::ApiRequests(ApiRequestsParams::default());
    let open: Vec<AppRequestInfo> = admin.call_as(&list).await.unwrap();
    assert_eq!((open.len(), open[0].scopes.len()), (1, 1));
    let approve = Request::ApiRequestAnswer(ApiRequestAnswerParams {
        id: open[0].id,
        approve: true,
        text: Some("Welcome.".to_owned()),
    });
    let made: AppRequestInfo = admin.call_as(&approve).await.unwrap();
    let app = made.app.unwrap();
    let shown = page.get("/developer").await.body;
    assert!(shown.contains("Welcome.") && !shown.contains("trvs_") && !shown.contains("uid "));

    let stolen = other
        .submit("/developer/secret", &format!("app={app}"))
        .await;
    assert_eq!(stolen.status, 404);
    let secret = page
        .submit("/developer/secret", &format!("app={app}"))
        .await;
    assert_eq!(secret.status, 200);
    assert!(secret.body.contains("trvs_"));
    assert!(!page.get("/developer").await.body.contains("trvs_"));

    let mut store = Store::open(&harness.db_path).unwrap();
    let asked = store
        .events()
        .after(0, &[EventKind::AppRequest], 9)
        .unwrap();
    assert_eq!(asked.events.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_server_records_that_it_is_up() {
    let harness = with_newbie().await;
    let mut store = Store::open(&harness.db_path).unwrap();
    let kinds = [EventKind::ServerUp, EventKind::ServerDown];
    let page = store.events().after(0, &kinds, 9).unwrap();
    assert_eq!(page.events.len(), 1);
    assert_eq!(page.events[0].kind, EventKind::ServerUp);
    assert_eq!(page.events[0].details["after_crash"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_password_without_its_second_step_is_no_sign_in_to_tell_of() {
    let (harness, _mail, _store) = with_way_back(|_| {}).await;
    let endpoint = harness.auth_addr();
    switch_two_factor(&harness, true).await;
    let mut home = signed_in_from(endpoint, "192.0.2.1").await;
    let start = "how=app&password=old+horse+1";
    assert_eq!(home.submit("/two-factor", start).await.status, 303);
    let page = home.get("/").await.body;
    let code = format!("code={}", app_code(&page, 0));
    let codes = recovery_codes(&home.submit("/two-factor/code", &code).await.body);
    let new_devices = || {
        let events = store_events(&harness);
        let new = events
            .iter()
            .filter(|event| event.kind == EventKind::NewDevice);
        new.map(|event| event.details["device"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };

    let mut away = Browser::new(endpoint);
    away.from = "192.0.2.2";
    away.post("/signin", PASSWORD).await;
    let window = post(endpoint, "/auth/v1_2", &window("newbie", "old+horse+1")).await;
    assert_eq!(window.status, 200);
    assert!(new_devices().is_empty());
    let code = format!("code={}", codes[0]);
    let entered = away.post("/signin/code", &code).await;
    assert_eq!(entered.header("location"), Some("/"));
    assert_eq!(new_devices(), ["Firefox on Linux"]);

    let mut config = config_for(TestIdentity::issued(&window.body).unwrap());
    config.names = vec![codes[1].replace('-', ""), "spare".to_owned()];
    login_with(harness.as_addr(), config).await.close().await;
    assert_eq!(
        new_devices(),
        ["the game's login window", "Firefox on Linux"]
    );
}

fn store_events(harness: &Harness) -> Vec<libretrv_store::Event> {
    let mut store = Store::open(&harness.db_path).unwrap();
    store.events().of(AccountId(1), 99).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn this_was_not_me_undoes_the_thiefs_address_and_second_step() {
    let (harness, mut mail, mut store) = with_way_back(|_| {}).await;
    let endpoint = harness.auth_addr();
    switch_two_factor(&harness, true).await;
    signed_in_from(endpoint, "192.0.2.1").await;
    let mut thief = signed_in_from(endpoint, "192.0.2.9").await;
    let key = mail.next().await.key_at("/not-me#").unwrap();
    // The thief waits until the player has been there again.
    signed_in_from(endpoint, "192.0.2.1").await;

    let form = "email=thief%40example.org&password=old+horse+1";
    let asked = thief.submit("/email", form).await;
    assert_eq!(asked.header("location"), Some("/?done=email-sent"));
    let code = format!("code={}", mail.next().await.code().unwrap());
    let changed = thief.submit("/email/code", &code).await;
    assert_eq!(changed.header("location"), Some("/?done=email"));
    let start = "how=app&password=old+horse+1";
    assert_eq!(thief.submit("/two-factor", start).await.status, 303);
    let page = thief.get("/").await.body;
    let code = format!("code={}", app_code(&page, 0));
    assert_eq!(thief.submit("/two-factor/code", &code).await.status, 200);

    post(endpoint, "/forgot", "who=newbie").await;
    let thiefs_key = loop {
        let arrived = mail.next().await;
        if let Some(key) = arrived.key() {
            assert_eq!(arrived.to, "thief@example.org");
            break key;
        }
    };

    let done = post(endpoint, "/not-me", &format!("token={key}")).await;
    assert_eq!(done.status, 200, "{}", done.body);
    assert!(!done.body.contains("name=\"code\""), "no 2FA is asked");
    let form = format!("token={thiefs_key}&{NEW_PASSWORD}");
    let refused = post(endpoint, "/reset/password", &form).await;
    assert_eq!(refused.status, 400, "the thief's link ended");
    let address = store.auth().email(AccountId(1)).unwrap();
    assert_eq!(address.as_deref(), Some("newbie@example.org"));
    let (_, rest) = (done.body).split_once("name=\"token\" value=\"").unwrap();
    let form = format!("token={}&{NEW_PASSWORD}", &rest[..64]);
    let set = post(endpoint, "/reset/password", &form).await;
    assert_eq!(set.header("location"), Some("/?done=reset"));
    let back = Browser::signed_in(endpoint, "Newbie", "new+horse+2").await;
    let page = back.get("/").await.body;
    for says in [
        "Your email address from before that sign-in was put back.",
        "2FA was turned off.",
    ] {
        assert!(page.contains(says), "{says}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_leaves_what_the_player_changed_from_a_browser_of_before() {
    let (harness, mut mail, mut store) = with_way_back(|_| {}).await;
    let endpoint = harness.auth_addr();
    switch_two_factor(&harness, true).await;
    let mut home = signed_in_from(endpoint, "192.0.2.1").await;
    signed_in_from(endpoint, "192.0.2.9").await;
    let key = mail.next().await.key_at("/not-me#").unwrap();
    let start = "how=app&password=old+horse+1";
    assert_eq!(home.submit("/two-factor", start).await.status, 303);
    let page = home.get("/").await.body;
    let code = format!("code={}", app_code(&page, 0));
    assert_eq!(home.submit("/two-factor/code", &code).await.status, 200);
    let done = post(endpoint, "/not-me", &format!("token={key}")).await;
    assert_eq!(done.status, 200, "{}", done.body);
    assert!(done.body.contains("name=\"code\""), "its own 2FA is asked");
    let kept = store.auth().two_factor(AccountId(1)).unwrap();
    assert!(kept.is_some());
}

/// Each feature goes away alone when an admin switches it off, and comes back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn features_are_switched_alone() {
    use serde_json::{Value, json};

    let (harness, _mail) = with_newbie_and_mail().await;
    let endpoint = harness.auth_addr();
    let set = async |on: bool, features: &[&str]| -> Result<Value, String> {
        let request = json!({"method": "feature.set", "params": {"on": on, "features": features}});
        let request = serde_json::from_value(request).unwrap();
        let answer = harness.admin().await.call(&request).await;
        answer.map_err(|error| error.to_string())
    };
    let mut browser = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    for (feature, mark, path) in [
        ("name_change", "action=\"/name\"", "/name"),
        ("data_download", "action=\"/data\"", "/data"),
        ("account_deletion", "action=\"/delete\"", "/delete"),
        ("devices", "id=\"history\"", "/devices/end"),
        ("themes", "action=\"/look\"", "/look"),
    ] {
        assert!(browser.get("/").await.body.contains(mark), "{feature} on");
        let list = set(false, &[feature]).await.unwrap();
        let on = |list: &Value| {
            let all = list["features"].as_array().unwrap().iter();
            let mut all = all.filter(|one| one["name"] == feature);
            all.next().unwrap()["works"].clone()
        };
        assert_eq!(on(&list), false);
        let page = browser.get("/").await;
        assert_eq!(page.status, 200);
        assert!(!page.body.contains(mark), "{feature} off");
        assert!(page.body.contains("/signout-everywhere"));
        assert_eq!(browser.submit(path, "").await.status, 404, "{feature}");
        assert_eq!(on(&set(true, &[feature]).await.unwrap()), true);
        assert!(browser.get("/").await.body.contains(mark), "{feature} back");
    }
    set(false, &["bug_reports", "launcher_account"])
        .await
        .unwrap();
    for path in [
        "/launcher/bugs",
        "/launcher/bugs/state",
        "/launcher/account/open",
    ] {
        assert_eq!(post(endpoint, path, "").await.status, 404, "{path}");
    }
    let history = json!({"method": "server.history", "params": {"days": 1}});
    let history = serde_json::from_value(history).unwrap();
    assert!(harness.admin().await.call(&history).await.is_ok());
    set(false, &["charts", "app_requests"]).await.unwrap();
    let refused = harness.admin().await.call(&history).await;
    assert!(refused.unwrap_err().to_string().contains("Charts is off"));
    assert_eq!(browser.get("/developer").await.status, 404);
    // The news needs no HTTP API; the other pages do.
    assert_eq!(browser.get("/news").await.status, 200);
    assert_eq!(browser.get("/events").await.status, 404);
    set(false, &["news"]).await.unwrap();
    for path in ["/news", "/news.rss", "/api/v1/news"] {
        assert_eq!(browser.get(path).await.status, 404, "{path}");
    }
    let refused = set(true, &["discord_bot"]).await.unwrap_err();
    assert!(refused.contains("needs the HTTP API"), "{refused}");
}

const ORE: &str = "item/crafting/zq_ore";

/// A server on trv.example.org behind a proxy, whose game has [`ORE`].
async fn with_ore(prepare: impl FnOnce(&mut Store) + Send + 'static) -> (Harness, MailSink) {
    use libretrv_content::tables::{ItemCatalog, ItemDef};

    let ore = ItemDef {
        category: "Crafting".into(),
        stackable: true,
        ..ItemDef::new(ORE)
    };
    let content = std::sync::Arc::unwrap_or_clone(libretrvd::world::tables::placeholder());
    let content = content.with_items(ItemCatalog::from_items(vec![ore]));
    let mail = MailSink::start().await;
    let port = mail.port;
    let auth = libretrvd::AuthSettings::libre(&TICKET_KEY)
        .with_api("https://trv.example.org")
        .with_proxies("127.0.0.1/32".parse().unwrap())
        .with_web_signup();
    let harness = Harness::start_with(Options {
        auth: Some(auth),
        world_content: Some(std::sync::Arc::new(content)),
        prepare: Some(Box::new(move |store| {
            whole_account(store, "Newbie", None);
            MailSink::prove(port, store);
            prepare(store);
        })),
        ..Options::default()
    })
    .await;
    (harness, mail)
}

async fn admin(harness: &Harness, request: serde_json::Value) -> Result<serde_json::Value, String> {
    let request = serde_json::from_value(request).unwrap();
    let answer = harness.admin().await.call(&request).await;
    answer.map_err(|error| error.to_string())
}

async fn feature(harness: &Harness, name: &str, on: bool) {
    let set =
        serde_json::json!({"method": "feature.set", "params": {"on": on, "features": [name]}});
    admin(harness, set).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_code_is_redeemed_on_the_page() {
    use serde_json::json;

    let (harness, _mail) = with_ore(|store| {
        whole_account(store, "Banned", None);
    })
    .await;
    let endpoint = harness.auth_addr();
    let make = json!({"method": "redeem.create", "params": {
        "items": [{"item": ORE, "count": 3}], "uses": 5, "code": "WINTER2026"}});
    admin(&harness, make).await.unwrap();
    let claims = |account| {
        let mut store = Store::open(&harness.db_path).unwrap();
        store.claims().list(AccountId(account)).unwrap().len()
    };

    let mut browser = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let unsent = browser.post("/redeem", "code=WINTER2026&csrf=0").await;
    assert_eq!(unsent.status, 403);
    let wrong = browser.submit("/redeem", "code=SUMMER2026").await;
    assert_eq!(wrong.status, 400);
    assert!(wrong.body.contains("That code is not valid."));
    assert_eq!(claims(1), 0);
    let done = browser.submit("/redeem", "code=winter-2026").await;
    assert_eq!(
        done.header("location"),
        Some("/?done=redeemed"),
        "{}",
        done.body
    );
    assert_eq!(claims(1), 1);
    let again = browser.submit("/redeem", "code=WINTER2026").await;
    assert!(again.body.contains("You have redeemed that code already."));
    assert_eq!(claims(1), 1);

    let ban = json!({"method": "account.ban", "params": {"account": 2, "reason": "zq"}});
    let mut banned = Browser::signed_in(endpoint, "Banned", "old+horse+1").await;
    admin(&harness, ban).await.unwrap();
    if banned.is_signed_in().await {
        let refused = banned.submit("/redeem", "code=WINTER2026").await;
        assert_eq!(refused.status, 403, "{}", refused.body);
    }
    assert_eq!(claims(2), 0);

    feature(&harness, "redeem_page", false).await;
    assert!(!browser.get("/").await.body.contains("redeem"));
    let off = browser.submit("/redeem", "code=WINTER2026").await;
    assert_eq!(off.status, 404);
    feature(&harness, "redeem_page", true).await;

    // 20 tries an hour, the right code among them.
    for _ in 0..17 {
        browser.submit("/redeem", "code=SUMMER2026").await;
    }
    let spent = browser.submit("/redeem", "code=SUMMER2026").await;
    assert_eq!(spent.status, 429, "{}", spent.body);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invite_link_names_the_inviter_alone() {
    use libretrv_admin::SignupMode;

    let (harness, mut mail) = with_ore(|store| {
        let now = time::OffsetDateTime::now_utc();
        let mut kept = store.moderation();
        kept.logged_in_from(AccountId(1), "192.0.2.1", now).unwrap();
    })
    .await;
    let endpoint = harness.auth_addr();
    switch(&harness, SignupMode::Open, false).await;
    let mut newbie = signed_in_from(endpoint, "192.0.2.1").await;
    assert!(newbie.get("/").await.body.contains("Make my link"));
    let made = newbie.submit("/invite-link", "").await;
    assert_eq!(made.header("location"), Some("/?done=invite-link"));
    let page = newbie.get("/").await.body;
    let (_, link) = page
        .split_once("value=\"https://trv.example.org/join?by=")
        .unwrap();
    let token = link.split('"').next().unwrap().to_owned();

    let form = newbie.get(&format!("/join?by={token}")).await.body;
    assert!(form.contains(&format!("name=\"by\" value=\"{token}\"")));
    for not_one in ["0123456789abcdef", "%22%3E%3Cb%3E", ""] {
        let form = newbie.get(&format!("/join?by={not_one}")).await.body;
        assert!(!form.contains("name=\"by\""), "{not_one}");
    }
    // A refused form keeps it.
    let mut friend = Browser::new(endpoint);
    friend.from = "192.0.2.5";
    let bad = format!("{}&by={token}", sign_up("", "Newbie"));
    let refused = friend.post("/register", &bad).await;
    assert_eq!(refused.status, 400);
    assert!(refused.body.contains(&format!("value=\"{token}\"")));

    let link = |store: &mut Store| store.auth().invite_link(AccountId(1)).unwrap();
    let mut store = Store::open(&harness.db_path).unwrap();
    let by = |login| format!("{}&by={token}", sign_up("", login));
    join(&mut friend, &mut mail, &by("Friend")).await;
    assert_eq!(link(&mut store).open, 1);
    let mut home = Browser::new(endpoint);
    home.from = "192.0.2.1";
    join(&mut home, &mut mail, &by("Selfsame")).await;
    let brought = link(&mut store);
    assert_eq!((brought.open, brought.shared), (1, 1));

    // It opens nothing where a code is needed, nor does the one before another.
    switch(&harness, SignupMode::Invite, false).await;
    let refused = friend.post("/register", &by("Third")).await;
    assert_eq!(refused.status, 400);
    assert!(refused.body.contains("id=\"signup-code-error\""));
    newbie.submit("/invite-link", "").await;
    let form = newbie.get(&format!("/join?by={token}")).await.body;
    assert!(!form.contains("name=\"by\""));

    feature(&harness, "invite_links", false).await;
    assert!(!newbie.get("/").await.body.contains("invite-link"));
    assert_eq!(newbie.submit("/invite-link", "").await.status, 404);
    let next = link(&mut store).token.unwrap();
    let form = newbie.get(&format!("/join?by={next}")).await.body;
    assert!(!form.contains("name=\"by\""));
    let read = serde_json::json!({"method": "invite.reward"});
    let refused = admin(&harness, read).await.unwrap_err();
    assert!(refused.contains("Invite links is off"), "{refused}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_friend_who_played_brings_the_reward() {
    use libretrv_store::SiteSetting;
    use serde_json::json;

    let reward = json!({"items": [{"item": ORE, "count": 3}], "minutes": 60, "most": 5});
    let set = reward.to_string();
    let (harness, _mail) = with_ore(move |store| {
        let now = time::OffsetDateTime::now_utc();
        let played = libretrv_content::tables::player_metric("SecondsLoggedIn").unwrap();
        store
            .auth()
            .set_invite_link(AccountId(1), "0123456789abcdef", now)
            .unwrap();
        for (name, address, seconds) in [
            ("Played", "192.0.2.5", 3600),
            ("Idle", "192.0.2.6", 3599),
            ("Same", "192.0.2.7", 3600),
        ] {
            let sign_up = libretrv_store::auth::SignUp {
                player_name: Some(name),
                login_name: name,
                password_hash: "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaGhhc2hoYXNoaGFzaA",
                code: None,
                email: None,
                admission: libretrv_store::auth::Admission {
                    open: true,
                    invites: true,
                    approval: false,
                },
            };
            let address: std::net::IpAddr = address.parse().unwrap();
            let auth = store.auth();
            let made = auth
                .invited_by(AccountId(1), vec![address])
                .sign_up(Actor::server(), &sign_up)
                .unwrap()
                .account();
            let address = address.to_string();
            (store.moderation().logged_in_from(made, &address, now)).unwrap();
            let counted = [(made, vec![(played, seconds)])];
            store.metrics().upsert(&counted, &[]).unwrap();
        }
        for (account, address) in [(1, "192.0.2.1"), (4, "192.0.2.1")] {
            let mut kept = store.moderation();
            kept.logged_in_from(AccountId(account), address, now)
                .unwrap();
        }
        let setting = [(SiteSetting::InviteReward, Some(set.as_str()))];
        let mut kept = store.moderation();
        kept.set_site_settings(Actor::server(), &setting).unwrap();
    })
    .await;
    let read = json!({"method": "invite.reward"});
    let mut status = serde_json::Value::Null;
    for _ in 0..100 {
        status = admin(&harness, read.clone()).await.unwrap();
        if status["paid"] == 1 && status["shared"] == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(
        (&status["open"], &status["paid"], &status["shared"]),
        (&json!(1), &json!(1), &json!(1))
    );
    let mut store = Store::open(&harness.db_path).unwrap();
    assert_eq!(store.claims().list(AccountId(1)).unwrap().len(), 1);

    let lacks = json!({"method": "invite.reward_set", "params": {"reward":
        {"items": [{"item": "item/zq_none", "count": 1}], "minutes": 60, "most": 5}}});
    assert!(admin(&harness, lacks).await.is_err());
    let clear = json!({"method": "invite.reward_set", "params": {"reward": null}});
    assert!(
        admin(&harness, clear)
            .await
            .unwrap()
            .get("reward")
            .is_none()
    );
}

/// A device that makes one passkey and signs with it, as a browser asks it to.
struct Authenticator {
    pair: ring::signature::EcdsaKeyPair,
    id: [u8; 16],
    /// The name of the account that the site gave it.
    user: Vec<u8>,
    origin: &'static str,
    /// Whether it saw its user's finger, face or PIN.
    verifies: bool,
    signed: u32,
}

/// What the page `path` of `browser` has its script ask for.
async fn asked(browser: &mut Browser, path: &str) -> serde_json::Value {
    let page = browser.open(path).await;
    assert_eq!(page.status, 200, "{}", page.body);
    let (_, rest) = page.body.split_once("data-ask=\"").unwrap();
    let ask = rest.split('"').next().unwrap();
    let ask = ask.replace("&quot;", "\"").replace("&#39;", "'");
    serde_json::from_str(&ask.replace("&amp;", "&")).unwrap()
}

fn base64url(bytes: &[u8]) -> String {
    use base64ct::{Base64UrlUnpadded, Encoding};
    Base64UrlUnpadded::encode_string(bytes)
}

impl Authenticator {
    fn new(id: u8) -> Self {
        use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair};

        let random = ring::rand::SystemRandom::new();
        let made = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &random).unwrap();
        let pair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, made.as_ref(), &random);
        Self {
            pair: pair.unwrap(),
            id: [id; 16],
            user: Vec::new(),
            origin: "https://trv.example.org",
            verifies: true,
            signed: 0,
        }
    }

    fn client_data(&self, kind: &str, ask: &serde_json::Value) -> String {
        let data = serde_json::json!({
            "type": kind, "challenge": ask["challenge"], "origin": self.origin, "crossOrigin": false,
        });
        data.to_string()
    }

    /// The site it is for, what it saw and how often it signed.
    fn state(&self, more: u8) -> Vec<u8> {
        let mut state = digest("trv.example.org").to_vec();
        state.push(if self.verifies { 0x05 } else { 0x01 } | more);
        state.extend(self.signed.to_be_bytes());
        state
    }

    /// The form field that answers `ask` with a new passkey.
    fn makes(&mut self, ask: &serde_json::Value) -> String {
        use base64ct::{Base64UrlUnpadded, Encoding};
        use ring::signature::KeyPair;

        assert_eq!(ask["authenticatorSelection"]["residentKey"], "required");
        assert_eq!(
            ask["authenticatorSelection"]["userVerification"],
            "required"
        );
        assert_eq!(ask["rp"]["id"], "trv.example.org");
        self.user = Base64UrlUnpadded::decode_vec(ask["user"]["id"].as_str().unwrap()).unwrap();
        let mut state = self.state(0x40);
        state.extend([0; 16]);
        state.extend([0, 16]);
        state.extend(self.id);
        let point = self.pair.public_key().as_ref();
        state.extend([0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20]);
        state.extend(&point[1..33]);
        state.extend([0x22, 0x58, 0x20]);
        state.extend(&point[33..]);
        let mut made = b"\xa3\x63fmt\x64none\x67attStmt\xa0\x68authData\x58".to_vec();
        made.push(u8::try_from(state.len()).unwrap());
        made.extend(state);
        let answer = serde_json::json!({
            "id": base64url(&self.id), "rawId": base64url(&self.id), "type": "public-key",
            "response": {
                "attestationObject": base64url(&made),
                "clientDataJSON": base64url(self.client_data("webauthn.create", ask).as_bytes()),
            },
        });
        field(&answer)
    }

    /// The form field that answers `ask` with a signature.
    fn signs(&mut self, ask: &serde_json::Value) -> String {
        self.signed += 1;
        let data = self.client_data("webauthn.get", ask);
        let state = self.state(0);
        let mut signed = state.clone();
        signed.extend(digest(&data));
        let random = ring::rand::SystemRandom::new();
        let signature = self.pair.sign(&random, &signed).unwrap();
        let answer = serde_json::json!({
            "id": base64url(&self.id), "rawId": base64url(&self.id), "type": "public-key",
            "response": {
                "authenticatorData": base64url(&state), "clientDataJSON": base64url(data.as_bytes()),
                "signature": base64url(signature.as_ref()), "userHandle": base64url(&self.user),
            },
        });
        field(&answer)
    }
}

/// `answer` as the page's script posts it.
fn field(answer: &serde_json::Value) -> String {
    let bytes = answer.to_string().into_bytes();
    let coded = bytes.iter().map(|byte| format!("%{byte:02X}"));
    format!("answer={}", coded.collect::<String>())
}

/// Adds a passkey called `name` to the account that `browser` is signed in to.
async fn with_passkey(browser: &mut Browser, id: u8, name: &str) -> Authenticator {
    let form = format!("password=old+horse+1&name={name}");
    let begun = browser.submit("/passkeys", &form).await;
    assert_eq!(
        begun.header("location"),
        Some("/passkeys/new"),
        "{}",
        begun.body
    );
    let ask = asked(browser, "/passkeys/new").await;
    let mut device = Authenticator::new(id);
    let answer = device.makes(&ask);
    let added = browser.submit("/passkeys/new", &answer).await;
    assert_eq!(
        added.header("location"),
        Some("/?done=passkey"),
        "{}",
        added.body
    );
    device
}

const PASSKEY_PAGE: &str = "/signin/passkey";

/// Signs in from `from` with what `device` answers; the answer's status, and whether that signed in.
async fn enters(
    endpoint: std::net::SocketAddr,
    from: &'static str,
    device: &mut Authenticator,
) -> (u16, bool) {
    let mut browser = Browser::new(endpoint);
    browser.from = from;
    let ask = asked(&mut browser, PASSKEY_PAGE).await;
    let answer = device.signs(&ask);
    let status = browser.post(PASSKEY_PAGE, &answer).await.status;
    (status, browser.is_signed_in().await)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_passkey_signs_in_without_password_and_code() {
    let (harness, mut mail, mut store) = with_way_back(|_| {}).await;
    let endpoint = harness.auth_addr();
    let mut browser = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let wrong = browser
        .submit("/passkeys", "password=wrong+horse&name=Phone")
        .await;
    assert_eq!(wrong.status, 401);
    assert_eq!(
        browser.get("/passkeys/new").await.header("location"),
        Some("/#passkeys")
    );

    // An answer for another site, one given twice and one that no page asked for add nothing.
    browser
        .submit("/passkeys", "password=old+horse+1&name=Phone")
        .await;
    let ask = asked(&mut browser, "/passkeys/new").await;
    let mut elsewhere = Authenticator::new(9);
    elsewhere.origin = "https://trv.example.net";
    let answer = elsewhere.makes(&ask);
    assert_eq!(browser.submit("/passkeys/new", &answer).await.status, 400);
    let answer = Authenticator::new(9).makes(&ask);
    assert_eq!(browser.submit("/passkeys/new", &answer).await.status, 400);
    assert!(store.auth().passkeys_of(AccountId(1)).unwrap().is_empty());

    let mut phone = with_passkey(&mut browser, 1, "My+phone").await;
    let told = mail.next().await;
    assert!(told.words().contains("new passkey"), "{}", told.words());
    let page = browser.get("/").await.body;
    assert!(page.contains("My phone") && page.contains("You added the passkey My phone."));

    // It needs no code, and leads on to an app's question.
    switch_two_factor(&harness, true).await;
    with_app(&harness, &mut browser).await;
    assert_eq!(enters(endpoint, "192.0.2.1", &mut phone).await, (303, true));
    let mut another = Browser::new(endpoint);
    let front = another.get("/signin").await.body;
    assert!(front.contains("href=\"/signin/passkey\""));
    let on = format!("{PASSKEY_PAGE}?next=client_id%3Dzq");
    let ask = asked(&mut another, &on).await;
    let answer = phone.signs(&ask);
    let entered = another.post(PASSKEY_PAGE, &answer).await;
    let to = entered.header("location");
    assert_eq!(to, Some("/oauth/authorize?client_id=zq"));

    // The same answer again, to the same question and to another.
    another.post("/signout", "").await;
    let mut again = Browser::new(endpoint);
    again.from = "192.0.2.2";
    assert_eq!(again.post(PASSKEY_PAGE, &answer).await.status, 400);
    asked(&mut again, PASSKEY_PAGE).await;
    assert_eq!(again.post(PASSKEY_PAGE, &answer).await.status, 401);
    assert!(!again.is_signed_in().await);

    // Another site, no finger, and a copy of the key that signed less often.
    phone.origin = "https://trv.example.net";
    assert_eq!(
        enters(endpoint, "192.0.2.3", &mut phone).await,
        (401, false)
    );
    phone.origin = "https://trv.example.org";
    phone.verifies = false;
    assert_eq!(
        enters(endpoint, "192.0.2.4", &mut phone).await,
        (401, false)
    );
    phone.verifies = true;
    let signed = std::mem::replace(&mut phone.signed, 0);
    assert_eq!(
        enters(endpoint, "192.0.2.5", &mut phone).await,
        (401, false)
    );
    phone.signed = signed;
    assert_eq!(enters(endpoint, "192.0.2.6", &mut phone).await, (303, true));

    // Denied, the account opens to no passkey.
    store
        .accounts()
        .deny(Actor::server(), AccountId(1))
        .unwrap();
    assert_eq!(
        enters(endpoint, "192.0.2.7", &mut phone).await,
        (403, false)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_passkey_is_its_own_accounts_until_removed() {
    let (harness, _mail, mut store) = with_way_back(|store| {
        whole_account(store, "Other", None);
    })
    .await;
    let endpoint = harness.auth_addr();
    let mut newbie = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let mut other = Browser::signed_in(endpoint, "Other", "old+horse+1").await;
    let mut phone = with_passkey(&mut newbie, 1, "Phone").await;
    let mut theirs = with_passkey(&mut other, 2, "%3Cb%3E").await;
    assert!(other.get("/").await.body.contains("&lt;b&gt;"));

    // One account's passkey under another's name, and the same one for two accounts.
    let own = std::mem::replace(&mut theirs.user, phone.user.clone());
    assert_eq!(
        enters(endpoint, "192.0.2.1", &mut theirs).await,
        (401, false)
    );
    theirs.user = own;
    theirs.id = phone.id;
    assert_eq!(
        enters(endpoint, "192.0.2.2", &mut theirs).await,
        (401, false)
    );
    theirs.id = [2; 16];
    other
        .submit("/passkeys", "password=old+horse+1&name=Copy")
        .await;
    let ask = asked(&mut other, "/passkeys/new").await;
    let copy = Authenticator::new(1).makes(&ask);
    assert_eq!(other.submit("/passkeys/new", &copy).await.status, 400);

    // Another browser's question is not its own.
    newbie
        .submit("/passkeys", "password=old+horse+1&name=More")
        .await;
    let ask = asked(&mut newbie, "/passkeys/new").await;
    let answer = Authenticator::new(3).makes(&ask);
    assert_eq!(other.submit("/passkeys/new", &answer).await.status, 400);

    let id = store.auth().passkeys_of(AccountId(1)).unwrap()[0].id;
    let form = format!("passkey={id}&password=old+horse+1");
    assert_eq!(other.submit("/passkeys/remove", &form).await.status, 404);
    let unproven = format!("passkey={id}&password=wrong+horse");
    assert_eq!(
        newbie.submit("/passkeys/remove", &unproven).await.status,
        401
    );
    assert_eq!(enters(endpoint, "192.0.2.3", &mut phone).await, (303, true));

    // The switch.
    feature(&harness, "passkeys", false).await;
    let page = newbie.get("/").await.body;
    assert!(!page.contains("id=\"passkeys\"") && !page.contains("#passkeys"));
    let front = get(endpoint, "/signin").await.body;
    assert!(!front.contains("passkey"));
    for path in [PASSKEY_PAGE, "/passkeys/new", "/passkey.js"] {
        assert_eq!(newbie.get(path).await.status, 404, "{path}");
    }
    assert_eq!(newbie.post(PASSKEY_PAGE, "answer=1").await.status, 404);
    for path in ["/passkeys", "/passkeys/new", "/passkeys/remove"] {
        assert_eq!(newbie.submit(path, &form).await.status, 404, "{path}");
    }
    feature(&harness, "passkeys", true).await;

    let gone = newbie.submit("/passkeys/remove", &form).await;
    assert_eq!(gone.header("location"), Some("/?done=passkey-off"));
    assert_eq!(
        enters(endpoint, "192.0.2.4", &mut phone).await,
        (401, false)
    );
    assert_eq!(
        enters(endpoint, "192.0.2.5", &mut theirs).await,
        (303, true)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mailed_reset_ends_the_passkeys() {
    let (harness, mut mail, mut store) = with_way_back(|_| {}).await;
    let endpoint = harness.auth_addr();
    let mut newbie = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let mut phone = with_passkey(&mut newbie, 1, "Phone").await;
    let form = "password=old+horse+1&new_password=new+horse+3&new_password2=new+horse+3";
    let changed = newbie.submit("/password", form).await;
    assert_eq!(changed.status, 303, "{}", changed.body);
    assert_eq!(enters(endpoint, "192.0.2.1", &mut phone).await, (303, true));
    post(endpoint, "/forgot", "who=newbie").await;
    let key = loop {
        if let Some(key) = mail.next().await.key() {
            break key;
        }
    };
    let set = post(
        endpoint,
        "/reset/password",
        &format!("token={key}&{NEW_PASSWORD}"),
    )
    .await;
    assert!(set.status < 400, "{}", set.body);
    assert!(store.auth().passkeys_of(AccountId(1)).unwrap().is_empty());
    assert_eq!(
        enters(endpoint, "192.0.2.2", &mut phone).await,
        (401, false)
    );
}

/// A stand-in for Discord, for which each code is of the user whose number it is.
async fn discord() -> String {
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut asked = String::new();
            let mut part = [0; 4096];
            loop {
                let read = stream.read(&mut part).await.unwrap();
                asked.push_str(&String::from_utf8_lossy(&part[..read]));
                let Some((head, body)) = asked.split_once("\r\n\r\n") else {
                    continue;
                };
                let length = head
                    .lines()
                    .filter_map(|line| line.split_once(": "))
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                    .map_or(0, |(_, length)| length.parse().unwrap());
                if read == 0 || body.len() >= length {
                    break;
                }
            }
            let after = |mark: &str| {
                let rest = asked.split_once(mark).map_or("", |(_, rest)| rest);
                let end = rest.find(['&', '\r', ' ']).unwrap_or(rest.len());
                rest[..end].to_owned()
            };
            let (status, body) = if asked.starts_with("POST /oauth2/token") {
                let right = asked.contains("client_secret=zqsecret")
                    && asked.contains(
                        "redirect_uri=https%3A%2F%2Ftrv.example.org%2Fdiscord%2Fcallback",
                    );
                match after("code=").as_str() {
                    code if right && code != "wrong" => (200, json!({"access_token": code})),
                    _ => (400, json!({"error": "invalid_grant"})),
                }
            } else {
                (200, json!({"id": after("Bearer "), "username": "zq<b>"}))
            };
            let body = body.to_string();
            let answer = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(answer.as_bytes()).await.unwrap();
        }
    });
    address
}

/// Goes to Discord from `browser`; the state that it leads back with.
async fn to_discord(browser: &Browser) -> String {
    let sent = browser.get("/discord/connect").await;
    let to = sent.header("location").unwrap().to_owned();
    assert!(
        to.starts_with("https://discord.com/oauth2/authorize?"),
        "{to}"
    );
    assert!(to.contains("client_id=4242") && to.contains("scope=identify&"));
    let (_, state) = to.split_once("state=").unwrap();
    state.split('&').next().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_player_connects_one_discord_account() {
    let auth = libretrvd::AuthSettings::libre(&TICKET_KEY)
        .with_api("https://trv.example.org")
        .with_discord_at(&discord().await);
    let harness = Harness::start_with(Options {
        auth: Some(auth),
        prepare: Some(Box::new(|store| {
            whole_account(store, "Newbie", None);
            whole_account(store, "Other", None);
        })),
        ..Options::default()
    })
    .await;
    let endpoint = harness.auth_addr();
    let mut store = Store::open(&harness.db_path).unwrap();
    let mut browser = Browser::signed_in(endpoint, "Newbie", "old+horse+1").await;
    let mut other = Browser::signed_in(endpoint, "Other", "old+horse+1").await;
    let page = browser.get("/").await.body;
    assert!(page.contains("href=\"/discord/connect\""));
    let stranger = Browser::new(endpoint);
    assert_eq!(stranger.get("/discord/connect").await.status, 401);

    // Discord's own redirect does nothing yet: the page that answers it asks again.
    let back = |state: &str, code: &str| format!("/discord/callback?code={code}&state={state}");
    let state = to_discord(&browser).await;
    let hop = stranger.get(&back(&state, "77")).await;
    let on = format!("0; url={}&here=1", back(&state, "77"));
    assert_eq!(hop.header("refresh"), Some(on.as_str()));
    let odd = stranger.get("/discord/callback?code=%22%3E&state=1").await;
    assert_eq!(odd.header("refresh"), Some("0; url=/#discord"));
    let ends = |state: &str, code: &str| format!("{}&here=1", back(state, code));

    // Neither another player nor a browser that is not signed in ends it, and it ends once.
    assert_eq!(stranger.get(&ends(&state, "77")).await.status, 401);
    assert_eq!(other.get(&ends(&state, "77")).await.status, 400);
    let done = browser.get(&ends(&state, "77")).await;
    assert_eq!(
        done.header("location"),
        Some("/?done=discord"),
        "{}",
        done.body
    );
    assert_eq!(browser.get(&ends(&state, "78")).await.status, 400);
    let page = browser.get("/").await.body;
    assert!(page.contains("zq&lt;b&gt;") && page.contains("/discord/disconnect"));
    assert_eq!(store.auth().by_discord("77").unwrap(), Some(AccountId(1)));

    // One that is another's, one that Discord does not know, and another in place of the first.
    let state = to_discord(&other).await;
    assert_eq!(other.get(&ends(&state, "77")).await.status, 409);
    let state = to_discord(&other).await;
    assert_eq!(other.get(&ends(&state, "wrong")).await.status, 400);
    assert_eq!(store.auth().discord_of(AccountId(2)).unwrap(), None);
    let state = to_discord(&browser).await;
    browser.get(&ends(&state, "78")).await;
    assert_eq!(store.auth().by_discord("77").unwrap(), None);
    assert_eq!(store.auth().by_discord("78").unwrap(), Some(AccountId(1)));

    let ended = browser.submit("/discord/disconnect", "").await;
    assert_eq!(ended.header("location"), Some("/?done=discord-off"));
    assert_eq!(store.auth().by_discord("78").unwrap(), None);
    assert_eq!(other.submit("/discord/disconnect", "").await.status, 303);
}

/// The bans and update logs that a stand-in for the Network was sent, the latest last.
#[derive(Clone, Default)]
struct Told(std::sync::Arc<std::sync::Mutex<Vec<(&'static str, String)>>>);

impl Told {
    /// Waits until the latest of `what` is as `right` wants it.
    async fn until(&self, what: &str, right: impl Fn(&str) -> bool) {
        let last = || {
            let told = self.0.lock().unwrap();
            let last = told.iter().rfind(|(of, _)| *of == what);
            last.map(|(_, body)| body.clone())
        };
        for _ in 0..100 {
            if last().is_some_and(|last| right(&last)) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("the Network was told these {what} last: {:?}", last());
    }
}

/// A stand-in for the Network, for which each pass is of the player that it names.
async fn network(told: Told) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut asked = String::new();
            let mut part = [0; 4096];
            while !asked.ends_with('}') {
                let read = stream.read(&mut part).await.unwrap();
                asked.push_str(&String::from_utf8_lossy(&part[..read]));
                if read == 0 {
                    break;
                }
            }
            let small = asked.to_lowercase();
            let signed = [
                "x-network-key: ",
                "x-network-time: ",
                "x-network-signature: ",
            ];
            let signed = signed.iter().all(|header| small.contains(header));
            let right = signed && asked.starts_with("POST /v1/passes/check ");
            let pass = asked.rsplit('"').nth(1).unwrap_or_default().to_owned();
            for what in ["bans", "updates"] {
                if signed && asked.starts_with(&format!("POST /v1/{what} ")) {
                    let body = asked.rsplit("\r\n").next().unwrap_or_default();
                    told.0.lock().unwrap().push((what, body.to_owned()));
                }
            }
            let (status, body) = match right && pass != "wrong" {
                _ if !asked.contains("/v1/passes") => (200, "{\"state\":\"listed\"}".to_owned()),
                true => (200, format!("{{\"player\":\"{pass}{}\"}}", "0".repeat(20))),
                false => (404, "{\"error\":\"no\"}".to_owned()),
            };
            let answer = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(answer.as_bytes()).await.unwrap();
        }
    });
    address
}

/// A server on the Network, with account 1, "Newbie" of [`whole_account`].
async fn on_network() -> Harness {
    on_network_with(6, true, Told::default()).await
}

async fn on_network_with(characters: u32, together: bool, told: Told) -> Harness {
    let auth = libretrvd::AuthSettings::libre(&TICKET_KEY)
        .with_api("https://trv.example.org")
        .with_web_signup()
        .with_network_at(&network(told).await);
    let mail = MailSink::start().await;
    let harness = Harness::start_with(Options {
        auth: Some(auth),
        prepare: Some(Box::new(move |store| {
            whole_account(store, "Newbie", None);
            MailSink::prove(mail.port, store);
        })),
        ..Options::default()
    })
    .await;
    allow_characters(&harness, characters, together).await;
    harness
}

/// Lets a Network account have `characters`, and be in the game with them `together` or not.
async fn allow_characters(harness: &Harness, characters: u32, together: bool) {
    let card = libretrv_admin::network::NetworkCard {
        network: "https://network.example.org".into(),
        description: String::new(),
        region: "europe".into(),
        language: "en".into(),
        tags: vec!["PvE".into()],
        room: 50,
        files: libretrv_admin::network::GameFiles::Own,
        characters,
        together,
    };
    let request = libretrv_admin::Request::NetworkSet(card);
    let _: libretrv_admin::network::NetworkState =
        harness.admin().await.call_as(&request).await.unwrap();
}

/// What the launcher is answered when it posts `form` to `path`.
async fn launcher(harness: &Harness, path: &str, form: &str) -> (u16, serde_json::Value) {
    let answer = post(harness.auth_addr(), path, form).await;
    let body = serde_json::from_str(&answer.body).unwrap_or(serde_json::Value::Null);
    (answer.status, body)
}

async fn switch_network(harness: &Harness, on: bool) {
    let request = libretrv_admin::Request::FeatureSet(libretrv_admin::FeatureSetParams {
        on,
        features: vec![libretrv_admin::Feature::NetworkAccounts],
    });
    let _: libretrv_admin::FeatureList = harness.admin().await.call_as(&request).await.unwrap();
}

/// Signs in with an account of the server, which it takes only while the Network's are off.
async fn own_sign_in(harness: &Harness, form: &str) -> serde_json::Value {
    switch_network(harness, false).await;
    let (status, signed) = launcher(harness, "/launcher/signin", form).await;
    assert_eq!(status, 200, "{signed}");
    switch_network(harness, true).await;
    signed
}

async fn claim(harness: &Harness, pass: &str) -> String {
    let (status, asked) = launcher(harness, "/launcher/network", &format!("pass={pass}")).await;
    assert_eq!(status, 202, "{asked}");
    asked["claim"].as_str().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_network_player_gets_one_new_account() {
    let harness = on_network().await;
    let mut store = Store::open(&harness.db_path).unwrap();
    switch_mode(&harness, libretrv_admin::SignupMode::Off).await;
    assert_eq!(
        launcher(&harness, "/launcher/network", "pass=wrong")
            .await
            .0,
        401
    );
    let form = format!("claim={}", claim(&harness, "anna").await);
    assert_eq!(
        launcher(&harness, "/launcher/network/new", &form).await.0,
        403
    );
    switch_mode(&harness, libretrv_admin::SignupMode::Invite).await;
    assert_eq!(
        launcher(&harness, "/launcher/network/new", &form).await.0,
        400
    );
    switch_mode(&harness, libretrv_admin::SignupMode::Open).await;
    let (status, made) = launcher(&harness, "/launcher/network/new", &form).await;
    assert_eq!(status, 200, "{made}");
    assert!(
        made["shown"].is_null(),
        "the game asks for the In-Game Name"
    );
    assert_eq!(
        launcher(&harness, "/launcher/network/new", &form).await.0,
        410
    );

    let player = format!("anna{}", "0".repeat(20));
    let account = store.auth().characters(&player).unwrap()[0].account;
    assert_eq!(account, AccountId(2));
    let (status, again) = launcher(&harness, "/launcher/network", "pass=anna").await;
    assert_eq!((status, &again["name"]), (200, &made["name"]));
    let mut config = config_for(TestIdentity::issued(again["ticket"].as_str().unwrap()).unwrap());
    config.names = vec!["Anna".to_owned()];
    drop(login_with(harness.as_addr(), config).await);
    let (_, named) = launcher(&harness, "/launcher/network", "pass=anna").await;
    assert_eq!(named["shown"], "Anna");

    store.accounts().deny(Actor::server(), account).unwrap();
    assert_eq!(
        launcher(&harness, "/launcher/network", "pass=anna").await.0,
        403
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_network_player_takes_the_account_they_have() {
    let harness = on_network().await;
    let connect = "/launcher/network/connect";
    let first = claim(&harness, "anna").await;
    let wrong = format!("claim={first}&username=newbie&password=wrong+horse");
    assert_eq!(launcher(&harness, connect, &wrong).await.0, 401);
    let right = format!("claim={first}&username=newbie&password=old+horse+1");
    let (status, entered) = launcher(&harness, connect, &right).await;
    assert_eq!((status, &entered["shown"]), (200, &"Newbie".into()));
    let (status, again) = launcher(&harness, "/launcher/network", "pass=anna").await;
    assert_eq!((status, &again["name"]), (200, &"Newbie".into()));

    let form = "username=newbie&password=old+horse+1&keep=1";
    let kept = own_sign_in(&harness, form).await;
    let kept = kept["token"].as_str().unwrap().to_owned();
    let other = format!("claim={}&token={kept}", claim(&harness, "bert").await);
    assert_eq!(
        launcher(&harness, connect, &other).await.0,
        409,
        "it is anna's"
    );
    let (_, opened) = launcher(&harness, "/launcher/account/open", "pass=anna").await;
    assert_eq!(opened["account"]["on_network"], true, "{opened}");
    assert_eq!(opened["characters"][0]["name"], again["name"], "{opened}");
    let reached = &opened["account"]["reached"];
    assert_eq!(
        (&reached["mastery"], &reached["seconds"]),
        (&1.into(), &0.into())
    );
    assert_eq!(&opened["characters"][0]["reached"], reached);
    assert_eq!(
        (&reached["credits"], &reached["cubits"]),
        (&0.into(), &0.into())
    );
    let characters = "/launcher/network/characters";
    let (status, told) = launcher(&harness, characters, "pass=anna").await;
    let told = &told["characters"][0];
    assert_eq!((status, &told["shown"]), (200, &"Newbie".into()));
    assert_eq!(told["name"], opened["characters"][0]["name"]);
    assert_eq!(&told["reached"], reached);
    let (_, nobody) = launcher(&harness, characters, "pass=bert").await;
    assert_eq!(nobody["characters"], serde_json::json!([]));
    let session = opened["session"].as_str().unwrap();
    for (pass, right) in [("bert", 401), ("anna", 200)] {
        let form = format!(
            "session={session}&password=network-pass%3A{pass}&new_password=new+horse+22&\
             new_password2=new+horse+22"
        );
        let (status, said) = launcher(&harness, "/launcher/account/password", &form).await;
        assert_eq!(status, right, "{said}");
    }
    let (status, _) = launcher(&harness, "/launcher/account/open", "pass=bert").await;
    assert_eq!(status, 404);

    let (_, opened) = launcher(&harness, "/launcher/account/open", "pass=anna").await;
    let session = opened["session"].as_str().unwrap();
    let form = format!("session={session}");
    let (status, door) = launcher(&harness, "/launcher/account/web", &form).await;
    assert_eq!(status, 200, "{door}");
    let door = door["open"].as_str().unwrap();
    let door = door.strip_prefix("https://trv.example.org").unwrap();
    let mut browser = Browser::new(harness.auth_addr());
    let asks = browser.get(door).await;
    assert!(asks.body.contains("Newbie"), "{}", asks.body);
    let key = door.replace("/enter?", "");
    assert_eq!(browser.post("/enter", &key).await.status, 303);
    let page = browser.get("/").await.body;
    assert!(page.contains("action=\"/signout\""));
    assert!(!page.contains("id=\"password\""), "they have none here");
    let mut other = Browser::new(harness.auth_addr());
    assert_eq!(
        other.post("/enter", &key).await.status,
        410,
        "it works once"
    );

    let moved = async |password: &str| {
        let claim = claim(&harness, "bert").await;
        let form = format!("claim={claim}&username=newbie&password={password}");
        launcher(&harness, connect, &form).await.0
    };
    assert_eq!(moved("new+horse+22").await, 409, "no password moves it");
    let (_, again) = launcher(&harness, "/launcher/network", "pass=anna").await;
    assert_eq!(again["name"], "Newbie");

    let request = libretrv_admin::Request::AccountSetupCode(libretrv_admin::SetupCodeParams {
        account: libretrv_admin::AccountRef::Id(libretrv_admin::AccountId(1)),
        days: Some(1),
    });
    let made: libretrv_admin::results::CodeIssued =
        harness.admin().await.call_as(&request).await.unwrap();
    assert_eq!(
        moved("new+horse+22").await,
        409,
        "the code is not typed yet"
    );
    let form = "username=newbie&password=third+horse+3&channel=131";
    let asked = post(harness.auth_addr(), "/auth/v1_2", form).await;
    assert_eq!(asked.status, 200);
    let mut config = config_for(TestIdentity::issued(&asked.body).unwrap());
    config.names = vec![made.code.replace('-', ""), "spare".to_owned()];
    login_with(harness.as_addr(), config).await.close().await;
    assert_eq!(moved("third+horse+3").await, 200);
    let (_, again) = launcher(&harness, "/launcher/network", "pass=bert").await;
    assert_eq!(again["name"], "Newbie", "an admin's code frees it");
    assert_eq!(
        launcher(&harness, "/launcher/network", "pass=anna").await.0,
        202
    );
}

/// Makes another character of the Network's player whose pass `pass` is; what starts its game.
async fn another(harness: &Harness, pass: &str) -> serde_json::Value {
    let form = format!("pass={pass}&new=1");
    let (status, asked) = launcher(harness, "/launcher/network", &form).await;
    assert_eq!((status, &asked["new"]), (202, &"open".into()), "{asked}");
    let form = format!("claim={}", asked["claim"].as_str().unwrap());
    let (status, made) = launcher(harness, "/launcher/network/new", &form).await;
    assert_eq!(status, 200, "{made}");
    made
}

fn game_of(entered: &serde_json::Value, name: &str) -> libretrv_client::ClientConfig {
    let ticket = entered["ticket"].as_str().unwrap();
    let mut config = config_for(TestIdentity::issued(ticket).unwrap());
    config.names = vec![name.to_owned()];
    config
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_network_player_has_several_characters() {
    let harness = on_network_with(2, true, Told::default()).await;
    switch_mode(&harness, libretrv_admin::SignupMode::Open).await;
    let first = another(&harness, "anna").await;
    let second = another(&harness, "anna").await;
    assert_ne!(first["name"], second["name"]);
    let listed: Vec<_> = (second["characters"].as_array().unwrap().iter())
        .map(|one| &one["name"])
        .collect();
    assert_eq!(listed, [&first["name"], &second["name"]]);
    let ask = async |form: &str| launcher(&harness, "/launcher/network", form).await;
    assert_eq!(ask("pass=anna&new=1").await.0, 409, "two is the most");
    assert_eq!(ask("pass=anna").await.1["name"], first["name"]);
    let name = second["name"].as_str().unwrap();
    let chosen = format!("character={name}");
    let (_, entered) = ask(&format!("pass=anna&{chosen}")).await;
    assert_eq!(entered["name"], second["name"]);

    let _one = login_with(harness.as_addr(), game_of(&first, "Anna")).await;
    let _two = login_with(harness.as_addr(), game_of(&entered, "Annabel")).await;
    assert_eq!(
        ask("pass=anna").await.1["characters"][1]["shown"],
        "Annabel"
    );

    another(&harness, "bert").await;
    assert_eq!(
        ask(&format!("pass=bert&{chosen}")).await.0,
        404,
        "it is anna's"
    );
    let form = format!("pass=anna&{chosen}");
    let (_, opened) = launcher(&harness, "/launcher/account/open", &form).await;
    assert_eq!(opened["account"]["name"], "Annabel", "{opened}");
    let session = opened["session"].as_str().unwrap();
    for (pass, right) in [("bert", 401), ("anna", 200)] {
        let form = format!(
            "session={session}&password=network-pass%3A{pass}&new_password=new+horse+22&\
             new_password2=new+horse+22"
        );
        let (status, said) = launcher(&harness, "/launcher/account/password", &form).await;
        assert_eq!(status, right, "{said}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_network_player_names_a_new_character_in_the_launcher() {
    let harness = on_network_with(3, true, Told::default()).await;
    switch_mode(&harness, libretrv_admin::SignupMode::Open).await;
    let (_, asked) = launcher(&harness, "/launcher/network", "pass=anna").await;
    assert_eq!(asked["names"], true, "{asked}");
    let claim = asked["claim"].as_str().unwrap();
    let free = "/launcher/network/free";
    let told = async |claim: &str, name: &str| {
        launcher(&harness, free, &format!("claim={claim}&name={name}")).await
    };
    assert_eq!(told("nobody", "Anna").await.0, 410);
    let (status, answer) = told(claim, "Anna").await;
    assert_eq!((status, answer["why"].is_null()), (200, true), "{answer}");
    let (_, answer) = told(claim, "NEWBIE").await;
    assert!(answer["why"].is_string(), "{answer}");
    assert_eq!(answer["others"].as_array().unwrap().len(), 3, "{answer}");
    let (_, answer) = told(claim, "A+B").await;
    assert!(answer["why"].is_string(), "{answer}");

    let new = "/launcher/network/new";
    for name in ["newbie", "x"] {
        let form = format!("claim={claim}&name={name}");
        let refused = post(harness.auth_addr(), new, &form).await;
        assert_eq!(refused.status, 400, "{}", refused.body);
        assert_eq!(refused.header("x-libretrv-field"), Some("name"));
    }
    let form = format!("claim={claim}&name=+Anna+");
    let (status, made) = launcher(&harness, new, &form).await;
    assert_eq!(status, 200, "{made}");
    assert_eq!(made["shown"], "Anna");
    assert_eq!(made["characters"][0]["shown"], "Anna");
    // The game has nothing left to ask.
    let mut config = game_of(&made, "");
    config.names = Vec::new();
    login_with(harness.as_addr(), config).await.close().await;

    let second = another(&harness, "anna").await;
    assert!(second["shown"].is_null(), "an older launcher names nobody");
    let all: Vec<libretrv_admin::results::AccountSummary> = (harness.admin().await)
        .call_as(&libretrv_admin::Request::AccountList)
        .await
        .unwrap();
    let firsts: Vec<_> = all.iter().map(|one| one.first_character).collect();
    let first = Some(libretrv_admin::AccountId(2));
    assert_eq!(firsts, [None, first, first]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_network_has_the_update_log() {
    use libretrv_admin::{Feature, FeatureSetParams, Request, UpdateLog, UpdatesSaveParams};
    use serde_json::{Value, json};
    let told = Told::default();
    let harness = on_network_with(6, true, told.clone()).await;
    let mut admin = harness.admin().await;
    let switch = async |on, features: Vec<Feature>| {
        let set = Request::FeatureSet(FeatureSetParams { on, features });
        let _: libretrv_admin::FeatureList = harness.admin().await.call_as(&set).await.unwrap();
    };
    switch(true, vec![Feature::NetworkList, Feature::UpdateLog]).await;
    let empty = "{\"updates\":[]}";
    told.until("updates", |last| last == empty).await;

    let file = json!({"of": "game", "version": "1.2", "at": "2026-12-31T18:00:00Z",
        "changes": {"Fixed": ["Zq"], "My own": ["a", "b"]}});
    let save = Request::UpdatesSave(UpdatesSaveParams::read(&file.to_string()).unwrap());
    for _ in 0..2 {
        let log: UpdateLog = admin.call_as(&save).await.unwrap();
        assert_eq!(log.updates.len(), 1, "sent twice, it is there once");
    }
    let has = |last: &str| {
        let sent: Value = serde_json::from_str(last).unwrap();
        let one = &sent["updates"][0];
        one["at"] == 1_798_740_000_000_i64 && one["changes"] == file["changes"]
    };
    told.until("updates", has).await;

    let delete = json!({"of": "game", "version": "1.2"});
    let delete = Request::from_method_params("updates.delete", Some(delete)).unwrap();
    let log: UpdateLog = admin.call_as(&delete).await.unwrap();
    assert!(log.updates.is_empty());
    told.until("updates", |last| last == empty).await;
    assert!(admin.call_as::<UpdateLog>(&delete).await.is_err());
    let tail = json!({"n": 9, "action_prefix": "updates."});
    let tail = Request::from_method_params("audit.tail", Some(tail)).unwrap();
    let rows: Vec<libretrv_admin::results::AuditEntry> = admin.call_as(&tail).await.unwrap();
    let mut actions: Vec<_> = rows.iter().map(|row| row.action.as_str()).collect();
    actions.sort_unstable();
    assert_eq!(actions, ["updates.delete", "updates.save", "updates.save"]);
    assert!(
        rows.iter()
            .all(|row| row.note.as_deref() == Some("game 1.2"))
    );

    let _: UpdateLog = admin.call_as(&save).await.unwrap();
    told.until("updates", has).await;
    switch(false, vec![Feature::UpdateLog]).await;
    told.until("updates", |last| last == empty).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ban_holds_for_all_characters_of_a_network_player() {
    use libretrv_admin::{AccountParams, AccountRef, BanParams, Request};
    let bans = Told::default();
    let harness = on_network_with(6, true, bans.clone()).await;
    switch_mode(&harness, libretrv_admin::SignupMode::Open).await;
    let mut admin = harness.admin().await;
    let list = Request::FeatureSet(libretrv_admin::FeatureSetParams {
        on: true,
        features: vec![libretrv_admin::Feature::NetworkList],
    });
    let _: libretrv_admin::FeatureList = admin.call_as(&list).await.unwrap();
    let told = async |list: &str| bans.until("bans", |last| last == list).await;
    told("{\"players\":[]}").await;

    let made = another(&harness, "anna").await;
    let second = another(&harness, "anna").await;
    let one = login_with(harness.as_addr(), game_of(&made, "Anna")).await;
    let account = AccountRef::Id(libretrv_admin::AccountId(3));
    let ban = Request::AccountBan(BanParams {
        account: account.clone(),
        reason: "zq".to_owned(),
        minutes: Some(60),
        told: Some("Sold gems for money.".to_owned()),
    });
    let banned: libretrv_admin::results::Sanctioned = admin.call_as(&ban).await.unwrap();
    assert!(banned.online, "the other character was in the game");
    drop(one);
    let id = format!("anna{}", "0".repeat(20));
    told(&format!("{{\"players\":[\"{id}\"]}}")).await;
    let all: Vec<libretrv_admin::results::AccountSummary> =
        admin.call_as(&Request::AccountList).await.unwrap();
    assert_eq!(all.iter().filter(|one| one.banned).count(), 2);

    let ask = async |form: &str| post(harness.auth_addr(), "/launcher/network", form).await;
    for form in ["pass=anna", "pass=anna&new=1"] {
        let refused = ask(form).await;
        assert_eq!(refused.status, 403, "{form}");
        assert_eq!(refused.header("x-libretrv-banned"), Some("1"), "{form}");
    }
    for entered in [&made, &second] {
        let config = game_of(entered, "Anna");
        support::e2e::login_error_with(harness.as_addr(), config).await;
    }
    let about = async |player: &str| {
        let form = format!("pass={player}");
        launcher(&harness, "/launcher/network/ban", &form).await.1
    };
    let ban = about("anna").await;
    assert_eq!(
        (&ban["banned"], &ban["told"]),
        (&true.into(), &"Sold gems for money.".into())
    );
    assert!(ban["ends"].as_str().unwrap().ends_with('Z'), "{ban}");
    assert!(
        !ban.to_string().contains("zq"),
        "the admins' own words stay"
    );
    let none = serde_json::json!({ "banned": false, "told": null, "ends": null });
    assert_eq!(about("bert").await, none);
    let form = "pass=anna";
    let (status, opened) = launcher(&harness, "/launcher/account/open", form).await;
    assert_eq!(status, 200, "the account page, for an appeal: {opened}");
    assert_eq!(ask("pass=bert").await.status, 202);

    // The one that has no ban of its own lifts it for both.
    let unban = Request::AccountUnban(AccountParams {
        account: AccountRef::Id(libretrv_admin::AccountId(2)),
    });
    let lifted: libretrv_admin::results::Lifted = admin.call_as(&unban).await.unwrap();
    assert_eq!(lifted.lifted, 1);
    told("{\"players\":[]}").await;
    assert_eq!(ask("pass=anna").await.status, 200);
    assert_eq!(about("anna").await, none);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn characters_play_one_at_a_time_where_the_owner_wants_it() {
    let harness = on_network_with(6, false, Told::default()).await;
    switch_mode(&harness, libretrv_admin::SignupMode::Open).await;
    let first = another(&harness, "anna").await;
    let second = another(&harness, "anna").await;
    let one = login_with(harness.as_addr(), game_of(&first, "Anna")).await;
    let form = format!("pass=anna&character={}", second["name"].as_str().unwrap());
    let refused = post(harness.auth_addr(), "/launcher/network", &form).await;
    assert_eq!(refused.status, 409, "{}", refused.body);
    let config = game_of(&second, "Annabel");
    support::e2e::login_error_with(harness.as_addr(), config).await;
    let (status, again) = launcher(&harness, "/launcher/network", "pass=anna").await;
    assert_eq!(status, 200, "the same one may come back: {again}");
    let bert = another(&harness, "bert").await;
    let _bert = login_with(harness.as_addr(), game_of(&bert, "Bert")).await;

    one.logout(libretrv_client::Logout::Exit).await;
    for _ in 0..50 {
        let (status, _) = launcher(&harness, "/launcher/network", &form).await;
        if status == 200 {
            return;
        }
        assert_eq!(status, 409);
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    panic!("the first one left, and the second one is still kept out");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_more_characters_play_at_once_than_an_account_may_have() {
    let harness = on_network_with(3, true, Told::default()).await;
    switch_mode(&harness, libretrv_admin::SignupMode::Open).await;
    let mut made = Vec::new();
    for _ in 0..3 {
        made.push(another(&harness, "anna").await);
    }
    // The owner allows fewer now, and those there are stay.
    allow_characters(&harness, 2, true).await;
    let _one = login_with(harness.as_addr(), game_of(&made[0], "Anna")).await;
    let _two = login_with(harness.as_addr(), game_of(&made[1], "Annabel")).await;
    let form = format!("pass=anna&character={}", made[2]["name"].as_str().unwrap());
    let refused = post(harness.auth_addr(), "/launcher/network", &form).await;
    assert_eq!(refused.status, 409, "{}", refused.body);
    let config = game_of(&made[2], "Annette");
    support::e2e::login_error_with(harness.as_addr(), config).await;
    let (status, again) = launcher(&harness, "/launcher/network", "pass=anna").await;
    assert_eq!(
        status, 200,
        "one of those in the game may come back: {again}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_network_account_plays_on_a_pc() {
    use libretrv_admin::{Feature, FeatureSetParams, Request, results};
    let harness = on_network_with(6, true, Told::default()).await;
    switch_mode(&harness, libretrv_admin::SignupMode::Open).await;
    let (pc, other) = ("a1".repeat(32), "b2".repeat(32));
    let ask = async |form: &str| launcher(&harness, "/launcher/network", form).await;
    let make = async |pass: &str, pc: &str| {
        let (status, asked) = ask(&format!("pass={pass}&new=1&pc={pc}")).await;
        assert_eq!(status, 202, "{asked}");
        let claim = asked["claim"].as_str().unwrap();
        let form = format!("claim={claim}&pc={pc}");
        let (status, made) = launcher(&harness, "/launcher/network/new", &form).await;
        assert_eq!(status, 200, "{made}");
        made
    };
    let first = make("anna", &pc).await;
    let second = make("anna", &pc).await;
    let bert = make("bert", &pc).await;
    let one = login_with(harness.as_addr(), game_of(&first, "Anna")).await;
    let _two = login_with(harness.as_addr(), game_of(&second, "Annabel")).await;

    let form = format!("pass=bert&pc={pc}");
    let refused = post(harness.auth_addr(), "/launcher/network", &form).await;
    assert_eq!(refused.status, 409, "{}", refused.body);
    assert!(refused.body.contains("other Network account"));
    assert_eq!(ask(&format!("pass=carl&pc={pc}")).await.0, 409, "a new one");
    let config = game_of(&bert, "Bert");
    support::e2e::login_error_with(harness.as_addr(), config).await;
    assert_eq!(ask(&format!("pass=anna&pc={pc}")).await.0, 200);

    // On a PC of their own they play.
    let (status, elsewhere) = ask(&format!("pass=bert&pc={other}")).await;
    assert_eq!(status, 200, "{elsewhere}");
    let there = login_with(harness.as_addr(), game_of(&elsewhere, "Bert")).await;
    drop((one, there));

    let all: Vec<results::AccountSummary> = (harness.admin().await)
        .call_as(&Request::AccountList)
        .await
        .unwrap();
    let share: Vec<_> = all.iter().map(|account| account.shares_pc).collect();
    assert_eq!(share, [false, true, true, true]);
    let record = Request::AccountRecord(libretrv_admin::AccountParams {
        account: libretrv_admin::AccountRef::Id(libretrv_admin::AccountId(3)),
    });
    let record: results::AccountRecord = harness.admin().await.call_as(&record).await.unwrap();
    let alts: Vec<_> = record
        .alts
        .iter()
        .map(|alt| (alt.account.id.0, alt.pcs))
        .collect();
    assert_eq!(alts, [(4, 1)], "her own characters are none");

    let set = Request::FeatureSet(FeatureSetParams {
        on: false,
        features: vec![Feature::OnePlayerPerPc],
    });
    let _: libretrv_admin::FeatureList = harness.admin().await.call_as(&set).await.unwrap();
    assert_eq!(ask(&format!("pass=carl&pc={pc}")).await.0, 202);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_accounts_of_the_network_play_on_it() {
    let harness = on_network().await;
    let own = "username=newbie&password=old+horse+1&keep=1";
    let kept = own_sign_in(&harness, own).await;
    let kept = format!("token={}", kept["token"].as_str().unwrap());
    let refused = post(harness.auth_addr(), "/launcher/signin", own).await;
    assert_eq!(refused.status, 403);
    assert!(refused.body.contains("Network account"), "{}", refused.body);
    let refused = post(harness.auth_addr(), "/launcher/resume", &kept).await;
    assert_eq!(refused.status, 403);
    assert_eq!(
        refused.header("x-libretrv-ended"),
        None,
        "it stays to connect with"
    );
    let game = post(
        harness.auth_addr(),
        "/auth/v1_2",
        "username=newbie&password=old+horse+1",
    )
    .await;
    assert_eq!(game.status, 401, "the game's own window");

    let page = get(harness.auth_addr(), "/join").await;
    assert!(page.body.contains("New Dawn Network account"));
    assert!(!page.body.contains("name=\"email\""));
    for path in ["/signin", "/forgot", "/signin/passkey"] {
        let page = get(harness.auth_addr(), path).await;
        assert!(page.body.contains("New Dawn Network account"), "{path}");
        assert!(!page.body.contains("name=\"password\""), "{path}");
    }
    let mut browser = Browser::new(harness.auth_addr());
    let own = browser
        .post("/signin", "login=newbie&password=old+horse+1")
        .await;
    assert!(own.header("set-cookie").is_none());
    let front = get(harness.auth_addr(), "/").await;
    assert!(!front.body.contains("href=\"/signin\""));

    switch_network(&harness, false).await;
    let game = post(
        harness.auth_addr(),
        "/auth/v1_2",
        "username=newbie&password=old+horse+1",
    )
    .await;
    assert_eq!(game.status, 200);
}

async fn switch_mode(harness: &Harness, mode: libretrv_admin::SignupMode) {
    let params = libretrv_admin::AuthSignupParams {
        mode: Some(mode),
        approval: Some(false),
        web: None,
    };
    let request = libretrv_admin::Request::AuthSignup(params);
    let _: libretrv_admin::results::AuthStatus =
        harness.admin().await.call_as(&request).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_is_made_in_the_launcher() {
    let (harness, mut mail) = with_newbie_and_mail().await;
    switch(&harness, libretrv_admin::SignupMode::Open, false).await;
    let (status, refused) = launcher(&harness, "/launcher/join", &sign_up("", "Newbie")).await;
    assert_eq!(
        (status, &refused["field"]),
        (400, &"login".into()),
        "{refused}"
    );
    let (status, asked) = launcher(&harness, "/launcher/join", &sign_up("", "Anna")).await;
    assert_eq!(status, 200, "{asked}");
    let code = mail.next().await.code().unwrap().to_owned();
    let wait = asked["wait"].as_str().unwrap();
    let typed = |code: &str| format!("wait={wait}&code={code}");
    let (_, refused) = launcher(&harness, "/launcher/join/code", &typed("abcdef")).await;
    assert_eq!(refused["field"], "code");
    let (status, made) = launcher(&harness, "/launcher/join/code", &typed(&code)).await;
    assert_eq!((status, &made["waits"]), (200, &false.into()), "{made}");
    let form = "username=Anna&password=correct+horse";
    let (status, entered) = launcher(&harness, "/launcher/signin", form).await;
    assert_eq!((status, &entered["shown"]), (200, &"Anna".into()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_email_address_signs_in_too() {
    let harness = on_network().await;
    let mut store = Store::open(&harness.db_path).unwrap();
    store
        .auth()
        .set_email(Actor::server(), AccountId(1), "newbie@example.org")
        .unwrap();
    switch_network(&harness, false).await;
    for (who, right) in [
        ("Newbie%40Example.org", 200),
        ("newbie", 200),
        ("other%40example.org", 401),
    ] {
        let form = format!("username={who}&password=old+horse+1");
        let (status, signed) = launcher(&harness, "/launcher/signin", &form).await;
        assert_eq!(status, right, "{who}: {signed}");
        if right == 200 {
            assert_eq!(signed["name"], "Newbie");
        }
    }
    drop(Browser::signed_in(harness.auth_addr(), "newbie%40example.org", "old+horse+1").await);
}
