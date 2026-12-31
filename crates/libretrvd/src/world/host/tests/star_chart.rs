//! The star chart.

use super::*;
use crate::world::net_event::ProgressionAsk::{self, Refund, Touch, Unlock, Upgrade};
use libretrv_admin::ProgressionAction;
use libretrv_content::tables::prefab_key;
use libretrv_entity::{ComponentView, Val};
use libretrv_world::inventory::ContainerKind;
use libretrv_world::progression::{STAR_CHART, Status};

const KEY: &str = "item/currency/progression/progression_branch_unlock";
const SPHERE: &str = "item/currency/progression/progression_node_unlock";
const FRAGMENT: &str = "item/dragon/egg/zq_balefire_fragment";
const CLAIM: &str = "progression_balefire_dragon_fragment";
const LIGHT: &str = "abilities/progression/pve/b.0.a.1.a.1_light_node_unlock_statmod";
const STAR: &str = "gl.pve.b.0.a.1.a.1";
const ROOTS: [&str; 3] = ["gl.gathering", "gl.pve", "gl.combat"];
/// The path to the Minor Star of Light, each star after its parent.
const CHAIN: [&str; 7] = [
    "gl.pve",
    "gl.pve.b",
    "gl.pve.b.0",
    "gl.pve.b.0.a",
    "gl.pve.b.0.a.1",
    "gl.pve.b.0.a.1.a",
    STAR,
];
/// The classes' numbers.
const KNIGHT: i64 = 0;
const BARD: i64 = 16;

/// A made-up copy of the Star Chart's Cubesly path under the install's names, the fishing system
/// with the same nodes, and Alice with 34 keys and the path's six spheres.
fn cubesly_path() -> (Fixture, AccountId) {
    use crate::world::content::{Catalog, PlayerBuilder, StoreData};
    use libretrv_content::tables::{
        Claim, Claims, EffectDetail, Grant, ItemCatalog, ItemDef, Material, Modifier, Node, Param,
        Prefabs, ProgressionSystem, ProgressionSystems, Requirement, Root, STAT_EFFECT_COMPONENT,
        StatEffect, Upgrade as Star,
    };
    use libretrv_entity::{Obj, ObjectBuilder};

    let cost = |prefab: &str, count| {
        vec![Material {
            prefab: prefab.to_owned(),
            count,
        }]
    };
    let needs = |node: &str, tree: &str| {
        let text = |text: &str| Param::Text(text.to_owned());
        Some(Requirement {
            kind: "progression".to_owned(),
            fields: vec![(0, text("standard")), (1, text(node)), (2, text(tree))],
            children: Vec::new(),
        })
    };
    let node = |cost, requirement, auto_unlock| Node {
        cost,
        requirement,
        auto_unlock,
        ..Node::default()
    };
    let major = |keys, requirement| Node {
        unlock_claims: vec![CLAIM.to_owned()],
        ..node(cost(KEY, keys), requirement, false)
    };
    let mut nodes: BTreeMap<String, Node> = ROOTS
        .iter()
        .map(|root| (root.to_string(), node(Vec::new(), None, true)))
        .collect();
    nodes.extend([
        ("gl.pve.b".to_owned(), node(Vec::new(), None, true)),
        ("gl.pve.b.0".to_owned(), major(3, needs("", "gl.pve"))),
        (
            "gl.pve.b.0.a".to_owned(),
            node(Vec::new(), needs("gl.pve.b.0", ""), true),
        ),
        (
            "gl.pve.b.0.a.1".to_owned(),
            node(Vec::new(), needs("gl.pve.b.0.a", ""), true),
        ),
        (
            "gl.pve.b.0.a.1.a".to_owned(),
            major(30, needs("gl.pve.b.0", "")),
        ),
        (
            STAR.to_owned(),
            node(Vec::new(), needs("gl.pve.b.0.a.1.a", ""), true),
        ),
    ]);
    let mut upgrades: BTreeMap<String, Star> = ROOTS
        .iter()
        .map(|root| {
            (
                root.to_string(),
                Star {
                    root: root.to_string(),
                    ..Star::default()
                },
            )
        })
        .collect();
    for pair in CHAIN.windows(2) {
        let star = Star {
            cost: cost(SPHERE, 1),
            parent: Some(pair[0].to_owned()),
            root: "gl.pve".to_owned(),
            grant: if pair[1] == STAR {
                Grant::Effects(vec![prefab_key(LIGHT)])
            } else {
                Grant::Nothing
            },
            ..Star::default()
        };
        upgrades.insert(pair[1].to_owned(), star);
        let parent = upgrades.get_mut(pair[0]).unwrap();
        parent.children.push(pair[1].to_owned());
    }
    let chart = ProgressionSystem {
        name: STAR_CHART.to_owned(),
        roots: (ROOTS.iter())
            .map(|root| Root {
                node: root.to_string(),
                at_creation: true,
            })
            .collect(),
        unlock_cap: -1,
        upgrade_cap: -1,
        downgrade: false,
        reset_mode: 0,
        reset_cost: cost(KEY, 1),
        nodes,
        upgrades,
    };
    let light = Modifier {
        stat: 39,
        op: 1,
        amount: 50.0,
        label: "progression_gl_physdmg_unlock".into(),
        flags: 3,
        ..Modifier::read(&Default::default())
    };
    let stats = EffectDetail::Stats(StatEffect {
        modifiers: vec![light],
        holder_is_source: false,
    });
    let effect = effect_prefab(LIGHT, vec![STAT_EFFECT_COMPONENT], -1.0, stats);
    let item = |path: &str, category: &str| ItemDef {
        category: category.into(),
        stackable: true,
        ..ItemDef::new(path)
    };
    let items = [
        item(KEY, "Currency"),
        item(SPHERE, "Currency"),
        item(FRAGMENT, "Items"),
    ];
    let fragment = Obj::new()
        .with(0, Val::Str(FRAGMENT.into()))
        .with(1, Val::Int(1));
    let mut object = ObjectBuilder::new("claimprefab").unwrap();
    object.set_in(0, 11, Val::Bool(true)).unwrap();
    object
        .set_in(1, 0, Val::List(vec![Val::Obj(fragment)]))
        .unwrap();
    let template = Claim {
        kind: "ClaimPrefab".into(),
        items: vec![(FRAGMENT.into(), 1)],
        object: object.encode(),
        auto: true,
        ..Claim::default()
    };
    let mut content = Arc::unwrap_or_clone(tables::placeholder())
        .with_items(ItemCatalog::from_items(Vec::from(items)));
    content.claims = Claims::from_claims([(CLAIM.to_owned(), template)]);
    content.prefabs = Prefabs::from_prefabs(content.prefabs.iter().cloned().chain([effect]));
    content.progression = ProgressionSystems {
        systems: [
            (STAR_CHART.to_owned(), chart.clone()),
            (
                "fishing".to_owned(),
                ProgressionSystem {
                    name: "fishing".to_owned(),
                    ..chart
                },
            ),
        ]
        .into(),
    };
    let mut f = Fixture::start_with_content(None, synthetic(), None, FIRST_ID, Arc::new(content));
    let classes = class_page();
    let players = PlayerBuilder::synthetic();
    let catalog = Catalog::load(
        classes,
        StoreData::builtin(),
        f.host.registry().content(),
        &players,
    );
    f.host.set_catalog(Arc::new(catalog.unwrap()));
    let alice = f.account("Alice");
    let held = [(KEY, 34), (SPHERE, 6)].map(|(prefab, count)| libretrv_store::ItemRow {
        container: ContainerKind::Currency.index(),
        slot: if prefab == KEY { 0 } else { 1 },
        prefab: prefab.into(),
        count,
        data: None,
    });
    f.store.items().write(alice, &held, &[]).unwrap();
    (f, alice)
}

/// The star chart's requests, on [`cubesly_path`]. The
/// first touch makes the status with its three roots. Keys unlock a major star and pay its claim.
/// Spheres light the stars, each after its parent. The Minor Star of Light puts its 50 Light on. A
/// relog keeps it all. One key refunds the chart, its spheres back, its effects ended and its
/// paths kept.
#[test]
fn star_chart_request_flow() {
    let (mut f, alice) = cubesly_path();
    let (mut to_alice, _) = f.join(1, alice, 41);
    drain(&mut to_alice);
    let alice_s = SessionId(1);
    let ask = |f: &mut Fixture, ask: ProgressionAsk| {
        f.host.progression(&mut f.store, alice_s, STAR_CHART, &ask);
    };
    let count = |f: &Fixture, prefab| {
        let inventory = f.host.registry().inventory(alice_s).unwrap();
        inventory.crafting_count(prefab)
    };
    let light_of = |f: &Fixture| f.host.registry().stats(alice_s).unwrap().value(39);
    // 0x7E8 f1's standard status in the frame, its upgrades (f0) and open nodes (f1).
    let shown = |frame: &[RawMessage]| {
        let body = deltas(frame, 41, protocol::PROGRESSION_COMPONENT)
            .pop()
            .unwrap();
        let view = ComponentView::parse_delta(protocol::PROGRESSION_COMPONENT, &body).unwrap();
        let Some(Val::StrMap(systems)) = view.get(0, 1) else {
            panic!("no f1 in {body:?}");
        };
        let [(name, Val::Obj(status))] = &systems[..] else {
            panic!("{systems:?}");
        };
        let list = |num| match status.get(0, num) {
            Some(Val::List(ids)) => ids.iter().map(|id| format!("{id:?}")).collect::<Vec<_>>(),
            other => panic!("f{num} {other:?}"),
        };
        assert_eq!(name, STAR_CHART);
        (list(0), list(1))
    };
    let quoted = |ids: &[&str]| -> Vec<String> {
        ids.iter()
            .map(|id| format!("{:?}", Val::Str((*id).to_owned())))
            .collect()
    };
    let refresh_alone = |frames: Vec<Vec<RawMessage>>| {
        assert_eq!(
            frames.iter().map(|frame| names(frame)).collect::<Vec<_>>(),
            [["ClientRefreshProgressionUI"]]
        );
    };
    let base = light_of(&f);

    // The first touch makes the status with its three roots; the second sends nothing.
    ask(&mut f, Touch);
    let frames = drain_frames(&mut to_alice);
    let [frame] = &frames[..] else {
        panic!("{} frames", frames.len());
    };
    assert_eq!(names(frame).last().unwrap(), "ClientRefreshProgressionUI");
    assert_eq!(shown(frame).0, quoted(&ROOTS));
    ask(&mut f, Touch);
    assert!(drain(&mut to_alice).is_empty());

    // Three keys unlock the major star and pay its claim, after the answer's frame.
    ask(&mut f, Unlock("gl.pve.b.0".into()));
    let frames = drain_frames(&mut to_alice);
    assert_eq!(
        names(&frames[0]).last().unwrap(),
        "ClientRefreshProgressionUI"
    );
    assert!(
        shown(&frames[0])
            .1
            .contains(&quoted(&["gl.pve.b.0.a.1"])[0])
    );
    assert_eq!((count(&f, KEY), count(&f, FRAGMENT)), (31, 1));
    // Spheres light the stars along the path, each after its parent.
    for star in &CHAIN[1..5] {
        ask(&mut f, Upgrade((*star).into()));
    }
    assert_eq!(count(&f, SPHERE), 2);
    drain(&mut to_alice);
    ask(&mut f, Unlock("gl.pve.b.0.a.1.a".into()));
    drain(&mut to_alice);
    ask(&mut f, Upgrade(STAR.into()));
    refresh_alone(drain_frames(&mut to_alice));
    ask(&mut f, Upgrade("gl.pve.b.0.a.1.a".into()));
    drain(&mut to_alice);
    ask(&mut f, Upgrade(STAR.into()));
    let frames = drain_frames(&mut to_alice);
    let [frame] = &frames[..] else {
        panic!("{} frames", frames.len());
    };
    assert_eq!(names(frame).last().unwrap(), "ClientRefreshProgressionUI");
    let added = map_patches(frame, 41, 1).0;
    assert!(added.iter().any(|(_, path, _)| *path == prefab_key(LIGHT)));
    assert_eq!((light_of(&f) - base, count(&f, SPHERE)), (50.0, 0));
    let sheet = f.host.registry().stats(alice_s).unwrap();
    let labels = sheet.modifiers().values().map(|m| m.label.as_str());
    assert_eq!(
        labels
            .filter(|l| *l == "progression_gl_physdmg_unlock")
            .count(),
        1
    );

    // A relog keeps the status and its Light.
    f.host.leave(&mut f.store, alice_s);
    let (mut to_alice, _) = f.join(1, alice, 41);
    drain(&mut to_alice);
    assert_eq!(light_of(&f) - base, 50.0);
    let profile = f.host.own_profile(&mut f.store, alice_s).unwrap();
    let held: Vec<&str> = profile.progression[0]
        .1
        .upgrades
        .iter()
        .map(String::as_str)
        .collect();
    assert_eq!(held, [&ROOTS[..], &CHAIN[1..]].concat());

    // One key refunds it: the spheres back, the Light gone, the paths kept, the roots again.
    ask(&mut f, Refund);
    let frames = drain_frames(&mut to_alice);
    let [frame] = &frames[..] else {
        panic!("{} frames", frames.len());
    };
    assert_eq!(names(frame).last().unwrap(), "ClientRefreshProgressionUI");
    assert_eq!(shown(frame).0, quoted(&ROOTS));
    assert!(!map_patches(frame, 41, 1).1.is_empty());
    assert_eq!((count(&f, KEY), count(&f, SPHERE)), (0, 6));
    assert_eq!(light_of(&f), base);
    let status = &f.host.members[&alice_s].progression[STAR_CHART];
    assert_eq!(status.unlocked, ["gl.pve.b.0", "gl.pve.b.0.a.1.a"]);
    // Without a key, the next refund gets the refresh alone.
    ask(&mut f, Refund);
    refresh_alone(drain_frames(&mut to_alice));
}

fn ask(f: &mut Fixture, ask: ProgressionAsk) {
    (f.host).progression(&mut f.store, SessionId(1), STAR_CHART, &ask);
}

/// Alice's keys, spheres and fragments, and her Light.
fn holds(f: &Fixture) -> ([u64; 3], f32) {
    let registry = f.host.registry();
    let inventory = registry.inventory(SessionId(1)).unwrap();
    let light = registry.stats(SessionId(1)).unwrap().value(39);
    let items = [KEY, SPHERE, FRAGMENT].map(|prefab| inventory.crafting_count(prefab));
    (items, light)
}

/// Alice's Star Chart as the host has it, which is what the store has.
fn chart(f: &mut Fixture, account: AccountId) -> Status {
    let status = f.host.members[&SessionId(1)].progression[STAR_CHART].clone();
    let stored = f.host.stored_progression(&mut f.store, account);
    assert_eq!(stored[STAR_CHART], status);
    status
}

fn switch(f: &mut Fixture, class: i64) {
    (f.host)
        .set_class(&mut f.store, SessionId(1), class)
        .unwrap();
}

fn owned(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|&id| id.to_owned()).collect()
}

/// Unlocks the path, each of its two nodes paying its own claim, and lights it whole.
fn light_path(f: &mut Fixture) {
    for node in ["gl.pve.b.0", "gl.pve.b.0.a.1.a"] {
        ask(f, Unlock(node.into()));
    }
    for star in &CHAIN[1..] {
        ask(f, Upgrade((*star).into()));
    }
}

/// Each class has its own stars, which a switch lights and puts out with their effects, the
/// spheres going from one class's to the other's. The paths and the claims are every class's:
/// nothing is paid twice. The client is shown the chart and the spheres at the switch. A relog
/// keeps them all.
#[test]
fn class_switch_changes_stars() {
    let (mut f, alice) = cubesly_path();
    let (mut to_alice, _) = f.join(1, alice, 41);
    switch(&mut f, KNIGHT);
    ask(&mut f, Touch);
    let base = holds(&f).1;
    light_path(&mut f);
    let lit = [&ROOTS[..], &CHAIN[1..]].concat();
    assert_eq!(holds(&f), ([1, 0, 2], base + 50.0));
    assert_eq!(chart(&mut f, alice).class, "knight");

    // The bard, just bought, starts dark, with every sphere to light its own. The client is shown
    // the chart, but not told to refresh its window, which would open it.
    drain(&mut to_alice);
    let bought = (f.host).purchase_class(&mut f.store, SessionId(1), "bard");
    assert!(bought.unwrap().is_some());
    assert_eq!(holds(&f), ([1, 6, 2], base));
    let status = chart(&mut f, alice);
    assert_eq!(
        (status.class.as_str(), &status.upgrades[..]),
        ("bard", &owned(&ROOTS)[..])
    );
    let told = drain(&mut to_alice);
    assert_eq!(told_stars(&told), [ROOTS.len()]);
    assert!(!names(&told).contains(&"ClientRefreshProgressionUI".into()));

    // It lights two stars: their paths are open and nothing is paid again.
    ask(&mut f, Unlock("gl.pve.b.0".into()));
    for star in &CHAIN[1..3] {
        ask(&mut f, Upgrade((*star).into()));
    }
    assert_eq!(holds(&f), ([1, 4, 2], base));

    // Its refund is its own, and it lights them again.
    ask(&mut f, Refund);
    assert_eq!(holds(&f), ([0, 6, 2], base));
    for star in &CHAIN[1..3] {
        ask(&mut f, Upgrade((*star).into()));
    }
    assert_eq!(holds(&f), ([0, 4, 2], base));

    // The knight's stars and their Light, told in the switch.
    drain(&mut to_alice);
    switch(&mut f, KNIGHT);
    assert_eq!(holds(&f), ([0, 0, 2], base + 50.0));
    let told = drain(&mut to_alice);
    assert_eq!(told_stars(&told), [lit.len()]);
    let added = map_patches(&told, 41, 1).0;
    let light = |(_, path, _): &(u64, String, Vec<(u64, Vec<u8>)>)| *path == prefab_key(LIGHT);
    assert_eq!(added.iter().filter(|add| light(add)).count(), 1);

    // The bard's two; the Light goes.
    switch(&mut f, BARD);
    assert_eq!(holds(&f), ([0, 4, 2], base));
    let told = drain(&mut to_alice);
    assert_eq!(told_stars(&told), [ROOTS.len() + 2]);
    assert!(!map_patches(&told, 41, 1).1.is_empty());

    // The same class again changes and tells nothing.
    switch(&mut f, BARD);
    assert_eq!(holds(&f), ([0, 4, 2], base));
    assert!(told_stars(&drain(&mut to_alice)).is_empty());

    // A relog as the bard, then the knight again, many times over.
    f.host.leave(&mut f.store, SessionId(1));
    let (mut to_alice, _) = f.join(1, alice, 41);
    assert_eq!(holds(&f), ([0, 4, 2], base));
    for _ in 0..20 {
        switch(&mut f, KNIGHT);
        assert_eq!(holds(&f), ([0, 0, 2], base + 50.0));
        switch(&mut f, BARD);
        assert_eq!(holds(&f), ([0, 4, 2], base));
    }
    drain(&mut to_alice);
    assert_eq!(chart(&mut f, alice).others["knight"], lit);
}

/// How many upgrades each 0x7E8 update of Alice's own in `messages` shows of the Star Chart.
fn told_stars(messages: &[RawMessage]) -> Vec<usize> {
    let shown = |body: Vec<u8>| {
        let view = ComponentView::parse_delta(protocol::PROGRESSION_COMPONENT, &body).unwrap();
        let Some(Val::StrMap(systems)) = view.get(0, 1) else {
            panic!("no f1 in {body:?}");
        };
        let of_chart = systems.iter().find(|(name, _)| name == STAR_CHART);
        match of_chart.map(|(_, status)| status) {
            Some(Val::Obj(status)) => match status.get(0, 0) {
                Some(Val::List(ids)) => ids.len(),
                other => panic!("f0 {other:?}"),
            },
            other => panic!("{other:?}"),
        }
    };
    let bodies = deltas(messages, 41, protocol::PROGRESSION_COMPONENT);
    bodies.into_iter().map(shown).collect()
}

/// A chart stored before each class had its own is the class's that the player is when it next
/// joins, and every other class starts dark.
#[test]
fn chart_of_before_is_the_joining_classes() {
    let (mut f, alice) = cubesly_path();
    let _told = f.join(1, alice, 41);
    switch(&mut f, KNIGHT);
    ask(&mut f, Touch);
    let base = holds(&f).1;
    light_path(&mut f);
    let lit = chart(&mut f, alice).upgrades;
    f.host.leave(&mut f.store, SessionId(1));
    let old = serde_json::json!({STAR_CHART: {
        "upgrades": lit, "unlocked": ["gl.pve.b.0", "gl.pve.b.0.a.1.a"],
        "upgrade_claims": [], "unlock_claims": [["gl.pve.b.0", CLAIM], ["gl.pve.b.0.a.1.a", CLAIM]],
    }});
    let extras = [(super::super::progression::PROGRESSION_KEY, &old)];
    f.store.profile().set_extras(alice, &extras).unwrap();

    let _told = f.join(1, alice, 41);
    assert_eq!(holds(&f), ([1, 0, 2], base + 50.0));
    let status = chart(&mut f, alice);
    assert_eq!((status.class.as_str(), &status.upgrades), ("knight", &lit));
    assert!(status.others.is_empty());
    switch(&mut f, BARD);
    assert_eq!(holds(&f), ([1, 6, 2], base));
    switch(&mut f, KNIGHT);
    assert_eq!(holds(&f), ([1, 0, 2], base + 50.0));
}

/// A server that stopped between a switch and its chart: the join lights the played class's.
#[test]
fn join_mends_a_cut_short_switch() {
    let (mut f, alice) = cubesly_path();
    let _told = f.join(1, alice, 41);
    switch(&mut f, KNIGHT);
    ask(&mut f, Touch);
    let base = holds(&f).1;
    light_path(&mut f);
    switch(&mut f, BARD);
    f.host.leave(&mut f.store, SessionId(1));
    let knight = f
        .host
        .registry()
        .content()
        .classes
        .by_key("knight")
        .unwrap()
        .id;
    f.store
        .profile()
        .set_active_class_local(alice, knight.0)
        .unwrap();
    let _told = f.join(1, alice, 41);
    assert_eq!(holds(&f), ([1, 0, 2], base + 50.0));
    assert_eq!(chart(&mut f, alice).class, "knight");
    switch(&mut f, BARD);
    assert_eq!(holds(&f), ([1, 6, 2], base));
}

/// The other systems are every class's, as before.
#[test]
fn other_systems_are_shared() {
    let (mut f, alice) = cubesly_path();
    let _told = f.join(1, alice, 41);
    switch(&mut f, KNIGHT);
    let star = Upgrade("gl.pve.b".into());
    (f.host).progression(&mut f.store, SessionId(1), "fishing", &star);
    let held = |f: &Fixture| f.host.members[&SessionId(1)].progression["fishing"].clone();
    let fishing = held(&f);
    assert_eq!((fishing.upgrades.len(), holds(&f).0), (4, [34, 5, 0]));
    // Alice has no Star Chart yet: a switch makes none.
    switch(&mut f, BARD);
    assert_eq!((held(&f), holds(&f).0), (fishing.clone(), [34, 5, 0]));
    assert_eq!(f.host.members[&SessionId(1)].progression.len(), 1);
    ask(&mut f, Touch);
    switch(&mut f, KNIGHT);
    assert_eq!((held(&f), holds(&f).0), (fishing, [34, 5, 0]));
    assert_eq!(chart(&mut f, alice).others["bard"], ROOTS);
}

/// An admin's change is the played class's; a clear is every class's.
#[test]
fn admin_changes_follow_the_class() {
    let (mut f, alice) = cubesly_path();
    let _told = f.join(1, alice, 41);
    switch(&mut f, KNIGHT);
    let set = |f: &mut Fixture, node: &str, action| {
        let admin = Actor::Admin { uid: 1, pid: 1 };
        (f.host)
            .admin_set_progression(&mut f.store, admin, alice, (STAR_CHART, node, action))
            .unwrap();
    };
    set(&mut f, "gl.pve.b.0", ProgressionAction::Unlock);
    assert_eq!(chart(&mut f, alice).class, "knight");
    for star in &CHAIN[1..4] {
        ask(&mut f, Upgrade((*star).into()));
    }
    assert_eq!(holds(&f).0, [34, 3, 0]);
    switch(&mut f, BARD);
    set(&mut f, "gl.pve.b", ProgressionAction::Upgrade);
    let status = chart(&mut f, alice);
    assert_eq!(status.upgrades.len(), ROOTS.len() + 1);
    assert_eq!(status.others["knight"].len(), ROOTS.len() + 3);
    // Out of a world too, by its stored class.
    f.host.leave(&mut f.store, SessionId(1));
    set(&mut f, "gl.pve.b.0", ProgressionAction::Clear);
    let _told = f.join(1, alice, 41);
    let status = chart(&mut f, alice);
    assert_eq!((status.class.as_str(), status.unlocked.len()), ("bard", 0));
    assert_eq!(
        status.others["knight"],
        [&ROOTS[..], &["gl.pve.b"]].concat()
    );
}
