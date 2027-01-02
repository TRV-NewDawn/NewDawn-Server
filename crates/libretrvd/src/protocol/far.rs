//! Far land (`libretrv_world::far`), two messages of our own on the map-data connection. The original client and server know neither number.

use std::sync::Arc;

use bytes::Bytes;
use libretrv_codec::{RawField, RawMessage, RawValue};
use libretrv_world::far::{Detail, Show};

/// `{0: the version, 3 for fixed levels of detail, 2 for one or the coarser 1, 1: how far the client sees, in blocks; 0 or absent to end it}`, from the client.
pub const FAR_REQUEST: u32 = 0x0FA1_FF01;

/// `{0: the world's id, 1: the outlines of columns, one after the other, 2: how many
/// blocks a sample is wide, for version 3 alone}`, to the client.
pub const FAR_LAND: u32 = 0x0FA1_FF02;

/// How far `message`, a [`FAR_REQUEST`], asks to see and in what detail; `None` for another version.
pub fn far_request(message: &RawMessage) -> Option<(u32, Show)> {
    let int = |num| message.field(num).and_then(|field| field.value.as_int());
    let show = match int(0)? {
        1 => Show::One(Detail::Coarse),
        2 => Show::One(Detail::Fine),
        3 => Show::Levels,
        _ => return None,
    };
    Some((u32::try_from(int(1).unwrap_or(0)).ok()?, show))
}

/// The [`FAR_LAND`] of `outlines` in `world`, `edge` the blocks along a sample for a client that takes levels.
pub fn far_land(world: i64, outlines: &[Arc<[u8]>], edge: Option<usize>) -> RawMessage {
    let mut fields = vec![
        RawField::int(0, world),
        RawField::new(1, RawValue::Bytes(Bytes::from(outlines.concat()))),
    ];
    fields.extend(edge.map(|edge| RawField::int(2, edge as i64)));
    RawMessage {
        type_id: FAR_LAND,
        fields,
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
        assert_eq!(
            asked(vec![int(0, 2), int(1, 1024)]),
            Some((1024, Show::One(Detail::Fine)))
        );
        let ended = Some((0, Show::One(Detail::Fine)));
        assert_eq!(asked(vec![int(0, 2), int(1, 0)]), ended);
        assert_eq!(asked(vec![int(0, 2)]), ended);
        assert_eq!(asked(vec![int(0, 2), int(1, -5)]), None);
        let coarse = Some((512, Show::One(Detail::Coarse)));
        assert_eq!(asked(vec![int(0, 1), int(1, 512)]), coarse);
        let levels = Some((2048, Show::Levels));
        assert_eq!(asked(vec![int(0, 3), int(1, 2048)]), levels);
        assert_eq!(asked(vec![int(0, 4), int(1, 512)]), None);
        assert_eq!(asked(vec![]), None);
    }
}
