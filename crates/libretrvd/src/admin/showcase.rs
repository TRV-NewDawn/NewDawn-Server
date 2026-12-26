//! The admin methods of the showcase (`crate::showcase`).

use base64ct::{Base64, Encoding as _};
use libretrv_admin::showcase::{
    BuildState, Showcase, ShowcaseBuild, ShowcaseDecideParams, ShowcaseOpenParams, ShowcasePicture,
    ShowcaseRound,
};
use libretrv_admin::{AdminError, Timestamp, to_result};
use libretrv_store::Actor;
use libretrv_store::showcase::{Build, Entry, EntryState, Round};
use serde_json::Value;

use super::Backend;
use super::admins::row_id;
use crate::schedule::now_ms;

fn at(ms: i64) -> Option<Timestamp> {
    Timestamp::from_unix_seconds(ms.div_euclid(1000))
}

fn round_info(round: &Round) -> Option<ShowcaseRound> {
    Some(ShowcaseRound {
        id: round.id.unsigned_abs(),
        title: round.title.clone(),
        minutes: round.minutes.unsigned_abs(),
        winners: round.winners.unsigned_abs(),
        opened: at(round.opened_at)?,
        closed: round.closed_at.and_then(at),
        shown: round.shown.unsigned_abs(),
        waiting: round.waiting.unsigned_abs(),
        votes: round.votes.unsigned_abs(),
    })
}

fn build_info(entry: Entry) -> Option<ShowcaseBuild> {
    let (cornerstone, club) = match entry.build {
        Build::Cornerstone(slot) => (Some(slot + 1), None),
        Build::Club(_, name) => (None, Some(name)),
    };
    Some(ShowcaseBuild {
        id: entry.id.unsigned_abs(),
        account: entry.account.0.unsigned_abs(),
        name: entry.name,
        cornerstone,
        club,
        title: entry.title,
        text: entry.text,
        state: match entry.state {
            EntryState::Waiting => BuildState::Waiting,
            EntryState::Shown => BuildState::Shown,
            EntryState::Refused => BuildState::Refused,
        },
        reason: entry.reason,
        sent: at(entry.submitted_at)?,
        votes: entry.votes.unsigned_abs(),
        place: entry.place.map(i64::unsigned_abs),
    })
}

impl Backend {
    /// `showcase.list`, and what the others return.
    pub(super) async fn showcase(&self, round: Option<i64>) -> Result<Value, AdminError> {
        let read = self
            .store(move |store| {
                let showcase = store.showcase();
                let rounds = showcase.rounds()?;
                let round = round.or(rounds.first().map(|round| round.id));
                let round = round.filter(|id| rounds.iter().any(|one| one.id == *id));
                let entries = match round {
                    Some(round) => showcase.all(round)?,
                    None => Vec::new(),
                };
                Ok((rounds, round, entries))
            })
            .await?;
        let (rounds, shown, entries) = read;
        if round.is_some() && shown.is_none() {
            return Err(AdminError::not_found("there is no such round"));
        }
        to_result(&Showcase {
            rounds: rounds.iter().filter_map(round_info).collect(),
            round: shown.map(i64::unsigned_abs),
            builds: entries.into_iter().filter_map(build_info).collect(),
        })
    }

    /// `showcase.picture`.
    pub(super) async fn showcase_picture(&self, id: u64) -> Result<Value, AdminError> {
        let row = row_id(id);
        let png = self
            .store(move |store| Ok(store.showcase().picture(row, None, true)?))
            .await?;
        let Some(png) = png else {
            return Err(AdminError::not_found("there is no such build"));
        };
        to_result(&ShowcasePicture {
            id,
            png: Base64::encode_string(&png),
        })
    }

    /// `showcase.open`.
    pub(super) async fn open_showcase(
        &self,
        actor: Actor,
        params: ShowcaseOpenParams,
    ) -> Result<Value, AdminError> {
        let rules = (row_id(params.minutes), row_id(params.winners));
        let round = self
            .store(move |store| {
                let title = params.title.trim();
                Ok(store.showcase().open(actor, title, rules, now_ms())?)
            })
            .await?;
        self.showcase(Some(round)).await
    }

    /// `showcase.close`.
    pub(super) async fn close_showcase(&self, actor: Actor, id: u64) -> Result<Value, AdminError> {
        let round = row_id(id);
        let closed = self
            .store(move |store| Ok(store.showcase().close(actor, round, now_ms())?))
            .await?;
        if !closed {
            return Err(AdminError::not_found("that round is not open"));
        }
        self.showcase(Some(round)).await
    }

    /// `showcase.decide`.
    pub(super) async fn decide_showcase(
        &self,
        actor: Actor,
        params: ShowcaseDecideParams,
    ) -> Result<Value, AdminError> {
        let id = row_id(params.id);
        let entry = self
            .store(move |store| {
                let reason = params.reason.as_deref().map(str::trim);
                Ok(store.showcase().decide(actor, id, reason)?)
            })
            .await?;
        self.showcase(Some(entry.round)).await
    }
}
