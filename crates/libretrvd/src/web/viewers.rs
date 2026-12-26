//! What the streams of server-sent events share: a place for each who listens, and what is made once for all of them.

use std::collections::HashMap;
use std::hash::Hash;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use libretrv_admin::http::Response;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::OwnedWriteHalf;
use tokio::sync::Notify;
use tokio::time::Instant;

use crate::net::Counted;
use crate::server::Shared;

/// How often a listener gets a line that says nothing, so that nothing between ends the connection.
pub(super) const BEAT: Duration = Duration::from_secs(20);
/// How long a listener may take to read what it is sent.
const SLOWEST: Duration = Duration::from_secs(10);
/// Listeners at once, of an address and in all.
pub(super) const PER_ADDRESS: usize = 4;
const IN_ALL: usize = 200;
/// How long what nobody asked for is kept.
const IDLE: Duration = Duration::from_secs(60);

/// How many of each address listen.
#[derive(Default)]
pub(crate) struct Viewers(Mutex<HashMap<IpAddr, usize>>);

impl Viewers {
    fn held(&self) -> MutexGuard<'_, HashMap<IpAddr, usize>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.held().values().sum()
    }
}

/// The place of one listener, free again when it is dropped.
pub(super) struct Place {
    viewers: Arc<Viewers>,
    client: IpAddr,
}

impl Place {
    pub(super) fn take(viewers: &Arc<Viewers>, client: IpAddr) -> Option<Self> {
        let client = client.counted();
        let mut listeners = viewers.held();
        let held = listeners.get(&client).copied().unwrap_or_default();
        if held >= PER_ADDRESS || listeners.values().sum::<usize>() >= IN_ALL {
            return None;
        }
        listeners.insert(client, held + 1);
        Some(Self {
            viewers: Arc::clone(viewers),
            client,
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut listeners = self.viewers.held();
        if let Some(held) = listeners.get_mut(&self.client) {
            *held -= 1;
            if *held == 0 {
                listeners.remove(&self.client);
            }
        }
    }
}

/// The answer that a stream of events begins with.
pub(super) fn head() -> Response {
    Response::new(200, "text/event-stream", "")
        // nginx would keep it back until there is enough.
        .with_header("X-Accel-Buffering", "no")
}

pub(super) async fn send(stream: &mut OwnedWriteHalf, text: &str) -> bool {
    let sent = tokio::time::timeout(SLOWEST, stream.write_all(text.as_bytes()));
    matches!(sent.await, Ok(Ok(())))
}

/// `data` as the event `name`.
pub(super) fn event(name: &str, data: &serde_json::Value) -> Arc<str> {
    format!("event: {name}\ndata: {data}\n\n").into()
}

/// What one listener is told.
pub(super) trait Watch: Send {
    /// How often to look.
    const EVERY: Duration;

    /// What is new to it, empty without any; `None` once there is nothing more to see.
    fn next(&mut self) -> impl Future<Output = Option<String>> + Send;
}

/// Tells who has `place` what `watch` sees, until it goes or there is nothing more to see. `changed` has it look at
/// once.
pub(super) async fn run(
    shared: &Shared,
    (place, client): (Place, IpAddr),
    stream: TcpStream,
    changed: &Notify,
    mut watch: impl Watch,
) {
    let (mut from, mut to) = stream.into_split();
    let first = format!(
        "{}retry: 5000\n\n",
        String::from_utf8_lossy(&head().head(None))
    );
    if !send(&mut to, &first).await {
        return;
    }
    let mut said = [0; 1];
    let mut sent = Instant::now();
    loop {
        let changes = changed.notified();
        let new = tokio::select! {
            () = shared.shutdown.cancelled() => break,
            _ = from.read(&mut said) => break,
            new = watch.next() => new,
        };
        let Some(new) = new.filter(|_| !shared.moderation.denies(client)) else {
            send(&mut to, "event: end\ndata: {}\n\n").await;
            break;
        };
        let text = match new.is_empty() {
            true if sent.elapsed() >= BEAT => ":\n\n",
            _ => &new,
        };
        if !text.is_empty() {
            if !send(&mut to, text).await {
                break;
            }
            sent = Instant::now();
        }
        tokio::select! {
            () = shared.shutdown.cancelled() => break,
            _ = from.read(&mut said) => break,
            () = tokio::time::sleep(watch_every(&watch)) => {}
            () = changes => {}
        }
    }
    drop(place);
}

fn watch_every<W: Watch>(_: &W) -> Duration {
    W::EVERY
}

/// What was made last, when, and after how many calls of [`Kept::renew`].
struct Made<V> {
    at: Instant,
    turn: u64,
    value: Arc<V>,
}

struct Held<V> {
    made: Option<Made<V>>,
    /// When it last could not be made: who waited for it does not try again at once.
    failed: Option<Instant>,
}

impl<V> Default for Held<V> {
    fn default() -> Self {
        Self {
            made: None,
            failed: None,
        }
    }
}

type Slot<V> = Arc<tokio::sync::Mutex<Held<V>>>;

/// Values made for many who ask: one at a time for each key, and not again while the last one is new.
pub(super) struct Kept<K, V> {
    slots: Mutex<HashMap<K, Slot<V>>>,
    turn: AtomicU64,
    pub(super) changed: Notify,
}

impl<K, V> Default for Kept<K, V> {
    fn default() -> Self {
        Self {
            slots: Mutex::default(),
            turn: AtomicU64::new(0),
            changed: Notify::new(),
        }
    }
}

/// Why a value could not be made now.
pub(crate) struct NotNow;

impl<K: Hash + Eq + Clone, V> Kept<K, V> {
    /// Has every value made anew, and all who listen look at once.
    pub(super) fn renew(&self) {
        self.turn.fetch_add(1, Ordering::SeqCst);
        self.changed.notify_waiters();
    }

    /// Has the value of `key` made anew, and all who listen look at once.
    pub(super) fn renew_one(&self, key: &K) {
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        slots.remove(key);
        drop(slots);
        self.changed.notify_waiters();
    }

    fn slot(&self, key: &K) -> Slot<V> {
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(slot) = slots.get(key) {
            return Arc::clone(slot);
        }
        slots.retain(|_, slot| {
            let used = Arc::strong_count(slot) > 1;
            let new = |made: &Made<V>| made.at.elapsed() < IDLE;
            used || (slot.try_lock()).is_ok_and(|held| held.made.as_ref().is_some_and(new))
        });
        Arc::clone(slots.entry(key.clone()).or_default())
    }

    /// The value of `key`, at most `every` old: `make` gets the one before it. `None` when there is none.
    pub(super) async fn get<F, M>(
        &self,
        key: &K,
        every: Duration,
        make: F,
    ) -> Result<Option<Arc<V>>, NotNow>
    where
        F: FnOnce(Option<Arc<V>>) -> M,
        M: Future<Output = Result<Option<V>, NotNow>>,
    {
        let slot = self.slot(key);
        let mut held = slot.lock().await;
        let turn = self.turn.load(Ordering::SeqCst);
        if let Some(made) = &held.made
            && made.turn == turn
            && made.at.elapsed() < every
        {
            return Ok(Some(Arc::clone(&made.value)));
        }
        if held.failed.is_some_and(|failed| failed.elapsed() < every) {
            return Err(NotNow);
        }
        let before = held.made.as_ref().map(|made| Arc::clone(&made.value));
        let made = make(before).await;
        held.failed = made.is_err().then(Instant::now);
        let value = made?.map(Arc::new);
        held.made = value.clone().map(|value| Made {
            at: Instant::now(),
            turn,
            value,
        });
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_value_is_made_once_while_it_is_new() {
        const NEW: Duration = Duration::from_secs(600);
        let kept: Kept<u8, u32> = Kept::default();
        let next = |before: Option<Arc<u32>>| async move { Ok(Some(before.map_or(1, |n| *n + 1))) };
        let get = async |key, every| kept.get(&key, every, next).await.ok().flatten();
        assert_eq!(get(1, NEW).await.as_deref(), Some(&1));
        assert_eq!(get(1, NEW).await.as_deref(), Some(&1));
        assert_eq!(get(2, NEW).await.as_deref(), Some(&1));
        assert_eq!(get(1, Duration::ZERO).await.as_deref(), Some(&2));
        kept.renew();
        assert_eq!(get(1, NEW).await.as_deref(), Some(&3));

        let failed = kept.get(&1, Duration::ZERO, async |_| Err(NotNow)).await;
        assert!(failed.is_err());
        assert!(kept.get(&1, NEW, next).await.is_ok(), "the last is new");
        assert_eq!(get(1, Duration::ZERO).await.as_deref(), Some(&4));

        // One without a value is forgotten when another comes.
        let none = kept.get(&2, Duration::ZERO, async |_| Ok(None)).await;
        assert!(none.is_ok_and(|value| value.is_none()));
        get(3, NEW).await;
        assert_eq!(kept.slots.lock().unwrap().len(), 2);
    }

    #[test]
    fn each_address_has_a_few_places() {
        let viewers = Arc::new(Viewers::default());
        let one: IpAddr = "192.0.2.1".parse().unwrap();
        let mut places: Vec<_> = (0..PER_ADDRESS)
            .map(|_| Place::take(&viewers, one).unwrap())
            .collect();
        assert!(Place::take(&viewers, one).is_none());
        places.pop();
        assert!(Place::take(&viewers, one).is_some());
        for n in 0..=IN_ALL {
            let n = u32::try_from(n).unwrap();
            let other = std::net::Ipv4Addr::from(0xC633_6400 + n);
            places.extend(Place::take(&viewers, other.into()));
        }
        assert_eq!(viewers.count(), IN_ALL);
    }
}
