//! The looks of players' names, two messages of our own on the world connection. The original client and server know neither number.

use libretrv_codec::{RawField, RawMessage};

/// `{0: the version, 1}`, from a client that can show styles, at each entry.
pub const NAME_STYLES_REQUEST: u32 = 0x0FA1_FF03;

/// `{0: the player's entity, 1: HTML, 2: CSS}`, to the client; both texts empty for a plain name.
pub const NAME_STYLE: u32 = 0x0FA1_FF04;

/// Whether `message`, a [`NAME_STYLES_REQUEST`], is of the version this server speaks.
pub fn name_styles_request(message: &RawMessage) -> bool {
    message.field(0).and_then(|field| field.value.as_int()) == Some(1)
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
