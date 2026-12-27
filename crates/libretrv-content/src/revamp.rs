//! Class revamps: LibreTRV's own versions of the game's classes, each a file of data/revamps.
//!
//! A revamp changes none of the game's prefabs. It has prefabs of its own beside them, under
//! `abilities/<class>/revamp/`, each a copy of one of the install's with some fields changed, and
//! names for them. [`Install::with_revamps`] makes them out of the install's bytes and offers them
//! as if the install held them, so a server and a client that name the same revamp read the same.
//! The original client has none of them: it is told [`Revamp::stand_in`]'s in their place.
//!
//! The file's keys:
//!
//! ```text
//! class     the class's file stem
//! version   goes up when a client that knows the version before no longer fits
//! kit       {the class's ability: what takes its place on the bar}
//! numbers   what the class's own rules read ([`NeonNinja`])
//! texts     {key: {locale: text}}: the language key is $revamp_<class>_<key>, and {a.b} in a text
//!           the number numbers.a.b, {a.b%} a hundred times it
//! prefabs   {name: {copy: a prefab, set: {field: value}}}
//! ```
//!
//! A field is `component.section.field`, then the place in a list or the field of an object, and on
//! (`0xAE.0.3.12`). It must be one the copied prefab holds, and the value takes its wire type: a
//! number with a decimal point is written as a float, one without as a whole number.

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use serde::Deserialize;
use serde_norway::Value as Yaml;

use crate::binfab::{self, Element, Field, Object, Value};
use crate::varint::zigzag;
use crate::{Error, Install};

mod neonninja;

pub use neonninja::{EnergyBlade, FinalTechnique, NeonNinja, Ramp};

/// The files of data/revamps.
const FILES: [&str; 1] = [include_str!("../../../data/revamps/neonninja.yaml")];

/// The folder of a class's revamped abilities, below its own.
const FOLDER: &str = "revamp";

/// The locales whose decimal sign is a point.
const POINT_LOCALES: [&str; 2] = ["en", "zh"];

/// One class's revamp, as its file has it (module docs).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revamp {
    class: String,
    version: u32,
    kit: BTreeMap<String, String>,
    numbers: Yaml,
    texts: BTreeMap<String, BTreeMap<String, String>>,
    prefabs: BTreeMap<String, Copied>,
}

/// A prefab made of an install's.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Copied {
    /// The prefab it copies, below `prefabs/`.
    copy: String,
    /// What it changes, by field.
    #[serde(default)]
    set: BTreeMap<String, Yaml>,
}

impl Revamp {
    /// The revamps this build knows.
    pub fn all() -> &'static [Arc<Self>] {
        static ALL: LazyLock<Vec<Arc<Revamp>>> = LazyLock::new(|| {
            let read = |text: &&str| Arc::new(Revamp::parse(text).expect("a built-in revamp"));
            FILES.iter().map(read).collect()
        });
        &ALL
    }

    /// The revamp of the class of file stem `class`, if this build knows one.
    pub fn of_class(class: &str) -> Option<&'static Arc<Self>> {
        Self::all().iter().find(|revamp| revamp.class == class)
    }

    /// Reads a file of data/revamps.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let bad = |why: String| Error::Revamp(why);
        let read: Self = serde_norway::from_str(text).map_err(|error| bad(error.to_string()))?;
        for (key, texts) in &read.texts {
            if !texts.contains_key("en") {
                return Err(bad(format!("the text {key} has no en")));
            }
            for (locale, text) in texts {
                read.filled(locale, text)
                    .map_err(|why| bad(format!("the {locale} text {key}: {why}")))?;
            }
        }
        for to in read.kit.values() {
            read.names(to)
                .map_err(|why| bad(format!("the kit: {why}")))?;
        }
        for (name, copied) in &read.prefabs {
            for (path, value) in &copied.set {
                field_path(path).ok_or_else(|| bad(format!("{name}: no field path {path:?}")))?;
                let one = std::slice::from_ref(value);
                for value in value.as_sequence().map_or(one, Vec::as_slice) {
                    let named = value.as_str().map_or(Ok(()), |value| read.names(value));
                    named.map_err(|why| bad(format!("{name}: {why}")))?;
                }
            }
        }
        Ok(read)
    }

    /// The class's file stem.
    #[must_use]
    pub fn class(&self) -> &str {
        &self.class
    }

    /// What a client that knows it says at its login (`libretrv_codec::revamp`), and what trvd
    /// asks for: `revamp:<class>:<version>`.
    #[must_use]
    pub fn name(&self) -> String {
        format!("revamp:{}:{}", self.class, self.version)
    }

    /// Each of the class's abilities it replaces, with what takes its place on the bar.
    pub fn kit(&self) -> impl Iterator<Item = (&str, &str)> {
        (self.kit.iter()).map(|(from, to)| (from.as_str(), to.as_str()))
    }

    /// The numbers of the class's rules.
    pub fn numbers<'a, T: Deserialize<'a>>(&'a self) -> Result<T, Error> {
        T::deserialize(&self.numbers)
            .map_err(|error| Error::Revamp(format!("{}'s numbers: {error}", self.class)))
    }

    /// The folder of its prefabs, below `prefabs/`.
    #[must_use]
    pub fn folder(&self) -> String {
        format!("abilities/{}/{FOLDER}/", self.class)
    }

    /// The path of its prefab `name`, below `prefabs/`.
    #[must_use]
    pub fn path(&self, name: &str) -> String {
        self.folder() + name
    }

    /// The prefab of the game's that its own at `path` was made of, which every client has; `None`
    /// for a prefab that is not its own.
    #[must_use]
    pub fn stand_in(&self, path: &str) -> Option<&str> {
        let name = path
            .strip_prefix("abilities/")?
            .strip_prefix(&*self.class)?;
        let name = name.strip_prefix('/')?.strip_prefix(FOLDER)?;
        let copied = self.prefabs.get(name.strip_prefix('/')?)?;
        Some(&copied.copy)
    }

    /// The language key of its text `key`.
    #[must_use]
    pub fn text_key(&self, key: &str) -> String {
        format!("$revamp_{}_{key}", self.class)
    }

    /// Its text `key` in `locale`, else in English, with its numbers in place.
    #[must_use]
    pub fn text(&self, key: &str, locale: &str) -> Option<String> {
        let texts = self.texts.get(key)?;
        let (locale, text) = match texts.get(locale) {
            Some(text) => (locale, text),
            None => ("en", texts.get("en")?),
        };
        self.filled(locale, text).ok()
    }

    /// Its files, path and bytes: the prefabs made of `install`'s, and its texts in each language
    /// `install` has.
    pub(crate) fn files(&self, install: &Install) -> Result<Vec<(String, Vec<u8>)>, Error> {
        let mut files = Vec::new();
        for (name, copied) in &self.prefabs {
            let data = install.read(&format!("prefabs/{}.binfab", copied.copy))?;
            let made = copied.made(&data);
            let made = made.map_err(|why| Error::Revamp(format!("{name}: {why}")))?;
            files.push((format!("prefabs/{}.binfab", self.path(name)), made));
        }
        let folder = format!("{}/", crate::tables::LANGUAGES_DIR);
        let locale = |path: &str| {
            let at = path.get(folder.len()..)?;
            let lang = path[..folder.len()].eq_ignore_ascii_case(&folder);
            let (locale, _) = at.split_once('/').filter(|_| lang)?;
            Some(locale.to_owned())
        };
        let locales = install.iter().filter_map(|entry| locale(entry.path()));
        for locale in locales.collect::<std::collections::BTreeSet<_>>() {
            let texts = self.texts.keys().filter_map(|key| {
                Some((
                    self.text_key(key),
                    self.text(key, &locale.to_ascii_lowercase())?,
                ))
            });
            let path = format!("{folder}{locale}/revamp_{}.binfab", self.class);
            files.push((path, language_file(&texts.collect::<Vec<_>>())));
        }
        Ok(files)
    }

    /// Whether `value`, where it names a prefab or a text of a revamp, names one of its own.
    fn names(&self, value: &str) -> Result<(), String> {
        let prefab = value.strip_prefix(&self.folder());
        if prefab.is_some_and(|name| !self.prefabs.contains_key(name)) {
            return Err(format!("no prefab {value}"));
        }
        let text = value.strip_prefix(&self.text_key(""));
        if text.is_some_and(|key| !self.texts.contains_key(key)) {
            return Err(format!("no text {value}"));
        }
        Ok(())
    }

    /// `text` in `locale` with its numbers in place, or which of them it lacks.
    fn filled(&self, locale: &str, text: &str) -> Result<String, String> {
        let (mut out, mut rest) = (String::new(), text);
        while let Some((before, after)) = rest.split_once('{') {
            let (name, after) = after.split_once('}').ok_or("an open {")?;
            out.push_str(before);
            let (path, factor) = match name.strip_suffix('%') {
                Some(path) => (path, 100.0),
                None => (name, 1.0),
            };
            let number = path.split('.').try_fold(&self.numbers, |at, key| match at {
                Yaml::Sequence(items) => items.get(key.parse::<usize>().ok()?),
                _ => at.get(key),
            });
            let number = number.and_then(Yaml::as_f64);
            let number = number.ok_or_else(|| format!("no number {path}"))? * factor;
            // Two decimals at most, without the zeros a float's own digits would bring.
            let number = ((number * 100.0).round() / 100.0).to_string();
            if POINT_LOCALES.contains(&locale) {
                out.push_str(&number);
            } else {
                out.push_str(&number.replace('.', ","));
            }
            rest = after;
        }
        Ok(out + rest)
    }
}

/// The stand-in of the prefab at `path` among `revamps` ([`Revamp::stand_in`]); `None` for a prefab
/// of the game's.
pub fn stand_in<'a>(revamps: &'a [Arc<Revamp>], path: &str) -> Option<&'a str> {
    revamps.iter().find_map(|revamp| revamp.stand_in(path))
}

/// A field of a prefab: its component, its section, and the fields and places from there.
type FieldPath = (u64, usize, Vec<u64>);

fn field_path(path: &str) -> Option<FieldPath> {
    let mut parts = path.split('.');
    let component = parts.next()?.strip_prefix("0x")?;
    let component = u64::from_str_radix(component, 16).ok()?;
    let section = parts.next()?.parse().ok()?;
    let steps: Option<Vec<u64>> = parts.map(|part| part.parse().ok()).collect();
    let steps = steps.filter(|steps| !steps.is_empty())?;
    Some((component, section, steps))
}

impl Copied {
    /// The prefab made of the copied one's bytes `data`, or what does not fit.
    fn made(&self, data: &[u8]) -> Result<Vec<u8>, String> {
        let mut entity = binfab::parse_entity(data)
            .map_err(|failure| format!("{} is no entity: {failure}", self.copy))?
            .into_owned();
        for (path, value) in &self.set {
            field_path(path)
                .and_then(|path| set_field(&mut entity, path, value))
                .ok_or_else(|| format!("{} holds no {path} that takes {value:?}", self.copy))?;
        }
        Ok(binfab::assemble_entity(&entity))
    }
}

/// Sets the field `path` of `entity` to `value`; `None` when it holds none that takes it.
fn set_field(
    entity: &mut binfab::Entity,
    (component, section, steps): FieldPath,
    value: &Yaml,
) -> Option<()> {
    let mut components = entity.components.iter_mut();
    let (_, body) = components.find(|(kind, _)| *kind == component)?;
    let held = body.clone();
    let mut document = binfab::parse_sections(&held);
    if !document.is_complete() {
        return None;
    }
    let section = document.sections.get_mut(section)?;
    set(field_in(section, &steps)?, value)?;
    *body = binfab::encode_document(&document).into();
    Some(())
}

/// The value `steps` lead to from the fields of `object`.
fn field_in<'t, 'a>(object: &'t mut Object<'a>, steps: &[u64]) -> Option<&'t mut Value<'a>> {
    let (number, rest) = steps.split_first()?;
    let mut fields = object.fields.iter_mut();
    let value = &mut fields.find(|field| field.number == *number)?.value;
    if rest.is_empty() {
        return Some(value);
    }
    let (place, further) = rest.split_first()?;
    match value {
        Value::Object(object) => field_in(object, rest),
        Value::Vector { items, .. } | Value::FixedArray { items, .. } => {
            let item = items.get_mut(usize::try_from(*place).ok()?)?;
            if further.is_empty() {
                return Some(item);
            }
            match item {
                Value::Object(object) => field_in(object, further),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Puts `new` in `slot`, in its wire type; `None` when it has no form there.
fn set<'a>(slot: &mut Value<'a>, new: &'a Yaml) -> Option<()> {
    let int = || new.as_i64().or_else(|| new.as_bool().map(i64::from));
    let float = || new.as_f64().filter(|_| new.is_f64());
    match slot {
        Value::Varint(held) => *held = zigzag(int()?),
        Value::Uint(held) => *held = u64::try_from(int()?).ok()?,
        Value::Fixed32(held) => {
            *held = match float() {
                Some(number) => (number as f32).to_bits(),
                None => u32::from_le_bytes(i32::try_from(int()?).ok()?.to_le_bytes()),
            }
        }
        Value::Fixed64(held) => {
            *held = match float() {
                Some(number) => number.to_bits(),
                None => u64::from_le_bytes(int()?.to_le_bytes()),
            }
        }
        Value::Bytes(held) => *held = new.as_str()?.as_bytes(),
        Value::Vector { items, element, .. } => {
            let made = new.as_sequence()?.iter().map(|new| {
                let mut item = match element {
                    Element::Scalar(0x0) => Value::Varint(0),
                    Element::Scalar(0x2) => Value::Uint(0),
                    Element::Scalar(0x4) => Value::Fixed32(0),
                    Element::Scalar(0x6) => Value::Fixed64(0),
                    Element::Scalar(0x8) => Value::Bytes(b""),
                    _ => return None,
                };
                set(&mut item, new)?;
                Some(item)
            });
            *items = made.collect::<Option<_>>()?;
        }
        _ => return None,
    }
    Some(())
}

/// A language file of `texts`, key and text ([`crate::tables::parse_language_file`]).
fn language_file(texts: &[(String, String)]) -> Vec<u8> {
    fn entry((key, text): &(String, String)) -> Value<'_> {
        let fields = [(0, key), (1, text)].map(|(number, text)| Field {
            number,
            value: Value::Bytes(text.as_bytes()),
        });
        Value::Object(Object {
            fields: fields.into(),
        })
    }
    let root = Field {
        number: 0,
        value: Value::Vector {
            items: texts.iter().map(entry).collect(),
            element: Element::Composite(2),
            header_extra: 0,
        },
    };
    binfab::encode_sections(&[Object { fields: vec![root] }])
}

#[cfg(test)]
mod tests;
