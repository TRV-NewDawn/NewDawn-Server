//! Appeals against bans: `appeals.list` and `appeals.answer`.

use serde::{Deserialize, Serialize};

use crate::Timestamp;
use crate::results::{AccountLabel, SanctionInfo};

/// The longest reply, in characters.
pub const APPEAL_REPLY_MAX: usize = 1000;

/// Parameters of `appeals.list`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AppealsListParams {
    /// Whether answered ones come too.
    pub all: bool,
}

/// Parameters of `appeals.answer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppealAnswerParams {
    /// The appeal's id (`appeals.list`).
    pub id: u64,
    /// The reply, which its player reads, at most [`APPEAL_REPLY_MAX`] characters on any number of lines.
    pub text: String,
    /// Whether the ban ends now.
    #[serde(default)]
    pub lift: bool,
}

/// An appeal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppealInfo {
    /// Its id.
    pub id: u64,
    /// Whose.
    pub account: AccountLabel,
    /// The ban it is about.
    pub ban: SanctionInfo,
    /// What the player wrote.
    pub text: String,
    /// When.
    pub created_at: Timestamp,
    /// The reply; absent while it waits for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<AppealReply>,
}

/// The reply to an appeal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppealReply {
    /// What the player reads.
    pub text: String,
    /// When.
    pub at: Timestamp,
    /// Who replied, which the player is not told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// Whether it lifted the ban.
    pub lifted: bool,
}

/// Result of `appeals.answer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppealAnswered {
    /// The appeal with its reply.
    pub appeal: AppealInfo,
    /// Whether the reply is also on its way by mail: mails are on and the player has an address.
    pub mailed: bool,
}
