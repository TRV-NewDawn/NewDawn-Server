//! The admin methods of what is planned for later (`crate::schedule`).

use libretrv_admin::schedule::{
    Repeat, RunInfo, RunOutcome, Schedule, ScheduleDeleteParams, SchedulePauseParams,
    ScheduleSaveParams, TaskInfo,
};
use libretrv_admin::{AdminError, Request, Timestamp, WorldId, WorldRef, to_result};
use libretrv_store::schedule::{self, NewTask, Task, TaskRun};
use libretrv_store::{Actor, Store, StoreError};
use serde_json::Value;

use super::admins::{role_of, row_id};
use super::{Backend, JobError, resolve_world};
use crate::schedule::{next_run, now_ms, there, zone};

/// How many lines of the log are told.
const LOG: u32 = 100;

fn at(ms: i64) -> Timestamp {
    Timestamp::from_unix_seconds(ms.div_euclid(1000)).unwrap_or_else(Timestamp::now)
}

fn task_info(task: Task) -> TaskInfo {
    let next_there = (task.next_at).and_then(|next| there(next, &zone(&task.task.zone)?.0));
    TaskInfo {
        id: task.id.unsigned_abs(),
        name: task.task.name,
        method: task.task.method,
        params: serde_json::from_str(&task.task.params).unwrap_or(Value::Null),
        at: task.task.at,
        zone: task.task.zone,
        repeat: match task.task.repeat {
            schedule::Repeat::Once => Repeat::Once,
            schedule::Repeat::Daily => Repeat::Daily,
            schedule::Repeat::Weekly => Repeat::Weekly,
        },
        paused: task.paused,
        next: task.next_at.map(at),
        next_there,
        author: task
            .author_name
            .unwrap_or_else(|| format!("uid {}", task.author_uid)),
    }
}

fn run_info(run: TaskRun) -> RunInfo {
    RunInfo {
        task: run.task.unsigned_abs(),
        name: run.name,
        method: run.method,
        due: at(run.due_at),
        outcome: match run.outcome {
            schedule::RunOutcome::Unknown => RunOutcome::Unknown,
            schedule::RunOutcome::Ran => RunOutcome::Ran,
            schedule::RunOutcome::Waiting => RunOutcome::Waiting,
            schedule::RunOutcome::Failed => RunOutcome::Failed,
            schedule::RunOutcome::Skipped => RunOutcome::Skipped,
        },
        why: run.why,
    }
}

/// Refuses `actor` what runs a method it may not use itself.
fn allowed(store: &mut Store, actor: Actor, method: &str) -> Result<(), JobError> {
    if role_of(store, actor)?.is_none_or(|role| role.allows(method)) {
        return Ok(());
    }
    let why = "your role may not do what this task does";
    Err(StoreError::AdminRefused(why).into())
}

/// `request` with the id of the world it names, as a name can move to another world.
fn with_world_id(store: &mut Store, mut request: Request) -> Result<Request, JobError> {
    let world = match &mut request {
        Request::ServerSay(params) => params.world.as_mut(),
        Request::WorldPvp(params) => Some(&mut params.world),
        _ => None,
    };
    if let Some(world) = world {
        let id = resolve_world(store, world)?.id;
        *world = WorldRef::Id(WorldId(id.0.unsigned_abs()));
    }
    Ok(request)
}

impl Backend {
    /// Whether `actor` may use `method` now; an admin who was removed may nothing.
    pub(crate) async fn may(&self, actor: Actor, method: &str) -> Result<bool, AdminError> {
        let role = self
            .store(move |store| match role_of(store, actor) {
                Err(JobError::Store(StoreError::AdminNotFound(_))) => Ok(None),
                role => Ok(Some(role?)),
            })
            .await?;
        Ok(role.is_some_and(|role| role.is_none_or(|role| role.allows(method))))
    }

    /// `schedule.list`.
    pub(super) async fn schedule(&self) -> Result<Value, AdminError> {
        let (tasks, runs) = self
            .store(|store| {
                let schedule = store.schedule();
                Ok((schedule.tasks()?, schedule.runs(LOG)?))
            })
            .await?;
        to_result(&Schedule {
            now: Timestamp::now(),
            tasks: tasks.into_iter().map(task_info).collect(),
            log: runs.into_iter().map(run_info).collect(),
        })
    }

    /// `schedule.save`.
    pub(super) async fn save_task(
        &self,
        actor: Actor,
        params: ScheduleSaveParams,
    ) -> Result<Value, AdminError> {
        let request = params.request()?;
        let (clock, zone) = zone(&params.zone).ok_or_else(|| {
            AdminError::invalid_params("there is no time zone of that name, such as Europe/Lisbon")
        })?;
        let repeat = match params.repeat {
            Repeat::Once => schedule::Repeat::Once,
            Repeat::Daily => schedule::Repeat::Daily,
            Repeat::Weekly => schedule::Repeat::Weekly,
        };
        let next = next_run(&params.at, &clock, repeat, now_ms())
            .ok_or_else(|| AdminError::invalid_params("that time is over"))?;
        self.store(move |store| {
            let id = params.id.map(row_id);
            if let Some(id) = id {
                let before = store.schedule().task(id)?;
                allowed(store, actor, &before.task.method)?;
            }
            allowed(store, actor, &params.method)?;
            let request = with_world_id(store, request)?;
            let kept = to_result(&request).map_err(|error| JobError::Refused(error.message))?;
            let task = NewTask {
                name: params.name.trim().to_owned(),
                method: params.method,
                params: kept
                    .get("params")
                    .map_or_else(|| "null".to_owned(), Value::to_string),
                at: params.at,
                zone,
                repeat,
            };
            Ok(store.schedule().save(actor, id, &task, next)?)
        })
        .await?;
        self.schedule().await
    }

    /// `schedule.pause`.
    pub(super) async fn pause_task(
        &self,
        actor: Actor,
        params: SchedulePauseParams,
    ) -> Result<Value, AdminError> {
        self.store(move |store| {
            let id = row_id(params.id);
            let task = store.schedule().task(id)?.task;
            allowed(store, actor, &task.method)?;
            let next = if params.paused {
                None
            } else {
                let next = zone(&task.zone)
                    .and_then(|(clock, _)| next_run(&task.at, &clock, task.repeat, now_ms()));
                Some(next.ok_or_else(|| {
                    JobError::Refused("its time is over; give it another".to_owned())
                })?)
            };
            Ok(store.schedule().pause(actor, id, next)?)
        })
        .await?;
        self.schedule().await
    }

    /// `schedule.delete`.
    pub(super) async fn delete_task(
        &self,
        actor: Actor,
        params: ScheduleDeleteParams,
    ) -> Result<Value, AdminError> {
        self.store(move |store| {
            let id = row_id(params.id);
            let task = store.schedule().task(id)?.task;
            allowed(store, actor, &task.method)?;
            Ok(store.schedule().delete(actor, id)?)
        })
        .await?;
        self.schedule().await
    }
}
