//! `GET /api/v1/app/events`: what happened on the server, for the one app that `api.feed` names, such as a bot that
//! tells the staff. It reads the kinds configured there and nothing else. `GET /api/v1/app/discord` tells the same app
//! which player connected a Discord account.

use std::sync::Arc;

use libretrv_admin::Feature;
use libretrv_admin::http::{Request, Response};
use libretrv_store::StoreError;
use libretrv_store::events::PAGE_MAX;
use serde_json::json;

use super::{error, oauth, told};
use crate::admin::Backend;
use crate::server::Shared;
use crate::web::form::Form;

/// The events past `after`, the oldest first; without `after` none, only where the stream stands.
pub(super) async fn answer(
    shared: &Arc<Shared>,
    api: &super::Api,
    client: std::net::IpAddr,
    request: &Request,
) -> Response {
    let (app, taken) =
        match oauth::app_of(shared, &api.apps, api, client, request, &Form::parse(b"")).await {
            Ok(proven) => proven,
            Err(answer) => return answer,
        };
    let feed = (shared.auth.api_feed.as_ref()).filter(|_| shared.feature_on(Feature::DiscordBot));
    let Some(feed) = feed.filter(|feed| feed.app == app.client_id) else {
        let why = "this app may not read the server's events";
        return told(error(403, "forbidden", why), taken);
    };
    let query = Form::parse(request.query.as_deref().unwrap_or_default().as_bytes());
    let after = match query.get("after").map(str::parse::<i64>) {
        None => None,
        Some(Ok(after)) if after >= 0 => Some(after),
        Some(_) => return told(error(400, "bad_request", "after is a number from 0"), taken),
    };
    let kinds = feed.kinds.clone();
    let backend = Backend::new(Arc::clone(shared));
    let read = backend
        .world(move |store, host| {
            let page = store
                .events()
                .shown_after(after.unwrap_or(i64::MAX), &kinds, PAGE_MAX)?;
            let mut events = Vec::with_capacity(page.events.len());
            for event in page.events {
                events.push(crate::events::told(store, host, event)?);
            }
            let next = if after.is_none() {
                page.newest
            } else {
                page.next
            };
            Ok::<_, StoreError>(json!({ "events": events, "next": next, "newest": page.newest }))
                .map_err(Into::into)
        })
        .await;
    match read {
        Ok(page) => told(Response::json(200, &page), taken),
        Err(_) => super::busy(),
    }
}

/// The account number to which Discord's `user` is connected.
pub(super) async fn player(
    shared: &Arc<Shared>,
    api: &super::Api,
    client: std::net::IpAddr,
    request: &Request,
) -> Response {
    let (app, taken) =
        match oauth::app_of(shared, &api.apps, api, client, request, &Form::parse(b"")).await {
            Ok(proven) => proven,
            Err(answer) => return answer,
        };
    let feed = shared.auth.api_feed.as_ref();
    if feed.is_none_or(|feed| feed.app != app.client_id) {
        let why = "this app may not ask for players";
        return told(error(403, "forbidden", why), taken);
    }
    let query = Form::parse(request.query.as_deref().unwrap_or_default().as_bytes());
    let user = query.text("user").to_owned();
    let found = match shared.feature_on(Feature::DiscordConnect) {
        true => {
            let read = shared
                .store
                .call(move |store| store.auth().by_discord(&user));
            read.await
        }
        false => Ok(Ok(None)),
    };
    match found {
        Ok(Ok(Some(account))) => told(Response::json(200, &json!({ "id": account.0 })), taken),
        Ok(Ok(None)) => told(error(404, "not_found", "no player connected it"), taken),
        _ => super::busy(),
    }
}
