//! Battle Block: each class's own store of blows it lives through. A hit that would kill takes
//! exactly one and leaves the player at 1 health, before the death save is looked at: every
//! recorded save was of a class with none left. The most a class holds is its stat 44
//! ([`crate::stats::ARMOR`]). The client shows none in PvP worlds and on Geode, so none is taken
//! there. A blow another player deals takes none either, a choice, since none was recorded.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;

use crate::class::ClassId;
use crate::converters::MINIGAME_WORLD_TYPE;
use crate::events::SessionId;
use crate::instance::Player;
use crate::registry::Registry;
use crate::stats::{ARMOR, DISCOVERY_WORLD_TYPE};

/// What a hit took of a player's Battle Block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Blocked {
    /// What its class has left.
    pub left: i64,
    /// Whether its health moved.
    pub hurt: bool,
}

/// Whether worlds of `world_type` use Battle Block.
pub(crate) fn used_in(world_type: i64) -> bool {
    ![MINIGAME_WORLD_TYPE, DISCOVERY_WORLD_TYPE].contains(&world_type)
}

impl Player {
    /// Takes one block of its class; what is left, or `None` when it had none.
    pub(crate) fn spend_block(&mut self) -> Option<i64> {
        let held = self
            .battle_blocks
            .get_mut(&self.class)
            .filter(|held| **held > 0)?;
        *held -= 1;
        self.blocks_moved = true;
        Some(*held)
    }
}

impl Registry {
    /// Whether Battle Block is on.
    #[must_use]
    pub fn battle_block(&self) -> bool {
        self.content().battle_block_on.load(Ordering::Relaxed)
    }

    /// The Battle Block of `session`'s player by class; none out of a world.
    #[must_use]
    pub fn blocks(&self, session: SessionId) -> BTreeMap<ClassId, i64> {
        let player = self.player(session);
        player.map_or_else(BTreeMap::new, |player| player.battle_blocks.clone())
    }

    /// The Battle Block using the item `item` gives.
    #[must_use]
    pub fn block_given(&self, item: &str) -> Option<i64> {
        let content = self.content();
        let spawns = &content.items.get(item)?.spawns;
        (spawns.iter()).find_map(|path| content.prefabs.get(path)?.battle_block.as_deref().copied())
    }

    /// The active class of `session`'s player and what `given` more brings its Battle Block to,
    /// up to its most; `None` when it is there already.
    #[must_use]
    pub fn block_after(&self, session: SessionId, given: i64) -> Option<(ClassId, i64)> {
        let player = self.player(session)?;
        let held = player
            .battle_blocks
            .get(&player.class)
            .copied()
            .unwrap_or(0);
        let most = player.stats.value(ARMOR as usize) as i64;
        let after = held.saturating_add(given).min(most);
        (after > held).then_some((player.class, after))
    }

    /// Sets the Battle Block of `session`'s player's `class`.
    pub fn set_block(&mut self, session: SessionId, class: ClassId, left: i64) {
        if let Some(player) = self.player_mut(session) {
            player.battle_blocks.insert(class, left);
        }
    }

    /// The Battle Block of `session`'s player by class when hits took of it since the last call.
    pub fn blocks_to_keep(&mut self, session: SessionId) -> Option<BTreeMap<ClassId, i64>> {
        let player = self.player_mut(session)?;
        std::mem::take(&mut player.blocks_moved).then(|| player.battle_blocks.clone())
    }
}
