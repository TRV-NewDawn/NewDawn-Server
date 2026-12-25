//! `server.history` (`libretrv_store::history`).

use libretrv_admin::history::{DayPoint, HistoryParams, LoadPoint, MoneyPoint, ServerHistory};
use libretrv_admin::{AdminError, to_result};
use serde_json::Value;
use time::OffsetDateTime;

use super::{Backend, timestamp};

/// The seconds of a step over `days`: some 100 to 370 of them.
const fn step(days: u16) -> u32 {
    match days {
        0..=1 => 300,
        2..=7 => 3600,
        8..=31 => 21_600,
        _ => 86_400,
    }
}

pub(super) fn count(n: i64) -> u64 {
    u64::try_from(n).unwrap_or(0)
}

/// The mean of a `sum` over `samples`.
#[allow(clippy::cast_precision_loss)]
fn mean(sum: i64, samples: i64) -> f64 {
    sum as f64 / samples.max(1) as f64
}

/// What the panel calls the currency `code` of the store.
pub(super) fn currency(code: String) -> String {
    match code.as_str() {
        "TWC" => "credits".to_owned(),
        "TWP" => "cubits".to_owned(),
        "FLUX" => "flux".to_owned(),
        _ => code,
    }
}

impl Backend {
    /// `server.history`.
    pub(super) async fn history(&self, params: HistoryParams) -> Result<Value, AdminError> {
        let days = params.days;
        let step_s = step(days);
        let now = OffsetDateTime::now_utc();
        let (load, day_numbers, money) = self
            .store(move |store| {
                let history = store.history();
                Ok((
                    history.load(now, days, i64::from(step_s))?,
                    history.days(now.date(), days)?,
                    history.money(now.date(), days)?,
                ))
            })
            .await?;
        to_result(&ServerHistory {
            step_s,
            load: load
                .into_iter()
                .map(|step| LoadPoint {
                    at: timestamp(step.at),
                    players: mean(step.players, step.samples),
                    players_max: u32::try_from(step.players_max).unwrap_or(0),
                    busy: mean(step.busy, step.samples) / 100.0,
                    busy_max: mean(step.busy_max, 100),
                })
                .collect(),
            days: day_numbers
                .into_iter()
                .map(|day| DayPoint {
                    day: day.day,
                    sign_ups: count(day.sign_ups),
                    players: day.players.map(count),
                    returning: day.returning.map(count),
                })
                .collect(),
            money: money
                .into_iter()
                .map(|day| MoneyPoint {
                    day: day.day,
                    currency: currency(day.currency),
                    came: count(day.came),
                    went: count(day.went),
                })
                .collect(),
        })
    }
}
