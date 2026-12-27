//! LibreTRV's own messages about class revamps (`libretrv_content::revamp`), which the game's exe
//! knows nothing of. A client says at its login which revamps it knows, and only such a client is
//! ever sent the others. The type ids start at `0x5256_0000`, above every one the exe registers
//! (all below `0x1000_0000`).

use bytes::Bytes;

use crate::generated::exe_103_457::AuthSessionData;
use crate::limits::ParseLimits;
use crate::raw::{FieldsError, RawField, RawMessage, RawValue};
use crate::typed::{EnvelopePayload, Message};
use crate::wire::{Reader, put_varint, zigzag_decode, zigzag_encode};

/// The inner type of [`known`]'s `AUTH_SESSION_DATA`, `{0: a list of names}`.
pub const KNOWN: u32 = 0x5256_0001;

/// The most names one message is read for, and the longest a name may be, in bytes.
const MOST_NAMES: usize = 64;
const LONGEST_NAME: usize = 64;

/// The `AUTH_SESSION_DATA` a client sends once, after its `SD_LOGIN_FOLLOWUP` and before it joins a
/// world: the names of the revamps it knows (`libretrv_content::revamp::Revamp::name`). A server
/// that does not know the message leaves it unanswered.
#[must_use]
pub fn known<'a>(names: impl IntoIterator<Item = &'a str>) -> RawMessage {
    let names = names.into_iter();
    let names = names.map(|name| RawValue::Bytes(Bytes::copy_from_slice(name.as_bytes())));
    AuthSessionData {
        body: EnvelopePayload::from_fields(&[RawField::list(0, names.collect())]),
        inner_type: Some(KNOWN),
        ..AuthSessionData::default()
    }
    .to_raw()
}

/// The names in the body of a [`KNOWN`] message; those too long or past the most are left out.
pub fn read_known(body: &EnvelopePayload, limits: ParseLimits) -> Result<Vec<String>, FieldsError> {
    let fields = body.parse_with(limits)?;
    let names = fields.iter().find(|field| field.num == 0);
    let names = names.and_then(|field| field.value.as_list());
    let names = names.unwrap_or_default().iter().filter_map(|name| {
        let name = std::str::from_utf8(name.as_bytes()?).ok()?;
        (name.len() <= LONGEST_NAME).then(|| name.to_owned())
    });
    Ok(names.take(MOST_NAMES).collect())
}

/// Reads what a message of ours holds, each by its field number; `None` when one is missing or of
/// another form.
struct Held<'a>(&'a RawMessage);

impl Held<'_> {
    fn value(&self, num: u32) -> Option<&RawValue> {
        Some(&self.0.field(num)?.value)
    }

    fn uint<T: TryFrom<i128>>(&self, num: u32) -> Option<T> {
        T::try_from(self.value(num)?.as_int()?).ok()
    }

    fn seconds(&self, num: u32) -> Option<f64> {
        self.value(num)?.as_f64()
    }
}

/// The enemies a Final Technique's dash hit, sent on the world connection at its release: `{0: the
/// ninja's entity, 1: the list of theirs, 2: how many slashes through them are to come}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marked {
    pub ninja: u64,
    pub enemies: Vec<u64>,
    pub slashes: u32,
}

impl Marked {
    pub const TYPE_ID: u32 = 0x5256_0002;

    #[must_use]
    pub fn to_raw(&self) -> RawMessage {
        let enemies = self
            .enemies
            .iter()
            .map(|&enemy| RawField::uint(0, enemy).value);
        RawMessage {
            type_id: Self::TYPE_ID,
            fields: vec![
                RawField::uint(0, self.ninja),
                RawField::list(1, enemies.collect()),
                RawField::uint(2, u64::from(self.slashes)),
            ],
        }
    }

    /// Reads one; `None` for another message or one that lacks a field.
    #[must_use]
    pub fn from_raw(message: &RawMessage) -> Option<Self> {
        let held = Held((message.type_id == Self::TYPE_ID).then_some(message)?);
        let enemies = held.value(1)?.as_list()?.iter();
        let enemies = enemies.map(|enemy| u64::try_from(enemy.as_int()?).ok());
        Some(Self {
            ninja: held.uint(0)?,
            enemies: enemies.collect::<Option<_>>()?,
            slashes: held.uint(2)?,
        })
    }
}

/// One slash of a Final Technique, sent on the world connection as it comes: `{0: the ninja's
/// entity, 1: the enemy's it is for, 2: which slash, from 1, 3: of how many, 4: whether it is the
/// last on this enemy, 5: when it was due, on the world's clock in seconds, 6: from where to
/// where, six little-endian f32, 7: its hits}`. A hit is three varints: the zigzag of its enemy's
/// entity less that of the hit before it (0 at first), twice the damage plus 1 if critical, and
/// the health left.
#[derive(Clone, Debug, PartialEq)]
pub struct Slash {
    pub ninja: u64,
    /// The enemy in its middle.
    pub enemy: u64,
    pub number: u32,
    pub of: u32,
    /// Whether it is the last on its enemy, whose clone then stands under `to`.
    pub last: bool,
    pub at: f64,
    pub from: [f32; 3],
    pub to: [f32; 3],
    /// Its enemy's first, then those of whoever else was on its line. A hit that killed or
    /// provoked, or on a player, is not among them: it comes after, as any other hit does.
    pub hits: Vec<SlashHit>,
}

/// One hit of a [`Slash`], on a creature that lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlashHit {
    pub enemy: u64,
    pub amount: u64,
    pub critical: bool,
    /// The health the hit left.
    pub health: u64,
}

impl SlashHit {
    fn write(hits: &[Self]) -> Vec<u8> {
        let (mut out, mut before) = (Vec::new(), 0u64);
        for hit in hits {
            let step = hit.enemy.wrapping_sub(before).cast_signed();
            put_varint(&mut out, zigzag_encode(step));
            put_varint(&mut out, hit.amount << 1 | u64::from(hit.critical));
            put_varint(&mut out, hit.health);
            before = hit.enemy;
        }
        out
    }

    fn read(bytes: &[u8]) -> Option<Vec<Self>> {
        let (mut reader, mut before) = (Reader::new(bytes), 0u64);
        let mut hits = Vec::new();
        while !reader.is_empty() {
            let step = zigzag_decode(reader.read_varint().ok()?);
            before = before.wrapping_add_signed(step);
            let amount = reader.read_varint().ok()?;
            hits.push(Self {
                enemy: before,
                amount: amount >> 1,
                critical: amount & 1 != 0,
                health: reader.read_varint().ok()?,
            });
        }
        Some(hits)
    }
}

impl Slash {
    pub const TYPE_ID: u32 = 0x5256_0003;

    #[must_use]
    pub fn to_raw(&self) -> RawMessage {
        let line = self.from.iter().chain(&self.to);
        let line: Vec<u8> = line.flat_map(|axis| axis.to_le_bytes()).collect();
        RawMessage {
            type_id: Self::TYPE_ID,
            fields: vec![
                RawField::uint(0, self.ninja),
                RawField::uint(1, self.enemy),
                RawField::uint(2, u64::from(self.number)),
                RawField::uint(3, u64::from(self.of)),
                RawField::uint(4, u64::from(self.last)),
                RawField::f64(5, self.at),
                RawField::bytes(6, line),
                RawField::bytes(7, SlashHit::write(&self.hits)),
            ],
        }
    }

    /// Reads one; `None` for another message or one that lacks a field.
    #[must_use]
    pub fn from_raw(message: &RawMessage) -> Option<Self> {
        let held = Held((message.type_id == Self::TYPE_ID).then_some(message)?);
        let line = held.value(6)?.as_bytes()?;
        let (axes, []) = line.as_chunks::<4>() else {
            return None;
        };
        let axes: Vec<f32> = axes.iter().map(|axis| f32::from_le_bytes(*axis)).collect();
        let [a, b, c, d, e, f] = axes[..] else {
            return None;
        };
        Some(Self {
            ninja: held.uint(0)?,
            enemy: held.uint(1)?,
            number: held.uint(2)?,
            of: held.uint(3)?,
            last: held.uint::<u8>(4)? != 0,
            at: held.seconds(5)?,
            from: [a, b, c],
            to: [d, e, f],
            hits: SlashHit::read(held.value(7)?.as_bytes()?)?,
        })
    }
}

/// How many stacks of the ramp a ninja has on an enemy now, sent to its own player alone on the
/// world connection: `{0: the ninja's entity, 1: the enemy's, 2: the stacks, 0 for none any more,
/// 3: when they go unless another comes, on the world's clock in seconds, left out with none}`.
#[derive(Clone, Debug, PartialEq)]
pub struct Ramp {
    pub ninja: u64,
    pub enemy: u64,
    pub stacks: u32,
    pub until: Option<f64>,
}

impl Ramp {
    pub const TYPE_ID: u32 = 0x5256_0004;

    #[must_use]
    pub fn to_raw(&self) -> RawMessage {
        let mut fields = vec![
            RawField::uint(0, self.ninja),
            RawField::uint(1, self.enemy),
            RawField::uint(2, u64::from(self.stacks)),
        ];
        fields.extend(self.until.map(|until| RawField::f64(3, until)));
        RawMessage {
            type_id: Self::TYPE_ID,
            fields,
        }
    }

    /// Reads one; `None` for another message or one that lacks a field.
    #[must_use]
    pub fn from_raw(message: &RawMessage) -> Option<Self> {
        let held = Held((message.type_id == Self::TYPE_ID).then_some(message)?);
        Some(Self {
            ninja: held.uint(0)?,
            enemy: held.uint(1)?,
            stacks: held.uint(2)?,
            until: held.seconds(3),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The message as the client contract has it, byte for byte.
    #[test]
    fn known_goes_as_the_contract_says() {
        let message = known(["revamp:neonninja:1"]);
        let mut wire = vec![0x0E, 0x17, 0x1F, 0x01, 0x06, 0x12];
        let bytes = message.encode().unwrap();
        wire.extend_from_slice(b"revamp:neonninja:1");
        wire.extend_from_slice(&[0x0F, 0x13, 0x81, 0x80, 0xD8, 0x92, 0x05, 0x0F]);
        assert_eq!(bytes[4..8], AuthSessionData::TYPE_ID.to_le_bytes());
        assert_eq!(bytes[8..], wire, "{:02x?}", &bytes[8..]);
        let read = RawMessage::parse(bytes.clone());
        let read = AuthSessionData::from_raw(&read.unwrap()).unwrap();
        assert_eq!(read.inner_type, Some(KNOWN));
        let names = read_known(&read.body, ParseLimits::default()).unwrap();
        assert_eq!(names, ["revamp:neonninja:1"]);
    }

    #[test]
    fn names_past_the_bounds_are_left_out() {
        let read = |fields: &[RawField]| {
            read_known(
                &EnvelopePayload::from_fields(fields),
                ParseLimits::default(),
            )
            .unwrap()
        };
        let name = |name: &str| RawValue::Bytes(Bytes::copy_from_slice(name.as_bytes()));
        assert!(read(&[]).is_empty() && read(&[RawField::text(0, "revamp")]).is_empty());
        let long = "x".repeat(LONGEST_NAME + 1);
        let odd = [
            name(&long),
            RawValue::One,
            name("a"),
            RawValue::Bytes(Bytes::from_static(&[0xFF])),
        ];
        assert_eq!(read(&[RawField::list(0, odd.to_vec())]), ["a"]);
        let many = vec![name("a"); MOST_NAMES + 9];
        assert_eq!(read(&[RawField::list(0, many)]).len(), MOST_NAMES);
    }

    #[test]
    fn world_messages_read_as_written() {
        let again = |message: RawMessage| RawMessage::parse(message.encode().unwrap()).unwrap();
        let marked = Marked {
            ninja: 41,
            enemies: vec![1, 70_000, 0],
            slashes: 15,
        };
        let slash = Slash {
            ninja: 41,
            enemy: 70_000,
            number: 1,
            of: 15,
            last: true,
            at: 12.25,
            from: [1.5, -2.0, 3.0],
            to: [4.0, 5.0, -6.5],
            hits: [
                (70_000, 1_234_567, true),
                (69_990, 0, false),
                (u64::MAX, 7, false),
            ]
            .map(|(enemy, amount, critical)| SlashHit {
                enemy,
                amount,
                critical,
                health: 22_200_000,
            })
            .into(),
        };
        assert_eq!(
            Marked::from_raw(&again(marked.to_raw())),
            Some(marked.clone())
        );
        assert_eq!(Slash::from_raw(&again(slash.to_raw())), Some(slash.clone()));
        for until in [Some(4.5), None] {
            let ramp = Ramp {
                ninja: 41,
                enemy: 7,
                stacks: until.map_or(0, |_| 5),
                until,
            };
            assert_eq!(Ramp::from_raw(&again(ramp.to_raw())), Some(ramp));
        }
        assert_eq!(Slash::from_raw(&marked.to_raw()), None);
        let mut cut = slash.to_raw();
        cut.fields.pop();
        assert_eq!(Slash::from_raw(&cut), None);
    }
}
