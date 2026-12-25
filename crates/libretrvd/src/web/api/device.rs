//! How an app on a device without a browser gets a player's consent (RFC 8628): it shows a short code, the player
//! types it on [`PAGE`] and answers there, and the app asks [`super::TOKEN`] until then.

use std::net::IpAddr;
use std::sync::Arc;

use libretrv_admin::ApiScope;
use libretrv_admin::http::{Method, Request, Response};
use libretrv_store::auth::digest;
use libretrv_store::devices::{DEVICE_EVERY, DEVICE_LIFE, Polled};
use libretrv_store::oauth::{App, SignIn};
use serde_json::json;
use time::OffsetDateTime;
use tokio::time::Instant;
use tracing::info;

use super::oauth::{SENT_ON, allowed, app_of, asked_of, made, new_tokens, refused, sent};
use super::{Api, full, openid, told};
use crate::server::Shared;
use crate::token::{RandomError, fill_random};
use crate::web::account::{self, Visitor};
use crate::web::form::Form;
use crate::web::page::{self, Asking, Notice, Way};
use crate::web::{Web, failed, from_elsewhere, sign_ups};

/// Where an app starts, and the page where a player types its code.
pub(super) const START: &str = "/oauth/device_authorization";
pub(crate) const PAGE: &str = "/oauth/device";

pub(super) const GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

const CODE: &str = "trvd_";

/// The characters of a player's code: no vowels, digits or Y, so none looks like another and it spells nothing.
const LETTERS: &[u8; 20] = b"BCDFGHJKLMNPQRSTVWXZ";
const HALF: usize = 4;

/// A fresh code for a player to type.
fn new_code() -> Result<String, RandomError> {
    // Bytes past the last whole multiple of the letters are drawn again, so each letter is as likely.
    let limit = 256 - 256 % LETTERS.len();
    let mut code = String::with_capacity(2 * HALF + 1);
    while code.len() < 2 * HALF {
        let mut bytes = [0u8; 16];
        fill_random(&mut bytes)?;
        let fair = bytes.iter().map(|&byte| usize::from(byte));
        for byte in fair.filter(|byte| *byte < limit) {
            if code.len() < 2 * HALF {
                code.push(char::from(LETTERS[byte % LETTERS.len()]));
            }
        }
    }
    code.insert(HALF, '-');
    Ok(code)
}

/// The code a player typed, as [`new_code`] writes it; `None` when it cannot be one.
fn read_code(typed: &str) -> Option<String> {
    let mut code: String = typed
        .chars()
        .filter(|c| !matches!(c, '-' | ' '))
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let fits = code.len() == 2 * HALF && code.bytes().all(|b| LETTERS.contains(&b));
    fits.then(|| {
        code.insert(HALF, '-');
        code
    })
}

/// `POST /oauth/device_authorization`.
pub(super) async fn start(
    shared: &Arc<Shared>,
    api: &Api,
    client: IpAddr,
    request: &Request,
) -> Response {
    let form = match sent(request, &["client_id", "client_secret", "scope"]) {
        Ok(form) => form,
        Err(answer) => return answer,
    };
    let (app, taken) = match app_of(shared, &api.apps, api, client, request, &form).await {
        Ok(proven) => proven,
        Err(answer) => return answer,
    };
    // Anyone can name an app without a secret, and fill the codes that wait.
    let answer = if app.secret.is_none() && full(&api.devices, client) {
        super::too_many()
    } else {
        begin(shared, &app, &form).await
    };
    shared.api_usage.count(app.id, answer.status);
    told(answer, taken)
}

async fn begin(shared: &Arc<Shared>, app: &App, form: &Form) -> Response {
    let Some(site) = &shared.auth.public_url else {
        return refused("temporarily_unavailable", "auth.public_url is not set");
    };
    let on = shared.api_scopes();
    let asked = asked_of(shared, app, form.text("scope")).filter(|scopes| {
        let may = |scope: &ApiScope| app.scopes.iter().any(|may| may == scope.name());
        scopes.iter().all(may)
    });
    let asked: Vec<String> = asked
        .into_iter()
        .flatten()
        .filter(|scope| on.contains(scope))
        .map(|scope| scope.name().to_owned())
        .collect();
    if asked.is_empty() {
        let why = "scope names none, or one that this app may not ask for or the server has off";
        return refused("invalid_scope", why);
    }
    let (Ok(device), Ok(user)) = (made(CODE), new_code()) else {
        return refused("temporarily_unavailable", "the server failed");
    };
    let (id, hashes) = (app.id, (digest(&device), digest(&user)));
    let begun = shared.store.call(move |store| {
        let hashes = (&hashes.0, &hashes.1);
        (store.oauth()).start_device(id, hashes, &asked, OffsetDateTime::now_utc())
    });
    if !matches!(begun.await, Ok(Ok(true))) {
        return refused("temporarily_unavailable", "try again in a while");
    }
    Response::json(
        200,
        &json!({
            "device_code": *device,
            "user_code": user,
            "verification_uri": format!("{site}{PAGE}"),
            "verification_uri_complete": format!("{site}{PAGE}?user_code={user}"),
            "expires_in": DEVICE_LIFE.whole_seconds(),
            "interval": DEVICE_EVERY,
        }),
    )
}

/// The answer to an app that asks whether its player answered, and whether it has only to wait.
pub(super) async fn poll(shared: &Arc<Shared>, app: &App, form: &Form) -> (Response, bool) {
    let Some(device) = form.get("device_code").map(digest) else {
        return (refused("invalid_request", "device_code is missing"), false);
    };
    let broken = || refused("temporarily_unavailable", "the server failed");
    let Ok((access, refresh, new)) = new_tokens() else {
        return (broken(), false);
    };
    let id = app.id;
    let polled = shared.store.call(move |store| {
        let now = OffsetDateTime::now_utc();
        store.oauth().poll_device(id, &device, &new, now)
    });
    let answer = match polled.await {
        Ok(Ok(Polled::Done(account, scopes))) => {
            info!(account = %account, app = id, "API: tokens issued to a device");
            let of = (account, &*scopes);
            openid::issued(shared, app, of, SignIn::default(), (&access, &refresh)).await
        }
        Ok(Ok(Polled::Pending)) => {
            let why = "the player did not answer yet";
            return (refused("authorization_pending", why), true);
        }
        Ok(Ok(Polled::Slower)) => {
            let why = "wait 5 seconds longer between two questions from now on";
            return (refused("slow_down", why), true);
        }
        Ok(Ok(Polled::Denied)) => refused("access_denied", "the player refused"),
        Ok(Ok(Polled::Expired)) => refused("expired_token", "the code is too old; start again"),
        Ok(Ok(Polled::Refused)) => refused("invalid_grant", "it does not work, or no longer"),
        _ => broken(),
    };
    (answer, false)
}

/// The page where a player types a code and answers the app that has it.
pub(super) async fn page(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    request: &Request,
) -> Response {
    let query = Form::parse(request.query.as_deref().unwrap_or_default().as_bytes());
    let form = match request.method {
        Method::Get => query,
        Method::Post if from_elsewhere(request) => {
            return Response::text(403, "this form came from another site");
        }
        Method::Post if full(&web.api.oauth, client) => {
            return Response::text(429, "too many requests; wait a minute")
                .with_header("Retry-After", "60");
        }
        Method::Post => Form::parse(&request.body),
        Method::Options => {
            return Response::text(405, "this address takes GET").with_header("Allow", "GET");
        }
    };
    let typed = read_code(form.text("user_code"));
    let code = typed.as_deref().unwrap_or_default();
    if request.method == Method::Get && from_elsewhere(request) && form.get("sent_on").is_none() {
        // The sign-in's cookie comes only with a visit from this site.
        return page::onward_page(&format!("{PAGE}?user_code={code}&{SENT_ON}"));
    }
    let visitor = match account::visitor(shared, request).await {
        Ok(Some(visitor)) => visitor,
        Ok(None) => {
            let next = format!("user_code={code}");
            return page::sign_in_on(&sign_ups(shared), &Notice::None, Some(&next));
        }
        Err(answer) => return answer,
    };
    let csrf = visitor.session.csrf();
    let ask_again = |status, why| page::device_page(code, &csrf, &page::whole(status, why));
    if request.method == Method::Get {
        return page::device_page(code, &csrf, &Notice::None);
    }
    if !visitor.session.asked_by(form.text("csrf")) {
        let why = "This page was out of date and nothing changed; try again.";
        return ask_again(403, why);
    }
    let (api, now) = (&web.api, Instant::now());
    let account = visitor.login.account;
    if api.guesses.full(account, now) || api.guesses_from.full(client, now) {
        let why = "Too many codes that do not work. Wait 15 minutes and try again.";
        return ask_again(429, why);
    }
    let found = match &typed {
        None => None,
        Some(code) => {
            let user = digest(code);
            let read = shared
                .store
                .call(move |store| store.oauth().device_ask(&user, OffsetDateTime::now_utc()));
            match read.await {
                Ok(Ok(found)) => found,
                _ => return failed(),
            }
        }
    };
    let Some((app, asked)) = found else {
        api.guesses.note(account, now);
        api.guesses_from.note(client, now);
        let why = "This code does not work. Check it on your device, or start there again.";
        return ask_again(400, why);
    };
    answer(shared, &visitor, &form, (&app, &asked), code).await
}

/// Asks `visitor` about `app` and its scopes `asked` under `code`, or keeps the answer that `form` has.
async fn answer(
    shared: &Arc<Shared>,
    visitor: &Visitor,
    form: &Form,
    (app, asked): (&App, &[String]),
    code: &str,
) -> Response {
    let on = shared.api_scopes();
    let asked: Vec<ApiScope> = (asked.iter().filter_map(|scope| scope.parse().ok()))
        .filter(|scope| on.contains(scope))
        .collect();
    let account = visitor.login.account;
    let show = async |notice: Notice| {
        let read = shared
            .store
            .call(move |store| store.accounts().get(account));
        let Ok(Ok(Some(player))) = read.await else {
            return failed();
        };
        let name = player.display_name.as_deref();
        let asking = Asking {
            app,
            player: name.unwrap_or(&visitor.login.login_name),
            way: Way::Device,
            scopes: &asked,
            query: code,
        };
        page::consent_page(&asking, &visitor.session.csrf(), &notice)
    };
    let allows = match form.get("answer") {
        Some("allow") => true,
        Some("refuse") => false,
        _ => return show(Notice::None).await,
    };
    let scopes: Vec<String> = (asked.iter())
        .filter(|scope| allows && allowed(form, **scope))
        .map(|scope| scope.name().to_owned())
        .collect();
    if allows && scopes.is_empty() {
        let notice = page::whole(400, "Tick what the app may see, or refuse.");
        return show(notice).await;
    }
    let user = digest(code);
    let kept = shared.store.call(move |store| {
        let now = OffsetDateTime::now_utc();
        (store.oauth()).answer_device(account, &user, &scopes, now)
    });
    match kept.await {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => {
            let why = "This code does not work any more. Start again on your device.";
            return page::device_page("", &visitor.session.csrf(), &page::whole(400, why));
        }
        _ => return failed(),
    }
    info!(account = %account, app = app.id, allows, "account page: a device answered");
    page::device_done_page(&app.name, allows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_read_as_it_is_typed() {
        for _ in 0..50 {
            let code = new_code().unwrap();
            assert_eq!(code.len(), 9);
            assert_eq!(read_code(&code).as_deref(), Some(code.as_str()));
            let typed = format!(" {} ", code.to_lowercase().replace('-', " "));
            assert_eq!(read_code(&typed), Some(code));
        }
        for wrong in [
            "",
            "BCDF-GHJ",
            "BCDF-GHJKL",
            "BCDF-GHJA",
            "BCDF-GHJ1",
            "BCDF_GHJK",
            "\u{e9}BCDFGH",
        ] {
            assert_eq!(read_code(wrong), None, "{wrong}");
        }
    }
}
