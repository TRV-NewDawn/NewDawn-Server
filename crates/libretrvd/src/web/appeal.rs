//! A banned player's appeal, sent from the account page.

use std::net::IpAddr;
use std::sync::Arc;

use libretrv_store::{APPEAL_MAX, StoreError};
use time::OffsetDateTime;
use tokio::time::Instant;
use tracing::info;

use super::account::{Done, Visitor};
use super::form::Form;
use super::page::{FormName, Refusal};
use super::{Web, refusal};
use crate::server::Shared;
use crate::texts::{say, t};

/// Appeals from one address in an hour.
pub(super) const SENT_PER_HOUR: usize = 5;

/// Files the appeal typed against the ban named.
pub(super) async fn send(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    visitor: &Visitor,
    form: &Form,
) -> Result<Done, Refusal> {
    let text = form.text("text").to_owned();
    let refuse = |status, field, why: &str| {
        Err(Refusal {
            typed: text.clone(),
            ..refusal(status, FormName::Appeal, field, why)
        })
    };
    let now = Instant::now();
    if web.appeals.full(client, now) {
        let why = t!("bans.too_many");
        return refuse(429, None, why);
    }
    web.appeals.note(client, now);
    let account = visitor.login.account;
    let ban: i64 = form.text("ban").parse().unwrap_or_default();
    let written = text.clone();
    let filed = shared
        .store
        .call(move |store| {
            let now = OffsetDateTime::now_utc();
            store.appeals().file(account, ban, &written, now)
        })
        .await;
    match filed {
        Ok(Ok(Some(row))) => {
            info!(account = %account, appeal = row.id, "account page: appeal sent");
            Ok(Done::Said("appeal"))
        }
        Ok(Ok(None)) => {
            let why = t!("bans.over");
            refuse(409, None, why)
        }
        Ok(Err(StoreError::InvalidInput(_))) => {
            let why = say!(
                "bans.write",
                most = i64::try_from(APPEAL_MAX).unwrap_or(i64::MAX)
            );
            refuse(400, Some("text"), &why)
        }
        _ => Ok(Done::Failed),
    }
}
