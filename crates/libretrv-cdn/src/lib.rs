//! The game files that the LibreTRV launcher downloads, kept in one folder that any web server
//! hands out: `builds/<build>.json` lists a build's files, and `objects/<2 digits>/<SHA-256>` holds
//! each of them once, whichever builds have it. `<SHA-256>.packed` beside it is the same file
//! compressed with gzip, for launchers that know of it.

pub mod glyph;
mod parallel;
pub mod store;

pub use store::{Build, Entry, Store};

/// Why a command failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}: {1}")]
    File(String, std::io::Error),
    #[error("{0}")]
    Other(String),
}

impl Error {
    fn file(path: &std::path::Path) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.display().to_string();
        move |error| Self::File(path, error)
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
