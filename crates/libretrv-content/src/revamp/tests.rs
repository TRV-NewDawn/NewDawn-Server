use std::sync::Arc;

use super::*;
use crate::InstallOptions;
use crate::archive::tests::write_install;
use crate::binfab::testing::{field, float, int, list, obj, object, string};
use crate::binfab::{Entity, assemble_entity, encode_sections};
use crate::tables::LanguageTable;

/// A revamp of the class `zq`, whose prefab `cut` copies `abilities/zq/slash` with `set`.
fn revamp(set: &str) -> String {
    format!(
        "class: zq\nversion: 3\nkit: {{abilities/zq/slash: abilities/zq/revamp/cut}}\n\
         numbers: {{cut: {{share: 0.075, lasts: 1.5, of: [8, 15]}}}}\n\
         texts:\n  cut_name: {{en: Cut}}\n  \
         cut_text: {{en: \"{{cut.share%}} for {{cut.lasts}} s, {{cut.of.1}}\", de: \"{{cut.lasts}} s\"}}\n\
         prefabs:\n  cut:\n    copy: abilities/zq/slash\n    set: {{{set}}}\n"
    )
}

/// `abilities/zq/slash`: 0x62 with a name, and 0x78 with a number of each wire type, a list, and an
/// object that holds a list of objects.
fn slash() -> Vec<u8> {
    let number = |number, value| field(number, value);
    let inner = list(
        vec![obj(vec![float(0, 1.0)]), obj(vec![float(0, 2.0)])],
        Element::Composite(2),
    );
    let section = object(vec![
        int(0, 7),
        number(1, Value::Uint(7)),
        float(2, 7.0),
        number(3, Value::Fixed64(7.0f64.to_bits())),
        field(4, list(vec![Value::Bytes(b"a")], Element::Scalar(8))),
        field(5, obj(vec![string(0, "old"), field(1, inner)])),
        number(6, Value::Fixed64(10)),
    ]);
    let entity = Entity {
        kind: 0x36,
        id: 0,
        components: vec![
            (0x62, encode_sections(&[object(vec![string(1, "$old")])])),
            (0x78, encode_sections(&[object(vec![]), section])),
        ],
    };
    assemble_entity(&entity)
}

/// An install of [`slash`] and two languages, with the revamp of `set`.
fn install(set: &str) -> (tempfile::TempDir, Result<Install, Error>) {
    let dir = tempfile::tempdir().unwrap();
    let words = language_file(&[("$old".to_owned(), "Slash".to_owned())]);
    let files = [
        ("prefabs/abilities/zq/slash.binfab", slash()),
        ("languages/en/words.binfab", words.clone()),
        ("languages/de/words.binfab", words),
    ];
    write_install(dir.path(), &files);
    let plain = Install::open_with(dir.path(), InstallOptions::default()).unwrap();
    let revamp = Revamp::parse(&revamp(set)).unwrap();
    (dir, plain.with_revamps(&[Arc::new(revamp)]))
}

const CUT: &str = "prefabs/abilities/zq/revamp/cut.binfab";

#[test]
fn made_prefab_is_the_copied_one_but_for_what_is_set() {
    let set = "0x62.0.1: $revamp_zq_cut_name, 0x78.1.0: -3, 0x78.1.1: 4, 0x78.1.2: 0.5, \
               0x78.1.3: 15.0, 0x78.1.4: [b, abilities/zq/revamp/cut], 0x78.1.5.0: new, \
               0x78.1.5.1.1.0: 9.5, 0x78.1.6: 12";
    let (_dir, install) = install(set);
    let install = install.unwrap();
    let made = install.read(CUT).unwrap();
    let entity = binfab::parse_entity(&made).unwrap();
    let name = binfab::parse_sections(entity.component(0x62).unwrap());
    assert_eq!(name.root().unwrap().str(1), Some("$revamp_zq_cut_name"));
    let body = binfab::parse_sections(entity.component(0x78).unwrap());
    let section = &body.sections[1];
    let get = |number| section.get(number).unwrap();
    assert_eq!(get(0).as_zigzag(), Some(-3));
    assert_eq!(*get(1), Value::Uint(4));
    assert_eq!(get(2).as_f32(), Some(0.5));
    assert_eq!(get(3).as_f64(), Some(15.0));
    let list: Vec<_> = get(4)
        .as_items()
        .unwrap()
        .iter()
        .map(Value::as_str)
        .collect();
    assert_eq!(list, [Some("b"), Some("abilities/zq/revamp/cut")]);
    let inner = get(5).as_object().unwrap();
    assert_eq!(inner.str(0), Some("new"));
    let floats: Vec<_> = (inner.items(1).unwrap().iter())
        .map(|item| item.as_object()?.get(0)?.as_f32())
        .collect();
    assert_eq!(floats, [Some(1.0), Some(9.5)], "the place named, alone");
    assert_eq!(
        *get(6),
        Value::Fixed64(12),
        "no decimal point, a whole number"
    );
    // The copied prefab stays the install's, and with nothing set the copy is it byte for byte.
    assert_eq!(
        install.read("prefabs/abilities/zq/slash.binfab").unwrap(),
        slash()
    );
    let (_dir, same) = self::install("");
    assert_eq!(same.unwrap().read(CUT).unwrap(), slash());
}

#[test]
fn offered_files_are_found_as_the_installs_own() {
    let (dir, revamped) = install("");
    let revamped = revamped.unwrap();
    let plain = Install::open(dir.path()).unwrap();
    assert_eq!((plain.len(), revamped.len()), (3, 6));
    assert!(plain.entry(CUT).is_none() && plain.revamps().is_empty());
    let paths: Vec<&str> = revamped.iter().map(crate::Entry::path).collect();
    assert!(paths.is_sorted(), "{paths:?}");
    let found = revamped.entries("prefabs/abilities/**.binfab").unwrap();
    assert_eq!(found.count(), 2);
    assert_eq!(revamped.entries_named("cut.binfab").count(), 1);
    for (entry, bytes) in revamped.scan(&revamped) {
        assert_eq!(bytes.unwrap(), revamped.read(entry.path()).unwrap());
        assert_eq!(
            revamped.is_offered(entry),
            plain.entry(entry.path()).is_none()
        );
    }
    // A pack holds the install's files alone.
    for name in [
        crate::fingerprint::MANIFEST_FILE_NAME,
        crate::fingerprint::EXE_FILE_NAME,
    ] {
        std::fs::write(dir.path().join(name), "version STABLE-1-2-A-3\n").unwrap();
    }
    let out = dir.path().join("pack");
    crate::pack::write(&revamped, |_| Some(crate::pack::Keep::Data), &out).unwrap();
    assert_eq!(Install::open(&out).unwrap().len(), plain.len());
}

#[test]
fn texts_carry_the_numbers_in_each_language() {
    let (_dir, install) = install("");
    let install = install.unwrap();
    let text = |locale: &str, key: &str| {
        let table = LanguageTable::load(&install, locale).unwrap();
        table.get(key).map(str::to_owned)
    };
    assert_eq!(text("en", "$old").as_deref(), Some("Slash"));
    let english = Some("7.5 for 1.5 s, 15");
    assert_eq!(text("en", "$revamp_zq_cut_text").as_deref(), english);
    assert_eq!(text("de", "$revamp_zq_cut_text").as_deref(), Some("1,5 s"));
    assert_eq!(
        text("de", "$revamp_zq_cut_name").as_deref(),
        Some("Cut"),
        "English for want"
    );
}

#[test]
fn a_file_that_does_not_fit_is_refused() {
    let refused = |text: String| match Revamp::parse(&text) {
        Err(Error::Revamp(why)) => why,
        other => panic!("{other:?}"),
    };
    let set = |set: &str| refused(revamp(set));
    assert!(set("0x78.1.4: [abilities/zq/revamp/lost]").contains("no prefab"));
    assert!(set("0x62.0.1: $revamp_zq_lost").contains("no text"));
    assert!(set("78.1.4: 1").contains("no field path"));
    assert!(refused(revamp("").replace("cut.of.1", "cut.of.2")).contains("no number"));
    assert!(refused(revamp("").replace("{en: Cut}", "{de: Cut}")).contains("no en"));
    // A field the copied prefab lacks, or one of another type.
    for set in [
        "0x79.0.0: 1",
        "0x78.1.9: 1",
        "0x78.1.0: word",
        "0x78.1.4: 1",
        "0x78.1.5.1.2.0: 1.0",
    ] {
        let (_dir, install) = install(set);
        assert!(matches!(install, Err(Error::Revamp(_))), "{set}");
    }
}

#[test]
fn stand_ins_are_the_copied_prefabs() {
    let revamp = Revamp::parse(&revamp("")).unwrap();
    assert_eq!(revamp.name(), "revamp:zq:3");
    assert_eq!(
        revamp.stand_in("abilities/zq/revamp/cut"),
        Some("abilities/zq/slash")
    );
    for own in [
        "abilities/zq/slash",
        "abilities/zq/revamp/other",
        "abilities/zqq/revamp/cut",
    ] {
        assert_eq!(revamp.stand_in(own), None, "{own}");
    }
}

#[test]
fn built_in_revamps_read() {
    let ninja = Revamp::of_class("neonninja").unwrap();
    let numbers: NeonNinja = ninja.numbers().unwrap();
    let technique = &numbers.final_technique;
    let slashes = [0.0, 0.05, 0.75, 1.48, 1.5, 9.0].map(|held| technique.slashes_of(held));
    assert_eq!(slashes, [8, 8, 12, 15, 15, 15]);
    assert_eq!(technique.stars.len(), 3);
    for revamp in Revamp::all() {
        assert_eq!(
            Revamp::all()
                .iter()
                .filter(|r| r.class() == revamp.class())
                .count(),
            1
        );
        for key in revamp.texts.keys() {
            for locale in ["de", "en", "es", "fr", "hu", "pt-br", "ru", "zh"] {
                assert!(revamp.texts[key].contains_key(locale), "{key} {locale}");
            }
        }
    }
}
