//! The apps that players ask for: `api.requests`, `api.request_answer` and `api.app_verify`.

use serde::{Deserialize, Serialize};

use crate::Timestamp;
use crate::results::AccountLabel;

/// The longest answer to a request, in characters.
pub const REQUEST_REPLY_MAX: usize = 300;

/// Parameters of `api.requests`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ApiRequestsParams {
    /// Whether answered ones come too.
    pub all: bool,
}

/// Parameters of `api.request_answer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiRequestAnswerParams {
    /// The request's id (`api.requests`).
    pub id: u64,
    /// Whether the app is registered, as asked, for its player; else it is refused.
    pub approve: bool,
    /// What the player reads, at most [`REQUEST_REPLY_MAX`] characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// Parameters of `api.app_verify`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiAppVerifyParams {
    /// The app's id.
    pub id: i64,
    /// Whether players read that the admins know its maker.
    pub verified: bool,
}

/// What came of a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppRequestState {
    /// It waits for an answer.
    Open,
    /// It became an app.
    Approved,
    /// An admin refused it.
    Refused,
}

/// A player's request for an app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppRequestInfo {
    /// Its id.
    pub id: u64,
    /// Whose.
    pub account: AccountLabel,
    /// The app's name.
    pub name: String,
    /// What it is for.
    pub about: String,
    /// Its page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// Where players may be sent back to.
    pub redirects: Vec<String>,
    /// What it may ask for.
    pub scopes: Vec<String>,
    /// Whether it cannot keep a secret.
    pub public: bool,
    /// When it was asked.
    pub created_at: Timestamp,
    /// What came of it.
    pub state: AppRequestState,
    /// What the player reads of the answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    /// When it was answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<Timestamp>,
    /// Who answered, which the player is not told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<String>,
    /// The app it became, while there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<i64>,
}
