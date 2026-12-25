//! The bug reports that players send from the launcher (migration 0062). They name no account.

use rusqlite::{OptionalExtension, Row, params};
use time::{Duration, OffsetDateTime};

use crate::Store;
use crate::audit::{self, Actor};
use crate::error::{Result, StoreError};
use crate::moderation::check_text;
use crate::ts::{self, Ts};

/// How long a report is kept.
pub const BUGS_KEPT_FOR: Duration = Duration::days(180);
/// The most reports kept at once; no more are taken then.
pub const BUGS_MAX: u32 = 500;
/// The longest answer to a report, in characters.
pub const BUG_ANSWER_MAX: usize = 300;

/// How a report stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BugState {
    Open,
    Fixed,
    /// Nothing will be done about it.
    Closed,
}

impl BugState {
    /// Its name, as kept.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Fixed => "fixed",
            Self::Closed => "closed",
        }
    }
}

/// One report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BugRow {
    pub id: i64,
    pub created_at: OffsetDateTime,
    /// What the player wrote.
    pub said: String,
    /// What the launcher put to it: its version and log.
    pub details: String,
    pub state: BugState,
    /// What the player reads about it.
    pub answer: Option<String>,
    /// When its state or answer was set last.
    pub changed_at: Option<OffsetDateTime>,
}

const COLUMNS: &str = "id, created_at, said, details, state, answer, changed_at";

/// The bug reports; obtained from [`Store::bug_reports`].
pub struct BugReports<'s> {
    pub(crate) store: &'s mut Store,
}

fn from_row(row: &Row<'_>) -> rusqlite::Result<BugRow> {
    let state: String = row.get(4)?;
    Ok(BugRow {
        id: row.get(0)?,
        created_at: row.get::<_, Ts>(1)?.0,
        said: row.get(2)?,
        details: row.get(3)?,
        state: match state.as_str() {
            "open" => BugState::Open,
            "fixed" => BugState::Fixed,
            "closed" => BugState::Closed,
            other => {
                let why = format!("unknown value {other:?}").into();
                let kind = rusqlite::types::Type::Text;
                return Err(rusqlite::Error::FromSqlConversionFailure(4, kind, why));
            }
        },
        answer: row.get(5)?,
        changed_at: row.get::<_, Option<Ts>>(6)?.map(|ts| ts.0),
    })
}

impl BugReports<'_> {
    /// Keeps a report whose key has the digest `key`; its id, or none while [`BUGS_MAX`] are kept.
    pub fn file(
        &mut self,
        key: &[u8; 32],
        said: &str,
        details: &str,
        now: OffsetDateTime,
    ) -> Result<Option<i64>> {
        let made = self.store.conn.execute(
            "INSERT INTO bug_reports (key_hash, created_at, said, details)
             SELECT ?1, ?2, ?3, ?4 WHERE (SELECT count(*) FROM bug_reports) < ?5",
            params![key, Ts(now), said, details, BUGS_MAX],
        )?;
        Ok((made > 0).then(|| self.store.conn.last_insert_rowid()))
    }

    /// The report whose key has the digest `key`.
    pub fn by_key(&self, key: &[u8; 32]) -> Result<Option<BugRow>> {
        let mut read = self.store.conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM bug_reports WHERE key_hash = ?1"
        ))?;
        Ok(read.query_row([key], from_row).optional()?)
    }

    /// The reports that are open, or all of them, the newest first.
    pub fn list(&self, all: bool) -> Result<Vec<BugRow>> {
        let mut read = self.store.conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM bug_reports WHERE ?1 OR state = 'open' ORDER BY id DESC"
        ))?;
        let rows = read.query_map([all], from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The report `id`.
    pub fn get(&self, id: i64) -> Result<BugRow> {
        let mut read = self
            .store
            .conn
            .prepare_cached(&format!("SELECT {COLUMNS} FROM bug_reports WHERE id = ?1"))?;
        let row = read.query_row([id], from_row).optional()?;
        row.ok_or(StoreError::BugNotFound(id))
    }

    /// Sets how report `id` stands and what its player reads about it, audited as `bugs.set`.
    pub fn set(
        &mut self,
        actor: Actor,
        id: i64,
        state: BugState,
        answer: Option<&str>,
    ) -> Result<BugRow> {
        if let Some(answer) = answer {
            check_text("an answer", answer, BUG_ANSWER_MAX)?;
        }
        let tx = self.store.conn.transaction()?;
        let changed = tx.execute(
            "UPDATE bug_reports SET state = ?2, answer = ?3, changed_at = ?4 WHERE id = ?1",
            params![id, state.as_str(), answer, Ts(ts::now())],
        )?;
        if changed == 0 {
            return Err(StoreError::BugNotFound(id));
        }
        let note = format!("report {id} is {}", state.as_str());
        audit::note(&tx, actor, "bugs.set", "server", &note)?;
        tx.commit()?;
        self.get(id)
    }

    /// Deletes report `id`, audited as `bugs.delete`.
    pub fn delete(&mut self, actor: Actor, id: i64) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        if tx.execute("DELETE FROM bug_reports WHERE id = ?1", [id])? == 0 {
            return Err(StoreError::BugNotFound(id));
        }
        audit::note(&tx, actor, "bugs.delete", "server", &format!("report {id}"))?;
        tx.commit()?;
        Ok(())
    }

    /// Deletes the reports older than [`BUGS_KEPT_FOR`] at `now`; how many went.
    pub fn forget(&mut self, now: OffsetDateTime) -> Result<usize> {
        let before = Ts(now.saturating_sub(BUGS_KEPT_FOR));
        let gone =
            (self.store.conn).execute("DELETE FROM bug_reports WHERE created_at < ?1", [before])?;
        Ok(gone)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADMIN: Actor = Actor::Admin { uid: 1, pid: 1 };

    #[test]
    fn a_report_is_answered_and_goes_with_age() {
        let mut store = Store::open_in_memory().unwrap();
        let now = ts::now();
        let mut bugs = store.bug_reports();
        let old = now - BUGS_KEPT_FOR - Duration::days(1);
        bugs.file(&[1; 32], "old", "", old).unwrap().unwrap();
        let id = bugs.file(&[2; 32], "it\nbreaks", "log", now).unwrap();
        let id = id.unwrap();
        assert_eq!(bugs.list(false).unwrap().len(), 2);
        assert_eq!(bugs.forget(now).unwrap(), 1);
        assert_eq!(bugs.by_key(&[1; 32]).unwrap(), None);
        let row = bugs.by_key(&[2; 32]).unwrap().unwrap();
        assert_eq!((row.id, row.state), (id, BugState::Open));
        assert_eq!((row.said.as_str(), row.answer), ("it\nbreaks", None));

        let set = bugs.set(ADMIN, id, BugState::Fixed, Some("In the next one."));
        assert_eq!(set.unwrap().answer.as_deref(), Some("In the next one."));
        assert!(bugs.list(false).unwrap().is_empty());
        assert_eq!(bugs.list(true).unwrap()[0].state, BugState::Fixed);
        assert!(bugs.set(ADMIN, id, BugState::Open, Some(" ")).is_err());
        assert!(bugs.set(ADMIN, 99, BugState::Open, None).is_err());
        bugs.delete(ADMIN, id).unwrap();
        assert!(matches!(bugs.get(id), Err(StoreError::BugNotFound(_))));
        assert!(bugs.delete(ADMIN, id).is_err());
    }

    #[test]
    fn no_more_are_taken_than_have_room() {
        let mut store = Store::open_in_memory().unwrap();
        let now = ts::now();
        for number in 0..=BUGS_MAX {
            let mut key = [0; 32];
            key[..4].copy_from_slice(&number.to_le_bytes());
            let kept = store.bug_reports().file(&key, "x", "", now).unwrap();
            assert_eq!(kept.is_some(), number < BUGS_MAX);
        }
    }
}
