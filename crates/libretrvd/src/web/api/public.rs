//! What anyone may read: the server's status, the leaderboards and what players see of each other.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use libretrv_admin::http::{Request, Response};
use libretrv_admin::{ApiPart, Timestamp};
use libretrv_store::{Account, AccountId, Store, StoreError};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::{Api, busy, error, kept, not_found, part_off};
use crate::admin::Backend;
use crate::server::Shared;
use crate::web::form::Form;
use crate::world::host::{ApiBoard, ApiRanking, time_of};

/// How long a ranking is kept.
const KEPT: Duration = Duration::from_secs(60);

const PER_PAGE: usize = 50;
const PER_PAGE_MAX: usize = 100;

/// The boards and rankings read in the last minute.
#[derive(Default)]
pub(super) struct Boards {
    list: Option<(Instant, Arc<Vec<ApiBoard>>)>,
    rankings: HashMap<(i64, bool), (Instant, Arc<ApiRanking>)>,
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

/// The answer to `/api/v1/` and `parts`.
pub(super) async fn answer(
    shared: &Arc<Shared>,
    api: &Api,
    request: &Request,
    parts: &[&str],
) -> Response {
    let needs: &[ApiPart] = match parts {
        ["status"] => &[ApiPart::Status],
        ["boards", ..] => &[ApiPart::Boards],
        ["players", "by-id", _, "boards"] | ["players", _, "boards"] => {
            &[ApiPart::Players, ApiPart::Boards]
        }
        ["players", ..] => &[ApiPart::Players],
        _ => &[],
    };
    if !needs.iter().all(|part| shared.api_part_on(*part)) {
        return part_off();
    }
    let read = match parts {
        ["openapi.json"] => Ok(super::docs::openapi(shared)),
        ["status"] => Ok(status(shared)),
        ["scopes"] => Ok(scopes(shared)),
        ["boards"] => boards(shared, api)
            .await
            .map(|list| json!({"boards": *list})),
        ["boards", id] => board(shared, api, request, id).await,
        ["players", "by-id", id] => player(shared, Who::Id(id)).await,
        ["players", "by-id", id, "boards"] => places(shared, api, Who::Id(id)).await,
        ["players", name] => player(shared, Who::Name(name)).await,
        ["players", name, "boards"] => places(shared, api, Who::Name(name)).await,
        _ => Err(not_found()),
    };
    match read {
        Ok(value) => kept(request, &value),
        Err(refusal) => refusal,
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

async fn board(
    shared: &Arc<Shared>,
    api: &Api,
    request: &Request,
    id: &str,
) -> Result<Value, Response> {
    let list = boards(shared, api).await?;
    let board = id.parse().ok();
    let board = list
        .iter()
        .find(|known| Some(known.id) == board)
        .ok_or_else(|| error(404, "not_found", "there is no such leaderboard"))?;
    let query = Form::parse(request.query.as_deref().unwrap_or_default().as_bytes());
    let last = match query.get("period") {
        None | Some("current") => false,
        Some("last") if board.resets != "never" => true,
        Some("last") => {
            return Err(error(400, "bad_request", "this leaderboard never resets"));
        }
        Some(_) => return Err(error(400, "bad_request", "period is current or last")),
    };
    let page = number(&query, "page", 1)?;
    let per_page = number(&query, "per_page", PER_PAGE)?.min(PER_PAGE_MAX);
    let ranking = ranking(shared, api, board.id, last).await?;
    let (ends, rows) = &*ranking;
    let skipped = (page - 1).saturating_mul(per_page);
    let items = rows.iter().skip(skipped).take(per_page).map(|row| {
        json!({
            "position": row.position,
            "rank": row.rank,
            "id": row.id,
            "name": row.name,
            "score": row.score,
        })
    });
    Ok(json!({
        "board": board,
        "period_ends_at": (*ends > 0).then(|| time_of(*ends)).flatten(),
        "page": page,
        "per_page": per_page,
        "total": rows.len(),
        "items": items.collect::<Vec<_>>(),
    }))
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
    /// The account, when it has a name in game, may log in and is not banned.
    fn find(&self, store: &mut Store) -> Result<Option<Account>, StoreError> {
        let id = match self {
            Self::Id(id) => *id,
            Self::Name(name) => match store.friends().named(name)? {
                Some((id, _)) => id,
                None => return Ok(None),
            },
        };
        let known = store.accounts().get(id)?;
        let known = known.filter(|account| account.allowed && account.display_name.is_some());
        let login = store.auth().login_of(id)?;
        let whole = login.is_none_or(|login| login.approved && !login.is_provisional());
        let shown = whole && !crate::moderation::banned(store, id)?;
        Ok(known.filter(|_| shown))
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
    let read = backend.world(move |store, host| {
        let Some(account) = asked.find(store)? else {
            return Ok(None);
        };
        let name = account.display_name.as_deref();
        Ok(Some(host.api_player(store, account.id, name)?))
    });
    read.await.map_err(|_| busy())?.ok_or_else(no_player)
}

async fn places(shared: &Arc<Shared>, api: &Api, who: Who<'_>) -> Result<Value, Response> {
    let asked = asked(who)?;
    let backend = Backend::new(Arc::clone(shared));
    let read = backend.store(move |store| Ok(asked.find(store)?));
    let account = read.await.map_err(|_| busy())?.ok_or_else(no_player)?;
    let mut places = Vec::new();
    for board in boards(shared, api).await?.iter() {
        if board.ranks != "players" {
            continue;
        }
        let ranking = ranking(shared, api, board.id, false).await?;
        if let Some(row) = ranking.1.iter().find(|row| row.id == account.id.0) {
            places.push(json!({
                "board": board,
                "position": row.position,
                "rank": row.rank,
                "score": row.score,
                "total": ranking.1.len(),
            }));
        }
    }
    Ok(json!({"id": account.id.0, "name": account.display_name, "places": places}))
}
