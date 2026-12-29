//! What the store keeps of the players' Battle Block (`libretrv_world::battle_block`), and what the
//! Battle Block Battery sells of it: its flasks are used at once, none goes to the bag.

use std::collections::BTreeMap;

use libretrv_store::{AccountId, Store};
use libretrv_world::{ClassId, SessionId};
use tracing::warn;

use super::{Delivery, WorldHost};
use crate::protocol;
use crate::world::content::Product;

/// The profile `extra` key of an account's Battle Block by class wire number.
pub(super) const BLOCKS_KEY: &str = "battle_block";

/// A refill bought: the class, what it has after it, and the row to keep.
pub(super) struct Refill {
    class: ClassId,
    left: i64,
    pub(super) kept: serde_json::Value,
}

impl WorldHost {
    /// The Battle Block the store keeps of `account`'s classes.
    pub(super) fn stored_blocks(
        &self,
        store: &mut Store,
        account: AccountId,
    ) -> BTreeMap<ClassId, i64> {
        let kept: BTreeMap<i64, i64> = self.stored_extra(store, account, BLOCKS_KEY);
        (kept.into_iter())
            .filter_map(|(wire, left)| Some((self.classes.class(wire)?, left)))
            .collect()
    }

    /// The Battle Block of `session`'s player by class wire number; none while it is off.
    pub(super) fn wire_blocks(&self, session: SessionId) -> BTreeMap<i64, i64> {
        if !self.registry.battle_block() {
            return BTreeMap::new();
        }
        self.by_wire(self.registry.blocks(session))
    }

    fn by_wire(&self, blocks: BTreeMap<ClassId, i64>) -> BTreeMap<i64, i64> {
        (blocks.into_iter())
            .filter_map(|(class, left)| Some((self.classes.wire(class)?, left)))
            .collect()
    }

    /// Keeps the Battle Block of every player that hits took some of.
    pub(super) fn keep_blocks(&mut self, store: &mut Store) {
        let sessions: Vec<(SessionId, AccountId)> = (self.members.iter())
            .map(|(session, member)| (*session, member.account))
            .collect();
        for (session, account) in sessions {
            let Some(blocks) = self.registry.blocks_to_keep(session) else {
                continue;
            };
            let blocks = serde_json::json!(self.by_wire(blocks));
            let kept = store
                .profile()
                .set_extras(account, &[(BLOCKS_KEY, &blocks)]);
            if let Err(error) = kept {
                warn!(%error, "a player's Battle Block was not stored");
            }
        }
    }

    /// What the flask `item` does to the Battle Block of `session`'s player: `None` when it is no
    /// such flask, `Some(None)` when it gives nothing, off or full.
    pub(super) fn refill(&self, session: SessionId, item: &str) -> Option<Option<Refill>> {
        let given = self.registry.block_given(item)?;
        if !self.registry.battle_block() {
            return Some(None);
        }
        Some(
            (self.registry.block_after(session, given)).map(|(class, left)| {
                let mut blocks = self.registry.blocks(session);
                blocks.insert(class, left);
                let kept = serde_json::json!(self.by_wire(blocks));
                Refill { class, left, kept }
            }),
        )
    }

    /// The first flask of `product` that refills ([`WorldHost::refill`]).
    pub(super) fn refill_of(&self, session: SessionId, product: &Product) -> Option<Refill> {
        (product.grants.iter()).find_map(|(_, item, _)| self.refill(session, item)?)
    }

    /// `refill`, stored, takes effect for `session`'s player.
    pub(super) fn refilled(&mut self, session: SessionId, refill: &Refill) {
        self.registry.set_block(session, refill.class, refill.left);
        let Some(member) = self.members.get(&session) else {
            return;
        };
        let told = protocol::set_armor_local(member.entity.0, refill.left);
        self.deliver_frame(session, vec![told], Delivery::Reliable);
    }
}
