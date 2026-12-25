//! What admins plan for later, and what came of each run. Times are Unix milliseconds; trvd works out from the clock
//! of a time zone when a task runs next.

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::Store;
use crate::audit::{self, Actor};
use crate::error::{Result, StoreError};

/// Most tasks kept.
pub const TASKS_MAX: i64 = 100;
/// Most lines of the log kept.
pub const RUNS_KEPT: i64 = 500;

text_enum! {
    /// How often a task runs.
    pub enum Repeat("repeat") {
        Once => "once",
        Daily => "daily",
        Weekly => "weekly",
    }
}

text_enum! {
    /// What came of a run.
    pub enum RunOutcome("run outcome") {
        /// Nobody told, as trvd stopped before.
        Unknown => "unknown",
        Ran => "ran",
        /// It waits for a second admin.
        Waiting => "waiting",
        Failed => "failed",
        /// Its time passed while nothing could run it.
        Skipped => "skipped",
    }
}

/// What an admin planned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewTask {
    pub name: String,
    pub method: String,
    /// JSON.
    pub params: String,
    /// The first run, by the clock of `zone`.
    pub at: String,
    pub zone: String,
    pub repeat: Repeat,
}

/// A task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub id: i64,
    pub task: NewTask,
    pub paused: bool,
    /// `None` while it is paused and once it is over.
    pub next_at: Option<i64>,
    /// The admin whose rights it runs with; `None` for a user of the host.
    pub author: Option<i64>,
    pub author_uid: u32,
    /// What that admin is called.
    pub author_name: Option<String>,
}

/// A line of the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskRun {
    pub task: i64,
    pub name: String,
    pub method: String,
    pub due_at: i64,
    pub outcome: RunOutcome,
    pub why: String,
}

/// The tasks; obtained from [`Store::schedule`].
pub struct Schedule<'s> {
    pub(crate) store: &'s mut Store,
}

const TASKS: &str = "SELECT t.id, t.name, t.method, t.params, t.at, t.zone, t.repeat, t.paused, t.next_at,
     t.author_id, t.author_uid, a.name FROM scheduled_tasks t LEFT JOIN admins a ON a.id = t.author_id";

fn task_from_row(row: &Row<'_>) -> rusqlite::Result<Task> {
    Ok(Task {
        id: row.get(0)?,
        task: NewTask {
            name: row.get(1)?,
            method: row.get(2)?,
            params: row.get(3)?,
            at: row.get(4)?,
            zone: row.get(5)?,
            repeat: row.get(6)?,
        },
        paused: row.get(7)?,
        next_at: row.get(8)?,
        author: row.get(9)?,
        author_uid: row.get(10)?,
        author_name: row.get(11)?,
    })
}

fn by_id(conn: &Connection, id: i64) -> Result<Task> {
    let sql = format!("{TASKS} WHERE t.id = ?1");
    let task = conn.query_row(&sql, [id], task_from_row).optional()?;
    task.ok_or(StoreError::TaskNotFound(id))
}

impl Schedule<'_> {
    /// Every task: the next first, then those that do not run any more.
    pub fn tasks(&self) -> Result<Vec<Task>> {
        let sql = format!("{TASKS} ORDER BY t.next_at IS NULL, t.next_at, t.id DESC");
        let mut read = self.store.conn.prepare_cached(&sql)?;
        let tasks = read.query_map([], task_from_row)?;
        Ok(tasks.collect::<rusqlite::Result<_>>()?)
    }

    /// Task `id`.
    pub fn task(&self, id: i64) -> Result<Task> {
        by_id(&self.store.conn, id)
    }

    /// The last `limit` lines of the log, the newest first.
    pub fn runs(&self, limit: u32) -> Result<Vec<TaskRun>> {
        let sql = "SELECT task_id, name, method, due_at, outcome, why FROM schedule_runs ORDER BY id DESC LIMIT ?1";
        let mut read = self.store.conn.prepare_cached(sql)?;
        let runs = read.query_map([limit], |row| {
            Ok(TaskRun {
                task: row.get(0)?,
                name: row.get(1)?,
                method: row.get(2)?,
                due_at: row.get(3)?,
                outcome: row.get(4)?,
                why: row.get(5)?,
            })
        })?;
        Ok(runs.collect::<rusqlite::Result<_>>()?)
    }

    /// Keeps `task` as `actor`'s, in place of task `id` if one is named; it goes on if it was paused.
    pub fn save(
        &mut self,
        actor: Actor,
        id: Option<i64>,
        task: &NewTask,
        next_at: i64,
    ) -> Result<()> {
        let (author, uid) = match actor {
            Actor::Person { id, uid, .. } => (Some(id), uid),
            Actor::Admin { uid, .. } => (None, uid),
            Actor::Server { .. } => return Err(StoreError::AdminRefused("only an admin plans")),
        };
        let tx = self.store.conn.transaction()?;
        if let Some(id) = id {
            by_id(&tx, id)?;
        } else {
            let sql = "SELECT count(*) FROM scheduled_tasks";
            let kept: i64 = tx.query_row(sql, [], |row| row.get(0))?;
            if kept >= TASKS_MAX {
                let full = format!("there are {TASKS_MAX} tasks already; delete an old one");
                return Err(StoreError::InvalidInput(full));
            }
        }
        tx.execute(
            "INSERT INTO scheduled_tasks (id, name, method, params, at, zone, repeat, next_at, author_id, author_uid)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT (id) DO UPDATE SET name = ?2, method = ?3, params = ?4, at = ?5, zone = ?6, repeat = ?7,
                 next_at = ?8, author_id = ?9, author_uid = ?10, paused = 0",
            params![
                id,
                task.name,
                task.method,
                task.params,
                task.at,
                task.zone,
                task.repeat,
                next_at,
                author,
                uid
            ],
        )?;
        let id = id.unwrap_or_else(|| tx.last_insert_rowid());
        let note = format!(
            "{}: {}, {} at {} {}",
            task.name, task.method, task.repeat, task.at, task.zone
        );
        audit::note(&tx, actor, "schedule.save", &format!("task:{id}"), &note)?;
        tx.commit()?;
        Ok(())
    }

    /// Lets task `id` rest, or go on at `next_at`.
    pub fn pause(&mut self, actor: Actor, id: i64, next_at: Option<i64>) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        let task = by_id(&tx, id)?;
        tx.execute(
            "UPDATE scheduled_tasks SET next_at = ?2, paused = ?2 IS NULL WHERE id = ?1",
            params![id, next_at],
        )?;
        let action = match next_at {
            Some(_) => "schedule.resume",
            None => "schedule.pause",
        };
        audit::note(&tx, actor, action, &format!("task:{id}"), &task.task.name)?;
        tx.commit()?;
        Ok(())
    }

    /// Forgets task `id`; its lines of the log stay.
    pub fn delete(&mut self, actor: Actor, id: i64) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        let task = by_id(&tx, id)?;
        tx.execute("DELETE FROM scheduled_tasks WHERE id = ?1", [id])?;
        let target = format!("task:{id}");
        audit::note(&tx, actor, "schedule.delete", &target, &task.task.name)?;
        tx.commit()?;
        Ok(())
    }

    /// The tasks due at `now`, each with the number of its line in the log. Each is moved to what `next` says and
    /// has its line before it runs, so that none runs twice. One that `missed` gives a reason for is logged as
    /// skipped and left out.
    pub fn take_due(
        &mut self,
        now: i64,
        missed: impl Fn(i64) -> Option<&'static str>,
        next: impl Fn(&NewTask) -> Option<i64>,
    ) -> Result<Vec<(Task, i64)>> {
        let tx = self.store.conn.transaction()?;
        let sql = format!("{TASKS} WHERE t.next_at <= ?1 ORDER BY t.next_at, t.id");
        let due: Vec<Task> = tx
            .prepare_cached(&sql)?
            .query_map([now], task_from_row)?
            .collect::<rusqlite::Result<_>>()?;
        if due.is_empty() {
            return Ok(Vec::new());
        }
        let mut taken = Vec::new();
        for task in due {
            let due_at = task.next_at.unwrap_or(now);
            tx.execute(
                "UPDATE scheduled_tasks SET next_at = ?2 WHERE id = ?1",
                params![task.id, next(&task.task)],
            )?;
            let why = missed(due_at);
            let outcome = match why {
                Some(_) => RunOutcome::Skipped,
                None => RunOutcome::Unknown,
            };
            tx.execute(
                "INSERT INTO schedule_runs (task_id, name, method, due_at, outcome, why)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    task.id,
                    task.task.name,
                    task.task.method,
                    due_at,
                    outcome,
                    why.unwrap_or_default()
                ],
            )?;
            if why.is_none() {
                taken.push((task, tx.last_insert_rowid()));
            }
        }
        tx.execute(
            "DELETE FROM schedule_runs WHERE id <= (SELECT max(id) FROM schedule_runs) - ?1",
            [RUNS_KEPT],
        )?;
        tx.commit()?;
        Ok(taken)
    }

    /// Writes what came of the run with line `run`.
    pub fn tell(&mut self, run: i64, outcome: RunOutcome, why: &str) -> Result<()> {
        self.store.conn.execute(
            "UPDATE schedule_runs SET outcome = ?2, why = ?3 WHERE id = ?1",
            params![run, outcome, why],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(name: &str) -> NewTask {
        NewTask {
            name: name.to_owned(),
            method: "server.say".to_owned(),
            params: r#"{"text":"zq"}"#.to_owned(),
            at: "2027-01-15T18:00".to_owned(),
            zone: "Europe/Lisbon".to_owned(),
            repeat: Repeat::Daily,
        }
    }

    #[test]
    fn a_due_task_is_taken_once_and_a_missed_one_is_skipped() {
        let mut store = Store::open_in_memory().unwrap();
        let actor = Actor::Admin { uid: 7, pid: 1 };
        let mut schedule = store.schedule();
        schedule.save(actor, None, &task("Zq one"), 1000).unwrap();
        schedule.save(actor, None, &task("Zq two"), 2000).unwrap();
        assert!(schedule.save(Actor::server(), None, &task("x"), 1).is_err());

        let missed = |due| (due < 1500).then_some("zq down");
        assert!(
            schedule
                .take_due(999, missed, |_| Some(9000))
                .unwrap()
                .is_empty()
        );
        let taken = schedule.take_due(2500, missed, |_| Some(9000)).unwrap();
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].0.task.name, "Zq two");
        assert!(
            schedule
                .take_due(2500, missed, |_| Some(9000))
                .unwrap()
                .is_empty()
        );
        schedule.tell(taken[0].1, RunOutcome::Ran, "").unwrap();
        let log: Vec<_> = schedule.runs(9).unwrap();
        let log: Vec<_> = log
            .iter()
            .map(|run| (run.name.as_str(), run.outcome, run.why.as_str()))
            .collect();
        let skipped = ("Zq one", RunOutcome::Skipped, "zq down");
        assert_eq!(log, [("Zq two", RunOutcome::Ran, ""), skipped]);

        // Over: it stays in the list and is not due again.
        let last = schedule.take_due(9000, |_| None, |_| None).unwrap();
        assert_eq!(last.len(), 2);
        assert!(
            schedule
                .tasks()
                .unwrap()
                .iter()
                .all(|t| t.next_at.is_none())
        );
    }

    #[test]
    fn a_task_is_changed_paused_and_deleted() {
        let mut store = Store::open_in_memory().unwrap();
        let host = Actor::Admin { uid: 7, pid: 1 };
        let rick = store
            .admins()
            .add(host, "rick", "Rick", crate::AdminRole::Owner)
            .unwrap();
        let person = Actor::Person {
            id: rick.id,
            uid: 8,
            pid: 2,
        };
        let mut schedule = store.schedule();
        schedule.save(host, None, &task("Zq"), 1000).unwrap();
        schedule.pause(host, 1, None).unwrap();
        assert!(schedule.task(1).unwrap().paused);
        assert!(
            schedule
                .take_due(5000, |_| None, |_| None)
                .unwrap()
                .is_empty()
        );
        schedule.pause(host, 1, Some(3000)).unwrap();
        assert_eq!(schedule.task(1).unwrap().next_at, Some(3000));
        schedule.save(person, Some(1), &task("Zq 1"), 4000).unwrap();
        let changed = schedule.task(1).unwrap();
        assert_eq!(changed.author_name.as_deref(), Some("Rick"));
        assert_eq!((changed.author_uid, changed.next_at), (8, Some(4000)));
        schedule.delete(host, 1).unwrap();
        assert!(matches!(
            schedule.save(host, Some(1), &task("Zq"), 1),
            Err(StoreError::TaskNotFound(1))
        ));
        schedule.save(host, None, &task("Zq"), 1000).unwrap();
        assert_eq!(
            schedule.tasks().unwrap()[0].id,
            2,
            "a number is not used again"
        );
    }
}
