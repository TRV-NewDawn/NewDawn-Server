//! The emotes past the original's (data/custom_emotes.yaml), told in two messages of our own on the
//! world connection. The original client and server know neither number.

use std::sync::LazyLock;

use libretrv_codec::{RawField, RawMessage};
use serde::Deserialize;

/// `{0: the version, 1}`, from a client that can play them, at each entry.
pub const CUSTOM_EMOTES_REQUEST: u32 = 0x0FA1_FF07;

/// `{0: the number, 1: the key, 2: the name, 3: the credit}`, one for each emote, the answer while
/// the feature is on; there is none while it is off.
pub const CUSTOM_EMOTES: u32 = 0x0FA1_FF08;

/// What a client that never asked is shown for one: the dance.
pub const PLAIN_DANCE: i64 = 5;

/// The least number, far from the original's 1 to 11.
const FIRST: i64 = 1001;

/// One emote.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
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
        let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c);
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

/// The [`CUSTOM_EMOTES`] of every emote.
pub fn custom_emotes_told() -> Vec<RawMessage> {
    let told = custom_emotes().iter().map(|emote| RawMessage {
        type_id: CUSTOM_EMOTES,
        fields: vec![
            RawField::int(0, emote.number),
            RawField::text(1, &emote.key),
            RawField::text(2, &emote.name),
            RawField::text(3, &emote.credit),
        ],
    });
    told.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn told_with_their_credits() {
        let told = custom_emotes_told();
        assert_eq!(told.len(), custom_emotes().len());
        let field = |num| told[0].field(num).unwrap();
        assert_eq!(field(0).value.as_int(), Some(1001));
        assert_eq!(field(1).value.as_bytes().unwrap(), &b"caramelldansen"[..]);
        assert_eq!(field(2).value.as_bytes().unwrap(), &b"Caramelldansen"[..]);
        assert_eq!(field(3).value.as_bytes().unwrap(), &b"Wolf"[..]);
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
