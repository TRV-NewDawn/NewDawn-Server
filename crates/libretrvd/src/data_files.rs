//! The data files of `world.data_dir`, which an admin sees, checks, saves and takes back
//! (`data.files` and the methods after it). Each replaces a file built into the binary. What the
//! drop files and rewards.yaml hold changes at once, the other world files change the worlds made
//! from then on, and the rest is read when trvd starts.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use libretrv_admin::data_files::DataWhen;
use libretrv_world::data::Data;
use libretrv_world::start_data;
use sha2::{Digest as _, Sha256};

use crate::world::content::{CalendarData, ChallengesData, RewardsData};

/// The file of what play pays, which the hosts read.
pub(crate) const REWARDS: &str = "rewards.yaml";

/// trvd's own files read when it starts, beside [`start_data::FILES`].
const START: [&str; 3] = ["challenges.yaml", "events.yaml", "merchants.yaml"];

/// Where a file's text before its last change is kept, within the folder.
const BEFORE: &str = ".before";
/// Where the digest of the built-in file that an override was made over is kept.
const OVER: &str = ".over";

/// The texts of the files, by name.
pub(crate) type Texts = BTreeMap<&'static str, String>;

/// Every file, by name.
pub(crate) fn all() -> Vec<&'static str> {
    let mut files: Vec<&'static str> = (Data::FILES.into_iter())
        .chain([REWARDS])
        .chain(start_data::FILES)
        .chain(START)
        .collect();
    files.sort_unstable();
    files
}

/// The file called `name`.
pub(crate) fn named(name: &str) -> Option<&'static str> {
    all().into_iter().find(|file| *file == name)
}

/// When a change of `file` shows.
pub(crate) fn when(file: &str) -> DataWhen {
    if file == REWARDS || Data::DROP_FILES.contains(&file) {
        DataWhen::Now
    } else if Data::FILES.contains(&file) {
        DataWhen::NewWorlds
    } else {
        DataWhen::Restart
    }
}

/// The text built into the binary of `file`.
pub(crate) fn builtin(file: &str) -> &'static str {
    match file {
        REWARDS => crate::world::content::REWARDS_YAML,
        "challenges.yaml" => crate::world::content::CHALLENGES_YAML,
        "events.yaml" => crate::world::content::EVENTS_YAML,
        "merchants.yaml" => crate::world::host::MERCHANTS_YAML,
        _ => Data::builtin_text(file)
            .or_else(|| start_data::builtin_text(file))
            .unwrap_or_default(),
    }
}

/// The text of every file: the one in `dir`, else the built-in one.
pub(crate) fn read(dir: Option<&Path>) -> Result<Texts, String> {
    let mut texts = Texts::new();
    for file in all() {
        let own = match dir {
            Some(dir) => own_text(dir, file)?,
            None => None,
        };
        texts.insert(file, own.unwrap_or_else(|| builtin(file).to_owned()));
    }
    Ok(texts)
}

/// The text of `dir`'s own `file`; `None` without one.
pub(crate) fn own_text(dir: &Path, file: &str) -> Result<Option<String>, String> {
    text_at(&dir.join(file))
}

fn text_at(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

/// Whether trvd could start with `text` as its `file`, one it reads when it starts.
fn check_start(file: &str, text: &str) -> Result<(), String> {
    let named = |error: String| format!("{file}: {error}");
    match file {
        "challenges.yaml" => ChallengesData::parse(text).map(drop).map_err(named),
        "events.yaml" => CalendarData::parse(text).map(drop).map_err(named),
        "merchants.yaml" => crate::world::host::check_merchants(text).map_err(named),
        _ => start_data::check(file, text).map_err(|error| error.to_string()),
    }
}

/// What play pays by `texts`, whose start files are looked at too.
pub(crate) fn checked(texts: &Texts) -> Result<RewardsData, String> {
    for (file, text) in texts {
        if when(file) == DataWhen::Restart {
            check_start(file, text)?;
        }
    }
    let rewards = texts.get(REWARDS).map_or("", String::as_str);
    RewardsData::parse(rewards).map_err(|error| format!("{REWARDS}: {error}"))
}

/// The text of `file` that trvd runs with when it was read at the start; `None` for another.
pub(crate) fn started_with(file: &'static str) -> Option<&'static str> {
    (when(file) == DataWhen::Restart).then(|| start_data::text(file, builtin(file)))
}

/// Whether trvd could start with the files of `dir`.
pub fn check(dir: Option<&Path>) -> Result<(), String> {
    let texts = read(dir)?;
    checked(&texts)?;
    Data::parse_files(&|file| texts.get(file).map_or("", String::as_str))
        .map(drop)
        .map_err(|error| error.to_string())
}

/// Has trvd read the files of `dir` that are read once, before it reads any.
pub fn give(dir: Option<&Path>) -> Result<(), String> {
    let Some(dir) = dir else {
        return Ok(());
    };
    check(Some(dir))?;
    let mut texts = BTreeMap::new();
    for file in all() {
        // The forge's auras are found in the install when it is read.
        if when(file) != DataWhen::Restart && file != "forge.yaml" {
            continue;
        }
        if let Some(text) = own_text(dir, file)? {
            texts.insert(file.to_owned(), text);
        }
    }
    start_data::give(texts).map_err(|error| error.to_string())
}

/// What a text is known by: its SHA-256 in hex.
pub(crate) fn hash(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

/// Where `file`'s companion in `folder` is; the folders of names stay one level deep.
fn beside(dir: &Path, folder: &str, file: &str) -> PathBuf {
    dir.join(folder).join(file.replace('/', "_"))
}

/// `file`'s text before its last change.
pub(crate) fn before(dir: &Path, file: &str) -> Result<Option<String>, String> {
    text_at(&beside(dir, BEFORE, file))
}

/// Whether the built-in `file` is another than the one that the override in `dir` was made over.
pub(crate) fn builtin_moved(dir: &Path, file: &str) -> Result<bool, String> {
    let over = text_at(&beside(dir, OVER, file))?;
    Ok(over.is_some_and(|over| over != hash(builtin(file))))
}

/// Writes `text` at `path` whole or not at all.
fn write(path: &Path, text: &str) -> std::io::Result<()> {
    let folder = path.parent().unwrap_or(path);
    std::fs::create_dir_all(folder)?;
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let mut made = std::fs::File::create(&part)?;
    made.write_all(text.as_bytes())?;
    made.sync_all()?;
    std::fs::rename(&part, path)
}

/// Puts `text` in `dir` as `file` and keeps the text it replaces. The built-in text takes the
/// override away.
pub(crate) fn put(dir: &Path, file: &'static str, text: &str) -> Result<(), String> {
    let fault = |error: std::io::Error| format!("{file} could not be written: {error}");
    let now = own_text(dir, file)?.unwrap_or_else(|| builtin(file).to_owned());
    write(&beside(dir, BEFORE, file), &now).map_err(fault)?;
    let over = beside(dir, OVER, file);
    if text == builtin(file) {
        for path in [dir.join(file), over] {
            match std::fs::remove_file(path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(fault(error));
                }
                _ => {}
            }
        }
        return Ok(());
    }
    write(&over, &hash(builtin(file))).map_err(fault)?;
    write(&dir.join(file), text).map_err(fault)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_is_listed_once_and_built_in() {
        let files = all();
        assert_eq!(
            files.len(),
            Data::FILES.len() + 1 + start_data::FILES.len() + START.len()
        );
        assert!(files.windows(2).all(|pair| pair[0] < pair[1]), "{files:?}");
        for file in files {
            assert!(!builtin(file).is_empty(), "{file}");
        }
        check(None).unwrap();
    }

    #[test]
    fn a_bad_file_is_named() {
        for file in all() {
            let dir = tempfile::tempdir().unwrap();
            put(dir.path(), file, "nonsense: [").unwrap();
            let error = check(Some(dir.path())).unwrap_err();
            assert!(
                error.contains(file.rsplit('/').next().unwrap()),
                "{file}: {error}"
            );
        }
    }

    #[test]
    fn a_file_goes_back_to_what_it_was() {
        let folder = tempfile::tempdir().unwrap();
        let (dir, file) = (folder.path(), "delves/loot.yaml");
        let own = format!("{}\n# Zq\n", builtin(file));
        put(dir, file, &own).unwrap();
        assert_eq!(own_text(dir, file).unwrap().as_deref(), Some(&*own));
        assert_eq!(before(dir, file).unwrap().as_deref(), Some(builtin(file)));
        assert!(!builtin_moved(dir, file).unwrap());
        std::fs::write(beside(dir, OVER, file), "older").unwrap();
        assert!(builtin_moved(dir, file).unwrap());
        put(dir, file, builtin(file)).unwrap();
        assert_eq!(own_text(dir, file).unwrap(), None);
        assert_eq!(before(dir, file).unwrap().as_deref(), Some(&*own));
        assert!(!builtin_moved(dir, file).unwrap());
    }
}
