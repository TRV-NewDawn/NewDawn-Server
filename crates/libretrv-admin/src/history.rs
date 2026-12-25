//! The server's numbers over time: `server.history`.

use serde::{Deserialize, Serialize};

use crate::Timestamp;

/// The most days `server.history` goes back.
pub const HISTORY_DAYS_MAX: u16 = 365;

/// Parameters of `server.history`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryParams {
    /// How many days back, today among them, 1 to [`HISTORY_DAYS_MAX`].
    pub days: u16,
}

/// Result of `server.history`. No load test counts in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerHistory {
    /// The seconds from one of `load` to the next.
    pub step_s: u32,
    /// The server in steps, the first first; one in which it did not run is left out.
    pub load: Vec<LoadPoint>,
    /// Each UTC day, the first first.
    pub days: Vec<DayPoint>,
    /// What came to and went from the players, a row for each day and currency that had any: without what moved
    /// between players, and without accounts put back, emptied or erased.
    pub money: Vec<MoneyPoint>,
}

/// The server over a step, in [`ServerHistory`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LoadPoint {
    /// When it starts.
    pub at: Timestamp,
    /// Players in the game on average.
    pub players: f64,
    /// Most of them at once.
    pub players_max: u32,
    /// How busy the busiest thread was on average, in percent.
    pub busy: f64,
    /// Its busiest minute, in percent.
    pub busy_max: f64,
}

/// A day, in [`ServerHistory`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayPoint {
    /// `YYYY-MM-DD`.
    pub day: String,
    /// The logins made that day that still exist.
    pub sign_ups: u64,
    /// Players who came into the game; absent before they were counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub players: Option<u64>,
    /// Those of them who joined on an earlier day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returning: Option<u64>,
}

/// A day's money, in [`ServerHistory`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoneyPoint {
    /// `YYYY-MM-DD`.
    pub day: String,
    /// `credits`, `cubits` or `flux`. Flux counts what came into and left the bags: put into a chest, it left.
    pub currency: String,
    /// How much came.
    pub came: u64,
    /// How much went.
    pub went: u64,
}
