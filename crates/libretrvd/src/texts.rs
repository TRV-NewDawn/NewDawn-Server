//! What players and visitors read on the website and in mails, in every language: one file each in `texts`, with the
//! same keys (`docs/languages.md`).
//!
//! `t!("common.sign_in")` is a text as HTML. `t!("consent.signed_in_as", name = name)` is one with its `{name}` filled in, where a string
//! is escaped, a number is written the language's way and [`Html`] stays as it is. `many!(count, "goals.took_part")` is the
//! form for that many of the ones that `|` parts. `say!` and `say_many!` are the same as [`Plain`] text, for a mail or for
//! what is escaped later: it does not go into a `format!` by itself.
//!
//! The language is the one that [`scope`] or [`speak`] set, English outside of them.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::ops::Deref;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use time::{Date, Duration, OffsetDateTime, UtcOffset};

macro_rules! t {
    ($key:literal) => { $crate::texts::plain($key) };
    ($key:literal, $($name:ident $(= $value:expr)?),+ $(,)?) => {
        $crate::texts::filled($crate::texts::plain($key), &[$((stringify!($name), &$crate::texts::t!(@ $name $(= $value)?))),+])
    };
    (@ $name:ident) => { $name };
    (@ $name:ident = $value:expr) => { $value };
}

macro_rules! many {
    ($many:expr, $key:literal $(, $name:ident $(= $value:expr)?)* $(,)?) => {{
        let many = $crate::texts::count($many);
        $crate::texts::filled($crate::texts::form($key, many), &[("count", &many) $(, (stringify!($name), &$crate::texts::t!(@ $name $(= $value)?)))*])
    }};
}

macro_rules! say {
    ($key:literal, $($name:ident $(= $value:expr)?),+ $(,)?) => {
        $crate::texts::said($crate::texts::plain($key), &[$((stringify!($name), &$crate::texts::t!(@ $name $(= $value)?))),+])
    };
}

macro_rules! say_many {
    ($many:expr, $key:literal $(, $name:ident $(= $value:expr)?)* $(,)?) => {{
        let many = $crate::texts::count($many);
        $crate::texts::said($crate::texts::form($key, many), &[("count", &many) $(, (stringify!($name), &$crate::texts::t!(@ $name $(= $value)?)))*])
    }};
}

pub(crate) use {many, say, say_many, t};

/// A language of the website.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Language {
    /// The one the others are made from.
    #[default]
    #[serde(rename = "en")]
    English,
    /// de
    #[serde(rename = "de")]
    German,
    /// es
    #[serde(rename = "es")]
    Spanish,
    /// fr
    #[serde(rename = "fr")]
    French,
    /// ja
    #[serde(rename = "ja")]
    Japanese,
    /// ko
    #[serde(rename = "ko")]
    Korean,
    /// pt-PT
    #[serde(rename = "pt-PT")]
    Portuguese,
    /// ru
    #[serde(rename = "ru")]
    Russian,
    /// th
    #[serde(rename = "th")]
    Thai,
    /// zh-CN
    #[serde(rename = "zh-CN")]
    Chinese,
}

use Language::{
    Chinese, English, French, German, Japanese, Korean, Portuguese, Russian, Spanish, Thai,
};

impl Language {
    /// Every language, in the order the picker has.
    pub const ALL: [Self; 10] = [
        German, English, Spanish, French, Portuguese, Russian, Thai, Chinese, Japanese, Korean,
    ];

    /// Its tag, as HTML and browsers have it.
    pub fn tag(self) -> &'static str {
        match self {
            English => "en",
            German => "de",
            Spanish => "es",
            French => "fr",
            Japanese => "ja",
            Korean => "ko",
            Portuguese => "pt-PT",
            Russian => "ru",
            Thai => "th",
            Chinese => "zh-CN",
        }
    }

    /// What its speakers call it.
    pub fn name(self) -> &'static str {
        match self {
            English => "English",
            German => "Deutsch",
            Spanish => "Español",
            French => "Français",
            Japanese => "日本語",
            Korean => "한국어",
            Portuguese => "Português",
            Russian => "Русский",
            Thai => "ไทย",
            Chinese => "简体中文",
        }
    }

    /// The one of exactly this tag.
    pub(crate) fn of(tag: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|one| one.tag() == tag)
    }

    /// The one that reads a browser's tag, such as `pt-BR`.
    fn near(tag: &str) -> Option<Self> {
        let first = |tag: &str| tag.split('-').next().unwrap_or_default().to_lowercase();
        let wanted = first(tag.trim());
        Self::ALL.into_iter().find(|one| first(one.tag()) == wanted)
    }

    /// The one of `allowed` that an `Accept-Language` header likes most.
    pub(crate) fn accepted(header: &str, allowed: &[Self]) -> Option<Self> {
        let mut best: Option<(f32, Self)> = None;
        for part in header.split(',').take(20) {
            let mut words = part.split(';');
            let language = Self::near(words.next().unwrap_or_default());
            let weight = words.find_map(|word| word.trim().strip_prefix("q=")?.parse().ok());
            let weight: f32 = weight.unwrap_or(1.0);
            let Some(language) = language.filter(|one| allowed.contains(one)) else {
                continue;
            };
            if weight > 0.0 && best.is_none_or(|(most, _)| weight > most) {
                best = Some((weight, language));
            }
        }
        best.map(|(_, language)| language)
    }

    fn file(self) -> &'static str {
        match self {
            English => include_str!("texts/en.txt"),
            German => include_str!("texts/de.txt"),
            Spanish => include_str!("texts/es.txt"),
            French => include_str!("texts/fr.txt"),
            Japanese => include_str!("texts/ja.txt"),
            Korean => include_str!("texts/ko.txt"),
            Portuguese => include_str!("texts/pt-PT.txt"),
            Russian => include_str!("texts/ru.txt"),
            Thai => include_str!("texts/th.txt"),
            Chinese => include_str!("texts/zh-CN.txt"),
        }
    }

    fn texts(self) -> &'static Texts {
        static TEXTS: [OnceLock<Texts>; Language::ALL.len()] =
            [const { OnceLock::new() }; Language::ALL.len()];
        TEXTS[self as usize].get_or_init(|| read(self.file()))
    }

    /// Which form of a text is for `many`.
    fn form(self, many: i64) -> usize {
        match self {
            French => usize::from(many > 1),
            Japanese | Korean | Thai | Chinese => 0,
            Russian => match (many % 10, many % 100) {
                (1, last) if last != 11 => 0,
                (2..=4, last) if !(12..=14).contains(&last) => 1,
                _ => 2,
            },
            _ => usize::from(many != 1),
        }
    }

    /// What parts the thousands of a number.
    fn thousands(self) -> char {
        match self {
            English | Japanese | Korean | Thai | Chinese => ',',
            German | Spanish => '.',
            French => '\u{202f}',
            Portuguese | Russian => '\u{a0}',
        }
    }
}

type Texts = HashMap<String, &'static str>;

fn read(file: &'static str) -> Texts {
    let mut section = "";
    let mut texts = Texts::new();
    for line in file.lines() {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name;
        } else if let Some((key, text)) = line.split_once(" = ") {
            texts.insert(format!("{section}.{key}"), text);
        }
    }
    texts
}

tokio::task_local! {
    static NOW: Language;
}

/// The language that texts are in now.
pub(crate) fn language() -> Language {
    set().unwrap_or_default()
}

/// The language that was set, if any was.
pub(crate) fn set() -> Option<Language> {
    NOW.try_with(|now| *now).ok()
}

/// Runs `job` in `language`; what it spawns speaks English.
pub(crate) async fn scope<F: Future>(language: Language, job: F) -> F::Output {
    NOW.scope(language, job).await
}

/// What `job` says in `language`.
pub(crate) fn speak<R>(language: Language, job: impl FnOnce() -> R) -> R {
    NOW.sync_scope(language, job)
}

/// The text of `key`; the English one where the language lacks it.
pub(crate) fn plain(key: &'static str) -> &'static str {
    named(key).unwrap_or(key)
}

/// The text of a `key` made while running, if there is one.
pub(crate) fn named(key: &str) -> Option<&'static str> {
    let here = language().texts().get(key);
    here.or_else(|| English.texts().get(key)).copied()
}

pub(crate) fn form(key: &'static str, many: i64) -> &'static str {
    let mut forms = plain(key).split('|');
    let last = forms.clone().next_back().unwrap_or_default();
    forms.nth(language().form(many)).unwrap_or(last)
}

pub(crate) fn count(many: impl TryInto<i64>) -> i64 {
    many.try_into().unwrap_or(i64::MAX)
}

/// HTML: what of it came from players is escaped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Html(String);

impl Html {
    /// Markup made here, in which every value is escaped.
    pub(crate) fn made(markup: impl Into<String>) -> Self {
        Self(markup.into())
    }
}

impl fmt::Display for Html {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Deref for Html {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl From<Html> for String {
    fn from(html: Html) -> Self {
        html.0
    }
}

/// A text of ours that is HTML as it stands.
impl From<&'static str> for Html {
    fn from(text: &'static str) -> Self {
        Self(text.to_owned())
    }
}

/// Text that is not HTML; it may hold what a player typed. It has no `Display`, so that it is escaped first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Plain(String);

impl Deref for Plain {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

/// A text of ours, which holds nothing of a player's.
impl From<&'static str> for Plain {
    fn from(text: &'static str) -> Self {
        Self(text.to_owned())
    }
}

impl From<Plain> for String {
    fn from(text: Plain) -> Self {
        text.0
    }
}

impl From<Plain> for Cow<'static, str> {
    fn from(text: Plain) -> Self {
        Self::Owned(text.0)
    }
}

/// A value that a text takes.
pub(crate) trait Fill {
    /// Adds it to a text, which is HTML when `markup` is set.
    fn fill(&self, out: &mut String, markup: bool);
}

impl Fill for str {
    fn fill(&self, out: &mut String, markup: bool) {
        match markup {
            true => out.push_str(&escape(self)),
            false => out.push_str(self),
        }
    }
}

impl Fill for String {
    fn fill(&self, out: &mut String, markup: bool) {
        self.as_str().fill(out, markup);
    }
}

impl Fill for Plain {
    fn fill(&self, out: &mut String, markup: bool) {
        self.0.fill(out, markup);
    }
}

impl Fill for Html {
    fn fill(&self, out: &mut String, _: bool) {
        out.push_str(&self.0);
    }
}

impl Fill for i64 {
    fn fill(&self, out: &mut String, _: bool) {
        out.push_str(&number(*self));
    }
}

impl<T: Fill + ?Sized> Fill for &T {
    fn fill(&self, out: &mut String, markup: bool) {
        (**self).fill(out, markup);
    }
}

fn fill(text: &str, with: &[(&str, &dyn Fill)], markup: bool) -> String {
    let mut out = String::with_capacity(text.len() + 32);
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('{') {
        let (name, after) = after.split_once('}').unwrap_or((after, ""));
        out.push_str(before);
        if let Some((_, value)) = with.iter().find(|(known, _)| *known == name) {
            value.fill(&mut out, markup);
        }
        rest = after;
    }
    out + rest
}

/// `text` with every `{name}` filled in. What is filled in is not looked through again.
pub(crate) fn filled(text: &str, with: &[(&str, &dyn Fill)]) -> Html {
    Html(fill(text, with, true))
}

pub(crate) fn said(text: &str, with: &[(&str, &dyn Fill)]) -> Plain {
    Plain(fill(text, with, false))
}

/// `text` with the five HTML specials escaped.
pub(crate) fn escape(text: &str) -> Html {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    Html(out)
}

/// `n` with its thousands apart.
pub(crate) fn number(n: i64) -> String {
    let language = language();
    let digits = n.unsigned_abs().to_string();
    let mut out = String::from(if n < 0 { "-" } else { "" });
    // Spanish and Portuguese leave four digits together.
    let whole = matches!(language, Spanish | Portuguese) && digits.len() == 4;
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && !whole && (digits.len() - at).is_multiple_of(3) {
            out.push(language.thousands());
        }
        out.push(digit);
    }
    out
}

/// `whole` with hundredths.
pub(crate) fn decimal(whole: i64, hundredths: i64) -> String {
    let point = match language() {
        English | Japanese | Korean | Thai | Chinese => '.',
        _ => ',',
    };
    format!("{}{point}{hundredths:02}", number(whole))
}

fn month(names: &'static str, at: Date) -> &'static str {
    let name = names.split(", ").nth(usize::from(u8::from(at.month())) - 1);
    name.unwrap_or_default()
}

/// The day of `at`.
pub(crate) fn date(at: Date) -> String {
    let month = month(t!("dates.months"), at);
    let (day, year) = (day(at), at.year().to_string());
    say!("dates.day", day, month, year).into()
}

/// The number of the day, which some languages write another way for the first.
fn day(at: Date) -> String {
    match at.day() {
        1 => t!("dates.first").to_owned(),
        day => day.to_string(),
    }
}

/// The day of `at` with a short month.
pub(crate) fn short_date(at: Date) -> String {
    let month = month(t!("dates.short_months"), at);
    let (day, year) = (day(at), at.year().to_string());
    say!("dates.day", day, month, year).into()
}

/// `at` to the minute, in UTC.
pub(crate) fn moment(at: OffsetDateTime) -> String {
    let at = at.to_offset(UtcOffset::UTC);
    let time = format!("{:02}:{:02}", at.hour(), at.minute());
    say!("dates.moment", day = date(at.date()), time).into()
}

/// `long` in its largest unit, to the nearest, as it stands after `in`, `for` and before `ago`.
pub(crate) fn span(long: Duration) -> String {
    const HOUR: i64 = 60;
    const DAY: i64 = 24 * HOUR;
    let minutes = long.whole_minutes();
    let nearest = |size: i64| (minutes + size / 2) / size;
    let said = match minutes {
        ..1 => return t!("dates.less_than_a_minute").to_owned(),
        1..HOUR => say_many!(minutes, "dates.minutes"),
        HOUR..DAY => say_many!(nearest(HOUR), "dates.hours"),
        DAY..43_200 => say_many!(nearest(DAY), "dates.days"),
        43_200..525_600 => say_many!(nearest(30 * DAY), "dates.months_long"),
        _ => say_many!(nearest(365 * DAY), "dates.years"),
    };
    said.into()
}

/// What a script says, as the attribute of its tag that `words` of the scripts read.
pub(crate) fn for_script(words: &[(&str, &str)]) -> Html {
    let words: serde_json::Map<_, _> = words
        .iter()
        .map(|(name, text)| ((*name).to_owned(), (*text).into()))
        .collect();
    let words = serde_json::Value::Object(words).to_string();
    Html(format!(" data-words=\"{}\"", escape(&words)))
}

#[cfg(test)]
mod tests;
