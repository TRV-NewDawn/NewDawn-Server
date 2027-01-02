//! Players with an account on the Network (`network_accounts`). The launcher shows a pass that the
//! Network made for this server alone. A player who is new here gets a claim, and with it either a
//! new account or the one they have here already.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use libretrv_admin::Feature;
use libretrv_admin::http::{Request, Response};
use libretrv_store::auth::{AuthRefusal, Login, SignUp, SignedUp, digest};
use libretrv_store::network_players::{Character, Connected};
use libretrv_store::{AccountId, Actor, StoreError};
use serde_json::json;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::time::Instant;
use tracing::info;

use super::account::{self, turned_off};
use super::form::Form;
use super::free::{self, Kind};
use super::launcher::{self, CODE, second_step};
use super::page;
use super::session::new_token;
use super::{Web, devices, failed, launcher_account, name_refused, refused_for};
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

/// The header of a refusal that says that the player is banned here.
const BANNED: &str = "X-LibreTRV-Banned";

/// The header of a refusal that names the field at fault.
const FIELD: &str = "X-LibreTRV-Field";

/// A player of the Network, and what they have here.
pub(super) struct Player {
    id: String,
    /// Their accounts, the first one at the front.
    characters: Vec<Character>,
    banned: bool,
}

impl Player {
    /// The character with the login name `name`; the first one without a name.
    fn character(&self, name: &str) -> Option<&Character> {
        match name {
            "" => self.characters.first(),
            name => self.characters.iter().find(|one| one.login_name == name),
        }
    }

    pub(super) fn has(&self, account: AccountId) -> bool {
        self.characters.iter().any(|one| one.account == account)
    }

    /// Their accounts and the login names of these.
    pub(super) fn accounts(&self) -> Vec<(AccountId, String)> {
        let all = self.characters.iter();
        all.map(|one| (one.account, one.login_name.clone()))
            .collect()
    }

    /// The sign-in of the character that `form` names; `None` when there is none.
    pub(super) async fn login(
        &self,
        shared: &Shared,
        form: &Form,
    ) -> Option<Result<Login, Refused>> {
        let account = self.character(form.text("character").trim())?.account;
        Some(login_of(shared, account).await)
    }
}

fn banned() -> Response {
    Response::text(403, t!("network.banned")).with_header(BANNED, "1")
}

/// Whose `pass` it is.
pub(super) async fn known(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    pass: &str,
) -> Result<Player, Refused> {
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
    read(shared, player)
        .await
        .ok_or((503, t!("why.server_failed")))
}

/// What the Network's player `id` has here; `None` when the store failed.
async fn read(shared: &Shared, id: String) -> Option<Player> {
    let read = shared.store.call(move |store| {
        let auth = store.auth();
        Ok::<_, StoreError>(Player {
            characters: auth.characters(&id)?,
            banned: auth.is_player_banned(&id, OffsetDateTime::now_utc())?,
            id,
        })
    });
    read.await.ok()?.ok()
}

/// How many characters a player of the Network may have here.
fn most(shared: &Shared) -> u32 {
    let kept = shared.network.kept();
    kept.map_or(1, |kept| kept.characters())
}

/// The mark of the launcher's PC in `form`, where the owner wants it: a hash that the launcher made
/// for this server alone.
fn pc(shared: &Shared, form: &Form) -> Option<String> {
    let pc = form.text("pc");
    let fits = pc.len() == 64
        && pc
            .bytes()
            .all(|one| matches!(one, b'0'..=b'9' | b'a'..=b'f'));
    (fits && shared.feature_on(Feature::OnePlayerPerPc)).then(|| pc.to_owned())
}

/// Whether an account that is none of `own` is in the game on `pc`.
fn another_plays(shared: &Shared, pc: &str, own: &[AccountId]) -> bool {
    let there = shared.network.on_pc(pc).into_iter();
    there
        .filter(|account| !own.contains(account))
        .any(|account| shared.registry.of_account(account).is_some())
}

/// Whether `account` is kept out of the game, as its player has as many other characters in it as
/// may play at once, or another player is in it on the same PC.
pub(crate) async fn kept_out(shared: &Shared, account: AccountId) -> bool {
    let Some(kept) = shared.network.kept().filter(|_| on(shared)) else {
        return false;
    };
    let pc = shared.network.pc_of(account);
    let pc = pc.filter(|_| shared.feature_on(Feature::OnePlayerPerPc));
    let read = shared
        .store
        .call(move |store| store.auth().other_characters(account))
        .await;
    let Ok(Ok(mut own)) = read else { return false };
    let most = if kept.together() {
        kept.characters() as usize
    } else {
        1
    };
    let plays = |other: &&AccountId| shared.registry.of_account(**other).is_some();
    if own.iter().filter(plays).count() >= most {
        return true;
    }
    own.push(account);
    pc.is_some_and(|pc| another_plays(shared, &pc, &own))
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

/// Starts the game of `login`. The answer lists all `characters` of the player too.
async fn enter(
    shared: &Arc<Shared>,
    client: IpAddr,
    login: &Login,
    id: String,
    pc: Option<String>,
) -> Response {
    if let Some(pc) = pc {
        shared.network.came_from(login.account, &pc);
        crate::moderation::logged_in_on(shared, login.account, pc).await;
    }
    if kept_out(shared, login.account).await {
        return Response::text(409, t!("network.one_at_a_time"));
    }
    devices::signed_in(shared, login, client, None, devices::LAUNCHER).await;
    info!(account = %login.account, "launcher: signed in with a Network account");
    let mut answer = match launcher::entered(shared, client, login, None).await {
        Ok(answer) => answer,
        Err(refused) => return refused,
    };
    let Some(player) = read(shared, id).await else {
        return failed();
    };
    let characters = player.characters.iter();
    let characters = characters.map(|one| json!({ "name": one.login_name, "shown": one.shown }));
    answer["characters"] = characters.collect();
    Response::json(200, &answer)
}

/// `POST /launcher/network`: `pass`, and the login name of a `character` or the first one plays.
/// A player who is new here, or who asks for another character with `new=1`, is answered with a
/// `claim`, and with `new` when they may have a new account: `open`, or `invite` when it takes a
/// code. `names` says that the launcher may send the In-Game Name of the new account. `pc` is the
/// mark of the PC, on which the characters of one player alone may be in the game.
pub(super) async fn sign_in(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    form: &Form,
) -> Response {
    let player = match known(shared, web, client, form.text("pass")).await {
        Ok(player) if player.banned => return banned(),
        Ok(player) => player,
        Err((status, why)) => return Response::text(status, why),
    };
    let pc = pc(shared, form);
    let own: Vec<_> = player.characters.iter().map(|one| one.account).collect();
    if (pc.as_deref()).is_some_and(|pc| another_plays(shared, pc, &own)) {
        return Response::text(409, t!("network.other_account"));
    }
    if !player.characters.is_empty() && form.text("new") != "1" {
        return match player.login(shared, form).await {
            Some(Ok(login)) => enter(shared, client, &login, player.id, pc).await,
            Some(Err((status, why))) => Response::text(status, why),
            None => Response::text(404, t!("network.not_yours")),
        };
    }
    if player.characters.len() >= most(shared) as usize {
        return Response::text(409, t!("network.full"));
    }
    let Some(claim) = web.network.start(player.id, Instant::now()) else {
        return Response::text(503, t!("why.server_failed"));
    };
    let rules = shared.sign_up_rules();
    let new = match rules.admission().invites {
        true if rules.open() => Some("open"),
        true => Some("invite"),
        false => None,
    };
    Response::json(202, &json!({ "claim": claim, "new": new, "names": true }))
}

/// `POST /launcher/network/ban`: whether the player of the `pass` is banned here, with what an
/// admin wrote for them and when it `ends`; without that it is for good.
pub(super) async fn ban(shared: &Arc<Shared>, web: &Web, client: IpAddr, form: &Form) -> Response {
    let player = match known(shared, web, client, form.text("pass")).await {
        Ok(player) => player,
        Err((status, why)) => return Response::text(status, why),
    };
    let now = OffsetDateTime::now_utc();
    let read = shared
        .store
        .call(move |store| store.auth().player_ban(&player.id, now));
    let Ok(Ok(ban)) = read.await else {
        return failed();
    };
    let ends = ban.as_ref().and_then(|ban| ban.ends_at);
    let ends = ends.and_then(|ends| ends.format(&Rfc3339).ok());
    let told = ban.as_ref().and_then(|ban| ban.told.as_deref());
    Response::json(
        200,
        &json!({ "banned": ban.is_some(), "told": told, "ends": ends }),
    )
}

/// `POST /launcher/network/characters`: each character of the player of the `pass`, with its
/// In-Game Name and what it has reached here.
pub(super) async fn characters(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    form: &Form,
) -> Response {
    match known(shared, web, client, form.text("pass")).await {
        Ok(player) => {
            let mut all = launcher_account::figures(shared, &player.accounts()).await;
            for (told, one) in all.iter_mut().zip(&player.characters) {
                told["shown"] = json!(one.shown);
            }
            Response::json(200, &json!({ "characters": all }))
        }
        Err((status, why)) => Response::text(status, why),
    }
}

fn start_again() -> Response {
    Response::text(410, t!("network.start_again"))
}

fn wrong_name(why: impl Into<String>) -> Response {
    Response::text(400, why.into()).with_header(FIELD, "name")
}

/// `POST /launcher/network/free`: whether the player of the `claim` can have the In-Game Name
/// `name`, with `why` not and `others` that are free.
pub(super) async fn free(shared: &Arc<Shared>, web: &Web, client: IpAddr, form: &Form) -> Response {
    let claim = form.text("claim");
    if web.network.player(claim, Instant::now()).is_none() {
        return start_again();
    }
    match free::about(shared, web, client, Kind::Player, form.text("name")).await {
        Ok(about) => Response::json(200, &json!(about)),
        Err((status, why)) => Response::text(status, why),
    }
}

/// `POST /launcher/network/new`: `claim`, `code` with an invite, and the In-Game Name `name`, which
/// the game asks for when it is missing. The account has a login name and a password that nobody
/// knows.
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
    let shown = form.text("name").trim().to_owned();
    let shown = (!shown.is_empty()).then_some(shown);
    if let Some(why) = shown.as_deref().and_then(|name| Kind::Player.refuses(name)) {
        return wrong_name(why);
    }
    web.sign_ups.note(client, now);
    let (Ok(name), Ok(password)) = (new_token(), new_token()) else {
        return failed();
    };
    let Some(hash) = web.hash(&password).await else {
        return failed();
    };
    let name = format!("nw_{}", &name[..16]);
    let most = most(shared);
    let id = player.clone();
    let made = shared
        .store
        .call(move |store| {
            let at = OffsetDateTime::now_utc();
            if store.auth().is_player_banned(&player, at)? {
                return Ok(Err(Connected::Banned));
            }
            if store.auth().characters(&player)?.len() >= most as usize {
                return Ok(Err(Connected::Full));
            }
            if let Some(code) = &code
                && !store.auth().is_live_invite(code, at)?
            {
                return Err(StoreError::Auth(AuthRefusal::CodeRefused));
            }
            let sign_up = SignUp {
                login_name: &name,
                player_name: shown.as_deref(),
                password_hash: &hash,
                code,
                email: None,
                admission,
            };
            let made = store.auth().sign_up(Actor::server(), &sign_up)?;
            (store.auth()).connect_network(made.account(), &player, most, at)?;
            Ok(Ok(made))
        })
        .await;
    let made: SignedUp = match made {
        Ok(Ok(Ok(made))) => made,
        Ok(Ok(Err(why))) => return not_connected(why),
        Ok(Err(StoreError::Auth(AuthRefusal::PlayerName(why)))) => {
            return wrong_name(name_refused(why));
        }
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
        Ok(login) => enter(shared, client, &login, id, pc(shared, form)).await,
        Err((status, why)) => Response::text(status, why),
    }
}

fn not_connected(why: Connected) -> Response {
    match why {
        Connected::Banned => banned(),
        Connected::Full => Response::text(409, t!("network.full")),
        Connected::Taken => Response::text(409, t!("network.taken")),
        Connected::Done => failed(),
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
    let login = if token.is_empty() {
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
    let (most, id) = (most(shared), player.clone());
    let done = shared
        .store
        .call(move |store| {
            let now = OffsetDateTime::now_utc();
            (store.auth()).connect_network(account, &player, most, now)
        })
        .await;
    match done {
        Ok(Ok(Connected::Done)) => {}
        Ok(Ok(why)) => return not_connected(why),
        _ => return failed(),
    }
    web.network.end(claim);
    info!(%account, "an account was connected to a player of the Network");
    enter(shared, client, &login, id, pc(shared, form)).await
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
