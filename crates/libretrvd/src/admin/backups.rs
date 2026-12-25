//! The database's backups (`server.backup`, `backups.*`): the ones kept, one made now, and one
//! downloaded by an owner.

use std::os::unix::fs::FileExt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use libretrv_admin::results::{
    BackupFailure, BackupInfo, BackupOpened, BackupPart, BackupReport, BackupsReport,
};
use libretrv_admin::{AdminError, BackupOpenParams, BackupReadParams, to_result};
use libretrv_store::{Actor, StoreError, backup};
use serde_json::Value;
use tracing::info;

use super::{Backend, audit, timestamp};
use crate::moderation::{self, BackupError, Download};
use crate::net::lock;

/// How long a download may stand still.
const IDLE: Duration = Duration::from_secs(600);

/// Most downloads at a time.
const DOWNLOADS: usize = 4;

/// Bytes of one part.
const PART: usize = 256 * 1024;

/// How a failed backup's note starts in the audit log.
const FAILED: &str = "failed: ";

fn refused(error: BackupError) -> AdminError {
    match error {
        BackupError::Store(StoreError::Backup(message)) => AdminError::invalid_state(message),
        BackupError::InMemory | BackupError::Busy => AdminError::invalid_state(error.to_string()),
        other => AdminError::internal(other.to_string()),
    }
}

fn disk(error: impl std::fmt::Display) -> AdminError {
    AdminError::internal(error.to_string())
}

impl Backend {
    /// `server.backup`, audited, also when it was tried and failed.
    pub(super) async fn backup(&self, actor: Actor) -> Result<Value, AdminError> {
        let written = match moderation::backup(&self.shared).await {
            Err(untried @ (BackupError::InMemory | BackupError::Busy)) => {
                return Err(refused(untried));
            }
            tried => tried,
        };
        let note = match &written {
            Ok(written) => format!("{} ({} bytes)", written.path.display(), written.bytes),
            Err(error) => format!("{FAILED}{error}"),
        };
        self.store(move |store| Ok(audit(store, actor, "server.backup", "server", &note)?))
            .await?;
        let written = written.map_err(refused)?;
        to_result(&BackupReport {
            path: written.path.display().to_string(),
            bytes: written.bytes,
            kept: u32::try_from(written.kept.len()).unwrap_or(u32::MAX),
            removed: u32::try_from(written.removed.len()).unwrap_or(u32::MAX),
        })
    }

    /// `backups.list`.
    pub(super) async fn backups(&self) -> Result<Value, AdminError> {
        let moderation = &self.shared.moderation;
        let dir = moderation
            .backup_dir()
            .ok_or_else(|| refused(BackupError::InMemory))?;
        let shown = dir.display().to_string();
        let backups = tokio::task::spawn_blocking(move || {
            if !dir.exists() {
                return Ok(Vec::new());
            }
            let mut found = Vec::new();
            for path in backup::list(&dir).map_err(disk)? {
                let meta = std::fs::metadata(&path).map_err(disk)?;
                let name = path.file_name().unwrap_or_default();
                found.push(BackupInfo {
                    name: name.to_string_lossy().into_owned(),
                    bytes: meta.len(),
                    written_at: timestamp(meta.modified().map_err(disk)?.into()),
                });
            }
            Ok::<_, AdminError>(found)
        })
        .await
        .map_err(disk)??;
        let rows = self
            .store(|store| Ok(store.audit().tail(500, Some("server.backup"))?))
            .await?;
        let last_failure = rows.into_iter().rev().find_map(|row| {
            let why = row.note.as_deref()?.strip_prefix(FAILED)?.to_owned();
            Some(BackupFailure {
                at: timestamp(row.ts),
                why,
            })
        });
        to_result(&BackupsReport {
            dir: shown,
            keep: moderation.backups.keep as u64,
            every_h: moderation.backups.every.map(|every| every.as_secs() / 3600),
            backups,
            last_failure,
        })
    }

    /// `backups.open`, audited: a backup holds everyone's data, so the log has to say who took it.
    pub(super) async fn backup_open(
        &self,
        actor: Actor,
        params: BackupOpenParams,
    ) -> Result<Value, AdminError> {
        let dir = self
            .shared
            .moderation
            .backup_dir()
            .ok_or_else(|| refused(BackupError::InMemory))?;
        let Actor::Person { id: by, .. } = actor else {
            return Err(AdminError::forbidden(format!(
                "only an owner acting in their own name downloads a backup; on the host they are \
                 in {}",
                dir.display()
            )));
        };
        let name = params.name;
        let asked = name.clone();
        let (file, bytes) = tokio::task::spawn_blocking(move || {
            // The name only picks one of the listed files: it is never a path of its own.
            let path = (backup::list(&dir).map_err(disk)?.into_iter())
                .find(|path| path.file_name().is_some_and(|name| name == asked.as_str()))
                .ok_or_else(|| AdminError::not_found("there is no such backup"))?;
            let file = std::fs::File::open(path).map_err(disk)?;
            let bytes = file.metadata().map_err(disk)?.len();
            Ok::<_, AdminError>((file, bytes))
        })
        .await
        .map_err(disk)??;
        let mut handle = [0u8; 32];
        crate::token::fill_random(&mut handle).map_err(disk)?;
        let handle = hex::encode(handle);
        {
            let mut downloads = lock(&self.shared.moderation.downloads);
            downloads.retain(|_, open| open.last_read.elapsed() < IDLE);
            if downloads.len() >= DOWNLOADS {
                let why = "too many backups are being downloaded; try again in ten minutes";
                return Err(AdminError::invalid_state(why));
            }
            let open = Download {
                by,
                name: name.clone(),
                bytes,
                file: Arc::new(file),
                last_read: Instant::now(),
            };
            downloads.insert(handle.clone(), open);
        }
        let note = format!("{name} ({bytes} bytes)");
        let audited = self
            .store(move |store| Ok(audit(store, actor, "backups.open", "server", &note)?))
            .await;
        if let Err(error) = audited {
            lock(&self.shared.moderation.downloads).remove(&handle);
            return Err(error);
        }
        info!(admin = by, name, "an owner downloads a backup");
        to_result(&BackupOpened { handle })
    }

    /// `backups.read`; the part at the end closes the backup.
    pub(super) async fn backup_read(
        &self,
        actor: Actor,
        params: BackupReadParams,
    ) -> Result<Value, AdminError> {
        let (name, bytes, file) = {
            let mut downloads = lock(&self.shared.moderation.downloads);
            downloads.retain(|_, open| open.last_read.elapsed() < IDLE);
            let open = (downloads.get_mut(&params.handle))
                .filter(|open| matches!(actor, Actor::Person { id, .. } if id == open.by))
                .ok_or_else(|| AdminError::not_found("this download is over; start it again"))?;
            open.last_read = Instant::now();
            (open.name.clone(), open.bytes, Arc::clone(&open.file))
        };
        let part = tokio::task::spawn_blocking(move || {
            let left = bytes.saturating_sub(params.offset);
            let mut part = vec![0u8; usize::try_from(left).unwrap_or(PART).min(PART)];
            file.read_exact_at(&mut part, params.offset)?;
            Ok::<_, std::io::Error>(part)
        })
        .await
        .map_err(disk)?
        .map_err(disk)?;
        if part.is_empty() {
            lock(&self.shared.moderation.downloads).remove(&params.handle);
        }
        to_result(&BackupPart {
            name,
            bytes,
            hex: hex::encode(part),
        })
    }
}
