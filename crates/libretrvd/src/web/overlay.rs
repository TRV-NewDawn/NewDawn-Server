//! The stream overlay: a page for a player's streaming program, behind a link the player made, with what the player
//! picked and nothing else. The player's section of the account page is here too.

use std::fmt::Write as _;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use libretrv_admin::Feature;
use libretrv_admin::http::{Cache, Method, Request, Response};
use libretrv_store::overlays::{Overlay, OverlayLook, OverlaySize};
use libretrv_store::{AccountId, StoreError};
use serde_json::{Value, json};
use time::OffsetDateTime;
use tokio::net::TcpStream;
use tokio::time::Instant;
use tracing::info;

use super::account::{Done, Visitor};
use super::form::Form;
use super::map::is_key;
use super::page::{JOIN_POLICY, Overview, Refusal, escape};
use super::session::new_token;
use super::viewers::{self, Kept, NotNow, Place, Viewers, Watch, event};
use super::{Web, api, open};
use crate::admin::Backend;
use crate::server::Shared;
use crate::texts::{self, Html, Language, t};

/// Where the overlays are: the link's key follows.
pub(super) const ROOT: &str = "/overlay/";
const SCRIPT: &str = "/overlay.js";

/// How old what an overlay shows may be.
const EVERY: Duration = Duration::from_secs(10);
/// Looks that may fail one after another before a viewer is sent away.
const FAILURES: u32 = 12;
/// How far back the rare drops go, and how many show.
const DROPS_SINCE: time::Duration = time::Duration::hours(6);
const DROPS: u32 = 5;

/// The overlays that someone looks at, by their links' keys, and who does.
#[derive(Default)]
pub(crate) struct Overlays {
    shown: Kept<String, Shown>,
    viewers: Arc<Viewers>,
}

/// What an overlay shows now, as its page is told it.
struct Shown(Arc<str>);

/// What the overlay with `key` shows, at most [`EVERY`] old; `None` once its link does not work.
async fn look(shared: &Arc<Shared>, key: &str) -> Result<Option<Arc<Shown>>, NotNow> {
    if !shared.feature_on(Feature::StreamOverlay) || !is_key(key) {
        return Ok(None);
    }
    let key = key.to_owned();
    let typed = key.clone();
    let make = |before: Option<Arc<Shown>>| async move {
        let backend = Backend::new(Arc::clone(shared));
        let now = OffsetDateTime::now_utc();
        let read = backend.world(move |store, host| {
            let Some(overlay) = store.overlays().with_key(&typed)? else {
                return Ok(None);
            };
            // Not one that is banned, denied or erased; a private profile is as good as a public one.
            if store.visibility().of(overlay.account)?.is_none() {
                return Ok(None);
            }
            let Overlay { account, look, .. } = overlay;
            let mut shows = json!({"dark": look.dark_text, "size": look.size.as_str()});
            if look.mastery || look.power_rank {
                let player = host.api_player(store, account, None)?;
                if look.mastery {
                    shows["mastery"] = player["mastery"]["trv"].clone();
                }
                if look.power_rank {
                    shows["power_rank"] = player["power_rank"].clone();
                }
            }
            if look.drops {
                let drops = store
                    .events()
                    .rare_drops(account, now - DROPS_SINCE, DROPS)?;
                let drops = drops.iter().filter_map(|drop| {
                    let item = drop.details.get("item")?.as_str()?;
                    let name = host.item_text(item)?;
                    Some(json!({"item": name, "at": drop.at.unix_timestamp() * 1000}))
                });
                shows["drops"] = json!(drops.collect::<Vec<_>>());
            }
            if look.timers {
                shows["timers"] = json!(host.event_timers());
            }
            Ok(Some(shows))
        });
        let shows: Option<Value> = read.await.map_err(|_| NotNow)?;
        Ok(shows.map(|shows| {
            let text = event("show", &shows);
            Shown(match before {
                Some(before) if before.0 == text => Arc::clone(&before.0),
                _ => text,
            })
        }))
    };
    shared.overlays.shown.get(&key, EVERY, make).await
}

/// The page of an overlay and its script.
pub(super) async fn route(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    request: &Request,
) -> Option<Response> {
    if request.method != Method::Get {
        return None;
    }
    if request.path == SCRIPT && shared.feature_on(Feature::StreamOverlay) {
        let script = include_str!("overlay/overlay.js");
        let script = Response::new(200, "text/javascript; charset=utf-8", script);
        return Some(script.with_cache(Cache::Minute));
    }
    let key = request.path.strip_prefix(ROOT)?;
    let taken = web.pages.take(client, open::PER_MINUTE, Instant::now());
    if !taken.passed {
        return Some(api::past(taken));
    }
    // One that cannot be read now asks again by itself.
    let found = look(shared, key).await;
    // A player's own page speaks its language, whatever the streaming program asks for.
    let language = match owner(shared, key).await {
        Some(owner) => shared.language_of(owner).await,
        None => texts::language(),
    };
    Some(texts::speak(language, || match found {
        Ok(None) => {
            let gone = format!("<p>{}</p>", t!("wrong.overlay_gone"));
            page(404, language, &gone)
        }
        Ok(Some(_)) | Err(_) => page(
            200,
            language,
            &format!(
                "<main data-live=\"{ROOT}{key}/live\"{}></main><script src=\"{SCRIPT}\"></script>",
                words()
            ),
        ),
    }))
}

/// Whose overlay the link with `key` shows.
async fn owner(shared: &Shared, key: &str) -> Option<AccountId> {
    let typed = key.to_owned();
    let read = shared
        .store
        .call(move |store| store.overlays().with_key(&typed));
    Some(read.await.ok()?.ok()??.account)
}

/// What the script says.
fn words() -> Html {
    texts::for_script(&[
        ("mastery", t!("overlay.mastery")),
        ("power_rank", t!("overlay.power_rank")),
        ("drops", t!("overlay.drops")),
        ("just_now", t!("dates.just_now")),
        ("minutes_ago", t!("overlay.minutes_ago")),
        ("hours_ago", t!("overlay.hours_ago")),
        ("days_left", t!("overlay.days_left")),
        ("hours_left", t!("overlay.hours_left")),
        ("ends", t!("overlay.ends")),
        ("next_challenge", t!("overlay.next_challenge")),
        ("daily", t!("overlay.daily")),
        ("weekly", t!("overlay.weekly")),
        ("daily_contests", t!("overlay.daily_contests")),
        ("weekly_contests", t!("overlay.weekly_contests")),
    ])
}

/// A page without the site's own look, which would cover the stream's scene.
fn page(status: u16, language: Language, body: &str) -> Response {
    let style = include_str!("overlay/overlay.css");
    let body = format!(
        "<!doctype html><html lang=\"{}\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width\"><meta name=\"robots\" content=\"noindex\">\
<title>{t_page}</title><style>{style}</style></head><body>{body}</body></html>\n",
        language.tag(),
        t_page = t!("overlay.page")
    );
    Response::new(status, "text/html; charset=utf-8", body).with_policy(JOIN_POLICY)
}

/// The key of the link whose stream `path` is.
pub(super) fn stream(path: &str) -> Option<&str> {
    path.strip_prefix(ROOT)?.strip_suffix("/live")
}

/// One who watches an overlay.
pub(super) struct Viewer {
    place: Place,
    client: IpAddr,
    look: Look,
}

/// Lets `client` watch the overlay of the link with `key`; else the refusal.
pub(super) async fn open(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    request: &Request,
    key: &str,
) -> Result<Viewer, Response> {
    let taken = web.pages.take(client, open::PER_MINUTE, Instant::now());
    if !taken.passed {
        return Err(api::past(taken));
    }
    if matches!(look(shared, key).await, Ok(None)) {
        return Err(Response::text(
            404,
            "this overlay link does not work any more",
        ));
    }
    let Some(place) = Place::take(&shared.overlays.viewers, client) else {
        let why = "too many overlays are open already; close another or try again later";
        return Err(Response::text(429, why).with_header("Retry-After", "60"));
    };
    if request.head_only {
        return Err(Response::new(200, "text/event-stream", ""));
    }
    Ok(Viewer {
        place,
        client,
        look: Look {
            shared: Arc::clone(shared),
            key: key.to_owned(),
            has: None,
            failures: 0,
        },
    })
}

impl Viewer {
    pub(super) async fn run(self, stream: TcpStream) {
        let shared = Arc::clone(&self.look.shared);
        let changed = &shared.overlays.shown.changed;
        let who = (self.place, self.client);
        viewers::run(&shared, who, stream, changed, self.look).await;
    }
}

struct Look {
    shared: Arc<Shared>,
    key: String,
    has: Option<Arc<str>>,
    failures: u32,
}

impl Watch for Look {
    const EVERY: Duration = EVERY;

    async fn next(&mut self) -> Option<String> {
        let Ok(shown) = look(&self.shared, &self.key).await else {
            self.failures += 1;
            return (self.failures < FAILURES).then(String::new);
        };
        self.failures = 0;
        let shown = shown?;
        let mut new = String::new();
        match &self.has {
            // The page counts by trvd's clock, whatever the computer's says.
            None => {
                let now = OffsetDateTime::now_utc().unix_timestamp() * 1000;
                new.push_str(&event("clock", &json!(now)));
                new.push_str(&shown.0);
            }
            Some(has) if !Arc::ptr_eq(has, &shown.0) => new.push_str(&shown.0),
            Some(_) => {}
        }
        self.has = Some(Arc::clone(&shown.0));
        Some(new)
    }
}

/// `account`'s overlay as its own account page shows it: its look, and its link's address.
pub(super) struct Mine {
    look: OverlayLook,
    link: String,
}

impl Mine {
    pub(super) fn of(shared: &Shared, overlay: Overlay) -> Self {
        let site = shared.auth.public_url.as_deref().unwrap_or_default();
        Self {
            look: overlay.look,
            link: format!("{}{ROOT}{}", site.trim_end_matches('/'), overlay.key),
        }
    }
}

fn entered(visitor: &Visitor) -> Result<AccountId, Refusal> {
    match visitor.login.is_provisional() || !visitor.login.approved {
        true => Err(Refusal::of_page(403, t!("account.waits"))),
        false => Ok(visitor.login.account),
    }
}

/// Runs `change` on the store, and has who looks at the overlay `account` had see it at once; refused for `else_why`
/// when it gives `false`.
async fn change<F>(
    shared: &Shared,
    account: AccountId,
    (word, else_why): (&'static str, &str),
    change: F,
) -> Result<Done, Refusal>
where
    F: FnOnce(&mut libretrv_store::Store) -> Result<bool, StoreError> + Send + 'static,
{
    let changed = shared.store.call(move |store| {
        let before = store.overlays().of(account)?;
        Ok::<_, StoreError>((change(store)?, before))
    });
    let Ok(Ok((changed, before))) = changed.await else {
        return Ok(Done::Failed);
    };
    if let Some(before) = before {
        shared.overlays.shown.renew_one(&before.key);
    }
    if !changed {
        return Err(Refusal::of_page(409, else_why));
    }
    info!(%account, word, "account page: a stream overlay changed");
    Ok(Done::Said(word))
}

/// `POST /stream-overlay`: what the player's overlay shows; makes it and its link when there is none.
pub(super) async fn save(shared: &Shared, visitor: &Visitor, form: &Form) -> Result<Done, Refusal> {
    let account = entered(visitor)?;
    let look = OverlayLook {
        mastery: form.get("mastery").is_some(),
        power_rank: form.get("power_rank").is_some(),
        drops: form.get("drops").is_some(),
        timers: form.get("timers").is_some(),
        dark_text: form.text("text") == "dark",
        size: form.text("size").parse().unwrap_or(OverlaySize::Medium),
    };
    if !(look.mastery || look.power_rank || look.drops || look.timers) {
        let why = t!("overlay.tick_one");
        return Err(Refusal::of_page(400, why));
    }
    let Ok(key) = new_token() else {
        return Ok(Done::Failed);
    };
    let now = OffsetDateTime::now_utc();
    let saves = move |store: &mut libretrv_store::Store| {
        let shows = store.visibility().of(account)?.is_some();
        if shows {
            store.overlays().save(account, look, &key, now)?;
        }
        Ok(shows)
    };
    let why = t!("overlay.needs_name");
    change(shared, account, ("overlay", why), saves).await
}

/// `POST /stream-overlay/link`: another link in place of the one there is.
pub(super) async fn new_link(shared: &Shared, visitor: &Visitor) -> Result<Done, Refusal> {
    let account = entered(visitor)?;
    let Ok(key) = new_token() else {
        return Ok(Done::Failed);
    };
    let now = OffsetDateTime::now_utc();
    let replaces =
        move |store: &mut libretrv_store::Store| store.overlays().replace_key(account, &key, now);
    change(
        shared,
        account,
        ("overlay-link", t!("overlay.none")),
        replaces,
    )
    .await
}

/// `POST /stream-overlay/end`: no overlay any more.
pub(super) async fn end(shared: &Shared, visitor: &Visitor) -> Result<Done, Refusal> {
    let account = visitor.login.account;
    let ends = move |store: &mut libretrv_store::Store| {
        store.overlays().end(account)?;
        Ok(true)
    };
    change(shared, account, ("overlay-end", t!("overlay.none")), ends).await
}

/// The player's section of the account page.
pub(super) fn section(view: &Overview, csrf: &str) -> String {
    let mine = view.overlay.as_ref();
    let look = mine.map_or(
        OverlayLook {
            mastery: true,
            power_rank: true,
            drops: true,
            timers: true,
            dark_text: false,
            size: OverlaySize::Medium,
        },
        |mine| mine.look,
    );
    let tick = |name: &str, on: bool, text: &str| {
        format!(
            "<li><input type=\"checkbox\" id=\"overlay-{name}\" name=\"{name}\" value=\"1\"{}>\
<label for=\"overlay-{name}\">{text}</label></li>",
            if on { " checked" } else { "" }
        )
    };
    let pick = |name: &str, label: &str, options: &[(&str, &str)], now: &str| {
        let mut html = format!(
            "<div class=\"field\"><label for=\"overlay-{name}\">{label}</label><select id=\"overlay-{name}\" name=\"{name}\">"
        );
        for (value, text) in options {
            let on = if *value == now { " selected" } else { "" };
            let _ = write!(html, "<option value=\"{value}\"{on}>{text}</option>");
        }
        html + "</select></div>"
    };
    let link = mine.map_or_else(String::new, |mine| {
        format!(
            "<details><summary>{t_show_link}</summary>\
<div class=\"field\"><label for=\"overlay-address\">{t_link}</label>\
<input id=\"overlay-address\" type=\"text\" readonly value=\"{}\">\
<p class=\"hint\">{t_obs}</p></div></details>\
<div class=\"answers\"><form method=\"post\" action=\"/stream-overlay/link\">{csrf}<button class=\"quiet\">{t_new_link}</button></form>\
<form method=\"post\" action=\"/stream-overlay/end\">{csrf}<button class=\"quiet\">{t_end}</button></form></div>\
<p class=\"hint\">{t_both_end}</p>",
            escape(&mine.link), t_show_link = t!("overlay.show_link"), t_link = t!("overlay.link"), t_obs = t!("overlay.obs"), t_new_link = t!("overlay.new_link"), t_end = t!("overlay.end"), t_both_end = t!("overlay.both_end"))
    });
    format!(
        "<section id=\"overlay\"><h2>{t_title}</h2>\
<p>{t_about}</p>\
<form method=\"post\" action=\"/stream-overlay\">{csrf}<fieldset class=\"scopes\"><legend>{t_what}</legend><ul>{}{}{}{}</ul></fieldset>{}{}\
<button>{}</button></form>{link}</section>",
        tick("mastery", look.mastery, t!("overlay.my_mastery")),
        tick("power_rank", look.power_rank, t!("overlay.my_rank")),
        tick("drops", look.drops, t!("overlay.my_drops")),
        tick("timers", look.timers, t!("overlay.timers")),
        pick(
            "text",
            t!("overlay.text_colour"),
            &[("light", t!("overlay.light")), ("dark", t!("overlay.dark"))],
            if look.dark_text { "dark" } else { "light" }
        ),
        pick(
            "size",
            t!("overlay.text_size"),
            &[
                ("small", t!("overlay.small")),
                ("medium", t!("overlay.medium")),
                ("large", t!("overlay.large"))
            ],
            look.size.as_str()
        ),
        match mine {
            Some(_) => t!("common.save"),
            None => t!("overlay.make"),
        },
        t_title = t!("overlay.title"),
        t_about = t!("overlay.about"),
        t_what = t!("overlay.what")
    )
}
