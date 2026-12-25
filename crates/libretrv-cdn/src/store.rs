//! The folder: what is in it, and putting files and builds there.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::glyph::{self, Listed};
use crate::{Error, Result, parallel};

/// What the game changes in its own folder: the launcher fetches these when they are missing and
/// leaves them alone after that. A name that ends in `/` is a folder.
const CHANGES: [&str; 2] = ["Trove.cfg", "XIGNCODE/"];

/// `builds/<build>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Build {
    pub build: String,
    pub files: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    /// The game changes the file itself ([`CHANGES`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changes: bool,
}

/// What a command did to the folder.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Added {
    pub build: String,
    pub files: usize,
    pub bytes: u64,
    /// The files and bytes that no build had before.
    pub new_files: usize,
    pub new_bytes: u64,
    /// The files whose size is not the one in Glyph's list.
    pub odd: Vec<String>,
}

/// A file on its way into the folder.
struct Put {
    sha256: String,
    size: u64,
    new: bool,
}

/// Where [`Store::repair`] takes files from.
pub enum Source<'a> {
    /// A game folder.
    Game(&'a Path),
    Glyph(glyph::Glyph),
}

pub struct Store {
    root: PathBuf,
    /// Held for as long as the store is open, so that one command works on it at a time.
    _lock: File,
    next: AtomicU64,
}

impl Store {
    /// The folder `root`, made when it is not there.
    pub fn open(root: &Path) -> Result<Self> {
        for part in ["builds", "objects", "glyph"] {
            let part = root.join(part);
            fs::create_dir_all(&part).map_err(Error::file(&part))?;
        }
        let lock = root.join(".lock");
        let held = File::create(&lock).map_err(Error::file(&lock))?;
        if held.try_lock().is_err() {
            let why = format!("another trv-cdn works on {}", root.display());
            return Err(Error::Other(why));
        }
        let store = Self {
            root: root.to_owned(),
            _lock: held,
            next: AtomicU64::new(0),
        };
        for left in names(&store.root)? {
            if left.starts_with(".new-") {
                let left = store.root.join(left);
                fs::remove_file(&left).map_err(Error::file(&left))?;
            }
        }
        Ok(store)
    }

    /// The builds in the folder, by name.
    pub fn builds(&self) -> Result<Vec<String>> {
        let names = names(&self.root.join("builds"))?;
        let builds = names
            .iter()
            .filter_map(|name| Some(name.strip_suffix(".json")?.to_owned()));
        Ok(builds.collect())
    }

    /// The build `name`.
    pub fn build(&self, name: &str) -> Result<Build> {
        let path = self.list_of(name)?;
        let text = fs::read(&path).map_err(Error::file(&path))?;
        serde_json::from_slice(&text)
            .map_err(|error| Error::Other(format!("{}: {error}", path.display())))
    }

    /// Adds the build whose files are in `game`, by the `manifest.txt` that Glyph left there. A
    /// file that is in `originals` too is taken from there.
    pub fn add(&self, game: &Path, originals: Option<&Path>) -> Result<Added> {
        let list = game.join("manifest.txt");
        let text = fs::read_to_string(&list).map_err(Error::file(&list))?;
        let (build, listed) = glyph::read_list(&text)?;
        let puts = parallel::map(&listed, |file| {
            let original = originals.map(|folder| folder.join(&file.path));
            let from = original.filter(|path| path.is_file());
            let from = from.unwrap_or_else(|| game.join(&file.path));
            let mut source = File::open(&from).map_err(Error::file(&from))?;
            self.put(&mut source, &from.display().to_string())
        })?;
        self.finish(&build, &text, &listed, puts)
    }

    /// Adds the build that Glyph hands out now, fetching only the files that no build here has.
    pub fn add_newest(&self, glyph: &glyph::Glyph) -> Result<Added> {
        let newest = glyph.newest()?;
        let (build, listed) = glyph::read_list(&newest.list)?;
        if build != newest.build {
            let why = format!("Glyph's list of {} says it is {build}", newest.build);
            return Err(Error::Other(why));
        }
        let have = self.fetched_before()?;
        let puts = parallel::map(&listed, |file| {
            if let Some(sha256) = have.get(file) {
                return Ok(Put {
                    sha256: sha256.clone(),
                    size: file.size,
                    new: false,
                });
            }
            let mut body = glyph.file(&newest, file)?;
            let put = self.put(&mut body, &file.path)?;
            if put.size == file.size {
                Ok(put)
            } else {
                let (path, got, want) = (&file.path, put.size, file.size);
                let why = format!("{path} came with {got} bytes in place of {want}");
                Err(Error::Other(why))
            }
        })?;
        self.finish(&build, &newest.list, &listed, puts)
    }

    /// The SHA-256 of each file that a build here has, by its line in Glyph's list.
    fn fetched_before(&self) -> Result<HashMap<Listed, String>> {
        let mut have = HashMap::new();
        for name in self.builds()? {
            let list = self.root.join("glyph").join(format!("{name}.txt"));
            let text = fs::read_to_string(&list).map_err(Error::file(&list))?;
            let files = self.build(&name)?.files;
            let hashes: BTreeMap<_, _> = (files.into_iter())
                .map(|file| (file.path, (file.size, file.sha256)))
                .collect();
            for file in glyph::read_list(&text)?.1 {
                if let Some((size, sha256)) = hashes.get(&file.path)
                    && *size == file.size
                    && self.object(sha256).is_file()
                {
                    have.insert(file, sha256.clone());
                }
            }
        }
        Ok(have)
    }

    /// Writes the build's list last, so that it never names a file that is not there.
    fn finish(&self, build: &str, text: &str, listed: &[Listed], puts: Vec<Put>) -> Result<Added> {
        let path = self.list_of(build)?;
        let mut added = Added {
            build: build.to_owned(),
            files: listed.len(),
            ..Added::default()
        };
        let mut files = Vec::with_capacity(listed.len());
        let mut new = BTreeSet::new();
        for (file, put) in listed.iter().zip(puts) {
            added.bytes += put.size;
            if put.size != file.size {
                added.odd.push(file.path.clone());
            }
            if put.new && new.insert(put.sha256.clone()) {
                added.new_files += 1;
                added.new_bytes += put.size;
            }
            files.push(Entry {
                changes: changes(&file.path),
                path: file.path.clone(),
                size: put.size,
                sha256: put.sha256,
            });
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let list = Build {
            build: build.to_owned(),
            files,
        };
        let list = serde_json::to_vec(&list).map_err(|error| Error::Other(error.to_string()))?;
        let glyphs = self.root.join("glyph").join(format!("{build}.txt"));
        self.write(&glyphs, text.as_bytes())?;
        self.write(&path, &list)?;
        Ok(added)
    }

    /// The files of `build`, or of every build, that are missing or whose SHA-256 is wrong.
    pub fn check(&self, build: Option<&str>) -> Result<Vec<String>> {
        let bad = self.bad(build)?;
        Ok(bad.into_iter().map(|entry| entry.path).collect())
    }

    fn bad(&self, build: Option<&str>) -> Result<Vec<Entry>> {
        let builds = match build {
            Some(build) => vec![build.to_owned()],
            None => self.builds()?,
        };
        let mut objects = BTreeMap::new();
        for build in builds {
            for file in self.build(&build)?.files {
                objects.insert(file.sha256.clone(), file);
            }
        }
        let objects: Vec<_> = objects.into_values().collect();
        let bad = parallel::map(&objects, |entry| {
            let object = self.object(&entry.sha256);
            let hash = File::open(&object).and_then(|mut file| copy(&mut file, &mut io::sink()));
            Ok((!hash.is_ok_and(|(hash, _)| hash == entry.sha256)).then(|| entry.clone()))
        })?;
        Ok(bad.into_iter().flatten().collect())
    }

    /// Fetches each missing or wrong file of `build`, or of every build, again: from the game
    /// folder `game`, or from Glyph's newest build. Returns the paths that are still bad.
    pub fn repair(&self, build: Option<&str>, from: &Source<'_>) -> Result<Vec<String>> {
        let bad = self.bad(build)?;
        let newest = match from {
            Source::Glyph(glyph) if !bad.is_empty() => {
                let newest = glyph.newest()?;
                let listed = glyph::read_list(&newest.list)?.1;
                Some((glyph, newest, listed))
            }
            _ => None,
        };
        let left = parallel::map(&bad, |entry| {
            let mended = match (from, &newest) {
                (Source::Game(game), _) => match File::open(game.join(&entry.path)) {
                    Ok(mut file) => self.mend(&mut file, entry)?,
                    Err(_) => false,
                },
                (_, Some((glyph, newest, listed))) => {
                    let same = |file: &&Listed| file.path == entry.path && file.size == entry.size;
                    match listed.iter().find(same) {
                        Some(file) => self.mend(&mut glyph.file(newest, file)?, entry)?,
                        None => false,
                    }
                }
                _ => false,
            };
            Ok((!mended).then(|| entry.path.clone()))
        })?;
        Ok(left.into_iter().flatten().collect())
    }

    /// Puts `source` in the place of `entry`'s file, if it is that file.
    fn mend(&self, source: &mut impl Read, entry: &Entry) -> Result<bool> {
        let (part, mut file) = self.part()?;
        let copied = copy(source, &mut file).and_then(|done| file.sync_all().map(|()| done));
        if copied.is_ok_and(|(sha256, _)| sha256 == entry.sha256) {
            self.place(&part, &self.object(&entry.sha256))?;
            return Ok(true);
        }
        fs::remove_file(&part).map_err(Error::file(&part))?;
        Ok(false)
    }

    /// Removes `build` and the files that no other build has; returns how many went.
    pub fn remove(&self, build: &str) -> Result<usize> {
        let gone = self.build(build)?.files;
        let list = self.list_of(build)?;
        fs::remove_file(&list).map_err(Error::file(&list))?;
        let glyphs = self.root.join("glyph").join(format!("{build}.txt"));
        fs::remove_file(&glyphs).map_err(Error::file(&glyphs))?;
        let mut kept = BTreeSet::new();
        for other in self.builds()? {
            let files = self.build(&other)?.files;
            kept.extend(files.into_iter().map(|file| file.sha256));
        }
        let gone: BTreeSet<_> = gone.into_iter().map(|file| file.sha256).collect();
        let gone: Vec<_> = gone.difference(&kept).collect();
        for sha256 in &gone {
            let object = self.object(sha256);
            fs::remove_file(&object).map_err(Error::file(&object))?;
        }
        Ok(gone.len())
    }

    fn put(&self, source: &mut impl Read, name: &str) -> Result<Put> {
        let (part, mut file) = self.part()?;
        let copied = copy(source, &mut file).and_then(|done| file.sync_all().map(|()| done));
        let (sha256, size) = copied.map_err(|error| {
            let _ = fs::remove_file(&part);
            Error::File(name.to_owned(), error)
        })?;
        let object = self.object(&sha256);
        let new = !object.is_file();
        if new {
            self.place(&part, &object)?;
        } else {
            fs::remove_file(&part).map_err(Error::file(&part))?;
        }
        Ok(Put { sha256, size, new })
    }

    fn write(&self, path: &Path, bytes: &[u8]) -> Result<()> {
        let (part, mut file) = self.part()?;
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(Error::file(&part))?;
        self.place(&part, path)
    }

    fn part(&self) -> Result<(PathBuf, File)> {
        let number = self.next.fetch_add(1, Ordering::Relaxed);
        let part = self.root.join(format!(".new-{number}"));
        let file = File::create(&part).map_err(Error::file(&part))?;
        Ok((part, file))
    }

    fn place(&self, part: &Path, path: &Path) -> Result<()> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(Error::file(folder))?;
        }
        fs::rename(part, path).map_err(Error::file(path))
    }

    fn object(&self, sha256: &str) -> PathBuf {
        let folder = sha256.get(..2).unwrap_or_default();
        self.root.join("objects").join(folder).join(sha256)
    }

    fn list_of(&self, build: &str) -> Result<PathBuf> {
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        if build.is_empty() || build.starts_with('.') || !build.chars().all(plain) {
            return Err(Error::Other(format!("{build:?} is no name of a build")));
        }
        Ok(self.root.join("builds").join(format!("{build}.json")))
    }
}

fn changes(path: &str) -> bool {
    CHANGES.iter().any(|name| {
        let folder = name.ends_with('/') && path.starts_with(name);
        folder || path == *name
    })
}

/// Copies `source` into `to`; its SHA-256 and size.
fn copy(source: &mut impl Read, to: &mut impl Write) -> io::Result<(String, u64)> {
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut piece = vec![0; 256 * 1024];
    loop {
        let read = match source.read(&mut piece) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        hash.update(&piece[..read]);
        to.write_all(&piece[..read])?;
        size += read as u64;
    }
    Ok((hex::encode(hash.finalize()), size))
}

fn names(folder: &Path) -> Result<Vec<String>> {
    let entries = fs::read_dir(folder).map_err(Error::file(folder))?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(Error::file(folder))?;
        names.extend(entry.file_name().into_string());
    }
    names.sort();
    Ok(names)
}
