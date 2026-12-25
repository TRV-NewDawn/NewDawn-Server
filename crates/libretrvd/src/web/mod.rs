//! trvd's login endpoint and account page (`listen.auth`, `auth.mode: libre`), plain HTTP behind
//! Caddy or `tailscale serve`.

mod account;
mod form;
pub(crate) mod launcher;
mod page;
pub(crate) mod session;

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use ipnet::IpNet;
use libretrv_admin::http::{self, Method, Request, Response};
use libretrv_store::AccountId;
use libretrv_store::auth::{AuthRefusal, Login, SignedUp};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::time::Instant;
use tracing::{debug, info, warn};
use zeroize::Zeroizing;

use crate::identity::tickets::{self, Holder};
use crate::identity::{self, Lookup, SignUpError, Verdict, password};
use crate::net::{PerAddress, canonical_ip};
use crate::server::Shared;
use form::Form;
use page::{FormName, Notice, Refusal, SignUps};

/// Failed password checks an address may make in a minute.
pub(crate) const FAILURES_PER_MINUTE: usize = 5;

/// Sign-ups an address may post in an hour.
pub(crate) const SIGN_UPS_PER_HOUR: usize = 10;

/// argon2 hashes at once.
const HASHING: usize = 2;

/// Requests served at once; more wait in the listen queue.
const CONNECTIONS: usize = 64;

/// What the endpoint's connections share.
struct Web {
    failures: PerAddress,
    sign_ups: PerAddress,
    hashing: Semaphore,
}

/// Serves `listener` until trvd shuts down.
pub(crate) fn serve(shared: &Arc<Shared>, listener: TcpListener) {
    let web = Arc::new(Web {
        failures: PerAddress::new(Duration::from_secs(60), FAILURES_PER_MINUTE),
        sign_ups: PerAddress::new(Duration::from_secs(3600), SIGN_UPS_PER_HOUR),
        hashing: Semaphore::new(HASHING),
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
                        answer(&shared, &web, stream, peer).await;
                        drop(permit);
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

async fn answer(shared: &Arc<Shared>, web: &Web, mut stream: TcpStream, peer: SocketAddr) {
    let response = match http::read_request(&mut stream).await {
        Ok(request) => {
            let client = client_address(peer.ip(), &request, &shared.auth.trusted_proxies);
            let response = route(shared, web, client, &request).await;
            debug!(path = %request.path, status = response.status, "login endpoint");
            response
        }
        Err(http::ParseError::Closed) => return,
        Err(error) => Response::text(error.status(), error.to_string()),
    };
    let _ = stream.write_all(&response.to_bytes()).await;
    let _ = stream.shutdown().await;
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
    let web_signup = shared.auth.web_signup;
    match (request.method, request.path.as_str()) {
        (Method::Post, "/auth/v1_2") => {
            login(shared, web, client, &Form::parse(&request.body)).await
        }
        (Method::Post, _) if from_elsewhere(request) => {
            Response::text(403, "this form came from another site")
        }
        (Method::Get, "/launcher.json") => launcher::details(shared),
        (Method::Post, "/launcher/signin") => {
            launcher::sign_in(shared, web, client, &Form::parse(&request.body)).await
        }
        (Method::Post, "/launcher/resume") => {
            launcher::resume(shared, client, &Form::parse(&request.body)).await
        }
        (Method::Post, "/launcher/signout") => {
            launcher::sign_out(shared, &Form::parse(&request.body)).await
        }
        (Method::Get, "/") => account::front(shared, request).await,
        (Method::Get, "/join") if web_signup => page::join_page(&sign_ups(shared), &Notice::None),
        (Method::Post, "/register") if web_signup => {
            match sign_up(shared, web, client, &Form::parse(&request.body)).await {
                Ok(done) => see(done),
                Err(refused) => {
                    let field = refused.field.unwrap_or_default();
                    info!(peer = %client, field, why = refused.why, "account page: a sign-up refused");
                    page::join_page(&sign_ups(shared), &Notice::Refused(refused))
                }
            }
        }
        (Method::Post, "/signin") => account::sign_in(shared, web, client, request).await,
        (
            Method::Post,
            "/signout" | "/signout-everywhere" | "/password" | "/name" | "/data" | "/delete",
        ) => account::act(shared, web, client, request).await,
        _ => Response::text(404, "not found"),
    }
}

/// Whether the browser says another site made `request`. `Origin` cannot tell: the pages' own
/// forms send `null`, under their `Referrer-Policy`.
fn from_elsewhere(request: &Request) -> bool {
    let site = request.header("sec-fetch-site");
    site.is_some_and(|site| !matches!(site, "same-origin" | "none"))
}

/// How a player signs up now and the site's notice, for the pages.
fn sign_ups(shared: &Shared) -> SignUps {
    SignUps {
        rules: shared.sign_up_rules(),
        in_game: shared.login_window_rules(),
        here: shared.auth.web_signup,
        site_notice: shared.moderation.site().notice,
    }
}

/// The way back to the page after a form, which says `done` there (`account::done`).
fn see(done: &str) -> Response {
    Response::new(303, "text/plain; charset=utf-8", "")
        .with_header("Location", format!("/?done={done}"))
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
    }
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
    let name = login_name.to_owned();
    let looked = shared
        .store
        .call(move |store| identity::look_up(store, &name, now))
        .await;
    let login = match looked {
        Ok(Ok(Lookup::Check(login))) => login,
        Ok(Ok(Lookup::Locked(login))) => {
            web.failures.note(client, Instant::now());
            refused(Some(login.account), "locked");
            return Some(Verdict::Locked);
        }
        _ => return None,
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
        Verdict::Accepted(_) => {}
        Verdict::NotAuthorized { reason, .. } => refused(account, reason),
        Verdict::Refused | Verdict::Locked => {
            web.failures.note(client, Instant::now());
            refused(account, "wrong");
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
    let name = login_name.to_owned();
    let looked = shared
        .store
        .call(move |store| identity::look_up(store, &name, now))
        .await;
    let login = match looked {
        Ok(Ok(Lookup::Check(Some(login)))) => login,
        Ok(Ok(Lookup::Check(None))) => {
            return begin_sign_up(shared, web, client, login_name, typed).await;
        }
        Ok(Ok(Lookup::Locked(login))) => {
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
    let kept = login.clone();
    let verdict = shared
        .store
        .call(move |store| identity::conclude(store, Some(login), matched, now))
        .await;
    match verdict {
        Ok(Ok(Verdict::Accepted(login))) => issue(shared, &key, client, &login, None).await,
        Ok(Ok(Verdict::NotAuthorized { account, reason })) => {
            info!(account = %account, reason, "login endpoint: the right password, not authorized");
            match tickets::not_authorized(&key, Holder::from(&kept), now) {
                Ok(ticket) => ticket_answer(&ticket),
                Err(_) => refused(),
            }
        }
        _ => {
            web.failures.note(client, Instant::now());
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
    match make_ticket(shared, key, client, login, resets).await {
        Some(ticket) => ticket_answer(&ticket),
        None => Response::text(503, "the server failed"),
    }
}

/// The ticket that [`issue`] answers with.
async fn make_ticket(
    shared: &Arc<Shared>,
    key: &Arc<Zeroizing<Vec<u8>>>,
    client: IpAddr,
    login: &Login,
    resets: Option<String>,
) -> Option<libretrv_codec::LocalTicket> {
    let when = (time::OffsetDateTime::now_utc(), shared.auth.ticket_lifetime);
    let bound = shared.auth.bind_address.then_some(client);
    let (key, login) = (Arc::clone(key), login.clone());
    let account = login.account;
    let issued = shared
        .store
        .call(move |store| {
            let holder = Holder::from(&login);
            tickets::issue(store, &key, holder, bound, when, resets.as_deref())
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
    let fits = libretrv_store::auth::is_login_name(login_name) && password::acceptable(typed);
    if !matches!(may, Ok(Ok(true))) || !fits || web.sign_ups.full(client, Instant::now()) {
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
    if !password::acceptable(typed) {
        return None;
    }
    let (account, now) = (login.account, time::OffsetDateTime::now_utc());
    let pending = shared
        .store
        .call(move |store| store.auth().has_setup_code(Some(account), now))
        .await;
    if !matches!(pending, Ok(Ok(true))) {
        return None;
    }
    let hash = web.hash(typed).await?;
    info!(account = %account, "login endpoint: a new password for a reset; it waits for the code");
    Some(issue(shared, &key, client, login, Some(hash)).await)
}

/// `POST /register`: the sign-up of `form` under the rules in force; the word [`see`] takes. Each
/// one whose name and passwords fit counts against its address, with a code or without.
async fn sign_up(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    form: &Form,
) -> Result<&'static str, Refusal> {
    let rules = shared.sign_up_rules();
    let admission = rules.admission();
    let which = match (admission.open, admission.invites) {
        (true, _) if form.get("code").is_none() => FormName::SignUp,
        (false, true) => FormName::SignUp,
        _ => FormName::Code,
    };
    let login_name = form.text("login").trim();
    let refuse = |status, field, why: &str| Refusal {
        typed: login_name.to_owned(),
        ..refusal(status, which, field, why)
    };
    if shared.auth.ticket_key.is_none() {
        return Err(refuse(503, None, "Sign-up is off: auth.mode is glyph."));
    }
    let now = Instant::now();
    if web.sign_ups.full(client, now) {
        let why = "Too many sign-ups from this address; try again in an hour.";
        return Err(refuse(429, None, why));
    }
    let wrong = |error: &SignUpError| {
        let field = match error {
            SignUpError::Name | SignUpError::Refused(AuthRefusal::NameTaken) => Some("login"),
            SignUpError::Password => Some("password"),
            SignUpError::Mismatch => Some("password2"),
            SignUpError::CodeForm
            | SignUpError::Refused(AuthRefusal::CodeRequired | AuthRefusal::CodeRefused) => {
                Some("code")
            }
            SignUpError::Refused(_) | SignUpError::Failed => None,
        };
        let status = if *error == SignUpError::Failed {
            503
        } else {
            400
        };
        refuse(status, field, &sentence(&error.to_string()))
    };
    let checked = identity::read_sign_up(
        login_name,
        form.text("password"),
        form.text("password2"),
        form.text("code"),
    )
    .map_err(|error| wrong(&error))?;
    web.sign_ups.note(client, now);
    if checked.code.is_none() && which == FormName::Code {
        let (status, why) = if admission.open {
            (400, "Type the code your admin gave you.")
        } else {
            let why = "Sign-ups are closed; only a code for an account you already have works now.";
            (403, why)
        };
        return Err(refuse(status, Some("code"), why));
    }
    if checked.code.is_none() && !admission.open {
        return Err(wrong(&SignUpError::Refused(AuthRefusal::CodeRequired)));
    }
    let Some(hash) = web.hash(checked.password).await else {
        return Err(wrong(&SignUpError::Failed));
    };
    let (name, code) = (checked.login_name.to_owned(), checked.code);
    let done = shared
        .store
        .call(move |store| identity::finish_sign_up(store, rules, &name, code, &hash))
        .await
        .unwrap_or(Err(SignUpError::Failed));
    match done {
        Ok(SignedUp::Created { account, approved }) => {
            info!(account = %account, approved, "sign-up: account made");
            Ok(if approved { "made" } else { "waiting" })
        }
        Ok(SignedUp::SetUp { account }) => {
            info!(account = %account, "sign-up: a setup code set a login");
            Ok("set")
        }
        Err(error) => Err(wrong(&error)),
    }
}
