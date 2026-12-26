use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use time::macros::{date, datetime};

use super::*;

/// The keys that are put together while trvd runs, by their sections, and those that a script takes.
const MADE: [&str; 3] = ["goal_units.", "seasons.", "open."];

/// The tags that a text may have: a link, and words that stand out.
fn tags(text: &str) -> Vec<&str> {
    let parts = text.split('<').skip(1);
    let mut tags: Vec<&str> = parts
        .map(|part| part.split_once('>').expect("a tag ends").0)
        .collect();
    tags.sort_unstable();
    tags
}

fn places(text: &str) -> BTreeSet<&str> {
    let parts = text.split('{').skip(1);
    parts
        .map(|part| part.split_once('}').expect("a place ends").0)
        .collect()
}

/// The texts of a file in order, each key once.
fn all(language: Language) -> BTreeMap<String, &'static str> {
    let mut texts = BTreeMap::new();
    let mut section = "";
    for line in language.file().lines() {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name;
            continue;
        }
        if line.is_empty() {
            continue;
        }
        let (key, text) = line
            .split_once(" = ")
            .unwrap_or_else(|| panic!("{language:?}: {line:?} is no key and text"));
        let before = texts.insert(format!("{section}.{key}"), text);
        assert!(
            before.is_none(),
            "{language:?}: {section}.{key} is there twice"
        );
    }
    texts
}

#[test]
fn every_language_has_the_texts_of_english() {
    let english = all(English);
    for language in Language::ALL {
        let texts = all(language);
        for key in english.keys() {
            assert!(texts.contains_key(key), "{language:?} lacks {key}");
        }
        for key in texts.keys() {
            assert!(
                english.contains_key(key),
                "{language:?} has {key}, English does not"
            );
        }
    }
}

#[test]
fn places_tags_and_forms_fit_the_english_ones() {
    let english = all(English);
    for language in Language::ALL {
        for (key, text) in all(language) {
            let source = english[&key];
            let at = format!("{language:?} {key}: {text}");
            assert_eq!(places(text), places(source), "{at}");
            assert!(!text.trim().is_empty() && text.trim() == text, "{at}");
            assert!(!text.contains(['\u{2013}', '\u{2014}', '\t', '\r']), "{at}");
            let forms: Vec<&str> = text.split('|').collect();
            if !source.contains('|') {
                assert_eq!(forms.len(), 1, "{at}");
                assert_eq!(tags(text), tags(source), "{at}");
                continue;
            }
            let wanted = match language {
                Japanese | Korean | Thai | Chinese => 1,
                Russian => 3,
                _ => 2,
            };
            assert_eq!(forms.len(), wanted, "{at}");
            for (n, form) in forms.iter().enumerate() {
                // The first form of Russian is for 21 too, and the only one of some for every number.
                let counts = n > 0 || language == Russian || wanted == 1;
                assert!(!counts || form.contains("{count}"), "{at}");
                assert_eq!(tags(form), tags(source.split('|').next().unwrap()), "{at}");
            }
        }
    }
}

#[test]
fn texts_are_html_as_they_stand() {
    for language in Language::ALL {
        for (key, text) in all(language) {
            let words: String = text
                .split('<')
                .enumerate()
                .map(|(n, part)| match n {
                    0 => part,
                    _ => part.split_once('>').unwrap().1,
                })
                .collect();
            assert!(
                !words.contains(['<', '>', '&']),
                "{language:?} {key}: {text}"
            );
            for tag in tags(text) {
                let known = [
                    "b",
                    "/b",
                    "strong",
                    "/strong",
                    "/a",
                    "code",
                    "/code",
                    "br",
                    "!--server--",
                ];
                let link = tag.starts_with("a href=\"/") || tag.starts_with("a href=\"{");
                let link = link || tag.starts_with("a href=\"#") || tag == "strong class=\"key\"";
                assert!(known.contains(&tag) || link, "{language:?} {key}: <{tag}>");
            }
        }
    }
}

#[test]
fn a_year_has_twelve_months() {
    for language in Language::ALL {
        let texts = all(language);
        for key in ["dates.months", "dates.short_months"] {
            assert_eq!(texts[key].split(", ").count(), 12, "{language:?} {key}");
        }
    }
}

/// Every key that the code names is there, and every key that is there is named.
#[test]
fn keys_and_their_uses_fit() {
    fn look(dir: &Path, code: &mut String) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                look(&path, code);
            } else if path.extension().is_some_and(|ext| ext == "rs")
                && !path.ends_with("texts/tests.rs")
            {
                code.push_str(&std::fs::read_to_string(&path).unwrap());
            }
        }
    }
    let mut code = String::new();
    look(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut code,
    );
    let english = all(English);
    let quoted: BTreeSet<&str> = code.split('"').collect();
    for key in english.keys() {
        let made = MADE.iter().any(|section| key.starts_with(section));
        assert!(made || quoted.contains(key.as_str()), "nothing says {key}");
    }
    let mut named = 0;
    for part in ["t!(", "say!(", "many!("] {
        for after in code.split(part).skip(1) {
            let line = after.split(';').next().unwrap_or_default();
            let Some(key) = line.split('"').nth(1) else {
                continue;
            };
            let before = line.split('"').next().unwrap_or_default();
            let first = part != "many!(" && !before.trim().is_empty();
            let fits = key.split_once('.').is_some_and(|(section, key)| {
                let word = |text: &str| {
                    let mut bytes = text.bytes();
                    !text.is_empty()
                        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                };
                word(section) && word(key)
            });
            if first || !fits {
                continue;
            }
            named += 1;
            assert!(english.contains_key(key), "there is no text {key}");
        }
    }
    assert!(named > 800, "{named}");
}

#[test]
fn what_is_counted_has_a_name_in_every_language() {
    let english = all(English);
    for (counts, unit, _) in crate::goals::COUNTS {
        assert_eq!(english[&format!("goal_units.{counts}")], unit);
    }
    for (theme, name) in libretrv_admin::THEMES {
        assert_eq!(english[&format!("seasons.{theme}")], name);
    }
}

#[test]
fn values_are_escaped_and_markup_is_not() {
    let name = "<script>'\"&{at}".to_owned();
    let html = filled(
        "<b>{name}</b> {at}",
        &[("name", &name), ("at", &Html::made("<i>1</i>"))],
    );
    assert_eq!(&*html, "<b>&lt;script&gt;&#39;&quot;&amp;{at}</b> <i>1</i>");
    let plain = said("{name}", &[("name", &name)]);
    assert_eq!(&*plain, name);
    // Text that is not HTML yet is escaped where it goes into HTML.
    let html = filled("{name}", &[("name", &plain)]);
    assert_eq!(&*html, &*escape(&name));
    let words = for_script(&[("a", "\"><script>")]);
    assert_eq!(
        &*words,
        " data-words=\"{&quot;a&quot;:&quot;\\&quot;&gt;&lt;script&gt;&quot;}\""
    );
}

#[test]
fn a_count_takes_its_form() {
    for (language, counts) in [
        (English, &[(0, 1), (1, 0), (2, 1), (21, 1)][..]),
        (French, &[(0, 0), (1, 0), (2, 1)]),
        (Portuguese, &[(0, 1), (1, 0), (2, 1)]),
        (
            Russian,
            &[
                (0, 2),
                (1, 0),
                (2, 1),
                (5, 2),
                (11, 2),
                (12, 2),
                (21, 0),
                (22, 1),
                (111, 2),
            ],
        ),
        (Japanese, &[(0, 0), (1, 0), (2, 0)]),
    ] {
        for (many, form) in counts {
            assert_eq!(language.form(*many), *form, "{language:?} {many}");
        }
    }
}

#[test]
fn numbers_and_times_follow_the_language() {
    let says = |language| {
        speak(language, || {
            (number(1_234_567), number(1234), decimal(99, 5))
        })
    };
    let of = |a: &str, b: &str, c: &str| (a.to_owned(), b.to_owned(), c.to_owned());
    assert_eq!(says(English), of("1,234,567", "1,234", "99.05"));
    assert_eq!(says(German), of("1.234.567", "1.234", "99,05"));
    assert_eq!(says(Spanish), of("1.234.567", "1234", "99,05"));
    let at = datetime!(2026-12-05 09:07 UTC);
    assert_eq!(speak(English, || moment(at)), "5 December 2026, 09:07 UTC");
    assert_eq!(speak(German, || moment(at)), "5. Dezember 2026, 09:07 UTC");
    assert_eq!(
        speak(Portuguese, || date(date!(2026 - 03 - 01))),
        "1 de março de 2026"
    );
    assert_eq!(
        speak(Japanese, || date(date!(2026 - 03 - 01))),
        "2026年3月1日"
    );
    assert_eq!(
        speak(Russian, || date(date!(2026 - 03 - 01))),
        "1 марта 2026 г."
    );
    let in_time = |language, long| {
        speak(language, || {
            t!("dates.in_time", span = span(long)).to_string()
        })
    };
    assert_eq!(in_time(English, Duration::hours(3)), "in 3 hours");
    assert_eq!(in_time(German, Duration::days(3)), "in 3 Tagen");
    assert_eq!(in_time(Russian, Duration::minutes(21)), "через 21 минуту");
}

#[test]
fn a_browser_is_answered_in_what_it_likes_most() {
    let of = |header: &str| Language::accepted(header, &Language::ALL);
    assert_eq!(of("de-AT,de;q=0.9,en;q=0.8"), Some(German));
    assert_eq!(of("nl,fr;q=0.4,ja;q=0.6"), Some(Japanese));
    assert_eq!(of("pt-BR"), Some(Portuguese));
    assert_eq!(of("zh-Hant-TW,en;q=0.1"), Some(Chinese));
    assert_eq!(of("de;q=0, en"), Some(English));
    assert_eq!(of("nl"), None);
    assert_eq!(of("*"), None);
    assert_eq!(of("de;q=x"), Some(German));
    assert_eq!(
        Language::accepted("de,fr;q=0.5", &[French, English]),
        Some(French)
    );
}
