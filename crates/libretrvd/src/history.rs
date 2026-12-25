//! The looks at the server that `server.history` tells of (`libretrv_store::history`), one a minute.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use libretrv_admin::results::{Metrics, StoreMetrics};
use libretrv_store::AccountId;
use time::OffsetDateTime;
use tokio::time::MissedTickBehavior;
use tracing::warn;

use crate::server::Shared;

const EVERY: Duration = Duration::from_secs(60);
/// How many looks go by between two drops of the old numbers.
const PRUNE_LOOKS: u32 = 60;

/// The clock and the busy time of each thread at the last look, by the worlds it runs.
#[derive(Default)]
struct Seen(BTreeMap<Vec<String>, (u64, u64)>);

impl Seen {
    /// How busy the busiest thread was since the last look, in hundredths of a percent; a thread new since then, since
    /// it started.
    fn busiest(&mut self, metrics: &Metrics) -> u16 {
        let threads = metrics
            .threads
            .iter()
            .map(|t| (t.worlds.clone(), &t.thread));
        let threads: Vec<(Vec<String>, &StoreMetrics)> =
            threads.chain([(Vec::new(), &metrics.store)]).collect();
        let mut busiest = 0;
        let mut now = BTreeMap::new();
        for (worlds, thread) in threads {
            let (at, busy) = (thread.at_ns, thread.busy_ns());
            let before = self.0.get(&worlds).copied().unwrap_or_default();
            let (from, spent) = if before.0 > at { (0, 0) } else { before };
            let share = (u128::from(busy.saturating_sub(spent)) * 10_000)
                .checked_div(u128::from(at - from))
                .unwrap_or(0);
            busiest = busiest.max(u16::try_from(share.min(10_000)).unwrap_or(10_000));
            now.insert(worlds, (at, busy));
        }
        self.0 = now;
        busiest
    }
}

/// Looks at the server every [`EVERY`] while trvd runs.
pub(crate) fn serve(shared: &Arc<Shared>) {
    let task = Arc::clone(shared);
    shared.tracker.spawn(async move {
        let mut looks = tokio::time::interval_at(tokio::time::Instant::now() + EVERY, EVERY);
        looks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut seen = Seen::default();
        let mut look = 0;
        loop {
            tokio::select! {
                () = task.shutdown.cancelled() => return,
                _ = looks.tick() => {}
            }
            if !task.feature_on(libretrv_admin::Feature::Charts) {
                continue;
            }
            let busy = seen.busiest(&crate::operations::metrics(&task));
            let sessions = task.registry.summaries().into_iter();
            let in_game: Vec<AccountId> = sessions
                .filter(|session| session.world_name.is_some())
                .map(|session| session.account.id)
                .collect();
            let prune = look % PRUNE_LOOKS == 0;
            look += 1;
            let kept = task
                .store
                .call(move |store| {
                    let now = OffsetDateTime::now_utc();
                    store.history().sample(now, &in_game, busy)?;
                    if prune {
                        store.history().prune(now)?;
                    }
                    Ok::<_, libretrv_store::StoreError>(())
                })
                .await;
            match kept {
                Ok(Ok(())) => {}
                Ok(Err(error)) => warn!(%error, "a look at the server was not kept"),
                Err(_) => return,
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use libretrv_admin::results::ThreadMetrics;

    use super::*;

    fn thread(at_ns: u64, busy: u64) -> StoreMetrics {
        let mut thread = StoreMetrics {
            at_ns,
            ..StoreMetrics::default()
        };
        thread.tick.sum = busy;
        thread
    }

    #[test]
    fn the_busiest_thread_counts_since_the_last_look() {
        let of = |store, world| Metrics {
            store,
            threads: vec![ThreadMetrics {
                worlds: vec!["hub".to_owned()],
                thread: world,
            }],
            ..Metrics::default()
        };
        let mut seen = Seen::default();
        assert_eq!(seen.busiest(&of(thread(0, 0), thread(1000, 100))), 1000);
        assert_eq!(seen.busiest(&of(thread(1000, 10), thread(2000, 600))), 5000);
        assert_eq!(seen.busiest(&of(thread(2000, 910), thread(500, 100))), 9000);
        assert_eq!(seen.busiest(&of(thread(2000, 910), thread(500, 100))), 0);
    }
}
