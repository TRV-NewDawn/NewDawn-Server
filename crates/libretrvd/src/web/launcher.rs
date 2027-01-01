//! What the LibreTRV launcher asks trvd: the server's details (`/launcher.json`), whose `account`
//! says that it has the account page too (`launcher_account`), and a player's sign-in, whose ticket it hands to the game. A launcher told to keep the sign-in gets a token
//! of its own for later ones; trvd keeps the token's digest alone.

use std::net::IpAddr;
use std::sync::Arc;

use libretrv_admin::Feature;
use libretrv_admin::http::Response;
use libretrv_store::auth::{Login, digest};
use serde::Serialize;
use serde_json::json;
use time::OffsetDateTime;
use tracing::info;
use zeroize::Zeroizing;

use super::form::Form;
use super::t;
use super::{Web, account, devices, failed, make_ticket};
use crate::config::{AuthMode, Config, KeyExchangeMode};
use crate::identity::{self, Verdict, kit};
use crate::server::Shared;
use crate::token::fill_random;
use crate::two_factor::{Method, StoreFailed};

/// What `/launcher.json` says for as long as trvd runs.
#[derive(Clone, Debug, Serialize)]
pub struct Details {
    name: String,
    login: String,
    game: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    public_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    files: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client: Option<String>,
    build: String,
}

impl Details {
    /// The details of `config`, playing `build`; `None` when the launcher has no way in: logins
    /// left to Glyph, or no public address of the login endpoint.
    pub(crate) fn of(config: &Config, build: &str) -> Option<Self> {
        if config.auth.mode != AuthMode::Libre {
            return None;
        }
        let (login, game) = kit::addresses(config).ok()?;
        let key = config.auth.secrets_dir.join(kit::KX_PUBLIC_FILE);
        let exchange = config.auth.key_exchange != KeyExchangeMode::Off;
        Some(Self {
            name: config.launcher.name.clone(),
            login,
            game,
            public_key: exchange
                .then(|| std::fs::read_to_string(key).ok())
                .flatten(),
            files: config.launcher.files.clone(),
            client: config.launcher.client.clone(),
            build: build.to_owned(),
        })
    }

    /// Where the file host lists the files of the build played here (docs/cdn.md).
    pub(crate) fn file_list(&self) -> Option<String> {
        let files = self.files.as_ref()?;
        Some(format!("{files}/builds/{}.json", self.build))
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn login(&self) -> &str {
        &self.login
    }

    pub(crate) fn game(&self) -> &str {
        &self.game
    }

    pub(crate) fn build(&self) -> &str {
        &self.build
    }

    /// Whether the launcher downloads the game.
    pub(crate) fn has_files(&self) -> bool {
        self.files.is_some()
    }
}

/// trvd's version, and the start of the commit it was built from: `0.1.0+cfb31f70`.
fn version_text(commit: Option<String>) -> String {
    let version = env!("CARGO_PKG_VERSION");
    match commit {
        Some(commit) => format!("{version}+{commit:.8}"),
        None => version.to_owned(),
    }
}

pub(crate) fn version_now() -> String {
    version_text(crate::telemetry::built_from())
}

/// The colours that the launcher takes for this server, if an admin picked any.
pub(crate) fn colours(shared: &Shared) -> Option<serde_json::Value> {
    let on = shared.feature_on(Feature::LauncherColours);
    let [accent, main] = shared.moderation.site().launcher_colours.filter(|_| on)?;
    Some(json!({ "accent": accent, "main": main }))
}

/// How many posts of the site's news the launcher is told of.
const NEWS: usize = 5;

/// `GET /launcher.json`, for one of `open` launchers.
pub(super) fn details(shared: &Shared, open: Option<usize>) -> Response {
    let Some(details) = &shared.launcher else {
        return Response::text(404, "this server has no launcher");
    };
    let Ok(mut answer) = serde_json::to_value(details) else {
        return failed();
    };
    answer["account"] = shared.feature_on(Feature::LauncherAccount).into();
    answer["bug_reports"] = shared.feature_on(Feature::BugReports).into();
    if let Some(open) = open {
        answer["launchers"] = open.into();
    }
    let site = shared.moderation.site();
    if shared.feature_on(Feature::ModBans)
        && !site.banned_mods.is_empty()
        && let Ok(banned) = serde_json::to_value(&*site.banned_mods)
    {
        answer["banned_mods"] = banned;
    }
    let joins = shared.web_joins() && shared.sign_up_rules().admission().invites;
    let join = joins.then(|| format!("{}/join", details.login));
    if joins && shared.feature_on(Feature::LauncherSignUp) {
        answer["join"] = match shared.sign_up_rules().open() {
            true => "open",
            false => "invite",
        }
        .into();
    }
    let network = shared.network.kept().filter(|_| super::network::on(shared));
    if let Some(kept) = &network {
        answer["characters"] = kept.characters().into();
        if shared.feature_on(Feature::OnePlayerPerPc) {
            answer["one_player_per_pc"] = true.into();
        }
    }
    let network = network.map(|kept| kept.address().to_owned());
    let api = shared.api_on().then(|| details.login.clone());
    let version = shared.feature_on(Feature::ServerVersion);
    let version = version.then(version_now);
    let theme = (shared.feature_on(Feature::Themes)).then(|| super::looks::theme(shared));
    let next = site.next_build.filter(|next| *next != details.build);
    for (name, value) in [
        ("api", api),
        ("notice", site.notice),
        ("banner", site.banner),
        ("banner_link", site.banner_link),
        ("sign_up", join),
        ("network", network),
        ("discord_app", site.discord_app),
        ("next_build", next),
        ("version", version),
        ("theme", theme.map(str::to_owned)),
    ] {
        if let Some(value) = value {
            answer[name] = value.into();
        }
    }
    if let Some(colours) = colours(shared) {
        answer["colours"] = colours;
    }
    let shown = super::open::shown(shared, "/news");
    let news = site.news.iter().filter(|_| shown).take(NEWS).map(|post| {
        json!({
            "title": post.title,
            "kind": post.kind,
            "posted_at": post.posted_at,
            "url": format!("{}/news/{}", details.login, post.number),
        })
    });
    let news: Vec<_> = news.collect();
    if !news.is_empty() {
        answer["news"] = news.into();
    }
    let goals = super::open::goals::for_launcher(shared, &details.login);
    if !goals.is_empty() {
        answer["goals"] = goals.into();
    }
    Response::json(200, &answer)
}

/// The header of an answer that asks for the account's second step: `app` or `email`.
pub(super) const CODE: &str = "X-LibreTRV-Code";

/// The header of a refusal that ends a kept sign-in, which an answer from something in between lacks.
const ENDED: &str = "X-LibreTRV-Ended";

/// What asks a sign-in for its second step, or takes no other code for now.
pub(super) struct Asks {
    pub(super) status: u16,
    pub(super) why: &'static str,
    /// Where the code comes from: `app` or `email`.
    pub(super) from: &'static str,
}

/// `None` once the second step of `login` is proven by `form`'s `code`, or when there is none.
pub(super) async fn second_step(
    shared: &Shared,
    login: &Login,
    form: &Form,
) -> Option<Result<Asks, StoreFailed>> {
    let account = login.account;
    let method = match shared.second_step(account).await {
        Ok(method) => method,
        Err(failed) => return Some(Err(failed)),
    };
    let method = method?;
    let typed = form.text("code");
    let (status, why) = if typed.is_empty() {
        match &method {
            Method::App => (403, "Type the code from your authenticator app."),
            Method::Email(address) => match shared.mail_second_step(account, address).await {
                Ok(()) => (403, "Type the code that we mailed to you."),
                Err(why) => (403, why),
            },
        }
    } else {
        match shared.check_second_step(account, typed).await {
            Ok(()) => return None,
            Err(why) => (401, why),
        }
    };
    let from = match method {
        Method::App => "app",
        Method::Email(_) => "email",
    };
    Some(Ok(Asks { status, why, from }))
}

/// `POST /launcher/signin`: `username` and `password`, `keep=1` for a token, and `code` once an
/// answer asked for one ([`CODE`]).
pub(super) async fn sign_in(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    form: &Form,
) -> Response {
    if super::network::on(shared) {
        return Response::text(403, t!("network.only"));
    }
    let (name, typed) = (form.text("username").trim(), form.text("password"));
    let login = match account::proven(shared, web, client, "launcher", name, typed).await {
        Ok(login) => login,
        Err((status, _, why)) => return Response::text(status, why),
    };
    match second_step(shared, &login, form).await {
        None => {}
        Some(Ok(asks)) => {
            return Response::text(asks.status, asks.why).with_header(CODE, asks.from);
        }
        Some(Err(_)) => return failed(),
    }
    let token = if form.text("keep") == "1" && !login.is_provisional() {
        match keep(shared, &login).await {
            Some(token) => Some(token),
            None => return failed(),
        }
    } else {
        None
    };
    devices::signed_in(shared, &login, client, None, devices::LAUNCHER).await;
    info!(account = %login.account, kept = token.is_some(), "launcher: signed in");
    answer(shared, client, &login, token).await
}

/// `POST /launcher/resume`: the `token` of a kept sign-in.
pub(super) async fn resume(shared: &Arc<Shared>, client: IpAddr, form: &Form) -> Response {
    // The token stays: it connects the account to one of the Network.
    if super::network::on(shared) {
        return Response::text(403, t!("network.only"));
    }
    let (token, now) = (digest(form.text("token")), OffsetDateTime::now_utc());
    let found = shared
        .store
        .call(move |store| {
            let Some(account) = store.auth().kept_sign_in(&token, now)? else {
                return Ok(Verdict::Refused);
            };
            let login = store.auth().login_of(account)?;
            identity::conclude(store, login, true, now)
        })
        .await;
    match found {
        Ok(Ok(Verdict::Accepted(login))) => {
            info!(account = %login.account, "launcher: a kept sign-in used");
            answer(shared, client, &login, None).await
        }
        Ok(Ok(Verdict::NotAuthorized { .. })) => {
            Response::text(403, account::turned_off()).with_header(ENDED, "1")
        }
        Ok(Ok(_)) => Response::text(401, "Sign in again.").with_header(ENDED, "1"),
        _ => failed(),
    }
}

/// `POST /launcher/signout`: forgets the `token` of a kept sign-in.
pub(super) async fn sign_out(shared: &Arc<Shared>, form: &Form) -> Response {
    let token = digest(form.text("token"));
    let ended = shared
        .store
        .call(move |store| store.auth().end_kept_sign_in(&token))
        .await;
    match ended {
        Ok(Ok(())) => Response::text(200, "signed out"),
        _ => failed(),
    }
}

pub(super) async fn keep(shared: &Arc<Shared>, login: &Login) -> Option<Zeroizing<String>> {
    let mut token = Zeroizing::new([0u8; 32]);
    fill_random(token.as_mut()).ok()?;
    let token = Zeroizing::new(hex::encode(token.as_ref()));
    let (account, hash, now) = (login.account, digest(&token), OffsetDateTime::now_utc());
    let kept = shared
        .store
        .call(move |store| store.auth().keep_sign_in(account, &hash, now))
        .await;
    matches!(kept, Ok(Ok(()))).then_some(token)
}

pub(super) async fn answer(
    shared: &Arc<Shared>,
    client: IpAddr,
    login: &Login,
    token: Option<Zeroizing<String>>,
) -> Response {
    match entered(shared, client, login, token).await {
        Ok(answer) => Response::json(200, &answer),
        Err(refused) => refused,
    }
}

/// What the launcher starts the game of `login` with.
pub(super) async fn entered(
    shared: &Arc<Shared>,
    client: IpAddr,
    login: &Login,
    token: Option<Zeroizing<String>>,
) -> Result<serde_json::Value, Response> {
    let Some(key) = shared.auth.ticket_key.clone() else {
        return Err(Response::text(503, "auth.mode is glyph"));
    };
    let Some(ticket) = make_ticket(shared, &key, client, login, None, true).await else {
        return Err(failed());
    };
    let account = login.account;
    let Ok(Ok(player)) = shared
        .store
        .call(move |store| store.accounts().get(account))
        .await
    else {
        return Err(failed());
    };
    let ticket = ticket.text();
    let mut answer = json!({ "name": login.login_name, "ticket": ticket.expose().as_str() });
    if let Some(shown) = player.and_then(|player| player.display_name) {
        answer["shown"] = shown.into();
    }
    if let Some(token) = token {
        answer["token"] = token.as_str().into();
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn details(rest: &str) -> Option<serde_json::Value> {
        let text = format!(
            "install:\n  path: /nonexistent\nlisten:\n  as: [127.0.0.1:6560]\n  world: [127.0.0.1]\n\
             world:\n  public_world_address: play.example.org\n{rest}"
        );
        let config: Config = serde_norway::from_str(&text).unwrap();
        Details::of(&config, "B").map(|details| serde_json::to_value(details).unwrap())
    }

    #[test]
    fn the_version_names_the_commit_when_it_is_known() {
        let version = env!("CARGO_PKG_VERSION");
        assert_eq!(version_text(None), version);
        let built = version_text(Some("cfb31f70aaaa".into()));
        assert_eq!(built, format!("{version}+cfb31f70"));
    }

    #[test]
    fn details_name_the_addresses_and_the_files() {
        let auth = "auth:\n  public_url: https://login.example.org\n";
        let whole = json!({
            "name": "Example", "login": "https://login.example.org",
            "game": "play.example.org:6560", "build": "B", "files": "https://files.example.org",
        });
        let launcher = "launcher:\n  name: Example\n  files: https://files.example.org\n";
        assert_eq!(details(&format!("{auth}{launcher}")), Some(whole));
        assert_eq!(details(auth).unwrap()["name"], "New Dawn");
        assert_eq!(details(""), None, "no public address");
        assert_eq!(details(&format!("{auth}  mode: glyph\n")), None);
    }
}
