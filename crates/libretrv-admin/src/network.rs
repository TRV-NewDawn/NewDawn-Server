//! The Network, the list of servers that launchers show: `network.show` and `network.set`.

use serde::{Deserialize, Serialize};

use crate::Timestamp;
use crate::types::InvalidValue;

/// Most tags of a server, and most characters of one.
pub const TAGS_MAX: usize = 5;
/// The most letters of a tag.
pub const TAG_MAX: usize = 20;
/// Most characters of a server's description.
pub const DESCRIPTION_MAX: usize = 300;
/// The most players that a server can say it has room for.
pub const ROOM_MAX: u32 = 5000;
/// The most characters that a server can let one Network account have.
pub const CHARACTERS_MAX: u32 = 50;
/// How many it lets one have until an admin says otherwise.
pub const CHARACTERS_USUAL: u32 = 6;

/// Where in the world servers are, as the Network has it.
pub const REGIONS: [&str; 7] = [
    "africa",
    "asia",
    "europe",
    "middle-east",
    "north-america",
    "oceania",
    "south-america",
];

/// Where players get the game's files from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameFiles {
    /// The official ones of the version that is played here.
    Official,
    /// This server's own, which launchers warn about.
    Own,
}

/// How the server is shown on the list; parameters of `network.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkCard {
    /// The Network's address, such as `https://network.example.org`.
    pub network: String,
    /// What players read below the name.
    #[serde(default)]
    pub description: String,
    /// One of [`REGIONS`].
    pub region: String,
    /// The language spoken here, such as `en` or `pt-PT`.
    pub language: String,
    /// Up to [`TAGS_MAX`].
    #[serde(default)]
    pub tags: Vec<String>,
    /// How many players there is room for; 0 for no limit.
    pub room: u32,
    /// Where players get the game's files from.
    pub files: GameFiles,
    /// How many characters, each an account here, one Network account may have.
    #[serde(default = "characters_usual")]
    pub characters: u32,
    /// Whether characters of one Network account may be in the game at the same time.
    #[serde(default = "together_usual")]
    pub together: bool,
}

fn characters_usual() -> u32 {
    CHARACTERS_USUAL
}

fn together_usual() -> bool {
    true
}

impl NetworkCard {
    /// The rules the types cannot express; the Network checks the words themselves.
    pub(crate) fn check(&self) -> Result<(), InvalidValue> {
        let host = self.network.strip_prefix("https://").unwrap_or_default();
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-';
        if !host.contains('.') || !host.chars().all(plain) || host.len() > 200 {
            return Err(InvalidValue::new(
                "the Network's address is like https://network.example.org",
            ));
        }
        if self.description.chars().count() > DESCRIPTION_MAX {
            return Err(InvalidValue::new("the description is too long"));
        }
        if !REGIONS.contains(&self.region.as_str()) {
            return Err(InvalidValue::new("this region is not known"));
        }
        if !(2..=8).contains(&self.language.len()) {
            return Err(InvalidValue::new("a language is like en or pt-PT"));
        }
        let long = |tag: &String| !(2..=TAG_MAX).contains(&tag.trim().chars().count());
        if self.tags.len() > TAGS_MAX || self.tags.iter().any(long) {
            return Err(InvalidValue::new("at most 5 tags, of 2 to 20 characters"));
        }
        if self.room > ROOM_MAX {
            return Err(InvalidValue::new(
                "there is room for 1 to 5000 players, or 0 for no limit",
            ));
        }
        if !(1..=CHARACTERS_MAX).contains(&self.characters) {
            return Err(InvalidValue::new(
                "a Network account may have 1 to 50 characters",
            ));
        }
        Ok(())
    }
}

/// What `network.show` and `network.set` return.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkState {
    /// How the server is shown; absent until an admin set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<NetworkCard>,
    /// The Network that this build was made for, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usual: Option<String>,
    /// The server's name for the Network, which it made itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    /// `waiting` for approval or `listed`, as the Network said last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// Whether the Network gave it the verified mark.
    #[serde(default)]
    pub verified: bool,
    /// Why the last try failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
    /// When the Network last answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Timestamp>,
}
