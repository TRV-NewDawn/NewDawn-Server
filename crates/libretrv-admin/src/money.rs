//! Where money comes from and goes: `economy.watch`.

use serde::{Deserialize, Serialize};

use crate::results::AccountLabel;

/// The most days `economy.watch` looks at.
pub const MONEY_DAYS_MAX: u16 = 90;

/// Parameters of `economy.watch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoneyWatchParams {
    /// How many UTC days back, today among them, 1 to [`MONEY_DAYS_MAX`].
    pub days: u16,
}

/// Result of `economy.watch`. No load test counts in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoneyWatch {
    /// What each source moved.
    pub flows: Vec<MoneyFlowRow>,
    /// The days on which a source moved far more than usual, the last first.
    pub jumps: Vec<MoneyJumpRow>,
    /// What makes one.
    pub rule: JumpRule,
}

/// A day is a jump of a source when it moved at least `least` and `times` the median of up to `days` days before, of
/// which `days_min` are known. Moves between players and accounts put back, emptied or erased are none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JumpRule {
    /// How many times the median.
    pub times: u32,
    /// The days before it.
    pub days: u16,
    /// How many of them must be known.
    pub days_min: u16,
    /// The least amount of each currency.
    pub least: Vec<(String, u64)>,
}

/// Whose doing a source is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoneySource {
    /// Players earned or spent it.
    Play,
    /// It went from one player to another.
    Between,
    /// An admin gave or took it.
    Admin,
    /// An account was put back, emptied or erased.
    Account,
}

/// A source, in [`MoneyWatch`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoneyFlowRow {
    /// `credits`, `cubits` or `flux`.
    pub currency: String,
    /// The wallet ledger's reason, for flux the item ledger's source.
    pub reason: String,
    /// Whose doing it is.
    pub source: MoneySource,
    /// How much came to the players.
    pub came: u64,
    /// How much went from them.
    pub went: u64,
    /// How much came in as many days before.
    pub came_before: u64,
    /// How much went in as many days before.
    pub went_before: u64,
}

/// A jump, in [`MoneyWatch`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoneyJumpRow {
    /// The UTC day, `YYYY-MM-DD`.
    pub day: String,
    /// `credits`, `cubits` or `flux`.
    pub currency: String,
    /// The source, as in [`MoneyFlowRow`].
    pub reason: String,
    /// Whether it came to the players, else it went from them.
    pub came: bool,
    /// How much.
    pub amount: u64,
    /// The median of the days before.
    pub usual: u64,
    /// Who moved the most of it, the most first; empty once their moves are no longer kept.
    pub movers: Vec<MoneyMover>,
}

/// An account behind a jump.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoneyMover {
    /// Whose.
    pub account: AccountLabel,
    /// How much it moved.
    pub amount: u64,
}
