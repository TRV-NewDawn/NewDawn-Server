//! The devices a player signs in from: the mail about a new one, whose link (`/not-me`) signs everyone out and asks
//! for a new password, and the account page's list of what is signed in, each ended by itself.
//!
//! A browser is known by a cookie of its own, any device by its address for as long as addresses are kept
//! (`admin.address_days`). The launcher and the game's window have no cookie.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Instant;

use libretrv_admin::Feature;
use libretrv_admin::http::{Request, Response};
use libretrv_store::auth::{Login, TicketRow, digest};
use libretrv_store::known_devices::{KeptSignIn, Mark};
use libretrv_store::trusts::Trust;
use libretrv_store::{EventKind, Store, StoreError};
use serde_json::json;
use time::OffsetDateTime;
use tracing::{info, warn};

use super::account::{Done, Visitor};
use super::form::Form;
use super::page::{self, Notice, Refusal, whole};
use super::session::{cookie, new_token, set_cookie};
use super::{Web, failed, sign_ups};
use crate::net::Counted;
use crate::post::LINK_LASTS;
use crate::server::Shared;
use crate::texts::{say, t};

/// The cookie that tells a browser from others; it signs nobody in.
const COOKIE: &str = "__Host-trv-device";

/// What the game's window and the launcher are called.
pub(crate) const GAME: &str = "the game's login window";
pub(super) const LAUNCHER: &str = "the LibreTRV Launcher";
pub(super) const ACCOUNT_IN_LAUNCHER: &str = "the account page in the LibreTRV Launcher";
const KEPT_LAUNCHER: &str = "the LibreTRV Launcher, which stays signed in";
const THE_GAME: &str = "the game";
const A_BROWSER: &str = "a browser";
/// What follows the name of a browser that is trusted.
const SKIPS: &str = ", which skips the 2FA code";

/// The `name` of a device, kept in English, as a player reads it.
pub(crate) fn shown(name: &str) -> String {
    if let Some(browser) = name.strip_suffix(SKIPS) {
        return say!("devices.skips", browser = shown(browser)).into();
    }
    match name {
        GAME => t!("devices.game_window").to_owned(),
        LAUNCHER => t!("devices.launcher").to_owned(),
        ACCOUNT_IN_LAUNCHER => t!("devices.account_in_launcher").to_owned(),
        KEPT_LAUNCHER => t!("devices.kept_launcher").to_owned(),
        THE_GAME => t!("devices.the_game").to_owned(),
        A_BROWSER => t!("devices.a_browser").to_owned(),
        _ => match name.rsplit_once(" on ") {
            Some((A_BROWSER, system)) => say!("devices.a_browser_on", system).into(),
            Some((browser, system)) => say!("devices.browser_on", browser, system).into(),
            None => name.to_owned(),
        },
    }
}

/// What a browser that says `agent` is called: its name and system, no more.
fn browser_name(agent: &str) -> String {
    let first = |known: &[(&str, &'static str)]| {
        let found = known.iter().find(|(mark, _)| agent.contains(mark));
        found.map(|(_, name)| *name)
    };
    let name = first(&[
        ("Edg", "Edge"),
        ("OPR/", "Opera"),
        ("Firefox/", "Firefox"),
        ("FxiOS/", "Firefox"),
        ("Chrome/", "Chrome"),
        ("CriOS/", "Chrome"),
        ("Safari/", "Safari"),
    ]);
    let system = first(&[
        ("Android", "Android"),
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Windows", "Windows"),
        ("Mac OS X", "macOS"),
        ("Linux", "Linux"),
    ]);
    let name = name.unwrap_or(A_BROWSER);
    system.map_or_else(|| name.to_owned(), |system| format!("{name} on {system}"))
}

/// What the browser of `request` is called.
pub(super) fn browser_of(request: &Request) -> String {
    browser_name(request.header("user-agent").unwrap_or_default())
}

/// Who changes its account on the page, and the device it does so from.
#[derive(Clone)]
pub(super) struct Changer {
    login: Login,
    /// When its device was first seen.
    pub(super) device_since: OffsetDateTime,
}

impl Changer {
    pub(super) fn of(visitor: &Visitor) -> Self {
        Self {
            login: visitor.login.clone(),
            device_since: visitor.session.signed_in().device_since,
        }
    }

    /// Whether it is still signed in, as its password says.
    pub(super) fn may_change(&self, store: &mut Store) -> Result<bool, StoreError> {
        let account = self.login.account;
        let now = store.auth().login_of(account)?;
        Ok(now.is_some_and(|now| now.password_hash == self.login.password_hash))
    }
}

/// The cookie of `request`'s browser, or a new one with the `Set-Cookie` that gives it.
pub(super) fn known_cookie(request: &Request) -> Option<(Mark, String)> {
    let mark = cookie(request, COOKIE).filter(|value| value.len() == 64);
    let token = match mark {
        Some(value) => zeroize::Zeroizing::new(value.to_owned()),
        None => new_token().ok()?,
    };
    let lasts = libretrv_store::known_devices::KNOWN_FOR.whole_seconds();
    let set = format!("{}; Max-Age={lasts}", set_cookie(COOKIE, &token));
    Some((Mark::Cookie(digest(&token)), set))
}

/// Notes that `login` signed in from `client`, on the device called `name` that `cookie` marks if it has one, and
/// tells its player of a new device. Returns when the device was first seen: now, too, when it could not be noted.
pub(crate) async fn signed_in(
    shared: &Shared,
    login: &Login,
    client: IpAddr,
    cookie: Option<Mark>,
    name: &str,
) -> OffsetDateTime {
    let now = OffsetDateTime::now_utc();
    if login.is_provisional() {
        return now;
    }
    let account = login.account;
    let mut marks: Vec<Mark> = cookie.into_iter().collect();
    if shared.moderation.address_days > 0 {
        let line = crate::net::canonical_ip(client).counted();
        marks.push(Mark::Address(digest(&format!("{account}:{line}"))));
    }
    let device = name.to_owned();
    let noted = shared
        .store
        .call(move |store| (store.auth()).signed_in_from(account, &marks, &device, now))
        .await;
    match noted {
        Ok(Ok(seen)) => {
            if let Some(new) = seen.new {
                info!(%account, "a sign-in from a new device");
                shared.tell_new_device(account, name, new).await;
            }
            return seen.since;
        }
        Ok(Err(error)) => warn!(%account, %error, "a sign-in's device was not noted"),
        Err(_) => warn!(%account, "a sign-in's device was not noted: the store is gone"),
    }
    now
}

/// `GET /not-me`: where the link of a new device's mail leads.
pub(super) fn link() -> Response {
    page::disown_page()
}

/// `POST /not-me` with the link's key: ends all that is signed in and the password, then asks for another one.
pub(super) async fn disown(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    form: &Form,
) -> Response {
    let gone = || {
        let why = t!("devices.link_gone");
        page::forgot_page(&sign_ups(shared), &whole(400, why))
    };
    let link = digest(form.text("token").trim());
    let now = OffsetDateTime::now_utc();
    let read = shared
        .store
        .call(move |store| store.auth().device_link_of(&link, now))
        .await;
    let login = match read {
        Ok(Ok(Some(login))) => login,
        Ok(Ok(None)) => return gone(),
        _ => return failed(),
    };
    let (Ok(nobodys), Ok(token)) = (new_token(), new_token()) else {
        return failed();
    };
    let Some(dead) = web.hash(&nobodys).await else {
        return failed();
    };
    let reset = digest(&token);
    let until = now.saturating_add(LINK_LASTS);
    let ended = shared
        .store
        .call(move |store| store.auth().disown(&link, &dead, &reset, now, until))
        .await;
    let account = match ended {
        Ok(Ok(Some(account))) => account,
        Ok(Ok(None)) => return gone(),
        _ => return failed(),
    };
    (shared.registry).end_account(account, "its player disowned a sign-in");
    // What they had begun to set up goes with them.
    for session in shared.web_sessions.list(account, Instant::now()) {
        shared.web_sign_ups.addresses.end(&session.key);
        shared.web_sign_ups.two_factor.end_set_up(&session.key);
    }
    shared.web_sessions.end_account(account);
    info!(peer = %client, %account, "account page: a sign-in disowned; everything is signed out");
    let Ok(method) = shared.second_step(account).await else {
        return failed();
    };
    let said = t!("devices.all_out");
    page::reset_page(
        &token,
        &login.login_name,
        method.as_ref(),
        &Notice::Done(said),
    )
}

/// Something signed in to an account.
pub(super) struct Device {
    /// What `POST /devices/end` names it by.
    pub(super) id: String,
    pub(super) kind: DeviceKind,
    pub(super) name: String,
    pub(super) address: Option<String>,
    pub(super) since: OffsetDateTime,
    pub(super) used: Option<OffsetDateTime>,
    /// When it ends whatever its player does.
    pub(super) ends: Option<OffsetDateTime>,
    /// Whether it is the one that asks.
    pub(super) here: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DeviceKind {
    Browser,
    Launcher,
    Game,
    /// A browser that skips the 2FA code, signed in or not.
    Trusted,
}

impl DeviceKind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Browser => "browser",
            Self::Launcher => "launcher",
            Self::Game => "game",
            Self::Trusted => "trusted",
        }
    }
}

/// What is signed in to the visitor's account, and what skips its code: `kept`, `trusts` and `tickets` are the store's.
pub(super) fn list(
    shared: &Shared,
    visitor: &Visitor,
    (kept, trusts): (Vec<KeptSignIn>, Vec<Trust>),
    tickets: &[TicketRow],
    now: OffsetDateTime,
) -> Vec<Device> {
    let sessions = (shared.web_sessions).list(visitor.login.account, Instant::now());
    let pages = sessions.into_iter().map(|session| Device {
        id: format!("page-{}", session.id),
        kind: if session.signed_in.launcher {
            DeviceKind::Launcher
        } else {
            DeviceKind::Browser
        },
        name: session.signed_in.name,
        address: Some(session.signed_in.address),
        since: now - session.age,
        used: Some(now - session.idle),
        ends: None,
        here: session.key == visitor.session.key(),
    });
    let kept = kept.into_iter().map(|kept| Device {
        id: format!("kept-{}", kept.id),
        kind: DeviceKind::Launcher,
        name: KEPT_LAUNCHER.to_owned(),
        address: None,
        since: kept.created_at,
        used: Some(kept.used_at),
        ends: None,
        here: false,
    });
    let trusts = trusts.into_iter().map(|trust| Device {
        id: format!("trust-{}", trust.id),
        kind: DeviceKind::Trusted,
        name: format!("{}{SKIPS}", trust.device),
        address: None,
        since: trust.created_at,
        used: trust.used_at,
        ends: Some(trust.expires_at),
        here: false,
    });
    let games = tickets.iter().map(|ticket| Device {
        id: format!("game-{}", ticket.short_id()),
        kind: DeviceKind::Game,
        name: THE_GAME.to_owned(),
        address: ticket.address.clone(),
        since: ticket.issued_at,
        used: ticket.first_used_at,
        ends: Some(ticket.expires_at),
        here: false,
    });
    pages.chain(kept).chain(trusts).chain(games).collect()
}

/// `POST /devices/end`: signs out the `device` named, if it is the visitor's.
pub(super) async fn end(shared: &Shared, visitor: &Visitor, form: &Form) -> Result<Done, Refusal> {
    let gone = || Err(Refusal::of_page(404, t!("devices.out_already")));
    let account = visitor.login.account;
    let Some((what, id)) = form.text("device").split_once('-') else {
        return gone();
    };
    let id = id.to_owned();
    let store = &shared.store;
    let ended = match what {
        "page" => {
            let Some(launcher) = shared.web_sessions.end_one(account, &id) else {
                return gone();
            };
            let kind = if launcher { "launcher" } else { "browser" };
            let details = json!({ "device": kind });
            crate::events::record(shared, EventKind::SignedOut, Some(account), details).await;
            true
        }
        "kept" => {
            let ended = store.call(move |store| store.auth().end_kept_of(account, &id));
            match ended.await {
                Ok(Ok(ended)) => ended,
                _ => return Ok(Done::Failed),
            }
        }
        "game" => {
            let ended = store.call(move |store| store.auth().end_ticket_of(account, &id));
            match ended.await {
                Ok(Ok(Some(ticket))) => {
                    (shared.registry).end_ticket(&ticket, "its player signed it out");
                    true
                }
                Ok(Ok(None)) => false,
                _ => return Ok(Done::Failed),
            }
        }
        "trust" if shared.feature_on(Feature::TrustedBrowsers) => {
            let ended = store.call(move |store| store.auth().end_trust_of(account, &id));
            match ended.await {
                Ok(Ok(true)) => {
                    info!(%account, "account page: a browser is asked for the code again");
                    return Ok(Done::Said("untrusted"));
                }
                Ok(Ok(false)) => false,
                _ => return Ok(Done::Failed),
            }
        }
        _ => false,
    };
    if !ended {
        return gone();
    }
    info!(%account, what, "account page: a device signed out");
    Ok(Done::Said("device"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browser_is_called_by_its_name_and_system_alone() {
        for (agent, name) in [
            (
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0",
                "Firefox on Windows",
            ),
            (
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36 Edg/140.0.0.0",
                "Edge on Windows",
            ),
            (
                "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1",
                "Safari on iPhone",
            ),
            (
                "Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36",
                "Chrome on Android",
            ),
            ("<script>", "a browser"),
            ("", "a browser"),
        ] {
            assert_eq!(browser_name(agent), name, "{agent}");
        }
    }
}
