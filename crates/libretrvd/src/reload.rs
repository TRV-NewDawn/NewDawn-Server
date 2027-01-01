//! `server.reload` (`trvctl server reload`, and SIGHUP): trvd.yaml and the world data files read
//! again without a restart, and a patched client let in. All of it is trvd's design, not a copy
//! of the official server.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use libretrv_admin::data_files::{DataFile, DataFileRow, DataFiles, DataText, DataWhen};
use libretrv_admin::operations::ReloadReport;
use libretrv_content::fingerprint::BuildFingerprint;
use libretrv_store::AccountId;
use libretrv_world::WorldContent;
use libretrv_world::data::Data;
use serde_norway::Value;
use tracing::{info, warn};

use crate::config::Config;
use crate::data_files::{self, Texts};
use crate::server::Shared;
use crate::store_actor::WorldHandle;
use crate::world::content::RewardsData;
use crate::world::host::WorldHost;

/// trvd.yaml's keys a reload applies at once; every other takes a restart.
pub(crate) const LIVE: [&str; 5] = [
    "access.allowed_cidrs",
    "admin.chat_accounts",
    "store.item_log_days",
    "world.chaos_forge_event",
    "world.data_dir",
];

/// How often [`serve`] reads the install's manifest for a patch.
pub(crate) const PATCH_CHECK: Duration = Duration::from_secs(60);

/// A value a reload may swap; readers take the one current.
pub(crate) struct Live<T>(Arc<RwLock<Arc<T>>>);

impl<T> Clone for Live<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> Live<T> {
    pub(crate) fn new(value: T) -> Self {
        Self::shared(Arc::new(value))
    }

    pub(crate) fn shared(value: Arc<T>) -> Self {
        Self(Arc::new(RwLock::new(value)))
    }

    /// The value now.
    pub(crate) fn get(&self) -> Arc<T> {
        Arc::clone(&self.0.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// The value from now on.
    pub(crate) fn set(&self, value: Arc<T>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = value;
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for Live<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.get().fmt(f)
    }
}

/// The client build trvd lets in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Build {
    /// The install's manifest version.
    pub manifest: String,
    /// The digest of its executable.
    pub exe: String,
    /// The protocol profile's build.
    pub profile: String,
}

impl Build {
    /// The build of `fingerprint`, served with the profile of `profile`.
    #[must_use]
    pub fn of(fingerprint: &BuildFingerprint, profile: &str) -> Self {
        Self {
            manifest: fingerprint.manifest_version.clone(),
            exe: fingerprint.exe_sha256.to_string(),
            profile: profile.to_owned(),
        }
    }
}

/// trvd.yaml as trvd was started from it ([`crate::ServerBuilder::reload_from`]).
pub struct ConfigSource {
    /// The file.
    pub path: PathBuf,
    /// What it held at start.
    pub config: Config,
    /// The client build let in at start.
    pub build: Build,
}

/// What a reload reads again, and the live settings it keeps.
pub(crate) struct Reloader {
    path: Option<PathBuf>,
    state: tokio::sync::Mutex<State>,
    /// `store.item_log_days` (`crate::operations`).
    pub(crate) item_log_days: AtomicU32,
    /// Whether trvd.yaml names a `world.data_dir` ([`libretrv_admin::Need::DataDir`]).
    has_data_dir: AtomicBool,
}

struct State {
    /// trvd.yaml as trvd runs it: its keys at start, the live ones as the last reload set them.
    applied: Option<(Config, Value)>,
    /// `world.data_dir` as trvd runs it.
    data_dir: Option<PathBuf>,
    /// The texts trvd runs with, by file.
    texts: Texts,
    build: Option<Build>,
}

impl Reloader {
    /// Of trvd started from `source` (none in tests), its data read from `data_dir`'s `texts`.
    pub(crate) fn new(
        source: Option<ConfigSource>,
        data_dir: Option<PathBuf>,
        texts: Texts,
        item_log_days: u32,
    ) -> Self {
        let (path, applied, build) = match source {
            Some(source) => {
                let value = std::fs::read_to_string(&source.path)
                    .ok()
                    .and_then(|text| serde_norway::from_str(&text).ok())
                    .unwrap_or(Value::Null);
                (
                    Some(source.path),
                    Some((source.config, value)),
                    Some(source.build),
                )
            }
            None => (None, None, None),
        };
        Self {
            has_data_dir: AtomicBool::new(data_dir.is_some()),
            path,
            state: tokio::sync::Mutex::new(State {
                applied,
                data_dir,
                texts,
                build,
            }),
            item_log_days: AtomicU32::new(item_log_days),
        }
    }

    /// Whether trvd.yaml names a folder of data files.
    pub(crate) fn has_data_dir(&self) -> bool {
        self.has_data_dir.load(Ordering::Relaxed)
    }

    /// Whether trvd was started from a configuration file, which [`serve`] watches.
    pub(crate) fn has_file(&self) -> bool {
        self.path.is_some()
    }
}

/// The data of `texts`, which must keep `running`'s roster of mobs.
fn parse(texts: &Texts, running: &WorldContent) -> Result<Data, String> {
    let data = Data::parse_files(&|file| texts.get(file).map_or("", String::as_str))
        .map_err(|error| format!("world data: {error}"))?;
    let roster = |data: &Data| -> Vec<(String, String)> {
        data.roster()
            .map(|(_, mob)| (mob.name.clone(), mob.prefab.to_string()))
            .collect()
    };
    if roster(&data) != roster(&running.data) {
        return Err(
            "mobs.yaml: its roster of mobs (their names and prefabs, in order) is not the \
             built-in one, which cannot change"
                .into(),
        );
    }
    if let Some(chest) = running.unread_chest(&data) {
        return Err(format!("delves/loot.yaml: there is no chest {chest}"));
    }
    Ok(data)
}

/// `content` with the data of `dir` at start, and the texts trvd runs with.
pub(crate) fn data_at_start(
    content: Arc<WorldContent>,
    dir: Option<&Path>,
) -> Result<(Arc<WorldContent>, Texts), String> {
    let mut texts = data_files::read(dir)?;
    for (file, text) in &mut texts {
        if let Some(started) = data_files::started_with(file) {
            started.clone_into(text);
        }
    }
    if (Data::FILES.iter()).all(|file| {
        texts
            .get(file)
            .is_some_and(|t| t == data_files::builtin(file))
    }) {
        return Ok((content, texts));
    }
    let data = parse(&texts, &content)?;
    Ok((Arc::new(content.with_data(data)), texts))
}

/// What a folder's files change, read and checked.
struct Change {
    texts: Texts,
    /// The files that change what trvd runs with.
    files: Vec<&'static str>,
    /// The start files that differ from what trvd started with.
    restart: Vec<&'static str>,
    content: Option<Arc<WorldContent>>,
    rewards: Option<Arc<RewardsData>>,
    notes: Vec<String>,
}

/// What `texts` change of what trvd runs with; an error if trvd could not run with them.
fn change(shared: &Shared, state: &State, texts: Texts) -> Result<Change, String> {
    let rewards = data_files::checked(&texts)?;
    let (restart, files): (Vec<_>, Vec<_>) = (texts.keys().copied())
        .filter(|file| texts.get(file) != state.texts.get(file))
        .partition(|file| data_files::when(file) == DataWhen::Restart);
    let mut notes = Vec::new();
    let mut content = None;
    if files.iter().any(|file| Data::FILES.contains(file)) {
        let running = shared.world_content.get();
        let data = parse(&texts, &running)?;
        let unknown = running.unknown_drops(&data);
        notes.extend(
            (unknown.iter()).map(|(file, item)| {
                format!("{file}: the game has no item {item}, so nobody gets it")
            }),
        );
        if data.forge().auras != libretrv_world::forge::ForgeData::at_start().auras {
            notes.push("forge.yaml: its auras change when the server starts again".to_owned());
        }
        content = Some(Arc::new(running.with_data(data)));
    }
    let rewards = files
        .contains(&data_files::REWARDS)
        .then(|| Arc::new(rewards));
    Ok(Change {
        texts,
        files,
        restart,
        content,
        rewards,
        notes,
    })
}

/// Runs trvd with `change` and says so in `report`.
async fn apply_change(
    shared: &Shared,
    state: &mut State,
    change: Change,
    report: &mut ReloadReport,
) {
    let named = |files: &[&'static str]| files.iter().map(|file| (*file).to_owned()).collect();
    report.data_files = named(&change.files);
    report.data_restart = named(&change.restart);
    report.notes.extend(change.notes);
    if let Some(rewards) = change.rewards {
        let recipe = Arc::clone(&rewards);
        shared.threads.edit_recipe(move |r| r.rewards = recipe);
        on_hosts(shared, move |host| host.set_rewards(Arc::clone(&rewards))).await;
    }
    if let Some(content) = change.content {
        let before = shared.world_content.get();
        shared.world_content.set(Arc::clone(&content));
        shared
            .threads
            .edit_recipe(|recipe| recipe.content = Arc::clone(&content));
        let drops_alone = (change.files.iter()).all(|file| data_files::when(file) == DataWhen::Now);
        if drops_alone {
            report.worlds_kept = set_drops(shared, &before, &content).await;
        } else {
            set_content(shared, content).await;
            report.worlds_kept = u64::try_from(shared.worlds.all().len()).unwrap_or(u64::MAX);
        }
    }
    for file in &change.files {
        if let Some(text) = change.texts.get(file) {
            state.texts.insert(file, text.clone());
        }
    }
    if !change.files.is_empty() {
        info!(files = ?change.files, "data files read again");
    }
}

/// Sets `content` for the worlds made from now on.
async fn set_content(shared: &Shared, content: Arc<WorldContent>) {
    if shared.mobs.is_some() {
        // The mobs' births read their stats from the catalog's data (`!spawn`, the spawner).
        let catalog = Arc::new(crate::world::content::MobCatalog::of(
            &content.prefabs,
            &content.data,
        ));
        let recipe = Arc::clone(&catalog);
        shared.threads.edit_recipe(move |r| r.mobs = Some(recipe));
        on_hosts(shared, move |host| host.set_mobs(Arc::clone(&catalog))).await;
    }
    on_hosts(shared, move |host| host.set_content(Arc::clone(&content))).await;
}

/// Sets `content` for every world that runs with `before`; how many keep older content.
async fn set_drops(
    shared: &Shared,
    before: &Arc<WorldContent>,
    content: &Arc<WorldContent>,
) -> u64 {
    let mut kept = 0;
    for host in hosts(shared) {
        let (before, content) = (Arc::clone(before), Arc::clone(content));
        let older = host.call_world(move |_, host| host.set_drops(&before, &content));
        // A thread gone meanwhile had no world left to change.
        kept += older.await.unwrap_or_default();
    }
    u64::try_from(kept).unwrap_or(u64::MAX)
}

/// Every host: the store thread's, and each world thread's while worlds have threads.
fn hosts(shared: &Shared) -> Vec<WorldHandle> {
    let mut hosts: Vec<WorldHandle> = vec![shared.store.clone().into()];
    if shared.threads.threaded() {
        hosts.extend(shared.worlds.hosts());
    }
    hosts
}

/// Runs `job` on every host; a thread gone meanwhile had no world left to change.
async fn on_hosts<F>(shared: &Shared, job: F)
where
    F: Fn(&mut WorldHost) + Clone + Send + 'static,
{
    for host in hosts(shared) {
        let job = job.clone();
        let _gone = host.call_world(move |_, host| job(host)).await;
    }
}

/// trvd.yaml's keys, `section.key`, whose values differ between `old` and `new`, in order.
fn changed_keys(old: &Value, new: &Value) -> Vec<String> {
    let flat = |value: &Value| -> BTreeMap<String, Value> {
        let mut flat = BTreeMap::new();
        let Some(sections) = value.as_mapping() else {
            return flat;
        };
        for (section, body) in sections {
            let section = section.as_str().unwrap_or_default();
            match body.as_mapping() {
                Some(keys) => {
                    for (key, value) in keys {
                        let key = key.as_str().unwrap_or_default();
                        flat.insert(format!("{section}.{key}"), value.clone());
                    }
                }
                None => {
                    flat.insert(section.to_owned(), body.clone());
                }
            }
        }
        flat
    };
    let (old, new) = (flat(old), flat(new));
    let mut keys: Vec<String> = old
        .keys()
        .chain(new.keys())
        .filter(|key| old.get(*key) != new.get(*key))
        .cloned()
        .collect();
    keys.sort();
    keys.dedup();
    keys
}

/// `key`'s value in `from` written into `into` (taken out where `from` lacks it).
fn copy_key(into: &mut Value, from: &Value, key: &str) {
    let Some((section, name)) = key.split_once('.') else {
        return;
    };
    let value = from.get(section).and_then(|body| body.get(name)).cloned();
    if !into.is_mapping() {
        *into = Value::Mapping(serde_norway::Mapping::new());
    }
    let Some(sections) = into.as_mapping_mut() else {
        return;
    };
    let body = sections
        .entry(Value::from(section))
        .or_insert_with(|| Value::Mapping(serde_norway::Mapping::new()));
    if let Some(body) = body.as_mapping_mut() {
        match value {
            Some(value) => {
                body.insert(Value::from(name), value);
            }
            None => {
                body.remove(name);
            }
        }
    }
}

/// The build of the install `config` names, when it is not `running`: with its framing keys
/// and version check.
fn patched(
    config: &Config,
    running: Option<&Build>,
) -> Result<Option<(Build, libretrv_frame::FramingKeys, String)>, String> {
    let fingerprint = crate::startup::fingerprint(config).map_err(|error| error.to_string())?;
    if running.is_some_and(|build| {
        build.manifest == fingerprint.manifest_version
            && build.exe == fingerprint.exe_sha256.to_string()
    }) {
        return Ok(None);
    }
    let profile =
        crate::startup::select_profile(config, &fingerprint).map_err(|error| error.to_string())?;
    let (keys, _) =
        crate::startup::load_keys(config, &profile).map_err(|error| error.to_string())?;
    let build = Build::of(&fingerprint, &profile.build);
    Ok(Some((build, keys, profile.version_check.value)))
}

/// Lets `build` in from now on.
fn let_in(
    shared: &Shared,
    state: &mut State,
    (build, keys, version_check): (Build, libretrv_frame::FramingKeys, String),
) {
    shared.conn.keys.set(Arc::new(keys));
    shared.version_check.set(Arc::new(version_check));
    info!(
        build = %build.manifest,
        profile = %build.profile,
        "a patched client build is let in from now on"
    );
    crate::moderation::tell_admins(
        shared,
        &format!(
            "The client build {} is let in from now on; its new content takes a restart.",
            build.manifest
        ),
    );
    state.build = Some(build);
}

/// Reads trvd.yaml, the data files and the install again and applies what may change live.
pub(crate) async fn reload(shared: &Shared) -> Result<ReloadReport, String> {
    let reloader = &shared.reload;
    let mut state = reloader.state.lock().await;
    let mut report = ReloadReport::default();

    // All read and checked before anything changes.
    let config = match (&reloader.path, &state.applied) {
        (Some(path), Some((_, applied))) => {
            let text = std::fs::read_to_string(path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            let config = Config::parse(&text, path).map_err(|error| error.to_string())?;
            let value: Value = serde_norway::from_str(&text).map_err(|error| error.to_string())?;
            let changed = changed_keys(applied, &value);
            let (live, restart): (Vec<String>, Vec<String>) = changed
                .into_iter()
                .partition(|key| LIVE.contains(&key.as_str()));
            report.applied = live;
            report.restart = restart;
            Some((config, value))
        }
        _ => {
            report
                .notes
                .push("trvd was started without a configuration file: trvd.yaml not read".into());
            None
        }
    };
    let data_dir = match &config {
        Some((config, _)) => config.world.data_dir.clone(),
        None => state.data_dir.clone(),
    };
    let change = change(shared, &state, data_files::read(data_dir.as_deref())?)?;
    let install = config
        .as_ref()
        .map(|(config, _)| config.clone())
        .or_else(|| state.applied.as_ref().map(|(config, _)| config.clone()));
    let running = state.build.clone();
    let build = match install {
        Some(install) => tokio::task::spawn_blocking(move || patched(&install, running.as_ref()))
            .await
            .map_err(|error| error.to_string())?,
        None => Ok(None),
    };

    if let Some((config, value)) = config {
        apply_config(shared, &mut state, &config, &value, &report.applied).await;
    }
    reloader
        .has_data_dir
        .store(data_dir.is_some(), Ordering::Relaxed);
    state.data_dir = data_dir;
    apply_change(shared, &mut state, change, &mut report).await;
    match build {
        Ok(Some(patched)) => {
            let_in(shared, &mut state, patched);
            report.build_changed = true;
        }
        Ok(None) => {}
        Err(error) => report
            .notes
            .push(format!("the install could not be read again: {error}")),
    }
    report.build = state.build.as_ref().map(|build| build.manifest.clone());
    if !report.restart.is_empty() {
        warn!(keys = ?report.restart, "trvd.yaml changed in keys that take a restart");
    }
    Ok(report)
}

/// Why a data file could not be shown or changed.
pub(crate) enum DataError {
    /// There is no such file, or no such text of it.
    Missing(String),
    /// trvd cannot do it, or could not run with it.
    Refused(String),
}

impl From<String> for DataError {
    fn from(why: String) -> Self {
        Self::Refused(why)
    }
}

fn named(name: &str) -> Result<&'static str, DataError> {
    data_files::named(name).ok_or_else(|| DataError::Missing(format!("no data file {name:?}")))
}

/// `file` as it stands in the folder, and its text.
fn row(state: &State, file: &'static str) -> Result<(DataFileRow, String), String> {
    let dir = state.data_dir.as_deref();
    let own = match dir {
        Some(dir) => data_files::own_text(dir, file)?,
        None => None,
    };
    let text = own
        .clone()
        .unwrap_or_else(|| data_files::builtin(file).to_owned());
    let when = data_files::when(file);
    let row = DataFileRow {
        file: file.to_owned(),
        when,
        builtin_moved: match dir {
            Some(dir) if own.is_some() => data_files::builtin_moved(dir, file)?,
            _ => false,
        },
        own: own.is_some(),
        waits: state.texts.get(file) != Some(&text),
        before: match dir {
            Some(dir) => data_files::before(dir, file)?.is_some_and(|before| before != text),
            None => false,
        },
        bytes: u64::try_from(text.len()).unwrap_or(u64::MAX),
    };
    Ok((row, text))
}

/// `data.files`.
pub(crate) async fn data_rows(shared: &Shared) -> Result<DataFiles, DataError> {
    let state = shared.reload.state.lock().await;
    let files = data_files::all().into_iter();
    let files: Result<Vec<DataFileRow>, String> = files
        .map(|file| row(&state, file).map(|(row, _)| row))
        .collect();
    Ok(DataFiles {
        folder: state.data_dir.is_some(),
        files: files?,
    })
}

/// `data.show`.
pub(crate) async fn data_file(
    shared: &Shared,
    name: &str,
    which: DataText,
) -> Result<DataFile, DataError> {
    let file = named(name)?;
    let state = shared.reload.state.lock().await;
    let (row, current) = row(&state, file)?;
    let hash = data_files::hash(&current);
    let text = match which {
        DataText::Current => current,
        _ => other_text(&state, file, which)?,
    };
    Ok(DataFile { row, text, hash })
}

/// The built-in text of `file`, or the one before its last change.
fn other_text(state: &State, file: &'static str, which: DataText) -> Result<String, DataError> {
    match (which, state.data_dir.as_deref()) {
        (DataText::Builtin, _) => Ok(data_files::builtin(file).to_owned()),
        (DataText::Before, Some(dir)) => data_files::before(dir, file)?
            .ok_or_else(|| DataError::Missing(format!("{file} was never changed here"))),
        _ => Err(DataError::Missing(format!("{file} was never changed here"))),
    }
}

/// `data.check`: what `text` as the file `name` would do; nothing changes.
pub(crate) async fn check_data(
    shared: &Shared,
    name: &str,
    text: String,
) -> Result<(DataWhen, Vec<String>), DataError> {
    let file = named(name)?;
    let state = shared.reload.state.lock().await;
    let mut texts = data_files::read(state.data_dir.as_deref())?;
    texts.insert(file, text);
    let notes = change(shared, &state, texts)?.notes;
    Ok((data_files::when(file), notes))
}

/// What a data file gets.
pub(crate) enum NewText {
    /// This text.
    Text(String),
    /// One it had.
    Of(DataText),
}

/// `data.save` and `data.restore`: the file `name`, whose text has the hash `over`, gets `new`,
/// and trvd runs with the folder's files. trvd.yaml is not read.
pub(crate) async fn save_data(
    shared: &Shared,
    name: &str,
    over: Option<&str>,
    new: NewText,
) -> Result<ReloadReport, DataError> {
    let file = named(name)?;
    let mut state = shared.reload.state.lock().await;
    let Some(dir) = state.data_dir.clone() else {
        return Err(DataError::Refused(
            "trvd.yaml names no folder for the data files (world.data_dir)".to_owned(),
        ));
    };
    let (_, current) = row(&state, file)?;
    if over.is_some_and(|over| data_files::hash(&current) != over) {
        return Err(DataError::Refused(format!(
            "{file} was changed by someone else meanwhile; open it again"
        )));
    }
    let text = match new {
        NewText::Text(text) => text,
        NewText::Of(which) => other_text(&state, file, which)?,
    };
    let mut texts = data_files::read(Some(&dir))?;
    texts.insert(file, text.clone());
    let change = change(shared, &state, texts)?;
    data_files::put(&dir, file, &text)?;
    let mut report = ReloadReport::default();
    apply_change(shared, &mut state, change, &mut report).await;
    report.build = state.build.as_ref().map(|build| build.manifest.clone());
    Ok(report)
}

/// Applies `config`'s live `keys`, and keeps them as trvd runs them.
async fn apply_config(
    shared: &Shared,
    state: &mut State,
    config: &Config,
    value: &Value,
    keys: &[String],
) {
    let Some((applied, applied_value)) = state.applied.as_mut() else {
        return;
    };
    for key in keys {
        match key.as_str() {
            "admin.chat_accounts" => {
                let admins: Vec<AccountId> = config
                    .admin
                    .chat_accounts
                    .iter()
                    .map(|&id| AccountId(id))
                    .collect();
                shared.chat_accounts.set(admins.iter().copied());
                let recipe = admins.clone();
                shared
                    .threads
                    .edit_recipe(move |r| r.admins.clone_from(&recipe));
                on_hosts(shared, move |host| host.set_admins(admins.iter().copied())).await;
                applied
                    .admin
                    .chat_accounts
                    .clone_from(&config.admin.chat_accounts);
            }
            "access.allowed_cidrs" => {
                shared.acl.set(config.access.allowed_cidrs.clone());
                applied
                    .access
                    .allowed_cidrs
                    .clone_from(&config.access.allowed_cidrs);
            }
            "world.chaos_forge_event" => {
                let on = config.world.chaos_forge_event;
                shared
                    .threads
                    .edit_recipe(|recipe| recipe.chaos_forge_event = on);
                on_hosts(shared, move |host| host.set_chaos_forge_event(on)).await;
                applied.world.chaos_forge_event = on;
            }
            "store.item_log_days" => {
                let days = config.store.item_log_days;
                shared.reload.item_log_days.store(days, Ordering::Relaxed);
                applied.store.item_log_days = days;
            }
            "world.data_dir" => applied.world.data_dir.clone_from(&config.world.data_dir),
            _ => continue,
        }
        copy_key(applied_value, value, key);
        info!(key = %key, "trvd.yaml's key applied by a reload");
    }
}

/// Reloads on SIGHUP and lets a patched client in when the install's manifest changes, while
/// trvd runs from a configuration file.
pub(crate) fn serve(shared: &Arc<Shared>) {
    if !shared.reload.has_file() {
        return;
    }
    let shared_hup = Arc::clone(shared);
    let stop = shared.shutdown.clone();
    shared.tracker.spawn(async move {
        let Ok(mut hangups) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())
        else {
            warn!("SIGHUP cannot be caught: reload with `trvctl server reload`");
            return;
        };
        loop {
            tokio::select! {
                () = stop.cancelled() => break,
                got = hangups.recv() => if got.is_none() { break },
            }
            match reload(&shared_hup).await {
                Ok(report) => info!(?report, "reloaded on SIGHUP"),
                Err(error) => warn!(%error, "SIGHUP: nothing reloaded"),
            }
        }
    });
    let shared = Arc::clone(shared);
    let stop = shared.shutdown.clone();
    shared.tracker.clone().spawn(async move {
        loop {
            tokio::select! {
                () = stop.cancelled() => break,
                () = tokio::time::sleep(PATCH_CHECK) => {}
            }
            if manifest_moved(&shared).await {
                match reload(&shared).await {
                    Ok(report) if report.build_changed => {
                        info!(build = ?report.build, "the install was patched: reloaded");
                    }
                    Ok(_) => {}
                    Err(error) => warn!(%error, "the install was patched; nothing reloaded"),
                }
            }
        }
    });
}

/// Whether the install's manifest names a build other than the one let in.
async fn manifest_moved(shared: &Shared) -> bool {
    let state = shared.reload.state.lock().await;
    let (Some((config, _)), Some(build)) = (&state.applied, &state.build) else {
        return false;
    };
    libretrv_content::fingerprint::install_version(&config.install.path)
        .is_ok_and(|version| version != build.manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_changed_keys() {
        let old: Value = serde_norway::from_str("a: {x: 1, y: [2]}\nb: {z: true}\n").unwrap();
        let new: Value = serde_norway::from_str("a: {x: 1, y: [3]}\nc: {w: 0}\n").unwrap();
        assert_eq!(changed_keys(&old, &new), ["a.y", "b.z", "c.w"]);
        let mut applied = old.clone();
        copy_key(&mut applied, &new, "a.y");
        copy_key(&mut applied, &new, "b.z");
        assert_eq!(changed_keys(&applied, &new), ["c.w"]);
    }
}
