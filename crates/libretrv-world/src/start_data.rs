//! The data files read once, when trvd starts: a change of one takes a restart. What is built
//! from them at the start (the prefabs read, where dungeons stand) could not follow a reload.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use crate::data::DataError;

/// The files of this crate read at the start, in trvd's `world.data_dir` or built in.
pub const FILES: [&str; 6] = [
    "five_star.yaml",
    "subclass.yaml",
    "new_account.yaml",
    "delves/plan.yaml",
    "delves/mods.yaml",
    "delves/coins.yaml",
];

static GIVEN: OnceLock<BTreeMap<String, String>> = OnceLock::new();

/// Gives the files of `texts` in place of the built-in ones, before anything reads one.
pub fn give(texts: BTreeMap<String, String>) -> Result<(), DataError> {
    GIVEN
        .set(texts)
        .map_err(|_| DataError("the data files were read before they were given".to_owned()))
}

/// The text of `file`: the given one, else `builtin`. None can be given after this.
pub fn text(file: &str, builtin: &'static str) -> &'static str {
    let given = GIVEN.get_or_init(BTreeMap::new);
    given.get(file).map_or(builtin, String::as_str)
}

/// The text built into the binary of `file`, one of [`FILES`].
#[must_use]
pub fn builtin_text(file: &str) -> Option<&'static str> {
    Some(match file {
        "five_star.yaml" => crate::five_star::FIVE_STAR_YAML,
        "subclass.yaml" => crate::subclass::SUBCLASS_YAML,
        "new_account.yaml" => crate::new_start::NEW_ACCOUNT_YAML,
        "delves/plan.yaml" => crate::delves::PLAN_YAML,
        "delves/mods.yaml" => crate::delves::MODS_YAML,
        "delves/coins.yaml" => crate::delves::COINS_YAML,
        _ => return None,
    })
}

/// Whether trvd could start with `text` as `file`, one of [`FILES`].
pub fn check(file: &str, text: &str) -> Result<(), DataError> {
    match file {
        "five_star.yaml" => {
            let data = crate::five_star::FiveStarData::parse(text)
                .map_err(|error| DataError(format!("{file}: {error}")))?;
            let builtin = crate::five_star::FiveStarData::parse(crate::five_star::FIVE_STAR_YAML)
                .map_err(DataError)?;
            if data.placing() != builtin.placing() {
                return Err(DataError(format!(
                    "{file}: its shares, kits, weights and heights place the dungeons of worlds \
                     that stand already, and cannot change"
                )));
            }
            Ok(())
        }
        "subclass.yaml" => crate::subclass::SubclassData::parse(text).map(drop),
        "new_account.yaml" => crate::new_start::NewStart::parse(text).map(drop),
        _ => crate::delves::DelveData::check_part(file, text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_files_pass_their_check() {
        for file in FILES {
            check(file, builtin_text(file).unwrap()).unwrap();
            assert!(check(file, "nonsense: [").is_err(), "{file}");
        }
    }

    #[test]
    fn five_star_dungeons_stay_where_they_stand() {
        let moved = crate::five_star::FIVE_STAR_YAML.replacen("15: 0.30}", "15: 0.20}", 1);
        assert_ne!(moved, crate::five_star::FIVE_STAR_YAML);
        let error = check("five_star.yaml", &moved).unwrap_err().to_string();
        assert!(error.contains("cannot change"), "{error}");
    }
}
