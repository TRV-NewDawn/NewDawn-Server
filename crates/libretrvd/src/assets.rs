//! `assets`: packs of game content kept in a folder of the server's own (`assets.dir`) and
//! downloaded from `assets.url` when missing. Each pack is a folder with, beside it, a record of
//! its version and files (`<pack>.json`). A pack that is whole stays as it is at a start, whatever
//! the source offers: `trvd update-assets` brings the newest.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::{info, warn};
use zeroize::Zeroizing;

use crate::captcha::web_agent_within;
use crate::config::AssetsConfig;

/// The dungeon archive's `poi` folder.
pub(crate) const DUNGEONS: &str = "dungeons";
/// What the official hub sent: its merchants and three service bodies.
pub(crate) const HUB: &str = "hub";
/// The hut an unbuilt cornerstone holds.
pub(crate) const STARTER_HUT: &str = "starter-hut";
pub(crate) const STARTER_HUT_FILE: &str = "starter_cornerstone.jsonl";
const PACKS: [&str; 3] = [DUNGEONS, HUB, STARTER_HUT];

/// A pack takes minutes on a slow line.
const TIMEOUT: Duration = Duration::from_secs(600);
const TRIES: [u64; 3] = [2, 8, 0];
const MAX_INDEX: u64 = 1 << 20;
const MAX_PACK: u64 = 512 << 20;
const MAX_UNPACKED: u64 = 2 << 30;
const MAX_FILES: usize = 200_000;

#[derive(Debug, thiserror::Error)]
pub enum AssetsError {
    #[error("{0}")]
    Source(String),
    #[error("{0} is not offered there")]
    NotOffered(String),
    #[error("{}: {error}", path.display())]
    Io {
        path: PathBuf,
        error: std::io::Error,
    },
    #[error("the pack {pack} is refused: {why}")]
    Refused { pack: String, why: String },
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> AssetsError {
    let path = path.to_owned();
    move |error| AssetsError::Io { path, error }
}

/// A pack as the source lists it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Offer {
    name: String,
    version: String,
    size: u64,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct Index {
    packs: Vec<Offer>,
}

/// What was unpacked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    version: String,
    sha256: String,
    size: u64,
    /// Each file's size, by its path in the pack.
    files: BTreeMap<String, u64>,
}

impl Record {
    fn of(dir: &Path, pack: &str) -> Option<Self> {
        let text = fs::read_to_string(dir.join(format!("{pack}.json"))).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// The first of its files that is gone or of another size.
    fn lacks(&self, root: &Path) -> Option<&str> {
        let here = |(path, size): &(&String, &u64)| {
            let meta = fs::metadata(root.join(path));
            meta.is_ok_and(|meta| meta.is_file() && meta.len() == **size)
        };
        let gone = self.files.iter().find(|file| !here(file));
        gone.map(|(path, _)| path.as_str())
    }

    fn offer(&self, pack: &str) -> Offer {
        Offer {
            name: pack.to_owned(),
            version: self.version.clone(),
            size: self.size,
            sha256: self.sha256.clone(),
        }
    }
}

/// Where packs come from.
struct Source {
    agent: ureq::Agent,
    url: String,
    key: Option<Zeroizing<String>>,
}

impl Source {
    fn of(config: &AssetsConfig) -> Result<Option<Self>, AssetsError> {
        let Some(url) = &config.url else {
            return Ok(None);
        };
        let key = match &config.key_file {
            Some(path) => {
                let text = Zeroizing::new(fs::read_to_string(path).map_err(io(path))?);
                Some(Zeroizing::new(text.trim().to_owned()))
            }
            None => None,
        };
        Ok(Some(Self {
            agent: web_agent_within(TIMEOUT),
            url: url.trim_end_matches('/').to_owned(),
            key,
        }))
    }

    fn get(&self, path: &str, most: u64) -> Result<Vec<u8>, AssetsError> {
        let mut last = AssetsError::Source("not asked".to_owned());
        for wait in TRIES {
            match self.ask(path, most) {
                Ok(body) => return Ok(body),
                Err(Asked::Final(error)) => return Err(error),
                Err(Asked::Again(error)) => last = error,
            }
            std::thread::sleep(Duration::from_secs(wait));
        }
        Err(last)
    }

    fn ask(&self, path: &str, most: u64) -> Result<Vec<u8>, Asked> {
        let again = |error: ureq::Error| Asked::Again(AssetsError::Source(error.to_string()));
        let mut request = self.agent.get(format!("{}{path}", self.url));
        if let Some(key) = &self.key {
            let bearer = Zeroizing::new(format!("Bearer {}", key.as_str()));
            request = request.header("Authorization", bearer.as_str());
        }
        let mut answer = request.call().map_err(again)?;
        match answer.status().as_u16() {
            200 => {
                let body = answer.body_mut().with_config().limit(most);
                body.read_to_vec().map_err(again)
            }
            401 | 403 => {
                let why = "the source does not know this server's key (assets.key_file)";
                Err(Asked::Final(AssetsError::Source(why.to_owned())))
            }
            404 => Err(Asked::Final(AssetsError::NotOffered(path.to_owned()))),
            status => {
                let why = format!("the source answered {status}");
                Err(Asked::Again(AssetsError::Source(why)))
            }
        }
    }

    fn offers(&self) -> Result<Vec<Offer>, AssetsError> {
        let index = serde_json::from_slice::<Index>(&self.get("", MAX_INDEX)?);
        let index = index.map_err(|error| AssetsError::Source(format!("its list: {error}")))?;
        Ok(index.packs)
    }

    /// Puts `offer` in place of what `dir` holds of its pack.
    fn install(&self, dir: &Path, offer: &Offer) -> Result<(), AssetsError> {
        let Offer { name, version, .. } = offer;
        if offer.size > MAX_PACK {
            return Err(refused(name, "it is too large"));
        }
        // A version comes from the source's list and goes into a path.
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        if !version.chars().all(plain) {
            return Err(refused(name, "its version is no name"));
        }
        let body = self.get(&format!("/{name}/{version}"), offer.size)?;
        if body.len() as u64 != offer.size || hex::encode(Sha256::digest(&body)) != offer.sha256 {
            return Err(refused(name, "its checksum differs"));
        }
        let new = dir.join(format!(".{name}.new"));
        clear(&new)?;
        let files = unpack(name, &body, &new)?;
        let record = Record {
            version: version.clone(),
            sha256: offer.sha256.clone(),
            size: offer.size,
            files,
        };
        let (root, note) = (dir.join(name), dir.join(format!("{name}.json")));
        let old = dir.join(format!(".{name}.old"));
        clear(&old)?;
        if root.exists() {
            fs::rename(&root, &old).map_err(io(&root))?;
        }
        fs::rename(&new, &root).map_err(io(&new))?;
        let text = serde_json::to_vec(&record).expect("a record is plain");
        fs::write(&note, text).map_err(io(&note))?;
        clear(&old)?;
        info!(pack = %name, version = %version, files = record.files.len(), "assets downloaded");
        Ok(())
    }
}

enum Asked {
    Again(AssetsError),
    Final(AssetsError),
}

fn refused(pack: &str, why: impl Into<String>) -> AssetsError {
    AssetsError::Refused {
        pack: pack.to_owned(),
        why: why.into(),
    }
}

fn clear(path: &Path) -> Result<(), AssetsError> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(io(path)(error)),
        _ => Ok(()),
    }
}

/// Unpacks the tar.gz `body` into the new folder `root`: plain files alone, none outside it.
fn unpack(pack: &str, body: &[u8], root: &Path) -> Result<BTreeMap<String, u64>, AssetsError> {
    let failed = |error: std::io::Error| refused(pack, error.to_string());
    fs::create_dir_all(root).map_err(io(root))?;
    let unzipped = flate2::read::GzDecoder::new(body).take(MAX_UNPACKED);
    let mut tar = tar::Archive::new(unzipped);
    let mut files = BTreeMap::new();
    for entry in tar.entries().map_err(failed)? {
        let mut entry = entry.map_err(failed)?;
        let path = entry.path().map_err(failed)?.into_owned();
        let inside = path
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
        let Some(name) = path.to_str().filter(|name| inside && !name.is_empty()) else {
            return Err(refused(pack, "a file's path leaves its folder"));
        };
        if !entry.header().entry_type().is_file() || files.len() >= MAX_FILES {
            return Err(refused(pack, "it holds more than plain files"));
        }
        let to = root.join(&path);
        if let Some(folder) = to.parent() {
            fs::create_dir_all(folder).map_err(io(folder))?;
        }
        let mut out = fs::File::create(&to).map_err(io(&to))?;
        let size = std::io::copy(&mut entry, &mut out).map_err(failed)?;
        files.insert(name.to_owned(), size);
    }
    if files.is_empty() {
        return Err(refused(pack, "it is empty"));
    }
    Ok(files)
}

/// Downloads each pack that `assets.dir` lacks or holds in part, in the version it had. What
/// cannot be had is said in the log, and the server goes on without it.
pub fn fetch_missing(config: &AssetsConfig) {
    let lacking: Vec<(&str, Option<Record>)> = PACKS
        .into_iter()
        .filter_map(|pack| {
            let Some(record) = Record::of(&config.dir, pack) else {
                info!(pack, "assets missing");
                return Some((pack, None));
            };
            let gone = record.lacks(&config.dir.join(pack))?.to_owned();
            warn!(pack, file = %gone, "assets in part");
            Some((pack, Some(record)))
        })
        .collect();
    if lacking.is_empty() {
        return;
    }
    let source = match Source::of(config) {
        Ok(Some(source)) => source,
        Ok(None) => {
            warn!("assets are missing, and assets.url names nowhere to get them from");
            return;
        }
        Err(error) => {
            warn!(%error, "assets are missing and cannot be downloaded");
            return;
        }
    };
    let mut offers = None;
    for (pack, record) in lacking {
        let same = record.map(|record| source.install(&config.dir, &record.offer(pack)));
        let done = match same {
            Some(Ok(())) => Ok(()),
            // That version is gone, or there was none: the newest.
            _ => offers
                .get_or_insert_with(|| source.offers().map_err(|error| error.to_string()))
                .as_ref()
                .map_err(|error| AssetsError::Source(error.clone()))
                .and_then(|offers| {
                    let offer = offers.iter().find(|offer| offer.name == pack);
                    offer.ok_or_else(|| AssetsError::NotOffered(pack.to_owned()))
                })
                .and_then(|offer| source.install(&config.dir, offer)),
        };
        if let Err(error) = done {
            warn!(pack, %error, "assets not downloaded");
        }
    }
}

/// `trvd update-assets`: the newest version of every pack. A running server takes them at its next
/// start.
pub fn update(config: &AssetsConfig, out: &mut dyn std::io::Write) -> Result<(), AssetsError> {
    let source = Source::of(config)?
        .ok_or_else(|| AssetsError::Source("assets.url names no source".to_owned()))?;
    for offer in source.offers()? {
        let pack = offer.name.as_str();
        if !PACKS.contains(&pack) {
            continue;
        }
        let held = Record::of(&config.dir, pack);
        let whole = held.filter(|held| held.lacks(&config.dir.join(pack)).is_none());
        let said = if whole.is_some_and(|held| held.sha256 == offer.sha256) {
            "already here"
        } else {
            source.install(&config.dir, &offer)?;
            "downloaded"
        };
        let _ = writeln!(out, "{pack} {}: {said}", offer.version);
    }
    Ok(())
}

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// Where [`hub_file`] reads from here on.
pub(crate) fn serve_from(config: &AssetsConfig) {
    let _ = DIR.set(config.dir.clone());
}

/// The file `name` of the [`HUB`] pack, if this server has it. Tests read the folder that
/// `TRV_ASSETS` names.
pub(crate) fn hub_file(name: &str) -> Option<Vec<u8>> {
    #[cfg(test)]
    if let Some(dir) = std::env::var_os("TRV_ASSETS") {
        return fs::read(Path::new(&dir).join(HUB).join(name)).ok();
    }
    fs::read(DIR.get()?.join(HUB).join(name)).ok()
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use super::*;

    const KEY: &str = "zq-key";

    fn packed(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut tar = Vec::new();
        for (name, body) in files {
            let mut header = [0_u8; 512];
            header[..name.len()].copy_from_slice(name.as_bytes());
            header[100..107].copy_from_slice(b"0000644");
            header[124..135].copy_from_slice(format!("{:011o}", body.len()).as_bytes());
            header[156] = b'0';
            header[257..265].copy_from_slice(b"ustar\x0000");
            header[148..156].fill(b' ');
            let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
            header[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
            tar.extend(header);
            tar.extend(*body);
            tar.resize(tar.len().next_multiple_of(512), 0);
        }
        tar.extend([0; 1024]);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&tar).unwrap();
        gz.finish().unwrap()
    }

    fn list(packs: &[(&str, &str, &[u8])]) -> Vec<u8> {
        let row = |(name, version, body): &(&str, &str, &[u8])| {
            serde_json::json!({"name": name, "version": version, "size": body.len(),
                "sha256": hex::encode(Sha256::digest(body))})
        };
        let packs: Vec<_> = packs.iter().map(row).collect();
        serde_json::to_vec(&serde_json::json!({ "packs": packs })).unwrap()
    }

    type Pages = BTreeMap<String, Vec<u8>>;

    /// A source of `pages`; it tells each path asked for with the key.
    fn serve(pages: Pages) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let first = lines.next().unwrap().unwrap();
                let path = first.split(' ').nth(1).unwrap().to_owned();
                let head: Vec<String> = lines
                    .map(Result::unwrap)
                    .take_while(|line| !line.is_empty())
                    .collect();
                let bearer = format!("bearer {KEY}");
                let keyed = |line: &String| line.to_ascii_lowercase().ends_with(&bearer);
                let (status, body) = match pages.get(&path) {
                    _ if !head.iter().any(keyed) => (401, &[][..]),
                    Some(body) => (200, &body[..]),
                    None => (404, &[][..]),
                };
                seen.lock().unwrap().push(path);
                let len = body.len();
                let head = format!(
                    "HTTP/1.1 {status} X\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body);
            }
        });
        (url, asked)
    }

    fn config(name: &str, url: String) -> AssetsConfig {
        let dir = std::env::temp_dir().join(format!("trvd-assets-{name}-{}", std::process::id()));
        clear(&dir).unwrap();
        fs::create_dir_all(&dir).unwrap();
        let key = dir.join("key");
        fs::write(&key, format!("{KEY}\n")).unwrap();
        AssetsConfig {
            dir,
            url: Some(url),
            key_file: Some(key),
        }
    }

    #[test]
    fn missing_packs_are_fetched_and_whole_ones_kept() {
        let hut = packed(&[(STARTER_HUT_FILE, b"hut one")]);
        let hub = packed(&[("stores.pack", b"stores"), ("deep/titles.body", b"titles")]);
        let newer = packed(&[(STARTER_HUT_FILE, b"hut two")]);
        let first = list(&[(STARTER_HUT, "1", &hut), (HUB, "1", &hub)]);
        let newest = list(&[(STARTER_HUT, "2", &newer), (HUB, "1", &hub)]);
        let pages = [
            ("/".to_owned(), first),
            ("/starter-hut/1".to_owned(), hut.clone()),
            ("/starter-hut/2".to_owned(), newer),
            ("/hub/1".to_owned(), hub),
        ];
        let mut pages: Pages = pages.into();
        let (url, asked) = serve(pages.clone());
        let mut config = config("fetch", url);
        let read = |config: &AssetsConfig, path: &str| fs::read(config.dir.join(path)).ok();
        // The source has no dungeons: the two others come all the same.
        fetch_missing(&config);
        assert_eq!(
            read(&config, "starter-hut/starter_cornerstone.jsonl").unwrap(),
            b"hut one"
        );
        assert_eq!(read(&config, "hub/deep/titles.body").unwrap(), b"titles");
        assert_eq!(read(&config, "dungeons.json"), None);
        // A file lost brings its pack back in the version it had, though a newer one is out.
        pages.insert("/".to_owned(), newest);
        let (url, asked_later) = serve(pages);
        config.url = Some(url);
        fs::remove_file(config.dir.join("starter-hut").join(STARTER_HUT_FILE)).unwrap();
        fetch_missing(&config);
        assert_eq!(
            read(&config, "starter-hut/starter_cornerstone.jsonl").unwrap(),
            b"hut one"
        );
        assert!(!asked_later.lock().unwrap().contains(&"/hub/1".to_owned()));
        // An update takes the newer one.
        update(&config, &mut Vec::new()).unwrap();
        assert_eq!(
            read(&config, "starter-hut/starter_cornerstone.jsonl").unwrap(),
            b"hut two"
        );
        assert!(asked.lock().unwrap().contains(&"/hub/1".to_owned()));
        clear(&config.dir).unwrap();
    }

    #[test]
    fn wrong_packs_and_keys_are_refused() {
        let good = packed(&[(STARTER_HUT_FILE, b"hut")]);
        let out = packed(&[("../out", b"x")]);
        let mut wrong: Offer = Offer {
            name: STARTER_HUT.to_owned(),
            version: "1".to_owned(),
            size: good.len() as u64,
            sha256: hex::encode(Sha256::digest(b"other")),
        };
        let pages = [("/starter-hut/1", good), ("/starter-hut/2", out.clone())];
        let pages = pages.map(|(path, body)| (path.to_owned(), body));
        let (url, _) = serve(pages.into());
        let config = config("refuse", url);
        let source = Source::of(&config).unwrap().unwrap();
        let error = source.install(&config.dir, &wrong).unwrap_err();
        assert!(matches!(error, AssetsError::Refused { .. }), "{error}");
        wrong.version = "2".to_owned();
        wrong.size = out.len() as u64;
        wrong.sha256 = hex::encode(Sha256::digest(&out));
        let error = source.install(&config.dir, &wrong).unwrap_err();
        assert!(matches!(error, AssetsError::Refused { .. }), "{error}");
        assert!(!config.dir.join(STARTER_HUT).exists());
        fs::write(config.key_file.as_ref().unwrap(), "no").unwrap();
        let source = Source::of(&config).unwrap().unwrap();
        let error = source.offers().unwrap_err().to_string();
        assert!(error.contains("key"), "{error}");
        clear(&config.dir).unwrap();
    }
}
