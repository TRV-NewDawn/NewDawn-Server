//! What trvd itself puts in the stream of events (`libretrv_store::events`): the server's own state and what the
//! worlds tell. The store records the rest with the change it is about.

use std::sync::Arc;
use std::time::Duration;

use libretrv_store::{AccountId, EventKind};
use serde_json::{Value, json};
use time::OffsetDateTime;
use tracing::{info, warn};

use crate::server::Shared;

/// How often the old events are dropped.
const PRUNE: Duration = Duration::from_secs(3600);

/// Records that `kind` happened now, to `account` if to one.
pub(crate) async fn record(
    shared: &Shared,
    kind: EventKind,
    account: Option<AccountId>,
    details: Value,
) {
    let kept = shared
        .store
        .call(move |store| store.events().record(kind, account, &details))
        .await;
    match kept {
        Ok(Ok(())) => {}
        Ok(Err(error)) => warn!(%kind, %error, "an event was not recorded"),
        Err(_) => warn!(%kind, "an event was not recorded: the store is gone"),
    }
}

/// Records that the server is up, and whether it had stopped in order before.
pub(crate) async fn started(shared: &Shared) {
    let last = shared
        .store
        .call(|store| {
            let kinds = [EventKind::ServerUp, EventKind::ServerDown];
            store.events().last_of(&kinds)
        })
        .await;
    let crashed = matches!(last, Ok(Ok(Some(EventKind::ServerUp))));
    let details = json!({ "after_crash": crashed });
    record(shared, EventKind::ServerUp, None, details).await;
}

/// Drops the events kept long enough, now and then every [`PRUNE`] while trvd runs.
pub(crate) fn serve(shared: &Arc<Shared>) {
    let task = Arc::clone(shared);
    shared.tracker.spawn(async move {
        let mut prunes = tokio::time::interval(PRUNE);
        loop {
            tokio::select! {
                () = task.shutdown.cancelled() => return,
                _ = prunes.tick() => {}
            }
            let now = OffsetDateTime::now_utc();
            match task
                .store
                .call(move |store| store.events().prune(now))
                .await
            {
                Ok(Ok(0)) | Err(_) => {}
                Ok(Ok(rows)) => info!(rows, "old events were dropped"),
                Ok(Err(error)) => warn!(%error, "old events were not dropped"),
            }
        }
    });
}
