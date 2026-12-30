//! Whether a client may buy several of a store product at once, two messages of our own on the
//! world connection. The original client and server know neither number.

use libretrv_codec::{RawField, RawMessage};

/// `{0: the version, 1}`, from a client that can ask for several, at each entry.
pub const BUY_MANY_REQUEST: u32 = 0x0FA1_FF05;

/// `{0: the most of a product one purchase may ask for}`, the answer while the feature is on;
/// there is none while it is off.
pub const BUY_MANY: u32 = 0x0FA1_FF06;

/// The answer to `message`, a [`BUY_MANY_REQUEST`], where a purchase takes up to `most`; `None` for
/// another version than this server speaks.
pub fn buy_many_answer(message: &RawMessage, most: u32) -> Option<RawMessage> {
    let version = message.field(0).and_then(|field| field.value.as_int());
    (version == Some(1)).then(|| RawMessage {
        type_id: BUY_MANY,
        fields: vec![RawField::int(0, i64::from(most))],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_its_own_version_alone() {
        let ask = |version| RawMessage {
            type_id: BUY_MANY_REQUEST,
            fields: vec![RawField::int(0, version)],
        };
        let answer = buy_many_answer(&ask(1), 100).unwrap();
        assert_eq!(answer.type_id, BUY_MANY);
        assert_eq!(answer.field(0).unwrap().value.as_int(), Some(100));
        assert_eq!(buy_many_answer(&ask(2), 100), None);
    }
}
