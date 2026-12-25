//! The admin methods over the signals (`crate::signals`): who did what a fair player's client
//! does not, an account's signals, the largest gains from play, and a review.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use libretrv_admin::results::{
    AccountLabel, WatchGain, WatchList, WatchReview, WatchShow, WatchSignal, WatchedAccount,
};
use libretrv_admin::{
    AdminError, WatchGainsParams, WatchListParams, WatchReviewParams, WatchShowParams,
    WatchVerdict, to_result,
};
use libretrv_store::{AccountId, Actor, SanctionKind, SignalReview, SignalRow, Store, WorldId};
use serde_json::Value;
use time::OffsetDateTime;

use super::moderation::label_of;
use super::{Backend, JobError, existing, label, timestamp};
use crate::signals::{Kind, Strength};

fn since(days: u32) -> OffsetDateTime {
    OffsetDateTime::now_utc() - time::Duration::days(i64::from(days))
}

fn world_name(store: &mut Store, world: Option<i64>) -> Result<Option<String>, JobError> {
    Ok(match world {
        Some(world) => store.worlds().get(WorldId(world))?.map(|world| world.name),
        None => None,
    })
}

fn strength(row: &SignalRow) -> Strength {
    Kind::of_str(&row.kind).map_or(Strength::Weak, Kind::strength)
}

/// Whether the episode came often enough to list its account.
fn counts(row: &SignalRow) -> bool {
    Kind::of_str(&row.kind).is_none_or(|kind| row.count >= kind.least())
}

fn signal(store: &mut Store, row: SignalRow) -> Result<WatchSignal, JobError> {
    let kind = Kind::of_str(&row.kind);
    Ok(WatchSignal {
        strength: strength(&row).as_str().to_owned(),
        what: kind.map_or_else(|| row.kind.clone(), |kind| kind.words().to_owned()),
        world: world_name(store, row.world)?,
        first_at: timestamp(row.first_at),
        last_at: timestamp(row.last_at),
        count: row.count,
        blocks: row.worst,
        counts: counts(&row),
        kind: row.kind,
        detail: row.detail,
    })
}

fn review(store: &mut Store, row: SignalReview) -> Result<WatchReview, JobError> {
    Ok(WatchReview {
        account: label_of(store, row.account)?,
        verdict: if row.cheating {
            WatchVerdict::Cheating
        } else {
            WatchVerdict::Harmless
        },
        note: row.note,
        author: row.author,
        at: timestamp(row.at),
    })
}

/// `next` added to the episodes of its kind so far; both come newest first.
fn join(sum: &mut SignalRow, next: SignalRow) {
    sum.count = sum.count.saturating_add(next.count);
    sum.first_at = sum.first_at.min(next.first_at);
    sum.worst = match (sum.worst, next.worst) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    if sum.world != next.world {
        sum.world = None;
    }
    if sum.detail.is_empty() {
        sum.detail = next.detail;
    }
}

/// What is known against one account.
#[derive(Default)]
struct Found {
    /// By kind, the episodes that count together.
    kinds: BTreeMap<String, SignalRow>,
    episodes: usize,
    beside: Vec<AccountId>,
}

impl Found {
    fn last(&self) -> Option<OffsetDateTime> {
        self.kinds.values().map(|row| row.last_at).max()
    }

    /// Whether nothing came since `review`.
    fn settled(&self, review: &SignalReview) -> bool {
        self.last().is_none_or(|last| last <= review.at)
    }

    /// The strongest first, then the most often, then the newest.
    fn rank(&self) -> impl Ord + use<> {
        let strongest = self.kinds.values().map(strength).max();
        let beside = (!self.beside.is_empty()).then_some(Strength::Medium);
        Reverse((strongest.max(beside), self.episodes, self.last()))
    }
}

fn beside_banned(
    store: &mut Store,
    account: AccountId,
    now: OffsetDateTime,
) -> Result<Vec<AccountLabel>, JobError> {
    let pairs = store.signals().beside_banned(now)?;
    let banned = pairs.into_iter().filter(|(beside, _)| *beside == account);
    banned.map(|(_, banned)| label_of(store, banned)).collect()
}

fn list(
    store: &mut Store,
    params: &WatchListParams,
    signal_days: u32,
) -> Result<WatchList, JobError> {
    let now = OffsetDateTime::now_utc();
    let mut found = BTreeMap::<AccountId, Found>::new();
    let rows = store.signals().since(since(params.days), None)?;
    for row in rows.into_iter().filter(counts) {
        let account = found.entry(row.account).or_default();
        account.episodes += 1;
        match account.kinds.get_mut(&row.kind) {
            Some(sum) => join(sum, row),
            None => {
                account.kinds.insert(row.kind.clone(), row);
            }
        }
    }
    for (account, banned) in store.signals().beside_banned(now)? {
        found.entry(account).or_default().beside.push(banned);
    }
    let mut reviews = store.signals().reviews()?;
    let all = found.len();
    if !params.all {
        found.retain(|id, found| !reviews.get(id).is_some_and(|review| found.settled(review)));
    }
    let reviewed = u32::try_from(all - found.len()).unwrap_or(u32::MAX);
    let mut found: Vec<_> = found.into_iter().collect();
    found.sort_by_cached_key(|(_, found)| found.rank());
    let mut accounts = Vec::new();
    for (id, found) in found {
        let mut kinds: Vec<_> = found.kinds.into_values().collect();
        kinds.sort_by_key(|row| Reverse((strength(row), row.last_at)));
        let signals = kinds.into_iter().map(|row| signal(store, row));
        let signals = signals.collect::<Result<_, _>>()?;
        let beside = found.beside.into_iter().map(|id| label_of(store, id));
        let beside_banned = beside.collect::<Result<_, _>>()?;
        let bans = store.moderation().in_force(id, SanctionKind::Ban, now)?;
        accounts.push(WatchedAccount {
            account: label_of(store, id)?,
            signals,
            beside_banned,
            banned: !bans.is_empty(),
            review: match reviews.remove(&id) {
                Some(row) => Some(review(store, row)?),
                None => None,
            },
        });
    }
    Ok(WatchList {
        accounts,
        reviewed,
        signal_days,
    })
}

impl Backend {
    /// `watch.list`.
    pub(super) async fn watch_list(&self, params: WatchListParams) -> Result<Value, AdminError> {
        crate::signals::flush(&self.shared).await;
        let days = self.shared.moderation.signal_days;
        let answer = self.store(move |store| list(store, &params, days)).await?;
        to_result(&answer)
    }

    /// `watch.show`.
    pub(super) async fn watch_show(&self, params: WatchShowParams) -> Result<Value, AdminError> {
        crate::signals::flush(&self.shared).await;
        let id = self.account_id(params.account).await?;
        let signal_days = self.shared.moderation.signal_days;
        let answer = self
            .store(move |store| {
                let account = label(&existing(store, id)?);
                let rows = store.signals().since(since(params.days), Some(id))?;
                let signals = rows.into_iter().map(|row| signal(store, row));
                let signals = signals.collect::<Result<_, _>>()?;
                let last = store.signals().reviews()?.remove(&id);
                Ok(WatchShow {
                    account,
                    signals,
                    beside_banned: beside_banned(store, id, OffsetDateTime::now_utc())?,
                    review: match last {
                        Some(row) => Some(review(store, row)?),
                        None => None,
                    },
                    signal_days,
                })
            })
            .await?;
        to_result(&answer)
    }

    /// `watch.gains`.
    pub(super) async fn watch_gains(&self, params: WatchGainsParams) -> Result<Value, AdminError> {
        let limit = usize::try_from(params.limit).unwrap_or(usize::MAX);
        let answer = self
            .store(move |store| {
                let gains = store.signals().gains(since(params.days), limit)?;
                let gains = gains.into_iter().map(|gain| {
                    Ok(WatchGain {
                        account: label_of(store, gain.account)?,
                        item: gain.prefab,
                        gained: gain.gained,
                        others: u32::try_from(gain.others).unwrap_or(u32::MAX),
                        median: gain.median,
                    })
                });
                gains.collect::<Result<Vec<_>, JobError>>()
            })
            .await?;
        to_result(&answer)
    }

    /// `watch.review`, by `author`.
    pub(super) async fn watch_review(
        &self,
        actor: Actor,
        author: String,
        params: WatchReviewParams,
    ) -> Result<Value, AdminError> {
        // What it was seen to do until now is what is reviewed.
        crate::signals::flush(&self.shared).await;
        let id = self.account_id(params.account).await?;
        let cheating = params.verdict == WatchVerdict::Cheating;
        let answer = self
            .store(move |store| {
                existing(store, id)?;
                let mut signals = store.signals();
                let row = signals.review(actor, id, &author, cheating, &params.note)?;
                review(store, row)
            })
            .await?;
        to_result(&answer)
    }
}
