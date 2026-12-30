//! How fast a player's tool takes blocks away: what the client confirms broken is taken only when
//! the tool had the time to hit it that often.

use std::time::Instant;

use libretrv_store::WorldId;
use libretrv_world::SessionId;
use libretrv_world::wear::BlockTool;

use super::WorldHost;
use crate::signals::Kind;
use crate::world::build;

/// The hits a second the block tool and a mount's beam do (their 0x8A f9, 0.1 s).
const HITS_PER_SECOND: f64 = 10.0;
/// What a player earns over that, for a clock that runs a little fast.
const SLACK: f64 = 1.25;
/// The most hits kept, 3 s of them: what a slow connection holds back arrives at once.
const MOST: f64 = 30.0;

/// The hits a player may still do.
#[derive(Debug, Clone, Copy)]
pub(super) struct DigCredit {
    hits: f64,
    at: Option<Instant>,
}

impl DigCredit {
    pub(super) const FULL: Self = Self {
        hits: MOST,
        at: None,
    };

    /// Takes `hits` at `now`, or none of them when it has fewer.
    fn pay(&mut self, hits: u32, now: Instant) -> bool {
        if let Some(at) = self.at {
            let earned = now.saturating_duration_since(at).as_secs_f64() * HITS_PER_SECOND * SLACK;
            self.hits = (self.hits + earned).min(MOST);
        }
        self.at = Some(self.at.map_or(now, |at| at.max(now)));
        let pays = self.hits >= f64::from(hits);
        if pays {
            self.hits -= f64::from(hits);
        }
        pays
    }
}

impl WorldHost {
    /// The Mining of `session`'s player now, its gear and effects included.
    pub(super) fn mining(&self, session: SessionId) -> f32 {
        let own = self.registry.stats(session);
        let base = || self.entry.players().stats().0[build::MINING_STAT];
        own.map_or_else(base, |stats| stats.value(build::MINING_STAT))
    }

    /// The block tool in the hands of `session`'s player.
    pub(super) fn block_tool(&self, session: SessionId) -> BlockTool {
        BlockTool {
            damage: build::hit_damage(self.mining(session)),
            ..self.tool
        }
    }

    /// The hardest hit of what `session`'s player may dig with: the block tool, or the ridden
    /// mount's beam.
    fn hardest_hit(&self, session: SessionId) -> u32 {
        let mining = f64::from(self.mining(session));
        let attacks = self.entry.players().attacks();
        let launchers = self.members.get(&session).map(|member| &member.launchers);
        launchers
            .into_iter()
            .flatten()
            .filter_map(|held| attacks.dig(&held.path))
            .filter(|attack| attack.mining_factor.is_some())
            .map(|attack| attack.hit(mining))
            .fold(self.block_tool(session).damage, u32::max)
    }

    /// Whether `session`'s player had the time to break the block at `pos` by `now`, its hits
    /// paid. If not, the player gets the block back and the moderators are told.
    pub(super) fn dug(
        &mut self,
        world: WorldId,
        session: SessionId,
        pos: [i32; 3],
        now: Instant,
    ) -> bool {
        let tool = BlockTool {
            damage: self.hardest_hit(session),
            ..self.tool
        };
        let hits = self
            .registry
            .hits_left(session, build::block_pos(pos), tool);
        // Air, or a block that does not break: the edit's own answer.
        let Some(hits) = hits else {
            return true;
        };
        if self.pay_hits(session, hits, now) {
            return true;
        }
        self.count_desync("dig_put_back");
        self.show_cells(&[session], world, &[pos]);
        false
    }

    /// Takes `hits` from what `session`'s player may still do at `now`; too many are told to the
    /// moderators.
    pub(super) fn pay_hits(&mut self, session: SessionId, hits: u32, now: Instant) -> bool {
        let Some(member) = self.members.get_mut(&session) else {
            return false;
        };
        let pays = member.dig.pay(hits, now);
        if !pays {
            self.saw(session, Kind::Digging, None);
        }
        pays
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// A mount's laser hits by its own prefab: 480 with 1,200 Mining, where the block tool does 120.
    #[test]
    fn mount_laser_is_read_from_install() {
        let Some(root) = std::env::var_os("TRV_INSTALL") else {
            return eprintln!("TRV_INSTALL is not set: skipped");
        };
        let content = crate::world::tables::from_install(root.as_ref()).expect("the content");
        let path = "abilities/equipment/raptor_birdshadow_delete_block";
        let laser = content.attacks.dig(path).expect("the raptor's laser");
        assert_eq!((laser.power, laser.mining_factor), (300, Some(4.0)));
        assert_eq!(laser.hit(1_200.0), 480);
        assert!(content.attacks.get(path).is_none(), "no strike");
    }

    #[test]
    fn steady_digging_is_never_short() {
        let start = Instant::now();
        let mut credit = DigCredit::FULL;
        for hit in 0..2_000 {
            assert!(credit.pay(1, start + Duration::from_millis(100) * hit));
        }
    }

    #[test]
    fn what_was_held_back_is_taken_at_once() {
        let start = Instant::now();
        let mut credit = DigCredit::FULL;
        for hit in 0..300 {
            // The connection stalls for 2.5 s in every 5.
            let sent = 100 * hit;
            let stall = sent % 5_000 < 2_500;
            let came = if stall {
                sent - sent % 5_000 + 2_500
            } else {
                sent
            };
            assert!(credit.pay(1, start + Duration::from_millis(came)), "{hit}");
        }
    }

    #[test]
    fn faster_than_the_tool_runs_short() {
        let start = Instant::now();
        let mut credit = DigCredit::FULL;
        let paid = (0..1_000).filter(|hit| credit.pay(1, start + Duration::from_millis(10) * *hit));
        // 10 s of a hundred a second: the kept ones and what 10 s earn.
        let paid = paid.count();
        assert!((150..=156).contains(&paid), "{paid}");
    }
}
