//! A player's timeline: `account.timeline`, and `account.sign_ins` for those who may see how it signs in.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::operations::TradedStack;
use crate::results::AccountLabel;
use crate::{AccountRef, Timestamp};

/// The most entries of one answer.
pub const TIMELINE_MAX: u32 = 200;
/// How many come when `limit` is absent.
pub const TIMELINE_DEFAULT: u32 = 50;

/// What `account.timeline` can be asked for alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimelineKind {
    /// Bans, mutes, trade blocks and kicks.
    Sanction,
    /// Notes.
    Note,
    /// Spam reports of the player and by it.
    Report,
    /// What admins and trvd did to the account.
    Action,
    /// Finished trades.
    Trade,
    /// Appeals against bans, each with its reply in `details`.
    Appeal,
    /// Rare drops, won contests and signals of cheating.
    Event,
}

/// Parameters of `account.timeline`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimelineParams {
    /// The account.
    pub account: AccountRef,
    /// The kinds wanted; all of them when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<TimelineKind>,
    /// Only what was before this, [`Timeline::next`] of the page before; from now when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Timestamp>,
    /// How many, 1 to [`TIMELINE_MAX`]; [`TIMELINE_DEFAULT`] when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Parameters of `account.sign_ins`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignInsParams {
    /// The account.
    pub account: AccountRef,
    /// As [`TimelineParams::before`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Timestamp>,
    /// As [`TimelineParams::limit`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Result of `account.timeline` and `account.sign_ins`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    /// The account.
    pub account: AccountLabel,
    /// The entries, the newest first.
    pub entries: Vec<TimelineEntry>,
    /// The `before` that reads on; absent at the first entry there is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<Timestamp>,
}

/// An entry of a [`Timeline`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelineEntry {
    /// When.
    pub at: Timestamp,
    /// A [`TimelineKind`], or `sign_in` (a login ticket) or `security` (what the player changed).
    pub kind: String,
    /// What of that kind: `ban`, `mute`, `trade` or `kick`; `of` or `by` the player for a report; the audit log's
    /// action; the event's kind.
    pub what: String,
    /// A sanction's reason, a note, a report's outcome, an audit note, or the address of a sign-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Who did it, as the notes name their author; absent for trvd itself and where it is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// The other player of a trade or a report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other: Option<AccountLabel>,
    /// When a sanction ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<Timestamp>,
    /// What the player gave in a trade.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gave: Vec<TradedStack>,
    /// What it got.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub got: Vec<TradedStack>,
    /// The fields of an event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}
