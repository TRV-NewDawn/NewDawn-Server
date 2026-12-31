//! The players' queue for a match (data/minigames.yaml's `pvp.queue`), with the feature
//! `pvp_queue`: the match card's "Play again" and the welcome screen's button put a player in it, a
//! second press takes it out.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use libretrv_admin::Feature;
use libretrv_codec::RawMessage;
use libretrv_store::AccountId;
use tracing::info;

use crate::net::lock;
use crate::protocol::pvp_queue as wire;
use crate::server::Shared;

/// How often the queue is looked at.
const TICK: Duration = Duration::from_secs(1);

/// The queued players, the first first.
#[derive(Debug, Default)]
pub(crate) struct PvpQueue(Mutex<Vec<(AccountId, Instant)>>);

impl PvpQueue {
    /// Puts `account` in at `now`, or takes it out; whether it is in.
    fn turn(&self, account: AccountId, now: Instant) -> bool {
        if self.leave(account) {
            return false;
        }
        lock(&self.0).push((account, now));
        true
    }

    /// Takes `account` out; whether it was in.
    fn leave(&self, account: AccountId) -> bool {
        let mut queued = lock(&self.0);
        let before = queued.len();
        queued.retain(|(other, _)| *other != account);
        queued.len() < before
    }

    /// The players whose match opens at `now`: `size` at once, `least` or more once the first
    /// waited `after`; none else.
    fn ready(&self, now: Instant, size: usize, least: usize, after: Duration) -> Vec<AccountId> {
        let mut queued = lock(&self.0);
        let waited = |&(_, since): &(AccountId, Instant)| now.duration_since(since) >= after;
        let due =
            queued.len() >= size || (queued.len() >= least && queued.first().is_some_and(waited));
        if !due {
            return Vec::new();
        }
        let taken = queued.len().min(size);
        queued.drain(..taken).map(|(account, _)| account).collect()
    }
}

/// `RequestPVPSession` or `RequestBomberRoyaleSession` of `account`'s player, `own` its entity: its
/// answer; none while nobody may queue.
pub(crate) fn asked(shared: &Shared, account: AccountId, own: u64) -> Vec<RawMessage> {
    if shared.minigames.is_none() || !shared.feature_on(Feature::PvpQueue) {
        return Vec::new();
    }
    if crate::delves::public::pvp_refused(shared, account, None) {
        return Vec::new();
    }
    let queued = shared.pvp_queue.turn(account, Instant::now());
    info!(%account, queued, "the match queue");
    wire::turned(own, queued)
}

/// The flag of `account`'s player, `own` its entity, on its arrival in a world.
pub(crate) fn entered(shared: &Shared, account: AccountId, own: u64) -> Option<RawMessage> {
    let queued = (lock(&shared.pvp_queue.0).iter()).any(|(other, _)| *other == account);
    queued.then(|| wire::flag(own, true)).flatten()
}

/// `session`'s player logged out: out of the queue.
pub(crate) fn logged_out(shared: &Shared, session: &crate::sessions::Session) {
    shared.pvp_queue.leave(session.account.id);
}

/// Opens the matches of the queue until trvd shuts down.
pub(crate) fn serve(shared: &Arc<Shared>) {
    let served = Arc::clone(shared);
    shared.tracker.spawn(async move {
        let mut every = tokio::time::interval(TICK);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = served.shutdown.cancelled() => return,
                _ = every.tick() => {}
            }
            open_match(&served).await;
        }
    });
}

async fn open_match(shared: &Arc<Shared>) {
    let Some(minigames) = &shared.minigames else {
        return;
    };
    let data = &minigames.data.pvp;
    let after = Duration::from_secs_f64(data.queue.after_s.max(0.0));
    let now = Instant::now();
    let players = (shared.pvp_queue).ready(now, data.queue.size, data.min_players, after);
    let modes = data.queue_modes(players.len(), shared.feature_on(Feature::CaptureFlag));
    let Some(mode) = pick(&modes) else {
        return;
    };
    let maps = data.modes[*mode].maps.iter();
    let maps: Vec<_> = maps
        .filter(|map| minigames.pvp_map(map).is_some())
        .collect();
    let map = pick(&maps).map_or(&data.map, |map| *map).clone();
    crate::travel::queued_match(shared, mode, map, &players).await;
}

/// One of `from`, by chance.
pub(crate) fn pick<T>(from: &[T]) -> Option<&T> {
    let mut bytes = [0; 8];
    // With no randomness to be had, the first.
    let _ = crate::token::fill_random(&mut bytes);
    let many = u64::try_from(from.len()).ok().filter(|&many| many > 0)?;
    from.get(usize::try_from(u64::from_le_bytes(bytes) % many).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::content::MinigamesData;

    #[test]
    fn a_match_opens_when_full_or_waited_for() {
        let queue = PvpQueue::default();
        let start = Instant::now();
        let after = Duration::from_secs(20);
        let ready = |seconds| queue.ready(start + Duration::from_secs(seconds), 3, 2, after);
        assert!(queue.turn(AccountId(1), start));
        assert!(ready(60).is_empty(), "nobody plays alone");
        assert!(queue.turn(AccountId(2), start + Duration::from_secs(60)));
        assert_eq!(ready(60), [AccountId(1), AccountId(2)]);
        for account in 1..=4 {
            assert!(queue.turn(AccountId(account), start));
        }
        assert!(!queue.turn(AccountId(2), start), "a second press leaves");
        assert_eq!(ready(0), [1, 3, 4].map(AccountId));
        assert!(ready(60).is_empty());
    }

    #[test]
    fn every_number_of_players_has_a_mode() {
        let data = &MinigamesData::builtin().pvp;
        for players in data.min_players..=data.queue.size {
            assert!(!data.queue_modes(players, false).is_empty(), "{players}");
        }
        assert_eq!(data.queue_modes(2, true), ["dm_2", "teamdm_3v3"]);
        assert_eq!(data.queue_modes(9, false), ["dm_10", "teamdm_5v5"]);
        let flags = ["ctf_5v5", "dm_10", "teamdm_5v5"];
        assert_eq!(data.queue_modes(9, true), flags);
    }
}
