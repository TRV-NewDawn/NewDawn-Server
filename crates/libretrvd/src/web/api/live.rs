//! `GET /api/v1/live`: the public events as they happen, as server-sent events. One job reads them for all who listen;
//! what a listener missed is read again from the id it had last.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use libretrv_admin::http::{Request, Response};
use libretrv_admin::{ApiPart, Feature};
use libretrv_store::EventKind;
use libretrv_store::events::PAGE_MAX;
use time::OffsetDateTime;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::OwnedWriteHalf;
use tokio::sync::broadcast;
use tokio::time::{Instant, MissedTickBehavior};
use tracing::warn;

use super::{Api, PUBLIC_PER_MINUTE, busy, error, past};
use crate::admin::Backend;
use crate::net::Counted;
use crate::server::Shared;
use crate::web::form::Form;

pub(in crate::web) const PATH: &str = "/api/v1/live";

/// How often the job looks for events.
const LOOK: Duration = Duration::from_secs(1);
/// How often a listener gets a line that says nothing, so that nothing between ends the connection.
const BEAT: Duration = Duration::from_secs(20);
/// How long a listener may take to read what it is sent.
const SLOWEST: Duration = Duration::from_secs(10);
/// Listeners at once, of an address and in all.
const PER_ADDRESS: usize = 4;
const IN_ALL: usize = 200;
/// Events a listener may be behind.
const BEHIND: usize = 256;
/// How long an event can be asked for again.
const AGAIN: time::Duration = time::Duration::hours(1);
/// Pages of events read again at most.
const PAGES: usize = 5;

/// An event as it is sent.
#[derive(Clone)]
struct Told {
    id: i64,
    kind: EventKind,
    text: Arc<str>,
}

#[derive(Clone)]
enum News {
    Told(Told),
    /// The feed was switched off.
    End,
}

/// The listeners and what reaches them.
pub(crate) struct Live {
    news: broadcast::Sender<News>,
    listeners: Mutex<HashMap<IpAddr, usize>>,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            news: broadcast::channel(BEHIND).0,
            listeners: Mutex::default(),
        }
    }
}

impl Live {
    fn listeners(&self) -> MutexGuard<'_, HashMap<IpAddr, usize>> {
        self.listeners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Whether the feed is there.
pub(in crate::web) fn on(shared: &Shared) -> bool {
    shared.feature_on(Feature::LiveFeed) && shared.api_on()
}

/// The kinds of events in it: those that a part of the API which is on tells of too.
fn kinds(shared: &Shared) -> Vec<EventKind> {
    let part = |kind| match kind {
        EventKind::RareDrop => Some(ApiPart::Players),
        EventKind::ContestWon => Some(ApiPart::Winners),
        EventKind::ServerUp | EventKind::ServerDown => Some(ApiPart::Status),
        _ => None,
    };
    let told = |kind: &EventKind| part(*kind).is_some_and(|part| shared.api_part_on(part));
    EventKind::ALL.iter().copied().filter(told).collect()
}

/// The place of one listener, free again when it is dropped.
struct Place {
    shared: Arc<Shared>,
    client: IpAddr,
}

impl Place {
    fn take(shared: &Arc<Shared>, client: IpAddr) -> Option<Self> {
        let client = client.counted();
        let mut listeners = shared.live.listeners();
        let held = listeners.get(&client).copied().unwrap_or_default();
        if held >= PER_ADDRESS || listeners.values().sum::<usize>() >= IN_ALL {
            return None;
        }
        listeners.insert(client, held + 1);
        Some(Self {
            shared: Arc::clone(shared),
            client,
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut listeners = self.shared.live.listeners();
        if let Some(held) = listeners.get_mut(&self.client) {
            *held -= 1;
            if *held == 0 {
                listeners.remove(&self.client);
            }
        }
    }
}

/// One who listens.
pub(in crate::web) struct Listener {
    place: Place,
    /// The address as it came, which a ban may name.
    client: IpAddr,
    news: broadcast::Receiver<News>,
    /// The kinds it asked for; all without any.
    kinds: Vec<EventKind>,
    missed: Vec<Told>,
    /// The last event it has or passed.
    last: i64,
}

/// The events past `after` and the last one passed.
async fn read(shared: &Arc<Shared>, after: i64, limit: u32) -> Option<(Vec<Told>, i64, i64)> {
    let kinds = kinds(shared);
    let read = Backend::new(Arc::clone(shared))
        .world(move |store, host| {
            let page = store.events().shown_after(after, &kinds, limit)?;
            let mut events = Vec::with_capacity(page.events.len());
            for event in page.events {
                let (id, kind) = (event.id, event.kind);
                let at = event.at.unix_timestamp_nanos() / 1000;
                let mut told = crate::events::told(store, host, event)?;
                if let Some(told) = told.as_object_mut() {
                    // Its number would tell how much else happened, which is not public.
                    told.remove("id");
                }
                if let Some(details) = told["details"].as_object_mut() {
                    details.remove("after_crash");
                }
                let text = format!("id: {at}\nevent: {kind}\ndata: {told}\n\n").into();
                events.push(Told { id, kind, text });
            }
            Ok((events, page.next, page.newest))
        })
        .await;
    match read {
        Ok(read) => Some(read),
        Err(error) => {
            warn!(%error, "the live feed was not read");
            None
        }
    }
}

/// Lets `client` listen; else the refusal.
pub(in crate::web) async fn open(
    shared: &Arc<Shared>,
    api: &Api,
    client: IpAddr,
    request: &Request,
) -> Result<Listener, Response> {
    let taken = api.public.take(client, PUBLIC_PER_MINUTE, Instant::now());
    if !taken.passed {
        return Err(past(taken));
    }
    let query = Form::parse(request.query.as_deref().unwrap_or_default().as_bytes());
    let mut asked = Vec::new();
    for kind in query.get("kinds").unwrap_or_default().split(',') {
        match kind.trim().parse::<EventKind>() {
            Ok(kind) if kind.is_public() => asked.push(kind),
            _ if kind.trim().is_empty() => {}
            _ => {
                let why = "kinds takes rare_drop, contest_won, server_up and server_down, with commas between";
                return Err(error(400, "bad_request", why));
            }
        }
    }
    let Some(place) = Place::take(shared, client) else {
        let why = "too many listen already; close another feed or try again later";
        return Err(error(429, "too_many_requests", why).with_header("Retry-After", "60"));
    };
    if request.head_only {
        return Err(Response::new(200, "text/event-stream", ""));
    }
    // From here on nothing is lost: what is told while the rest is read waits.
    let news = shared.live.news.subscribe();
    let had = request.header("last-event-id").map(str::trim);
    let had = had.and_then(|id| id.parse::<i64>().ok());
    let had =
        had.and_then(|had| OffsetDateTime::from_unix_timestamp_nanos(i128::from(had) * 1000).ok());
    let mut missed = Vec::new();
    let mut last = i64::MAX;
    if let Some(had) = had {
        let had = had.max(OffsetDateTime::now_utc() - AGAIN);
        let found = shared
            .store
            .call(move |store| store.events().last_until(had));
        last = found.await.ok().and_then(Result::ok).ok_or_else(busy)?;
        for _ in 0..PAGES {
            let (events, next, newest) = read(shared, last, PAGE_MAX).await.ok_or_else(busy)?;
            missed.extend(events);
            last = next;
            if next >= newest {
                break;
            }
        }
    } else {
        let (_, _, newest) = read(shared, last, 1).await.ok_or_else(busy)?;
        last = newest;
    }
    Ok(Listener {
        place,
        client,
        news,
        kinds: asked,
        missed,
        last,
    })
}

fn head() -> Response {
    Response::new(200, "text/event-stream", "")
        .with_header("Access-Control-Allow-Origin", "*")
        // nginx would keep it back until there is enough.
        .with_header("X-Accel-Buffering", "no")
}

async fn send(stream: &mut OwnedWriteHalf, text: &str) -> bool {
    let sent = tokio::time::timeout(SLOWEST, stream.write_all(text.as_bytes()));
    matches!(sent.await, Ok(Ok(())))
}

impl Listener {
    fn wants(&self, told: &Told) -> bool {
        self.kinds.is_empty() || self.kinds.contains(&told.kind)
    }

    /// Tells it what happens until it goes, falls behind, or the feed ends.
    pub(in crate::web) async fn run(mut self, stream: TcpStream) {
        let shared = Arc::clone(&self.place.shared);
        let (mut from, mut to) = stream.into_split();
        let mut first = String::from_utf8_lossy(&head().head(None)).into_owned();
        first.push_str("retry: 5000\n\n");
        for told in std::mem::take(&mut self.missed) {
            if self.wants(&told) {
                first.push_str(&told.text);
            }
        }
        if !send(&mut to, &first).await {
            return;
        }
        let mut beats = tokio::time::interval_at(Instant::now() + BEAT, BEAT);
        beats.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut said = [0; 1];
        loop {
            let went = tokio::select! {
                () = shared.shutdown.cancelled() => return,
                // It has nothing more to say, so this is its end.
                _ = from.read(&mut said) => return,
                _ = beats.tick() => {
                    !shared.moderation.denies(self.client) && send(&mut to, ":\n\n").await
                }
                news = self.news.recv() => match news {
                    Ok(News::Told(told)) if told.id <= self.last || !self.wants(&told) => true,
                    Ok(News::Told(told)) => {
                        self.last = told.id;
                        send(&mut to, &told.text).await
                    }
                    Ok(News::End) | Err(_) => false,
                },
            };
            if !went {
                return;
            }
        }
    }
}

/// Reads what happens and hands it to all who listen, until trvd stops.
pub(crate) fn serve(shared: &Arc<Shared>) {
    let task = Arc::clone(shared);
    shared.tracker.spawn(async move {
        let mut looks = tokio::time::interval(LOOK);
        looks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut cursor = None;
        loop {
            tokio::select! {
                () = task.shutdown.cancelled() => return,
                _ = looks.tick() => {}
            }
            if !on(&task) {
                cursor = None;
                let _ = task.live.news.send(News::End);
                continue;
            }
            let after = cursor.unwrap_or(i64::MAX);
            let Some((events, next, newest)) = read(&task, after, PAGE_MAX).await else {
                continue;
            };
            for told in events {
                let _ = task.live.news.send(News::Told(told));
            }
            cursor = Some(if cursor.is_some() { next } else { newest });
        }
    });
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use libretrv_frame::FramingKeys;
    use libretrv_store::{AccountId, Actor, Shows, Store};
    use serde_json::{Value, json};

    use super::*;
    use crate::identity::AuthSettings;
    use crate::server::RunningServer;

    async fn running() -> RunningServer {
        let entry = crate::HubEntry::synthetic(None).unwrap();
        let auth = AuthSettings::libre(&[9; libretrv_codec::SIGNING_KEY_LEN]);
        crate::ServerBuilder::new(FramingKeys::new([1; 16], [2; 16]), "TEST-1")
            .store(Store::open_in_memory().unwrap())
            .hub_entry(Arc::new(entry))
            .auth(auth.with_api("https://trv.example.org"))
            .auth_listen(vec!["127.0.0.1:0".parse().unwrap()])
            .start()
            .await
            .unwrap()
    }

    /// Asks `addr` for the feed with `more` headers, and reads what came with the first answer.
    async fn ask(addr: SocketAddr, query: &str, more: &str) -> (TcpStream, String) {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let request = format!("GET {PATH}{query} HTTP/1.1\r\nHost: x\r\n{more}\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let first = until(&mut stream, "\r\n\r\n").await;
        (stream, first)
    }

    /// What `stream` says up to `end`, or its own end.
    async fn until(stream: &mut TcpStream, end: &str) -> String {
        let mut said = Vec::new();
        let read = async {
            while !String::from_utf8_lossy(&said).ends_with(end) {
                let mut byte = [0];
                if stream.read(&mut byte).await.unwrap_or(0) == 0 {
                    break;
                }
                said.push(byte[0]);
            }
        };
        let read = tokio::time::timeout(Duration::from_secs(10), read).await;
        let said = String::from_utf8(said).unwrap();
        assert!(read.is_ok(), "nothing more after {said:?}");
        said
    }

    async fn event(stream: &mut TcpStream) -> String {
        loop {
            let said = until(stream, "\n\n").await;
            if said.is_empty() || said.starts_with("id: ") {
                return said;
            }
        }
    }

    async fn record(shared: &Shared, kind: EventKind, of: Option<AccountId>, item: &str) {
        let details = json!({ "item": item, "source": "zq", "after_crash": true });
        crate::events::record(shared, kind, of, details).await;
    }

    async fn call(shared: &Arc<Shared>, method: &str, params: Value) {
        let request = libretrv_admin::Request::from_method_params(method, Some(params)).unwrap();
        let backend = Backend::new(Arc::clone(shared));
        backend.dispatch(Actor::server(), request).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn public_events_come_as_they_happen() {
        let server = running().await;
        let (shared, addr) = (Arc::clone(&server.shared), server.auth_addrs()[0]);
        let players = shared.store.call(|store| {
            let admin = Actor::Admin { uid: 7, pid: 1 };
            [
                ("test-glyph-1", "ZqOne", false, false),
                ("test-glyph-2", "ZqTwo", true, true),
                ("test-glyph-3", "ZqThree", true, false),
            ]
            .map(|(glyph, name, profile, off_boards)| {
                let player = store.accounts().allow(admin, glyph, Some(name)).unwrap().id;
                let shows = Shows {
                    profile,
                    off_boards,
                };
                store.visibility().choose(player, shows).unwrap();
                player
            })
        });
        let [private, off_boards, open] = players.await.unwrap();
        // Gone by before the first one listens.
        record(&shared, EventKind::RareDrop, None, "item/before").await;
        let (mut stream, head) = ask(addr, "", "").await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        for line in [
            "text/event-stream",
            "X-Accel-Buffering: no",
            "Allow-Origin: *",
        ] {
            assert!(head.contains(line), "{head}");
        }
        assert!(!head.contains("Content-Length"), "{head}");
        let (mut drops, _) = ask(addr, "?kinds=rare_drop", "").await;

        record(&shared, EventKind::ServerUp, None, "item/zq").await;
        for player in [private, off_boards, open] {
            record(&shared, EventKind::Banned, Some(player), "item/zq").await;
            record(&shared, EventKind::RareDrop, Some(player), "item/zq").await;
        }
        let up = event(&mut stream).await;
        assert!(
            up.contains("event: server_up\n") && !up.contains("after_crash"),
            "{up}"
        );
        let drop = event(&mut stream).await;
        let data = drop.split_once("data: ").unwrap().1;
        let data: Value = serde_json::from_str(data).unwrap();
        assert_eq!(
            (&data["kind"], &data["id"]),
            (&json!("rare_drop"), &Value::Null)
        );
        assert_eq!(
            data["player"]["id"], open.0,
            "the others keep to themselves"
        );
        assert_eq!(event(&mut drops).await, drop);

        // Who comes back gets what it missed, once.
        let last = up
            .lines()
            .next()
            .unwrap()
            .replace("id: ", "Last-Event-ID: ");
        let (mut again, _) = ask(addr, "", &format!("{last}\r\n")).await;
        assert_eq!(event(&mut again).await, drop);
        record(&shared, EventKind::RareDrop, None, "item/next").await;
        for stream in [&mut again, &mut stream, &mut drops] {
            assert!(event(stream).await.contains("item/next"));
        }

        // A part that is off takes its events along.
        call(
            &shared,
            "api.set",
            json!({"on": false, "parts": ["players"]}),
        )
        .await;
        record(&shared, EventKind::RareDrop, None, "item/off").await;
        tokio::time::sleep(2 * LOOK).await;
        record(&shared, EventKind::ServerDown, None, "item/zq").await;
        assert!(event(&mut stream).await.contains("event: server_down"));

        // It ends with trvd.
        server.shutdown().await;
        assert_eq!(event(&mut stream).await, "");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn it_has_limits_and_ends_when_switched_off() {
        let server = running().await;
        let (shared, addr) = (Arc::clone(&server.shared), server.auth_addrs()[0]);
        let (_, wrong) = ask(addr, "?kinds=rare_drop,banned", "").await;
        assert!(wrong.starts_with("HTTP/1.1 400"), "{wrong}");
        let mut open = Vec::new();
        for _ in 0..PER_ADDRESS {
            let (stream, head) = ask(addr, "", "").await;
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
            open.push(stream);
        }
        let (_, full) = ask(addr, "", "").await;
        assert!(
            full.starts_with("HTTP/1.1 429") && full.contains("Retry-After"),
            "{full}"
        );
        drop(open.pop());
        for _ in 0..100 {
            if shared.live.listeners().values().sum::<usize>() < PER_ADDRESS {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let (stream, head) = ask(addr, "", "").await;
        assert!(
            head.starts_with("HTTP/1.1 200"),
            "one that went makes room: {head}"
        );
        open.push(stream);

        for (method, off, on) in [
            (
                "feature.set",
                json!({"on": false, "features": ["live_feed"]}),
                json!({"on": true, "features": ["live_feed"]}),
            ),
            ("api.set", json!({"on": false}), json!({"on": true})),
        ] {
            call(&shared, method, off).await;
            for mut stream in open.drain(..) {
                assert_eq!(event(&mut stream).await, "", "{method}");
            }
            let (_, gone) = ask(addr, "", "").await;
            assert!(gone.starts_with("HTTP/1.1 404"), "{gone}");
            call(&shared, method, on).await;
            let (stream, head) = ask(addr, "", "").await;
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
            open.push(stream);
        }
        server.shutdown().await;
    }
}
