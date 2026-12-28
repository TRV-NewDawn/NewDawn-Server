//! Far land (`libretrv_world::far`), two messages of our own on the map-data connection. The original client and server know neither number.

use std::sync::Arc;

use bytes::Bytes;
use libretrv_codec::{RawField, RawMessage, RawValue};

/// `{0: 1, the version, 1: how far the client sees, in blocks; 0 or absent to end it}`, from the client.
pub const FAR_REQUEST: u32 = 0x0FA1_FF01;

/// `{0: the world's id, 1: the outlines of columns, one after the other}`, to the client.
pub const FAR_LAND: u32 = 0x0FA1_FF02;

const VERSION: i128 = 1;

/// How far `message`, a [`FAR_REQUEST`], asks to see; `None` for another version.
pub fn far_request(message: &RawMessage) -> Option<u32> {
    let int = |num| message.field(num).and_then(|field| field.value.as_int());
    if int(0) != Some(VERSION) {
        return None;
    }
    u32::try_from(int(1).unwrap_or(0)).ok()
}

/// The [`FAR_LAND`] of `outlines` in `world`.
pub fn far_land(world: i64, outlines: &[Arc<[u8]>]) -> RawMessage {
    RawMessage {
        type_id: FAR_LAND,
        fields: vec![
            RawField::int(0, world),
            RawField::new(1, RawValue::Bytes(Bytes::from(outlines.concat()))),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_says_how_far() {
        let asked = |fields| {
            let message = RawMessage {
                type_id: FAR_REQUEST,
                fields,
            };
            far_request(&RawMessage::parse(message.encode().unwrap()).unwrap())
        };
        let int = RawField::int;
        assert_eq!(asked(vec![int(0, 1), int(1, 1024)]), Some(1024));
        assert_eq!(asked(vec![int(0, 1), int(1, 0)]), Some(0));
        assert_eq!(asked(vec![int(0, 1)]), Some(0));
        assert_eq!(asked(vec![int(0, 1), int(1, -5)]), None);
        assert_eq!(asked(vec![int(0, 2), int(1, 512)]), None);
        assert_eq!(asked(vec![]), None);
    }
}
