//! Glyph's own download server: which build it hands out, the list of its files and the files. It
//! has the newest build alone, and the hashes in its lists are not of the files themselves.

use std::io::Read;
use std::time::Duration;

use crate::{Error, Result};

/// Where Glyph's files of the live game are.
pub const LIVE: &str = "http://trove-update.dyn.triongames.com/kiwi-live-client-patch";

const LIST_MAX: u64 = 16 * 1024 * 1024;
const TRIES: u32 = 4;

/// A line of Glyph's list: `path:hash:size`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Listed {
    /// The path, with `/`.
    pub path: String,
    pub hash: String,
    pub size: u64,
}

/// Reads Glyph's list (`manifest.txt`): the build's name and its files.
pub fn read_list(text: &str) -> Result<(String, Vec<Listed>)> {
    let bad = |what: &str| Error::Other(format!("Glyph's list cannot be read: {what}"));
    let mut lines = text.lines();
    let build = lines.next().and_then(|line| line.strip_prefix("version "));
    let build = build.ok_or_else(|| bad("it names no version"))?.trim();
    let mut files = Vec::new();
    // Glyph ends its lists with a line that is no file: a lone "f".
    for line in lines.map(str::trim).filter(|line| line.contains(':')) {
        let mut parts = line.rsplitn(3, ':');
        let (size, hash, path) = (parts.next(), parts.next(), parts.next());
        let size = size.and_then(|size| size.parse().ok());
        let (Some(size), Some(hash), Some(path)) = (size, hash, path) else {
            return Err(bad(line));
        };
        let path = path.replace('\\', "/");
        let part = |part: &str| !matches!(part, "" | "." | "..") && !part.contains(':');
        if !path.split('/').all(part) || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(bad(line));
        }
        files.push(Listed {
            path,
            hash: hash.to_owned(),
            size,
        });
    }
    if files.is_empty() {
        return Err(bad("it names no files"));
    }
    Ok((build.to_owned(), files))
}

pub struct Glyph {
    agent: ureq::Agent,
    base: String,
}

/// The build that Glyph hands out.
pub(crate) struct Newest {
    pub(crate) build: String,
    /// Its list, as Glyph wrote it.
    pub(crate) list: String,
    folder: String,
}

impl Glyph {
    /// The download server at `base` ([`LIVE`]).
    pub fn at(base: &str) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_recv_body(Some(Duration::from_secs(600)))
            .build();
        Self {
            agent: config.into(),
            base: base.trim_end_matches('/').to_owned(),
        }
    }

    pub(crate) fn newest(&self) -> Result<Newest> {
        let pointer = self.text("public/kiwi-live-us.txt")?;
        let mut parts = pointer.trim().split('|').map(str::trim);
        let (Some(build), Some(folder)) = (parts.next(), parts.next()) else {
            return Err(Error::Other("Glyph names no newest build".to_owned()));
        };
        let folder = quoted(folder.trim_start_matches("content/"));
        let list = self.text(&format!("content/{folder}/{}.manifest", quoted(build)))?;
        Ok(Newest {
            build: build.to_owned(),
            list,
            folder,
        })
    }

    pub(crate) fn file(&self, newest: &Newest, file: &Listed) -> Result<impl Read + use<>> {
        let (folder, path, hash) = (&newest.folder, quoted(&file.path), &file.hash);
        self.body(&format!("content/{folder}/recovery/{path}?sha1={hash}"))
            .map(ureq::Body::into_reader)
    }

    fn text(&self, path: &str) -> Result<String> {
        let mut body = self.body(path)?;
        let text = body.with_config().limit(LIST_MAX).read_to_string();
        text.map_err(|error| Error::Other(format!("{path}: {error}")))
    }

    fn body(&self, path: &str) -> Result<ureq::Body> {
        let url = format!("{}/{path}", self.base);
        let mut tries = 1;
        loop {
            match self.agent.get(&url).call() {
                Ok(answer) => return Ok(answer.into_body()),
                Err(ureq::Error::StatusCode(status)) if status < 500 => {
                    return Err(Error::Other(format!("{path}: Glyph answered {status}")));
                }
                Err(error) if tries == TRIES => {
                    return Err(Error::Other(format!("{path}: {error}")));
                }
                Err(_) => std::thread::sleep(Duration::from_secs(1 << tries)),
            }
            tries += 1;
        }
    }
}

/// `path` as a URL has it.
fn quoted(path: &str) -> String {
    let mut quoted = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"_.-~/".contains(&byte) {
            quoted.push(char::from(byte));
        } else {
            quoted.push_str(&format!("%{byte:02X}"));
        }
    }
    quoted
}
