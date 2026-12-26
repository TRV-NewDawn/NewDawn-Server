//! Builds that players show and vote on, in rounds: `showcase.list`, `showcase.picture`, `showcase.open`,
//! `showcase.close` and `showcase.decide`.

use serde::{Deserialize, Serialize};

use crate::Timestamp;
use crate::goals::line;
use crate::types::InvalidValue;

/// The longest title of a build, in characters.
pub const BUILD_TITLE_MAX: usize = 60;
/// The longest text about a build, in characters.
pub const BUILD_TEXT_MAX: usize = 300;
/// The longest title of a round, in characters.
pub const ROUND_TITLE_MAX: usize = 60;
/// The most places a round has.
pub const WINNERS_MAX: u64 = 10;
/// The most minutes a voter may have to have played: 1000 hours.
pub const VOTER_MINUTES_MAX: u64 = 60_000;
/// The longest reason a build is not shown for, in characters.
pub const REASON_MAX: usize = 200;

/// Parameters of `showcase.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowcaseListParams {
    /// The round whose builds are listed; the newest without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<u64>,
}

/// Parameters of `showcase.open`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowcaseOpenParams {
    /// What the round is called.
    pub title: String,
    /// How many places it has.
    #[serde(default = "three")]
    pub winners: u64,
    /// The minutes an account must have played to vote.
    #[serde(default = "five_hours")]
    pub minutes: u64,
}

fn three() -> u64 {
    3
}

fn five_hours() -> u64 {
    300
}

impl ShowcaseOpenParams {
    pub(crate) fn check(&self) -> Result<(), InvalidValue> {
        line("a round's title", self.title.trim(), ROUND_TITLE_MAX)?;
        if !(1..=WINNERS_MAX).contains(&self.winners) {
            return Err(InvalidValue::new(format!(
                "winners must be 1 to {WINNERS_MAX}"
            )));
        }
        if self.minutes > VOTER_MINUTES_MAX {
            return Err(InvalidValue::new(format!(
                "minutes must be 0 to {VOTER_MINUTES_MAX}"
            )));
        }
        Ok(())
    }
}

/// Parameters of `showcase.close`: the round; and of `showcase.picture`: the build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowcaseIdParams {
    /// Its id.
    pub id: u64,
}

/// Parameters of `showcase.decide`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowcaseDecideParams {
    /// The build.
    pub id: u64,
    /// Whether everyone may see it.
    pub show: bool,
    /// Why not, which its player reads; needed when it is not shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ShowcaseDecideParams {
    pub(crate) fn check(&self) -> Result<(), InvalidValue> {
        match (&self.reason, self.show) {
            (None, true) => Ok(()),
            (Some(_), true) => Err(InvalidValue::new("a build that is shown has no reason")),
            (reason, false) => {
                let reason = reason.as_deref().unwrap_or_default().trim();
                line("the reason", reason, REASON_MAX)
            }
        }
    }
}

/// A round.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShowcaseRound {
    /// Its id.
    pub id: u64,
    /// What it is called.
    pub title: String,
    /// The minutes an account must have played to vote.
    pub minutes: u64,
    /// How many places it has.
    pub winners: u64,
    /// When it was opened.
    pub opened: Timestamp,
    /// When it was closed; open without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed: Option<Timestamp>,
    /// The builds everyone sees.
    pub shown: u64,
    /// The builds to look at.
    pub waiting: u64,
    /// The votes cast.
    pub votes: u64,
}

/// Where a build is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildState {
    /// Nobody has looked at it.
    Waiting,
    /// Everyone sees it.
    Shown,
    /// It was refused or taken away.
    Refused,
}

/// A build that a player sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShowcaseBuild {
    /// Its id.
    pub id: u64,
    /// The account that sent it.
    pub account: u64,
    /// The account's In-Game Name.
    pub name: String,
    /// The cornerstone's slot, from 1, when it is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cornerstone: Option<u8>,
    /// The club whose world it is, when it is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub club: Option<String>,
    /// Its title.
    pub title: String,
    /// What the player wrote about it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Where it is.
    pub state: BuildState,
    /// Why it is not shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// When it was sent.
    pub sent: Timestamp,
    /// Its votes.
    pub votes: u64,
    /// Its place once the round is over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<u64>,
}

/// What `showcase.list`, `showcase.open`, `showcase.close` and `showcase.decide` return.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Showcase {
    /// The rounds, the newest first.
    pub rounds: Vec<ShowcaseRound>,
    /// The round of `builds`; none without a round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<u64>,
    /// Its builds, those that wait first.
    pub builds: Vec<ShowcaseBuild>,
}

/// What `showcase.picture` returns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShowcasePicture {
    /// The build.
    pub id: u64,
    /// The PNG, in base64.
    pub png: String,
}
