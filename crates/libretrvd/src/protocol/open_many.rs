//! Opening several loot boxes with one request, four messages of our own on the world connection.
//! The original client and server know none of their numbers.

use libretrv_codec::{RawField, RawMessage};

/// `{0: the version, 1}`, from a client that can ask for several, at each entry.
pub const OPEN_MANY_REQUEST: u32 = 0x0FA1_FF0A;

/// `{0: the most boxes one request opens}`, the answer while the feature is on; there is none
/// while it is off.
pub const OPEN_MANY: u32 = 0x0FA1_FF0B;

/// `{0: the box's item id, 1: the rule kind of an open's `Upgrade`, 2: how many, 3: 1 to stop after
/// the first rare}`, a request to open several.
pub const OPEN_BOXES: u32 = 0x0FA1_FF0C;

/// `{0: the box's item id, 1: how many opened}`, the last message of each [`OPEN_BOXES`].
pub const BOXES_OPENED: u32 = 0x0FA1_FF0D;

/// The most boxes one request opens.
pub const MOST_BOXES: u32 = 100;

/// What an [`OPEN_BOXES`] asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenBoxes {
    /// The box's item id.
    pub item: i64,
    /// The rule its opens go by.
    pub kind: i64,
    /// How many to open, 1 to [`MOST_BOXES`].
    pub count: u32,
    /// Whether it stops after the first rare.
    pub until_rare: bool,
}

/// The answer to `message`, an [`OPEN_MANY_REQUEST`]; `None` for another version than this server
/// speaks.
pub fn open_many_answer(message: &RawMessage) -> Option<RawMessage> {
    (int(message, 0) == Some(1)).then(|| RawMessage {
        type_id: OPEN_MANY,
        fields: vec![RawField::int(0, i64::from(MOST_BOXES))],
    })
}

/// What `message`, an [`OPEN_BOXES`], asks for, its count held to [`MOST_BOXES`]; the item id alone
/// for one that asks for no box. The wire leaves out a field that is 0, so an absent kind is 0.
pub fn open_boxes(message: &RawMessage) -> Result<OpenBoxes, i64> {
    let item = int(message, 0).unwrap_or(0);
    let count = int(message, 2).unwrap_or(0).min(i64::from(MOST_BOXES));
    let count = u32::try_from(count).ok().filter(|count| *count > 0);
    let kind = match message.field(1) {
        Some(_) => int(message, 1),
        None => Some(0),
    };
    let (count, kind) = count.zip(kind).ok_or(item)?;
    Ok(OpenBoxes {
        item,
        kind,
        count,
        until_rare: int(message, 3) == Some(1),
    })
}

/// The [`BOXES_OPENED`] of `opened` of the box `item`.
pub fn boxes_opened(item: i64, opened: u32) -> RawMessage {
    RawMessage {
        type_id: BOXES_OPENED,
        fields: vec![RawField::int(0, item), RawField::int(1, i64::from(opened))],
    }
}

fn int(message: &RawMessage, field: u32) -> Option<i64> {
    let value = message.field(field)?.value.as_int()?;
    i64::try_from(value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(type_id: u32, values: &[i64]) -> RawMessage {
        let fields = (0..)
            .zip(values)
            .map(|(at, value)| RawField::int(at, *value));
        RawMessage {
            type_id,
            fields: fields.collect(),
        }
    }

    #[test]
    fn requests_are_read_and_held_to_the_most() {
        let answer = open_many_answer(&message(OPEN_MANY_REQUEST, &[1])).unwrap();
        assert_eq!((answer.type_id, int(&answer, 0)), (OPEN_MANY, Some(100)));
        assert_eq!(open_many_answer(&message(OPEN_MANY_REQUEST, &[2])), None);

        let read = |values: &[i64]| open_boxes(&message(OPEN_BOXES, values));
        let asked = OpenBoxes {
            item: 7,
            kind: 1,
            count: 35,
            until_rare: true,
        };
        assert_eq!(read(&[7, 1, 35, 1]), Ok(asked));
        assert_eq!(read(&[7, 1, 5_000, 0]).unwrap().count, MOST_BOXES);
        assert_eq!(read(&[7, 1, 0, 0]), Err(7));
        assert_eq!(read(&[7, 1, -3, 0]), Err(7));
        assert_eq!(read(&[7]), Err(7));

        let free = RawMessage {
            type_id: OPEN_BOXES,
            fields: vec![RawField::int(0, 7), RawField::int(2, 10)],
        };
        let asked = OpenBoxes {
            item: 7,
            kind: 0,
            count: 10,
            until_rare: false,
        };
        assert_eq!(open_boxes(&free), Ok(asked));
    }
}
