//! The update log that launchers show, which this server gives to the Network.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::InvalidValue;
use crate::types::Timestamp;

/// Most updates in one request.
pub const UPDATES_AT_ONCE: usize = 50;
/// Most kinds of changes in one update.
pub const UPDATE_KINDS_MAX: usize = 12;
/// Most changes in one update, of all kinds.
pub const UPDATE_CHANGES_MAX: usize = 150;
/// Most characters of a change.
pub const UPDATE_CHANGE_MAX: usize = 500;

/// What an update is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdatePart {
    /// The game.
    Game,
    /// The launcher. The Network passes these on from verified servers alone.
    Launcher,
    /// This server.
    Server,
}

impl UpdatePart {
    /// Its name on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Self::Game => "game",
            Self::Launcher => "launcher",
            Self::Server => "server",
        }
    }
}

/// What one version changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Sent")]
pub struct Update {
    /// What it is of.
    pub of: UpdatePart,
    /// The version.
    pub version: String,
    /// A few words on it, or nothing.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// When it came out; absent, now, or as before for one that is replaced.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<Timestamp>,
    /// The changes by their kind, which is the owner's own word: `Added`, `Fixed` or another.
    pub changes: BTreeMap<String, Vec<String>>,
}

/// An [`Update`] as it is sent, before its texts are looked at.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sent {
    of: UpdatePart,
    version: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    at: Option<Timestamp>,
    changes: BTreeMap<String, Vec<String>>,
}

/// `text` on one line, of `least` to `most` characters.
fn line(what: &str, text: &str, least: usize, most: usize) -> Result<String, InvalidValue> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !(least..=most).contains(&text.chars().count()) {
        return Err(InvalidValue::new(format!(
            "a {what} is {least} to {most} characters"
        )));
    }
    if text.chars().any(char::is_control) {
        return Err(InvalidValue::new(format!(
            "a {what} contains control characters"
        )));
    }
    Ok(text)
}

impl TryFrom<Sent> for Update {
    type Error = InvalidValue;

    fn try_from(sent: Sent) -> Result<Self, InvalidValue> {
        let mut changes = BTreeMap::new();
        for (kind, lines) in &sent.changes {
            let lines = lines
                .iter()
                .map(|one| line("change", one, 1, UPDATE_CHANGE_MAX))
                .collect::<Result<Vec<_>, _>>()?;
            if !lines.is_empty() {
                changes.insert(line("kind of change", kind, 1, 30)?, lines);
            }
        }
        let count: usize = changes.values().map(Vec::len).sum();
        if changes.len() > UPDATE_KINDS_MAX || !(1..=UPDATE_CHANGES_MAX).contains(&count) {
            return Err(InvalidValue::new(format!(
                "an update has 1 to {UPDATE_CHANGES_MAX} changes of up to {UPDATE_KINDS_MAX} kinds"
            )));
        }
        Ok(Self {
            of: sent.of,
            version: line("version", &sent.version, 1, 40)?,
            title: line("title", &sent.title, 0, 120)?,
            at: sent.at,
            changes,
        })
    }
}

/// Parameters of `updates.save`, and a file of `trvctl server post-updates`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdatesSaveParams {
    /// The updates; one of a part and version that is there takes its place.
    pub updates: Vec<Update>,
}

impl UpdatesSaveParams {
    pub(crate) fn check(&self) -> Result<(), InvalidValue> {
        match self.updates.len() {
            1..=UPDATES_AT_ONCE => Ok(()),
            _ => Err(InvalidValue::new(format!(
                "1 to {UPDATES_AT_ONCE} updates at once"
            ))),
        }
    }

    /// Reads `{"updates": [...]}`, a list of updates, or one update.
    pub fn read(text: &str) -> Result<Self, InvalidValue> {
        #[derive(Deserialize)]
        struct Whole {
            updates: Vec<serde_json::Value>,
        }
        let wrong = |error: serde_json::Error| InvalidValue::new(error.to_string());
        let value: serde_json::Value = serde_json::from_str(text).map_err(wrong)?;
        let updates = match value {
            serde_json::Value::Array(updates) => updates,
            one if one.get("updates").is_none() => vec![one],
            whole => {
                serde_json::from_value::<Whole>(whole)
                    .map_err(wrong)?
                    .updates
            }
        };
        let updates = (1..).zip(updates).map(|(number, one)| {
            serde_json::from_value(one)
                .map_err(|error| InvalidValue::new(format!("update {number}: {error}")))
        });
        Ok(Self {
            updates: updates.collect::<Result<_, _>>()?,
        })
    }
}

/// Parameters of `updates.delete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdatesDeleteParams {
    /// What the update is of.
    pub of: UpdatePart,
    /// Its version.
    pub version: String,
}

/// Result of `updates.list`, `updates.save` and `updates.delete`: the update log, the newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateLog {
    /// The updates.
    pub updates: Vec<Update>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_holds_one_update_or_many() {
        let one = r#"{"of":"game","version":" 1.2 ","changes":{"Fixed":["a\n b"],"Added":[]}}"#;
        let read = |text: &str| UpdatesSaveParams::read(text).map(|read| read.updates);
        let update = read(one).unwrap().remove(0);
        assert_eq!((update.version.as_str(), update.at), ("1.2", None));
        assert_eq!(
            update.changes,
            BTreeMap::from([("Fixed".to_owned(), vec!["a b".to_owned()])])
        );
        for many in [
            format!("[{one},{one}]"),
            format!("{{\"updates\":[{one},{one}]}}"),
        ] {
            assert_eq!(read(&many).unwrap(), [update.clone(), update.clone()]);
        }
        let long = "x".repeat(UPDATE_CHANGE_MAX + 1);
        for wrong in [
            String::new(),
            "{}".to_owned(),
            r#"{"of":"game","version":"1","changes":{}}"#.to_owned(),
            r#"{"of":"game","version":"","changes":{"A":["b"]}}"#.to_owned(),
            r#"{"of":"else","version":"1","changes":{"A":["b"]}}"#.to_owned(),
            r#"{"of":"game","version":"1","changes":{"A":["b"]},"zq":1}"#.to_owned(),
            format!(r#"{{"of":"game","version":"1","changes":{{"A":["{long}"]}}}}"#),
        ] {
            assert!(read(&wrong).is_err(), "{wrong}");
        }
        let error = read(&format!("[{one},{{}}]")).unwrap_err().to_string();
        assert!(error.contains("update 2"), "{error}");
    }
}
