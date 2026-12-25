//! `/developer`: a signed-in player asks for an app of the HTTP API, and makes the secret of one it got.

use std::net::IpAddr;
use std::sync::Arc;

use libretrv_admin::http::{Method, Request, Response};
use libretrv_admin::{
    APP_ABOUT_MAX, APP_NAME_MAX, APP_REDIRECTS_MAX, ApiPart, ApiScope, RedirectAddress, WebAddress,
};
use libretrv_store::StoreError;
use libretrv_store::app_requests::{AppRequest, Asked};
use libretrv_store::auth::digest;
use libretrv_store::oauth::{App, NewApp};
use time::OffsetDateTime;
use tokio::time::Instant;
use tracing::info;

use super::account::{Visitor, visitor};
use super::form::Form;
use super::page::{self, FormName, Notice, Refusal, scope_field};
use super::{Web, failed, refusal, sentence, sign_ups, to};
use crate::admin::api::SECRET;
use crate::server::Shared;

pub(super) const PAGE: &str = "/developer";
pub(super) const NEW_SECRET: &str = "/developer/secret";

/// Requests for an app from one address in an hour.
pub(super) const ASKED_PER_HOUR: usize = 10;

/// What the page shows.
pub(super) struct Developer {
    pub(super) now: OffsetDateTime,
    pub(super) player: String,
    /// The player's apps.
    pub(super) apps: Vec<App>,
    /// The last request.
    pub(super) last: Option<AppRequest>,
    /// What an app may ask for now; `None` while the API is off.
    pub(super) scopes: Option<Vec<ApiScope>>,
}

/// A form as it was typed.
#[derive(Default)]
pub(super) struct Typed {
    pub(super) name: String,
    pub(super) about: String,
    pub(super) homepage: String,
    pub(super) redirects: String,
    pub(super) scopes: Vec<ApiScope>,
    pub(super) public: bool,
}

impl Typed {
    fn of(form: &Form) -> Self {
        let text = |name| form.text(name).trim().to_owned();
        let ticked = |scope: &ApiScope| form.get(&scope_field(*scope)).is_some();
        Self {
            name: text("name"),
            about: text("about"),
            homepage: text("homepage"),
            redirects: text("redirects"),
            scopes: ApiScope::ALL.into_iter().filter(ticked).collect(),
            public: form.get("public").is_some(),
        }
    }
}

/// Answers `GET` and `POST` of [`PAGE`] and the addresses under it.
pub(super) async fn answer(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    request: &Request,
) -> Response {
    let visitor = match visitor(shared, request).await {
        Ok(Some(visitor)) => visitor,
        Ok(None) => {
            let notice = page::whole(401, "Sign in first, then open the developer page again.");
            return page::sign_in_page(&sign_ups(shared), &notice);
        }
        Err(answer) => return answer,
    };
    if request.method == Method::Get {
        return show(shared, &visitor, &Notice::None, &Typed::default()).await;
    }
    let form = Form::parse(&request.body);
    let typed = Typed::of(&form);
    if !visitor.session.asked_by(form.text("csrf")) {
        let why = "This page was out of date and nothing changed; try again.";
        return show(shared, &visitor, &page::whole(403, why), &typed).await;
    }
    let done = if request.path == NEW_SECRET {
        new_secret(shared, &visitor, &form).await
    } else {
        ask(shared, web, client, &visitor, &typed).await
    };
    match done {
        Ok(answer) => answer,
        Err(refused) => show(shared, &visitor, &Notice::Refused(refused), &typed).await,
    }
}

async fn show(shared: &Shared, visitor: &Visitor, notice: &Notice, typed: &Typed) -> Response {
    let account = visitor.login.account;
    let read = shared
        .store
        .call(move |store| {
            let name = store
                .accounts()
                .get(account)?
                .and_then(|row| row.display_name);
            let mut requests = store.app_requests();
            Ok::<_, StoreError>((name, requests.apps_of(account)?, requests.last_of(account)?))
        })
        .await;
    let Ok(Ok((name, apps, last))) = read else {
        return failed();
    };
    let on = |scope: &ApiScope| shared.api_part_on(ApiPart::Own(*scope));
    let view = Developer {
        now: OffsetDateTime::now_utc(),
        player: name.unwrap_or_else(|| visitor.login.login_name.clone()),
        apps,
        last,
        scopes: (shared.api_on()).then(|| ApiScope::ALL.into_iter().filter(on).collect()),
    };
    page::developer_page(&view, &visitor.session.csrf(), notice, typed)
}

async fn ask(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    visitor: &Visitor,
    typed: &Typed,
) -> Result<Response, Refusal> {
    let refuse = |status, field, why: &str| Err(refusal(status, FormName::App, field, why));
    if !shared.api_on() {
        return refuse(503, None, "Apps cannot read this server now.");
    }
    for (field, text, max) in [
        ("name", &typed.name, APP_NAME_MAX),
        ("about", &typed.about, APP_ABOUT_MAX),
    ] {
        if text.is_empty() || text.chars().count() > max || text.chars().any(char::is_control) {
            let why = format!("Write 1 to {max} characters on one line.");
            return refuse(400, Some(field), &why);
        }
    }
    let homepage = match typed.homepage.as_str() {
        "" => None,
        homepage => match WebAddress::new(homepage) {
            Ok(address) => Some(String::from(address)),
            Err(error) => return refuse(400, Some("homepage"), &sentence(&error.to_string())),
        },
    };
    let mut redirects = Vec::new();
    for address in typed.redirects.split_whitespace() {
        match RedirectAddress::new(address) {
            Ok(address) => redirects.push(String::from(address)),
            Err(error) => return refuse(400, Some("redirects"), &sentence(&error.to_string())),
        }
    }
    if !(1..=APP_REDIRECTS_MAX).contains(&redirects.len()) {
        let why = format!("Write 1 to {APP_REDIRECTS_MAX} addresses.");
        return refuse(400, Some("redirects"), &why);
    }
    let on = |scope: &&ApiScope| shared.api_part_on(ApiPart::Own(**scope));
    let scopes: Vec<String> = (typed.scopes.iter().filter(on))
        .map(ToString::to_string)
        .collect();
    if scopes.is_empty() {
        return refuse(400, Some("scopes"), "Tick at least one.");
    }
    let now = Instant::now();
    if web.app_requests.full(client, now) {
        let why = "Too many requests came from this address; try again in an hour.";
        return refuse(429, None, why);
    }
    web.app_requests.note(client, now);
    let account = visitor.login.account;
    let (name, about, public) = (typed.name.clone(), typed.about.clone(), typed.public);
    let asked = shared
        .store
        .call(move |store| {
            let app = NewApp {
                client_id: "",
                name: &name,
                about: &about,
                homepage: homepage.as_deref(),
                secret: (!public).then_some([0; 32]),
                redirects: &redirects,
                scopes: &scopes,
            };
            let now = OffsetDateTime::now_utc();
            store.app_requests().ask(account, &app, now)
        })
        .await;
    match asked {
        Ok(Ok(Asked::Filed(id))) => {
            info!(account = %account, request = id, "developer page: an app is asked for");
            Ok(to(PAGE))
        }
        Ok(Ok(Asked::Waiting)) => refuse(409, None, "Your last request still waits for an answer."),
        Ok(Ok(Asked::TooMany)) => refuse(
            429,
            None,
            "You asked for too many apps today; try again tomorrow.",
        ),
        Ok(Ok(Asked::KeptOut)) => refuse(
            403,
            None,
            "Your account cannot log in to the game now, so it cannot ask.",
        ),
        _ => Ok(failed()),
    }
}

/// Shows an app's new secret, once; the one before stops.
async fn new_secret(shared: &Shared, visitor: &Visitor, form: &Form) -> Result<Response, Refusal> {
    let account = visitor.login.account;
    let app: i64 = form.text("app").parse().unwrap_or_default();
    let Ok(secret) = super::api::made(SECRET) else {
        return Ok(failed());
    };
    let hash = digest(&secret);
    let renewed = shared
        .store
        .call(move |store| store.app_requests().renew_own_secret(account, app, hash))
        .await;
    match renewed {
        Ok(Ok(Some(app))) => {
            info!(account = %account, app = app.id, "developer page: a new secret is made");
            Ok(page::secret_page(&app, &secret))
        }
        Ok(Ok(None)) => Err(Refusal::of_page(404, "That app is not yours.")),
        _ => Ok(failed()),
    }
}
