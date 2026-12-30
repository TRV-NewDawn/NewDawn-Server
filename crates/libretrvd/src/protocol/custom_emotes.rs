//! The emotes past the original's (data/custom_emotes.yaml), told in two messages of our own on the
//! world connection. The original client and server know neither number.

use std::sync::LazyLock;

use libretrv_codec::{RawField, RawMessage};
use serde::{Deserialize, Serialize};

/// `{0: the version, 1}`, from a client that can play them, at each entry.
pub const CUSTOM_EMOTES_REQUEST: u32 = 0x0FA1_FF07;

/// `{0: the emotes, a JSON array of [`CustomEmote`]}`, the answer while the feature is on; there is
/// none while it is off.
pub const CUSTOM_EMOTES: u32 = 0x0FA1_FF08;

/// What a client that never asked is shown for one: the dance.
pub const PLAIN_DANCE: i64 = 5;

/// The least number, far from the original's 1 to 11.
const FIRST: i64 = 1001;

/// One emote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomEmote {
    /// Its number in `StartEmote`.
    pub number: i64,
    /// Where the client keeps its animations.
    pub key: String,
    /// What players see it called.
    pub name: String,
    /// Who made it.
    pub credit: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    emotes: Vec<CustomEmote>,
}

fn parse(text: &str) -> Result<Vec<CustomEmote>, String> {
    let file: File = serde_norway::from_str(text).map_err(|error| error.to_string())?;
    for (at, emote) in file.emotes.iter().enumerate() {
        let before = &file.emotes[..at];
        if emote.number < FIRST || before.iter().any(|other| other.number == emote.number) {
            return Err(format!("{}: number {}", emote.key, emote.number));
        }
        let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
        if emote.key.is_empty()
            || !emote.key.chars().all(plain)
            || before.iter().any(|other| other.key == emote.key)
        {
            return Err(format!("key {:?}", emote.key));
        }
        if emote.name.trim().is_empty() || emote.credit.trim().is_empty() {
            return Err(format!("{}: no name or no credit", emote.key));
        }
    }
    Ok(file.emotes)
}

/// The emotes built into the binary.
pub fn custom_emotes() -> &'static [CustomEmote] {
    static ALL: LazyLock<Vec<CustomEmote>> = LazyLock::new(|| {
        parse(include_str!("../../../../data/custom_emotes.yaml")).expect("built-in custom emotes")
    });
    &ALL
}

/// Whether `message`, a [`CUSTOM_EMOTES_REQUEST`], is of the version this server speaks.
pub fn custom_emotes_request(message: &RawMessage) -> bool {
    message.field(0).and_then(|field| field.value.as_int()) == Some(1)
}

/// The [`CUSTOM_EMOTES`] with every emote.
pub fn custom_emotes_told() -> RawMessage {
    let told = serde_json::to_string(custom_emotes()).unwrap_or_default();
    RawMessage {
        type_id: CUSTOM_EMOTES,
        fields: vec![RawField::text(0, &told)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn told_with_their_credits() {
        let told = custom_emotes_told();
        let text = told.field(0).unwrap().value.as_bytes().unwrap().to_vec();
        let read: Vec<CustomEmote> = serde_json::from_slice(&text).unwrap();
        assert_eq!(read, custom_emotes());
        assert!(!read.is_empty());
    }

    #[test]
    fn refuses_what_would_not_play_or_names_nobody() {
        let one = |number: i64, key: &str, credit: &str| {
            format!("  - {{number: {number}, key: {key}, name: A, credit: \"{credit}\"}}\n")
        };
        let file = |emotes: &[String]| parse(&format!("emotes:\n{}", emotes.concat()));
        assert!(file(&[one(1001, "a", "B"), one(1002, "b", "B")]).is_ok());
        assert!(file(&[one(5, "a", "B")]).is_err());
        assert!(file(&[one(1001, "a", "")]).is_err());
        assert!(file(&[one(1001, "../a", "B")]).is_err());
        assert!(file(&[one(1001, "a", "B"), one(1001, "b", "B")]).is_err());
        assert!(file(&[one(1001, "a", "B"), one(1002, "a", "B")]).is_err());
    }
}
