//! How many blocks each player placed and broke in a club's world, for the club log: a builder
//! changes many in a row, so they are counted for a while and logged together.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use libretrv_store::AccountId;

use super::Instance;
use crate::clubs::{ClubId, LogEntry, LogKind};

/// The blocks a club's world's players changed since they were last taken.
#[derive(Debug, Default)]
pub(crate) struct ClubBlocks {
    /// How many, by the player, what was done, and the name key of an object's item, empty for
    /// plain blocks.
    counts: BTreeMap<(AccountId, LogKind, String), i64>,
    /// When they were first looked at.
    since: Option<Instant>,
}

impl Instance {
    /// `by` placed `count` blocks in this club's world; nothing in any other world.
    pub(crate) fn club_blocks_placed(&mut self, by: AccountId, count: usize) {
        self.count_club_blocks(by, LogKind::BlocksPlaced, "", count);
    }

    /// `by` broke a block in this club's world; nothing in any other world.
    pub(crate) fn club_block_broken(&mut self, by: AccountId) {
        self.count_club_blocks(by, LogKind::BlocksDestroyed, "", 1);
    }

    /// `by` placed an object of the prefab `path` in this club's world; nothing in any other world.
    pub(crate) fn club_object_placed(&mut self, by: AccountId, path: &str) {
        let kinds = [LogKind::SpecialBlockCreated, LogKind::BlocksPlaced];
        self.count_club_object(by, kinds, path);
    }

    /// `by` took the object of the prefab `path` away in this club's world; nothing in any other
    /// world.
    pub(crate) fn club_object_taken(&mut self, by: AccountId, path: &str) {
        let kinds = [LogKind::SpecialBlockDestroyed, LogKind::BlocksDestroyed];
        self.count_club_object(by, kinds, path);
    }

    /// Counts an object as the first of the kinds, whose line needs a name, or the other without one.
    fn count_club_object(&mut self, by: AccountId, [named, plain]: [LogKind; 2], path: &str) {
        let content = std::sync::Arc::clone(&self.content);
        let item = content.objects.placing(path);
        let item = item.and_then(|object| content.items.get(&object.item));
        match item.filter(|item| !item.name_key.is_empty()) {
            Some(item) => self.count_club_blocks(by, named, &item.name_key, 1),
            None => self.count_club_blocks(by, plain, "", 1),
        }
    }

    fn count_club_blocks(&mut self, by: AccountId, kind: LogKind, name: &str, count: usize) {
        if count == 0 || !self.keeps_club_garden() {
            return;
        }
        let key = (by, kind, name.to_owned());
        let held = self.club_blocks.counts.entry(key).or_default();
        *held = held.saturating_add(i64::try_from(count).unwrap_or(i64::MAX));
    }

    /// The log entries of the blocks counted here, a player's most of one first, their time the
    /// host's, and the club: once they waited for `wait` at `now`, or at once when no player is
    /// left.
    pub(crate) fn take_club_blocks(
        &mut self,
        now: Instant,
        wait: Duration,
    ) -> Option<(ClubId, Vec<LogEntry>)> {
        if self.club_blocks.counts.is_empty() {
            return None;
        }
        let club = self.club()?;
        let since = *self.club_blocks.since.get_or_insert(now);
        if self.player_count() > 0 && now.saturating_duration_since(since) < wait {
            return None;
        }
        let taken = std::mem::take(&mut self.club_blocks);
        let mut counts: Vec<_> = taken.counts.into_iter().collect();
        counts.sort_by_key(|((by, kind, _), count)| (*by, Reverse(*kind), Reverse(*count)));
        let entry = |((by, kind, name), count): ((AccountId, LogKind, String), i64)| {
            kind.at(0).by(by).count(count).text(name)
        };
        Some((club, counts.into_iter().map(entry).collect()))
    }
}
