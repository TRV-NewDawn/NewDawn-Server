//! The bug reports that players send from the launcher, and how they stand. A report names no
//! account: whoever sent it holds a key, of which trvd keeps the digest alone.

use std::net::IpAddr;
use std::sync::Arc;

use libretrv_admin::http::Response;
use libretrv_store::StoreError;
use libretrv_store::auth::digest;
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;
use tokio::time::Instant;
use tracing::info;

use super::{Web, failed};
use crate::server::Shared;
use crate::token::fill_random;

/// Reports an address may send in an hour.
pub(super) const SENT_PER_HOUR: usize = 5;

/// The longest text of a report, in characters.
const SAID_MAX: usize = 2000;

/// The most bytes of the log and details put to it.
const DETAILS_MAX: usize = 32 * 1024;

/// The most reports asked about at once.
const ASKED_MAX: usize = 20;

#[derive(Deserialize)]
struct Sent {
    said: String,
    #[serde(default)]
    details: String,
}

#[derive(Deserialize)]
struct Asked {
    keys: Vec<String>,
}

/// How one report stands, as the launcher reads it.
#[derive(Serialize)]
struct Stands {
    /// `open`, `fixed`, `closed`, or `gone` for one that is not kept any more.
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    answer: Option<String>,
}

fn is_plain(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
}

/// `POST /launcher/bugs`: keeps a report and answers with its key.
pub(super) async fn send(shared: &Arc<Shared>, web: &Web, client: IpAddr, body: &[u8]) -> Response {
    let Ok(Sent { said, details }) = serde_json::from_slice(body) else {
        return Response::text(400, "The report cannot be read.");
    };
    let said = said.trim().to_owned();
    if said.is_empty() {
        return Response::text(400, "Write what happened.");
    }
    if said.chars().count() > SAID_MAX || details.len() > DETAILS_MAX {
        return Response::text(413, "The report is too long.");
    }
    if !is_plain(&said) || !is_plain(&details) {
        return Response::text(400, "The report has characters that are not text.");
    }
    // Taken before the store is asked, so that many at once count too.
    if !web.bugs.take(client, SENT_PER_HOUR, Instant::now()).passed {
        return Response::text(
            429,
            "You sent several reports already; try again in an hour.",
        );
    }
    let mut key = [0; 32];
    if fill_random(&mut key).is_err() {
        return failed();
    }
    let key = hex::encode(key);
    let hash = digest(&key);
    let kept = shared
        .store
        .call(move |store| {
            let now = OffsetDateTime::now_utc();
            store.bug_reports().file(&hash, &said, &details, now)
        })
        .await;
    match kept {
        Ok(Ok(Some(id))) => {
            info!(id, "launcher: a bug report came");
            Response::json(200, &json!({ "key": key }))
        }
        Ok(Ok(None)) => Response::text(
            503,
            "The server has as many reports as it keeps; try again another day.",
        ),
        _ => failed(),
    }
}

/// `POST /launcher/bugs/state`: how the reports of some keys stand, in their order.
pub(super) async fn state(shared: &Arc<Shared>, body: &[u8]) -> Response {
    let Ok(Asked { keys }) = serde_json::from_slice(body) else {
        return Response::text(400, "The question cannot be read.");
    };
    if keys.len() > ASKED_MAX {
        return Response::text(400, "That asks about too many reports.");
    }
    let found = shared
        .store
        .call(move |store| {
            let bugs = store.bug_reports();
            let rows = keys.iter().map(|key| bugs.by_key(&digest(key)));
            rows.collect::<Result<Vec<_>, StoreError>>()
        })
        .await;
    let Ok(Ok(found)) = found else {
        return failed();
    };
    let reports = found.into_iter().map(|row| match row {
        Some(row) => Stands {
            state: row.state.as_str(),
            answer: row.answer,
        },
        None => Stands {
            state: "gone",
            answer: None,
        },
    });
    Response::json(200, &json!({ "reports": reports.collect::<Vec<_>>() }))
}
