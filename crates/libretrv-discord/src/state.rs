//! What the bot keeps: who is linked, and how far it read the feed. The file holds sign-ins of players, so only the
//! bot may read it.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::lock;

/// A Discord user's player.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub account: i64,
    /// Its sign-in, kept only while there are roles to give.
    pub refresh: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// The last event told.
    pub cursor: Option<i64>,
    /// By the Discord user's id.
    pub links: BTreeMap<u64, Link>,
    /// Discord users whose link ended and whose roles Discord did not take back yet.
    pub owing: BTreeSet<u64>,
}

pub struct State {
    path: PathBuf,
    kept: Mutex<Kept>,
}

impl State {
    pub fn open(path: &Path) -> std::io::Result<Self> {
        let kept = match std::fs::read(path) {
            Ok(text) => serde_json::from_slice(&text)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Kept::default(),
            Err(error) => return Err(error),
        };
        let state = Self {
            path: path.to_owned(),
            kept: Mutex::new(kept),
        };
        // Tells at the start of a folder that cannot be written.
        state.change(|_| ())?;
        Ok(state)
    }

    #[must_use]
    pub fn read(&self) -> Kept {
        lock(&self.kept).clone()
    }

    /// Changes what is kept, and writes it.
    pub fn change(&self, change: impl FnOnce(&mut Kept)) -> std::io::Result<()> {
        let mut kept = lock(&self.kept);
        change(&mut kept);
        let text = serde_json::to_vec_pretty(&*kept)?;
        let next = self.path.with_extension("new");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&next)?;
        file.write_all(&text)?;
        file.sync_all()?;
        std::fs::rename(&next, &self.path)
    }
}
