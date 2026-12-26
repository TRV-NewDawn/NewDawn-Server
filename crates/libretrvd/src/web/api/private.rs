//! A player's own data, for an app with the player's token and the scope for it.

use std::net::IpAddr;
use std::sync::Arc;

use libretrv_admin::http::{Request, Response};
use libretrv_admin::{AdminError, ApiPart, ApiScope, CollectionKindName, Timestamp};
use libretrv_content::tables::player_metric;
use libretrv_store::auth::digest;
use libretrv_store::oauth::Bearer;
use libretrv_store::{AccountId, Relation};
use serde_json::{Value, json};

use super::{Api, PRIVATE_PER_MINUTE, busy, error, not_found, part_off, past, told, too_many};
use crate::admin::{Backend, metrics_named};
use crate::collection_tracker::Tracker;
use crate::schedule::now_ms;
use crate::server::Shared;
use crate::web::form::Form;
use crate::web::open::collections;
use crate::web::page::rank_name;

/// What each collection holds, had or lacked, with where it comes from.
const ENTRIES: &[&str] = &["collections", "entries"];

/// The scope of what `/api/v1/me` and `parts` read.
fn scope_of(parts: &[&str]) -> Option<ApiScope> {
    match parts {
        [] => Some(ApiScope::Profile),
        ENTRIES => Some(ApiScope::Collections),
        [part] => part
            .parse()
            .ok()
            .filter(|scope| !matches!(scope, ApiScope::Profile | ApiScope::Openid)),
        _ => None,
    }
}

/// A refusal that says what a token lacks (RFC 6750).
fn refuse(status: u16, code: &str, message: &str, scope: Option<ApiScope>) -> Response {
    let scope = scope.map_or_else(String::new, |scope| format!(", scope=\"{scope}\""));
    error(status, code, message).with_header(
        "WWW-Authenticate",
        format!("Bearer error=\"{code}\"{scope}"),
    )
}

/// The answer to `/api/v1/me` and `parts`.
pub(super) async fn answer(
    shared: &Arc<Shared>,
    api: &Api,
    client: IpAddr,
    request: &Request,
    parts: &[&str],
) -> Response {
    let Some(scope) = scope_of(parts) else {
        return not_found();
    };
    if !shared.api_part_on(ApiPart::Own(scope)) {
        return part_off();
    }
    if parts == ENTRIES && !crate::web::open::shown(shared, collections::HOME) {
        return not_found();
    }
    own(shared, api, client, request, scope).await
}

/// What the player of `request`'s token lets its app see of `scope`.
pub(super) async fn own(
    shared: &Arc<Shared>,
    api: &Api,
    client: IpAddr,
    request: &Request,
    scope: ApiScope,
) -> Response {
    let token = request.header("authorization").and_then(|value| {
        let (scheme, token) = value.split_once(' ')?;
        scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
    });
    let Some(token) = token else {
        return error(401, "unauthorized", "this needs a player's token; see /api")
            .with_header("WWW-Authenticate", "Bearer");
    };
    if api.refused.full(client, tokio::time::Instant::now()) {
        return too_many();
    }
    let (hash, now) = (digest(token), time::OffsetDateTime::now_utc());
    let read = shared
        .store
        .call(move |store| store.oauth().bearer(&hash, now))
        .await;
    let bearer = match read {
        Ok(Ok(Some(bearer))) => bearer,
        Ok(Ok(None)) => {
            api.refused.note(client, tokio::time::Instant::now());
            let why = "this token does not work, or no longer";
            return refuse(401, "invalid_token", why, None);
        }
        _ => return busy(),
    };
    let limit = bearer
        .per_minute
        .map_or(PRIVATE_PER_MINUTE, |own| own as usize);
    let key = (bearer.app, bearer.account.0);
    let taken = api.private.take(key, limit, tokio::time::Instant::now());
    let answer = if taken.passed {
        told(given(shared, request, scope, &bearer).await, taken)
    } else {
        past(taken)
    };
    shared.api_usage.count(bearer.app, answer.status);
    answer
}

/// What `bearer` reads of `scope`.
async fn given(
    shared: &Arc<Shared>,
    request: &Request,
    scope: ApiScope,
    bearer: &Bearer,
) -> Response {
    if !bearer.scopes.iter().any(|held| held == scope.name()) {
        let why = format!("the player did not allow this app the scope {scope}");
        return refuse(403, "insufficient_scope", &why, Some(scope));
    }
    let query = Form::parse(request.query.as_deref().unwrap_or_default().as_bytes());
    if request.path.ends_with("/collections/entries") {
        return match entries(shared, bearer.account, &query).await {
            Ok(found) => Response::json(200, &found),
            Err(refusal) => refusal,
        };
    }
    let kind = match query.get("kind").filter(|_| scope == ApiScope::Collections) {
        None => None,
        Some(kind) => match kind.parse::<CollectionKindName>() {
            Ok(kind) => Some(kind),
            Err(why) => return error(400, "bad_request", &why.to_string()),
        },
    };
    match read_scope(shared, bearer.account, scope, kind).await {
        Ok(value) => Response::json(200, &value),
        Err(_) => busy(),
    }
}

/// A page of the entries that `query` asks for, with how many of each group `account` has when it names one collection.
async fn entries(
    shared: &Arc<Shared>,
    account: AccountId,
    query: &Form,
) -> Result<Value, Response> {
    let wrong = |why: &str| error(400, "bad_request", why);
    let book = Tracker::book(shared).await.ok_or_else(busy)?;
    let filter = collections::filter_of(query, &book).map_err(|why| wrong(&why))?;
    let page = match query.get("page") {
        None => 1,
        Some(typed) => (typed.parse::<usize>().ok().filter(|page| *page > 0))
            .ok_or_else(|| wrong("page is a number from 1"))?,
    };
    let read = collections::read(shared, account, filter.kind).await;
    let (book, held) = read.ok_or_else(busy)?;
    let now = now_ms();
    let rows = book.rows(&held, &filter, now);
    let few = rows
        .iter()
        .skip((page - 1).saturating_mul(collections::PER_PAGE));
    let items = few.take(collections::PER_PAGE).map(|row| {
        json!({
            "kind": row.kind.kind,
            "key": row.entry.key,
            "name": row.entry.name,
            "group": collections::group_name(row.group()),
            "have": row.have,
            "sources": row.sources(now).collect::<Vec<_>>(),
        })
    });
    let mut found = json!({
        "page": page,
        "per_page": collections::PER_PAGE,
        "total": rows.len(),
        "items": items.collect::<Vec<_>>(),
    });
    if let Some(kind) = filter.kind.and_then(|kind| book.kind(kind)) {
        let groups = kind.groups.iter().zip(kind.counts(&held)).enumerate();
        let groups = groups.map(|(at, (name, (owned, total)))| {
            json!({"group": at, "name": collections::group_name(name), "owned": owned, "total": total})
        });
        found["groups"] = groups.collect();
    }
    Ok(found)
}

async fn read_scope(
    shared: &Arc<Shared>,
    id: AccountId,
    scope: ApiScope,
    kind: Option<CollectionKindName>,
) -> Result<Value, AdminError> {
    let backend = Backend::new(Arc::clone(shared));
    match scope {
        ApiScope::Openid => (super::openid::who(shared, id).await)
            .ok_or_else(|| AdminError::internal("the account cannot be read")),
        ApiScope::Profile => {
            let read = backend.for_account(id, move |store, host| {
                let Some(account) = store.accounts().get(id)? else {
                    return Ok(Value::Null);
                };
                let name = account.display_name.as_deref();
                let mut player = host.api_player(store, id, name)?;
                let time = |at: time::OffsetDateTime| {
                    Timestamp::from_unix_seconds(at.unix_timestamp()).map(|at| at.to_string())
                };
                player["member_since"] = json!(time(account.created_at));
                player["last_login_at"] = json!(account.last_login.and_then(time));
                Ok(player)
            });
            read.await
        }
        ApiScope::Inventory | ApiScope::Items => {
            let whole = scope == ApiScope::Items;
            let read =
                backend.for_account(id, move |store, host| Ok(host.api_items(store, id, whole)?));
            Ok(json!({"items": read.await?}))
        }
        ApiScope::Friends => {
            let read = backend.store(move |store| {
                let mut list = store.friends().list(id)?;
                list.retain(|row| row.relation == Relation::Friend);
                let ids: Vec<_> = list.iter().map(|row| row.other).collect();
                let seen = store.visibility().of_all(&ids)?;
                let friends = list.iter().filter_map(|row| {
                    let since = Timestamp::from_unix_seconds(row.since);
                    Some(json!({
                        "name": seen.get(&row.other)?.name,
                        "since": since.map(|at| at.to_string()),
                    }))
                });
                Ok(friends.collect::<Vec<_>>())
            });
            Ok(json!({"friends": read.await?}))
        }
        ApiScope::Trades => {
            let read = backend.for_account(id, move |store, host| Ok(host.api_trades(store, id)?));
            Ok(json!({"trades": read.await?}))
        }
        ApiScope::Listings => {
            let read = backend.for_account(id, move |store, host| {
                let now = time::OffsetDateTime::now_utc().unix_timestamp() * 1000;
                Ok(host.api_listings(store, id, now)?)
            });
            Ok(json!({"listings": read.await?}))
        }
        ApiScope::Currencies => {
            let read = backend.for_account(id, move |store, _| {
                let wallet = store.wallets().get(id)?;
                Ok(json!({"credits": wallet.credits, "cubits": wallet.cubits}))
            });
            read.await
        }
        ApiScope::Playtime | ApiScope::Stats => {
            let read = backend.for_account(id, move |store, host| {
                host.write_tallies(store, Some(id));
                Ok(store.metrics().load(id)?)
            });
            let counters = read.await?;
            if scope == ApiScope::Stats {
                return Ok(json!({"stats": metrics_named(counters)}));
            }
            let seconds = player_metric("SecondsLoggedIn");
            let played = counters.iter().find(|(metric, _)| Some(*metric) == seconds);
            Ok(json!({"seconds": played.map_or(0, |(_, seconds)| *seconds)}))
        }
        ApiScope::Claims => {
            let read = backend.for_account(id, move |store, host| Ok(host.api_claims(store, id)?));
            Ok(json!({"claims": read.await?}))
        }
        ApiScope::Collections => {
            let read = backend.for_account(id, move |store, host| {
                Ok(host.api_collections(store, id, kind)?)
            });
            read.await
        }
        ApiScope::Clubs => {
            let read = backend.store(move |store| {
                let mut clubs = Vec::new();
                for member in store.clubs().clubs_of(id)? {
                    let invited = libretrv_world::clubs::Rank::INVITED.get();
                    if member.rank > invited
                        && let Some(club) = store.clubs().get(member.club)?
                    {
                        clubs.push(json!({
                            "id": club.id.0,
                            "name": club.name,
                            "rank": rank_name(member.rank),
                        }));
                    }
                }
                Ok(clubs)
            });
            Ok(json!({"clubs": read.await?}))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_scope_has_one_address() {
        for scope in ApiScope::ALL.into_iter().skip(1) {
            let parts: &[&str] = match scope {
                ApiScope::Profile => &[],
                _ => &[scope.name()],
            };
            assert_eq!(scope_of(parts), Some(scope));
        }
        assert_eq!(scope_of(&["profile"]), None);
        assert_eq!(scope_of(&["openid"]), None);
        assert_eq!(scope_of(&["inventory", "x"]), None);
        assert_eq!(scope_of(&[""]), None);
    }
}
