//! The titles the built hub's `TitleService` lists (data/titles.yaml), its component 0x80C. The
//! table says which titles there are and where they stand on a name; their names' and
//! descriptions' keys are the install's.

use std::collections::HashSet;
use std::sync::LazyLock;

use libretrv_content::Install;
use libretrv_content::binfab::{self, Element, Field, Object, Value};
use libretrv_content::tables::{TitleLocation, collection_type, parse_language_file, text_object};
use libretrv_content::varint::zigzag;
use serde::Deserialize;

const TITLES_YAML: &str = include_str!("../../../../../../data/titles.yaml");

/// The server's own titles, rows as data/titles.yaml's.
const SERVER_TITLES_YAML: &str = include_str!("../../../../../../data/server_titles.yaml");

/// The language file that holds the titles' texts, the same keys in every language.
const TEXTS: &str = "languages/en/prefabs_titles.binfab";

/// The highest value of a rule's range, for none.
const NO_MOST: i64 = i32::MAX as i64;

/// data/titles.yaml.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TitlesFile {
    titles: Vec<Row>,
}

/// Titles of the same words.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    lasts: Option<Lasts>,
    #[serde(default)]
    season: Option<Season>,
    #[serde(default)]
    prefix: Vec<TitleRow>,
    #[serde(default)]
    suffix: Vec<TitleRow>,
    #[serde(default)]
    both: Vec<TitleRow>,
}

/// A title by its id alone, or with more to it.
#[derive(Deserialize)]
#[serde(untagged)]
enum TitleRow {
    Id(String),
    More(More),
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct More {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    shows: Option<i64>,
    #[serde(default)]
    counter: Option<Counter>,
    #[serde(default)]
    rule: Option<Rule>,
}

/// How long a title is held, a `KResetType`.
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Lasts {
    Weekly = 2,
    Monthly = 3,
    Season = 4,
    ThreeHours = 7,
}

/// A season as a title's f14 numbers it.
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Season {
    Fall = 1,
    Winter = 2,
    Spring = 3,
    Summer = 4,
}

impl Season {
    /// The tag its season puts on every player (data/events.yaml `seasons`).
    fn tag(self) -> &'static str {
        match self {
            Self::Fall => "current_season_fall",
            Self::Winter => "current_season_winter",
            Self::Spring => "current_season_spring",
            Self::Summer => "current_season_summer",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Fall => Self::Winter,
            Self::Winter => Self::Spring,
            Self::Spring => Self::Summer,
            Self::Summer => Self::Fall,
        }
    }
}

/// Whether a title's own count starts again.
#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Counter {
    Reset,
    Kept,
}

/// What gives a title: a requirement of the client's (`libretrv_world::requirements`).
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Rule {
    Metric(i64, i64),
    Level(i64),
    PowerRank(i64),
    Privilege(i64),
    TitleCount(u64),
    Patron,
    Season(Season),
    Titles(Vec<String>),
    Objective(String),
    Profession(i64, f32),
    Mount(String),
    All(Vec<Rule>),
    Any(Vec<Rule>),
}

fn data() -> &'static TitlesFile {
    static DATA: LazyLock<TitlesFile> =
        LazyLock::new(|| serde_norway::from_str(TITLES_YAML).expect("data/titles.yaml"));
    &DATA
}

/// data/server_titles.yaml.
fn server_data() -> &'static TitlesFile {
    static DATA: LazyLock<TitlesFile> = LazyLock::new(|| {
        serde_norway::from_str(SERVER_TITLES_YAML).expect("data/server_titles.yaml")
    });
    &DATA
}

/// Whether `id` is one of the server's own titles, which an admin alone gives, by its id.
pub(crate) fn server_title(id: &str) -> bool {
    listed(server_data(), &HashSet::new())
        .iter()
        .any(|title| title.id == id)
}

/// The 0x80C `body` with the server's own titles after its own.
pub(super) fn with_server_titles(body: &[u8]) -> Vec<u8> {
    let listed = listed(server_data(), &HashSet::new());
    let mut document = binfab::parse_sections(body);
    let list = (document.sections.first_mut())
        .and_then(|root| root.fields.iter_mut().find(|field| field.number == 0))
        .and_then(|field| match &mut field.value {
            Value::Object(list) => list.fields.iter_mut().find(|field| field.number == 0),
            _ => None,
        });
    let Some(Value::Vector { items, .. }) = list.map(|field| &mut field.value) else {
        return body.to_vec();
    };
    items.extend(listed.iter().map(Listed::element));
    binfab::encode_sections(&document.sections)
}

/// A title as the service lists it: its row, and its texts' keys.
struct Listed<'a> {
    row: &'a Row,
    id: &'a str,
    more: Option<&'a More>,
    location: TitleLocation,
    name: String,
    text: String,
}

/// The ids of the titles.
#[cfg(test)]
pub(super) fn ids() -> impl Iterator<Item = &'static str> {
    listed(data(), &HashSet::new())
        .into_iter()
        .map(|title| title.id)
}

/// The 0x80C body of the titles, their texts' keys those `install` holds.
pub(super) fn body(install: Option<&Install>) -> Vec<u8> {
    let texts = install.and_then(|install| install.read(TEXTS).ok());
    let texts = texts.as_deref().map(parse_language_file);
    let entries = texts.iter().flat_map(|file| &file.entries);
    let listed = listed(data(), &entries.map(|(key, _)| key.as_ref()).collect());
    let list = field(
        0,
        vector(
            listed.iter().map(Listed::element).collect(),
            Element::Composite(2),
        ),
    );
    let list = Object { fields: vec![list] };
    binfab::encode_sections(&[Object {
        fields: vec![field(0, Value::Object(list))],
    }])
}

/// The titles of `file` in its order, with their texts' keys among `keys`: a title's
/// name by its plain key where they hold none of its.
fn listed(file: &'static TitlesFile, keys: &HashSet<&str>) -> Vec<Listed<'static>> {
    let mut titles = Vec::new();
    for row in &file.titles {
        let places = [
            (TitleLocation::Prefix, "_prefix", &row.prefix),
            (TitleLocation::Suffix, "_suffix", &row.suffix),
            (TitleLocation::Both, "", &row.both),
        ];
        for (location, place, rows) in places {
            for title in rows {
                let (id, more) = match title {
                    TitleRow::Id(id) => (id, None),
                    TitleRow::More(more) => (&more.id, Some(more)),
                };
                let own = |end: &str| format!("$prefabs_titles_{id}{end}");
                let held = |ends: &[&str]| {
                    let mut own = ends.iter().map(|end| own(end));
                    own.find(|key| keys.contains(key.as_str()))
                };
                let named = more.and_then(|more| more.name.clone());
                let name = named.or_else(|| held(&["", "_name", place]));
                let text = row.text.clone();
                let text = text.or_else(|| held(&["_description", "_desc"]));
                titles.push(Listed {
                    row,
                    id,
                    more,
                    location,
                    name: name.unwrap_or_else(|| own("")),
                    text: text.unwrap_or_default(),
                });
            }
        }
    }
    titles
}

impl Listed<'_> {
    /// Its element of the service's list, in the official form: not a favourite, new, and with
    /// no end.
    fn element(&self) -> Value<'_> {
        let &Row { lasts, season, .. } = self.row;
        let more = self.more;
        let given = more.and_then(|more| more.rule.as_ref());
        let rule = match (given, season) {
            (Some(rule), _) => rule.requirement(),
            // It is worn in its season and the next.
            (None, Some(season)) => {
                let worn = [season, season.next()].map(|season| Value::Object(season.tagged()));
                requirement("setany", vec![vector(worn.into(), Element::Composite(2))])
            }
            (None, None) => Object {
                fields: vec![
                    field(0, text("null")),
                    field(1, Value::Object(Object::default())),
                ],
            },
        };
        let counter = more.and_then(|more| more.counter);
        let tags = self.row.tags.iter().map(|tag| text(tag)).collect();
        let never = Object {
            fields: vec![field(0, Value::Fixed64(0))],
        };
        let fields = [
            text(self.id),
            Value::Object(text_object(&self.name)),
            int(self.location.code()),
            Value::Object(rule),
            vector(tags, Element::Scalar(8)),
            int(0),
            int(1),
            text(&self.text),
            int(given.is_some().into()),
            int(lasts.map_or(0, |lasts| lasts as i64)),
            int(more.and_then(|more| more.shows).unwrap_or(-1)),
            Value::Object(never),
            int((counter == Some(Counter::Kept)).into()),
            int(counter.is_some().into()),
            int(season.map_or(0, |season| season as i64)),
        ];
        Value::Object(numbered(fields))
    }
}

impl Season {
    /// The requirement of its tag.
    fn tagged(self) -> Object<'static> {
        let tags = vector(vec![text(self.tag())], Element::Scalar(8));
        requirement("tags", vec![tags])
    }
}

impl Rule {
    /// The requirement as the service holds it: its class by name, then its base's text and its
    /// own fields.
    fn requirement(&self) -> Object<'_> {
        match self {
            Self::Metric(metric, least) => {
                let own = vec![int(*least), int(NO_MOST), int(*metric), int(0)];
                requirement("playermetric", own)
            }
            Self::Level(least) => requirement("metalevel", vec![int(*least), int(0), int(0)]),
            Self::PowerRank(least) => {
                requirement("highestpowerlevel", vec![int(*least), int(NO_MOST), int(0)])
            }
            Self::Privilege(least) => requirement("privilegelevel", vec![int(*least)]),
            Self::TitleCount(least) => requirement("HasNumberTitle", vec![Value::Uint(*least)]),
            Self::Patron => requirement("patron", Vec::new()),
            Self::Season(season) => season.tagged(),
            Self::Titles(titles) => {
                let titles = titles.iter().map(|title| text(title)).collect();
                requirement("HasTitle", vec![vector(titles, Element::Scalar(8)), int(1)])
            }
            Self::Objective(objective) => {
                let own = vec![text(objective), text(""), int(0), int(0)];
                requirement("personalobjective", own)
            }
            Self::Profession(profession, rank) => {
                let [rank, none] = [*rank, 0.0].map(|rank| Value::Fixed32(rank.to_bits()));
                requirement("Profession", vec![int(*profession), rank, none, int(0)])
            }
            Self::Mount(mount) => {
                let mount = [
                    int(collection_type::MOUNT),
                    text(mount),
                    text(""),
                    Value::Fixed64(u64::MAX),
                ];
                let mounts = vec![Value::Object(numbered(mount))];
                requirement(
                    "HasCollection",
                    vec![vector(mounts, Element::Composite(2)), int(1)],
                )
            }
            Self::All(rules) => requirement("setall", Self::parts(rules)),
            Self::Any(rules) => requirement("setany", Self::parts(rules)),
        }
    }

    /// The own field of a requirement made of `rules`.
    fn parts(rules: &[Self]) -> Vec<Value<'_>> {
        let rules = rules.iter().map(|rule| Value::Object(rule.requirement()));
        vec![vector(rules.collect(), Element::Composite(2))]
    }
}

/// The requirement of the class `kind` with its own fields `own`, from 0 up, and no refusal text.
fn requirement<'a>(kind: &'static str, own: Vec<Value<'a>>) -> Object<'a> {
    let sections = vec![text_object(""), numbered(own)];
    Object {
        fields: vec![field(0, text(kind)), field(1, Value::Sections(sections))],
    }
}

/// An object of `values` as its fields, from 0 up.
fn numbered<'a>(values: impl IntoIterator<Item = Value<'a>>) -> Object<'a> {
    let fields = (0..)
        .zip(values)
        .map(|(number, value)| field(number, value));
    Object {
        fields: fields.collect(),
    }
}

fn field(number: u64, value: Value<'_>) -> Field<'_> {
    Field { number, value }
}

fn text(text: &str) -> Value<'_> {
    Value::Bytes(text.as_bytes())
}

fn int(value: i64) -> Value<'static> {
    Value::Varint(zigzag(value))
}

fn vector(items: Vec<Value<'_>>, element: Element) -> Value<'_> {
    Value::Vector {
        items,
        element,
        header_extra: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libretrv_content::tables::TitleBook;

    #[test]
    fn server_titles_follow_the_games() {
        let game = body(None);
        let all = with_server_titles(&game);
        let (before, after) = (TitleBook::read(&game), TitleBook::read(&all));
        assert_eq!(after.len(), before.len() + 6);
        assert!(before.iter().zip(after.iter()).all(|(old, new)| old == new));
        for title in after.iter().skip(before.len()) {
            assert!(server_title(&title.id) && title.requirement.is_none() && !title.earned);
            assert_eq!(title.plain_name(), Some(title.name.as_str()));
        }
        let of = after.get("newdawn_of_new_dawn").unwrap();
        assert_eq!(
            (of.name.as_str(), of.location),
            (", of New Dawn", TitleLocation::Suffix)
        );
        let developer = after.get("newdawn_developer").unwrap();
        assert_eq!(developer.location, TitleLocation::Prefix);
        assert!(!server_title("devgrant_moderator"));
        assert_eq!(with_server_titles(&[]), Vec::<u8>::new());
    }

    /// Every title has its name's text in the install (`TRV_INSTALL`) or is its own text, and one
    /// of the install's items or recipes gives it where its rule does not and it is no admin's to
    /// give.
    #[test]
    fn titles_are_named_and_given() {
        let Some(root) = std::env::var_os("TRV_INSTALL").map(std::path::PathBuf::from) else {
            return;
        };
        let install = Install::open(&root).expect("the install opens");
        let texts = install.read(TEXTS).expect("the titles' texts");
        let texts = parse_language_file(&texts);
        let keys: HashSet<&str> = texts.entries.iter().map(|(key, _)| key.as_ref()).collect();
        let content = crate::world::tables::from_install(&root).expect("the content loads");
        let items = content
            .items
            .items
            .iter()
            .filter_map(|item| item.title_item.as_ref());
        let recipes = content.recipes.iter().flat_map(|recipe| &recipe.results);
        let given: HashSet<&String> = (items.flat_map(|item| &item.titles))
            .chain(recipes.map(|result| &result.title))
            .collect();
        let book = TitleBook::read(&body(Some(&install)));
        let developers: HashSet<&str> = (data().titles.iter())
            .filter(|row| row.tags.iter().any(|tag| tag == "developer-granted"))
            .flat_map(|row| row.prefix.iter().chain(&row.suffix).chain(&row.both))
            .map(|title| match title {
                TitleRow::Id(id) => id.as_str(),
                TitleRow::More(more) => more.id.as_str(),
            })
            .collect();
        let mut problems = Vec::new();
        for title in book.iter() {
            if title.name.starts_with('$') && !keys.contains(title.name.as_str()) {
                problems.push(format!("{}: no text {}", title.id, title.name));
            }
            if !title.earned && !given.contains(&title.id) && !developers.contains(&*title.id) {
                problems.push(format!("{}: nothing gives it", title.id));
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }
}
