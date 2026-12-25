//! What admins planned for later (`libretrv_store::schedule`): when each task runs next, by the clock of its time zone,
//! and the job that runs them.

use std::sync::Arc;
use std::time::Duration;

use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};
use libretrv_admin::{AdminError, Feature};
use libretrv_store::Actor;
use libretrv_store::schedule::{Repeat, RunOutcome, Task};
use tokio::time::MissedTickBehavior;
use tracing::{info, warn};

use crate::admin::Backend;
use crate::server::Shared;

/// How often the job looks for what is due.
const LOOK: Duration = Duration::from_secs(1);
/// A task later than this is skipped, in milliseconds.
const LATE: i64 = 60_000;

/// The time zone called `name`, and its name as its database writes it.
pub(crate) fn zone(name: &str) -> Option<(TimeZone, String)> {
    let zone = TimeZone::get(name).ok()?;
    let name = zone.iana_name()?.to_owned();
    Some((zone, name))
}

/// The first run after `after` of a task that runs first at `at` by the clock of `zone`. A time that the clock leaves
/// out in spring runs as much later as the clock moved; one that it has twice in autumn runs the first time.
pub(crate) fn next_run(at: &str, zone: &TimeZone, repeat: Repeat, after: i64) -> Option<i64> {
    let first: DateTime = at.parse().ok()?;
    let run = |at: DateTime| {
        let at = zone.to_ambiguous_timestamp(at).compatible();
        Some(at.ok()?.as_millisecond())
    };
    let step = match repeat {
        Repeat::Once => return run(first).filter(|run| *run > after),
        Repeat::Daily => 1,
        Repeat::Weekly => 7,
    };
    let today = Timestamp::from_millisecond(after).ok()?;
    let today = today.to_zoned_datetime(zone.clone()).date();
    let gone = (today - first.date()).get_days() / step;
    let from = (gone - 1).max(0);
    (from..from + 4)
        .filter_map(|turn| run(first.checked_add((turn * step).days()).ok()?))
        .find(|run| *run > after)
}

/// `at` by the clock of `zone`, with what it is off UTC then.
pub(crate) fn there(at: i64, zone: &TimeZone) -> Option<String> {
    let at = Timestamp::from_millisecond(at).ok()?;
    let at = at.to_zoned_datetime(zone.clone());
    Some(at.strftime("%Y-%m-%d %H:%M %:z").to_string())
}

pub(crate) fn now_ms() -> i64 {
    Timestamp::now().as_millisecond()
}

/// Why a task due at `due` does not run at `now`, on a trvd that runs since `started`.
fn missed(due: i64, started: i64, now: i64) -> Option<&'static str> {
    if due < started {
        Some("the server was down at its time")
    } else if now - due > LATE {
        Some("the scheduler did not run at its time")
    } else {
        None
    }
}

/// Runs what is due while trvd runs.
pub(crate) fn serve(shared: &Arc<Shared>) {
    let task = Arc::clone(shared);
    shared.tracker.spawn(async move {
        let started = now_ms();
        let backend = Backend::new(Arc::clone(&task));
        let mut looks = tokio::time::interval(LOOK);
        looks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = task.shutdown.cancelled() => return,
                _ = looks.tick() => {}
            }
            if task.feature_on(Feature::Scheduler) {
                run_due(&backend, started).await;
            }
        }
    });
}

async fn run_due(backend: &Backend, started: i64) {
    let now = now_ms();
    let due = backend
        .store(move |store| {
            let next = |task: &libretrv_store::schedule::NewTask| {
                next_run(&task.at, &zone(&task.zone)?.0, task.repeat, now)
            };
            Ok(store
                .schedule()
                .take_due(now, |due| missed(due, started, now), next)?)
        })
        .await;
    let due = match due {
        Ok(due) => due,
        Err(error) => {
            warn!(%error, "what is planned was not read");
            return;
        }
    };
    for (task, line) in due {
        let (outcome, why) = match run(backend, &task).await {
            Ok(()) => (RunOutcome::Ran, String::new()),
            Err(error) if error.code == AdminError::WAITING => (RunOutcome::Waiting, error.message),
            Err(error) => (RunOutcome::Failed, error.message),
        };
        info!(task = task.id, method = task.task.method, %outcome, why, "a planned task was due");
        let told = backend.store(move |store| Ok(store.schedule().tell(line, outcome, &why)?));
        if let Err(error) = told.await {
            warn!(%error, "what came of a planned task was not kept");
        }
    }
}

/// Runs `task` with what its author may do now.
async fn run(backend: &Backend, task: &Task) -> Result<(), AdminError> {
    let params = serde_json::from_str(&task.task.params)
        .map_err(|error| AdminError::internal(format!("the task could not be read: {error}")))?;
    let request = libretrv_admin::schedule::planned(&task.task.method, Some(params))?;
    let pid = std::process::id();
    let uid = task.author_uid;
    let actor = match task.author {
        Some(id) => Actor::Person { id, uid, pid },
        None => Actor::Admin { uid, pid },
    };
    if !backend.may(actor, request.method()).await? {
        return Err(AdminError::forbidden(
            "who planned this may no longer do it",
        ));
    }
    backend.run_or_wait(actor, request).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(at: &str, name: &str, repeat: Repeat, after: &str) -> Option<String> {
        let zone = zone(name).unwrap().0;
        let after: Timestamp = after.parse().unwrap();
        let next = next_run(at, &zone, repeat, after.as_millisecond())?;
        Some(Timestamp::from_millisecond(next).unwrap().to_string())
    }

    #[test]
    fn a_task_keeps_its_time_on_the_clock() {
        let lisbon = |at, repeat, after| runs(at, "Europe/Lisbon", repeat, after);
        // The clock goes forward on 28 March 2027 and back on 31 October.
        let daily = |after| lisbon("2027-03-01T18:00", Repeat::Daily, after).unwrap();
        assert_eq!(daily("2027-01-01T00:00:00Z"), "2027-03-01T18:00:00Z");
        assert_eq!(daily("2027-03-27T17:59:59Z"), "2027-03-27T18:00:00Z");
        assert_eq!(daily("2027-03-27T18:00:00Z"), "2027-03-28T17:00:00Z");
        assert_eq!(daily("2027-10-31T00:00:00Z"), "2027-10-31T18:00:00Z");
        let weekly = |after| lisbon("2027-03-22T10:30", Repeat::Weekly, after).unwrap();
        assert_eq!(weekly("2027-03-22T10:30:00Z"), "2027-03-29T09:30:00Z");
        assert_eq!(weekly("2030-06-05T00:00:00Z"), "2030-06-10T09:30:00Z");
    }

    #[test]
    fn a_time_the_clock_leaves_out_or_repeats_runs_once() {
        let of = |at, after| runs(at, "Europe/Lisbon", Repeat::Daily, after).unwrap();
        // 01:30 is not there on 28 March 2027, and twice on 31 October.
        let first = of("2027-03-27T01:30", "2027-03-27T12:00:00Z");
        assert_eq!(first, "2027-03-28T01:30:00Z");
        let after = of("2027-03-27T01:30", &first);
        assert_eq!(after, "2027-03-29T00:30:00Z");
        let twice = of("2027-10-30T01:30", "2027-10-30T12:00:00Z");
        assert_eq!(twice, "2027-10-31T00:30:00Z");
        assert_eq!(of("2027-10-30T01:30", &twice), "2027-11-01T01:30:00Z");
    }

    #[test]
    fn once_is_over_after_its_time() {
        let once = |after| runs("2027-01-15T18:00", "Asia/Tokyo", Repeat::Once, after);
        let run = once("2027-01-01T00:00:00Z").unwrap();
        assert_eq!(run, "2027-01-15T09:00:00Z");
        assert_eq!(once(&run), None);
        assert!(zone("Nowhere/Zq").is_none());
        assert_eq!(zone("europe/lisbon").unwrap().1, "Europe/Lisbon");
        let shown = there(1_800_003_600_000, &zone("Europe/Lisbon").unwrap().0);
        assert_eq!(shown.as_deref(), Some("2027-01-15 09:00 +00:00"));
    }

    #[test]
    fn what_was_due_while_down_is_skipped() {
        assert!(missed(100, 200, 201).unwrap().contains("down"));
        assert_eq!(missed(200, 200, 200 + LATE), None);
        assert!(missed(200, 200, 201 + LATE).is_some());
    }
}
