//! Clubs bought in the club window, four messages of New Dawn's own on the world connection. A
//! client asks what a club costs, whether it may have a name, and for the club. It never says a
//! price or what it holds: the server alone knows both (`crate::clubs::buy`).

use libretrv_codec::{RawField, RawMessage};
use libretrv_world::clubs::{ClubPrices, ClubRefusal, ClubType};

/// `{0: 1}`, from a client that can buy clubs, at each entry.
pub const CLUB_PRICES_REQUEST: u32 = 0x0FA1_FF15;

/// `{0: a club's price in flux, 1: a vault club's}`, the answer.
pub const CLUB_PRICES: u32 = 0x0FA1_FF16;

/// `{0: 1, 1: the kind of club, 2: its name, 3: 1 to only ask whether it may be made}`.
pub const CLUB_ORDER: u32 = 0x0FA1_FF17;

/// `{0: the kind, 1: the name, 2: 1 if it was only asked, 3: a [`ClubAnswer`]}`, to each order.
pub const CLUB_ANSWER: u32 = 0x0FA1_FF18;

/// The longest name an order may have, in bytes: the window takes 30. The club rules judge what
/// is shorter.
const NAME_BYTES: usize = 64;

/// An order for a club.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClubOrder {
    /// What kind of club.
    pub kind: ClubType,
    /// Its name as typed.
    pub name: String,
    /// The client only asks whether the club may be made.
    pub only_asks: bool,
}

/// What an order came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClubAnswer {
    /// The club is made, or may be if it was only asked.
    Fine,
    /// The name breaks the rules.
    BadName,
    /// Another club has the name.
    NameTaken,
    /// The player has as many clubs as it may.
    TooManyClubs,
    /// The player's last club needs a primary club first.
    NeedPrimary,
    /// The player holds less flux than the price.
    NoFlux,
    /// It did not work. Nothing was taken.
    Failed,
    /// It came too soon after another order. Nothing was done.
    TooSoon,
}

impl From<ClubRefusal> for ClubAnswer {
    fn from(refusal: ClubRefusal) -> Self {
        match refusal {
            ClubRefusal::BadName => Self::BadName,
            ClubRefusal::NameTaken => Self::NameTaken,
            ClubRefusal::TooManyClubs => Self::TooManyClubs,
            ClubRefusal::NeedPrimary => Self::NeedPrimary,
            _ => Self::Failed,
        }
    }
}

/// Whether `message`, a [`CLUB_PRICES_REQUEST`], is of the version this server speaks.
pub fn club_prices_request(message: &RawMessage) -> bool {
    message.field(0).and_then(|field| field.value.as_int()) == Some(1)
}

/// What clubs cost.
pub fn club_prices(prices: ClubPrices) -> RawMessage {
    RawMessage {
        type_id: CLUB_PRICES,
        fields: vec![
            RawField::int(0, prices.club.into()),
            RawField::int(1, prices.vault.into()),
        ],
    }
}

/// The order of `message`, a [`CLUB_ORDER`]; `None` for another version, a kind that is none or a
/// name that is no text or far too long. The client leaves out a field that is 0 or empty. Any
/// other field is paid no attention to.
pub fn club_order(message: &RawMessage) -> Option<ClubOrder> {
    let int = |number| {
        let field = message.field(number);
        field.map_or(Some(0), |field| field.value.as_int())
    };
    if int(0) != Some(1) {
        return None;
    }
    let kind = ClubType::from_value(i64::try_from(int(1)?).ok()?)?;
    let name = match message.field(2) {
        Some(field) => &field.value.as_bytes()?[..],
        None => &[],
    };
    if name.len() > NAME_BYTES {
        return None;
    }
    Some(ClubOrder {
        kind,
        name: std::str::from_utf8(name).ok()?.to_owned(),
        only_asks: int(3) == Some(1),
    })
}

/// The answer to `order`.
pub fn club_answer(order: &ClubOrder, answer: ClubAnswer) -> RawMessage {
    let code = match answer {
        ClubAnswer::Fine => 0,
        ClubAnswer::BadName => 1,
        ClubAnswer::NameTaken => 2,
        ClubAnswer::TooManyClubs => 3,
        ClubAnswer::NeedPrimary => 4,
        ClubAnswer::NoFlux => 5,
        ClubAnswer::Failed => 6,
        ClubAnswer::TooSoon => 7,
    };
    RawMessage {
        type_id: CLUB_ANSWER,
        fields: vec![
            RawField::int(0, order.kind.value().into()),
            RawField::text(1, &order.name),
            RawField::int(2, order.only_asks.into()),
            RawField::int(3, code),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(fields: Vec<RawField>) -> Option<ClubOrder> {
        club_order(&RawMessage {
            type_id: CLUB_ORDER,
            fields,
        })
    }

    fn of(version: i64, kind: i64, name: &str) -> Vec<RawField> {
        vec![
            RawField::int(0, version),
            RawField::int(1, kind),
            RawField::text(2, name),
        ]
    }

    #[test]
    fn reads_kind_and_name_alone() {
        let wanted = ClubOrder {
            kind: ClubType::Storage,
            name: "Zq Vault".to_owned(),
            only_asks: false,
        };
        assert_eq!(order(of(1, 1, "Zq Vault")), Some(wanted.clone()));
        // A price or a balance a changed client adds is nothing the order can hold.
        let mut lies = of(1, 1, "Zq Vault");
        lies.extend([RawField::int(4, 0), RawField::int(5, 9_999_999)]);
        assert_eq!(order(lies), Some(wanted));

        for (version, kind) in [(2, 0), (1, 2), (1, -1), (1, 256)] {
            assert_eq!(order(of(version, kind, "Zq")), None);
        }
        assert_eq!(order(of(1, 0, &"z".repeat(65))), None);
        let named = vec![RawField::int(0, 1), RawField::text(2, "Zq")];
        let club = order(named).unwrap();
        assert_eq!((club.kind, club.only_asks), (ClubType::World, false));
        let bare = order(vec![RawField::int(0, 1)]).unwrap();
        assert_eq!(bare.name, "");
    }

    #[test]
    fn answers_name_the_order() {
        let order = order(of(1, 0, "Zq Crew")).unwrap();
        let answer = club_answer(&order, ClubAnswer::NoFlux);
        let int = |number| answer.field(number).unwrap().value.as_int();
        assert_eq!((int(0), int(2), int(3)), (Some(0), Some(0), Some(5)));
        let name = answer.field(1).unwrap().value.as_bytes().unwrap();
        assert_eq!(&name[..], b"Zq Crew");
    }
}
