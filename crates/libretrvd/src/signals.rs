//! What a player's client did that a fair one does not do, or hardly ever, kept for the
//! moderators (`watch.list`, `admin.signal_days`). Repeats within [`IDLE`] in one world make one
//! episode. trvd acts on none of it: lag and trvd's own gaps set some of these off too.

use std::any::Any;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use libretrv_store::{AccountId, SignalRow, WorldId};
use libretrv_world::WorldError;
use libretrv_world::subclass::SubclassRefusal;
use time::OffsetDateTime;
use tracing::{info, warn};

use crate::server::Shared;
use crate::world::host;

/// An episode is over once this long passes without it.
const IDLE: time::Duration = time::Duration::minutes(10);
/// The most characters of what an episode was about: a client may name an event anything.
const DETAIL_MAX: usize = 60;
/// How often the episodes seen are written.
const FLUSH: Duration = Duration::from_secs(5);
/// How often those past `admin.signal_days` are dropped.
const PRUNE: Duration = Duration::from_secs(3600);

/// How much a kind says by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Strength {
    /// About the account, not what its player did.
    Notice,
    Weak,
    Medium,
    Strong,
}

impl Strength {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Notice => "notice",
            Self::Weak => "weak",
            Self::Medium => "medium",
            Self::Strong => "strong",
        }
    }
}

/// What was seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    /// A move over 64 blocks past what its speed allows; `worst` in blocks.
    Teleport,
    /// Shots past what a class can fire.
    Shots,
    /// A shorter move past what its speed allows; `worst` in blocks.
    Speed,
    /// Moves that are each short enough but together go faster than its speed allows; `worst` in
    /// blocks.
    Pace,
    /// A far move right after its client said that it teleported or used something, which trvd sent
    /// it nowhere for; `worst` in blocks.
    Excuse,
    /// More shots than its attack's animation fires; `worst` in shots.
    FastShots,
    /// A block edit out of reach; `worst` is the distance in blocks.
    Reach,
    /// Blocks broken faster than the tool breaks them.
    Digging,
    /// Something put on that the account does not own.
    NotOwned,
    /// More abilities at once than the client starts.
    Timers,
    /// An event trvd cannot read.
    Malformed,
    /// A velocity no player has.
    Velocity,
    /// Wrong passwords for the account.
    Passwords,
}

impl Kind {
    pub(crate) const ALL: [Self; 13] = [
        Self::Teleport,
        Self::Shots,
        Self::Speed,
        Self::Pace,
        Self::Excuse,
        Self::FastShots,
        Self::Reach,
        Self::Digging,
        Self::NotOwned,
        Self::Timers,
        Self::Malformed,
        Self::Velocity,
        Self::Passwords,
    ];

    /// Its name, as the row and the admin protocol keep it.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Teleport => "teleport",
            Self::Shots => "shots",
            Self::Speed => "speed",
            Self::Pace => "pace",
            Self::Excuse => "excuse",
            Self::FastShots => "fast_shots",
            Self::Reach => "reach",
            Self::Digging => "digging",
            Self::NotOwned => "not_owned",
            Self::Timers => "timers",
            Self::Malformed => "malformed",
            Self::Velocity => "velocity",
            Self::Passwords => "passwords",
        }
    }

    pub(crate) fn of_str(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == text)
    }

    pub(crate) fn strength(self) -> Strength {
        match self {
            Self::Teleport | Self::Shots => Strength::Strong,
            Self::Speed | Self::Reach | Self::Digging | Self::NotOwned | Self::Timers => {
                Strength::Medium
            }
            // New, and not yet held against how fair players do.
            Self::Pace | Self::Excuse | Self::FastShots => Strength::Weak,
            Self::Malformed | Self::Velocity => Strength::Weak,
            Self::Passwords => Strength::Notice,
        }
    }

    /// The times an episode needs before it lists its account: fewer are lag or a slip.
    pub(crate) fn least(self) -> u32 {
        match self {
            Self::Teleport | Self::Shots | Self::Timers => 1,
            Self::Speed | Self::NotOwned | Self::Malformed => 3,
            Self::Reach | Self::Digging | Self::Passwords => 5,
            Self::Excuse => 5,
            Self::Velocity | Self::Pace | Self::FastShots => 20,
        }
    }

    /// What it was, in words.
    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Teleport => "Jumped further than any speed allows",
            Self::Shots => "Fired faster than any class can",
            Self::Speed => "Moved faster than their speed allows",
            Self::Pace => "Kept moving faster than their speed allows",
            Self::Excuse => "Jumped far without the server sending them",
            Self::FastShots => "Kept firing faster than their weapon does",
            Self::Reach => "Placed or broke blocks out of reach",
            Self::Digging => "Broke blocks faster than the tool can",
            Self::NotOwned => "Tried to use something they do not own",
            Self::Timers => "Started more abilities at once than the game does",
            Self::Malformed => "Sent events the server cannot read",
            Self::Velocity => "Reported a velocity no player has",
            Self::Passwords => "Wrong passwords were typed for this account",
        }
    }
}

type Key = (AccountId, Kind, Option<WorldId>);

struct Episode {
    row: SignalRow,
    /// Whether it grew since it was last written.
    grew: bool,
}

/// The episodes still open, shared by the connections, the world hosts and the web page.
#[derive(Default)]
pub(crate) struct Signals {
    open: Mutex<HashMap<Key, Episode>>,
    /// Held while they are written, so that an episode gets one row.
    writing: tokio::sync::Mutex<()>,
    /// `admin.signal_days` is 0: nothing is kept.
    off: bool,
}

impl Signals {
    pub(crate) fn new(days: u32) -> Arc<Self> {
        Arc::new(Self {
            off: days == 0,
            ..Self::default()
        })
    }

    fn open(&self) -> MutexGuard<'_, HashMap<Key, Episode>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes `count` of `kind` by `account`'s player in `world`, `worst` the largest of its
    /// numbers and `detail` what it was about.
    pub(crate) fn saw(
        &self,
        (account, world): (AccountId, Option<WorldId>),
        kind: Kind,
        count: u32,
        worst: Option<f64>,
        detail: &str,
    ) {
        self.saw_at(
            OffsetDateTime::now_utc(),
            (account, kind, world),
            count,
            worst,
            detail,
        );
    }

    fn saw_at(&self, now: OffsetDateTime, key: Key, count: u32, worst: Option<f64>, detail: &str) {
        if self.off || count == 0 {
            return;
        }
        let worst = worst.filter(|worst| worst.is_finite());
        let detail: String = detail.chars().take(DETAIL_MAX).collect();
        let mut open = self.open();
        if let Some(episode) = open.get_mut(&key) {
            let row = &mut episode.row;
            row.count = row.count.saturating_add(count);
            row.last_at = now;
            row.worst = match (row.worst, worst) {
                (Some(before), Some(worst)) => Some(before.max(worst)),
                (before, worst) => before.or(worst),
            };
            if row.detail.is_empty() {
                row.detail = detail;
            }
            episode.grew = true;
            return;
        }
        let (account, kind, world) = key;
        let row = SignalRow {
            id: 0,
            account,
            kind: kind.as_str().to_owned(),
            world: world.map(|world| world.0),
            first_at: now,
            last_at: now,
            count,
            worst,
            detail,
        };
        open.insert(key, Episode { row, grew: true });
    }

    /// The episodes that grew since the last call, to write; those over by `now` are let go.
    fn take_grown(&self, now: OffsetDateTime) -> Vec<(Key, SignalRow)> {
        let mut open = self.open();
        let mut grown = Vec::new();
        for (key, episode) in open.iter_mut().filter(|(_, episode)| episode.grew) {
            episode.grew = false;
            grown.push((*key, episode.row.clone()));
        }
        // One written just now stays a round more, for its row's id.
        open.retain(|_, episode| episode.row.id == 0 || now - episode.row.last_at < IDLE);
        grown
    }

    /// Has the episodes of `keys` written again: they were not.
    fn unwritten(&self, keys: &[(Key, SignalRow)]) {
        let mut open = self.open();
        for (key, _) in keys {
            if let Some(episode) = open.get_mut(key) {
                episode.grew = true;
            }
        }
    }

    /// The rows `ids` the episodes of `keys` were written to; 0 for an account that is gone.
    fn written(&self, keys: &[(Key, SignalRow)], ids: &[i64]) {
        let mut open = self.open();
        for ((key, _), &id) in keys.iter().zip(ids) {
            if id == 0 {
                open.remove(key);
            } else if let Some(episode) = open.get_mut(key) {
                episode.row.id = id;
            }
        }
    }
}

/// What `refusal` says the player's client used without owning it: its windows offer none of it.
pub(crate) fn not_owned(refusal: &dyn Any) -> Option<&'static str> {
    if let Some(refusal) = refusal.downcast_ref::<host::titles::TitleRefusal>() {
        return match refusal {
            host::titles::TitleRefusal::NotOwned => Some("a title"),
            host::titles::TitleRefusal::ColourNotHeld => Some("a name colour"),
            _ => None,
        };
    }
    if let Some(SubclassRefusal::NotOwned(_)) = refusal.downcast_ref() {
        return Some("a subclass");
    }
    if let Some(host::ClassRefusal::World(WorldError::ClassNotOwned(_))) = refusal.downcast_ref() {
        return Some("a class");
    }
    if let Some(host::EquipRefusal::Unknown) = refusal.downcast_ref() {
        return Some("a collectable");
    }
    None
}

/// Writes the episodes that grew, and tells the admins online of a strong one just begun (the
/// movement check tells of its own).
pub(crate) async fn flush(shared: &Shared) {
    let _writing = shared.signals.writing.lock().await;
    let grown = shared.signals.take_grown(OffsetDateTime::now_utc());
    if grown.is_empty() {
        return;
    }
    let rows: Vec<_> = grown.iter().map(|(_, row)| row.clone()).collect();
    let kept = shared
        .store
        .call(move |store| store.signals().keep(&rows))
        .await;
    let ids = match kept {
        Ok(Ok(ids)) => ids,
        failed => {
            shared.signals.unwritten(&grown);
            return match failed {
                Ok(Err(error)) => warn!(%error, "signals were not kept"),
                _ => warn!("signals were not kept: the store is gone"),
            };
        }
    };
    shared.signals.written(&grown, &ids);
    for ((account, kind, _), row) in &grown {
        let begun = row.id == 0 && kind.strength() == Strength::Strong;
        if begun {
            let details = serde_json::json!({ "signal": kind.as_str(), "words": kind.words() });
            let what = libretrv_store::EventKind::CheatSignal;
            crate::events::record(shared, what, Some(*account), details).await;
        }
        if begun && *kind != Kind::Teleport {
            let line = format!("Watch: account {}: {}.", account.0, kind.words());
            crate::moderation::tell_admins(shared, &line);
        }
    }
}

/// Writes the signals every [`FLUSH`] and drops the old ones every [`PRUNE`], until trvd stops
/// ([`flush`] then writes the last ones).
pub(crate) fn serve(shared: &Arc<Shared>) {
    let task = Arc::clone(shared);
    shared.tracker.spawn(async move {
        let mut flushes = tokio::time::interval(FLUSH);
        let mut prunes = tokio::time::interval(PRUNE);
        loop {
            tokio::select! {
                () = task.shutdown.cancelled() => return,
                _ = flushes.tick() => flush(&task).await,
                _ = prunes.tick() => {
                    let days = i64::from(task.moderation.signal_days);
                    match task.store.call(move |store| store.signals().prune(days)).await {
                        Ok(Ok(0)) | Err(_) => {}
                        Ok(Ok(rows)) => info!(rows, days, "old signals were dropped"),
                        Ok(Err(error)) => warn!(%error, "old signals were not dropped"),
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_join_an_episode_until_it_is_over() {
        let signals = Signals::new(90);
        let now = OffsetDateTime::now_utc();
        let at = |minutes| now + time::Duration::minutes(minutes);
        let key = (AccountId(3), Kind::Speed, Some(WorldId(1)));
        signals.saw_at(at(0), key, 1, Some(4.0), "");
        signals.saw_at(at(1), key, 2, Some(30.0), "");
        signals.saw_at(at(1), key, 1, Some(f64::NAN), "");
        signals.saw_at(at(1), (AccountId(4), Kind::Speed, None), 1, None, "");
        let grown = signals.take_grown(at(1));
        assert_eq!(grown.len(), 2);
        let row = &grown.iter().find(|(of, _)| *of == key).unwrap().1;
        assert_eq!((row.id, row.count, row.worst), (0, 4, Some(30.0)));
        assert_eq!((row.first_at, row.last_at), (at(0), at(1)));

        // Written, it grows in its row; the account that is gone keeps none.
        let ids: Vec<_> = grown
            .iter()
            .map(|(of, _)| i64::from(*of == key) * 7)
            .collect();
        signals.written(&grown, &ids);
        assert!(signals.take_grown(at(2)).is_empty());
        signals.saw_at(at(3), key, 1, None, "");
        assert_eq!(signals.take_grown(at(3))[0].1.id, 7);

        // Over after 10 minutes: the next begins another.
        assert!(signals.take_grown(at(13)).is_empty());
        signals.saw_at(at(14), key, 1, None, "");
        assert_eq!(signals.take_grown(at(14))[0].1.id, 0);

        let off = Signals::new(0);
        off.saw_at(now, key, 1, None, "");
        assert!(off.take_grown(now).is_empty());
    }

    #[test]
    fn kinds_read_back_by_name() {
        for kind in Kind::ALL {
            assert_eq!(Kind::of_str(kind.as_str()), Some(kind));
        }
    }
}
