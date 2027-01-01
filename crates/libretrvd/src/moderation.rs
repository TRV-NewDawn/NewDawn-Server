//! Moderation and server operations: bans and the maintenance lock at login, chat mutes, the
//! spam reports admins hear and announcements. Then the message of the day, the scheduled
//! shutdown and the database's backups. Also the addresses of logins, kept
//! `admin.address_days` for alt links, and the live list of denied addresses (`access.deny`),
//! checked as each connection is taken.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ipnet::IpNet;
use libretrv_admin::results::HealthReport;
use libretrv_codec::RawMessage;
use libretrv_store::{
    AccountId, AddressBanRow, MuteChannel, SanctionKind, Store, StoreError, backup,
    network_players::PlayerBan,
};
use time::OffsetDateTime;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::net::lock;
use crate::protocol;
use crate::server::Shared;
use crate::sessions::Session;
use crate::texts::t;
use crate::web::pages::SitePages;
use libretrv_admin::results::{BannedMod, NewsPost};

/// The official countdown before an update: the seconds left at each line. The client lacks the
/// lines' own texts (`$ScheduledShutdown_*`) and shows nothing for them, so each goes out in words
/// ([`countdown_line`]).
pub(crate) const MARKS: [u64; 12] = [
    4 * 3600,
    2 * 3600,
    3600,
    1800,
    900,
    600,
    300,
    180,
    120,
    60,
    30,
    15,
];

/// The seconds left from which a countdown locks logins: its one-minute line says "starting
/// player disconnections" (the line, the lock).
pub(crate) const LOCK_AT: u64 = 60;

/// The exit status of a stop an admin asked to be a restart (`server.shutdown` with `restart`):
/// EX_TEMPFAIL, not 0, so that systemd's `Restart=on-failure` starts trvd again.
pub const EXIT_RESTART: u8 = 75;

/// A chat mute in force on a session ([`Session::muted`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mute {
    /// The one kind of chat it covers; every kind when `None`.
    pub(crate) channel: Option<MuteChannel>,
    /// When it ends; for good when `None`.
    pub(crate) ends: Option<OffsetDateTime>,
}

/// Where and how often trvd copies its database (`store.backup_dir`, `store.backup_keep`,
/// `store.backup_every_h`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupPlan {
    /// The copies' folder; `backups` beside the database when `None`.
    pub dir: Option<PathBuf>,
    /// The newest copies kept.
    pub keep: usize,
    /// The time between automatic copies; none when `None` (an admin's `server.backup` only).
    pub every: Option<Duration>,
}

impl Default for BackupPlan {
    fn default() -> Self {
        Self {
            dir: None,
            keep: 7,
            every: None,
        }
    }
}

/// A countdown to a stop.
struct Countdown {
    at: OffsetDateTime,
    restart: bool,
    cancel: CancellationToken,
}

/// The site settings (`SiteSetting`).
#[derive(Clone, Debug, Default)]
pub(crate) struct Site {
    pub(crate) notice: Option<String>,
    pub(crate) banner: Option<String>,
    pub(crate) banner_link: Option<String>,
    pub(crate) theme: Option<String>,
    pub(crate) discord_app: Option<String>,
    pub(crate) next_build: Option<String>,
    /// The sites whose addresses players may write in chat, once an admin set them.
    pub(crate) chat_links: Option<Vec<String>>,
    /// The launcher's accent and main colour.
    pub(crate) launcher_colours: Option<[String; 2]>,
    pub(crate) banned_mods: Arc<Vec<BannedMod>>,
    pub(crate) pages: SitePages,
    /// The newest first.
    pub(crate) news: Arc<Vec<NewsPost>>,
}

/// What trvd keeps of moderation in memory: the switches (read from the store at the start),
/// the countdown, and the stop it ends in.
pub(crate) struct Moderation {
    /// `server.lock`'s switch, kept in the store too.
    locked: AtomicBool,
    /// A countdown's lock, from its last minute on; in memory only.
    closing: AtomicBool,
    motd: Mutex<Option<String>>,
    /// What the game's Welcome screen says, shared with the worlds.
    pub(crate) welcome: Arc<crate::world::content::WelcomeBoard>,
    /// What the account site and the launcher show (`crate::web`).
    site: Mutex<Site>,
    countdown: Mutex<Option<Countdown>>,
    /// Cancelled when a countdown comes due: `RunningServer::run_until` stops then.
    pub(crate) stop: CancellationToken,
    restart: Arc<AtomicBool>,
    pub(crate) backups: BackupPlan,
    /// The database's file; `None` for a store in memory, which has no backups.
    db_path: Option<PathBuf>,
    backing_up: AtomicBool,
    /// Why the last backup failed.
    backup_failure: Mutex<Option<String>>,
    /// What `server.health` last saw, and when.
    pub(crate) health: tokio::sync::Mutex<Option<(Instant, HealthReport)>>,
    /// The backups being downloaded, by their handle.
    pub(crate) downloads: Mutex<HashMap<String, Download>>,
    /// The address bans in force (`access.deny`), each network with its end; the store keeps
    /// them, and this copy is set again after each change.
    denied: Mutex<Vec<(IpNet, Option<OffsetDateTime>)>>,
    /// Days a login's address is kept (`admin.address_days`); 0 keeps none.
    pub(crate) address_days: u32,
    /// Days the signals are kept (`admin.signal_days`, `crate::signals`).
    pub(crate) signal_days: u32,
}

impl Moderation {
    pub(crate) fn new(
        backups: BackupPlan,
        db_path: Option<PathBuf>,
        locked: bool,
        motd: Option<String>,
        welcome: crate::world::content::WelcomeBoard,
        site: Site,
        (address_days, signal_days): (u32, u32),
    ) -> Self {
        Self {
            denied: Mutex::new(Vec::new()),
            address_days,
            signal_days,
            locked: AtomicBool::new(locked),
            closing: AtomicBool::new(false),
            motd: Mutex::new(motd),
            welcome: Arc::new(welcome),
            site: Mutex::new(site),
            countdown: Mutex::new(None),
            stop: CancellationToken::new(),
            restart: Arc::new(AtomicBool::new(false)),
            backups,
            db_path,
            backing_up: AtomicBool::new(false),
            backup_failure: Mutex::new(None),
            downloads: Mutex::default(),
            health: tokio::sync::Mutex::default(),
        }
    }

    /// Takes `rows`, the address bans in force, as the live deny list.
    pub(crate) fn set_denied(&self, rows: &[AddressBanRow]) {
        let nets = rows.iter().filter_map(|row| {
            let net = row.network.parse::<IpNet>().ok().or_else(|| {
                let ip = row.network.parse::<IpAddr>().ok()?;
                Some(IpNet::from(crate::net::canonical_ip(ip)))
            });
            if net.is_none() {
                warn!(
                    ban = row.id,
                    "an address ban's network does not parse; it is skipped"
                );
            }
            Some((net?, row.ends_at))
        });
        *lock(&self.denied) = nets.collect();
    }

    /// Whether `ip` is in a network denied now.
    pub(crate) fn denies(&self, ip: IpAddr) -> bool {
        let ip = crate::net::canonical_ip(ip);
        let now = OffsetDateTime::now_utc();
        lock(&self.denied)
            .iter()
            .any(|(net, ends)| ends.is_none_or(|end| end > now) && net.contains(&ip))
    }

    /// Whether logins are kept to staff and chat admins: by `server.lock`, or by a countdown's
    /// last minute.
    pub(crate) fn locked(&self) -> bool {
        self.locked.load(Ordering::Relaxed) || self.closing.load(Ordering::Relaxed)
    }

    pub(crate) fn set_locked(&self, on: bool) {
        self.locked.store(on, Ordering::Relaxed);
    }

    pub(crate) fn motd(&self) -> Option<String> {
        lock(&self.motd).clone()
    }

    pub(crate) fn set_motd(&self, motd: Option<String>) {
        *lock(&self.motd) = motd;
    }

    pub(crate) fn site(&self) -> Site {
        lock(&self.site).clone()
    }

    pub(crate) fn set_site(&self, change: impl FnOnce(&mut Site)) {
        change(&mut lock(&self.site));
    }

    /// The countdown's end and whether it is a restart, when one runs.
    pub(crate) fn countdown(&self) -> Option<(OffsetDateTime, bool)> {
        lock(&self.countdown)
            .as_ref()
            .map(|countdown| (countdown.at, countdown.restart))
    }

    /// The flag `main` reads once trvd stopped: whether the stop was a restart.
    pub(crate) fn restart_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.restart)
    }

    /// Why the last backup failed, when it did.
    pub(crate) fn backup_failure(&self) -> Option<String> {
        lock(&self.backup_failure).clone()
    }

    /// The database's file; `None` for a store in memory.
    pub(crate) fn db_path(&self) -> Option<&Path> {
        self.db_path.as_deref()
    }

    /// The backups' folder: `store.backup_dir`, else `backups` beside the database.
    pub(crate) fn backup_dir(&self) -> Option<PathBuf> {
        self.backups.dir.clone().or_else(|| {
            let db = self.db_path.as_ref()?;
            Some(db.parent()?.join("backups"))
        })
    }
}

/// Whether `account` is banned now (`account.ban`), itself or by another character of its
/// player of the Network; a login of it gets `$LoginBanned`.
pub(crate) fn banned(store: &mut Store, account: AccountId) -> Result<bool, StoreError> {
    store.auth().is_banned(account, OffsetDateTime::now_utc())
}

/// What the client of a banned `account` shows, in its player's language: that they are banned,
/// why and until when.
pub(crate) async fn ban_text(shared: &Shared, account: AccountId) -> String {
    let now = OffsetDateTime::now_utc();
    let read = (shared.store).call(move |store| store.auth().ban_of(account, now));
    let ban = read.await.ok().and_then(Result::ok).flatten();
    let language = shared.language_of(account).await;
    crate::texts::speak(language, || worded(ban.as_ref()))
}

fn worded(ban: Option<&PlayerBan>) -> String {
    let mut lines = vec![t!("network.banned").to_owned()];
    if let Some(ban) = ban {
        let told = ban.told.iter();
        lines.extend(told.map(|told| format!("{}: {told}", t!("bans.reason"))));
        let until = ban.ends_at.map(crate::texts::moment);
        let until = until.unwrap_or_else(|| t!("bans.no_end").to_owned());
        lines.push(format!("{}: {until}", t!("bans.until")));
    }
    lines.push(t!("network.banned_wrongly").to_owned());
    lines.join("\n")
}

/// Whether a login of `account` passes the maintenance lock: a chat admin's or moderator's
/// (`admin.chat_accounts`, `admin.moderators`) or staff's, privilege 400 or more
/// (`account.privilege`).
pub(crate) fn passes_lock(shared: &Shared, store: &mut Store, account: AccountId) -> bool {
    if shared.chat_accounts.contains(account) || shared.chat_moderators.contains(&account) {
        return true;
    }
    let privilege = store
        .profile()
        .extra(account, crate::world::host::PRIVILEGE_KEY)
        .ok()
        .flatten()
        .and_then(|privilege| privilege.as_i64())
        .unwrap_or(0);
    privilege >= crate::world::host::STAFF_PRIVILEGE
}

/// The mutes of `account` in force, as a session keeps them.
fn mutes_of(store: &mut Store, account: AccountId) -> Result<Vec<Mute>, StoreError> {
    let now = OffsetDateTime::now_utc();
    let rows = store
        .moderation()
        .in_force(account, SanctionKind::Mute, now)?;
    Ok(rows
        .into_iter()
        .map(|row| Mute {
            channel: row.channel,
            ends: row.ends_at,
        })
        .collect())
}

/// Reads the mutes of `session`'s account into it (at its login, and after an admin's
/// `account.mute` or `account.unmute`); a store that fails leaves it unmuted, logged.
pub(crate) async fn load_mutes(shared: &Shared, session: &Session) {
    let account = session.account.id;
    let mutes = shared
        .store
        .call(move |store| mutes_of(store, account))
        .await;
    match mutes {
        Ok(Ok(mutes)) => session.set_mutes(mutes),
        Ok(Err(error)) => warn!(%error, "the account's chat mutes do not read"),
        Err(error) => warn!(%error, "the account's chat mutes do not read"),
    }
}

/// Whether `session` hears its world's world channel (`crate::chat::leave`), and whether it is
/// muted in its world's world and say channels: the `CHANNEL_JOIN` f2 of
/// their joins (`FUN_1404c0850`: the client prints `$Chat_JoinedMuteChannelFormat`, "Can
/// listen to channel {0}").
pub(crate) fn world_chats(session: &Session) -> crate::protocol::WorldChats {
    crate::protocol::WorldChats {
        hears_world: session.hears_world(),
        muted: [MuteChannel::World, MuteChannel::Say].map(|kind| session.muted(kind).is_some()),
    }
}

/// The line that tells a muted player online of its mute (the official server's is
/// Unknown; `CHAT_ERROR` 9 answers each line it says after).
pub(crate) fn muted_line(channel: Option<MuteChannel>, ends: Option<OffsetDateTime>) -> String {
    let scope = channel.map_or_else(
        || "chat".to_owned(),
        |only| format!("{} chat", only.as_str()),
    );
    match ends {
        Some(end) => format!(
            "An admin muted you in {scope} until {} UTC.",
            crate::moderation::utc_minute(end)
        ),
        None => format!("An admin muted you in {scope}."),
    }
}

/// `at` as `2026-12-06 21:30`.
pub(crate) fn utc_minute(at: OffsetDateTime) -> String {
    let at = at.to_offset(time::UtcOffset::UTC);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute()
    )
}

/// The lines after the login's notices: the message of the day as a system line, when one is
/// set (one or two `#INFO` lines in every official login, their text redacted).
pub(crate) fn login_lines(shared: &Shared, connection: u64) -> Vec<RawMessage> {
    shared
        .moderation
        .motd()
        .map(|motd| protocol::system_line(connection, &motd))
        .into_iter()
        .collect()
}

/// Puts `line(session)` in the chat of every live session, or those assigned to `world`;
/// returns how many.
pub(crate) fn announce(
    shared: &Shared,
    world: Option<libretrv_store::WorldId>,
    line: impl Fn(&Session) -> RawMessage,
) -> u32 {
    let mut told = 0;
    for session in shared.registry.live_sessions() {
        if world.is_some_and(|world| session.assignment().world != world) {
            continue;
        }
        if session.post_line(line(&session)) {
            told += 1;
        }
    }
    told
}

/// Tells the chat admins and moderators online (`admin.chat_accounts`, `admin.moderators`) `text`:
/// a spam report came in, a move past a player's speed.
pub(crate) fn tell_admins(shared: &Shared, text: &str) {
    for session in shared.registry.live_sessions() {
        let account = session.account.id;
        if shared.chat_accounts.contains(account) || shared.chat_moderators.contains(&account) {
            session.post_line(protocol::system_line(session.id, text));
        }
    }
}

/// Starts the countdown to a stop in `seconds` (a restart with `restart`), calling off one that
/// runs. The official lines go at the marks still ahead, with a line of trvd's own first when
/// `seconds` is no mark. Logins are locked from [`LOCK_AT`] seconds on, then the stop comes.
pub(crate) fn schedule_shutdown(shared: &Arc<Shared>, seconds: u64, restart: bool) {
    let at = OffsetDateTime::now_utc() + Duration::from_secs(seconds);
    let cancel = CancellationToken::new();
    let before = lock(&shared.moderation.countdown).replace(Countdown {
        at,
        restart,
        cancel: cancel.clone(),
    });
    if let Some(before) = before {
        before.cancel.cancel();
    }
    info!(seconds, restart, "a shutdown is counting down");
    if !MARKS.contains(&seconds) && seconds > 0 {
        let text = countdown_line(seconds);
        announce(shared, None, |session| {
            protocol::system_line(session.id, &text)
        });
    }
    let end = tokio::time::Instant::now() + Duration::from_secs(seconds);
    if seconds <= LOCK_AT {
        shared.moderation.closing.store(true, Ordering::Relaxed);
    }
    let tracker = shared.tracker.clone();
    let shared = Arc::clone(shared);
    tracker.spawn(async move {
        for mark in MARKS.into_iter().filter(|mark| *mark <= seconds) {
            let due = end - Duration::from_secs(mark);
            tokio::select! {
                () = cancel.cancelled() => return,
                () = shared.shutdown.cancelled() => return,
                () = tokio::time::sleep_until(due) => {}
            }
            if mark <= LOCK_AT {
                shared.moderation.closing.store(true, Ordering::Relaxed);
            }
            let text = countdown_line(mark);
            announce(&shared, None, |session| {
                protocol::system_line(session.id, &text)
            });
        }
        tokio::select! {
            () = cancel.cancelled() => return,
            () = shared.shutdown.cancelled() => return,
            () = tokio::time::sleep_until(end) => {}
        }
        shared.moderation.closing.store(true, Ordering::Relaxed);
        shared.moderation.restart.store(restart, Ordering::Relaxed);
        info!(restart, "the countdown is over; trvd stops");
        shared.moderation.stop.cancel();
    });
}

/// Calls the countdown off: its lock is lifted and the players are told; `false` when
/// none ran.
pub(crate) fn cancel_shutdown(shared: &Shared) -> bool {
    let Some(countdown) = lock(&shared.moderation.countdown).take() else {
        return false;
    };
    countdown.cancel.cancel();
    shared.moderation.closing.store(false, Ordering::Relaxed);
    info!("the countdown was called off");
    announce(shared, None, |session| {
        protocol::system_line(
            session.id,
            "The update was called off; the servers stay up.",
        )
    });
    true
}

/// The line that tells the players of a stop in `seconds`.
fn countdown_line(seconds: u64) -> String {
    let left = spell_seconds(seconds);
    format!("The servers are coming down for an update in {left}.")
}

/// `seconds` in words: `7 minutes 30 seconds`.
fn spell_seconds(seconds: u64) -> String {
    let unit = |n: u64, one: &str| {
        if n == 1 {
            format!("1 {one}")
        } else {
            format!("{n} {one}s")
        }
    };
    let (hours, minutes, rest) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    let parts: Vec<String> = [(hours, "hour"), (minutes, "minute"), (rest, "second")]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, one)| unit(n, one))
        .collect();
    parts.join(" ")
}

/// A backup that an owner downloads.
pub(crate) struct Download {
    /// The owner's id.
    pub(crate) by: i64,
    pub(crate) name: String,
    pub(crate) bytes: u64,
    pub(crate) file: Arc<std::fs::File>,
    pub(crate) last_read: Instant,
}

/// Why a backup was not written.
#[derive(Debug, thiserror::Error)]
pub(crate) enum BackupError {
    #[error("the store is in memory; there is no file to copy")]
    InMemory,
    #[error("a backup is being written")]
    Busy,
    #[error("{0}")]
    Store(#[from] StoreError),
    #[error("the backup's thread failed: {0}")]
    Thread(String),
}

/// Writes a backup of the database (`libretrv_store::backup`) on a blocking thread of its own,
/// while the store goes on; one at a time.
pub(crate) async fn backup(shared: &Shared) -> Result<backup::Written, BackupError> {
    let moderation = &shared.moderation;
    let (Some(db), Some(dir)) = (moderation.db_path.clone(), moderation.backup_dir()) else {
        return Err(BackupError::InMemory);
    };
    if moderation.backing_up.swap(true, Ordering::AcqRel) {
        return Err(BackupError::Busy);
    }
    let keep = moderation.backups.keep;
    let written = tokio::task::spawn_blocking(move || {
        backup::write(&db, &dir, keep, OffsetDateTime::now_utc())
    })
    .await;
    moderation.backing_up.store(false, Ordering::Release);
    *lock(&moderation.backup_failure) = match &written {
        Ok(Ok(_)) => None,
        Ok(Err(error)) => Some(error.to_string()),
        Err(error) => Some(error.to_string()),
    };
    if !matches!(written, Ok(Ok(_))) {
        let failed = libretrv_store::EventKind::BackupFailed;
        crate::events::record(shared, failed, None, serde_json::json!({})).await;
    }
    match written {
        Ok(Ok(written)) => {
            info!(
                path = %written.path.display(),
                bytes = written.bytes,
                kept = written.kept.len(),
                removed = written.removed.len(),
                "database backup written"
            );
            Ok(written)
        }
        Ok(Err(error)) => Err(BackupError::Store(error)),
        Err(error) => Err(BackupError::Thread(error.to_string())),
    }
}

/// How long until the next backup, `every` after the newest one in `dir`, whichever run wrote it.
fn until_backup(dir: Option<&Path>, every: Duration) -> Duration {
    let newest = dir
        .and_then(|dir| backup::list(dir).ok())
        .and_then(|kept| std::fs::metadata(kept.first()?).ok()?.modified().ok());
    let age = newest.map(|at| at.elapsed().unwrap_or_default());
    age.map_or(Duration::ZERO, |age| every.saturating_sub(age))
        .max(BACKUP_SOONEST)
}

/// The shortest wait before a scheduled backup.
const BACKUP_SOONEST: Duration = Duration::from_secs(60);

/// The wait after a scheduled backup that failed.
const BACKUP_AGAIN: Duration = Duration::from_secs(3600);

/// Writes a backup every `store.backup_every_h` hours, audited as trvd's own `server.backup`.
pub(crate) fn serve_backups(shared: &Arc<Shared>) {
    let Some(every) = shared.moderation.backups.every else {
        return;
    };
    let shared = Arc::clone(shared);
    let tracker = shared.tracker.clone();
    tracker.spawn(async move {
        let mut wait = Duration::ZERO;
        loop {
            let dir = shared.moderation.backup_dir();
            wait = wait.max(until_backup(dir.as_deref(), every));
            tokio::select! {
                () = shared.shutdown.cancelled() => return,
                () = tokio::time::sleep(wait) => {}
            }
            let done = backup(&shared).await;
            wait = done
                .as_ref()
                .map_or(BACKUP_AGAIN.min(every), |_| Duration::ZERO);
            let note = match done {
                Ok(written) => format!(
                    "{} ({} bytes, {} kept, {} removed)",
                    written.path.display(),
                    written.bytes,
                    written.kept.len(),
                    written.removed.len()
                ),
                Err(error) => {
                    warn!(%error, "the scheduled database backup failed");
                    format!("failed: {error}")
                }
            };
            let audited = shared
                .store
                .call(move |store| {
                    crate::admin::audit(
                        store,
                        libretrv_store::Actor::server(),
                        "server.backup",
                        "server",
                        &note,
                    )
                })
                .await;
            if !matches!(audited, Ok(Ok(()))) {
                warn!("the scheduled backup's audit row was not written");
            }
        }
    });
}

/// Reads the address bans in force from the store into the live deny list, then ends the
/// sessions whose address it denies; returns how many ended.
pub(crate) async fn load_denied(shared: &Shared) -> Result<usize, String> {
    let now = OffsetDateTime::now_utc();
    let rows = shared
        .store
        .call(move |store| store.moderation().address_bans(false, now))
        .await
        .map_err(|gone| gone.to_string())?
        .map_err(|error| error.to_string())?;
    shared.moderation.set_denied(&rows);
    let mut ended = 0;
    for session in shared.registry.live_sessions() {
        if session
            .address()
            .is_some_and(|ip| shared.moderation.denies(ip))
        {
            shared.registry.end(&session, "an admin denied its address");
            ended += 1;
        }
    }
    Ok(ended)
}

/// Keeps that `account` logged in from `ip` now, for alt links, unless `admin.address_days` is 0.
pub(crate) async fn logged_in_from(shared: &Shared, account: AccountId, ip: IpAddr) {
    if shared.moderation.address_days == 0 {
        return;
    }
    let address = crate::net::canonical_ip(ip).to_string();
    let now = OffsetDateTime::now_utc();
    let kept = shared
        .store
        .call(move |store| store.moderation().logged_in_from(account, &address, now))
        .await;
    if !matches!(kept, Ok(Ok(()))) {
        warn!(%account, "a login's address was not kept");
    }
}

/// Keeps that `account` logged in on the PC with the mark `pc` now, unless `admin.address_days` is 0.
pub(crate) async fn logged_in_on(shared: &Shared, account: AccountId, pc: String) {
    if shared.moderation.address_days == 0 {
        return;
    }
    let now = OffsetDateTime::now_utc();
    let kept = shared
        .store
        .call(move |store| store.moderation().logged_in_on(account, &pc, now))
        .await;
    if !matches!(kept, Ok(Ok(()))) {
        warn!(%account, "the PC of a login was not kept");
    }
}

/// Deletes the login addresses and PCs older than `admin.address_days` (all of them when it is 0) and the
/// bug reports past their age, now and then every hour while trvd runs.
pub(crate) fn serve_address_pruning(shared: &Arc<Shared>) {
    const EVERY: Duration = Duration::from_secs(3600);
    let task = Arc::clone(shared);
    shared.tracker.spawn(async move {
        loop {
            let days = i64::from(task.moderation.address_days);
            let before = OffsetDateTime::now_utc() - time::Duration::days(days);
            let pruned = task
                .store
                .call(move |store| {
                    let now = OffsetDateTime::now_utc();
                    let bugs = store.bug_reports().forget(now)?;
                    if bugs > 0 {
                        info!(bugs, "old bug reports deleted");
                    }
                    let devices = store.auth().forget_devices(before, now)?;
                    Ok::<_, StoreError>(store.moderation().forget_addresses(before)? + devices)
                })
                .await;
            match pruned {
                Ok(Ok(0)) => {}
                Ok(Ok(rows)) => info!(rows, "old login addresses forgotten"),
                _ => warn!("old login addresses were not forgotten"),
            }
            tokio::select! {
                () = task.shutdown.cancelled() => return,
                () = tokio::time::sleep(EVERY) => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_is_due_after_the_newest_file() {
        let every = Duration::from_secs(24 * 3600);
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(until_backup(Some(dir.path()), every), BACKUP_SOONEST);
        let now = OffsetDateTime::now_utc();
        let file = std::fs::File::create(dir.path().join(backup::file_name(now))).unwrap();
        assert!(until_backup(Some(dir.path()), every) > every - BACKUP_SOONEST);
        let hours = |count: u64| std::time::SystemTime::now() - Duration::from_secs(count * 3600);
        file.set_modified(hours(20)).unwrap();
        let left = until_backup(Some(dir.path()), every);
        assert!(left <= Duration::from_secs(4 * 3600) && left > Duration::from_secs(3 * 3600));
        file.set_modified(hours(30)).unwrap();
        assert_eq!(until_backup(Some(dir.path()), every), BACKUP_SOONEST);
    }

    #[test]
    fn countdown_words_and_marks() {
        assert_eq!(spell_seconds(450), "7 minutes 30 seconds");
        assert_eq!(spell_seconds(3661), "1 hour 1 minute 1 second");
        assert!(MARKS.windows(2).all(|pair| pair[0] > pair[1]));
        assert_eq!(
            muted_line(Some(MuteChannel::Global), None),
            "An admin muted you in global chat."
        );
    }

    /// A chosen name is held to the official length, then to the word list; each refusal
    /// answers with the install's key.
    #[test]
    fn refusals_use_official_keys() {
        use libretrv_store::NameRefusal;
        let refusal = |name: &str| {
            NameRefusal::of_form(name)
                .or_else(|| crate::auth::inappropriate(name))
                .map(crate::auth::name_refusal_text)
        };
        assert_eq!(refusal("Ab"), Some("$Name_TooShort"));
        assert_eq!(refusal(&"a".repeat(20)), Some("$Name_TooLong"));
        assert_eq!(refusal("Bad name"), Some("$Name_InvalidCharacter"));
        assert_eq!(refusal("GM_Helper"), Some("$PlayerName_ErrorInappropriate"));
        assert_eq!(refusal(&"a".repeat(19)), None);
        assert_eq!(refusal("Gunslinger"), None);
    }
}
