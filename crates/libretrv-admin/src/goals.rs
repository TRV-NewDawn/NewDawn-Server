//! What all players work toward together: `goals.list`, `goals.save` and `goals.delete`.

use serde::{Deserialize, Serialize};

use crate::Timestamp;
use crate::operations::{Stack, check_gift};
use crate::types::InvalidValue;

/// The longest title of a goal, in characters.
pub const GOAL_TITLE_MAX: usize = 80;
/// The longest text of a goal, in characters.
pub const GOAL_TEXT_MAX: usize = 300;

/// The highest target.
pub const GOAL_TARGET_MAX: u64 = 1_000_000_000_000;

/// What players get once a goal is reached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalGift {
    /// The claim template's key, when no items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// The claim's stacks, when no template.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<Stack>,
    /// The `$AdHocClaim_` text's end of an item claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Whether every player gets it; else those who took part.
    #[serde(default)]
    pub everyone: bool,
}

/// Parameters of `goals.save`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalSaveParams {
    /// The goal to change; a new one without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    /// What it is called.
    pub title: String,
    /// More about it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// What is counted, one of the names that `goals.list` tells.
    pub counts: String,
    /// How many of it.
    pub target: u64,
    /// When it begins; now without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts: Option<Timestamp>,
    /// When it ends if it is not reached before.
    pub ends: Timestamp,
    /// What a player adds at least to have taken part.
    #[serde(default = "one")]
    pub least: u64,
    /// The gift; none without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gift: Option<GoalGift>,
}

fn one() -> u64 {
    1
}

impl GoalSaveParams {
    pub(crate) fn check(&self) -> Result<(), InvalidValue> {
        line("a goal's title", self.title.trim(), GOAL_TITLE_MAX)?;
        if !self.text.is_empty() {
            line("a goal's text", self.text.trim(), GOAL_TEXT_MAX)?;
        }
        if !(1..=GOAL_TARGET_MAX).contains(&self.target) {
            return Err(InvalidValue::new(format!(
                "target must be 1 to {GOAL_TARGET_MAX}"
            )));
        }
        if !(1..=self.target).contains(&self.least) {
            return Err(InvalidValue::new("least must be 1 up to the target"));
        }
        if self.starts.is_some_and(|starts| starts >= self.ends) {
            return Err(InvalidValue::new("a goal ends after it starts"));
        }
        match &self.gift {
            Some(gift) => check_gift(gift.template.as_deref(), &gift.items, gift.text.as_deref()),
            None => Ok(()),
        }
    }
}

/// Refuses `text` unless it is one line of 1 to `most` characters.
pub(crate) fn line(what: &str, text: &str, most: usize) -> Result<(), InvalidValue> {
    let long = text.chars().count();
    if long == 0 || long > most || text.chars().any(char::is_control) {
        return Err(InvalidValue::new(format!(
            "{what} is one line of 1 to {most} characters"
        )));
    }
    Ok(())
}

/// Parameters of `goals.delete`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalDeleteParams {
    /// The goal.
    pub id: u64,
}

/// How a goal stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalState {
    /// It has not begun.
    Planned,
    /// It counts now.
    Running,
    /// Its target was reached.
    Reached,
    /// Its time passed before.
    Ended,
}

/// A goal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalInfo {
    /// Its id.
    pub id: u64,
    /// What it is called.
    pub title: String,
    /// More about it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// What is counted.
    pub counts: String,
    /// That in words, such as `ore mined`.
    pub unit: String,
    /// How many of it.
    pub target: u64,
    /// How many there are.
    pub counted: u64,
    /// How it stands.
    pub state: GoalState,
    /// When it begins.
    pub starts: Timestamp,
    /// When it ends.
    pub ends: Timestamp,
    /// When it was reached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reached: Option<Timestamp>,
    /// What a player adds at least to have taken part.
    pub least: u64,
    /// How many players took part.
    pub players: u64,
    /// The gift.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gift: Option<GoalGift>,
    /// How many got it.
    pub gifts: u64,
    /// Whether everyone who gets it has it.
    pub paid: bool,
}

/// Something that can be counted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalCount {
    /// Its name.
    pub name: String,
    /// It in words.
    pub unit: String,
}

/// Result of the `goals` methods.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Goals {
    /// The goals, the newest first.
    pub goals: Vec<GoalInfo>,
    /// What can be counted.
    pub counts: Vec<GoalCount>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_goal_is_checked() {
        let of = |change: serde_json::Value| {
            let mut goal = json!({
                "title": "Zq", "counts": "ore", "target": 100, "ends": "2027-01-15T18:00:00Z",
            });
            for (name, value) in change.as_object().unwrap() {
                goal[name] = value.clone();
            }
            let read = serde_json::from_value::<GoalSaveParams>(goal);
            read.is_ok_and(|goal| goal.check().is_ok())
        };
        assert!(of(json!({})));
        assert!(of(json!({"gift": {"template": "zq", "everyone": true}})));
        for wrong in [
            json!({"title": " "}),
            json!({"title": "a\nb"}),
            json!({"text": "a".repeat(GOAL_TEXT_MAX + 1)}),
            json!({"target": 0}),
            json!({"least": 101}),
            json!({"least": 0}),
            json!({"starts": "2027-01-15T18:00:00Z"}),
            json!({"gift": {}}),
            json!({"gift": {"template": "zq", "text": "Enjoy"}}),
            json!({"more": 1}),
        ] {
            assert!(!of(wrong.clone()), "{wrong}");
        }
    }
}
