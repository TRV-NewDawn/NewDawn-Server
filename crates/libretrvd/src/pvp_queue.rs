//! The public queue for PvP matches (data/minigames.yaml `pvp.queue`). Its players play on where they are, in any
//! world, until enough are in for a match: one of the queue's modes and one of the archive's maps are drawn, and
//! they are taken there. Who queues while that match still takes players goes into it. The hosts put players in
//! and out and show them so (`crate::world::host`'s `pvp_queue`).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use libretrv_store::{AccountId, WorldId};
use tracing::{debug, info, warn};

use crate::net::lock;
use crate::server::Shared;
use crate::travel::{self, Destination};
use crate::world::content::{Minigames, PvpData, PvpMode};
use crate::world::host::MatchSetup;

/// How often the queue is looked through.
const PASS: Duration = Duration::from_secs(1);

/// How long a queued player may be in no world, as while it changes worlds, before it is out.
const AWAY: Duration = Duration::from_secs(60);

/// The players waiting for a match, oldest first.
#[derive(Debug, Default)]
pub(crate) struct PvpQueue {
    queued: Vec<Queued>,
    /// Since when there have been enough for the smallest match.
    enough: Option<Instant>,
    /// The match last opened for the queue.
    current: Option<WorldId>,
    /// Who left a match early, each until the queue takes it again.
    barred: BTreeMap<AccountId, Instant>,
}

#[derive(Debug)]
struct Queued {
    account: AccountId,
    /// Since when it has been in no world.
    away: Option<Instant>,
}

impl PvpQueue {
    pub(crate) fn holds(&self, account: AccountId) -> bool {
        self.queued.iter().any(|queued| queued.account == account)
    }

    /// Puts `account` in, or takes it out when it is in; whether it is in now.
    pub(crate) fn turn(&mut self, account: AccountId) -> bool {
        let was = self.holds(account);
        if was {
            self.take(&[account]);
        } else {
            self.queued.push(Queued {
                account,
                away: None,
            });
        }
        !was
    }

    /// Keeps `account`, which left a match early at `now`, out for `long`.
    pub(crate) fn bar(&mut self, account: AccountId, now: Instant, long: Duration) {
        self.barred.retain(|_, until| *until > now);
        self.barred.insert(account, now + long);
    }

    /// How long from `now` `account` is still kept out ([`PvpQueue::bar`]); `None` when it isn't.
    pub(crate) fn barred(&self, account: AccountId, now: Instant) -> Option<Duration> {
        let left = self.barred.get(&account)?.checked_duration_since(now)?;
        (!left.is_zero()).then_some(left)
    }

    pub(crate) fn take(&mut self, accounts: &[AccountId]) {
        self.queued
            .retain(|queued| !accounts.contains(&queued.account));
    }

    /// The queue at `now`, the players in no world for [`AWAY`] taken out: those `present`.
    fn waiting(&mut self, now: Instant, present: impl Fn(AccountId) -> bool) -> Vec<AccountId> {
        self.queued.retain_mut(|queued| {
            let away = queued.away.filter(|_| !present(queued.account));
            queued.away = (!present(queued.account)).then(|| away.unwrap_or(now));
            queued
                .away
                .is_none_or(|since| now.saturating_duration_since(since) < AWAY)
        });
        let here = self.queued.iter().filter(|queued| queued.away.is_none());
        here.map(|queued| queued.account).collect()
    }

    /// The modes of `data`'s queue that `waiting` players fill, once they have waited long enough for more: the
    /// time runs from the moment the smallest is filled, and the largest needs none.
    fn filled<'d>(
        &mut self,
        data: &'d PvpData,
        waiting: usize,
        now: Instant,
    ) -> Vec<(&'d String, &'d PvpMode)> {
        let modes = (data.queue.modes.iter())
            .filter_map(|key| data.modes.get_key_value(key))
            .filter(|(_, mode)| mode.min <= waiting);
        let modes: Vec<_> = modes.collect();
        if modes.is_empty() {
            self.enough = None;
            return modes;
        }
        let since = *self.enough.get_or_insert(now);
        let most = modes.iter().map(|(_, mode)| mode.capacity).max();
        let gather = Duration::from_secs_f64(data.queue.gather_s.max(0.0));
        if now.saturating_duration_since(since) < gather && most.is_some_and(|most| waiting < most)
        {
            return Vec::new();
        }
        self.enough = None;
        modes
    }
}

/// One of `most` things, drawn; 0 for none.
pub(crate) fn drawn(most: usize) -> usize {
    let mut bytes = [0; 8];
    // The system's randomness failing draws the first.
    let _ = getrandom::fill(&mut bytes);
    (u64::from_le_bytes(bytes) % (most.max(1) as u64)) as usize
}

/// Looks through the queue every [`PASS`] until trvd shuts down; nothing without the archive's maps.
pub(crate) fn serve(shared: &Arc<Shared>) {
    let Some(minigames) = shared.minigames.clone() else {
        return;
    };
    let served = Arc::clone(shared);
    shared.tracker.spawn(async move {
        let mut every = tokio::time::interval(PASS);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = served.shutdown.cancelled() => break,
                _ = every.tick() => {}
            }
            pass(&served, &minigames).await;
        }
    });
}

async fn pass(shared: &Arc<Shared>, minigames: &Minigames) {
    let now = Instant::now();
    let present = |account| {
        shared.registry.in_world(account).is_some() || shared.puppets.of_account(account).is_some()
    };
    let (mut waiting, current) = {
        let mut queue = lock(&shared.pvp_queue);
        (queue.waiting(now, present), queue.current)
    };
    if waiting.is_empty() {
        return;
    }
    // The match that plays takes the first of them.
    if let Some(world) = current {
        let seats = travel::queue_seats(shared, world).await;
        let late: Vec<AccountId> = waiting.drain(..seats.min(waiting.len())).collect();
        bring(shared, world, &late).await;
    }
    let data = &minigames.data.pvp;
    let filled = lock(&shared.pvp_queue).filled(data, waiting.len(), now);
    if filled.is_empty() {
        return;
    }
    let (key, mode) = filled[drawn(filled.len())];
    let maps = minigames.pvp_maps();
    let map = maps.get(drawn(maps.len())).unwrap_or(&data.map);
    let mut world = Err(0);
    // A drawn map without what the mode needs leaves the data's.
    for map in [map, &data.map] {
        let setup = MatchSetup {
            mode: key.clone(),
            map: map.clone(),
            goal: mode.goal,
            play_s: data.play_s,
            public: true,
        };
        world = travel::made_match(shared, "a queue's PvP match", setup).await;
        if world.is_ok() {
            break;
        }
    }
    let Ok(world) = world else {
        return warn!(mode = key, "no match could be made for the PvP queue");
    };
    lock(&shared.pvp_queue).current = Some(world);
    waiting.truncate(mode.capacity);
    info!(world = %world, mode = key, map, players = waiting.len(), "a PvP match for the queue");
    bring(shared, world, &waiting).await;
}

/// Takes `players` out of the queue and into the match of `world`, all at once.
async fn bring(shared: &Arc<Shared>, world: WorldId, players: &[AccountId]) {
    lock(&shared.pvp_queue).take(players);
    let to = Destination::Pvp(world);
    let trips = players.iter().map(|&account| async move {
        if let Some(session) = shared.registry.in_world(account) {
            if travel::change_world(shared, &session, to).await.is_err() {
                debug!(
                    session = session.id,
                    "a queued player didn't come into its match"
                );
            }
        } else if let Some(puppet) = shared.puppets.of_account(account) {
            travel::move_puppet(shared, puppet, account, to).await;
        }
    });
    futures::future::join_all(trips).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::content::MinigamesData;

    /// Two fill the smallest mode and wait for more; four open the team modes too; a full one waits no longer. A
    /// second use takes a player out, and one gone for a minute is out.
    #[test]
    fn queue_fills_its_modes() {
        let data = &MinigamesData::builtin().pvp;
        let (mut queue, now) = (PvpQueue::default(), Instant::now());
        let names = |modes: Vec<(&String, &PvpMode)>| -> Vec<String> {
            modes.into_iter().map(|(key, _)| key.clone()).collect()
        };
        assert!(names(queue.filled(data, 1, now)).is_empty());
        assert!(
            names(queue.filled(data, 2, now)).is_empty(),
            "waits for more"
        );
        let later = now + Duration::from_secs_f64(data.queue.gather_s);
        assert_eq!(names(queue.filled(data, 2, later)), ["dm_10"]);
        assert!(
            names(queue.filled(data, 4, later)).is_empty(),
            "the wait begins anew"
        );
        assert_eq!(names(queue.filled(data, 10, later)), data.queue.modes);

        let [ann, bea] = [AccountId(1), AccountId(2)];
        assert!(queue.turn(ann) && queue.turn(bea) && !queue.turn(ann) && queue.turn(ann));
        assert_eq!(queue.waiting(now, |_| true), [bea, ann]);
        assert_eq!(queue.waiting(now, |account| account == ann), [ann]);
        assert_eq!(queue.waiting(now + AWAY, |account| account == ann), [ann]);
        assert!(!queue.holds(bea));
    }
}
