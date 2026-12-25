//! How an app gets a player's consent and tokens: OAuth 2.0's authorization code with PKCE (RFC 6749, 7636, 9700),
//! revocation (RFC 7009) and metadata (RFC 8414). trvd keeps the digests of codes, tokens and secrets alone, and logs
//! none of them.

use std::net::IpAddr;
use std::sync::Arc;

use base64ct::{Base64, Base64UrlUnpadded, Encoding};
use libretrv_admin::http::{Method, Request, Response};
use libretrv_admin::{ApiScope, RedirectAddress};
use libretrv_store::auth::digest;
use libretrv_store::oauth::{ACCESS_LIFE, App, Consent, Exchange, NewTokens};
use serde_json::{Value, json};
use time::OffsetDateTime;
use tracing::{info, warn};
use zeroize::Zeroizing;

use tokio::time::Instant;

use super::{AUTHORIZE, Api, REVOKE, TOKEN, device, error, full, kept, past, told, too_many};
use crate::net::{PerAddress, Taken};
use crate::server::Shared;
use crate::token::constant_time_eq;
use crate::web::account::{self, Visitor};
use crate::web::form::Form;
use crate::web::page::{self, Asking, Notice, Way};
use crate::web::session::new_token;
use crate::web::{Web, failed, from_elsewhere, sign_ups};

/// Longest `state` an app gets back.
const STATE_MAX: usize = 1000;

/// What a request to the consent page carries once it was sent on to itself.
pub(super) const SENT_ON: &str = "sent_on=1";

/// The parameters of [`AUTHORIZE`], none of them twice.
const ASKED: [&str; 7] = [
    "response_type",
    "client_id",
    "redirect_uri",
    "scope",
    "state",
    "code_challenge",
    "code_challenge_method",
];

/// The start of each kind of token, by which a leaked one is known.
const ACCESS: &str = "trva_";
const REFRESH: &str = "trvr_";
const CODE: &str = "trvc_";

/// What an app asks a player for.
struct Ask {
    app: App,
    redirect: RedirectAddress,
    state: Option<String>,
    scopes: Vec<ApiScope>,
    challenge: [u8; 32],
}

/// `GET /.well-known/oauth-authorization-server`.
pub(super) fn metadata(shared: &Shared, request: &Request) -> Response {
    let Some(site) = &shared.auth.public_url else {
        return error(404, "not_found", "auth.public_url is not set");
    };
    let ways = ["client_secret_basic", "client_secret_post", "none"];
    kept(
        request,
        &json!({
            "issuer": site,
            "authorization_endpoint": format!("{site}{AUTHORIZE}"),
            "token_endpoint": format!("{site}{TOKEN}"),
            "device_authorization_endpoint": format!("{site}{}", device::START),
            "revocation_endpoint": format!("{site}{REVOKE}"),
            "scopes_supported": shared.api_scopes().into_iter().map(ApiScope::name).collect::<Vec<_>>(),
            "response_types_supported": ["code"],
            "response_modes_supported": ["query"],
            "grant_types_supported": ["authorization_code", "refresh_token", device::GRANT],
            "token_endpoint_auth_methods_supported": ways,
            "revocation_endpoint_auth_methods_supported": ways,
            "code_challenge_methods_supported": ["S256"],
            "authorization_response_iss_parameter_supported": true,
            "service_documentation": format!("{site}/api"),
        }),
    )
}

/// The consent page and its form.
pub(super) async fn authorize(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    request: &Request,
) -> Response {
    match request.method {
        Method::Get => {
            let query = request.query.as_deref().unwrap_or_default();
            let ask = match read_ask(shared, query).await {
                Ok(ask) => ask,
                Err(answer) => return answer,
            };
            // A visit from another site comes without the sign-in's cookie; one from this page brings it.
            if from_elsewhere(request) && !query.split('&').any(|part| part == SENT_ON) {
                return page::onward_page(&format!("{AUTHORIZE}?{query}&{SENT_ON}"));
            }
            match account::visitor(shared, request).await {
                Ok(Some(visitor)) => show(shared, &visitor, &ask, query, &Notice::None).await,
                Ok(None) => page::sign_in_on(&sign_ups(shared), &Notice::None, Some(query)),
                Err(answer) => answer,
            }
        }
        Method::Post if from_elsewhere(request) => {
            Response::text(403, "this form came from another site")
        }
        Method::Post if full(&web.api.oauth, client) => {
            Response::text(429, "too many requests; wait a minute").with_header("Retry-After", "60")
        }
        Method::Post => decide(shared, request).await,
        Method::Options => {
            Response::text(405, "this address takes GET").with_header("Allow", "GET")
        }
    }
}

/// The app's question in `query`. `Err` answers a wrong one: on a page of trvd's while the app or its redirect
/// address is in doubt, else at that address.
async fn read_ask(shared: &Shared, query: &str) -> Result<Ask, Response> {
    let form = Form::parse(query.as_bytes());
    let wrong = |why: &str| page::wrong_ask_page(400, why);
    if form.repeats(&ASKED) {
        return Err(wrong("The app sent a request with a part in it twice."));
    }
    let client_id = form.text("client_id").to_owned();
    let read = shared
        .store
        .call(move |store| store.oauth().app(&client_id))
        .await;
    let app = match read {
        Ok(Ok(Some(app))) if app.disabled_at.is_none() => app,
        Ok(Ok(_)) => return Err(wrong("This server does not know the app that sent you.")),
        _ => return Err(failed()),
    };
    let redirect = form.text("redirect_uri");
    let known = app.redirects.iter().any(|known| known == redirect);
    let Some(redirect) = RedirectAddress::new(redirect).ok().filter(|_| known) else {
        return Err(wrong(
            "The app wants you sent back to an address it did not register, so this stops here.",
        ));
    };
    let state = form.get("state").map(str::to_owned);
    let back = |code: &str, why: &str| {
        let state = state.as_deref().filter(|state| state.len() <= STATE_MAX);
        let error = [("error", code), ("error_description", why)];
        Err(go_back(shared, &redirect, state, &error))
    };
    if state.as_ref().is_some_and(|state| state.len() > STATE_MAX) {
        return back("invalid_request", "state is too long");
    }
    if form.text("response_type") != "code" {
        return back("unsupported_response_type", "response_type is code");
    }
    if form.text("code_challenge_method") != "S256" {
        return back("invalid_request", "code_challenge_method is S256");
    }
    let mut challenge = [0u8; 32];
    let read = Base64UrlUnpadded::decode(form.text("code_challenge"), &mut challenge);
    if !read.is_ok_and(|read| read.len() == 32) {
        return back(
            "invalid_request",
            "code_challenge is a SHA-256 in base64url",
        );
    }
    let Some(scopes) = scopes_in(form.text("scope")) else {
        return back("invalid_scope", "scope names one that does not exist");
    };
    if scopes.is_empty()
        || !scopes
            .iter()
            .all(|scope| app.scopes.iter().any(|may| may == scope.name()))
    {
        return back(
            "invalid_scope",
            "scope names none, or one this app may not ask for",
        );
    }
    // What an admin has off is left out; the token's `scope` tells the app.
    let on = shared.api_scopes();
    let scopes: Vec<_> = (scopes.into_iter())
        .filter(|scope| on.contains(scope))
        .collect();
    if scopes.is_empty() {
        return back("invalid_scope", "this server has those scopes off");
    }
    Ok(Ask {
        app,
        redirect,
        state,
        scopes,
        challenge,
    })
}

/// The scopes named in `text`, each once, in [`ApiScope::ALL`]'s order.
pub(super) fn scopes_in(text: &str) -> Option<Vec<ApiScope>> {
    let named = text.split(' ').filter(|word| !word.is_empty());
    let named: Vec<ApiScope> = named.map(|word| word.parse().ok()).collect::<Option<_>>()?;
    let scopes = ApiScope::ALL
        .into_iter()
        .filter(|scope| named.contains(scope));
    Some(scopes.collect())
}

/// Sends the browser back to the app at `redirect` with `fields`, its `state` and who answers (RFC 9207).
fn go_back(
    shared: &Shared,
    redirect: &RedirectAddress,
    state: Option<&str>,
    fields: &[(&str, &str)],
) -> Response {
    let mut to = redirect.as_str().to_owned();
    let issuer = shared.auth.public_url.as_deref();
    let more = [("state", state), ("iss", issuer)];
    let more = more
        .iter()
        .filter_map(|(name, value)| Some((*name, (*value)?)));
    for (name, value) in fields.iter().copied().chain(more) {
        to.push(if to.contains('?') { '&' } else { '?' });
        to.push_str(name);
        to.push('=');
        to.push_str(&percent_encoded(value));
    }
    Response::new(303, "text/plain; charset=utf-8", "").with_header("Location", to)
}

fn percent_encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The consent page of `ask`, read from `query`.
async fn show(
    shared: &Shared,
    visitor: &Visitor,
    ask: &Ask,
    query: &str,
    notice: &Notice,
) -> Response {
    let id = visitor.login.account;
    let read = shared
        .store
        .call(move |store| store.accounts().get(id))
        .await;
    let Ok(Ok(Some(player))) = read else {
        return failed();
    };
    let asking = Asking {
        app: &ask.app,
        player: player
            .display_name
            .as_deref()
            .unwrap_or(&visitor.login.login_name),
        way: Way::Back(&ask.redirect),
        scopes: &ask.scopes,
        query,
    };
    page::consent_page(&asking, &visitor.session.csrf(), notice)
}

/// The player's answer on the consent page.
async fn decide(shared: &Arc<Shared>, request: &Request) -> Response {
    let form = Form::parse(&request.body);
    let query = form.text("request");
    let ask = match read_ask(shared, query).await {
        Ok(ask) => ask,
        Err(answer) => return answer,
    };
    let visitor = match account::visitor(shared, request).await {
        Ok(Some(visitor)) => visitor,
        Ok(None) => return page::sign_in_on(&sign_ups(shared), &Notice::None, Some(query)),
        Err(answer) => return answer,
    };
    if !visitor.session.asked_by(form.text("csrf")) {
        let notice = page::whole(
            403,
            "This page was out of date and nothing changed; try again.",
        );
        return show(shared, &visitor, &ask, query, &notice).await;
    }
    let account = visitor.login.account;
    let app = ask.app.id;
    let state = ask.state.as_deref();
    if form.text("answer") != "allow" {
        info!(account = %account, app, "account page: an app refused");
        let error = [
            ("error", "access_denied"),
            ("error_description", "the player refused"),
        ];
        return go_back(shared, &ask.redirect, state, &error);
    }
    let ticked = |scope: &&ApiScope| form.get(&page::scope_field(**scope)).is_some();
    let scopes: Vec<String> = (ask.scopes.iter().filter(ticked))
        .map(|scope| scope.name().to_owned())
        .collect();
    if scopes.is_empty() {
        let notice = page::whole(400, "Tick what the app may see, or refuse.");
        return show(shared, &visitor, &ask, query, &notice).await;
    }
    let Ok(code) = made(CODE) else {
        return failed();
    };
    let asked: Vec<String> = ask.scopes.iter().map(ToString::to_string).collect();
    let (hash, redirect, challenge) = (digest(&code), ask.redirect.clone(), ask.challenge);
    let kept = shared
        .store
        .call(move |store| {
            let consent = Consent {
                app,
                account,
                asked: &asked,
                scopes: &scopes,
                code: hash,
                redirect: redirect.as_str(),
                challenge,
            };
            store.oauth().allow(&consent, OffsetDateTime::now_utc())
        })
        .await;
    if !matches!(kept, Ok(Ok(()))) {
        return failed();
    }
    info!(account = %account, app, "account page: an app allowed");
    go_back(shared, &ask.redirect, state, &[("code", &code)])
}

/// A new secret text that starts with `kind`.
pub(crate) fn made(kind: &str) -> Result<Zeroizing<String>, crate::token::RandomError> {
    let token = new_token()?;
    Ok(Zeroizing::new(format!("{kind}{}", *token)))
}

/// An error as RFC 6749 names it.
pub(super) fn refused(code: &str, why: &str) -> Response {
    let status = if code == "invalid_client" { 401 } else { 400 };
    let answer = Response::json(status, &json!({"error": code, "error_description": why}));
    if status == 401 {
        answer.with_header("WWW-Authenticate", "Basic realm=\"trvd\"")
    } else {
        answer
    }
}

/// The form of `request`, a body of the type apps must send with none of `names` twice.
pub(super) fn sent(request: &Request, names: &[&str]) -> Result<Form, Response> {
    let kind = request.header("content-type").unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim();
    if !kind.eq_ignore_ascii_case("application/x-www-form-urlencoded") {
        let why = "the body is application/x-www-form-urlencoded";
        return Err(refused("invalid_request", why));
    }
    let form = Form::parse(&request.body);
    if form.repeats(names) {
        return Err(refused("invalid_request", "a parameter is there twice"));
    }
    Ok(form)
}

/// The app that `request` is from, unless `client` is past its limit or the app is past its own, which `limit`
/// counts.
pub(super) async fn app_of(
    shared: &Shared,
    limit: &PerAddress<(i64, IpAddr)>,
    api: &Api,
    client: IpAddr,
    request: &Request,
    form: &Form,
) -> Result<(App, Taken), Response> {
    if api.oauth.full(client, Instant::now()) {
        return Err(too_many());
    }
    let app = match named_app(shared, request, form).await {
        Ok(app) => app,
        Err(answer) => {
            if answer.status == 401 {
                api.oauth.note(client, Instant::now());
            }
            return Err(answer);
        }
    };
    let own = app.per_minute.map_or(0, |own| own as usize);
    let max = own.max(limit.max());
    let taken = limit.take((app.id, client), max, Instant::now());
    if taken.passed {
        Ok((app, taken))
    } else {
        shared.api_usage.count(app.id, 429);
        Err(past(taken))
    }
}

/// The app that `request` is from, by its secret when it has one.
async fn named_app(shared: &Shared, request: &Request, form: &Form) -> Result<App, Response> {
    let basic = request.header("authorization").map(|value| {
        let (scheme, coded) = value.split_once(' ')?;
        let pair = Zeroizing::new(Base64::decode_vec(coded.trim()).ok()?);
        let pair = std::str::from_utf8(&pair).ok()?;
        let (id, secret) = pair.split_once(':')?;
        let read = |text: &str| {
            Form::parse(format!("v={text}").as_bytes())
                .text("v")
                .to_owned()
        };
        (scheme.eq_ignore_ascii_case("basic")).then(|| (read(id), Zeroizing::new(read(secret))))
    });
    let (id, secret) = match basic {
        Some(None) => {
            return Err(refused(
                "invalid_client",
                "the Authorization header is not Basic",
            ));
        }
        Some(Some((id, secret))) => {
            if form.get("client_secret").is_some()
                || form.get("client_id").is_some_and(|named| named != id)
            {
                return Err(refused(
                    "invalid_request",
                    "the app names itself in two ways",
                ));
            }
            (id, Some(secret))
        }
        None => {
            let secret = form.get("client_secret");
            let secret = secret.map(|secret| Zeroizing::new(secret.to_owned()));
            (form.text("client_id").to_owned(), secret)
        }
    };
    let read = shared.store.call(move |store| store.oauth().app(&id)).await;
    let app = match read {
        Ok(Ok(app)) => app,
        _ => return Err(refused("temporarily_unavailable", "the server failed")),
    };
    app.filter(|app| app.disabled_at.is_none())
        .filter(|app| match (&app.secret, &secret) {
            (Some(kept), Some(typed)) => {
                let typed = digest(typed);
                let now = OffsetDateTime::now_utc();
                let old = app.old_secret.filter(|(_, until)| *until > now);
                constant_time_eq(kept, &typed)
                    || old.is_some_and(|(old, _)| constant_time_eq(&old, &typed))
            }
            (None, None) => true,
            _ => false,
        })
        .ok_or_else(|| {
            refused(
                "invalid_client",
                "no app has this client_id and client_secret",
            )
        })
}

/// `POST /oauth/token`.
pub(super) async fn token(
    shared: &Arc<Shared>,
    api: &Api,
    client: IpAddr,
    request: &Request,
) -> Response {
    let names = [
        "grant_type",
        "code",
        "redirect_uri",
        "code_verifier",
        "refresh_token",
        "device_code",
        "scope",
        "client_id",
        "client_secret",
    ];
    let form = match sent(request, &names) {
        Ok(form) => form,
        Err(answer) => return answer,
    };
    let on_device = form.text("grant_type") == device::GRANT;
    let limit = if on_device { &api.polls } else { &api.apps };
    match app_of(shared, limit, api, client, request, &form).await {
        Ok((app, taken)) => {
            let (answer, waits) = if on_device {
                device::poll(shared, &app, &form).await
            } else {
                (grant(shared, &app, &form).await, false)
            };
            let status = if waits { 200 } else { answer.status };
            shared.api_usage.count(app.id, status);
            told(answer, taken)
        }
        Err(answer) => answer,
    }
}

/// An access and a refresh token with their digests.
pub(super) fn new_tokens()
-> Result<(Zeroizing<String>, Zeroizing<String>, NewTokens), crate::token::RandomError> {
    let (access, refresh) = (made(ACCESS)?, made(REFRESH)?);
    let new = NewTokens {
        access: digest(&access),
        refresh: digest(&refresh),
    };
    Ok((access, refresh, new))
}

/// The answer that gives an app its tokens.
pub(super) fn issued(access: &str, refresh: &str, scopes: &[String]) -> Response {
    let answer: Value = json!({
        "access_token": access,
        "token_type": "Bearer",
        "expires_in": ACCESS_LIFE.whole_seconds(),
        "refresh_token": refresh,
        "scope": scopes.join(" "),
    });
    Response::json(200, &answer)
}

/// The tokens that `app` asks for in `form`.
async fn grant(shared: &Arc<Shared>, app: &App, form: &Form) -> Response {
    let Ok((access, refresh, new)) = new_tokens() else {
        return refused("temporarily_unavailable", "the server failed");
    };
    let (id, now) = (app.id, OffsetDateTime::now_utc());
    let done = match form.text("grant_type") {
        "authorization_code" => {
            let verifier = form.text("code_verifier");
            let fits = (43..=128).contains(&verifier.len())
                && (verifier.bytes()).all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b));
            if !fits {
                let why = "code_verifier is 43 to 128 letters, digits, - . _ or ~";
                return refused("invalid_request", why);
            }
            let (code, challenge) = (digest(form.text("code")), digest(verifier));
            let redirect = form.text("redirect_uri").to_owned();
            let redeem = shared.store.call(move |store| {
                let of = (redirect.as_str(), &challenge);
                store.oauth().redeem(id, &code, of, &new, now)
            });
            redeem.await
        }
        "refresh_token" => {
            let Some(scopes) = scopes_in(form.text("scope")) else {
                return refused("invalid_scope", "scope names one that does not exist");
            };
            let scopes: Vec<String> = scopes.iter().map(ToString::to_string).collect();
            let token = digest(form.text("refresh_token"));
            let turn = shared
                .store
                .call(move |store| store.oauth().refresh(id, &token, &scopes, &new, now));
            turn.await
        }
        _ => {
            let why = "grant_type is authorization_code, refresh_token or the device code's";
            return refused("unsupported_grant_type", why);
        }
    };
    match done {
        Ok(Ok(Exchange::Done(account, scopes))) => {
            info!(account = %account, app = id, "API: tokens issued");
            issued(&access, &refresh, &scopes)
        }
        Ok(Ok(Exchange::Reused(account))) => {
            warn!(account = %account, app = id, "API: a code or refresh token used twice; its tokens end");
            refused("invalid_grant", "it was used before, so its tokens ended")
        }
        Ok(Ok(Exchange::Refused)) => refused("invalid_grant", "it does not work, or no longer"),
        Ok(Ok(Exchange::Scope)) => refused("invalid_scope", "the player did not allow that scope"),
        _ => refused("temporarily_unavailable", "the server failed"),
    }
}

/// `POST /oauth/revoke`: 200 whether or not the token was one.
pub(super) async fn revoke(
    shared: &Arc<Shared>,
    api: &Api,
    client: IpAddr,
    request: &Request,
) -> Response {
    let form = match sent(request, &["token", "client_id", "client_secret"]) {
        Ok(form) => form,
        Err(answer) => return answer,
    };
    match app_of(shared, &api.apps, api, client, request, &form).await {
        Ok((app, taken)) => {
            let answer = end(shared, app.id, &form).await;
            shared.api_usage.count(app.id, answer.status);
            told(answer, taken)
        }
        Err(answer) => answer,
    }
}

/// Ends the token in `form` of app `app`.
async fn end(shared: &Arc<Shared>, app: i64, form: &Form) -> Response {
    let Some(token) = form.get("token").map(digest) else {
        return refused("invalid_request", "token is missing");
    };
    let ended = shared
        .store
        .call(move |store| store.oauth().revoke(app, &token))
        .await;
    match ended {
        Ok(Ok(())) => Response::json(200, &json!({})),
        _ => refused("temporarily_unavailable", "the server failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_are_named_whole() {
        let scopes = scopes_in("clubs profile  clubs").unwrap();
        assert_eq!(scopes, [ApiScope::Profile, ApiScope::Clubs]);
        assert_eq!(scopes_in("").unwrap(), []);
        assert!(scopes_in("profile email").is_none());
        assert!(scopes_in("Profile").is_none());
    }

    #[test]
    fn what_goes_back_stays_a_value() {
        assert_eq!(percent_encoded("aZ9-._~"), "aZ9-._~");
        assert_eq!(
            percent_encoded("a&b=c#d\r\n é"),
            "a%26b%3Dc%23d%0D%0A%20%C3%A9"
        );
    }
}
