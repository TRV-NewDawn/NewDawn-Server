//! `account.timeline` and `account.sign_ins` (`libretrv_store::timeline`).

use libretrv_admin::operations::TradedStack;
use libretrv_admin::timeline::{
    SignInsParams, TIMELINE_DEFAULT, Timeline, TimelineEntry, TimelineKind, TimelineParams,
};
use libretrv_admin::{AccountRef, AdminError, Timestamp, to_result};
use libretrv_store::{AccountId, Actor, Moment, MomentKind, MovedStack, Store};
use serde_json::{Value, json};
use time::OffsetDateTime;

use super::moderation::label_of;
use super::{Backend, JobError, timestamp};

const fn moment_kind(kind: TimelineKind) -> MomentKind {
    match kind {
        TimelineKind::Sanction => MomentKind::Sanction,
        TimelineKind::Note => MomentKind::Note,
        TimelineKind::Report => MomentKind::Report,
        TimelineKind::Action => MomentKind::Action,
        TimelineKind::Trade => MomentKind::Trade,
        TimelineKind::Appeal => MomentKind::Appeal,
        TimelineKind::Event => MomentKind::Event,
    }
}

fn stacks(gave: Vec<MovedStack>) -> Vec<TradedStack> {
    let stack = |stack: MovedStack| TradedStack {
        prefab: stack.prefab,
        count: stack.count,
    };
    gave.into_iter().map(stack).collect()
}

/// `moment` of `player`'s timeline.
fn entry(store: &mut Store, player: AccountId, moment: Moment) -> Result<TimelineEntry, JobError> {
    let mut entry = TimelineEntry {
        at: timestamp(moment.at()),
        kind: String::new(),
        what: String::new(),
        text: None,
        by: None,
        other: None,
        until: None,
        gave: Vec::new(),
        got: Vec::new(),
        details: None,
    };
    let (kind, what) = match moment {
        Moment::Sanction(row) => {
            entry.text = Some(row.reason);
            entry.by = row.author;
            entry.until = row.ends_at.map(timestamp);
            (MomentKind::Sanction, row.kind.as_str().to_owned())
        }
        Moment::Note(row) => {
            entry.text = Some(row.text);
            entry.by = Some(row.author);
            (MomentKind::Note, "note".to_owned())
        }
        Moment::Report(row) => {
            let of = row.reported == player;
            let other = if of { row.reporter } else { row.reported };
            entry.text = row.outcome;
            entry.other = Some(label_of(store, other)?);
            (MomentKind::Report, if of { "of" } else { "by" }.to_owned())
        }
        Moment::Action(row) => {
            entry.text = row.note;
            entry.by = match row.actor {
                Actor::Person { id, .. } => Some(format!(
                    "admin {}",
                    row.admin.unwrap_or_else(|| id.to_string())
                )),
                Actor::Admin { uid, .. } => Some(format!("uid {uid}")),
                Actor::Server { .. } => None,
            };
            (MomentKind::Action, row.action)
        }
        Moment::Trade(row) => {
            let ([a, b], [gave_a, gave_b]) = (row.between, row.gave);
            let (other, gave, got) = if a == player {
                (b, gave_a, gave_b)
            } else {
                (a, gave_b, gave_a)
            };
            entry.other = Some(label_of(store, other)?);
            entry.gave = stacks(gave);
            entry.got = stacks(got);
            (MomentKind::Trade, "trade".to_owned())
        }
        Moment::Appeal(row) => {
            entry.text = Some(row.text);
            entry.details = row.answer.map(
                |answer| json!({ "reply": answer.text, "by": answer.by, "lifted": answer.lifted }),
            );
            (MomentKind::Appeal, "appeal".to_owned())
        }
        Moment::Event(event) => {
            entry.details = Some(event.details);
            let own = event.kind.is_own();
            let kind = if own {
                MomentKind::Security
            } else {
                MomentKind::Event
            };
            (kind, event.kind.to_string())
        }
        Moment::SignIn(ticket) => {
            entry.text = ticket.address;
            (MomentKind::SignIn, "ticket".to_owned())
        }
    };
    entry.kind = kind.to_string();
    entry.what = what;
    Ok(entry)
}

impl Backend {
    /// `account.timeline`.
    pub(super) async fn timeline(&self, params: TimelineParams) -> Result<Value, AdminError> {
        let kinds = if params.kinds.is_empty() {
            MomentKind::OPEN.to_vec()
        } else {
            params.kinds.into_iter().map(moment_kind).collect()
        };
        self.moments(params.account, kinds, params.before, params.limit)
            .await
    }

    /// `account.sign_ins`.
    pub(super) async fn sign_ins(&self, params: SignInsParams) -> Result<Value, AdminError> {
        let kinds = MomentKind::SIGN_INS.to_vec();
        self.moments(params.account, kinds, params.before, params.limit)
            .await
    }

    async fn moments(
        &self,
        account: AccountRef,
        mut kinds: Vec<MomentKind>,
        before: Option<Timestamp>,
        limit: Option<u32>,
    ) -> Result<Value, AdminError> {
        kinds.sort_unstable_by_key(|kind| kind.as_str());
        kinds.dedup();
        let id = self.account_id(account).await?;
        let limit = limit.unwrap_or(TIMELINE_DEFAULT) as usize;
        let before = before.map_or_else(
            || OffsetDateTime::now_utc() + time::Duration::MINUTE,
            OffsetDateTime::from,
        );
        let timeline = self
            .store(move |store| {
                let account = label_of(store, id)?;
                let (moments, next) = store.timeline(id, &kinds, before, limit)?;
                let entries = moments
                    .into_iter()
                    .map(|moment| entry(store, id, moment))
                    .collect::<Result<_, JobError>>()?;
                Ok(Timeline {
                    account,
                    entries,
                    next: next.map(timestamp),
                })
            })
            .await?;
        to_result(&timeline)
    }
}
