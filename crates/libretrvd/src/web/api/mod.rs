//! trvd's HTTP API: JSON that anyone may read (`public`), and a player's own data for the apps the player allowed
//! (`private`), who ask with OAuth (`oauth`). It answers while an admin has it on ([`Shared::api_on`]).

mod device;
mod docs;
mod examples;
mod feed;
pub(super) mod live;
mod oauth;
mod openid;
mod private;
mod public;
mod usage;

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

pub(super) use device::PAGE as DEVICE;
use libretrv_admin::http::{Cache, Method, Request, Response};
use libretrv_admin::{ApiPart, ApiScope, Feature};
use libretrv_store::AccountId;
use libretrv_store::auth::digest;
pub(crate) use live::{Live, serve as serve_live};
pub(crate) use oauth::made;
pub(crate) use openid::Keys as OpenIdKeys;
pub(super) use public::{news, post};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio::time::Instant;
pub(crate) use usage::{Usage, days_shown, serve as serve_usage};

use super::Web;
use super::form::Form;
use crate::net::{Counted, PerAddress, Taken};
use crate::server::Shared;

const MINUTE: Duration = Duration::from_secs(60);

/// Public requests of an address in a minute.
const PUBLIC_PER_MINUTE: usize = 60;

/// Searches for players of an address in a minute, among its public requests.
const SEARCHES_PER_MINUTE: usize = 20;

/// Requests of an app for one player in a minute, unless it has a limit of its own.
const PRIVATE_PER_MINUTE: usize = 120;

/// Consents, codes and tokens an address sends in a minute, and tokens that do not work.
const OAUTH_PER_MINUTE: usize = 30;
/// Token requests of an app from one address; its own limit may only raise it, so that its players can sign in.
const APP_PER_MINUTE: usize = 120;

/// An app asks 12 times a minute for each player who has not answered yet.
const POLLS_PER_MINUTE: usize = 600;
const DEVICES_PER_MINUTE: usize = 10;
const GUESSES: usize = 10;
const GUESSES_WINDOW: Duration = Duration::from_secs(15 * 60);

/// Requests worked on at once, and how long another waits for its turn.
const TURNS: usize = 8;
const TURN_WAIT: Duration = Duration::from_secs(2);

/// Where an app reads the addresses of [`oauth`] (RFC 8414).
const METADATA: &str = "/.well-known/oauth-authorization-server";

pub(super) const AUTHORIZE: &str = "/oauth/authorize";
const TOKEN: &str = "/oauth/token";
const REVOKE: &str = "/oauth/revoke";

/// Where a sign-in leads on to with `next`, the query of one of the two pages that ask a player.
pub(super) fn onward(next: &str) -> String {
    let page = if next.starts_with("user_code=") {
        DEVICE
    } else {
        AUTHORIZE
    };
    format!("{page}?{next}")
}

/// What the API's requests share.
pub(super) struct Api {
    public: PerAddress,
    searches: PerAddress,
    private: PerAddress<(i64, i64)>,
    /// Consent answers, and token requests that name no app.
    oauth: PerAddress,
    /// Token requests of an app from one address.
    apps: PerAddress<(i64, IpAddr)>,
    /// An app's questions from one address whether a player answered on another device.
    polls: PerAddress<(i64, IpAddr)>,
    /// Codes for another device that an address gets for apps without a secret.
    devices: PerAddress,
    /// Such codes typed that do not work, of a player and from an address.
    guesses: PerAddress<AccountId>,
    guesses_from: PerAddress,
    refused: PerAddress,
    turns: Semaphore,
    boards: tokio::sync::Mutex<public::Boards>,
}

impl Default for Api {
    fn default() -> Self {
        Self {
            public: PerAddress::new(MINUTE, PUBLIC_PER_MINUTE),
            searches: PerAddress::new(MINUTE, SEARCHES_PER_MINUTE),
            private: PerAddress::new(MINUTE, PRIVATE_PER_MINUTE),
            oauth: PerAddress::new(MINUTE, OAUTH_PER_MINUTE),
            apps: PerAddress::new(MINUTE, APP_PER_MINUTE),
            polls: PerAddress::new(MINUTE, POLLS_PER_MINUTE),
            devices: PerAddress::new(MINUTE, DEVICES_PER_MINUTE),
            guesses: PerAddress::new(GUESSES_WINDOW, GUESSES),
            guesses_from: PerAddress::new(GUESSES_WINDOW, 3 * GUESSES),
            refused: PerAddress::new(MINUTE, OAUTH_PER_MINUTE),
            turns: Semaphore::new(TURNS),
            boards: tokio::sync::Mutex::default(),
        }
    }
}

impl Shared {
    /// Whether the API answers: as an admin switched it, else as trvd.yaml says.
    pub(crate) fn api_on(&self) -> bool {
        self.web_sign_ups.setup().api.unwrap_or(self.auth.api)
    }

    /// Whether `part` of the API answers while it is on.
    pub(crate) fn api_part_on(&self, part: ApiPart) -> bool {
        self.api_has(part) && self.api_part_switched(part)
    }

    /// Whether this server has `part` to switch.
    pub(crate) fn api_has(&self, part: ApiPart) -> bool {
        part != ApiPart::Own(ApiScope::Openid) || self.feature_on(Feature::OpenId)
    }

    /// Whether `part` is switched on, though it may lack its feature.
    pub(crate) fn api_part_switched(&self, part: ApiPart) -> bool {
        let setup = self.web_sign_ups.setup();
        let off = setup.api_off.as_ref().unwrap_or(&self.auth.api_off);
        !off.contains(&part)
    }

    /// The scopes an app may ask for now.
    fn api_scopes(&self) -> Vec<ApiScope> {
        let on = |scope: &ApiScope| self.api_part_on(ApiPart::Own(*scope));
        ApiScope::ALL.into_iter().filter(on).collect()
    }
}

/// The API's answer to `request`; `None` for a path that is not its own.
pub(super) async fn route(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    request: &Request,
) -> Option<Response> {
    let path = request.path.as_str();
    let own = path == "/api"
        || path == METADATA
        || (path == openid::CONFIG && openid::on(shared))
        || path.starts_with("/api/")
        || path.starts_with("/oauth/");
    if !own {
        return None;
    }
    if !shared.api_on() {
        return Some(error(404, "not_found", "this server's API is off"));
    }
    // The two pages of the API that act for a signed-in browser: no other site may read them.
    if path == AUTHORIZE {
        return Some(oauth::authorize(shared, web, client, request).await);
    }
    if path == DEVICE {
        return Some(device::page(shared, web, client, request).await);
    }
    let answer = match request.method {
        Method::Options => preflight(),
        _ => answer(shared, &web.api, client, request).await,
    };
    let answer = answer
        .with_header("Access-Control-Allow-Origin", "*")
        .with_header(
            "Access-Control-Expose-Headers",
            "ETag, RateLimit-Limit, RateLimit-Remaining, RateLimit-Reset, Retry-After, WWW-Authenticate",
        );
    Some(answer)
}

/// What the public address `/api/v1/` and `parts` says to `query`, for the site's own pages.
pub(super) async fn read(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    parts: &[&str],
    query: &Form,
) -> Result<Value, Response> {
    if !shared.api_on() {
        return Err(part_off());
    }
    let turn = tokio::time::timeout(TURN_WAIT, web.api.turns.acquire()).await;
    let Ok(Ok(_turn)) = turn else {
        return Err(busy());
    };
    public::read(shared, &web.api, client, parts, query).await
}

fn preflight() -> Response {
    Response::new(204, "text/plain; charset=utf-8", "")
        .with_header("Access-Control-Allow-Methods", "GET, POST")
        .with_header(
            "Access-Control-Allow-Headers",
            "Authorization, Content-Type, If-None-Match",
        )
        .with_header("Access-Control-Max-Age", "600")
}

async fn answer(shared: &Arc<Shared>, api: &Api, client: IpAddr, request: &Request) -> Response {
    let path = request.path.as_str();
    let post = matches!(path, TOKEN | REVOKE | device::START);
    let either = path == openid::USERINFO && openid::on(shared);
    if !either && post != (request.method == Method::Post) {
        let allow = if post { "POST" } else { "GET" };
        let why = format!("this address takes {allow}");
        return error(405, "method_not_allowed", &why).with_header("Allow", allow);
    }
    match path {
        "/api" => return docs::page(shared),
        METADATA => return oauth::metadata(shared, request),
        openid::CONFIG => return openid::config(shared, request),
        examples::SCRIPT => return examples::script(shared).unwrap_or_else(not_found),
        _ => {}
    }
    let Ok(Ok(_turn)) = tokio::time::timeout(TURN_WAIT, api.turns.acquire()).await else {
        return busy();
    };
    match path {
        TOKEN => oauth::token(shared, api, client, request).await,
        REVOKE => oauth::revoke(shared, api, client, request).await,
        device::START => device::start(shared, api, client, request).await,
        openid::KEYS if openid::on(shared) => openid::keys(shared).await,
        openid::USERINFO if either => {
            private::own(shared, api, client, request, ApiScope::Openid).await
        }
        _ => {
            let Some(rest) = path.strip_prefix("/api/v1/") else {
                return not_found();
            };
            let parts: Vec<&str> = rest.split('/').collect();
            if parts == ["app", "usage"] {
                return usage::answer(shared, api, client, request).await;
            }
            if parts == ["app", "events"] {
                return feed::answer(shared, api, client, request).await;
            }
            if parts == ["app", "discord"] {
                return feed::player(shared, api, client, request).await;
            }
            if parts[0] == "me" {
                return private::answer(shared, api, client, request, &parts[1..]).await;
            }
            let taken = api.public.take(client, PUBLIC_PER_MINUTE, Instant::now());
            if !taken.passed {
                return past(taken);
            }
            public::answer(shared, api, client, request, &parts).await
        }
    }
}

/// Counts a request of `key`, unless it is past its limit.
fn full<K: Counted>(limit: &PerAddress<K>, key: K) -> bool {
    let now = Instant::now();
    let full = limit.full(key, now);
    if !full {
        limit.note(key, now);
    }
    full
}

fn error(status: u16, code: &str, message: &str) -> Response {
    Response::json(status, &json!({"error": code, "message": message}))
}

fn not_found() -> Response {
    error(404, "not_found", "there is nothing here; see /api")
}

fn part_off() -> Response {
    error(404, "off", "this server has this part of its API off")
}

fn too_many() -> Response {
    error(429, "too_many_requests", "too many requests; wait a minute")
        .with_header("Retry-After", "60")
}

/// The refusal of a request past the limit that `taken` tells of.
pub(super) fn past(taken: Taken) -> Response {
    let wait = seconds(taken.next);
    let why = format!("too many requests; wait {wait} seconds");
    told(
        error(429, "too_many_requests", &why).with_header("Retry-After", wait.to_string()),
        taken,
    )
}

/// `answer` with how its app stands against its limit.
fn told(answer: Response, taken: Taken) -> Response {
    answer
        .with_header("RateLimit-Limit", taken.max.to_string())
        .with_header("RateLimit-Remaining", taken.left.to_string())
        .with_header("RateLimit-Reset", seconds(taken.next).to_string())
}

/// `wait` in whole seconds, never too few.
fn seconds(wait: Duration) -> u64 {
    wait.as_millis()
        .div_ceil(1000)
        .try_into()
        .unwrap_or(u64::MAX)
}

fn busy() -> Response {
    error(503, "unavailable", "the server is busy; try again soon").with_header("Retry-After", "5")
}

/// `value` for a minute's keeping, or that what `request` holds is still right.
fn kept(request: &Request, value: &Value) -> Response {
    let body = value.to_string();
    let tag = format!("\"{}\"", hex::encode(&digest(&body)[..16]));
    let same = request.header("if-none-match").is_some_and(|tags| {
        tags.split(',')
            .any(|held| held.trim().trim_start_matches("W/") == tag)
    });
    let answer = if same {
        Response::new(304, "application/json", "")
    } else {
        Response::new(200, "application/json", body)
    };
    answer.with_cache(Cache::Minute).with_header("ETag", tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_count_a_line_not_an_address() {
        let network = |ip: &str| ip.parse::<IpAddr>().unwrap().counted().to_string();
        assert_eq!(network("2001:db8:1:2:3:4:5:6"), "2001:db8:1:2::");
        assert_eq!(network("192.0.2.7"), "192.0.2.7");
    }

    #[test]
    fn an_answer_held_is_not_sent_again() {
        let mut request = Request {
            method: Method::Get,
            head_only: false,
            path: "/api/v1/status".into(),
            query: None,
            headers: Vec::new(),
            body: Vec::new(),
        };
        let first = kept(&request, &json!({"a": 1}));
        assert_eq!(first.status, 200);
        let tag = &first
            .headers
            .iter()
            .find(|(name, _)| *name == "ETag")
            .unwrap()
            .1;
        request
            .headers
            .push(("if-none-match".into(), format!("\"x\", W/{tag}")));
        let again = kept(&request, &json!({"a": 1}));
        assert_eq!((again.status, again.body.len()), (304, 0));
        assert_eq!(kept(&request, &json!({"a": 2})).status, 200);
    }
}
