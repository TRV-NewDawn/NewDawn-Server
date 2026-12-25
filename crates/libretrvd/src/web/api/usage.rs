//! What each app asked, counted here and written now and then, and the address where its developer reads it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use libretrv_admin::ApiAppDay;
use libretrv_admin::http::{Request, Response};
use libretrv_store::app_usage::{APP_DAYS_KEPT, AppUse};
use serde_json::json;
use time::{Date, OffsetDateTime};
use tracing::{info, warn};

use super::{error, oauth};
use crate::server::Shared;
use crate::store_actor::StoreHandle;
use crate::web::form::Form;

const FLUSH: Duration = Duration::from_secs(60);
const PRUNE: Duration = Duration::from_secs(3600);

const DAYS: u16 = 30;

/// The counts not written yet.
#[derive(Default)]
pub(crate) struct Usage {
    counts: Mutex<HashMap<(i64, Date), AppUse>>,
    writing: tokio::sync::Mutex<()>,
}

impl Usage {
    fn add(&self, app: i64, day: Date, more: AppUse) {
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        let held = counts.entry((app, day)).or_default();
        held.requests += more.requests;
        held.errors += more.errors;
        held.limited += more.limited;
    }

    /// Counts a request of app `app` that was answered with `status`.
    pub(super) fn count(&self, app: i64, status: u16) {
        let used = AppUse {
            requests: 1,
            errors: i64::from(status >= 400 && status != 429),
            limited: i64::from(status == 429),
        };
        self.add(app, OffsetDateTime::now_utc().date(), used);
    }

    /// Writes what was counted; what cannot be written waits for the next time.
    pub(crate) async fn flush(&self, store: &StoreHandle) {
        let _writing = self.writing.lock().await;
        let counts = {
            let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *counts)
        };
        if counts.is_empty() {
            return;
        }
        let rows: Vec<_> = (counts.iter())
            .map(|(&(app, day), &used)| (app, day, used))
            .collect();
        let failed = match store.call(move |store| store.oauth().add_use(&rows)).await {
            Ok(Ok(())) => return,
            Ok(Err(error)) => error.to_string(),
            Err(_) => "the store is gone".to_owned(),
        };
        warn!(error = %failed, "the apps' numbers were not written");
        for ((app, day), used) in counts {
            self.add(app, day, used);
        }
    }
}

/// Writes the counts every [`FLUSH`] and drops the old days every [`PRUNE`], until trvd stops; its shutdown writes
/// the last ones.
pub(crate) fn serve(shared: &Arc<Shared>) {
    let task = Arc::clone(shared);
    shared.tracker.spawn(async move {
        let mut flushes = tokio::time::interval(FLUSH);
        let mut prunes = tokio::time::interval(PRUNE);
        loop {
            tokio::select! {
                () = task.shutdown.cancelled() => return,
                _ = flushes.tick() => task.api_usage.flush(&task.store).await,
                _ = prunes.tick() => {
                    let today = OffsetDateTime::now_utc().date();
                    match task.store.call(move |store| store.oauth().prune_use(today)).await {
                        Ok(Ok(0)) | Err(_) => {}
                        Ok(Ok(rows)) => info!(rows, "old numbers of apps were dropped"),
                        Ok(Err(error)) => warn!(%error, "old numbers of apps were not dropped"),
                    }
                }
            }
        }
    });
}

/// `used`, as [`libretrv_store::oauth::OAuth::use_of`] gives it, as the API and the admin show it.
pub(crate) fn days_shown(used: Vec<(String, AppUse)>) -> Vec<ApiAppDay> {
    let days = used.into_iter().map(|(day, used)| ApiAppDay {
        day,
        requests: used.requests,
        errors: used.errors,
        limited: used.limited,
    });
    days.collect()
}

/// `GET /api/v1/app/usage`: an app's numbers, for who has its secret. Reading them is not counted.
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
    let query = Form::parse(request.query.as_deref().unwrap_or_default().as_bytes());
    let days = query.get("days").map_or(Some(DAYS), |typed| {
        let typed = typed.parse().ok();
        typed.filter(|days| (1..=APP_DAYS_KEPT).contains(days))
    });
    let Some(days) = days else {
        let why = format!("days is a number from 1 to {APP_DAYS_KEPT}");
        return super::told(error(400, "bad_request", &why), taken);
    };
    shared.api_usage.flush(&shared.store).await;
    let id = app.id;
    let read = shared.store.call(move |store| {
        let today = OffsetDateTime::now_utc().date();
        store.oauth().use_of(id, today, days)
    });
    let Ok(Ok(used)) = read.await else {
        return super::busy();
    };
    let answer = json!({
        "client_id": app.client_id,
        "name": app.name,
        "per_minute": app.per_minute.map_or(super::PRIVATE_PER_MINUTE, |own| own as usize),
        "days": days_shown(used),
    });
    super::told(Response::json(200, &answer), taken)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_is_not_an_error() {
        let usage = Usage::default();
        for status in [200, 304, 403, 429, 503] {
            usage.count(7, status);
        }
        usage.count(8, 200);
        let counts = usage.counts.lock().unwrap();
        let mut seen: Vec<_> = (counts.iter().map(|((app, _), used)| (*app, *used))).collect();
        seen.sort_by_key(|(app, _)| *app);
        let used = AppUse {
            requests: 5,
            errors: 2,
            limited: 1,
        };
        assert_eq!(seen[0], (7, used));
        assert_eq!(seen[1].1.errors, 0);
    }
}
