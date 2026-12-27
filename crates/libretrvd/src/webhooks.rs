//! Tells other programs what happens, at the https addresses admins set (`libretrv_store::webhooks`). A message is
//! signed as Standard Webhooks have it, and its id is the same on each try, so that a receiver can leave out one that
//! comes twice. None goes to an address of this machine or its networks: a name is looked up here, checked, and
//! connected to as it was found, and no redirect is followed.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use base64ct::{Base64, Encoding};
use hmac::{Hmac, KeyInit, Mac};
use libretrv_admin::Feature;
use libretrv_store::webhooks::{Hook, HookFormat};
use libretrv_store::{EventKind, StoreError};
use serde_json::{Value, json};
use sha2::Sha256;
use time::OffsetDateTime;
use tokio::time::MissedTickBehavior;
use tracing::{info, warn};
use ureq::http::Uri;
use ureq::tls::{RootCerts, TlsConfig};
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

use crate::admin::Backend;
use crate::server::Shared;

/// How often the job looks for events to tell of.
const LOOK: Duration = Duration::from_secs(2);
/// How long an address may take for each message.
const LONGEST: Duration = Duration::from_secs(10);
/// How long trvd waits at its stop to say so.
const FAREWELL: Duration = Duration::from_secs(3);
/// The pause between two messages to one address.
const PAUSE: Duration = Duration::from_millis(500);
/// Events of one round.
const ROUND: u32 = 20;
/// Events older than this are not told any more.
const TOO_OLD: time::Duration = time::Duration::days(1);
/// The longest wait that an address may ask for.
const WAIT_MAX: i64 = 6 * 3600;
const KEY_PREFIX: &str = "whsec_";
/// Characters of a name in a message for Discord.
const NAME_MAX: usize = 100;

/// What sends the messages, and which webhooks are being told now.
#[derive(Default)]
pub(crate) struct Sender {
    pub(crate) agent: OnceLock<ureq::Agent>,
    busy: Mutex<HashSet<i64>>,
}

impl Sender {
    fn agent(&self) -> ureq::Agent {
        self.agent.get_or_init(guarded).clone()
    }

    fn busy(&self) -> MutexGuard<'_, HashSet<i64>> {
        self.busy.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Whether `ip` is of the internet at large, and of no tunnel that could lead back here.
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        || a == 0
        || a >= 224
        || (a, b & 0xc0) == (100, 64)
        || (a, b, c) == (192, 0, 0)
        || (a, b, c) == (192, 88, 99)
        || (a, b & 0xfe) == (198, 18))
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let [a, b, ..] = ip.segments();
    let special = (a == 0x2001 && b < 0x200) || (a, b) == (0x2001, 0xdb8);
    // 2002::/16 holds IPv4 addresses, 3fff::/20 is for documentation.
    a & 0xe000 == 0x2000 && !special && a != 0x2002 && (a, b & 0xf000) != (0x3fff, 0)
}

/// Looks names up, and refuses one with any address that is not public.
#[derive(Debug)]
struct Guarded<R>(R);

#[derive(Debug, thiserror::Error)]
#[error("a private address")]
struct Private;

impl<R: Resolver> Resolver for Guarded<R> {
    fn resolve(
        &self,
        uri: &Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let found = self.0.resolve(uri, config, timeout)?;
        if found.iter().all(|found| is_public(found.ip())) {
            Ok(found)
        } else {
            Err(ureq::Error::Other(Box::new(Private)))
        }
    }
}

fn agent_with(resolver: impl Resolver, https_only: bool) -> ureq::Agent {
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::WebPki)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .build();
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(LONGEST))
        .http_status_as_error(false)
        .https_only(https_only)
        .max_redirects(0)
        .max_redirects_will_error(false)
        // One from the environment would look the names up itself.
        .proxy(None)
        .user_agent("LibreTRV")
        .tls_config(tls)
        .build();
    ureq::Agent::with_parts(config, DefaultConnector::default(), resolver)
}

/// Connects to public https addresses alone.
pub(crate) fn guarded() -> ureq::Agent {
    agent_with(Guarded(DefaultResolver::default()), true)
}

/// The host of the webhook address `url`; else why it may not be one.
pub(crate) fn host_of(url: &str) -> Result<String, &'static str> {
    let wrong = "a webhook's address starts with https:// and has a host name";
    let uri: Uri = url.parse().map_err(|_| wrong)?;
    let (Some("https"), Some(authority)) = (uri.scheme_str(), uri.authority()) else {
        return Err(wrong);
    };
    if authority.as_str().contains('@') {
        return Err("a webhook's address holds no user name");
    }
    let host = authority.host().trim_end_matches('.').to_ascii_lowercase();
    let last = host.rsplit('.').next().unwrap_or_default();
    let is_name = host.contains('.')
        && !host.starts_with('[')
        && !last.is_empty()
        && !last.bytes().all(|b| b.is_ascii_digit())
        && !last.starts_with("0x");
    if !is_name || last == "localhost" {
        return Err("a webhook's address has the name of a host on the internet, not a number");
    }
    Ok(host)
}

/// A new signing key, as its receiver keeps it.
pub(crate) fn new_key() -> Result<String, String> {
    let mut key = [0u8; 32];
    crate::token::fill_random(&mut key).map_err(|error| error.to_string())?;
    Ok(format!("{KEY_PREFIX}{}", Base64::encode_string(&key)))
}

/// The signature of `body` with the id `id`, sent at `at`.
fn signature(key: &str, id: &str, at: i64, body: &str) -> Option<String> {
    let key = Base64::decode_vec(key.strip_prefix(KEY_PREFIX)?).ok()?;
    let mut mac = Hmac::<Sha256>::new_from_slice(&key).ok()?;
    mac.update(format!("{id}.{at}.{body}").as_bytes());
    let sum = mac.finalize().into_bytes();
    Some(format!("v1,{}", Base64::encode_string(&sum[..])))
}

/// A player's or an item's name as Discord shows it: no formatting, mention or link of its own.
fn plain(text: &str) -> String {
    let mut shown = String::new();
    for c in text.chars().take(NAME_MAX) {
        match c {
            '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}' => {}
            c if c.is_control() || c.is_whitespace() => shown.push(' '),
            c if c.is_ascii_punctuation() => shown.extend(['\\', c]),
            c => shown.push(c),
        }
    }
    shown
}

/// `event` ([`crate::events::told`]) in one sentence, for Discord.
fn sentence(event: &Value) -> String {
    let (player, details) = (&event["player"], &event["details"]);
    let word = |name: &str| details[name].as_str().unwrap_or_default();
    let who = match (player["name"].as_str(), player["id"].as_i64()) {
        (Some(name), _) => format!("**{}**", plain(name)),
        (None, Some(id)) => format!("Account {id}"),
        _ => "Someone".to_owned(),
    };
    let until = match details["until"].as_str().and_then(|at| at.get(..10)) {
        Some(day) => format!("until {day}"),
        None => "with no end set".to_owned(),
    };
    let kind = event["kind"].as_str().unwrap_or_default();
    match kind.parse::<EventKind>() {
        Ok(EventKind::SignUp) => format!("{who} signed up."),
        Ok(EventKind::SignUpWaiting) => format!("{who} signed up and waits for approval."),
        Ok(EventKind::NewDevice) => format!("{who} signed in from a new device."),
        Ok(EventKind::Disowned) => format!("{who} said that a sign-in was not theirs."),
        Ok(EventKind::Banned) => format!("{who} was banned {until}."),
        Ok(EventKind::Muted) => format!("{who} was muted {until}."),
        Ok(EventKind::TradeBlocked) => format!("{who} was kept from trading {until}."),
        Ok(EventKind::Denied) if player.is_null() => format!("A network was blocked {until}."),
        Ok(EventKind::Denied) => format!("{who} was taken off the allow list."),
        Ok(EventKind::PlayerReport) => format!("{who} was reported."),
        Ok(EventKind::CheatSignal) => format!("Cheat signal, {who}: {}", plain(word("words"))),
        Ok(EventKind::Appeal) => format!("{who} wrote an appeal against their ban."),
        Ok(EventKind::AppRequest) => format!("{who} asked for an app."),
        Ok(EventKind::RareDrop) => {
            let item = details["item_name"].as_str();
            format!("{who} got {}.", plain(item.unwrap_or(word("item"))))
        }
        Ok(EventKind::ContestWon) => format!(
            "{who} came in at place {} in {}.",
            details["rank"],
            plain(word("name"))
        ),
        Ok(EventKind::BackupFailed) => "A backup failed.".to_owned(),
        Ok(EventKind::ServerUp) if details["after_crash"] == true => {
            "The server is up again after a crash.".to_owned()
        }
        Ok(EventKind::ServerUp) => "The server is up.".to_owned(),
        Ok(EventKind::ServerDown) => "The server stopped.".to_owned(),
        _ if kind == TEST => "This is a test.".to_owned(),
        _ => format!("{who}: {}", plain(kind)),
    }
}

/// The kind of the message that `webhook.test` sends.
const TEST: &str = "test";

/// What `format` makes of `event`.
fn body(format: HookFormat, server: &str, event: &Value) -> String {
    match format {
        HookFormat::Json => json!({
            "type": event["kind"],
            "timestamp": event["at"],
            "server": server,
            "data": { "id": event["id"], "player": event["player"], "details": event["details"] },
        }),
        HookFormat::Discord => json!({
            "content": sentence(event),
            "allowed_mentions": { "parse": [] },
        }),
    }
    .to_string()
}

/// Why a message was not taken.
#[derive(Debug)]
struct Refused {
    /// In words for an admin, never with the address.
    why: String,
    /// How long the address asks to be left alone.
    wait: Option<time::Duration>,
    /// The address says that it is there no more.
    gone: bool,
}

impl From<&str> for Refused {
    fn from(why: &str) -> Self {
        Self {
            why: why.to_owned(),
            wait: None,
            gone: false,
        }
    }
}

/// Posts `body` with the id `id` to `hook`.
fn post(agent: &ureq::Agent, hook: &Hook, id: &str, body: &str) -> Result<(), Refused> {
    let at = OffsetDateTime::now_utc().unix_timestamp();
    let signature = signature(&hook.signing_key, id, at, body).ok_or("its secret is broken")?;
    let sent = agent
        .post(&hook.url)
        .header("Content-Type", "application/json")
        .header("webhook-id", id)
        .header("webhook-timestamp", at.to_string())
        .header("webhook-signature", signature)
        .send(body);
    let answer = sent.map_err(|error| match error {
        ureq::Error::HostNotFound | ureq::Error::Io(_) | ureq::Error::ConnectionFailed => {
            Refused::from("its host was not found or does not answer")
        }
        ureq::Error::Timeout(_) => "it did not answer in time".into(),
        ureq::Error::Other(why) if why.is::<Private>() => {
            "its host has a private address, and none of those is told".into()
        }
        _ => "no safe connection to it could be made".into(),
    })?;
    let status = answer.status().as_u16();
    let wait = || {
        let asked = answer.headers().get("retry-after")?.to_str().ok()?;
        let seconds = asked.trim().parse::<i64>().ok()?;
        Some(time::Duration::seconds(seconds.clamp(0, WAIT_MAX)))
    };
    match status {
        200..=299 => Ok(()),
        300..=399 => Err(Refused::from(
            "it leads on to another address, which is not followed",
        )),
        _ => Err(Refused {
            why: format!("it answered {status}"),
            wait: wait(),
            gone: status == 410,
        }),
    }
}

impl Shared {
    async fn post_hook(&self, hook: &Hook, id: String, body: String) -> Result<(), Refused> {
        let (agent, hook) = (self.webhooks.agent(), hook.clone());
        let posted = tokio::task::spawn_blocking(move || post(&agent, &hook, &id, &body));
        posted
            .await
            .unwrap_or_else(|_| Err("the server failed".into()))
    }

    /// Sends `hook` a test; else why it was not taken.
    pub(crate) async fn test_hook(&self, hook: &Hook) -> Result<(), String> {
        let event = json!({
            "id": 0, "kind": TEST, "at": crate::events::time_text(OffsetDateTime::now_utc()),
            "player": null, "details": {},
        });
        let mut id = [0u8; 8];
        crate::token::fill_random(&mut id).map_err(|error| error.to_string())?;
        let id = format!("test_{}", hex::encode(id));
        let body = body(hook.format, &self.auth.name, &event);
        let posted = self.post_hook(hook, id, body).await;
        posted.map_err(|refused| refused.why)
    }
}

/// Whether `hook` is on and as it was read, as an admin can change it at any time.
async fn still_so(shared: &Shared, hook: &Hook) -> bool {
    let id = hook.id;
    let now = shared.store.call(move |store| store.webhooks().get(id));
    let Ok(Ok(now)) = now.await else {
        return false;
    };
    let told = |hook: &Hook| {
        let (url, key) = (hook.url.clone(), hook.signing_key.clone());
        (url, key, hook.format, hook.kinds.clone())
    };
    now.on && told(&now) == told(hook) && shared.feature_on(Feature::Webhooks)
}

/// Tells `hook` of a round of events; whether there may be more now.
async fn tell(shared: &Arc<Shared>, hook: &Hook) -> bool {
    let backend = Backend::new(Arc::clone(shared));
    let (id, after, kinds) = (hook.id, hook.cursor, hook.kinds.clone());
    let read = backend
        .world(move |store, host| {
            let page = store.events().shown_after(after, &kinds, ROUND)?;
            let old = OffsetDateTime::now_utc() - TOO_OLD;
            let fresh = page.events.into_iter().filter(|event| event.at >= old);
            let mut events = Vec::new();
            for event in fresh {
                events.push((event.id, crate::events::told(store, host, event)?));
            }
            Ok((events, page.next, page.newest))
        })
        .await;
    let Ok((events, next, newest)) = read else {
        warn!(webhook = id, "the events for a webhook were not read");
        return false;
    };
    for (event, told) in events {
        if !still_so(shared, hook).await {
            return false;
        }
        let body = body(hook.format, &shared.auth.name, &told);
        let posted = shared.post_hook(hook, format!("evt_{event}"), body).await;
        let now = OffsetDateTime::now_utc();
        let (went, noted) = match posted {
            Ok(()) => {
                let noted = shared.store.call(move |store| {
                    let moved = store.webhooks().moved(id, event, Some(now));
                    moved.map(|()| true)
                });
                (true, noted.await)
            }
            Err(refused) => {
                let why = refused.why.clone();
                warn!(webhook = id, why, "a webhook was not told");
                let noted = shared.store.call(move |store| {
                    let how = (refused.wait, refused.gone);
                    store.webhooks().failed(id, &refused.why, how, now)
                });
                (false, noted.await)
            }
        };
        match noted {
            Ok(Ok(true)) if went => {}
            Ok(Ok(true)) => return false,
            Ok(Ok(false)) => {
                warn!(webhook = id, "a webhook failed for too long and is off now");
                return false;
            }
            Ok(Err(error)) => {
                warn!(webhook = id, %error, "how a webhook stands was not noted");
                return false;
            }
            Err(_) => return false,
        }
        tokio::time::sleep(PAUSE).await;
    }
    if next > after {
        let moved = shared
            .store
            .call(move |store| store.webhooks().moved(id, next, None))
            .await;
        return matches!(moved, Ok(Ok(()))) && next < newest;
    }
    false
}

async fn due(shared: &Shared) -> Vec<Hook> {
    let now = OffsetDateTime::now_utc();
    let due = shared
        .store
        .call(move |store| store.webhooks().due(now))
        .await;
    match due {
        Ok(Ok(due)) => due,
        Ok(Err(error)) => {
            warn!(%error, "the webhooks were not read");
            Vec::new()
        }
        Err(_) => Vec::new(),
    }
}

/// Passes over what happened while the feature was off.
async fn skip(shared: &Shared) -> Result<(), StoreError> {
    let skipped = shared.store.call(|store| store.webhooks().skip()).await;
    skipped.unwrap_or(Ok(()))
}

/// Tells the webhooks what happens until trvd stops, each on its own, so that a slow one holds up no other.
pub(crate) fn serve(shared: &Arc<Shared>) {
    let task = Arc::clone(shared);
    shared.tracker.spawn(async move {
        let mut looks = tokio::time::interval(LOOK);
        looks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut was_off = false;
        loop {
            tokio::select! {
                () = task.shutdown.cancelled() => return,
                _ = looks.tick() => {}
            }
            if !task.feature_on(Feature::Webhooks) {
                was_off = true;
                continue;
            }
            if was_off {
                if let Err(error) = skip(&task).await {
                    warn!(%error, "the webhooks were not set to now");
                    continue;
                }
                was_off = false;
            }
            for hook in due(&task).await {
                if !task.webhooks.busy().insert(hook.id) {
                    continue;
                }
                let shared = Arc::clone(&task);
                task.tracker.spawn(async move {
                    tokio::select! {
                        () = shared.shutdown.cancelled() => {}
                        _ = tell(&shared, &hook) => {}
                    }
                    shared.webhooks.busy().remove(&hook.id);
                });
            }
        }
    });
}

/// Tells the webhooks at once that the server stops; one that takes too long is told once it is up again.
pub(crate) async fn farewell(shared: &Arc<Shared>) {
    if !shared.feature_on(Feature::Webhooks) {
        return;
    }
    let mut telling = tokio::task::JoinSet::new();
    for hook in due(shared).await {
        if hook.kinds.contains(&EventKind::ServerDown) {
            let shared = Arc::clone(shared);
            telling.spawn(async move {
                let mut hook = hook;
                while tell(&shared, &hook).await {
                    let id = hook.id;
                    let now = shared.store.call(move |store| store.webhooks().get(id));
                    let Ok(Ok(now)) = now.await else {
                        return;
                    };
                    hook = now;
                }
            });
        }
    }
    let told = async { while telling.join_next().await.is_some() {} };
    if tokio::time::timeout(FAREWELL, told).await.is_err() {
        info!("not every webhook was told of the stop in time");
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener};
    use std::sync::mpsc::{Receiver, Sender as Channel, channel};

    use libretrv_frame::FramingKeys;
    use libretrv_store::webhooks::NewHook;
    use libretrv_store::{Actor, Shows, Store};
    use ureq::unversioned::resolver::ArrayVec;

    use super::*;
    use crate::server::RunningServer;

    /// Finds one address for every name.
    #[derive(Debug)]
    struct Always(SocketAddr);

    impl Resolver for Always {
        fn resolve(
            &self,
            _: &Uri,
            _: &ureq::config::Config,
            _: NextTimeout,
        ) -> Result<ResolvedSocketAddrs, ureq::Error> {
            let mut found: ResolvedSocketAddrs = ArrayVec::from_fn(|_| self.0);
            found.push(self.0);
            Ok(found)
        }
    }

    /// A receiver that gives the answers sent to it, else 204; and what it got.
    fn receiver() -> (
        SocketAddr,
        Channel<&'static str>,
        Receiver<(String, String)>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (answers, next_answer) = channel::<&'static str>();
        let (tell, got) = channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut read = Vec::new();
                let (head, body) = loop {
                    let mut part = [0; 4096];
                    let size = stream.read(&mut part).unwrap_or(0);
                    if size == 0 {
                        break (String::new(), String::new());
                    }
                    read.extend_from_slice(&part[..size]);
                    let text = String::from_utf8_lossy(&read).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let head = head.to_ascii_lowercase();
                    let length = head.split("content-length: ").nth(1).unwrap();
                    let length: usize = length.lines().next().unwrap().parse().unwrap();
                    if body.len() >= length {
                        break (head, body.to_owned());
                    }
                };
                if head.is_empty() {
                    continue;
                }
                let status = next_answer.try_recv().unwrap_or("204 No Content");
                let answer =
                    format!("HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
                stream.write_all(answer.as_bytes()).unwrap();
                if tell.send((head, body)).is_err() {
                    return;
                }
            }
        });
        (addr, answers, got)
    }

    async fn running(addr: SocketAddr) -> RunningServer {
        let entry = crate::HubEntry::synthetic(None).unwrap();
        let server = crate::ServerBuilder::new(FramingKeys::new([1; 16], [2; 16]), "TEST-1")
            .store(Store::open_in_memory().unwrap())
            .hub_entry(Arc::new(entry))
            .start()
            .await
            .unwrap();
        let agent = agent_with(Always(addr), false);
        assert!(server.shared.webhooks.agent.set(agent).is_ok());
        server
    }

    async fn add(shared: &Shared, name: &str, format: HookFormat, key: &str) -> i64 {
        let hook = NewHook {
            name: name.to_owned(),
            to: Some((format!("http://{name}.example.org/zq"), "zq".to_owned())),
            format,
            kinds: vec![EventKind::RareDrop, EventKind::ServerDown],
        };
        let key = key.to_owned();
        let added = shared
            .store
            .call(move |store| store.webhooks().add(Actor::server(), "Zq", &hook, &key));
        added.await.unwrap().unwrap()
    }

    async fn drop_of(shared: &Shared, item: &str) {
        let details = json!({ "item": item, "source": "zq" });
        crate::events::record(shared, EventKind::RareDrop, None, details).await;
    }

    async fn hook(shared: &Shared, id: i64) -> Hook {
        let got = shared.store.call(move |store| store.webhooks().get(id));
        got.await.unwrap().unwrap()
    }

    async fn until(shared: &Shared, id: i64, is: impl Fn(&Hook) -> bool) -> Hook {
        for _ in 0..200 {
            let now = hook(shared, id).await;
            if is(&now) {
                return now;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the webhook never came there");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_event_is_told_signed_and_again_after_a_failure() {
        let (addr, answers, got) = receiver();
        let server = running(addr).await;
        let shared = Arc::clone(&server.shared);
        drop_of(&shared, "item/before").await;
        let key = new_key().unwrap();
        answers.send("500 Oops").unwrap();
        let id = add(&shared, "json", HookFormat::Json, &key).await;
        drop_of(&shared, "item/zq").await;
        let failed = until(&shared, id, |hook| hook.tries == 1).await;
        assert!(failed.on && failed.why.contains("500"), "{}", failed.why);
        let first = got.recv().unwrap();
        assert!(
            first.1.contains("item/zq"),
            "nothing from before it was added"
        );
        let now = OffsetDateTime::now_utc();
        assert!(failed.next_at.unwrap() > now);

        // Its next try, now.
        assert!(tell(&shared, &failed).await || hook(&shared, id).await.tries == 0);
        let (head, body) = got.recv().unwrap();
        let of = |head: &str, name: &str| {
            let line = head.lines().find_map(|line| line.strip_prefix(name));
            line.unwrap().trim_start_matches(": ").to_owned()
        };
        assert_eq!(of(&head, "webhook-id"), of(&first.0, "webhook-id"));
        assert_eq!(body, first.1);
        let at = of(&head, "webhook-timestamp").parse().unwrap();
        let own = signature(&key, &of(&head, "webhook-id"), at, &body).unwrap();
        assert_eq!(of(&head, "webhook-signature"), own.to_ascii_lowercase());
        let told: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(told["type"], "rare_drop");
        assert_eq!(told["data"]["player"], Value::Null);

        // It says so itself when the server stops.
        server.shutdown().await;
        let (_, last) = got.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(last.contains("server_down"), "{last}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_redirect_is_not_followed_and_gone_is_off() {
        let (addr, answers, got) = receiver();
        let server = running(addr).await;
        let shared = Arc::clone(&server.shared);
        answers
            .send("302 Found\r\nlocation: http://other.example.org/zq")
            .unwrap();
        let id = add(&shared, "discord", HookFormat::Discord, &new_key().unwrap()).await;
        drop_of(&shared, "@everyone **zq**").await;
        let failed = until(&shared, id, |hook| hook.tries == 1).await;
        assert!(failed.why.contains("another address"), "{}", failed.why);
        let (_, body) = got.recv().unwrap();
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["content"], "Someone got \\@everyone \\*\\*zq\\*\\*.");
        assert_eq!(body["allowed_mentions"], json!({ "parse": [] }));
        assert!(got.try_recv().is_err(), "nobody else was asked");

        answers.send("410 Gone").unwrap();
        tell(&shared, &failed).await;
        assert!(!hook(&shared, id).await.on);
        assert!(got.recv().is_ok());
        assert!(!tell(&shared, &failed).await);
        assert!(got.try_recv().is_err(), "one that is off is told nothing");
        server.shutdown().await;
        assert!(got.try_recv().is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_hidden_player_is_left_out() {
        let (addr, _answers, got) = receiver();
        let server = running(addr).await;
        let shared = Arc::clone(&server.shared);
        let id = add(&shared, "json", HookFormat::Json, &new_key().unwrap()).await;
        let (hidden, open) = shared
            .store
            .call(|store| {
                let admin = Actor::Admin { uid: 7, pid: 1 };
                let mut made = |glyph, name, profile| {
                    let player = store.accounts().allow(admin, glyph, Some(name)).unwrap().id;
                    let shows = Shows {
                        profile,
                        off_boards: false,
                        ..Shows::default()
                    };
                    store.visibility().choose(player, shows).unwrap();
                    player
                };
                (
                    made("test-glyph-1", "ZqOne", false),
                    made("test-glyph-2", "ZqTwo", true),
                )
            })
            .await
            .unwrap();
        for player in [hidden, open] {
            let details = json!({ "item": "item/zq", "source": "zq" });
            crate::events::record(&shared, EventKind::RareDrop, Some(player), details).await;
        }
        until(&shared, id, |hook| hook.sent_at.is_some()).await;
        let (_, body) = got.recv().unwrap();
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["data"]["player"]["id"], open.0);
        assert!(got.try_recv().is_err());
        server.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn nothing_is_told_while_the_feature_is_off() {
        let (addr, _answers, got) = receiver();
        let server = running(addr).await;
        let shared = Arc::clone(&server.shared);
        let id = add(&shared, "json", HookFormat::Json, &new_key().unwrap()).await;
        let switch = async |on: bool| {
            let set = json!({ "on": on, "features": ["webhooks"] });
            let set = libretrv_admin::Request::from_method_params("feature.set", Some(set));
            let backend = Backend::new(Arc::clone(&shared));
            let done = backend.dispatch(Actor::server(), set.unwrap()).await;
            done.unwrap();
        };
        switch(false).await;
        tokio::time::sleep(LOOK + LOOK / 2).await;
        let failed = shared.store.call(move |store| {
            let long_ago = OffsetDateTime::now_utc() - time::Duration::days(3);
            store.webhooks().failed(id, "zq", (None, false), long_ago)
        });
        assert!(failed.await.unwrap().unwrap());
        drop_of(&shared, "item/off").await;
        tokio::time::sleep(LOOK + LOOK / 2).await;
        assert!(got.try_recv().is_err());
        let before = hook(&shared, id).await.cursor;
        switch(true).await;
        let well = until(&shared, id, |hook| hook.cursor > before).await;
        assert_eq!((well.tries, well.failing_since), (0, None));
        drop_of(&shared, "item/on").await;
        until(&shared, id, |hook| hook.sent_at.is_some()).await;
        assert!(got.recv().unwrap().1.contains("item/on"));
        assert!(got.try_recv().is_err());
        server.shutdown().await;
    }

    /// More hidden events than one round holds, just before the stop.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_stop_is_told_past_many_hidden_events() {
        let (addr, _answers, got) = receiver();
        let server = running(addr).await;
        let shared = Arc::clone(&server.shared);
        add(&shared, "json", HookFormat::Json, &new_key().unwrap()).await;
        let recorded = shared.store.call(|store| {
            let admin = Actor::Admin { uid: 7, pid: 1 };
            let hidden = store.accounts().allow(admin, "test-glyph-1", Some("ZqOne"));
            let hidden = hidden.unwrap().id;
            for _ in 0..3 * ROUND {
                let details = json!({ "item": "item/zq", "source": "zq" });
                let mut events = store.events();
                events
                    .record(EventKind::RareDrop, Some(hidden), &details)
                    .unwrap();
            }
        });
        recorded.await.unwrap();
        server.shutdown().await;
        let (_, last) = got.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(last.contains("server_down"), "{last}");
    }

    #[test]
    fn only_addresses_of_the_internet_are_told() {
        for private in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "192.0.0.1",
            "198.18.0.1",
            "203.0.113.5",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:8.8.8.8",
            "::127.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::1",
            "2001::1",
            "2001:db8::1",
            "3fff::1",
            "fc00::1",
            "fd12::1",
            "fe80::1",
            "ff02::1",
        ] {
            assert!(!is_public(private.parse().unwrap()), "{private}");
        }
        for public in [
            "8.8.8.8",
            "172.32.0.1",
            "100.128.0.1",
            "2606:4700::1111",
            "2a01:4f8::1",
        ] {
            assert!(is_public(public.parse().unwrap()), "{public}");
        }
        let (addr, _answers, got) = receiver();
        let agent = agent_with(Guarded(Always(addr)), false);
        let hook = Hook {
            id: 1,
            name: "Zq".to_owned(),
            url: "http://hooks.example.org/zq-token".to_owned(),
            host: "hooks.example.org".to_owned(),
            format: HookFormat::Json,
            kinds: Vec::new(),
            signing_key: new_key().unwrap(),
            created_by: "Zq".to_owned(),
            cursor: 0,
            on: true,
            tries: 0,
            failing_since: None,
            next_at: None,
            why: String::new(),
            sent_at: None,
        };
        let refused = post(&agent, &hook, "zq", "{}").unwrap_err();
        assert!(refused.why.contains("private"), "{}", refused.why);
        assert!(got.try_recv().is_err());
        let refused = post(&guarded(), &hook, "zq", "{}").unwrap_err();
        assert!(!refused.why.contains("zq-token"));
        assert!(got.try_recv().is_err(), "http is refused");
    }

    #[test]
    fn an_address_is_https_with_a_name() {
        assert_eq!(
            host_of("https://Hooks.Example.org/api?x=1").unwrap(),
            "hooks.example.org"
        );
        for wrong in [
            "http://hooks.example.org/zq",
            "hooks.example.org",
            "https://127.0.0.1/zq",
            "https://2130706433/",
            "https://0x7f.1/",
            "https://0177.0.0.1/",
            "https://[::1]/",
            "https://localhost/",
            "https://a.localhost/",
            "https://intranet/",
            "https://rick@hooks.example.org/",
            "https:///zq",
            "ftp://hooks.example.org/",
            "",
        ] {
            assert!(host_of(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_signature_is_as_standard_webhooks_has_it() {
        // The example of the specification.
        let key = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
        let id = "msg_p5jXN8AQM9LWM0D4loKWxJek";
        let own = signature(key, id, 1_614_265_330, r#"{"test": 2432232314}"#);
        assert_eq!(
            own.unwrap(),
            "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE="
        );
    }

    #[test]
    fn every_kind_has_words() {
        for kind in EventKind::ALL.iter().filter(|kind| kind.is_for_staff()) {
            let event = json!({
                "kind": kind.as_str(), "player": { "id": 7, "name": "[Zq](x) @here" },
                "details": { "rank": 1, "until": null },
            });
            let said = sentence(&event);
            assert!(said.ends_with(['.', ' ']), "{kind}: {said}");
            assert!(!said.contains(" @here") && !said.contains("](x)"), "{said}");
        }
    }
}
