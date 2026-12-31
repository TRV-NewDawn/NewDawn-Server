//! Which addresses in chat a client may open, messages of our own on the world connection. The original client and server
//! know none of the numbers.

use libretrv_codec::{RawField, RawMessage};

/// `{0: the version, 1}`, from a client that can open addresses, at each entry.
pub const CHAT_LINKS_REQUEST: u32 = 0x0FA1_FF12;

/// `{0: the sites everybody may write of, `club:` before those only for clubs, 1: the names of the developers}`, with spaces between them, to a client that
/// asked, and again when they change.
pub const CHAT_LINKS: u32 = 0x0FA1_FF13;

/// `{0: the text}`, to a client that asked, when its player wrote an address that may not stand there. It shows a toast.
pub const CHAT_LINK_REFUSED: u32 = 0x0FA1_FF14;

/// Whether `message`, a [`CHAT_LINKS_REQUEST`], is of the version this server speaks.
pub fn chat_links_request(message: &RawMessage) -> bool {
    message.field(0).and_then(|field| field.value.as_int()) == Some(1)
}

/// The [`CHAT_LINK_REFUSED`] with `text`.
pub fn chat_link_refused(text: &str) -> RawMessage {
    RawMessage {
        type_id: CHAT_LINK_REFUSED,
        fields: vec![RawField::text(0, text)],
    }
}

/// The [`CHAT_LINKS`] with `sites` and `developers`.
pub fn chat_links(sites: &str, developers: &str) -> RawMessage {
    RawMessage {
        type_id: CHAT_LINKS,
        fields: vec![RawField::text(0, sites), RawField::text(1, developers)],
    }
}
