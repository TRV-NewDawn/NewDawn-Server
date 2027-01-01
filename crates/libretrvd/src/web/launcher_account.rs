//! The account page for the launcher (`POST /launcher/account/...`): what the web page does, by the
//! same functions, answered as JSON. Its sign-in takes the password and the second step as the web
//! page's does, and lasts as long; the token of a kept sign-in opens nothing here. Each answer has
//! an `outcome` for the launcher and, where there is something to tell the player, a sentence:
//! `said` when it was done, `why` when not.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Instant;

use libretrv_admin::http::{Request, Response};
use libretrv_admin::{ApiScope, Feature};
use libretrv_content::tables::player_metric;
use libretrv_store::AccountId;
use libretrv_store::auth::{Login, digest};
use serde_json::{Value, json};
use time::OffsetDateTime;
use tracing::info;

use super::account::{self, Done, Visitor, turned_off, wrong_password};
use super::devices;
use super::form::Form;
use super::free::{self, Kind};
use super::launcher::{keep, second_step};
use super::network;
use super::page::{self, Notice, Overview, app_address, app_key, rank_name, sanction};
use super::pages::{path_of, title_of};
use super::session::SignedIn;
use super::{Web, sentence};
use crate::admin::Backend;
use crate::server::Shared;
use crate::two_factor::{SettingUp, too_many};

pub(super) const ROOT: &str = "/launcher/account";

/// What ends every kept sign-in of the account.
const ENDS_KEPT: [&str; 3] = ["/password", "/signout-everywhere", "/two-factor/code"];

/// `POST` to [`ROOT`] and the paths under it.
pub(super) async fn answer(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    request: &Request,
) -> Response {
    let form = Form::parse(&request.body);
    let path = (request.path.strip_prefix(ROOT)).unwrap_or_default();
    if path == "/open" {
        return open(shared, web, client, &form).await;
    }
    let Some(session) = (shared.web_sessions).named(form.text("session"), Instant::now()) else {
        return signed_out();
    };
    if path == "/close" {
        shared.web_sessions.end(&session);
        return Response::json(200, &json!({ "outcome": "done", "did": "closed" }));
    }
    let visitor = match account::still(shared, session).await {
        Ok(Some(visitor)) => visitor,
        Ok(None) => return signed_out(),
        Err(_) => return failed(),
    };
    match path {
        "" => match account::view(shared, &visitor).await {
            Some(view) => {
                let account = whole(shared, &view).await;
                Response::json(200, &json!({ "outcome": "done", "account": account }))
            }
            None => failed(),
        },
        "/web" if network::on(shared) => network::open_site(shared, web, visitor.login.account),
        "/name/free" => is_free(shared, web, client, &visitor, form.text("name")).await,
        _ => act(shared, web, client, visitor, path, &form).await,
    }
}

/// Signs in with `username`, `password` and, once an answer asked for it, `code`; or with the
/// Network's `pass`, to the `character` with that login name or the first one.
async fn open(shared: &Arc<Shared>, web: &Web, client: IpAddr, form: &Form) -> Response {
    let pass = form.text("pass");
    if !pass.is_empty() && network::on(shared) {
        return match network::known(shared, web, client, pass).await {
            Ok(player) => match player.login(shared, form).await {
                Some(Ok(login)) => opened(shared, client, login, player.accounts()).await,
                Some(Err((status, why))) => refuse(status, None, why),
                None => refuse(404, None, "Play here once; then your account is here."),
            },
            Err((status, why)) => refuse(status, None, why),
        };
    }
    let (name, typed) = (form.text("username").trim(), form.text("password"));
    let login = match account::proven(shared, web, client, "launcher-account", name, typed).await {
        Ok(login) if login.is_provisional() => {
            return refuse(403, None, "Finish signing up in the game first.");
        }
        Ok(login) => login,
        Err((status, field @ Some("password"), _)) => {
            return refuse(status, field, wrong_password());
        }
        Err((status, field, why)) => return refuse(status, field, why),
    };
    match second_step(shared, &login, form).await {
        None => {}
        Some(Ok(asks)) => {
            let outcome = match asks.status {
                403 => "code_needed",
                status => outcome(status, Some("code"), asks.why),
            };
            let asks_for =
                json!({ "outcome": outcome, "field": "code", "why": asks.why, "from": asks.from });
            return Response::json(asks.status, &asks_for);
        }
        Some(Err(_)) => return failed(),
    }
    opened(shared, client, login, Vec::new()).await
}

/// Opens the page of `login`, and tells what each of the player's `characters` has reached.
async fn opened(
    shared: &Arc<Shared>,
    client: IpAddr,
    login: Login,
    characters: Vec<(AccountId, String)>,
) -> Response {
    let device_since = devices::signed_in(shared, &login, client, None, devices::LAUNCHER).await;
    let from = SignedIn {
        launcher: true,
        name: devices::ACCOUNT_IN_LAUNCHER.to_owned(),
        address: client.to_string(),
        device_since,
    };
    let Ok(token) = (shared.web_sessions).start(&login, from, Instant::now()) else {
        return failed();
    };
    let Some(session) = shared.web_sessions.named(&token, Instant::now()) else {
        return failed();
    };
    info!(account = %login.account, "account page: signed in from the launcher");
    match account::view(shared, &Visitor { session, login }).await {
        Some(view) => {
            let account = whole(shared, &view).await;
            let opened = json!({
                "outcome": "done", "session": token.as_str(), "account": account,
                "characters": figures(shared, &characters).await,
            });
            Response::json(200, &opened)
        }
        None => failed(),
    }
}

/// Does what the web page's form of `path` does. Where that ends the kept sign-ins, a launcher
/// that shows the `token` of one gets another in its place.
async fn act(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    mut visitor: Visitor,
    path: &str,
    form: &Form,
) -> Response {
    let account = visitor.login.account;
    let kept = ENDS_KEPT.contains(&path) && is_kept(shared, account, form.text("token")).await;
    let done = match account::perform(shared, web, client, &visitor, path, form).await {
        Ok(done) => done,
        Err(refused) => return refuse(refused.status, refused.field, &refused.why),
    };
    let mut answer = json!({ "outcome": "done" });
    let mut open = true;
    let did = match done {
        Done::Failed => return failed(),
        Done::Data(data, name) => return account::file(data, &name),
        Done::Said(word) => word,
        Done::Password(token) => {
            let session = token.as_ref().and_then(|token| {
                answer["session"] = token.as_str().into();
                shared.web_sessions.named(token, Instant::now())
            });
            match session {
                Some(session) => visitor.session = session,
                None => open = false,
            }
            "password"
        }
        Done::Mailed => "code-sent",
        Done::SettingUp => "two-factor-begun",
        Done::Codes(codes, turned_on) => {
            answer["codes"] = codes.into();
            if turned_on {
                "two-factor-on"
            } else {
                "recovery"
            }
        }
        Done::Nothing | Done::PasskeyBegun => "nothing",
    };
    answer["did"] = did.into();
    answer["said"] = said(did).into();
    if kept && let Some(token) = keep(shared, &visitor.login).await {
        answer["token"] = token.as_str().into();
    }
    // What was done stays done when it cannot be shown.
    if open && let Some(view) = account::view(shared, &visitor).await {
        if did == "two-factor-begun" {
            answer["setting_up"] = match &view.setting_up {
                Some(SettingUp::App(secret)) => json!({
                    "from": "app",
                    "key": app_key(secret).as_str(),
                    "address": app_address(&view, secret).as_str(),
                }),
                Some(SettingUp::Email(address)) => json!({ "from": "email", "to": address }),
                None => Value::Null,
            };
        }
        answer["account"] = whole(shared, &view).await;
    }
    Response::json(200, &answer)
}

/// Whether `token` is one of a kept sign-in of `account`.
async fn is_kept(shared: &Arc<Shared>, account: AccountId, token: &str) -> bool {
    let (token, now) = (digest(token), OffsetDateTime::now_utc());
    let found = shared
        .store
        .call(move |store| store.auth().kept_sign_in(&token, now))
        .await;
    matches!(found, Ok(Ok(Some(of))) if of == account)
}

/// Whether the visitor may take the In-Game Name `typed`, and free ones like it.
async fn is_free(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    visitor: &Visitor,
    typed: &str,
) -> Response {
    let account = visitor.login.account;
    let read = shared
        .store
        .call(move |store| store.accounts().get(account))
        .await;
    let Ok(Ok(Some(own))) = read else {
        return failed();
    };
    let mut about = match free::about(shared, web, client, Kind::Player, typed).await {
        Ok(about) => about,
        Err((status, why)) => return refuse(status, None, &sentence(why)),
    };
    // Its own name in other letter case is free to it alone.
    let (own, typed) = (own.display_name.unwrap_or_default(), typed.trim());
    if own.eq_ignore_ascii_case(typed) {
        about.why = (own == typed).then(|| "That is your name already.".to_owned());
        about.others.clear();
    }
    let answer = json!({
        "outcome": "done", "free": about.why.is_none(), "why": about.why, "others": about.others,
    });
    Response::json(200, &answer)
}

fn said(did: &str) -> &'static str {
    match did {
        "password" => {
            "Your password is changed, and the game, your browsers, your other launchers and your \
             apps are signed out."
        }
        "everywhere" => {
            "The game, your browsers, your other launchers and your apps are signed out."
        }
        "two-factor-on" => {
            "2FA is on, and your browsers, your other launchers and your apps are signed out."
        }
        "recovery" => "Your old recovery codes no longer work.",
        "code-sent" => "A code is on its way.",
        _ => match account::done(did, true) {
            Notice::Done(text) => text,
            _ => "",
        },
    }
}

fn outcome(status: u16, field: Option<&str>, why: &str) -> &'static str {
    match (status, field) {
        _ if why == turned_off() => "turned_off",
        _ if why == too_many() => "too_many",
        (429, _) => "too_many",
        (401, Some("password")) => "wrong_password",
        (_, Some("code")) => "wrong_code",
        (404, _) => "unknown",
        (409, _) => "restricted",
        (503, _) => "failed",
        _ => "refused",
    }
}

fn refuse(status: u16, field: Option<&str>, why: &str) -> Response {
    let outcome = outcome(status, field, why);
    Response::json(
        status,
        &json!({ "outcome": outcome, "field": field, "why": why }),
    )
}

fn signed_out() -> Response {
    let why = "You were signed out; type your password again.";
    Response::json(401, &json!({ "outcome": "signed_out", "why": why }))
}

fn failed() -> Response {
    refuse(503, None, "The server failed; try again later.")
}

/// What each of `characters`, an account and its login name, has reached; empty when that cannot
/// be read now.
pub(super) async fn figures(
    shared: &Arc<Shared>,
    characters: &[(AccountId, String)],
) -> Vec<Value> {
    let accounts = characters.iter().map(|(account, _)| *account).collect();
    let all = reached(shared, accounts).await.into_iter().zip(characters);
    all.map(|(reached, (_, name))| json!({ "name": name, "reached": reached }))
        .collect()
}

/// What each of `accounts` has reached in the game; empty when that cannot be read now.
async fn reached(shared: &Arc<Shared>, accounts: Vec<AccountId>) -> Vec<Value> {
    if accounts.is_empty() {
        return Vec::new();
    }
    let backend = Backend::new(Arc::clone(shared));
    let read = backend.world(move |store, host| {
        let seconds = player_metric("SecondsLoggedIn");
        let mut all = Vec::new();
        for account in accounts {
            let player = host.api_player(store, account, None)?;
            let counters = store.metrics().load(account)?;
            let wallet = store.wallets().get(account)?;
            let played = counters.iter().find(|(metric, _)| Some(*metric) == seconds);
            let classes = player["classes"].as_array().map_or(&[][..], Vec::as_slice);
            let best = classes
                .iter()
                .max_by_key(|class| (class["power_rank"].as_i64(), class["level"].as_i64()));
            let best = best.map(|class| {
                let name = class["name"].as_str().or_else(|| class["class"].as_str());
                json!({ "name": name, "level": class["level"] })
            });
            all.push(json!({
                "mastery": player["mastery"]["trv"],
                "geode_mastery": player["mastery"]["geode"],
                "battle_mastery": player["mastery"]["battle"],
                "power_rank": player["power_rank"],
                "classes": classes.len(),
                "best_class": best,
                "seconds": played.map_or(0, |(_, seconds)| *seconds),
                "credits": wallet.credits,
                "cubits": wallet.cubits,
            }));
        }
        Ok(all)
    });
    read.await.unwrap_or_default()
}

/// [`told`], with what the account has reached in the game.
async fn whole(shared: &Arc<Shared>, view: &Overview) -> Value {
    let mut account = told(view);
    account["reached"] = reached(shared, vec![view.account])
        .await
        .into_iter()
        .next()
        .into();
    account
}

/// What the page shows, its times in Unix seconds.
fn told(view: &Overview) -> Value {
    let time = |at: Option<OffsetDateTime>| at.map(OffsetDateTime::unix_timestamp);
    let clubs = view.clubs.iter();
    let clubs = clubs.map(|(name, rank)| json!({ "name": name, "rank": rank_name(*rank) }));
    let logins = view.tickets.iter().map(|ticket| {
        json!({
            "made": time(Some(ticket.issued_at)),
            "address": ticket.address,
            "first_used": time(ticket.first_used_at),
            "ends": time(Some(ticket.expires_at)),
        })
    });
    let devices = view.devices.iter().map(|device| {
        json!({
            "device": device.id,
            "kind": device.kind.as_str(),
            "name": device.name,
            "address": device.address,
            "signed_in": time(Some(device.since)),
            "last_used": time(device.used),
            "ends": time(device.ends),
            "here": device.here,
        })
    });
    let listed = view.has(Feature::Devices);
    let history = view.history.iter().map(|event| {
        json!({ "at": time(Some(event.at)), "what": event.kind.as_str(), "says": &*page::says(event) })
    });
    let apps = view.apps.iter().map(|app| {
        let sees = app.scopes.iter();
        let sees = sees.map(|scope| match scope.parse::<ApiScope>() {
            Ok(known) => known.text(),
            Err(_) => scope.as_str(),
        });
        json!({
            "app": app.app,
            "name": app.name,
            "sees": sees.collect::<Vec<_>>(),
            "allowed": time(Some(app.granted_at)),
            "last_used": time(app.used_at),
        })
    });
    let restrictions = view.sanctions.iter();
    let restrictions =
        restrictions.map(|row| json!({ "what": sanction(row), "ends": time(row.ends_at) }));
    let playing = (view.playing.as_ref())
        .map(|playing| json!({ "since": time(Some(playing.since)), "place": playing.place }));
    let two_factor = view.two_factor.as_ref().map(|set| {
        let from = if set.secret.is_some() { "app" } else { "email" };
        json!({ "from": from, "recovery": set.recovery })
    });
    let pages = view.pages.iter();
    let pages = pages.map(|page| json!({ "title": title_of(*page), "path": path_of(*page) }));
    json!({
        "number": view.account.0,
        "login_name": view.login_name,
        "name": view.name,
        "called": view.called(),
        "next_rename": time(view.next_rename),
        "approved": view.approved,
        "restrictions": restrictions.collect::<Vec<_>>(),
        "deleted_at": time(view.erased_at),
        "member_since": time(Some(view.member_since)),
        "last_login": time(view.last_login),
        "playing": playing,
        "mastery": view.mastery,
        "credits": view.credits,
        "cubits": view.cubits,
        "clubs": clubs.collect::<Vec<_>>(),
        "logins": logins.collect::<Vec<_>>(),
        "devices": listed.then(|| devices.collect::<Vec<_>>()),
        "history": listed.then(|| history.collect::<Vec<_>>()),
        "mails": view.mails,
        "email": view.email,
        "on_network": view.on_network,
        "proving": view.proving,
        "two_factor_on": view.two_factor_on,
        "two_factor": two_factor,
        "public_profile": view.shows.profile,
        "off_boards": view.shows.off_boards,
        "on_maps": view.shows.on_maps,
        "apps": apps.collect::<Vec<_>>(),
        "pages": pages.collect::<Vec<_>>(),
        "features": view.features,
    })
}
