//! The pages about the game that anyone may open. They show what the public API says ([`super::api::read`]), under
//! its switches and its rule of whom strangers see.

mod boards;
mod clubs;
pub(super) mod collections;
mod events;
pub(super) mod goals;
mod market;
mod news;
mod players;
pub(super) mod showcase;
mod status;
mod winners;

use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use libretrv_admin::http::{Cache, Method, Request, Response};
use libretrv_admin::{ApiPart, Feature};
use libretrv_content::tables::ClubType;
use libretrv_store::{AccountId, ClubId, Store, StoreError};
use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::time::{Instant, MissedTickBehavior};
use tracing::warn;

use super::form::{Form, percent_encoded};
use super::page::{HEAD, JOIN_POLICY, LINK_POLICY, SERVER, escape, grouped};
use super::{Web, api};
use crate::admin::Backend;
use crate::server::Shared;
use crate::texts::{self, Html, for_script, named, t};
use crate::world::host::WorldHost;

/// Pages an address may open in a minute.
pub(super) const PER_MINUTE: usize = 60;

/// When the first look at what a page keeps is, once the start is over.
const FIRST: Duration = Duration::from_secs(60);

const STYLE: &str = concat!(include_str!("../page.css"), include_str!("open.css"));

/// The pages: the address each group starts at, the key of its name, its switch, and the part of the API it shows. The news and the goals
/// have none: they are linked once there are any.
const PAGES: [(&str, &str, Feature, Option<ApiPart>); 11] = [
    ("/news", "open.news", Feature::News, None),
    ("/goals", "open.goals", Feature::CommunityGoals, None),
    (showcase::HOME, "open.showcase", Feature::Showcase, None),
    (
        "/events",
        "open.events",
        Feature::Calendar,
        Some(ApiPart::Events),
    ),
    (
        "/leaderboards",
        "open.leaderboards",
        Feature::Leaderboards,
        Some(ApiPart::Boards),
    ),
    (
        "/winners",
        "open.winners",
        Feature::Winners,
        Some(ApiPart::Winners),
    ),
    (
        "/players",
        "open.players",
        Feature::Profiles,
        Some(ApiPart::Players),
    ),
    (
        "/clubs",
        "open.clubs",
        Feature::ClubPages,
        Some(ApiPart::ClubList),
    ),
    (
        "/market",
        "open.market",
        Feature::MarketPage,
        Some(ApiPart::Market),
    ),
    (
        "/status",
        "open.status",
        Feature::StatusPage,
        Some(ApiPart::Status),
    ),
    (
        collections::HOME,
        "open.collections",
        Feature::CollectionTracker,
        None,
    ),
];

/// Whether the page that starts at `home` is on. All that belongs to it asks here: its links, its part of the API, what
/// the launcher is told of it and what is kept for it.
pub(super) fn shown(shared: &Shared, home: &str) -> bool {
    let page = PAGES.into_iter().find(|(path, ..)| *path == home);
    page.is_some_and(|(.., feature, part)| {
        shared.feature_on(feature) && part.is_none_or(|part| part_on(shared, part))
    })
}

fn part_on(shared: &Shared, part: ApiPart) -> bool {
    shared.api_on() && shared.api_part_on(part)
}

/// Starts what keeps the past of the pages.
pub(crate) fn serve(shared: &Arc<Shared>) {
    winners::serve(shared);
    market::serve(shared);
    status::serve(shared);
}

/// Runs `job` on the world host each `every` while the page at `home` is on.
fn keep(
    shared: &Arc<Shared>,
    home: &'static str,
    every: Duration,
    job: fn(&mut Store, &mut WorldHost) -> Result<(), StoreError>,
) {
    let task = Arc::clone(shared);
    shared.tracker.spawn(async move {
        let mut turns = tokio::time::interval_at(Instant::now() + FIRST, every);
        turns.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = task.shutdown.cancelled() => return,
                _ = turns.tick() => {}
            }
            if !shown(&task, home) {
                continue;
            }
            let backend = Backend::new(Arc::clone(&task));
            let kept = backend.world(move |store, host| Ok(job(store, host)?));
            if let Err(error) = kept.await {
                warn!(home, %error, "the past of a page was not kept");
            }
        }
    });
}

pub(super) const GOALS_SCRIPT: &str = "<script src=\"/goals.js\" defer></script>";

/// A page, its text already HTML.
struct Page {
    title: String,
    /// The sentence under the title.
    lead: String,
    main: String,
}

/// A visitor's request for a page.
struct Ask<'a> {
    shared: &'a Arc<Shared>,
    web: &'a Web,
    client: IpAddr,
    query: Form,
}

impl Ask<'_> {
    async fn read(&self, parts: &[&str], query: &str) -> Result<Value, Response> {
        let query = Form::parse(query.as_bytes());
        api::read(self.shared, self.web, self.client, parts, &query).await
    }

    /// Which page of a list to show.
    fn page(&self) -> Result<usize, Response> {
        let read = match self.query.get("page") {
            None => Some(1),
            Some(typed) => typed.parse().ok().filter(|page| *page > 0),
        };
        read.ok_or_else(|| Response::text(400, "page is a number from 1"))
    }

    /// Whether the page at `home` is on.
    fn on(&self, home: &str) -> bool {
        shown(self.shared, home)
    }

    /// Those of the players and clubs numbered `ids` that have a page.
    async fn linked(&self, ids: Vec<i64>, clubs: bool) -> Result<HashSet<i64>, Response> {
        if clubs {
            if !self.on("/clubs") {
                return Ok(HashSet::new());
            }
            let book = self.shared.clubs.read();
            let world = |id: &i64| {
                let club = book.club(ClubId(*id));
                club.is_some_and(|club| club.kind == ClubType::World)
            };
            return Ok(ids.into_iter().filter(world).collect());
        }
        if !self.on("/players") {
            return Ok(HashSet::new());
        }
        let backend = Backend::new(Arc::clone(self.shared));
        let read = backend.store(move |store| {
            let accounts: Vec<_> = ids.into_iter().map(AccountId).collect();
            Ok(store.visibility().of_all(&accounts)?)
        });
        let seen = read.await.map_err(|_| super::failed())?;
        let shown = seen.into_iter().filter(|(_, seen)| seen.shows.profile);
        Ok(shown.map(|(account, _)| account.0).collect())
    }
}

/// The page at the path of `request`; `None` for a path that is not one of these.
pub(super) async fn route(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    request: &Request,
) -> Option<Response> {
    let path = request.path.as_str();
    if request.method != Method::Get {
        return None;
    }
    if path == "/times.js" {
        let script = Response::new(
            200,
            "text/javascript; charset=utf-8",
            include_str!("times.js"),
        );
        return Some(script.with_cache(Cache::Day));
    }
    if path == "/goals.js" && shown(shared, "/goals") {
        let script = include_str!("goals.js");
        let script = Response::new(200, "text/javascript; charset=utf-8", script);
        return Some(script.with_cache(Cache::Day));
    }
    if path == "/news.rss" && shown(shared, "/news") {
        let taken = web.pages.take(client, PER_MINUTE, Instant::now());
        return Some(match taken.passed {
            true => news::feed(shared),
            false => api::past(taken),
        });
    }
    if let Some(picture) = showcase::picture(shared, web, client, request).await {
        return Some(picture);
    }
    let (home, ..) = PAGES.into_iter().find(|(home, ..)| {
        let rest = path.strip_prefix(home);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })?;
    let taken = web.pages.take(client, PER_MINUTE, Instant::now());
    if !taken.passed {
        return Some(refused(shared, home, &api::past(taken)));
    }
    if !shown(shared, home) {
        let off = Response::text(404, "this server does not show this page");
        return Some(refused(shared, home, &off));
    }
    let ask = Ask {
        shared,
        web,
        client,
        query: Form::parse(request.query.as_deref().unwrap_or_default().as_bytes()),
    };
    if home == showcase::HOME {
        let page = showcase::page(&ask, request, &path[home.len()..]).await;
        return Some(page.unwrap_or_else(|refusal| refused(shared, home, &refusal)));
    }
    if home == collections::HOME {
        let page = collections::page(&ask, request, &path[home.len()..]).await;
        return Some(page.unwrap_or_else(|refusal| refused(shared, home, &refusal)));
    }
    let parts: Vec<&str> = path.split('/').skip(1).collect();
    let page = match parts[..] {
        ["events"] => events::page(&ask).await,
        ["leaderboards"] => boards::list(&ask).await,
        ["leaderboards", id] => boards::page(&ask, id).await,
        ["players"] => players::search(&ask).await,
        ["players", name] => players::page(&ask, name).await,
        ["clubs"] => clubs::list(&ask).await,
        ["clubs", id] => clubs::page(&ask, id).await,
        ["market"] => market::list(&ask).await,
        ["market", "item"] => market::page(&ask).await,
        ["goals"] => Ok(goals::page(&ask)),
        ["news"] => news::list(&ask),
        ["news", id] => news::page(&ask, id),
        ["status"] => status::page(&ask).await,
        ["winners"] => winners::past(&ask).await,
        ["winners", "hall"] => winners::hall(&ask).await,
        ["winners", board] => winners::page(&ask, board).await,
        _ => Err(Response::text(404, "there is no page at this address")),
    };
    Some(match page {
        Ok(page) => {
            let feed = home == "/news" && shared.auth.public_url.is_some();
            let head = match home {
                "/goals" => GOALS_SCRIPT.to_owned(),
                _ if feed => news::head(),
                _ => String::new(),
            };
            let shown = document(&head, &nav(shared, Some(home)), &page, 200);
            match home {
                "/goals" => shown.with_policy(JOIN_POLICY),
                _ => shown,
            }
        }
        Err(refusal) => refused(shared, home, &refusal),
    })
}

/// The links to the pages that are on, `here` marked; empty when none is.
pub(super) fn nav(shared: &Shared, here: Option<&str>) -> String {
    let news = !shared.moderation.site().news.is_empty();
    let goals = !shared.goals.all().is_empty();
    // A player's own page is linked where the player is signed in: on itself and on the account page.
    let own = here == Some(collections::HOME);
    let on = |home: &str| {
        shown(shared, home)
            && (home != "/news" || news)
            && (home != "/goals" || goals)
            && (home != collections::HOME || own)
    };
    let pages = PAGES.into_iter().filter(|(home, ..)| on(home));
    links(
        pages.map(|(path, key, ..)| (path, named(key).unwrap_or(key))),
        here,
    )
}

fn links<'a>(pages: impl Iterator<Item = (&'a str, &'a str)>, here: Option<&str>) -> String {
    let links: String = pages
        .map(|(path, name)| {
            let current = match here {
                Some(here) if here == path => " aria-current=\"true\"",
                _ => "",
            };
            format!("<li><a href=\"{path}\"{current}>{name}</a></li>")
        })
        .collect();
    if links.is_empty() {
        return links;
    }
    format!(
        "<nav class=\"pages\" aria-label=\"{t_about_the_game}\"><ul>{links}</ul></nav>",
        t_about_the_game = t!("open.about_the_game")
    )
}

fn document(head: &str, nav: &str, page: &Page, status: u16) -> Response {
    framed(
        head,
        nav,
        page,
        status,
        &format!(
            "<a href=\"/signin\">{t_sign_in}</a>",
            t_sign_in = t!("common.sign_in")
        ),
    )
}

/// A page for one who may be signed in.
fn personal(nav: &str, page: &Page, status: u16, signed_in: bool) -> Response {
    let link = match signed_in {
        true => format!(
            "<a href=\"/\">{t_your_account}</a>",
            t_your_account = t!("common.your_account")
        ),
        false => format!(
            "<a href=\"/signin\">{t_sign_in}</a>",
            t_sign_in = t!("common.sign_in")
        ),
    };
    framed("", nav, page, status, &link)
}

fn framed(head: &str, nav: &str, page: &Page, status: u16, link: &str) -> Response {
    let Page { title, lead, main } = page;
    let words = for_script(&[
        ("days", t!("open.days_left")),
        ("zone", t!("open.zone")),
        ("no_zone", t!("open.no_zone")),
    ]);
    let body = format!(
        "{HEAD}<title>{title}: {SERVER}</title><style>{STYLE}</style><script src=\"/times.js\"{words} defer></script>{head}</head>\
<body class=\"open\"><a class=\"skip\" href=\"#main\">{t_skip}</a>\
<header class=\"board\"><div class=\"top\"><p class=\"brand\"><a href=\"/\">{SERVER}</a></p>\
{link}</div><h1>{title}</h1><p>{lead}</p></header>{nav}\
<main id=\"main\" tabindex=\"-1\">{main}</main></body></html>\n",
        t_skip = t!("open.skip")
    );
    Response::new(status, "text/html; charset=utf-8", body).with_policy(LINK_POLICY)
}

/// The page in place of `refusal`, the API's or one in plain text.
fn refused(shared: &Shared, home: &str, refusal: &Response) -> Response {
    let read = serde_json::from_slice::<Value>(&refusal.body).ok();
    let read = read.and_then(|read| match read["error"].as_str() {
        Some("off") => Some("this server does not show this page".to_owned()),
        _ => read["message"].as_str().map(str::to_owned),
    });
    let why = read.unwrap_or_else(|| String::from_utf8_lossy(&refusal.body).into_owned());
    let title = match refusal.status {
        404 => t!("wrong.not_found"),
        500.. => t!("wrong.failed"),
        _ => t!("wrong.did_not_work"),
    };
    let page = Page {
        title: title.to_owned(),
        lead: escape(&super::told(&why)).into(),
        main: format!("<p><a href=\"/\">{}</a></p>", t!("common.to_the_front")),
    };
    let answer = document("", &nav(shared, Some(home)), &page, refusal.status);
    let wait = refusal
        .headers
        .iter()
        .find(|(name, _)| *name == "Retry-After");
    match wait {
        Some((_, wait)) => answer.with_header("Retry-After", wait.clone()),
        None => answer,
    }
}

fn items<'a>(found: &'a Value, name: &str) -> &'a [Value] {
    found[name].as_array().map_or(&[], Vec::as_slice)
}

/// The numbers of the players or clubs in `rows`.
fn ids<'a>(rows: impl IntoIterator<Item = &'a Value>) -> Vec<i64> {
    rows.into_iter()
        .filter_map(|row| row["id"].as_i64())
        .collect()
}

/// The name of the player in `row`, a link when `linked` has it.
fn player(row: &Value, linked: &HashSet<i64>) -> Html {
    let name = row["name"].as_str().unwrap_or_default();
    match row["id"].as_i64() {
        Some(id) if linked.contains(&id) => Html::made(format!(
            "<a href=\"/players/{}\">{}</a>",
            percent_encoded(name),
            escape(name)
        )),
        _ => escape(name),
    }
}

/// The name of the club in `row`, a link when `linked` has it.
fn club(row: &Value, linked: &HashSet<i64>) -> Html {
    match row["id"].as_i64() {
        Some(id) if linked.contains(&id) => Html::made(format!(
            "<a href=\"/clubs/{id}\">{}</a>",
            text(&row["name"])
        )),
        _ => text(&row["name"]),
    }
}

/// The name in `row`, or its `key` as words.
fn name_or(row: &Value, key: &str) -> Html {
    match row["name"].as_str() {
        Some(name) if !name.is_empty() => escape(name),
        _ => spoken(row[key].as_str().unwrap_or_default()),
    }
}

/// A key of the game's files as words: `fast_fishing`, `DAYS_BADGE` or `LunarLancer`.
fn spoken(key: &str) -> Html {
    escape(&unfolded(key))
}

/// `key` in words, as plain text.
fn unfolded(key: &str) -> String {
    let words = if key.contains('_') {
        key.replace('_', " ").to_lowercase()
    } else {
        let mut words = String::new();
        for c in key.chars() {
            if c.is_ascii_uppercase() && !words.is_empty() {
                words.push(' ');
            }
            words.push(c);
        }
        words
    };
    let mut chars = words.chars();
    let first = chars.next().map(|c| c.to_ascii_uppercase());
    first.into_iter().chain(chars).collect()
}

/// A whole number with its thousands apart; what is over a whole one is left out.
fn number(value: &Value) -> String {
    let whole = value.as_i64();
    let whole = whole.or_else(|| value.as_f64().map(|value| value.floor() as i64));
    whole.map(grouped).unwrap_or_default()
}

/// The text `value` holds, escaped; empty when it holds none.
fn text(value: &Value) -> Html {
    escape(value.as_str().unwrap_or_default())
}

fn time_in(value: &Value) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(value.as_str()?, &Rfc3339).ok()
}

/// `at` in UTC, which `times.js` turns into the visitor's own time.
fn moment(at: OffsetDateTime) -> Html {
    let at = at.to_offset(time::UtcOffset::UTC);
    let shown = texts::moment(at);
    match at.format(&Rfc3339) {
        Ok(machine) => Html::made(format!(
            "<time class=\"at\" datetime=\"{machine}\">{shown}</time>"
        )),
        Err(_) => Html::made(shown),
    }
}

/// The links to the pages of the list `found` before and after this one; `address` ends where the number goes.
fn pager(address: &str, found: &Value) -> String {
    let read = |name: &str| found[name].as_u64().unwrap_or_default();
    let (page, last) = (
        read("page"),
        read("total").div_ceil(read("per_page").max(1)).max(1),
    );
    if last == 1 && page == 1 {
        return String::new();
    }
    let link = |to: u64, rel: &str, words: &str| {
        format!("<a rel=\"{rel}\" href=\"{address}{to}\">{words}</a>")
    };
    let before = match page {
        0 | 1 => String::new(),
        page => link((page - 1).min(last), "prev", t!("pager.before")),
    };
    let after = match page < last {
        true => link(page + 1, "next", t!("pager.after")),
        false => String::new(),
    };
    let at = t!(
        "pager.page",
        page = page.to_string(),
        last = last.to_string()
    );
    format!(
        "<nav class=\"pager\" aria-label=\"{t_more}\">{before}<span>{at}</span>{after}</nav>",
        t_more = t!("pager.more")
    )
}
