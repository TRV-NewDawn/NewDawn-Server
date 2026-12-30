//! What the bot keeps: who is linked, and how far it read the feed. The file holds sign-ins of players, so only the
//! bot may read it.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tracing::warn;

use crate::config::Snowflake;
use crate::lock;
use crate::tickets::Ticket;

/// A Discord user's player.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub account: i64,
    /// Its sign-in, kept only while there are roles to give.
    pub refresh: Option<String>,
}

/// Cases kept of one user; the oldest goes first.
const CASES_MAX: usize = 50;

/// What was done about a Discord user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Case {
    /// Seconds since 1970.
    pub at: i64,
    /// Who did it.
    pub by: String,
    pub what: String,
    pub reason: String,
}

/// What a closed channel said about writing before, as Discord's bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Closed {
    pub allow: u64,
    pub deny: u64,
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
    /// By the Discord user's id, the oldest first.
    pub cases: BTreeMap<u64, Vec<Case>>,
    /// By the channel's id.
    pub closed: BTreeMap<u64, Closed>,
    /// The open tickets, by the thread's id.
    pub tickets: BTreeMap<u64, Ticket>,
    /// The forum posts closed for their tag, by their id.
    pub posts: BTreeSet<u64>,
    /// The last message looked at for publishing, by the channel's id.
    pub published: BTreeMap<u64, u64>,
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

    /// Keeps a case of `user`.
    pub(crate) fn record(&self, user: Snowflake, by: String, what: &str, reason: &str) {
        let case = Case {
            at: OffsetDateTime::now_utc().unix_timestamp(),
            by,
            what: what.to_owned(),
            reason: reason.to_owned(),
        };
        let written = self.change(|kept| {
            let cases = kept.cases.entry(user.0).or_default();
            cases.push(case);
            let over = cases.len().saturating_sub(CASES_MAX);
            cases.drain(..over);
        });
        if let Err(error) = written {
            warn!(%error, "a case was not written");
        }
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
