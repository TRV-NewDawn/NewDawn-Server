//! The map of links between accounts: `watch.links`. The characters of a player of the Network count as one, by the
//! first of them.

use serde::{Deserialize, Serialize};

use crate::results::AccountLabel;
use crate::types::AccountRef;

/// Most accounts on one map.
pub const LINKED_ACCOUNTS_MAX: usize = 60;

/// Parameters of `watch.links`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchLinksParams {
    /// Only what is within two steps of this account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountRef>,
}

/// What links two accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    /// They logged in from the same address; `count` says from how many.
    Address,
    /// `from` invited `to`.
    Invite,
    /// `from` gave `to` something for nothing in a trade; `count` says how often.
    Gifts,
    /// They played on the same PC; `count` says on how many.
    Pc,
}

/// A link of two accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountLink {
    /// The first account's id.
    pub from: u64,
    /// The second one's.
    pub to: u64,
    /// What links them.
    pub kind: LinkKind,
    /// How often.
    pub count: u32,
}

/// An account on the map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedAccount {
    /// Its id and name.
    pub account: AccountLabel,
    /// Whether a ban is in force.
    pub banned: bool,
}

/// Result of `watch.links`; never an address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkMap {
    /// The accounts.
    pub accounts: Vec<LinkedAccount>,
    /// Their links.
    pub links: Vec<AccountLink>,
    /// How many linked accounts found no room.
    pub left_out: u32,
    /// How many addresses were passed over, because more than `address_accounts_max` players used them.
    pub crowded: u32,
    /// Most players who may share an address for it to count.
    pub address_accounts_max: u32,
    /// How many trades one way make a link.
    pub gifts_min: u32,
    /// How many days of trades were looked at.
    pub gift_days: u32,
}
