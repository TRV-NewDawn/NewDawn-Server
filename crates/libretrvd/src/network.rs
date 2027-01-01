//! Puts this server on the Network, the list of servers that launchers show. The server makes a
//! UUID and an Ed25519 key once; the Network knows it by them, and nobody else sees either.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};
use libretrv_admin::Feature;
use libretrv_admin::http::Response;
use libretrv_admin::network::{GameFiles, NetworkCard, NetworkState};
use libretrv_store::{AccountId, SiteSecret, SiteSetting, Store, StoreError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::MissedTickBehavior;
use tracing::{debug, info, warn};
use zeroize::Zeroizing;

use crate::server::Shared;

/// How often the Network hears from the server.
const AGAIN: Duration = Duration::from_secs(60);
/// How often it is told of the bans that it knows, for it may have lost them.
const TOLD_AGAIN: Duration = Duration::from_secs(60 * 60);
/// The most banned players that it is told of.
const BANS_MOST: u32 = 20_000;
/// The most updates of the log, and bytes of it, that a Network takes.
const UPDATES_MOST: (i64, usize) = (50, 500 * 1024);
/// How long trvd waits at its stop to take itself off the list.
const FAREWELL: Duration = Duration::from_secs(3);
/// The largest picture that the Network takes.
const PICTURE_MAX: u64 = 2 << 20;

/// The Network that this build was made for.
const USUAL: Option<&str> = option_env!("TRVD_NETWORK");

/// What the server says of itself, and the names that it made.
#[derive(Clone)]
pub(crate) struct Kept {
    uuid: String,
    card: NetworkCard,
    key: SigningKey,
}

#[derive(Serialize, Deserialize)]
struct Text {
    uuid: String,
    card: NetworkCard,
}

/// 16 random bytes as a UUID of version 4.
fn uuid(mut dice: [u8; 16]) -> String {
    dice[6] = dice[6] & 0x0f | 0x40;
    dice[8] = dice[8] & 0x3f | 0x80;
    let text = hex::encode(dice);
    let (a, rest) = text.split_at(8);
    let (b, rest) = rest.split_at(4);
    let (c, rest) = rest.split_at(4);
    let (d, e) = rest.split_at(4);
    format!("{a}-{b}-{c}-{d}-{e}")
}

impl Kept {
    pub(crate) fn new(card: NetworkCard) -> Result<Self, String> {
        let mut dice = [0; 16];
        let mut seed = Zeroizing::new([0; 32]);
        for bytes in [&mut dice[..], &mut seed[..]] {
            crate::token::fill_random(bytes).map_err(|error| error.to_string())?;
        }
        Ok(Self {
            uuid: uuid(dice),
            card,
            key: SigningKey::from_bytes(&seed),
        })
    }

    pub(crate) fn with(self, card: NetworkCard) -> Self {
        Self { card, ..self }
    }

    /// What the store keeps, without the key.
    pub(crate) fn text(&self) -> String {
        let text = Text {
            uuid: self.uuid.clone(),
            card: self.card.clone(),
        };
        serde_json::to_string(&text).unwrap_or_default()
    }

    pub(crate) fn secret(&self) -> Zeroizing<String> {
        Zeroizing::new(hex::encode(Zeroizing::new(self.key.to_bytes())))
    }

    fn read(text: &str, key: &str) -> Option<Self> {
        let Text { uuid, card } = serde_json::from_str(text).ok()?;
        let mut seed = Zeroizing::new([0; 32]);
        hex::decode_to_slice(key, &mut seed[..]).ok()?;
        let key = SigningKey::from_bytes(&seed);
        Some(Self { uuid, card, key })
    }

    /// The Network's own address.
    pub(crate) fn address(&self) -> &str {
        &self.card.network
    }

    /// How many characters one Network account may have here.
    pub(crate) fn characters(&self) -> u32 {
        self.card.characters
    }

    /// Whether they may be in the game at the same time.
    pub(crate) fn together(&self) -> bool {
        self.card.together
    }

    fn host(&self) -> &str {
        self.card.network.trim_start_matches("https://")
    }

    fn public(&self) -> String {
        hex::encode(self.key.verifying_key().as_bytes())
    }

    fn sign(&self, text: &str) -> String {
        hex::encode(self.key.sign(text.as_bytes()).to_bytes())
    }

    /// The headers of a request that does `what` with `body` at `time`.
    fn headers(&self, what: &str, time: i64, body: &str) -> [(&'static str, String); 3] {
        let sum = hex::encode(Sha256::digest(body));
        let host = self.host();
        let text = format!("newdawn-network\n1\n{what}\n{host}\n{time}\n{sum}");
        [
            ("X-Network-Key", self.public()),
            ("X-Network-Time", time.to_string()),
            ("X-Network-Signature", self.sign(&text)),
        ]
    }
}

/// The logo or banner that the owner put beside the server's data.
struct Picture {
    sum: String,
    bytes: Vec<u8>,
}

#[derive(Default)]
struct Now {
    kept: Option<Kept>,
    state: Option<String>,
    verified: bool,
    trouble: Option<String>,
    at: Option<libretrv_admin::Timestamp>,
    last: i64,
}

/// Why the Network did not do what it was asked.
#[derive(Debug)]
pub(crate) enum Trouble {
    Silent,
    Refused(String),
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Silent => "The Network does not answer.",
            Self::Refused(why) => why,
        })
    }
}

/// This server's place on the Network.
#[derive(Default)]
pub(crate) struct Network {
    now: Mutex<Now>,
    agent: OnceLock<ureq::Agent>,
    telling: tokio::sync::Mutex<()>,
    changed: tokio::sync::Notify,
    /// The mark of the PC that each account last came from. A restart forgets them, and ends the
    /// games that they are for.
    pcs: Mutex<HashMap<AccountId, String>>,
}

impl Network {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn kept(&self) -> Option<Kept> {
        self.now().kept.clone()
    }

    pub(crate) fn keep(&self, kept: Kept) {
        self.now().kept = Some(kept);
    }

    pub(crate) fn came_from(&self, account: AccountId, pc: &str) {
        crate::net::lock(&self.pcs).insert(account, pc.to_owned());
    }

    pub(crate) fn pc_of(&self, account: AccountId) -> Option<String> {
        crate::net::lock(&self.pcs).get(&account).cloned()
    }

    /// The accounts that last came from `pc`.
    pub(crate) fn on_pc(&self, pc: &str) -> Vec<AccountId> {
        let pcs = crate::net::lock(&self.pcs);
        let there = pcs.iter().filter(|(_, last)| *last == pc);
        there.map(|(account, _)| *account).collect()
    }

    /// Has the Network told soon of a ban, its end or a change of the update log.
    pub(crate) fn something_changed(&self) {
        self.changed.notify_one();
    }

    pub(crate) fn state(&self) -> NetworkState {
        let now = self.now();
        NetworkState {
            card: now.kept.as_ref().map(|kept| kept.card.clone()),
            usual: USUAL.map(str::to_owned),
            uuid: now.kept.as_ref().map(|kept| kept.uuid.clone()),
            state: now.state.clone(),
            verified: now.verified,
            trouble: now.trouble.clone(),
            at: now.at,
        }
    }
}

fn load(store: &mut Store) -> Result<Option<Kept>, StoreError> {
    let mut kept = store.moderation();
    let text = kept.site_setting(SiteSetting::Network)?;
    let key = kept.site_secret(SiteSecret::NetworkKey)?;
    let (Some(text), Some(key)) = (text, key) else {
        return Ok(None);
    };
    let read = Kept::read(&text, &key);
    if read.is_none() {
        warn!("what is kept for the Network cannot be read");
    }
    Ok(read)
}

fn picture(shared: &Shared, kind: &str) -> Option<Picture> {
    let folder = &shared.auth.pictures;
    let find = |end: &str| {
        let file = folder.join(format!("{kind}.{end}"));
        let size = std::fs::metadata(&file).ok()?.len();
        (size <= PICTURE_MAX).then(|| std::fs::read(file).ok())?
    };
    let bytes = ["png", "jpg", "webp"].into_iter().find_map(find)?;
    let sum = hex::encode(Sha256::digest(&bytes));
    Some(Picture { sum, bytes })
}

/// What the Network is told; else why the server cannot be on the list.
fn card(shared: &Shared, kept: &Kept) -> Result<Value, &'static str> {
    let launcher = shared.launcher.as_ref();
    let launcher = launcher.ok_or("this server has no launcher")?;
    let files = match kept.card.files {
        GameFiles::Official => "official",
        GameFiles::Own if launcher.has_files() => "own",
        GameFiles::Own => "none",
    };
    let players = u32::try_from(shared.registry.summaries().len()).unwrap_or(u32::MAX);
    let sum = |kind| picture(shared, kind).map(|picture| picture.sum);
    Ok(json!({
        "uuid": kept.uuid,
        "address": launcher.login().trim_end_matches('/'),
        "game": launcher.game(),
        "name": launcher.name(),
        "description": kept.card.description,
        "region": kept.card.region,
        "language": kept.card.language,
        "tags": kept.card.tags,
        "players": match kept.card.room {
            0 => players,
            room => players.min(room),
        },
        "max": kept.card.room,
        "login": match shared.feature_on(Feature::NetworkAccounts) {
            true => "network",
            false => "own",
        },
        "files": files,
        "build": launcher.build(),
        "version": crate::web::launcher::version_now(),
        "open": shared.sign_up_rules().open(),
        "logo": sum("logo"),
        "banner": sum("banner"),
        "colours": crate::web::launcher::colours(shared),
    }))
}

/// Sends `body` to `address` to do `what`, and gives what the Network answered.
fn send(
    agent: &ureq::Agent,
    kept: &Kept,
    (address, what): (&str, &str),
    time: i64,
    body: &str,
) -> Result<Value, Trouble> {
    let mut request = agent
        .post(address)
        .header("Content-Type", "application/json");
    for (name, value) in kept.headers(what, time, body) {
        request = request.header(name, value);
    }
    let mut answer = request.send(body).map_err(|_| Trouble::Silent)?;
    let status = answer.status().as_u16();
    let said = answer
        .body_mut()
        .with_config()
        .limit(16 * 1024)
        .read_to_string();
    let said: Value = serde_json::from_str(&said.unwrap_or_default()).unwrap_or_default();
    match status {
        200 => Ok(said),
        500.. => Err(Trouble::Silent),
        _ => Err(Trouble::Refused(match said["error"].as_str() {
            Some(why) => why.chars().filter(|c| !c.is_control()).take(300).collect(),
            None => format!("The Network answered {status}."),
        })),
    }
}

async fn ask(
    shared: &Arc<Shared>,
    kept: Kept,
    (path, what): (&'static str, &'static str),
    body: String,
) -> Result<Value, Trouble> {
    let agent = match &shared.auth.network_at {
        Some(_) => crate::captcha::web_agent(),
        None => (shared.network.agent)
            .get_or_init(crate::webhooks::guarded)
            .clone(),
    };
    let at = shared.auth.network_at.as_ref();
    let address = format!("{}/v1/{path}", at.unwrap_or(&kept.card.network));
    let time = {
        let mut now = shared.network.now();
        // Each request is later than the one before, or the Network takes it for a copy.
        now.last = crate::tower::now_ms().max(now.last + 1);
        now.last
    };
    let sent =
        tokio::task::spawn_blocking(move || send(&agent, &kept, (&address, what), time, &body));
    sent.await.unwrap_or(Err(Trouble::Silent))
}

/// The player that the Network made `pass` for; the same player has another id elsewhere.
pub(crate) async fn player(shared: &Arc<Shared>, pass: &str) -> Result<String, Trouble> {
    let kept = shared.network.kept().ok_or(Trouble::Silent)?;
    let body = json!({ "pass": pass }).to_string();
    let said = ask(shared, kept, ("passes/check", "pass"), body).await?;
    let is_id =
        |id: &&str| (16..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric());
    let id = said["player"].as_str().filter(is_id);
    id.map(str::to_owned).ok_or(Trouble::Silent)
}

/// Tells the Network how the server is now, when it is on the list.
pub(crate) async fn tell(shared: &Arc<Shared>) {
    if !shared.feature_on(Feature::NetworkList) {
        return;
    }
    let _turn = shared.network.telling.lock().await;
    let Some(kept) = shared.network.kept() else {
        return;
    };
    let said = match card(shared, &kept) {
        Ok(card) => ask(shared, kept, ("announce", "announce"), card.to_string()).await,
        Err(why) => Err(Trouble::Refused(why.to_owned())),
    };
    let mut now = shared.network.now();
    match said {
        Ok(said) => {
            let state = said["state"].as_str().map(str::to_owned);
            if now.state != state {
                info!(state, "the Network knows this server");
            }
            now.state = state;
            now.verified = said["verified"] == true;
            now.trouble = None;
            now.at = Some(libretrv_admin::Timestamp::now());
        }
        Err(why) => {
            let why = why.to_string();
            if now.trouble.as_ref() != Some(&why) {
                warn!(why, "the Network did not take this server");
            }
            now.trouble = Some(why);
        }
    }
}

/// The bans that a Network was told of.
struct ToldBans {
    network: String,
    players: Vec<String>,
    at: tokio::time::Instant,
}

/// Tells the Network which of its players are banned here, by the ids that this server knows them
/// by, when that changed. It gives them no passes to play with; the server refuses them itself too.
async fn tell_bans(shared: &Arc<Shared>, told: &mut Option<ToldBans>) {
    let Some(kept) = (shared.network.kept()).filter(|_| shared.plays_by_network()) else {
        return;
    };
    let now = time::OffsetDateTime::now_utc();
    let read = shared
        .store
        .call(move |store| store.auth().banned_players(now, BANS_MOST));
    let Ok(Ok(players)) = read.await else {
        warn!("the bans for the Network were not read");
        return;
    };
    let network = kept.address().to_owned();
    if let Some(told) = told
        && told.at.elapsed() < TOLD_AGAIN
        && told.network == network
        && told.players == players
    {
        return;
    }
    let body = json!({ "players": players }).to_string();
    match ask(shared, kept, ("bans", "bans"), body).await {
        Ok(_) => {
            info!(players = players.len(), "the Network knows who is banned");
            let at = tokio::time::Instant::now();
            *told = Some(ToldBans {
                network,
                players,
                at,
            });
        }
        Err(why) => debug!(%why, "the Network did not take the bans"),
    }
}

/// The newest of `updates` that a Network takes, as it wants them.
fn log(updates: &[libretrv_admin::Update]) -> String {
    let mut size = 0;
    let updates = updates.iter().map(|one| {
        let at = one.at.map(time::OffsetDateTime::from);
        json!({
            "of": one.of,
            "version": one.version,
            "title": one.title,
            "at": at.map_or(0, |at| at.unix_timestamp() * 1000),
            "changes": one.changes,
        })
    });
    let updates = updates.take_while(|one| {
        size += one.to_string().len() + 1;
        size <= UPDATES_MOST.1
    });
    json!({ "updates": updates.collect::<Vec<_>>() }).to_string()
}

/// The update log that a Network was given.
struct ToldUpdates {
    network: String,
    log: String,
    at: tokio::time::Instant,
}

/// Gives the Network the update log for launchers when that changed; an empty one while the feature
/// is off.
async fn tell_updates(shared: &Arc<Shared>, told: &mut Option<ToldUpdates>) {
    let Some(kept) = shared.network.kept() else {
        return;
    };
    let mut log_now = log(&[]);
    if shared.feature_on(Feature::UpdateLog) {
        let load = |store: &mut Store| crate::admin::updates::load(store, UPDATES_MOST.0);
        let Ok(Ok(updates)) = shared.store.call(load).await else {
            warn!("the update log was not read");
            return;
        };
        log_now = log(&updates);
    }
    let network = kept.address().to_owned();
    if let Some(told) = told
        && told.at.elapsed() < TOLD_AGAIN
        && told.network == network
        && told.log == log_now
    {
        return;
    }
    match ask(shared, kept, ("updates", "updates"), log_now.clone()).await {
        Ok(_) => {
            info!(bytes = log_now.len(), "the Network has the update log");
            let at = tokio::time::Instant::now();
            *told = Some(ToldUpdates {
                network,
                log: log_now,
                at,
            });
        }
        Err(why) => debug!(%why, "the Network did not take the update log"),
    }
}

async fn leave(shared: &Arc<Shared>) {
    let Some(kept) = shared.network.kept() else {
        return;
    };
    match ask(shared, kept, ("leave", "leave"), String::new()).await {
        Ok(_) => shared.network.now().state = None,
        Err(why) => info!(%why, "the Network was not told that the server leaves"),
    }
}

/// Keeps the server on the list until trvd stops, and takes it off when the feature is switched off.
pub(crate) fn serve(shared: &Arc<Shared>) {
    let task = Arc::clone(shared);
    shared.tracker.spawn(async move {
        match task.store.call(load).await {
            Ok(Ok(Some(kept))) => task.network.keep(kept),
            Ok(Ok(None)) => {}
            _ => warn!("the settings of the Network were not read"),
        }
        let mut looks = tokio::time::interval(Duration::from_secs(5));
        looks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut told: Option<tokio::time::Instant> = None;
        let (mut told_bans, mut told_updates) = (None, None);
        loop {
            let mut changed = tokio::select! {
                () = task.shutdown.cancelled() => return,
                () = task.network.changed.notified() => true,
                _ = looks.tick() => false,
            };
            let on = task.feature_on(Feature::NetworkList);
            if !on && told.take().is_some() {
                leave(&task).await;
            }
            if on && told.is_none_or(|told| told.elapsed() >= AGAIN) {
                told = Some(tokio::time::Instant::now());
                tokio::select! {
                    () = task.shutdown.cancelled() => return,
                    () = tell(&task) => changed = true,
                }
            }
            if on && changed {
                tokio::select! {
                    () = task.shutdown.cancelled() => return,
                    () = async {
                        tell_bans(&task, &mut told_bans).await;
                        tell_updates(&task, &mut told_updates).await;
                    } => {}
                }
            }
        }
    });
}

/// Takes the server off the list at once as it stops.
pub(crate) async fn farewell(shared: &Arc<Shared>) {
    let listed = shared.network.now().state.is_some();
    if listed && shared.feature_on(Feature::NetworkList) {
        let _ = tokio::time::timeout(FAREWELL, leave(shared)).await;
    }
}

/// `GET /network/proof?challenge=`: shows the Network that this address is the server's own.
pub(crate) fn proof(shared: &Shared, query: Option<&str>) -> Response {
    let challenge = query.and_then(|query| query.strip_prefix("challenge="));
    let is_one = |text: &&str| text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit());
    let (Some(challenge), Some(kept)) = (challenge.filter(is_one), shared.network.kept()) else {
        return Response::text(404, "not found");
    };
    let Some(launcher) = &shared.launcher else {
        return Response::text(404, "not found");
    };
    let address = launcher.login().trim_end_matches('/');
    let host = kept.host();
    let text = format!("newdawn-network\n1\nproof\n{host}\n{address}\n{challenge}");
    Response::json(
        200,
        &json!({ "key": kept.public(), "signature": kept.sign(&text) }),
    )
}

/// `GET /network/logo` and `/network/banner`.
pub(crate) fn shown_picture(shared: &Shared, kind: &str) -> Response {
    match picture(shared, kind) {
        Some(picture) => Response::new(200, "application/octet-stream", picture.bytes),
        None => Response::text(404, "not found"),
    }
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signature, Verifier};

    use super::*;

    fn kept() -> Kept {
        Kept::new(NetworkCard {
            network: "https://network.example.org".into(),
            description: String::new(),
            region: "europe".into(),
            language: "en".into(),
            tags: vec!["PvE".into()],
            room: 50,
            files: GameFiles::Own,
            characters: 6,
            together: true,
        })
        .unwrap()
    }

    #[test]
    fn what_was_kept_before_characters_is_read() {
        let kept = kept();
        let old = kept
            .text()
            .replace(",\"characters\":6,\"together\":true", "");
        assert_ne!(old, kept.text());
        let card = Kept::read(&old, &kept.secret()).unwrap().card;
        assert_eq!((card.characters, card.together), (6, true));
    }

    #[test]
    fn it_stays_the_same_server() {
        let first = kept();
        let again = Kept::read(&first.text(), &first.secret()).unwrap();
        assert_eq!((&again.uuid, again.public()), (&first.uuid, first.public()));
        assert!(!first.text().contains(first.secret().as_str()));
        assert_ne!(kept().uuid, first.uuid);
        assert_eq!(uuid([0xff; 16]), "ffffffff-ffff-4fff-bfff-ffffffffffff");
    }

    #[test]
    fn a_request_is_signed_for_one_network() {
        let kept = kept();
        let [(_, key), (_, time), (_, signature)] = kept.headers("announce", 7, "{}");
        assert_eq!((key, time), (kept.public(), "7".to_owned()));
        let signature = Signature::from_slice(&hex::decode(signature).unwrap()).unwrap();
        let text = "newdawn-network\n1\nannounce\nnetwork.example.org\n7\n\
44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a";
        assert!(
            kept.key
                .verifying_key()
                .verify(text.as_bytes(), &signature)
                .is_ok()
        );
    }
}
