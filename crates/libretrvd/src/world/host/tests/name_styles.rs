//! The looks of names (`super::super::name_styles`).

use super::super::name_styles::{NameStyle, NamedStyles};
use super::*;

fn gold(name: &str) -> NameStyle {
    NameStyle {
        name: name.to_owned(),
        markup: format!("<b>{name}</b>"),
        css: ".name { color: #ffd700 }".to_owned(),
    }
}

/// The entity and the texts of each look that `reader` got.
fn looks(reader: &mut OutboxReader) -> Vec<(i128, String, String)> {
    let text = |message: &RawMessage, num| {
        let bytes = message.field(num).unwrap().value.as_bytes().unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    };
    drain(reader)
        .iter()
        .filter(|message| message.type_id == protocol::NAME_STYLE)
        .map(|m| {
            (
                m.field(0).unwrap().value.as_int().unwrap(),
                text(m, 1),
                text(m, 2),
            )
        })
        .collect()
}

fn look(entity: i128, style: &NameStyle) -> (i128, String, String) {
    (entity, style.markup.clone(), style.css.clone())
}

fn switch(f: &mut Fixture, on: bool) {
    let content = f.host.registry.content();
    content
        .name_styles_on
        .store(on, std::sync::atomic::Ordering::Relaxed);
    f.host.name_styles_switched();
}

#[test]
fn looks_go_to_who_asked() {
    let mut f = Fixture::new();
    let (alice, bob, carol) = (f.account("Alice"), f.account("Bob"), f.account("Carol"));
    switch(&mut f, true);
    let (mut to_alice, _) = f.join(1, alice, 41);
    let (mut to_bob, _) = f.join(2, bob, 42);
    f.host.name_styles_asked(SessionId(1));

    let style = gold("Alice");
    let online = (f.host)
        .change_name_style(&mut f.store, Actor::server(), alice, style.clone())
        .unwrap();
    assert!(online);
    assert_eq!(looks(&mut to_alice), [look(41, &style)]);
    assert_eq!(looks(&mut to_bob), [], "never asked");
    f.host.name_styles_asked(SessionId(2));
    assert_eq!(looks(&mut to_bob), [look(41, &style)]);
    f.host.name_styles_asked(SessionId(2));
    assert_eq!(looks(&mut to_bob), [], "once is enough");

    // Given while away, shown when she comes.
    let hers = gold("Carol");
    let online = (f.host)
        .change_name_style(&mut f.store, Actor::server(), carol, hers.clone())
        .unwrap();
    assert!(!online);
    f.join(3, carol, 43);
    assert_eq!(looks(&mut to_alice), [look(43, &hers)]);
    assert_eq!(looks(&mut to_bob), [look(43, &hers)]);

    switch(&mut f, false);
    let plain = NameStyle::default();
    assert_eq!(looks(&mut to_alice), [look(41, &plain), look(43, &plain)]);
    looks(&mut to_bob);
    switch(&mut f, true);
    assert_eq!(looks(&mut to_alice), [look(41, &style), look(43, &hers)]);
    looks(&mut to_bob);

    (f.host)
        .change_name_style(&mut f.store, Actor::server(), alice, plain.clone())
        .unwrap();
    assert_eq!(looks(&mut to_bob), [look(41, &plain)]);
    let audit = f
        .store
        .audit()
        .tail(5, Some("account.name_style_set"))
        .unwrap();
    assert_eq!(audit.len(), 3);
}

/// Markup spells the name it was written for, so it ends with that name; CSS alone fits any.
#[test]
fn a_new_name_is_plain_until_styled_again() {
    let mut f = Fixture::new();
    let alice = f.account("Alice");
    let mut style = gold("Alicia");
    let kept = |f: &mut Fixture| f.host.stored_name_style(&mut f.store, alice);
    (f.host)
        .change_name_style(&mut f.store, Actor::server(), alice, style.clone())
        .unwrap();
    assert_eq!(kept(&mut f), NameStyle::default());
    style.markup.clear();
    (f.host)
        .change_name_style(&mut f.store, Actor::server(), alice, style.clone())
        .unwrap();
    assert_eq!(kept(&mut f), style);
}

/// The name and the CSS of each look by name that `reader` got.
fn named(reader: &mut OutboxReader) -> Vec<(String, String)> {
    let text = |message: &RawMessage, num| {
        let bytes = message.field(num).unwrap().value.as_bytes().unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    };
    drain(reader)
        .iter()
        .filter(|message| message.type_id == protocol::NAMED_STYLE)
        .map(|message| (text(message, 0), text(message, 2)))
        .collect()
}

/// A client that shows looks in lists gets those of players who are away, each change of them, and
/// the old name plain after a rename.
#[test]
fn looks_by_name_reach_lists() {
    let mut f = Fixture::new();
    let (alice, bob, carol) = (f.account("Alice"), f.account("Bob"), f.account("Carol"));
    let (mut to_alice, _) = f.join(1, alice, 41);
    let (mut to_bob, _) = f.join(2, bob, 42);
    let styles = NamedStyles::default();
    let mut css = gold("Carol");
    css.markup.clear();
    let give = |f: &mut Fixture, style: &NameStyle| {
        (f.host)
            .change_name_style(&mut f.store, Actor::server(), carol, style.clone())
            .unwrap();
    };
    give(&mut f, &css);
    styles.change(NamedStyles::read(&mut f.store).unwrap());
    f.host.named_styles_asked(SessionId(1), &styles);
    let hers = |name: &str| (name.to_owned(), css.css.clone());
    assert_eq!(named(&mut to_alice), [hers("Carol")]);

    let tell = |f: &mut Fixture| {
        let changed = styles.change(NamedStyles::read(&mut f.store).unwrap());
        f.host.named_styles_changed(&changed);
        changed.len()
    };
    assert_eq!(tell(&mut f), 0);
    let admin = Actor::Admin { uid: 1, pid: 1 };
    let renamed = f.store.accounts().rename(admin, carol, "Dora");
    renamed.unwrap().unwrap();
    assert_eq!(tell(&mut f), 2);
    let plain = |name: &str| (name.to_owned(), String::new());
    assert_eq!(named(&mut to_alice), [plain("Carol"), hers("Dora")]);
    give(&mut f, &NameStyle::default());
    assert_eq!(tell(&mut f), 1);
    assert_eq!(named(&mut to_alice), [plain("Dora")]);
    assert_eq!(named(&mut to_bob), [], "never asked");
}
