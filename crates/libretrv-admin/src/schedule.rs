//! What an admin plans for later: `schedule.list`, `schedule.save`, `schedule.pause` and `schedule.delete`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::PrimitiveDateTime;
use time::macros::format_description;

use crate::Timestamp;
use crate::request::{Request, ShutdownParams};
use crate::types::{InvalidValue, check_free_text};
use crate::wire::AdminError;

/// The methods a planned task may run.
pub const PLANNABLE: [&str; 8] = [
    "server.say",
    "challenge.start",
    "challenge.stop",
    "pvp.open",
    "world.pvp",
    "claims.grant_all",
    "auth.signup",
    "server.shutdown",
];

/// The shortest warning before a planned restart, in seconds.
pub const RESTART_WARNING_MIN: u32 = 60;

/// How often a task runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Repeat {
    /// At its time alone.
    #[default]
    Once,
    /// Every day at that time.
    Daily,
    /// Every week on that weekday and time.
    Weekly,
}

/// Parameters of `schedule.save`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleSaveParams {
    /// The task to change; a new one without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    /// What it is called.
    pub name: String,
    /// When it runs first, by the clock of `zone`: `2027-01-15T18:00`.
    pub at: String,
    /// The time zone by its name, such as `Europe/Lisbon`.
    pub zone: String,
    /// How often.
    #[serde(default)]
    pub repeat: Repeat,
    /// What runs, one of [`PLANNABLE`].
    pub method: String,
    /// With which parameters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl ScheduleSaveParams {
    /// The request it runs, checked.
    pub fn request(&self) -> Result<Request, AdminError> {
        planned(&self.method, self.params.clone())
    }

    /// The rules the types cannot express.
    pub(crate) fn check(&self) -> Result<(), InvalidValue> {
        check_free_text("a task's name", self.name.trim())?;
        clock_time(&self.at)?;
        let odd = |c: char| !(c.is_ascii_alphanumeric() || "/_+-".contains(c));
        if self.zone.is_empty() || self.zone.len() > 64 || self.zone.contains(odd) {
            return Err(InvalidValue::new(
                "a time zone has a name such as Europe/Lisbon",
            ));
        }
        self.request()
            .map(drop)
            .map_err(|error| InvalidValue::new(error.message))
    }
}

/// `method` with `params` as a task may run it.
pub fn planned(method: &str, params: Option<Value>) -> Result<Request, AdminError> {
    if !PLANNABLE.contains(&method) {
        let known = PLANNABLE.join(", ");
        return Err(AdminError::invalid_params(format!(
            "a task runs one of {known}"
        )));
    }
    let request = Request::from_method_params(method, params)?;
    request.validate()?;
    if let Request::ServerShutdown(ShutdownParams {
        seconds,
        restart,
        cancel,
    }) = &request
        && (!restart || *cancel || seconds.is_some_and(|seconds| seconds < RESTART_WARNING_MIN))
    {
        return Err(AdminError::invalid_params(format!(
            "a task restarts the server, with a warning of at least {RESTART_WARNING_MIN} seconds"
        )));
    }
    Ok(request)
}

/// The date and time `text` names, `2027-01-15T18:00`.
pub fn clock_time(text: &str) -> Result<PrimitiveDateTime, InvalidValue> {
    let minutes = format_description!("[year]-[month]-[day]T[hour]:[minute]");
    let seconds = format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]");
    PrimitiveDateTime::parse(text, minutes)
        .or_else(|_| PrimitiveDateTime::parse(text, seconds))
        .ok()
        .filter(|at| (2000..=2200).contains(&at.year()))
        .ok_or_else(|| InvalidValue::new("a time is written as 2027-01-15T18:00"))
}

/// Parameters of `schedule.pause`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchedulePauseParams {
    /// The task.
    pub id: u64,
    /// Whether it rests from now; else it goes on with its next time.
    pub paused: bool,
}

/// Parameters of `schedule.delete`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleDeleteParams {
    /// The task.
    pub id: u64,
}

/// A planned task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskInfo {
    /// Its id.
    pub id: u64,
    /// What it is called.
    pub name: String,
    /// What it runs.
    pub method: String,
    /// With which parameters.
    pub params: Value,
    /// When it runs first, by the clock of `zone`.
    pub at: String,
    /// The time zone.
    pub zone: String,
    /// How often.
    pub repeat: Repeat,
    /// Whether it rests.
    pub paused: bool,
    /// When it runs next; none while it rests or once it is over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<Timestamp>,
    /// `next` by the clock of `zone`, with what that clock is then off UTC: `2027-01-15 18:00 +00:00`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_there: Option<String>,
    /// Whose rights it runs with: who saved it last.
    pub author: String,
}

/// What came of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    /// It ran.
    Ran,
    /// It waits for a second admin.
    Waiting,
    /// It was refused or failed.
    Failed,
    /// Its time passed while nothing could run it.
    Skipped,
    /// The server stopped before it told what came of it.
    Unknown,
}

/// A line of the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunInfo {
    /// The task's id; it may be deleted.
    pub task: u64,
    /// What the task was called.
    pub name: String,
    /// What it ran.
    pub method: String,
    /// When it was due.
    pub due: Timestamp,
    /// What came of it.
    pub outcome: RunOutcome,
    /// Why, when it did not run.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

/// Result of the `schedule` methods.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Schedule {
    /// The server's time.
    pub now: Timestamp,
    /// The tasks, the next first.
    pub tasks: Vec<TaskInfo>,
    /// The last runs, the newest first.
    pub log: Vec<RunInfo>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn save(method: &str, params: Value) -> ScheduleSaveParams {
        ScheduleSaveParams {
            id: None,
            name: "Zq".to_owned(),
            at: "2027-01-15T18:00".to_owned(),
            zone: "Europe/Lisbon".to_owned(),
            repeat: Repeat::Once,
            method: method.to_owned(),
            params: Some(params),
        }
    }

    #[test]
    fn only_some_methods_are_planned() {
        save("server.say", json!({"text": "hi"})).check().unwrap();
        for method in ["account.delete", "admins.add", "schedule.delete", "nope"] {
            let refused = save(method, json!({"id": 1})).check().unwrap_err();
            assert!(refused.to_string().contains("a task runs one of"));
        }
        assert!(save("server.say", json!({"text": ""})).check().is_err());
        assert!(save("server.say", json!({"line": "hi"})).check().is_err());
        for method in PLANNABLE {
            assert!(crate::request::METHODS.contains(&method), "{method}");
        }
    }

    #[test]
    fn a_planned_restart_warns_and_comes_back() {
        let of = |params| save("server.shutdown", params).check();
        of(json!({"restart": true})).unwrap();
        of(json!({"restart": true, "seconds": 60})).unwrap();
        assert!(of(json!({"restart": true, "seconds": 59})).is_err());
        assert!(of(json!({"seconds": 300})).is_err());
        assert!(of(json!({"restart": true, "cancel": true})).is_err());
    }

    #[test]
    fn times_and_zones_are_checked() {
        for at in ["2027-01-15", "2027-02-30T10:00", "0001-01-01T00:00", "soon"] {
            assert!(clock_time(at).is_err(), "{at}");
        }
        for zone in ["", "../etc/passwd", "Europe/Lis bon"] {
            let mut params = save("server.say", json!({"text": "hi"}));
            params.zone = zone.to_owned();
            assert!(params.check().is_err(), "{zone}");
        }
    }
}
