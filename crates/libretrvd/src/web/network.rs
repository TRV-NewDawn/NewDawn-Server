//! Players with an account on the Network (`network_accounts`). The launcher shows a pass that the
//! Network made for this server alone. A player who is new here gets a claim, and with it either a
//! new account or the one they have here already.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use libretrv_admin::http::{Request, Response};
use libretrv_store::auth::{AuthRefusal, Login, SignUp, SignedUp, digest};
use libretrv_store::{AccountId, Actor, StoreError};
use serde_json::json;
use time::OffsetDateTime;
use tokio::time::Instant;
use tracing::info;

use super::account::{self, turned_off};
use super::form::Form;
use super::launcher::{self, CODE, second_step};
use super::page;
use super::session::new_token;
use super::{Web, devices, failed, refused_for};
use crate::identity::{self, SignUpError, Verdict, codes};
use crate::net::{PerAddress, lock};
use crate::network::Trouble;
use crate::server::Shared;
use crate::texts::t;

/// How long a player has to choose an account, and most who choose at once.
const LASTS: Duration = Duration::from_secs(10 * 60);
const MOST: usize = 1000;

/// Passes from one address a minute.
const PER_MINUTE: usize = 20;

/// What a pass begins with where the account page asks for the password.
pub(super) const PASS: &str = "network-pass:";

pub(super) const ENTER: &str = "/enter";
/// How long the launcher's way into the website stays open.
const DOOR_LASTS: Duration = Duration::from_secs(120);

/// A way into the website for one browser.
struct Door {
    account: AccountId,
    at: Instant,
}

struct Claim {
    player: String,
    at: Instant,
}

/// Players whom the Network named and who have no account here yet. A restart forgets them.
pub(super) struct Claims {
    waiting: Mutex<HashMap<[u8; 32], Claim>>,
    doors: Mutex<HashMap<[u8; 32], Door>>,
    asked: PerAddress,
}

impl Claims {
    pub(super) fn new() -> Self {
        Self {
            waiting: Mutex::default(),
            doors: Mutex::default(),
            asked: PerAddress::new(Duration::from_secs(60), PER_MINUTE),
        }
    }

    fn start(&self, player: String, now: Instant) -> Option<String> {
        let token = new_token().ok()?.to_string();
        let mut waiting = lock(&self.waiting);
        waiting.retain(|_, claim| now.duration_since(claim.at) < LASTS);
        if waiting.len() >= MOST {
            return None;
        }
        waiting.insert(digest(&token), Claim { player, at: now });
        Some(token)
    }

    fn player(&self, token: &str, now: Instant) -> Option<String> {
        let waiting = lock(&self.waiting);
        let claim = waiting.get(&digest(token))?;
        (now.duration_since(claim.at) < LASTS).then(|| claim.player.clone())
    }

    fn end(&self, token: &str) {
        lock(&self.waiting).remove(&digest(token));
    }
}

pub(super) fn on(shared: &Shared) -> bool {
    shared.plays_by_network()
}

type Refused = (u16, &'static str);

pub(super) enum Known {
    Player(Box<Login>),
    /// The Network's player has no account here.
    New(String),
}

/// Whose `pass` it is.
pub(super) async fn known(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    pass: &str,
) -> Result<Known, Refused> {
    let now = Instant::now();
    if web.network.asked.full(client, now) {
        return Err((429, t!("wrong.too_many_requests")));
    }
    web.network.asked.note(client, now);
    let player = crate::network::player(shared, pass).await;
    let player = player.map_err(|trouble| match trouble {
        Trouble::Refused(..) => (401, t!("network.not_you")),
        Trouble::Silent => (503, t!("network.silent")),
    })?;
    let of = player.clone();
    let read = shared
        .store
        .call(move |store| store.auth().by_network(&of))
        .await;
    match read {
        Ok(Ok(Some(account))) => Ok(Known::Player(Box::new(login_of(shared, account).await?))),
        Ok(Ok(None)) => Ok(Known::New(player)),
        _ => Err((503, t!("why.server_failed"))),
    }
}

/// The login of `account`, which its player proved.
async fn login_of(shared: &Shared, account: AccountId) -> Result<Login, Refused> {
    let now = OffsetDateTime::now_utc();
    let read = shared
        .store
        .call(move |store| {
            let login = store.auth().login_of(account)?;
            identity::conclude(store, login, true, now)
        })
        .await;
    match read {
        Ok(Ok(Verdict::Accepted(login))) => Ok(login),
        Ok(Ok(_)) => Err((403, turned_off())),
        _ => Err((503, t!("why.server_failed"))),
    }
}

async fn enter(shared: &Arc<Shared>, client: IpAddr, login: &Login) -> Response {
    devices::signed_in(shared, login, client, None, devices::LAUNCHER).await;
    info!(account = %login.account, "launcher: signed in with a Network account");
    launcher::answer(shared, client, login, None).await
}

/// `POST /launcher/network`: `pass`. A player who is new here is answered with a `claim`, and with
/// `new` when they may have a new account: `open`, or `invite` when it takes a code.
pub(super) async fn sign_in(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    form: &Form,
) -> Response {
    let player = match known(shared, web, client, form.text("pass")).await {
        Ok(Known::Player(login)) => return enter(shared, client, &login).await,
        Ok(Known::New(player)) => player,
        Err((status, why)) => return Response::text(status, why),
    };
    let Some(claim) = web.network.start(player, Instant::now()) else {
        return Response::text(503, t!("why.server_failed"));
    };
    let rules = shared.sign_up_rules();
    let new = match rules.admission().invites {
        true if rules.open() => Some("open"),
        true => Some("invite"),
        false => None,
    };
    Response::json(202, &json!({ "claim": claim, "new": new }))
}

fn start_again() -> Response {
    Response::text(410, t!("network.start_again"))
}

/// `POST /launcher/network/new`: `claim`, and `code` with an invite. The account has a login name
/// and a password that nobody knows; the game asks for the In-Game Name.
pub(super) async fn make(shared: &Arc<Shared>, web: &Web, client: IpAddr, form: &Form) -> Response {
    let (claim, now) = (form.text("claim"), Instant::now());
    let Some(player) = web.network.player(claim, now) else {
        return start_again();
    };
    let rules = shared.sign_up_rules();
    let admission = rules.admission();
    if !admission.invites {
        return Response::text(403, t!("why.sign_ups_closed"));
    }
    if web.sign_ups.full(client, now) {
        return Response::text(429, t!("why.too_many_sign_ups"));
    }
    let typed = form.text("code").trim();
    let code = match typed.is_empty() {
        true => None,
        false => match codes::digest(typed) {
            Some(code) => Some(code),
            None => return Response::text(400, t!("why.code_form")),
        },
    };
    web.sign_ups.note(client, now);
    let (Ok(name), Ok(password)) = (new_token(), new_token()) else {
        return failed();
    };
    let Some(hash) = web.hash(&password).await else {
        return failed();
    };
    let name = format!("nw_{}", &name[..16]);
    let made = shared
        .store
        .call(move |store| {
            let at = OffsetDateTime::now_utc();
            if store.auth().by_network(&player)?.is_some() {
                return Err(StoreError::Auth(AuthRefusal::Lapsed));
            }
            if let Some(code) = &code
                && !store.auth().is_live_invite(code, at)?
            {
                return Err(StoreError::Auth(AuthRefusal::CodeRefused));
            }
            let sign_up = SignUp {
                login_name: &name,
                player_name: None,
                password_hash: &hash,
                code,
                email: None,
                admission,
            };
            let made = store.auth().sign_up(Actor::server(), &sign_up)?;
            store.auth().connect_network(made.account(), &player, at)?;
            Ok(made)
        })
        .await;
    let made: SignedUp = match made {
        Ok(Ok(made)) => made,
        Ok(Err(StoreError::Auth(why))) => {
            return Response::text(400, refused_for(&SignUpError::Refused(why)));
        }
        _ => return failed(),
    };
    web.network.end(claim);
    let account = made.account();
    info!(%account, "an account was made for a player of the Network");
    super::language::keep(shared, account).await;
    match login_of(shared, account).await {
        Ok(login) => enter(shared, client, &login).await,
        Err((status, why)) => Response::text(status, why),
    }
}

/// `POST /launcher/network/connect`: `claim`, and the sign-in of the account the player has here:
/// `username`, `password` and the second step's `code`, or the `token` of a kept one.
pub(super) async fn connect(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    form: &Form,
) -> Response {
    let claim = form.text("claim");
    let Some(player) = web.network.player(claim, Instant::now()) else {
        return start_again();
    };
    let token = form.text("token");
    // Who knows the password may give the account to another Network account than it has.
    let moves = token.is_empty();
    let login = if moves {
        let (name, typed) = (form.text("username").trim(), form.text("password"));
        let login = match account::proven(shared, web, client, "network", name, typed).await {
            Ok(login) if login.is_provisional() => {
                return Response::text(403, t!("network.finish_first"));
            }
            Ok(login) => login,
            Err((status, _, why)) => return Response::text(status, why),
        };
        match second_step(shared, &login, form).await {
            None => login,
            Some(Ok(asks)) => {
                return Response::text(asks.status, asks.why).with_header(CODE, asks.from);
            }
            Some(Err(_)) => return failed(),
        }
    } else {
        let (token, now) = (digest(token), OffsetDateTime::now_utc());
        let read = shared
            .store
            .call(move |store| store.auth().kept_sign_in(&token, now));
        let account = match read.await {
            Ok(Ok(Some(account))) => account,
            Ok(Ok(None)) => return Response::text(401, t!("why.no_match")),
            _ => return failed(),
        };
        match login_of(shared, account).await {
            Ok(login) => login,
            Err((status, why)) => return Response::text(status, why),
        }
    };
    let account = login.account;
    let done = shared
        .store
        .call(move |store| {
            let now = OffsetDateTime::now_utc();
            if moves {
                store.auth().disconnect_network(Actor::server(), account)?;
            }
            store.auth().connect_network(account, &player, now)
        })
        .await;
    match done {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => return Response::text(409, t!("network.taken")),
        _ => return failed(),
    }
    web.network.end(claim);
    info!(%account, "an account was connected to a player of the Network");
    enter(shared, client, &login).await
}

/// `POST /launcher/account/web`: where the launcher's player opens the website signed in, for the
/// sign-in there is closed.
pub(super) fn open_site(shared: &Shared, web: &Web, account: AccountId) -> Response {
    let (Some(site), Ok(key)) = (shared.auth.public_url.as_deref(), new_token()) else {
        return failed();
    };
    let now = Instant::now();
    let mut doors = lock(&web.network.doors);
    doors.retain(|_, door| now.duration_since(door.at) < DOOR_LASTS);
    if doors.len() >= MOST {
        return failed();
    }
    doors.insert(digest(&key), Door { account, at: now });
    let open = format!("{}{ENTER}?key={}", site.trim_end_matches('/'), *key);
    Response::json(200, &json!({ "outcome": "done", "open": open }))
}

/// `GET /enter?key=`: asks first, since anyone can send somebody a link of their own.
pub(super) async fn ask_to_enter(shared: &Shared, web: &Web, query: Option<&str>) -> Response {
    let query = Form::parse(query.unwrap_or_default().as_bytes());
    let key = query.text("key");
    let now = Instant::now();
    let door = lock(&web.network.doors)
        .get(&digest(key))
        .filter(|door| now.duration_since(door.at) < DOOR_LASTS)
        .map(|door| door.account);
    let Some(account) = door else {
        return page::closed_page(410, t!("network.start_again"));
    };
    let read = shared
        .store
        .call(move |store| store.accounts().get(account))
        .await;
    match read {
        Ok(Ok(Some(account))) => page::enter_page(account.display_name.as_deref(), key),
        _ => failed(),
    }
}

/// `POST /enter`: signs the browser in, once.
pub(super) async fn enter_site(
    shared: &Shared,
    web: &Web,
    client: IpAddr,
    request: &Request,
) -> Response {
    let form = Form::parse(&request.body);
    let door = lock(&web.network.doors).remove(&digest(form.text("key")));
    let Some(door) = door.filter(|door| door.at.elapsed() < DOOR_LASTS) else {
        return page::closed_page(410, t!("network.start_again"));
    };
    match login_of(shared, door.account).await {
        Ok(login) => account::enter(shared, client, request, &login, None).await,
        Err((status, why)) => page::closed_page(status, why),
    }
}
