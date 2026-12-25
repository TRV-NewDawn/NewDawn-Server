//! Mail that admins write to players: `mail.preview`, `mail.send`, `mail.mailings` and `mail.stop`.

use serde::{Deserialize, Serialize};

use crate::Timestamp;
use crate::types::{AccountRef, InvalidValue, check_free_text};

/// Most characters of a mail's text.
pub const MAIL_TEXT_MAX: usize = 5000;

/// Parameters of `mail.preview`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailPreviewParams {
    /// What it is about.
    pub title: String,
    /// Its text, a paragraph for each line.
    pub text: String,
    /// The one player it is for; without it, everyone who agreed to news.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountRef>,
}

/// Parameters of `mail.send`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailSendParams {
    /// What it is about.
    pub title: String,
    /// Its text, a paragraph for each line.
    pub text: String,
    /// The one player it is for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountRef>,
    /// To everyone who agreed to news: how many `mail.preview` told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receivers: Option<u32>,
}

/// Parameters of `mail.stop`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailStopParams {
    /// The mailing.
    pub id: u64,
}

fn check(title: &str, text: &str) -> Result<(), InvalidValue> {
    check_free_text("a mail's title", title.trim())?;
    let odd = |c: char| c.is_control() && !matches!(c, '\n' | '\r');
    if text.trim().is_empty() || text.chars().count() > MAIL_TEXT_MAX || text.chars().any(odd) {
        return Err(InvalidValue::new(format!(
            "a mail must be 1 to {MAIL_TEXT_MAX} characters, without control characters but line ends"
        )));
    }
    Ok(())
}

impl MailPreviewParams {
    /// The rules the types cannot express.
    pub(crate) fn check(&self) -> Result<(), InvalidValue> {
        check(&self.title, &self.text)
    }
}

impl MailSendParams {
    /// The rules the types cannot express.
    pub(crate) fn check(&self) -> Result<(), InvalidValue> {
        if self.account.is_some() == self.receivers.is_some() {
            return Err(InvalidValue::new(
                "mail.send takes an account or the number of receivers, one of the two",
            ));
        }
        check(&self.title, &self.text)
    }
}

/// Result of `mail.preview`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailPreview {
    /// How many get it.
    pub receivers: u32,
    /// Its subject.
    pub subject: String,
    /// The whole mail as text.
    pub text: String,
}

/// A mailing to everyone who agreed to news.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailingInfo {
    /// Its id, for `mail.stop`.
    pub id: u64,
    /// What it is about.
    pub title: String,
    /// Its text.
    pub text: String,
    /// When it was started.
    pub at: Timestamp,
    /// Who started it.
    pub by: String,
    /// Whether an admin stopped it.
    pub stopped: bool,
    /// How many mails are still to go.
    pub waiting: u32,
    /// How many went out.
    pub sent: u32,
    /// How many the mail server refused.
    pub failed: u32,
    /// How many are not sent: the player no longer agrees, or it was stopped.
    pub left: u32,
}

/// Result of `mail.mailings`, `mail.send` and `mail.stop`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mailings {
    /// How many players get news by mail now.
    pub receivers: u32,
    /// Most news mails in 24 hours.
    pub per_day: u32,
    /// Seconds between two of them.
    pub pause_seconds: u32,
    /// The mailings of the last 90 days, the newest first.
    pub mailings: Vec<MailingInfo>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mail_goes_to_one_or_to_a_number() {
        let to = |account: Option<u64>, receivers| MailSendParams {
            title: "Zq".to_owned(),
            text: "One\nTwo".to_owned(),
            account: account.map(|id| AccountRef::Id(crate::AccountId(id))),
            receivers,
        };
        assert!(to(Some(1), None).check().is_ok());
        assert!(to(None, Some(3)).check().is_ok());
        assert!(to(None, None).check().is_err());
        assert!(to(Some(1), Some(3)).check().is_err());
        let title = MailSendParams {
            title: "Zq\r\nBcc: a@example.org".to_owned(),
            ..to(Some(1), None)
        };
        assert!(title.check().is_err());
        let long = MailSendParams {
            text: "z".repeat(MAIL_TEXT_MAX + 1),
            ..to(Some(1), None)
        };
        assert!(long.check().is_err());
    }
}
