//! trv-admin-gui: a local web page for every admin method of trvd, over trvd's admin socket
//! (docs/admin-gui.md).

mod api;
pub mod auth;
mod log;

use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use libretrv_admin::results::BackupPart;
use libretrv_admin::{
    AdminClient, AdminError, BackupReadParams, ClientError, Request as AdminRequest,
};
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

use crate::auth::Token;
use libretrv_admin::http::{self, Method, Response};

const INDEX_HTML: &str = include_str!("../assets/index.html");
/// The page's scripts by path: the shell, its kit and one module per area.
const SCRIPTS: [(&str, &str); 32] = [
    ("/areas.js", include_str!("../assets/areas.js")),
    ("/controls.js", include_str!("../assets/controls.js")),
    ("/data.js", include_str!("../assets/data.js")),
    ("/admins.js", include_str!("../assets/admins.js")),
    ("/app.js", include_str!("../assets/app.js")),
    ("/chart.js", include_str!("../assets/chart.js")),
    ("/ui.js", include_str!("../assets/ui.js")),
    ("/overview.js", include_str!("../assets/overview.js")),
    ("/players.js", include_str!("../assets/players.js")),
    ("/items.js", include_str!("../assets/items.js")),
    ("/progress.js", include_str!("../assets/progress.js")),
    ("/give.js", include_str!("../assets/give.js")),
    ("/goals.js", include_str!("../assets/goals.js")),
    ("/showcase.js", include_str!("../assets/showcase.js")),
    ("/worlds.js", include_str!("../assets/worlds.js")),
    ("/maps.js", include_str!("../assets/maps.js")),
    ("/worldmap.js", include_str!("../assets/worldmap.js")),
    ("/clubs.js", include_str!("../assets/clubs.js")),
    ("/access.js", include_str!("../assets/access.js")),
    ("/pages.js", include_str!("../assets/pages.js")),
    ("/setup.js", include_str!("../assets/setup.js")),
    ("/server.js", include_str!("../assets/server.js")),
    ("/timeline.js", include_str!("../assets/timeline.js")),
    ("/money.js", include_str!("../assets/money.js")),
    ("/schedule.js", include_str!("../assets/schedule.js")),
    ("/links.js", include_str!("../assets/links.js")),
    ("/webhooks.js", include_str!("../assets/webhooks.js")),
    ("/network.js", include_str!("../assets/network.js")),
    ("/mail.js", include_str!("../assets/mail.js")),
    ("/inbox.js", include_str!("../assets/inbox.js")),
    ("/namestyle.js", include_str!("../assets/namestyle.js")),
    ("/tools.js", include_str!("../assets/tools.js")),
];
const APP_CSS: &str = include_str!("../assets/app.css");

/// Where the page's token goes in [`INDEX_HTML`].
const TOKEN_SLOT: &str = "{{TOKEN}}";

/// The address the GUI listens on by default.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:8790";

/// Connections served at once; more wait.
const MAX_CONNECTIONS: usize = 16;

/// How long one admin call may take (a world's regeneration takes seconds in a debug build).
const CALL_TIMEOUT: Duration = Duration::from_secs(120);

/// How the GUI runs.
#[derive(Debug, Clone)]
pub struct Settings {
    /// trvd's admin socket.
    pub socket: PathBuf,
    /// The address to listen on.
    pub listen: SocketAddr,
    /// Whether a non-loopback listen address is taken.
    pub allow_remote: bool,
    /// The token to use; a fresh one when absent.
    pub token: Option<Token>,
    /// The header a reverse proxy names its signed-in user in (lower case), for the log.
    pub user_header: Option<String>,
    /// The addresses that header is believed from. With one, the page answers no other address,
    /// and every call is made in the name of the user the header names, with their role in trvd;
    /// without any, the header is for the log alone and every call has every right.
    pub proxies: Vec<IpAddr>,
}

/// Why the GUI did not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// The listen address is not a loopback one and `--allow-remote` was not given.
    #[error(
        "{0} is not a loopback address; the GUI speaks plain HTTP, so it listens elsewhere only \
         with --allow-remote"
    )]
    NotLoopback(SocketAddr),
    /// The address could not be bound.
    #[error("cannot listen on {addr}: {source}")]
    Bind {
        /// The address.
        addr: SocketAddr,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// The proxy's address was given without the header it names its user in.
    #[error("--proxy needs --user-header, the header in which the proxy names its signed-in user")]
    NoUserHeader,
    /// No token could be made.
    #[error(transparent)]
    Random(#[from] auth::RandomError),
}

#[derive(Debug)]
struct State {
    socket: PathBuf,
    token: Token,
    local: SocketAddr,
    allow_remote: bool,
    user_header: Option<String>,
    proxies: Vec<IpAddr>,
}

/// The GUI, bound and ready to serve.
#[derive(Debug)]
pub struct Gui {
    listener: TcpListener,
    state: Arc<State>,
}

impl Gui {
    /// Binds the listen address of `settings`, with its token or a fresh one.
    pub async fn bind(settings: Settings) -> Result<Self, StartError> {
        if !auth::listen_allowed(settings.listen, settings.allow_remote) {
            return Err(StartError::NotLoopback(settings.listen));
        }
        if settings.user_header.is_none() && !settings.proxies.is_empty() {
            return Err(StartError::NoUserHeader);
        }
        let token = match settings.token {
            Some(token) => token,
            None => Token::random()?,
        };
        let listener =
            TcpListener::bind(settings.listen)
                .await
                .map_err(|source| StartError::Bind {
                    addr: settings.listen,
                    source,
                })?;
        let local = listener.local_addr().map_err(|source| StartError::Bind {
            addr: settings.listen,
            source,
        })?;
        Ok(Self {
            listener,
            state: Arc::new(State {
                socket: settings.socket,
                token,
                local,
                allow_remote: settings.allow_remote,
                user_header: settings.user_header,
                proxies: settings.proxies,
            }),
        })
    }

    /// The address it listens on.
    pub fn local_addr(&self) -> SocketAddr {
        self.state.local
    }

    /// The token every request needs.
    pub fn token(&self) -> &Token {
        &self.state.token
    }

    /// The link that opens the page and hands the browser the token.
    pub fn start_url(&self) -> String {
        format!(
            "http://{}/?token={}",
            self.state.local,
            self.state.token.as_str()
        )
    }

    /// Serves until `shutdown` completes; connections in flight are dropped then.
    pub async fn serve_until(self, shutdown: impl Future<Output = ()>) {
        let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        tokio::pin!(shutdown);
        loop {
            let permit = tokio::select! {
                () = &mut shutdown => return,
                permit = Arc::clone(&permits).acquire_owned() => match permit {
                    Ok(permit) => permit,
                    Err(_) => return,
                },
            };
            let accepted = tokio::select! {
                () = &mut shutdown => return,
                accepted = self.listener.accept() => accepted,
            };
            let Ok((stream, peer)) = accepted else {
                // A failed accept (out of descriptors, an aborted connection): try again soon.
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            };
            let state = Arc::clone(&self.state);
            tokio::spawn(async move {
                serve_connection(&state, stream, peer.ip()).await;
                drop(permit);
            });
        }
    }
}

/// The largest body `head` may have: a data file fits in the page's own calls alone.
fn most(state: &State, head: &http::Request) -> usize {
    let own = head
        .header(auth::TOKEN_HEADER)
        .is_some_and(|token| state.token.matches(token));
    if own && head.path == "/api/call" {
        libretrv_admin::MAX_LINE_BYTES
    } else {
        http::MAX_BODY_BYTES
    }
}

async fn serve_connection(state: &State, mut stream: TcpStream, peer: IpAddr) {
    let mut head_only = false;
    let response = match http::read_request_up_to(&mut stream, |head| most(state, head)).await {
        Ok(request) => {
            head_only = request.head_only;
            if !auth::peer_allowed(peer, &state.proxies) {
                Response::text(403, "this page answers its sign-in proxy alone")
            } else if let Some(handle) = request.path.strip_prefix("/api/backup/") {
                match download(state, &request, handle, &mut stream).await {
                    Ok(()) => return,
                    Err(refusal) => refusal,
                }
            } else {
                route(state, &request).await
            }
        }
        Err(http::ParseError::Closed) => return,
        Err(error) => Response::text(error.status(), error.to_string()),
    };
    let _ = stream.write_all(&response.to_bytes(head_only)).await;
    let _ = stream.shutdown().await;
}

/// The page shown to a browser without the token.
const NO_TOKEN: &str = "This page needs the link trv-admin-gui printed when it started \
     (http://.../?token=...). Open that link again.";

/// The script, stylesheet or picture at `path`: its content type and text.
fn asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    if path == "/app.css" {
        return Some(("text/css; charset=utf-8", APP_CSS.as_bytes()));
    }
    if path == "/icon.png" {
        return Some(("image/png", include_bytes!("../assets/icon.png")));
    }
    if path == "/icon-180.png" {
        return Some(("image/png", include_bytes!("../assets/icon-180.png")));
    }
    if let Some(font) = libretrv_admin::brand::font(path) {
        return Some(("font/woff2", font));
    }
    let (_, text) = SCRIPTS.iter().find(|(name, _)| *name == path)?;
    Some(("text/javascript; charset=utf-8", text.as_bytes()))
}

/// Answers one request; the access rules are in [`auth`].
async fn route(state: &State, request: &http::Request) -> Response {
    let host = request.header("host");
    if !auth::host_allowed(host, state.local, state.allow_remote) {
        return Response::text(403, "unexpected Host header");
    }
    let header_ok = request
        .header(auth::TOKEN_HEADER)
        .is_some_and(|token| state.token.matches(token));
    let cookie_ok = request
        .header("cookie")
        .and_then(auth::cookie_token)
        .is_some_and(|token| state.token.matches(token));
    if request.method == Method::Get
        && let Some((kind, text)) = asset(&request.path)
    {
        return if cookie_ok {
            Response::new(200, kind, text)
        } else {
            Response::text(401, NO_TOKEN)
        };
    }
    match (request.method, request.path.as_str()) {
        (Method::Get, "/") => {
            if let Some(token) = request.query.as_deref().and_then(auth::query_token) {
                if !state.token.matches(token) {
                    return Response::text(401, NO_TOKEN);
                }
                // The token leaves the address bar for the cookie.
                return Response::text(303, "")
                    .with_header("Location", "/")
                    .with_header("Set-Cookie", auth::set_cookie(&state.token));
            }
            if !cookie_ok {
                return Response::text(401, NO_TOKEN);
            }
            Response::new(
                200,
                "text/html; charset=utf-8",
                INDEX_HTML.replace(TOKEN_SLOT, state.token.as_str()),
            )
        }
        (Method::Get, "/api/meta") if header_ok => Response::json(200, &api::meta()),
        (Method::Post, "/api/call") if header_ok => call(state, request).await,
        (_, "/api/meta" | "/api/call") => Response::json(
            401,
            &api::error_json(&AdminError::forbidden(
                "the GUI's token is missing or wrong; open the link it printed again",
            )),
        ),
        _ => Response::text(404, "not found"),
    }
}

/// Sends the backup that `backups.open` opened under `handle`, part by part: it can be larger than
/// the memory. Once the first part is out, a failure can only cut the connection, which leaves the
/// browser with a download it knows is short.
async fn download(
    state: &State,
    request: &http::Request,
    handle: &str,
    stream: &mut TcpStream,
) -> Result<(), Response> {
    if !auth::host_allowed(request.header("host"), state.local, state.allow_remote) {
        return Err(Response::text(403, "unexpected Host header"));
    }
    // A browser's download carries the cookie, not the header.
    let cookie = request.header("cookie").and_then(auth::cookie_token);
    if request.method != Method::Get || !cookie.is_some_and(|token| state.token.matches(token)) {
        return Err(Response::text(401, NO_TOKEN));
    }
    let login = login(state, request).map_err(|error| Response::text(403, error.message))?;
    let failed = |error: ClientError| Response::text(502, error.to_string());
    let mut client = AdminClient::connect(&state.socket).await.map_err(failed)?;
    let mut offset = 0;
    loop {
        let read = AdminRequest::BackupsRead(BackupReadParams {
            handle: handle.to_owned(),
            offset,
        });
        let answer = tokio::time::timeout(CALL_TIMEOUT, client.call_for(login, &read)).await;
        let part = match answer {
            Ok(Ok(value)) => serde_json::from_value::<BackupPart>(value)
                .map_err(|error| Response::text(502, error.to_string()))
                .and_then(|part| match hex::decode(&part.hex) {
                    Ok(bytes) => Ok((part, bytes)),
                    Err(error) => Err(Response::text(502, error.to_string())),
                }),
            Ok(Err(ClientError::Rpc(error))) => Err(Response::text(404, error.message)),
            Ok(Err(error)) => Err(failed(error)),
            Err(_) => Err(Response::text(502, "trvd did not answer in time")),
        };
        let (part, bytes) = match part {
            Ok(part) => part,
            Err(refusal) if offset == 0 => return Err(refusal),
            Err(refusal) => {
                let why = String::from_utf8_lossy(&refusal.body);
                eprintln!("trv-admin-gui: a backup's download broke off: {why}");
                return Ok(());
            }
        };
        if offset == 0 {
            let head = Response::new(200, "application/vnd.sqlite3", "")
                .with_header(
                    "Content-Disposition",
                    format!("attachment; filename=\"{}\"", part.name),
                )
                .head(part.bytes);
            if stream.write_all(&head).await.is_err() || request.head_only {
                return Ok(());
            }
        }
        if bytes.is_empty() {
            let _ = stream.shutdown().await;
            return Ok(());
        }
        offset += bytes.len() as u64;
        // A browser that stopped reading does not hold the connection for good.
        let sent = tokio::time::timeout(CALL_TIMEOUT, stream.write_all(&bytes)).await;
        if !matches!(sent, Ok(Ok(()))) {
            return Ok(());
        }
    }
}

/// Whom a call is for: the user the proxy named, or nobody while no proxy is believed. A request
/// that does not name exactly one is refused, since a call for nobody has every right.
fn login<'r>(state: &'r State, request: &'r http::Request) -> Result<Option<&'r str>, AdminError> {
    let (Some(header), false) = (state.user_header.as_deref(), state.proxies.is_empty()) else {
        return Ok(None);
    };
    let mut named = request.headers(header);
    match (named.next(), named.next()) {
        (Some(login), None) if !login.trim().is_empty() => Ok(Some(login)),
        _ => Err(AdminError::forbidden(format!(
            "the sign-in proxy did not name one user in {header}"
        ))),
    }
}

/// `POST /api/call`: one admin call on a connection of its own.
async fn call(state: &State, request: &http::Request) -> Response {
    if !auth::origin_allowed(request.header("origin"), request.header("host")) {
        return Response::text(403, "unexpected Origin header");
    }
    let json_body = request
        .header("content-type")
        .is_some_and(|kind| kind.split(';').next().map(str::trim) == Some("application/json"));
    if !json_body {
        return Response::text(415, "a call is application/json");
    }
    let admin_request = match api::build_request(&request.body) {
        Ok(admin_request) => admin_request,
        Err(error) => return Response::json(400, &api::error_json(&error)),
    };
    let method = admin_request.method();
    let user = state
        .user_header
        .as_deref()
        .and_then(|name| request.header(name));
    let login = match login(state, request) {
        Ok(login) => login,
        Err(error) => return Response::json(403, &api::error_json(&error)),
    };
    let outcome = tokio::time::timeout(CALL_TIMEOUT, async {
        let mut client = AdminClient::connect(&state.socket).await?;
        client.call_for(login, &admin_request).await
    })
    .await;
    if admin_request.is_mutating() && !api::is_dry_run(&admin_request) {
        let done = match &outcome {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(ClientError::Rpc(error))) => Err(error.category()),
            Ok(Err(_)) => Err("no connection to trvd"),
            Err(_) => Err("no answer from trvd"),
        };
        println!("{}", log::line(user, &admin_request, done));
    }
    match outcome {
        Ok(Ok(result)) => Response::json(200, &api::result_json(method, result)),
        Ok(Err(ClientError::Rpc(error))) => Response::json(200, &api::error_json(&error)),
        Ok(Err(error)) => Response::json(
            502,
            &json!({"ok": false, "error": {"code": AdminError::INTERNAL,
                    "category": "admin socket", "message": error.to_string()}}),
        ),
        Err(_) => Response::json(
            502,
            &json!({"ok": false, "error": {"code": AdminError::INTERNAL,
                    "category": "admin socket",
                    "message": format!("trvd did not answer {method} within {} s",
                                       CALL_TIMEOUT.as_secs())}}),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_calls_every_method() {
        for method in libretrv_admin::METHODS {
            // `download` calls it.
            if method == "backups.read" {
                continue;
            }
            let quoted = format!("'{method}'");
            let mut areas = SCRIPTS
                .iter()
                .filter(|(path, _)| !["/app.js", "/areas.js"].contains(path));
            assert!(
                areas.any(|(_, text)| text.contains(&quoted)),
                "no area of the page calls {method}"
            );
        }
    }

    #[test]
    fn scripts_import_served_ones() {
        for (path, text) in SCRIPTS {
            for from in text.split(" from './").skip(1) {
                let name = from.split('\'').next().unwrap();
                assert!(
                    asset(&format!("/{name}")).is_some(),
                    "{path} imports {name}"
                );
            }
        }
    }

    #[test]
    fn local_page_reads_token_once() {
        assert_eq!(INDEX_HTML.matches(TOKEN_SLOT).count(), 1);
        assert!(INDEX_HTML.contains("src=\"/app.js\"") && INDEX_HTML.contains("href=\"/app.css\""));
        for (name, text) in [("index.html", INDEX_HTML), ("app.css", APP_CSS)]
            .into_iter()
            .chain(SCRIPTS)
        {
            // The name of SVG's namespace, which nothing loads.
            let mut text = text.replace("'http://www.w3.org/2000/svg'", "");
            // An example in an empty field.
            text = text.replace("'https://network.example.org'", "");
            // The page's own fonts and icon, which it serves itself.
            for own in ["/font/", "/icon-180.png"] {
                let from = format!("url(\"{own}");
                while let Some(at) = text.find(&from) {
                    let path = text[at + 5..].split('"').next().unwrap().to_owned();
                    assert!(asset(&path).is_some(), "{name} loads {path}");
                    text = text.replace(&format!("url(\"{path}\")"), "");
                }
            }
            for needle in ["http:", "https:", "//cdn", "@import", "url("] {
                assert!(!text.contains(needle), "{name} holds {needle}");
            }
        }
        // Results go into the page as text only.
        for (name, text) in SCRIPTS {
            for needle in [
                "innerHTML",
                "outerHTML",
                "insertAdjacentHTML",
                "eval(",
                "document.write",
            ] {
                assert!(!text.contains(needle), "{name} holds {needle}");
            }
        }
    }
}
