//! The server's data files: `data.files`, `data.show`, `data.check`, `data.save` and
//! `data.restore`.

use serde::{Deserialize, Serialize};

use crate::InvalidValue;

/// The most bytes of a data file.
pub const DATA_TEXT_MAX: usize = 400 * 1024;

/// When a change of a data file shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataWhen {
    /// At once, in the worlds that are open too.
    Now,
    /// In the worlds made from then on.
    NewWorlds,
    /// When trvd starts again.
    Restart,
}

/// A data file as `data.files` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataFileRow {
    /// Its name.
    pub file: String,
    /// When a change of it shows.
    pub when: DataWhen,
    /// Whether the server has its own in place of the built-in one.
    pub own: bool,
    /// Whether the built-in one changed since the server's own was made.
    pub builtin_moved: bool,
    /// Whether it waits for a restart.
    pub waits: bool,
    /// Whether there is a text before its last change to go back to.
    pub before: bool,
    /// Its size in bytes.
    pub bytes: u64,
}

/// Result of `data.files`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataFiles {
    /// Whether trvd.yaml names a folder for them (`world.data_dir`), without which none is saved.
    pub folder: bool,
    /// The files, by name.
    pub files: Vec<DataFileRow>,
}

/// Which text of a data file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataText {
    /// The one in use, or waiting for a restart.
    #[default]
    Current,
    /// The one built into trvd.
    Builtin,
    /// The one before the last change.
    Before,
}

/// Parameters of `data.show`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DataShowParams {
    /// The file.
    pub file: String,
    /// Which of its texts.
    #[serde(default)]
    pub which: DataText,
}

/// Result of `data.show`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataFile {
    /// The file.
    #[serde(flatten)]
    pub row: DataFileRow,
    /// The text asked for.
    pub text: String,
    /// The SHA-256 of the current text in hex, which a change of it names.
    pub hash: String,
}

/// Parameters of `data.check`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DataCheckParams {
    /// The file.
    pub file: String,
    /// The text it would have.
    pub text: String,
}

/// Result of `data.check`: the file is right.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataChecked {
    /// When the change would show.
    pub when: DataWhen,
    /// What is odd in it, each in a line.
    pub notes: Vec<String>,
}

/// Parameters of `data.save`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DataSaveParams {
    /// The file.
    pub file: String,
    /// Its new text.
    pub text: String,
    /// The hash of the text it replaces ([`DataFile::hash`]), another refusing the change;
    /// without one it replaces any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
}

/// Parameters of `data.restore`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DataRestoreParams {
    /// The file.
    pub file: String,
    /// The text it gets back: the built-in one, or the one before the last change.
    pub to: DataText,
    /// The hash of the text it replaces ([`DataFile::hash`]), another refusing the change;
    /// without one it replaces any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
}

/// Checks the length of a data file's `text`.
pub(crate) fn check_text(text: &str) -> Result<(), InvalidValue> {
    if text.len() > DATA_TEXT_MAX {
        return Err(InvalidValue::new(format!(
            "a data file is at most {} KiB",
            DATA_TEXT_MAX / 1024
        )));
    }
    Ok(())
}
