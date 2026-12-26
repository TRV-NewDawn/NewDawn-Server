//! What anyone may read: the server's status, the leaderboards and what players see of each other.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use libretrv_admin::http::{Request, Response};
use libretrv_admin::{ApiPart, Timestamp};
use libretrv_content::tables::ClubType;
use libretrv_store::{AccountId, ClubId, Seen, Store, StoreError};
use libretrv_world::clubs::Club;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::{Api, SEARCHES_PER_MINUTE, busy, error, kept, not_found, part_off};
use crate::admin::Backend;
use crate::collection_tracker::Tracker;
use crate::server::Shared;
use crate::web::form::Form;
use crate::web::open::collections;
use crate::web::page::rank_name;
use crate::web::pages::summary;
use crate::world::host::{ApiBoard, ApiContest, ApiPrice, ApiRanking, DAY_MS, time_of};

/// How long a ranking is kept.
const KEPT: Duration = Duration::from_secs(60);

const PER_PAGE: usize = 50;
const PER_PAGE_MAX: usize = 100;

/// The fewest letters of a name to search for, and the most players a search finds.
const SEARCH_MIN: usize = 3;
const FOUND_MAX: usize = 20;

/// How many days ahead the calendar shows, unless asked otherwise, and at most.
const DAYS: usize = 30;
const DAYS_MAX: usize = 90;

/// The winners of a contest in the list of all.
const WINNERS_LISTED: usize = 3;

/// The lists read in the last minute.
#[derive(Default)]
pub(super) struct Boards {
    list: Option<(Instant, Arc<Vec<ApiBoard>>)>,
    rankings: HashMap<(i64, bool), (Instant, Arc<ApiRanking>)>,
    prices: Option<(Instant, Arc<Vec<ApiPrice>>)>,
    contests: Option<(Instant, Arc<Vec<ApiContest>>)>,
    past: Option<(Instant, Arc<Vec<ApiContest>>)>,
}

/// A page of a list, as the query asks.
struct Page {
    page: usize,
    per_page: usize,
}

impl Page {
    fn asked(query: &Form) -> Result<Self, Response> {
        Ok(Self {
            page: number(query, "page", 1)?,
            per_page: number(query, "per_page", PER_PAGE)?.min(PER_PAGE_MAX),
        })
    }

    fn of<T>(&self, all: impl ExactSizeIterator<Item = T>) -> Value
    where
        T: Into<Value>,
    {
        let total = all.len();
        let skipped = (self.page - 1).saturating_mul(self.per_page);
        let items: Vec<Value> = (all.skip(skipped).take(self.per_page).map(Into::into)).collect();
        json!({"page": self.page, "per_page": self.per_page, "total": total, "items": items})
    }
}

fn fresh<T: ?Sized>(held: Option<&(Instant, Arc<T>)>) -> Option<Arc<T>> {
    held.filter(|(at, _)| at.elapsed() < KEPT)
        .map(|(_, held)| Arc::clone(held))
}

async fn boards(shared: &Arc<Shared>, api: &Api) -> Result<Arc<Vec<ApiBoard>>, Response> {
    let mut held = api.boards.lock().await;
    if let Some(list) = fresh(held.list.as_ref()) {
        return Ok(list);
    }
    let backend = Backend::new(Arc::clone(shared));
    let read = backend.world(|_, host| Ok(host.api_boards()));
    let list = Arc::new(read.await.map_err(|_| busy())?);
    held.list = Some((Instant::now(), Arc::clone(&list)));
    Ok(list)
}

/// The ranking of `board`, one of [`boards`].
async fn ranking(
    shared: &Arc<Shared>,
    api: &Api,
    board: i64,
    last: bool,
) -> Result<Arc<ApiRanking>, Response> {
    let mut held = api.boards.lock().await;
    if let Some(ranking) = fresh(held.rankings.get(&(board, last))) {
        return Ok(ranking);
    }
    let backend = Backend::new(Arc::clone(shared));
    let read = backend.world(move |store, host| Ok(host.api_ranking(store, board, last)?));
    let ranking = Arc::new(read.await.map_err(|_| busy())?);
    let now = Instant::now();
    held.rankings
        .insert((board, last), (now, Arc::clone(&ranking)));
    Ok(ranking)
}

async fn prices(shared: &Arc<Shared>, api: &Api) -> Result<Arc<Vec<ApiPrice>>, Response> {
    let mut held = api.boards.lock().await;
    if let Some(prices) = fresh(held.prices.as_ref()) {
        return Ok(prices);
    }
    let backend = Backend::new(Arc::clone(shared));
    let read = backend.world(|store, host| Ok(host.api_market(store)?));
    let prices = Arc::new(read.await.map_err(|_| busy())?);
    held.prices = Some((Instant::now(), Arc::clone(&prices)));
    Ok(prices)
}

async fn contests(shared: &Arc<Shared>, api: &Api) -> Result<Arc<Vec<ApiContest>>, Response> {
    let mut held = api.boards.lock().await;
    if let Some(contests) = fresh(held.contests.as_ref()) {
        return Ok(contests);
    }
    let backend = Backend::new(Arc::clone(shared));
    let read = backend.world(|store, host| Ok(host.api_winners(store)?));
    let contests = Arc::new(read.await.map_err(|_| busy())?);
    held.contests = Some((Instant::now(), Arc::clone(&contests)));
    Ok(contests)
}

async fn past(shared: &Arc<Shared>, api: &Api) -> Result<Arc<Vec<ApiContest>>, Response> {
    let mut held = api.boards.lock().await;
    if let Some(past) = fresh(held.past.as_ref()) {
        return Ok(past);
    }
    let backend = Backend::new(Arc::clone(shared));
    let read = backend.world(|store, host| Ok(host.api_past_winners(store)?));
    let past = Arc::new(read.await.map_err(|_| busy())?);
    held.past = Some((Instant::now(), Arc::clone(&past)));
    Ok(past)
}

/// The answer to `/api/v1/` and `parts`.
pub(super) async fn answer(
    shared: &Arc<Shared>,
    api: &Api,
    client: IpAddr,
    request: &Request,
    parts: &[&str],
) -> Response {
    let query = Form::parse(request.query.as_deref().unwrap_or_default().as_bytes());
    match read(shared, api, client, parts, &query).await {
        Ok(value) => kept(request, &value),
        Err(refusal) => refusal,
    }
}

/// What `/api/v1/` and `parts` say to `query`.
pub(super) async fn read(
    shared: &Arc<Shared>,
    api: &Api,
    client: IpAddr,
    parts: &[&str],
    query: &Form,
) -> Result<Value, Response> {
    let needs: &[ApiPart] = match parts {
        ["status", ..] => &[ApiPart::Status],
        ["boards", ..] => &[ApiPart::Boards],
        ["players", "by-id", _, "boards"] | ["players", _, "boards"] => {
            &[ApiPart::Players, ApiPart::Boards]
        }
        ["players", ..] => &[ApiPart::Players],
        ["market", ..] => &[ApiPart::Market],
        ["clubs", ..] => &[ApiPart::ClubList],
        ["winners", ..] => &[ApiPart::Winners],
        ["events"] => &[ApiPart::Events],
        _ => &[],
    };
    if !needs.iter().all(|part| shared.api_part_on(*part)) {
        return Err(part_off());
    }
    if parts.first() == Some(&"news") && !crate::web::open::shown(shared, "/news") {
        return Err(part_off());
    }
    if parts.first() == Some(&"goals") && !crate::web::open::shown(shared, "/goals") {
        return Err(part_off());
    }
    match parts {
        ["openapi.json"] => Ok(super::docs::openapi(shared)),
        ["status"] => Ok(status(shared)),
        ["status", "parts"] => status_parts(shared).await,
        ["goals"] => {
            let now = crate::schedule::now_ms();
            let goals = shared.goals.all();
            let told = goals
                .iter()
                .map(|goal| crate::web::open::goals::told(goal, now));
            Ok(json!({"goals": told.collect::<Vec<_>>()}))
        }
        ["news"] => news(shared, query),
        ["news", id] => post(shared, id),
        ["scopes"] => Ok(scopes(shared)),
        ["boards"] => boards(shared, api)
            .await
            .map(|list| json!({"boards": *list})),
        ["boards", id] => board(shared, api, query, id).await,
        ["market"] => market(shared, api, query).await,
        ["market", "history"] => market_days(shared, query).await,
        ["clubs"] => clubs(shared, query),
        ["clubs", id] => club(shared, id).await,
        ["winners"] => winners(shared, api).await,
        ["winners", "past"] => past_winners(shared, api, query).await,
        ["winners", "hall"] => hall(shared, api, query).await,
        ["winners", id] => winners_of(shared, api, query, id).await,
        ["events"] => events(shared, query).await,
        ["players"] => {
            let taken = api
                .searches
                .take(client, SEARCHES_PER_MINUTE, Instant::now());
            if !taken.passed {
                return Err(super::past(taken));
            }
            search(shared, query).await
        }
        ["players", "by-id", id] => player(shared, Who::Id(id)).await,
        ["players", "by-id", id, "boards"] => places(shared, api, Who::Id(id)).await,
        ["players", name] => player(shared, Who::Name(name)).await,
        ["players", name, "boards"] => places(shared, api, Who::Name(name)).await,
        _ => Err(not_found()),
    }
}

fn status(shared: &Shared) -> Value {
    let started = time::OffsetDateTime::now_utc() - shared.started.elapsed();
    let started = Timestamp::from_unix_seconds(started.unix_timestamp());
    json!({
        "name": shared.auth.name,
        "build": shared.build_profile,
        "players_online": shared.registry.summaries().len(),
        "started_at": started.map(|at| at.to_string()),
    })
}

/// Characters of a post that a list of them shows.
const SUMMARY: usize = 200;

/// Whether the server's parts work, and on the days before.
async fn status_parts(shared: &Arc<Shared>) -> Result<Value, Response> {
    let backend = Backend::new(Arc::clone(shared));
    let read = backend.store(|store| Ok(store.status().parts()?));
    let parts = read.await.map_err(|_| busy())?.into_iter().map(|part| {
        let days = part.days.iter().map(|day| {
            let at = time_of(day.day * DAY_MS);
            json!({
                "day": at.as_deref().and_then(|at| at.get(..10)),
                "looks": day.looks,
                "down": day.down,
            })
        });
        json!({
            "part": part.part.as_str(),
            "state": part.state.as_str(),
            "since": time_of(part.since),
            "checked_at": time_of(part.checked_at),
            "days": days.collect::<Vec<_>>(),
        })
    });
    Ok(json!({"parts": parts.collect::<Vec<_>>()}))
}

/// The site's news, the newest first, each with its first words.
pub(in crate::web) fn news(shared: &Shared, query: &Form) -> Result<Value, Response> {
    let page = Page::asked(query)?;
    let posts = shared.moderation.site().news;
    Ok(page.of(posts.iter().map(|post| {
        json!({
            "id": post.number,
            "kind": post.kind,
            "title": post.title,
            "summary": summary(&post.text, SUMMARY),
            "posted_at": post.posted_at,
            "changed_at": post.changed_at,
        })
    })))
}

/// One post of the news, whole.
pub(in crate::web) fn post(shared: &Shared, id: &str) -> Result<Value, Response> {
    let posts = shared.moderation.site().news;
    let id = id.parse().ok();
    let post = posts.iter().find(|post| Some(post.number) == id);
    let post = post.ok_or_else(|| error(404, "not_found", "there is no such post"))?;
    Ok(json!({
        "id": post.number,
        "kind": post.kind,
        "title": post.title,
        "text": post.text,
        "posted_at": post.posted_at,
        "changed_at": post.changed_at,
    }))
}

fn scopes(shared: &Shared) -> Value {
    let scopes = shared.api_scopes().into_iter();
    let scopes = scopes.map(|scope| json!({"name": scope.name(), "text": scope.text()}));
    json!({"scopes": scopes.collect::<Vec<_>>()})
}

/// The number the query names `name`, `default` when it does not.
fn number(query: &Form, name: &str, default: usize) -> Result<usize, Response> {
    let read = match query.get(name) {
        None => Some(default),
        Some(typed) => typed.parse().ok().filter(|number| *number > 0),
    };
    read.ok_or_else(|| error(400, "bad_request", &format!("{name} is a number from 1")))
}

async fn board(shared: &Arc<Shared>, api: &Api, query: &Form, id: &str) -> Result<Value, Response> {
    let list = boards(shared, api).await?;
    let board = id.parse().ok();
    let board = list
        .iter()
        .find(|known| Some(known.id) == board)
        .ok_or_else(|| error(404, "not_found", "there is no such leaderboard"))?;
    let last = match query.get("period") {
        None | Some("current") => false,
        Some("last") if board.resets != "never" => true,
        Some("last") => {
            return Err(error(400, "bad_request", "this leaderboard never resets"));
        }
        Some(_) => return Err(error(400, "bad_request", "period is current or last")),
    };
    let page = Page::asked(query)?;
    let ranking = ranking(shared, api, board.id, last).await?;
    let (ends, rows) = &*ranking;
    let mut found = page.of(rows.iter().map(|row| {
        json!({
            "position": row.position,
            "rank": row.rank,
            "id": row.id,
            "name": row.name,
            "score": row.score,
        })
    }));
    found["board"] = json!(board);
    found["period_ends_at"] = json!((*ends > 0).then(|| time_of(*ends)).flatten());
    Ok(found)
}

async fn market(shared: &Arc<Shared>, api: &Api, query: &Form) -> Result<Value, Response> {
    let page = Page::asked(query)?;
    let prices = prices(shared, api).await?;
    let item = query.get("item");
    let name = query.get("name").map(|name| name.trim().to_lowercase());
    let named = |price: &&ApiPrice| {
        let holds = |text: &str| {
            let held = price.name.as_ref();
            held.is_some_and(|held| held.to_lowercase().contains(text))
        };
        item.is_none_or(|item| item == price.item) && name.as_deref().is_none_or(holds)
    };
    let found: Vec<&ApiPrice> = prices.iter().filter(named).collect();
    Ok(page.of(found.into_iter().map(|price| json!(price))))
}

async fn market_days(shared: &Arc<Shared>, query: &Form) -> Result<Value, Response> {
    let item = query.text("item").to_owned();
    if item.is_empty() {
        return Err(error(400, "bad_request", "item is an item's path"));
    }
    let backend = Backend::new(Arc::clone(shared));
    let read = backend.world(move |store, host| Ok(host.api_market_days(store, &item)?));
    let days = read.await.map_err(|_| busy())?;
    days.ok_or_else(|| error(404, "not_found", "there is no such item"))
}

/// The clubs with a world of their own; a vault club is its members' store room.
fn clubs(shared: &Shared, query: &Form) -> Result<Value, Response> {
    let page = Page::asked(query)?;
    let name = query.get("name").map(|name| name.trim().to_lowercase());
    let book = shared.clubs.read();
    let mut found: Vec<&Club> = (book.clubs())
        .filter(|club| club.kind == ClubType::World)
        .filter(|club| {
            let holds = |text: &str| club.name.to_lowercase().contains(text);
            name.as_deref().is_none_or(holds)
        })
        .collect();
    found.sort_by_cached_key(|club| {
        let level = std::cmp::Reverse(club.progress.level);
        (level, club.name.to_lowercase(), club.id)
    });
    Ok(page.of(found.into_iter().map(club_facts)))
}

fn club_facts(club: &Club) -> Value {
    let members = club.members.values();
    let members = members.filter(|member| member.rank.is_member()).count();
    json!({
        "id": club.id.0,
        "name": club.name,
        "level": club.progress.level,
        "members": members,
    })
}

/// A club with its message and the members whose profile is for anyone.
async fn club(shared: &Arc<Shared>, id: &str) -> Result<Value, Response> {
    let id = id.parse().ok().map(ClubId);
    let held = {
        let book = shared.clubs.read();
        let club = id.and_then(|id| book.club(id));
        let club = club.filter(|club| club.kind == ClubType::World);
        club.map(|club| {
            let members = club.members.iter();
            let members = members.filter(|(_, member)| member.rank.is_member());
            let ranks = members.map(|(&account, member)| (account, member.rank.get()));
            let mut facts = club_facts(club);
            facts["message"] = json!(club.motd);
            (facts, ranks.collect::<Vec<_>>())
        })
    };
    let (mut club, mut ranks) =
        held.ok_or_else(|| error(404, "not_found", "there is no such club"))?;
    let accounts: Vec<AccountId> = ranks.iter().map(|(account, _)| *account).collect();
    let backend = Backend::new(Arc::clone(shared));
    let read = backend.store(move |store| Ok(store.visibility().of_all(&accounts)?));
    let seen = read.await.map_err(|_| busy())?;
    ranks.sort_by_key(|(account, rank)| (std::cmp::Reverse(*rank), *account));
    let shown = ranks.iter().filter_map(|(account, rank)| {
        let seen = seen.get(account).filter(|seen| seen.shows.profile)?;
        Some(json!({"id": account.0, "name": seen.name, "rank": rank_name(*rank)}))
    });
    club["public_members"] = shown.collect();
    Ok(club)
}

fn contest_facts(contest: &ApiContest) -> Value {
    json!({
        "board": contest.board,
        "name": contest.name,
        "period": contest.period,
        "ended_at": contest.ended_at,
    })
}

async fn winners(shared: &Arc<Shared>, api: &Api) -> Result<Value, Response> {
    let contests = contests(shared, api).await?;
    let listed = contests.iter().map(|contest| {
        let mut facts = contest_facts(contest);
        let first = contest.winners.iter().take(WINNERS_LISTED);
        facts["total"] = json!(contest.winners.len());
        facts["first"] = json!(first.collect::<Vec<_>>());
        facts
    });
    Ok(json!({"contests": listed.collect::<Vec<_>>()}))
}

async fn winners_of(
    shared: &Arc<Shared>,
    api: &Api,
    query: &Form,
    board: &str,
) -> Result<Value, Response> {
    let page = Page::asked(query)?;
    let contests = contests(shared, api).await?;
    let board = board.parse().ok();
    let contest = contests
        .iter()
        .find(|contest| Some(contest.board) == board)
        .ok_or_else(|| error(404, "not_found", "no such contest ended last"))?;
    let mut found = page.of(contest.winners.iter().map(|winner| json!(winner)));
    found["contest"] = contest_facts(contest);
    Ok(found)
}

/// The first three of every ended contest that is kept.
async fn past_winners(shared: &Arc<Shared>, api: &Api, query: &Form) -> Result<Value, Response> {
    let page = Page::asked(query)?;
    let past = past(shared, api).await?;
    Ok(page.of(past.iter().map(|contest| {
        let mut facts = contest_facts(contest);
        facts["winners"] = json!(contest.winners);
        facts
    })))
}

/// How often each player came first, second and third in [`past_winners`]' contests, the one with most first places
/// first.
async fn hall(shared: &Arc<Shared>, api: &Api, query: &Form) -> Result<Value, Response> {
    let page = Page::asked(query)?;
    let past = past(shared, api).await?;
    let mut held: HashMap<i64, (&str, [u32; 3])> = HashMap::new();
    for winner in past.iter().flat_map(|contest| &contest.winners) {
        let (_, places) = held.entry(winner.id).or_insert((&winner.name, [0; 3]));
        let place = usize::try_from(winner.rank - 1).ok();
        if let Some(count) = place.and_then(|place| places.get_mut(place)) {
            *count += 1;
        }
    }
    let mut held: Vec<_> = held.into_iter().collect();
    held.sort_by_key(|&(id, (_, places))| (std::cmp::Reverse(places), id));
    let mut found = page.of(held.into_iter().map(|(id, (name, [first, second, third]))| {
        json!({"id": id, "name": name, "first": first, "second": second, "third": third})
    }));
    found["since"] = json!(past.last().map(|contest| &contest.ended_at));
    Ok(found)
}

async fn events(shared: &Arc<Shared>, query: &Form) -> Result<Value, Response> {
    let days = number(query, "days", DAYS)?.min(DAYS_MAX);
    let page = Page::asked(query)?;
    let backend = Backend::new(Arc::clone(shared));
    let read = backend.world(move |_, host| Ok(host.api_events(days as i64)));
    let events = read.await.map_err(|_| busy())?;
    let mut found = page.of(events.into_iter());
    found["days"] = json!(days);
    Ok(found)
}

async fn search(shared: &Arc<Shared>, query: &Form) -> Result<Value, Response> {
    let name = query.get("name").unwrap_or_default().trim().to_owned();
    if name.chars().count() < SEARCH_MIN {
        let why = format!("name is the first {SEARCH_MIN} letters of a player's name, or more");
        return Err(error(400, "bad_request", &why));
    }
    let backend = Backend::new(Arc::clone(shared));
    let read = backend.store(move |store| Ok(store.visibility().search(&name, FOUND_MAX)?));
    let found = read.await.map_err(|_| busy())?.into_iter();
    let found = found.map(|seen| json!({"id": seen.account.0, "name": seen.name}));
    Ok(json!({"items": found.collect::<Vec<_>>()}))
}

/// Whom a path names.
#[derive(Clone, Copy)]
enum Who<'a> {
    Id(&'a str),
    Name(&'a str),
}

enum Asked {
    Id(AccountId),
    Name(String),
}

impl Asked {
    /// The player, when its profile is for anyone ([`libretrv_store::visibility`]).
    fn find(&self, store: &mut Store) -> Result<Option<Seen>, StoreError> {
        let visibility = store.visibility();
        let seen = match self {
            Self::Id(id) => visibility.of(*id)?,
            Self::Name(name) => visibility.named(name)?,
        };
        Ok(seen.filter(|seen| seen.shows.profile))
    }
}

fn asked(who: Who<'_>) -> Result<Asked, Response> {
    let asked = match who {
        Who::Id(id) => id.parse().ok().map(|id| Asked::Id(AccountId(id))),
        Who::Name(name) => super::super::form::percent_decoded(name).map(Asked::Name),
    };
    asked.ok_or_else(no_player)
}

fn no_player() -> Response {
    error(404, "not_found", "there is no such player")
}

async fn player(shared: &Arc<Shared>, who: Who<'_>) -> Result<Value, Response> {
    let asked = asked(who)?;
    let backend = Backend::new(Arc::clone(shared));
    let counted = crate::web::open::shown(shared, collections::HOME);
    let read = backend.world(move |store, host| {
        let Some(seen) = asked.find(store)? else {
            return Ok(None);
        };
        let mut player = host.api_player(store, seen.account, Some(&seen.name))?;
        let (badges, titles) = host.api_honours(store, seen.account)?;
        player["badges"] = json!(badges);
        player["titles"] = json!(titles);
        let held = counted.then(|| host.held_of(store, seen.account, None));
        Ok(Some((player, held)))
    });
    let read = read.await.map_err(|_| busy())?;
    let (mut player, held) = read.ok_or_else(no_player)?;
    if let Some(held) = held {
        let book = Tracker::book(shared).await.ok_or_else(busy)?;
        let kinds = book.kinds.iter().map(|kind| {
            let (owned, total) = collections::whole(kind, &held);
            json!({"kind": kind.kind, "owned": owned, "total": total})
        });
        player["collections"] = kinds.collect();
    }
    Ok(player)
}

async fn places(shared: &Arc<Shared>, api: &Api, who: Who<'_>) -> Result<Value, Response> {
    let asked = asked(who)?;
    let backend = Backend::new(Arc::clone(shared));
    let read = backend.store(move |store| Ok(asked.find(store)?));
    let seen = read.await.map_err(|_| busy())?.ok_or_else(no_player)?;
    let mut places = Vec::new();
    for board in boards(shared, api).await?.iter() {
        if board.ranks != "players" {
            continue;
        }
        let ranking = ranking(shared, api, board.id, false).await?;
        if let Some(row) = ranking.1.iter().find(|row| row.id == seen.account.0) {
            places.push(json!({
                "board": board,
                "position": row.position,
                "rank": row.rank,
                "score": row.score,
                "total": ranking.1.len(),
            }));
        }
    }
    Ok(json!({"id": seen.account.0, "name": seen.name, "places": places}))
}
