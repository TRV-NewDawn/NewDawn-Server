//! The admin methods of the bug reports that players send from the launcher.

use libretrv_admin::results::BugReport;
use libretrv_admin::{
    AdminError, BugParams, BugSetParams, BugStateName, BugsListParams, to_result,
};
use libretrv_store::{Actor, BugRow, BugState};
use serde_json::Value;

use super::{Backend, timestamp};

/// The characters of a report that the list shows.
const SHOWN: usize = 200;

fn id_of(id: u64) -> i64 {
    i64::try_from(id).unwrap_or(i64::MAX)
}

/// `row` whole.
fn whole(row: BugRow) -> BugReport {
    BugReport {
        id: u64::try_from(row.id).unwrap_or(0),
        state: match row.state {
            BugState::Open => BugStateName::Open,
            BugState::Fixed => BugStateName::Fixed,
            BugState::Closed => BugStateName::Closed,
        },
        created_at: timestamp(row.created_at),
        changed_at: row.changed_at.map(timestamp),
        said: row.said,
        answer: row.answer,
        details: Some(row.details),
    }
}

/// `row` as the list has it.
fn short(row: BugRow) -> BugReport {
    let mut report = whole(row);
    report.details = None;
    if let Some((end, _)) = report.said.char_indices().nth(SHOWN) {
        report.said.truncate(end);
        report.said.push_str("...");
    }
    report
}

impl Backend {
    /// `bugs.list`, the newest first.
    pub(super) async fn bugs(&self, params: BugsListParams) -> Result<Value, AdminError> {
        let rows = self
            .store(move |store| Ok(store.bug_reports().list(params.all)?))
            .await?;
        to_result(&rows.into_iter().map(short).collect::<Vec<_>>())
    }

    /// `bugs.show`.
    pub(super) async fn bug(&self, params: BugParams) -> Result<Value, AdminError> {
        let row = self
            .store(move |store| Ok(store.bug_reports().get(id_of(params.id))?))
            .await?;
        to_result(&whole(row))
    }

    /// `bugs.set`.
    pub(super) async fn set_bug(
        &self,
        actor: Actor,
        params: BugSetParams,
    ) -> Result<Value, AdminError> {
        let state = match params.state {
            BugStateName::Open => BugState::Open,
            BugStateName::Fixed => BugState::Fixed,
            BugStateName::Closed => BugState::Closed,
        };
        let row = self
            .store(move |store| {
                let (id, answer) = (id_of(params.id), params.answer.as_deref());
                Ok(store.bug_reports().set(actor, id, state, answer)?)
            })
            .await?;
        to_result(&whole(row))
    }

    /// `bugs.delete`; returns the reports still open.
    pub(super) async fn delete_bug(
        &self,
        actor: Actor,
        params: BugParams,
    ) -> Result<Value, AdminError> {
        self.store(move |store| Ok(store.bug_reports().delete(actor, id_of(params.id))?))
            .await?;
        self.bugs(BugsListParams::default()).await
    }
}
