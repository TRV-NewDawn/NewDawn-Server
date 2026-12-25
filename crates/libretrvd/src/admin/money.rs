//! `economy.watch` (`libretrv_store::money_watch`).

use libretrv_admin::money::{
    JumpRule, MoneyFlowRow, MoneyJumpRow, MoneyMover, MoneySource, MoneyWatch, MoneyWatchParams,
};
use libretrv_admin::{AdminError, to_result};
use libretrv_store::money_watch::{JUMP_DAYS, JUMP_DAYS_MIN, JUMP_LEAST, JUMP_TIMES, MoneyKind};
use serde_json::Value;
use time::OffsetDateTime;

use super::Backend;
use super::history::{count, currency};
use super::moderation::label_of;

impl Backend {
    /// `economy.watch`.
    pub(super) async fn money_watch(&self, params: MoneyWatchParams) -> Result<Value, AdminError> {
        let today = OffsetDateTime::now_utc().date();
        let (flows, jumps) = self
            .store(move |store| {
                let (flows, found) = store.money_watch(today, params.days)?;
                let mut jumps = Vec::with_capacity(found.len());
                for jump in found {
                    let mut movers = Vec::with_capacity(jump.movers.len());
                    for (id, amount) in jump.movers {
                        movers.push(MoneyMover {
                            account: label_of(store, id)?,
                            amount: count(amount),
                        });
                    }
                    jumps.push(MoneyJumpRow {
                        day: jump.day.to_string(),
                        currency: currency(jump.currency),
                        reason: jump.reason,
                        came: jump.came,
                        amount: count(jump.amount),
                        usual: count(jump.usual),
                        movers,
                    });
                }
                Ok((flows, jumps))
            })
            .await?;
        let flows = flows.into_iter().map(|flow| MoneyFlowRow {
            currency: currency(flow.currency),
            reason: flow.reason,
            source: match flow.kind {
                MoneyKind::Play => MoneySource::Play,
                MoneyKind::Between => MoneySource::Between,
                MoneyKind::Admin => MoneySource::Admin,
                MoneyKind::Account => MoneySource::Account,
            },
            came: count(flow.came),
            went: count(flow.went),
            came_before: count(flow.came_before),
            went_before: count(flow.went_before),
        });
        let least = JUMP_LEAST.map(|(code, least)| (currency(code.to_owned()), count(least)));
        to_result(&MoneyWatch {
            flows: flows.collect(),
            jumps,
            rule: JumpRule {
                times: u32::try_from(JUMP_TIMES).unwrap_or(0),
                days: JUMP_DAYS,
                days_min: JUMP_DAYS_MIN,
                least: least.into(),
            },
        })
    }
}
