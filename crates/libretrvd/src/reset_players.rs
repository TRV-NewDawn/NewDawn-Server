//! `trvd reset-players`: every player back to the start ([`libretrv_store::Store::reset_everyone`]),
//! with trvd stopped and after a backup of the whole database.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use libretrv_store::{Actor, Everyone, Store, StoreError, backup};
use time::OffsetDateTime;

use crate::Config;

/// The folder of the backups made here, in that of the others. Those are cleared of old ones, this
/// one never is.
const KEPT_IN: &str = "before-reset";

#[derive(Debug, thiserror::Error)]
pub enum ResetError {
    #[error("trvd is running: stop it first")]
    Running,
    #[error("there is no database at {0}")]
    NoDatabase(PathBuf),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Output(#[from] std::io::Error),
}

/// Says to `out` what goes, and with `yes` does it.
pub fn reset_players(config: &Config, yes: bool, out: &mut impl Write) -> Result<(), ResetError> {
    if UnixStream::connect(&config.admin.socket).is_ok() {
        return Err(ResetError::Running);
    }
    let db = &config.store.db_path;
    if !db.is_file() {
        return Err(ResetError::NoDatabase(db.clone()));
    }
    if yes {
        let beside = || db.with_file_name("backups");
        let dir = config.store.backup_dir.clone().unwrap_or_else(beside);
        let now = OffsetDateTime::now_utc();
        let backup = backup::write(db, &dir.join(KEPT_IN), usize::MAX, now)?;
        writeln!(out, "the database as it was: {}", backup.path.display())?;
    }
    let mut store = Store::open(db)?;
    let Everyone {
        players,
        named,
        clubs,
        builds,
    } = if yes {
        let pid = std::process::id();
        store.reset_everyone(Actor::Server { pid })?
    } else {
        store.everyone()?
    };
    let said = if yes { "reset" } else { "would be reset" };
    writeln!(
        out,
        "{said}: {players} players ({named} with a name), {clubs} clubs, {builds} cornerstone builds"
    )?;
    if !yes {
        writeln!(out, "nothing is changed yet: --yes does it")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use super::*;

    #[test]
    fn it_asks_first_and_keeps_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        let text = format!(
            "install:\n  path: /nonexistent\nlisten:\n  as: [127.0.0.1:6560]\n  world: [127.0.0.1]\n\
             world:\n  public_world_address: play.example.org\nstore:\n  db_path: {}\n\
             admin:\n  socket: {}\n",
            path("trvd.db").display(),
            path("admin.sock").display()
        );
        let config: Config = serde_norway::from_str(&text).unwrap();
        let run = |yes| {
            let mut out = Vec::new();
            reset_players(&config, yes, &mut out).map(|()| String::from_utf8(out).unwrap())
        };
        assert!(matches!(run(true), Err(ResetError::NoDatabase(_))));
        let players = |db: &std::path::Path| Store::open(db).unwrap().everyone().unwrap();
        let mut store = Store::open(path("trvd.db")).unwrap();
        let admin = Actor::Admin { uid: 1, pid: 1 };
        store.accounts().allow(admin, "1000", Some("Anna")).unwrap();
        drop(store);

        assert!(run(false).unwrap().contains("nothing is changed"));
        assert_eq!(players(&path("trvd.db")).named, 1);
        assert!(!path("backups").exists());

        let socket = UnixListener::bind(path("admin.sock")).unwrap();
        assert!(matches!(run(true), Err(ResetError::Running)));
        drop(socket);

        let said = run(true).unwrap();
        assert!(said.contains("reset: 1 players (1 with a name)"), "{said}");
        assert_eq!(players(&path("trvd.db")).named, 0);
        let copies = backup::list(&path("backups").join(KEPT_IN)).unwrap();
        assert_eq!(copies.len(), 1);
        assert_eq!(players(&copies[0]).named, 1);
    }
}
