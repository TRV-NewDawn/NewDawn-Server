//! The admin methods of the community goals (`crate::goals`).

use libretrv_admin::goals::{GoalCount, GoalDeleteParams, GoalInfo, GoalSaveParams, Goals};
use libretrv_admin::{AdminError, Timestamp, to_result};
use libretrv_store::Actor;
use libretrv_store::goals::{Goal, NewGoal};
use serde_json::Value;
use time::OffsetDateTime;

use super::Backend;
use super::admins::row_id;
use crate::goals::{COUNTS, counted_as, gift, look, state, unit};
use crate::schedule::now_ms;

fn at(ms: i64) -> Option<Timestamp> {
    Timestamp::from_unix_seconds(ms.div_euclid(1000))
}

/// `at` in Unix ms, to the second.
fn ms(at: Timestamp) -> i64 {
    OffsetDateTime::from(at)
        .unix_timestamp()
        .saturating_mul(1000)
}

fn info(goal: &Goal, now: i64) -> Option<GoalInfo> {
    let of = &goal.goal;
    Some(GoalInfo {
        id: goal.id.unsigned_abs(),
        title: of.title.clone(),
        text: of.text.clone(),
        counts: of.counts.clone(),
        unit: unit(goal).to_owned(),
        target: of.target.unsigned_abs(),
        counted: goal.counted.unsigned_abs(),
        state: state(goal, now),
        starts: at(of.starts_at)?,
        ends: at(of.ends_at)?,
        reached: goal.reached_at.and_then(at),
        least: of.least.unsigned_abs(),
        players: goal.players.unsigned_abs(),
        gift: gift(goal),
        gifts: goal.gifts.unsigned_abs(),
        paid: goal.paid_at.is_some(),
    })
}

impl Backend {
    /// `goals.list`, and what the others return.
    pub(super) async fn goals(&self) -> Result<Value, AdminError> {
        let goals = self.store(|store| Ok(store.goals().all()?)).await?;
        let now = now_ms();
        to_result(&Goals {
            goals: goals.iter().filter_map(|goal| info(goal, now)).collect(),
            counts: COUNTS
                .iter()
                .map(|(name, unit, _)| GoalCount {
                    name: (*name).to_owned(),
                    unit: (*unit).to_owned(),
                })
                .collect(),
        })
    }

    /// `goals.save`.
    pub(super) async fn save_goal(
        &self,
        actor: Actor,
        params: GoalSaveParams,
    ) -> Result<Value, AdminError> {
        let Some((_, metrics)) = counted_as(&params.counts) else {
            return Err(AdminError::invalid_params("that cannot be counted"));
        };
        let now = now_ms();
        let id = params.id.map(row_id);
        let ends_at = ms(params.ends);
        if id.is_none() && ends_at <= now {
            return Err(AdminError::invalid_params("that end has passed"));
        }
        let begun = match (id, params.starts) {
            (Some(id), None) => {
                let goals = self.store(|store| Ok(store.goals().all()?)).await?;
                goals
                    .iter()
                    .find(|goal| goal.id == id)
                    .map(|goal| goal.goal.starts_at)
            }
            _ => None,
        };
        if let Some(gift) = &params.gift {
            let gift = super::gift_of(gift.template.clone(), &gift.items, gift.text.as_deref())?;
            self.can_give(gift).await?;
        }
        let kept = params.gift.as_ref().map(serde_json::to_string).transpose();
        let goal = NewGoal {
            title: params.title.trim().to_owned(),
            text: params.text.trim().to_owned(),
            counts: params.counts,
            metrics,
            target: row_id(params.target),
            starts_at: params.starts.map(ms).or(begun).unwrap_or(now / 1000 * 1000),
            ends_at,
            least: row_id(params.least),
            gift: kept.map_err(|_| AdminError::internal("the gift does not write"))?,
            for_all: params.gift.is_some_and(|gift| gift.everyone),
        };
        let saved = self
            .store(move |store| Ok(store.goals().save(actor, id, &goal, now)?))
            .await?;
        if saved.is_none() {
            return Err(AdminError::not_found("there is no such goal"));
        }
        look(&self.shared, self).await?;
        self.goals().await
    }

    /// `goals.delete`.
    pub(super) async fn delete_goal(
        &self,
        actor: Actor,
        params: GoalDeleteParams,
    ) -> Result<Value, AdminError> {
        let id = row_id(params.id);
        let gone = self
            .store(move |store| Ok(store.goals().delete(actor, id)?))
            .await?;
        if !gone {
            return Err(AdminError::not_found("there is no such goal"));
        }
        look(&self.shared, self).await?;
        self.goals().await
    }
}
