//! Webhooks, the addresses of other programs that trvd tells of events: `webhook.list`, `webhook.save`,
//! `webhook.secret`, `webhook.switch`, `webhook.test` and `webhook.delete`.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Timestamp;
use crate::types::{InvalidValue, check_free_text};

/// Most characters of a webhook's address.
pub const HOOK_ADDRESS_MAX: usize = 500;

/// How a webhook is told.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookFormat {
    /// The event as JSON.
    #[default]
    Json,
    /// A message as Discord takes it.
    Discord,
}

/// A webhook's address. Who has it can often write there, so nothing prints it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HookAddress(pub String);

impl fmt::Debug for HookAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<address>")
    }
}

/// Parameters of `webhook.save`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebhookSaveParams {
    /// The webhook to change; a new one without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    /// What it is called.
    pub name: String,
    /// Its https address; without it a webhook that is there keeps its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<HookAddress>,
    /// How it is told.
    #[serde(default)]
    pub format: HookFormat,
    /// The kinds of events it is told of, of those `webhook.list` names.
    pub kinds: Vec<String>,
}

impl WebhookSaveParams {
    /// The rules the types cannot express.
    pub(crate) fn check(&self) -> Result<(), InvalidValue> {
        check_free_text("a webhook's name", self.name.trim())?;
        if self.kinds.is_empty() || self.kinds.len() > 50 {
            return Err(InvalidValue::new("pick at least one kind of event"));
        }
        match &self.url {
            Some(url) if url.0.len() > HOOK_ADDRESS_MAX => Err(InvalidValue::new(format!(
                "an address is longer than {HOOK_ADDRESS_MAX} characters"
            ))),
            _ => Ok(()),
        }
    }
}

/// Parameters of `webhook.secret`, `webhook.test` and `webhook.delete`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebhookParams {
    /// The webhook.
    pub id: u64,
}

/// Parameters of `webhook.switch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebhookSwitchParams {
    /// The webhook.
    pub id: u64,
    /// Whether it is told from now.
    pub on: bool,
}

/// A webhook; its address and secret are never told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookInfo {
    /// Its id.
    pub id: u64,
    /// What it is called.
    pub name: String,
    /// The host of its address.
    pub host: String,
    /// How it is told.
    pub format: HookFormat,
    /// Of which kinds of events.
    pub kinds: Vec<String>,
    /// Who made it.
    pub by: String,
    /// Whether it is told.
    pub on: bool,
    /// When it was last told of an event.
    pub sent: Option<Timestamp>,
    /// The tries that failed since.
    pub tries: u32,
    /// When it is tried again.
    pub next: Option<Timestamp>,
    /// What went wrong last; empty when nothing did.
    pub why: String,
}

/// Result of the `webhook` methods.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Webhooks {
    /// Every webhook.
    pub webhooks: Vec<WebhookInfo>,
    /// The kinds of events there are.
    pub kinds: Vec<String>,
    /// The secret of the webhook just made, or its new one: shown this once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
}

/// Result of `webhook.test`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookTested {
    /// Whether the address took the test.
    pub ok: bool,
    /// Why not, else empty.
    pub why: String,
}
