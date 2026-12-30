//! The looks of players' names, messages of our own on the world connection. The original client and server know none of
//! the numbers.

use libretrv_codec::{RawField, RawMessage};

/// `{0: the version, 1, 1: 1 when it shows styles in lists too}`, from a client that can show styles, at each entry.
pub const NAME_STYLES_REQUEST: u32 = 0x0FA1_FF03;

/// `{0: the player's entity, 1: HTML, 2: CSS}`, to the client; both texts empty for a plain name.
pub const NAME_STYLE: u32 = 0x0FA1_FF04;

/// `{0: the player's name, 1: HTML, 2: CSS}`, to a client that asked for lists; both texts empty for a plain name.
pub const NAMED_STYLE: u32 = 0x0FA1_FF09;

/// Whether `message`, a [`NAME_STYLES_REQUEST`], is of the version this server speaks.
pub fn name_styles_request(message: &RawMessage) -> bool {
    message.field(0).and_then(|field| field.value.as_int()) == Some(1)
}

/// Whether `message`, a [`NAME_STYLES_REQUEST`], asks for [`NAMED_STYLE`] too.
pub fn asks_named_styles(message: &RawMessage) -> bool {
    message.field(1).and_then(|field| field.value.as_int()) == Some(1)
}

/// The [`NAMED_STYLE`] of the player called `name`.
pub fn named_style(name: &str, markup: &str, css: &str) -> RawMessage {
    RawMessage {
        type_id: NAMED_STYLE,
        fields: vec![
            RawField::text(0, name),
            RawField::text(1, markup),
            RawField::text(2, css),
        ],
    }
}

/// The [`NAME_STYLE`] of `entity`'s player.
pub fn name_style(entity: u64, markup: &str, css: &str) -> RawMessage {
    RawMessage {
        type_id: NAME_STYLE,
        fields: vec![
            RawField::int(0, entity.cast_signed()),
            RawField::text(1, markup),
            RawField::text(2, css),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_asked_for_apart() {
        let asks = |fields| {
            let message = RawMessage {
                type_id: NAME_STYLES_REQUEST,
                fields,
            };
            (name_styles_request(&message), asks_named_styles(&message))
        };
        assert_eq!(asks(vec![RawField::int(0, 1)]), (true, false));
        let both = vec![RawField::int(0, 1), RawField::int(1, 1)];
        assert_eq!(asks(both), (true, true));
    }
}
