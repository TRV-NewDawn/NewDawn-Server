//! trvd's login endpoint and account page (`listen.auth`, `auth.mode: libre`), plain HTTP behind
//! Caddy or `tailscale serve`.

mod account;
pub(crate) mod api;
mod appeal;
mod bugs;
pub(crate) mod deletions;
mod developer;
pub(crate) mod devices;
mod forgot;
mod form;
mod free;
pub(crate) mod invites;
mod join;
mod language;
pub(crate) mod launcher;
mod launcher_account;
mod launchers;
mod looks;
pub(crate) mod map;
mod news_mail;
pub(crate) mod open;
pub(crate) mod overlay;
mod page;
pub(crate) mod pages;
pub(crate) use page::grouped;
mod discord;
mod network;
mod passkeys;
pub(crate) mod proofs;
pub(crate) mod session;
pub(crate) mod setup;
mod two_factor;
pub(crate) mod viewers;

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use ipnet::IpNet;
use libretrv_admin::Feature;
use libretrv_admin::http::{self, Method, Request, Response};
use libretrv_store::auth::{AuthRefusal, Login};
use libretrv_store::{AccountId, NameRefusal};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;
use tracing::{debug, info, warn};
use zeroize::Zeroizing;

use crate::captcha::Action;
use crate::identity::tickets::{self, Holder};
use crate::identity::{self, Lookup, SignUpError, Verdict, password};
use crate::net::{PerAddress, canonical_ip};
use crate::server::Shared;
use crate::signals::Kind;
use crate::texts::{self, Language, t};
pub(crate) use devices::shown;
use form::Form;
pub(crate) use form::percent_encoded;
pub(crate) use join::place_of;
pub(crate) use language::Speaks;
pub(crate) use network::kept_out;
use page::{FormName, Refusal, SignUps};

/// Failed password checks an address may make in a minute.
pub(crate) const FAILURES_PER_MINUTE: usize = 5;

/// Wrong passwords in 15 minutes that lock a login for the address they came from.
const GUESSES: usize = 10;

/// Sign-ups an address may post in an hour.
pub(crate) const SIGN_UPS_PER_HOUR: usize = 10;

/// argon2 hashes at once.
const HASHING: usize = 2;

/// Requests served at once; more wait in the listen queue.
const CONNECTIONS: usize = 64;

/// What the endpoint's connections share.
struct Web {
    failures: PerAddress,
    /// Wrong passwords of one login from one address.
    guesses: PerAddress<(AccountId, IpAddr)>,
    sign_ups: PerAddress,
    /// Mails with a way back in asked for (`forgot`).
    forgot: PerAddress,
    /// Names asked about on the sign-up form.
    asked: PerAddress,
    /// The pages of `open`.
    pages: PerAddress,
    /// Bug reports sent from the launcher.
    bugs: PerAddress,
    /// Appeals sent.
    appeals: PerAddress,
    /// Apps asked for.
    app_requests: PerAddress,
    /// Redeem codes tried, by account and by address.
    redeems: PerAddress<AccountId>,
    redeemers: PerAddress,
    /// The showcase: builds sent, votes, and pictures opened.
    builds: PerAddress,
    votes: PerAddress,
    pictures: PerAddress,
    passkeys: passkeys::Passkeys,
    discord: discord::Connecting,
    network: network::Claims,
    launchers: launchers::Launchers,
    hashing: Semaphore,
    api: api::Api,
}

/// Serves `listener` until trvd shuts down.
pub(crate) fn serve(shared: &Arc<Shared>, listener: TcpListener) {
    let web = Arc::new(Web {
        failures: PerAddress::new(Duration::from_secs(60), FAILURES_PER_MINUTE),
        guesses: PerAddress::new(Duration::from_secs(15 * 60), GUESSES),
        sign_ups: PerAddress::new(Duration::from_secs(3600), SIGN_UPS_PER_HOUR),
        forgot: PerAddress::new(Duration::from_secs(3600), forgot::ASKED_PER_HOUR),
        asked: PerAddress::new(Duration::from_secs(60), free::ASKED_PER_MINUTE),
        pages: PerAddress::new(Duration::from_secs(60), open::PER_MINUTE),
        bugs: PerAddress::new(Duration::from_secs(3600), bugs::SENT_PER_HOUR),
        appeals: PerAddress::new(Duration::from_secs(3600), appeal::SENT_PER_HOUR),
        app_requests: PerAddress::new(Duration::from_secs(3600), developer::ASKED_PER_HOUR),
        redeems: PerAddress::new(Duration::from_secs(3600), invites::TRIES_PER_HOUR),
        redeemers: PerAddress::new(Duration::from_secs(3600), invites::TRIES_PER_HOUR),
        builds: PerAddress::new(Duration::from_secs(3600), open::showcase::SENT_PER_HOUR),
        votes: PerAddress::new(Duration::from_secs(3600), open::showcase::VOTES_PER_HOUR),
        pictures: PerAddress::new(Duration::from_secs(60), open::showcase::PICTURES_PER_MINUTE),
        passkeys: passkeys::Passkeys::new(),
        discord: discord::Connecting::new(),
        network: network::Claims::new(),
        launchers: launchers::Launchers::default(),
        hashing: Semaphore::new(HASHING),
        api: api::Api::default(),
    });
    let connections = Arc::new(Semaphore::new(CONNECTIONS));
    let task_shared = Arc::clone(shared);
    shared.tracker.spawn(async move {
        let shared = task_shared;
        loop {
            let Ok(permit) = Arc::clone(&connections).acquire_owned().await else {
                break;
            };
            let accepted = tokio::select! {
                () = shared.shutdown.cancelled() => break,
                accepted = listener.accept() => accepted,
            };
            match accepted {
                Ok((stream, peer)) => {
                    let ip = canonical_ip(peer.ip());
                    if !shared.acl.allows(ip) {
                        debug!(peer = %ip, "login endpoint: source not in access.allowed_cidrs");
                        continue;
                    }
                    if shared.moderation.denies(ip) {
                        debug!("login endpoint: the address is denied");
                        continue;
                    }
                    let (shared, web) = (Arc::clone(&shared), Arc::clone(&web));
                    shared.tracker.clone().spawn(async move {
                        answer(&shared, &web, stream, peer, permit).await;
                    });
                }
                Err(error) => {
                    warn!(%error, "login endpoint: accept failed; retrying");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
        debug!("login endpoint closed");
    });
}

async fn answer(
    shared: &Arc<Shared>,
    web: &Web,
    mut stream: TcpStream,
    peer: SocketAddr,
    permit: OwnedSemaphorePermit,
) {
    let mut head_only = false;
    let response = match http::read_request(&mut stream).await {
        Ok(request) => {
            head_only = request.head_only;
            let client = client_address(peer.ip(), &request, &shared.auth.trusted_proxies);
            let language = language::of(shared, &request).await;
            let response = if shared.moderation.denies(client) {
                Response::text(403, "this address is blocked")
            } else if request.method == Method::Get
                && request.path == api::live::PATH
                && api::live::on(shared)
            {
                match api::live::open(shared, &web.api, client, &request).await {
                    Ok(listener) => {
                        // It stays long, and has a limit of its own.
                        drop(permit);
                        return listener.run(stream).await;
                    }
                    Err(refused) => refused.with_header("Access-Control-Allow-Origin", "*"),
                }
            } else if request.method == Method::Get
                && let Some(key) = map::stream(&request.path)
            {
                match map::open(shared, web, client, &request, key).await {
                    Ok(viewer) => {
                        drop(permit);
                        return viewer.run(stream).await;
                    }
                    Err(refused) => refused,
                }
            } else if request.method == Method::Get
                && let Some(key) = overlay::stream(&request.path)
            {
                match overlay::open(shared, web, client, &request, key).await {
                    Ok(viewer) => {
                        drop(permit);
                        return viewer.run(stream).await;
                    }
                    Err(refused) => refused,
                }
            } else {
                texts::scope(language, route(shared, web, client, &request)).await
            };
            let response = texts::speak(language, || looks::dress(shared, &request, response));
            debug!(
                path = without_key(&request.path),
                status = response.status,
                "login endpoint"
            );
            response
        }
        Err(http::ParseError::Closed) => return,
        Err(error) => Response::text(error.status(), error.to_string()),
    };
    let _ = stream.write_all(&response.to_bytes(head_only)).await;
    let _ = stream.shutdown().await;
}

/// `path` for the log: who has the key of a map or an overlay sees it.
fn without_key(path: &str) -> &str {
    let mut roots = [map::ROOT, overlay::ROOT].into_iter();
    roots.find(|root| path.starts_with(root)).unwrap_or(path)
}

/// The address the request is from: the peer, or, when the peer is a trusted proxy, the
/// right-most address of `X-Forwarded-For` that is not one.
fn client_address(peer: IpAddr, request: &Request, trusted: &[IpNet]) -> IpAddr {
    let peer = canonical_ip(peer);
    let is_trusted = |ip: &IpAddr| trusted.iter().any(|net| net.contains(ip));
    if !is_trusted(&peer) {
        return peer;
    }
    let Some(forwarded) = request.header("x-forwarded-for") else {
        return peer;
    };
    forwarded
        .rsplit(',')
        .map_while(|hop| hop.trim().parse::<IpAddr>().ok().map(canonical_ip))
        .find(|ip| !is_trusted(ip))
        .unwrap_or(peer)
}

async fn route(shared: &Arc<Shared>, web: &Web, client: IpAddr, request: &Request) -> Response {
    if let Some(answer) = api::route(shared, web, client, request).await {
        return answer;
    }
    if let Some(answer) = open::route(shared, web, client, request).await {
        return answer;
    }
    if let Some(answer) = map::route(shared, web, client, request).await {
        return answer;
    }
    if let Some(answer) = overlay::route(shared, web, client, request).await {
        return answer;
    }
    let page = shared.web_page();
    if network::on(shared) && is_own_sign_in(&request.path) {
        return page::sign_in_page(&sign_ups(shared), &page::Notice::None);
    }
    match (request.method, request.path.as_str()) {
        (Method::Post, "/auth/v1_2") => {
            login(shared, web, client, &Form::parse(&request.body)).await
        }
        // Mail programs post it by themselves, from anywhere.
        (Method::Get | Method::Post, crate::mailing::STOP) => {
            news_mail::stop(shared, request).await
        }
        (Method::Post, _) if from_elsewhere(request) => {
            Response::text(403, "this form came from another site")
        }
        (Method::Post, "/look") if shared.feature_on(Feature::Themes) => {
            looks::pick(&Form::parse(&request.body))
        }
        (Method::Post, language::PATH) if shared.feature_on(Feature::Languages) => {
            language::pick(shared, request).await
        }
        (Method::Get, "/launcher.json") => {
            let on = shared.feature_on(Feature::LauncherCount);
            let open = on.then(|| web.launchers.note(client, request, Instant::now()));
            launcher::details(shared, open.flatten())
        }
        (Method::Get, "/network/proof") if shared.feature_on(Feature::NetworkList) => {
            crate::network::proof(shared, request.query.as_deref())
        }
        (Method::Get, "/network/logo") if shared.feature_on(Feature::NetworkList) => {
            crate::network::shown_picture(shared, "logo")
        }
        (Method::Get, "/network/banner") if shared.feature_on(Feature::NetworkList) => {
            crate::network::shown_picture(shared, "banner")
        }
        (Method::Post, "/launcher/signin") => {
            launcher::sign_in(shared, web, client, &Form::parse(&request.body)).await
        }
        (Method::Post, "/launcher/network") if network::on(shared) => {
            network::sign_in(shared, web, client, &Form::parse(&request.body)).await
        }
        (Method::Post, "/launcher/network/ban") if network::on(shared) => {
            network::ban(shared, web, client, &Form::parse(&request.body)).await
        }
        (Method::Post, "/launcher/network/characters") if network::on(shared) => {
            network::characters(shared, web, client, &Form::parse(&request.body)).await
        }
        (Method::Post, "/launcher/network/free") if network::on(shared) => {
            network::free(shared, web, client, &Form::parse(&request.body)).await
        }
        (Method::Post, "/launcher/network/new") if network::on(shared) => {
            network::make(shared, web, client, &Form::parse(&request.body)).await
        }
        (Method::Post, "/launcher/network/connect") if network::on(shared) => {
            network::connect(shared, web, client, &Form::parse(&request.body)).await
        }
        (Method::Get, network::ENTER) if network::on(shared) => {
            network::ask_to_enter(shared, web, request.query.as_deref()).await
        }
        (Method::Post, network::ENTER) if network::on(shared) => {
            network::enter_site(shared, web, client, request).await
        }
        (Method::Post, "/launcher/join") if shared.feature_on(Feature::LauncherSignUp) => {
            join::register_in_launcher(shared, web, client, &Form::parse(&request.body)).await
        }
        (Method::Post, "/launcher/join/code") if shared.feature_on(Feature::LauncherSignUp) => {
            join::prove_in_launcher(shared, client, &Form::parse(&request.body)).await
        }
        (Method::Post, "/launcher/resume") => {
            launcher::resume(shared, client, &Form::parse(&request.body)).await
        }
        (Method::Post, "/launcher/signout") => {
            launcher::sign_out(shared, &Form::parse(&request.body)).await
        }
        (Method::Post, "/launcher/bugs") if shared.feature_on(Feature::BugReports) => {
            bugs::send(shared, web, client, &request.body).await
        }
        (Method::Post, "/launcher/bugs/state") if shared.feature_on(Feature::BugReports) => {
            bugs::state(shared, &request.body).await
        }
        (Method::Post, path)
            if path.starts_with(launcher_account::ROOT)
                && shared.feature_on(Feature::LauncherAccount) =>
        {
            launcher_account::answer(shared, web, client, request).await
        }
        (Method::Get, path @ ("/" | "/signin")) => {
            account::front(shared, request, path == "/").await
        }
        (Method::Get, "/join") if page => join::form(shared, request).await,
        (Method::Get, "/join.js") if page => page::join_script(),
        (Method::Post, "/join/free") if page => {
            free::ask(shared, web, client, &Form::parse(&request.body)).await
        }
        (Method::Post, "/register") if page => {
            join::register(shared, web, client, &Form::parse(&request.body)).await
        }
        (Method::Get, "/join/code") if page => join::code_form(shared, request),
        (Method::Post, "/join/code") if page => join::prove(shared, client, request).await,
        (Method::Post, "/join/again") if page => join::send_again(shared, request).await,
        (Method::Post, "/code") if page => {
            join::set_up(shared, web, client, &Form::parse(&request.body)).await
        }
        (Method::Post, "/signin") => account::sign_in(shared, web, client, request).await,
        (Method::Get, "/signin/passkey") if passkeys::on(shared) => {
            passkeys::ask(shared, web, client, request)
        }
        (Method::Post, "/signin/passkey") if passkeys::on(shared) => {
            passkeys::sign_in(shared, web, client, request).await
        }
        (Method::Get, "/passkeys/new") if passkeys::on(shared) => {
            passkeys::new_page(shared, web, request).await
        }
        (Method::Get, "/passkey.js") if passkeys::on(shared) => page::passkey_script(),
        (Method::Get, discord::CONNECT) if discord::on(shared) => {
            discord::begin(shared, web, request).await
        }
        (Method::Get, discord::CALLBACK) if discord::on(shared) => {
            discord::end(shared, web, request).await
        }
        (Method::Get, "/signin/code") => two_factor::form(shared, request).await,
        (Method::Post, "/signin/code") => two_factor::prove(shared, client, request).await,
        (Method::Get, "/forgot") => forgot::form(shared, request.query.as_deref()),
        (Method::Post, "/forgot") => {
            forgot::ask(shared, web, client, &Form::parse(&request.body)).await
        }
        (Method::Get | Method::Post, developer::PAGE) | (Method::Post, developer::NEW_SECRET)
            if shared.feature_on(Feature::AppRequests) =>
        {
            developer::answer(shared, web, client, request).await
        }
        (Method::Post, path) if path.starts_with("/showcase/") => {
            let done = open::showcase::act(shared, web, client, request).await;
            done.unwrap_or_else(|| Response::text(404, "not found"))
        }
        (Method::Get, "/reset") => forgot::link(),
        (Method::Get, "/reset.js") => page::reset_script(),
        (Method::Get, "/not-me") => devices::link(),
        (Method::Get, "/not-me.js") => page::disown_script(),
        (Method::Post, "/not-me") => {
            devices::disown(shared, web, client, &Form::parse(&request.body)).await
        }
        (Method::Post, path @ ("/reset" | "/reset/code" | "/reset/password")) => {
            forgot::act(shared, web, client, path, &Form::parse(&request.body)).await
        }
        (Method::Post, "/signin/again") => two_factor::send_again(shared, request).await,
        (
            Method::Post,
            "/signout"
            | "/signout-everywhere"
            | "/password"
            | "/email"
            | "/email/code"
            | "/name"
            | "/data"
            | "/privacy"
            | "/news-mail"
            | "/apps/withdraw"
            | "/devices/end"
            | "/delete"
            | "/delete/code"
            | "/keep"
            | "/appeal"
            | "/redeem"
            | "/invite-link"
            | "/stream-overlay"
            | "/stream-overlay/link"
            | "/stream-overlay/end"
            | "/passkeys"
            | "/passkeys/new"
            | "/passkeys/remove"
            | discord::DISCONNECT
            | "/two-factor"
            | "/two-factor/code"
            | "/two-factor/recovery"
            | "/two-factor/off",
        ) => account::act(shared, web, client, request).await,
        (Method::Get, path) => looks::icon(path)
            .or_else(|| written(shared, path))
            .unwrap_or_else(|| Response::text(404, "not found")),
        _ => Response::text(404, "not found"),
    }
}

/// Whether `path` signs in or up with an account of this server, which is closed while players come
/// with accounts of the Network.
fn is_own_sign_in(path: &str) -> bool {
    let first = path.split('/').nth(1).unwrap_or_default();
    matches!(
        first,
        "signin" | "join" | "register" | "code" | "forgot" | "reset" | "passkeys"
    )
}

/// The page at `path` whose text an admin set (`pages`), if any.
fn written(shared: &Shared, path: &str) -> Option<Response> {
    let page = pages::at(path)?;
    let texts = shared.moderation.site().pages;
    let text = texts.get(page)?;
    Some(page::written_page(page, text, &texts.written()))
}

/// Whether the browser says another site made `request`. `Origin` cannot tell: the pages' own
/// forms send `null`, under their `Referrer-Policy`.
fn from_elsewhere(request: &Request) -> bool {
    let site = request.header("sec-fetch-site");
    site.is_some_and(|site| !matches!(site, "same-origin" | "none"))
}

/// How a player signs up now and the site's notice, for the pages.
fn sign_ups(shared: &Shared) -> SignUps {
    let captcha = shared.web_sign_ups.setup().captcha;
    let site = shared.moderation.site();
    SignUps {
        rules: shared.sign_up_rules(),
        in_game: shared.login_window_rules(),
        here: shared.web_page(),
        joins: shared.web_joins(),
        network: network::on(shared),
        captcha: captcha.map(|captcha| captcha.site_key.clone()),
        site_notice: site.notice,
        pages: site.pages.written(),
        launcher: shared.site.launcher.clone(),
        mails_back: shared.mails_back(),
        passkeys: passkeys::on(shared),
        by: None,
    }
}

/// The way back to the page after a form, which says `done` there (`account::done`).
fn see(done: &str) -> Response {
    Response::new(303, "text/plain; charset=utf-8", "")
        .with_header("Location", format!("/?done={done}"))
}

/// The way to `path` of this site.
fn to(path: &str) -> Response {
    Response::new(303, "text/plain; charset=utf-8", "").with_header("Location", path)
}

/// Whether a human sent `form`, when the human check is set; else the refusal's status and why.
async fn human(shared: &Shared, form: &Form, action: Action) -> Result<(), (u16, &'static str)> {
    let Some(captcha) = shared.web_sign_ups.setup().captcha else {
        return Ok(());
    };
    let (verify, host) = (&shared.auth.captcha_verify, &shared.auth.public_host);
    let answer = form.text("cf-turnstile-response");
    match captcha
        .is_human(verify, answer, host.as_deref(), action)
        .await
    {
        Ok(true) => Ok(()),
        Ok(false) => Err((400, t!("why.not_human"))),
        Err(error) => {
            warn!(%error, "account page: the human check failed");
            let why = t!("why.human_check_down");
            Err((503, why))
        }
    }
}

fn failed() -> Response {
    Response::text(503, "the server failed; try again later")
}

/// The refusal of `form`, for `field` when one is at fault.
fn refusal(status: u16, form: FormName, field: Option<&'static str>, why: &str) -> Refusal {
    Refusal {
        status,
        form: Some(form),
        field,
        why: why.to_owned(),
        typed: String::new(),
        player_name: String::new(),
        email: String::new(),
    }
}

/// Why a name for the game was refused, in one sentence.
fn name_refused(refusal: NameRefusal) -> &'static str {
    match refusal {
        NameRefusal::TooShort => t!("why.name_short"),
        NameRefusal::TooLong => t!("why.name_long"),
        NameRefusal::InvalidCharacter => t!("why.name_letters"),
        NameRefusal::Taken => t!("why.name_taken"),
        NameRefusal::TooSoon => t!("why.name_too_soon"),
        NameRefusal::Named | NameRefusal::Inappropriate => {
            t!("why.name_not_allowed")
        }
    }
}

/// Why a sign-up or a password was refused, in one sentence.
fn refused_for(error: &SignUpError) -> &'static str {
    match error {
        SignUpError::Name => t!("why.login_name"),
        SignUpError::Password => t!("why.password"),
        SignUpError::CommonPassword => t!("why.common_password"),
        SignUpError::KnownPassword => t!("why.known_password"),
        SignUpError::Mismatch => t!("why.passwords_differ"),
        SignUpError::Email => t!("why.no_email"),
        SignUpError::CodeForm => t!("why.code_form"),
        SignUpError::Failed => t!("why.server_failed"),
        SignUpError::Refused(refusal) => match refusal {
            AuthRefusal::NameTaken => t!("why.login_name_taken"),
            AuthRefusal::PlayerName(why) => name_refused(*why),
            AuthRefusal::EmailTaken => t!("why.address_taken"),
            AuthRefusal::CodeRequired => t!("why.invite_needed"),
            AuthRefusal::CodeRefused => t!("why.code_refused"),
            AuthRefusal::Lapsed => t!("why.lapsed"),
            AuthRefusal::Redeemed => t!("why.code_redeemed"),
        },
    }
}

/// What a page says for `why`, a refusal that programs read too and so has in English.
pub(super) fn told(why: &str) -> String {
    let known = match why {
        "not found" | "there is no page at this address" => t!("wrong.no_page"),
        "this form came from another site" => t!("wrong.other_site"),
        "this address is blocked" => t!("wrong.blocked"),
        "the server failed" | "the server failed; try again later" => t!("why.server_failed"),
        "too many requests; wait a minute" => t!("wrong.too_many_requests"),
        "this server does not show this page" => t!("wrong.page_off"),
        "this overlay link does not work any more" => t!("wrong.overlay_gone"),
        "this map link does not work any more" => t!("wrong.map_gone"),
        "the server is busy; try again soon" => t!("wrong.busy"),
        "page is a number from 1" => t!("wrong.page_number"),
        "period is current or last" => t!("wrong.period"),
        "this leaderboard never resets" => t!("wrong.never_resets"),
        "there is no such leaderboard" => t!("wrong.no_leaderboard"),
        "there is no such item" => t!("wrong.no_item"),
        "there is no such club" => t!("wrong.no_club"),
        "there is no such post" => t!("wrong.no_post"),
        "no player with a public profile has that name" => t!("wrong.no_player"),
        "no such contest ended last" => t!("wrong.no_contest"),
        "there is no such round" => t!("wrong.no_round"),
        "this server has no feed, as it does not know its own address" => t!("wrong.no_feed"),
        "an address must start with https://" => t!("wrong.address_https"),
        "an address has no spaces or quotes" => t!("wrong.address_spaces"),
        "a redirect address has no spaces, quotes, '*' or '#'" => t!("wrong.redirect_spaces"),
        _ if why.starts_with("a redirect address starts with") => t!("wrong.redirect_start"),
        _ if why.starts_with("a redirect address is longer") => t!("wrong.address_long"),
        _ if why.starts_with("an address is longer") => t!("wrong.address_long"),
        _ if why.starts_with("too many requests; wait") => t!("wrong.too_many_requests"),
        // One that is a sentence of ours already.
        _ if why.ends_with(['.', '。']) => return why.to_owned(),
        _ if texts::language() == Language::English => return sentence(why),
        _ => t!("wrong.not_taken"),
    };
    known.to_owned()
}

/// An error's `text` as a sentence.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(|c| c.to_ascii_uppercase());
    first.into_iter().chain(chars).chain(['.']).collect()
}

/// The answer to a refused login: the same for every reason.
fn refused() -> Response {
    Response::text(401, "").with_header("X-trionworlds-error", "LOGIN_FAILED")
}

/// A ticket as the login window takes it.
fn ticket_answer(ticket: &libretrv_codec::LocalTicket) -> Response {
    Response::text(200, ticket.text().expose().clone())
}

impl Web {
    /// The first step of the check of `login_name` from `client` ([`identity::look_up`]), which
    /// also finds a login locked for this address alone; `None` when trvd failed.
    async fn look_up(&self, shared: &Shared, client: IpAddr, login_name: &str) -> Option<Lookup> {
        let name = login_name.to_owned();
        let now = time::OffsetDateTime::now_utc();
        let looked = shared
            .store
            .call(move |store| identity::look_up(store, &name, client, now))
            .await
            .ok()?
            .ok()?;
        Some(match looked {
            Lookup::Check(Some(login))
                if self.guesses.full((login.account, client), Instant::now()) =>
            {
                Lookup::Locked(login)
            }
            looked => looked,
        })
    }

    /// Counts a wrong password for `account`'s login from `client`.
    fn guessed_wrong(&self, account: Option<AccountId>, client: IpAddr) {
        let now = Instant::now();
        self.failures.note(client, now);
        if let Some(account) = account {
            self.guesses.note((account, client), now);
        }
    }

    /// Whether `password` matches `hash` (none: an unknown name), hashed on a blocking thread
    /// with at most [`HASHING`] at once.
    async fn verify(&self, typed: &str, hash: Option<String>) -> bool {
        let Ok(_turn) = self.hashing.acquire().await else {
            return false;
        };
        let typed = Zeroizing::new(typed.to_owned());
        tokio::task::spawn_blocking(move || password::verify(&typed, hash.as_deref()))
            .await
            .unwrap_or(false)
    }

    /// The hash of `password`, made as [`Web::verify`] runs.
    async fn hash(&self, typed: &str) -> Option<String> {
        let _turn = self.hashing.acquire().await.ok()?;
        let typed = Zeroizing::new(typed.to_owned());
        tokio::task::spawn_blocking(move || password::hash(&typed).ok())
            .await
            .ok()
            .flatten()
    }
}

/// The account page's password check of `login_name` from `client` for `form`: the verdict, or
/// `None` when the address is past its limit or trvd failed. A failure counts against the address
/// and is logged, never with the login name typed: people type their password there.
async fn check(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    form: &'static str,
    login_name: &str,
    typed: &str,
) -> Option<Verdict> {
    let refused = |account: Option<AccountId>, why: &str| {
        let account = account.map(tracing::field::display);
        info!(peer = %client, account, form, why, "account page: a password refused");
    };
    if web.failures.full(client, Instant::now()) {
        info!(peer = %client, "login endpoint: an address past its failed checks; refused unhashed");
        return None;
    }
    let now = time::OffsetDateTime::now_utc();
    let login = match web.look_up(shared, client, login_name).await? {
        Lookup::Check(login) => login,
        Lookup::Locked(login) => {
            web.failures.note(client, Instant::now());
            refused(Some(login.account), "locked");
            return Some(Verdict::Locked);
        }
    };
    let matched = web
        .verify(
            typed,
            login.as_ref().map(|login| login.password_hash.clone()),
        )
        .await;
    let account = login.as_ref().map(|login| login.account);
    let verdict = shared
        .store
        .call(move |store| identity::conclude(store, login, matched, now))
        .await
        .ok()?
        .ok()?;
    match verdict {
        Verdict::Accepted(ref login) => web.guesses.forget((login.account, client)),
        Verdict::NotAuthorized { reason, .. } => refused(account, reason),
        Verdict::Refused | Verdict::Locked => {
            web.guessed_wrong(account, client);
            refused(account, "wrong");
            if let Some(account) = account {
                shared
                    .signals
                    .saw((account, None), Kind::Passwords, 1, None, "");
            }
        }
    }
    Some(verdict)
}

async fn login(shared: &Arc<Shared>, web: &Web, client: IpAddr, form: &Form) -> Response {
    let Some(key) = shared.auth.ticket_key.clone() else {
        return Response::text(503, "auth.mode is glyph");
    };
    let (Some(login_name), Some(typed)) = (form.get("username"), form.get("password")) else {
        return refused();
    };
    if web.failures.full(client, Instant::now()) {
        info!(peer = %client, "login endpoint: an address past its failed checks; refused unhashed");
        return refused();
    }
    let now = time::OffsetDateTime::now_utc();
    let login = match web.look_up(shared, client, login_name).await {
        Some(Lookup::Check(Some(login))) => login,
        Some(Lookup::Check(None)) => {
            return begin_sign_up(shared, web, client, login_name, typed).await;
        }
        Some(Lookup::Locked(login)) => {
            web.failures.note(client, Instant::now());
            return match reset(shared, web, client, &login, typed).await {
                Some(answer) => answer,
                None => refused(),
            };
        }
        _ => return refused(),
    };
    let matched = web.verify(typed, Some(login.password_hash.clone())).await;
    if !matched && let Some(answer) = reset(shared, web, client, &login, typed).await {
        web.failures.note(client, Instant::now());
        return answer;
    }
    if matched && network::on(shared) {
        info!(account = %login.account, "login endpoint: only accounts of the Network play here");
        return refused();
    }
    let kept = login.clone();
    if !matched {
        let of = (login.account, None);
        shared.signals.saw(of, Kind::Passwords, 1, None, "");
    }
    let verdict = shared
        .store
        .call(move |store| identity::conclude(store, Some(login), matched, now))
        .await;
    match verdict {
        Ok(Ok(Verdict::Accepted(login))) => {
            web.guesses.forget((login.account, client));
            // With a second step it is signed in once the code is typed in the game's box (`crate::signup`).
            if matches!(shared.second_step(login.account).await, Ok(None)) {
                devices::signed_in(shared, &login, client, None, devices::GAME).await;
            }
            issue(shared, &key, client, &login, None).await
        }
        Ok(Ok(Verdict::NotAuthorized { account, reason })) => {
            info!(account = %account, reason, "login endpoint: the right password, not authorized");
            match tickets::not_authorized(&key, Holder::from(&kept), now) {
                Ok(ticket) => ticket_answer(&ticket),
                Err(_) => refused(),
            }
        }
        _ => {
            web.guessed_wrong(Some(kept.account), client);
            refused()
        }
    }
}

/// A ticket for `login`, bound to `client` when tickets are bound; a reset ticket with the hash of
/// the new password (`resets`).
async fn issue(
    shared: &Arc<Shared>,
    key: &Arc<Zeroizing<Vec<u8>>>,
    client: IpAddr,
    login: &Login,
    resets: Option<String>,
) -> Response {
    match make_ticket(shared, key, client, login, resets, false).await {
        Some(ticket) => ticket_answer(&ticket),
        None => Response::text(503, "the server failed"),
    }
}

/// The ticket that [`issue`] answers with. Unless the account's second step is `proven`, the
/// game's box asks for it.
async fn make_ticket(
    shared: &Arc<Shared>,
    key: &Arc<Zeroizing<Vec<u8>>>,
    client: IpAddr,
    login: &Login,
    resets: Option<String>,
    proven: bool,
) -> Option<libretrv_codec::LocalTicket> {
    let when = (time::OffsetDateTime::now_utc(), shared.auth.ticket_lifetime);
    let needs_code = !proven && shared.second_step(login.account).await.ok()?.is_some();
    let bound = shared.auth.bind_address.then_some(client);
    let (key, login) = (Arc::clone(key), login.clone());
    let account = login.account;
    let issued = shared
        .store
        .call(move |store| {
            let holder = Holder::from(&login);
            tickets::issue(
                store,
                &key,
                holder,
                bound,
                when,
                resets.as_deref(),
                needs_code,
            )
        })
        .await;
    match issued {
        Ok(Ok(ticket)) => {
            info!(account = %account, "login endpoint: ticket issued");
            Some(ticket)
        }
        _ => None,
    }
}

/// A login name trvd does not know. It is a sign-up by first login when sign-up takes one, the
/// name and the password fit the rules and the address has sign-ups left this hour. Else the 401
/// of an unknown name, counted as a failure.
async fn begin_sign_up(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    login_name: &str,
    typed: &str,
) -> Response {
    let Some(key) = shared.auth.ticket_key.clone() else {
        return refused();
    };
    let rules = shared.login_window_rules();
    let now = time::OffsetDateTime::now_utc();
    let may = shared
        .store
        .call(move |store| identity::may_begin_sign_up(store, rules, now))
        .await;
    let weak = password::refusal(typed, &[login_name, &shared.auth.name]);
    let fits = libretrv_store::auth::is_login_name(login_name);
    let may = matches!(may, Ok(Ok(true))) && fits;
    if let Some(why) = weak.as_ref().filter(|_| may) {
        info!(peer = %client, %why, "login endpoint: a sign-up's password refused");
    }
    if !may || weak.is_some() || web.sign_ups.full(client, Instant::now()) {
        // The same work as a wrong password.
        web.verify(typed, None).await;
        web.failures.note(client, Instant::now());
        return refused();
    }
    web.sign_ups.note(client, Instant::now());
    let Some(hash) = web.hash(typed).await else {
        return refused();
    };
    let until = now.saturating_add(shared.auth.signup_window);
    let name = login_name.to_owned();
    let begun = shared
        .store
        .call(move |store| store.auth().begin_sign_up(&name, &hash, until))
        .await;
    match begun {
        Ok(Ok(login)) => {
            info!(account = %login.account, "login endpoint: a sign-up by first login began");
            issue(shared, &key, client, &login, None).await
        }
        _ => refused(),
    }
}

/// A password reset: when `login`'s account has a live setup code and `typed` fits the password
/// rules, a reset ticket carrying `typed`'s hash; the AS sets it once the code is typed in the
/// name box (`crate::signup`). `None` otherwise.
async fn reset(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    login: &Login,
    typed: &str,
) -> Option<Response> {
    let key = shared.auth.ticket_key.clone()?;
    let (account, now) = (login.account, time::OffsetDateTime::now_utc());
    let pending = shared
        .store
        .call(move |store| store.auth().has_setup_code(Some(account), now))
        .await;
    if !matches!(pending, Ok(Ok(true))) {
        return None;
    }
    if let Some(why) = account::password_refusal(shared, login, typed).await.ok()? {
        info!(peer = %client, %account, %why, "login endpoint: a reset's new password refused");
        return None;
    }
    let hash = web.hash(typed).await?;
    info!(account = %account, "login endpoint: a new password for a reset; it waits for the code");
    Some(issue(shared, &key, client, login, Some(hash)).await)
}
