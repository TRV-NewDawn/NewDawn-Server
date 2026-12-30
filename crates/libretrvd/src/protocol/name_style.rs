//! The looks of players' names, messages of our own on the world connection. The original client and server know none of
//! the numbers.

use libretrv_codec::{RawField, RawMessage};

/// `{0: the version, 1 or 2}`, from a client that can show styles, at each entry. One of version 2 shows them in lists too
/// ([`NAMED_STYLE`]).
pub const NAME_STYLES_REQUEST: u32 = 0x0FA1_FF03;

/// `{0: the player's entity, 1: HTML, 2: CSS}`, to the client; both texts empty for a plain name.
pub const NAME_STYLE: u32 = 0x0FA1_FF04;

/// `{0: the player's name, 1: HTML, 2: CSS}`, to a client of version 2; both texts empty for a plain name.
pub const NAMED_STYLE: u32 = 0x0FA1_FF09;

/// The version of `message`, a [`NAME_STYLES_REQUEST`], when this server speaks it.
pub fn name_styles_request(message: &RawMessage) -> Option<u8> {
    let version = message.field(0).and_then(|field| field.value.as_int())?;
    u8::try_from(version)
        .ok()
        .filter(|version| (1..=2).contains(version))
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
