//! A progression system's rules on a made-up chart: a root held from creation and a major star its
//! keys unlock. Two minor stars in a chain open with it and are upgraded by spheres, each after
//! its tree parent.

use std::collections::BTreeMap;

use libretrv_content::tables::{
    Grant, Material, Node, Param, ProgressionSystem, Requirement, Root, Upgrade,
};
use libretrv_world::progression::{Change, Holder, Refusal, STAR_CHART, Status};

const KEY: &str = "item/key";
const SPHERE: &str = "item/sphere";

fn cost(prefab: &str, count: i64) -> Vec<Material> {
    vec![Material {
        prefab: prefab.to_owned(),
        count,
    }]
}

/// A `progression` requirement of the chart: `node` open, `tree` held.
fn needs(node: &str, tree: &str) -> Option<Requirement> {
    let text = |text: &str| Param::Text(text.to_owned());
    Some(Requirement {
        kind: "progression".to_owned(),
        fields: vec![(0, text("chart")), (1, text(node)), (2, text(tree))],
        children: Vec::new(),
    })
}

/// The chart: `r`; `r.a` (3 keys, after `r`); `r.b` (12 keys, after `r.a`); `r.a.0` and
/// `r.a.0.a`, free and open with `r.a`, a sphere each.
fn chart() -> ProgressionSystem {
    let node = |cost, requirement, auto_unlock| Node {
        cost,
        requirement,
        auto_unlock,
        ..Node::default()
    };
    let major = Node {
        unlock_claims: vec!["fragment".to_owned()],
        ..node(cost(KEY, 3), needs("", "r"), true)
    };
    let leaf = Node {
        upgrade_claims: vec!["pet".to_owned()],
        ..node(Vec::new(), needs("r.a", ""), true)
    };
    let nodes = [
        ("r", node(Vec::new(), None, true)),
        ("r.a", major),
        ("r.b", node(cost(KEY, 12), needs("r.a", ""), false)),
        ("r.a.0", node(Vec::new(), needs("r.a", ""), true)),
        ("r.a.0.a", leaf),
    ];
    let upgrade = |parent: Option<&str>, children: &[&str], effect: &str| Upgrade {
        cost: if parent.is_some() {
            cost(SPHERE, 1)
        } else {
            Vec::new()
        },
        parent: parent.map(str::to_owned),
        root: "r".to_owned(),
        children: children.iter().map(|&child| child.to_owned()).collect(),
        grant: Grant::Effects(vec![effect.to_owned()]),
    };
    let upgrades = [
        ("r", upgrade(None, &["r.a", "r.b"], "root")),
        ("r.a", upgrade(Some("r"), &["r.a.0"], "major")),
        ("r.b", upgrade(Some("r"), &[], "other")),
        ("r.a.0", upgrade(Some("r.a"), &["r.a.0.a"], "minor")),
        ("r.a.0.a", upgrade(Some("r.a.0"), &[], "light")),
    ];
    ProgressionSystem {
        name: "chart".to_owned(),
        roots: vec![Root {
            node: "r".to_owned(),
            at_creation: true,
        }],
        unlock_cap: -1,
        upgrade_cap: -1,
        downgrade: false,
        reset_mode: 0,
        reset_cost: cost(KEY, 1),
        nodes: nodes
            .into_iter()
            .map(|(id, node)| (id.to_owned(), node))
            .collect(),
        upgrades: upgrades
            .into_iter()
            .map(|(id, u)| (id.to_owned(), u))
            .collect(),
    }
}

struct Bag(BTreeMap<&'static str, i64>);

impl Holder for Bag {
    fn count(&self, prefab: &str) -> i64 {
        self.0.get(prefab).copied().unwrap_or_default()
    }

    fn meets(&self, _: &Requirement) -> bool {
        false
    }
}

fn bag(keys: i64, spheres: i64) -> Bag {
    Bag(BTreeMap::from([(KEY, keys), (SPHERE, spheres)]))
}

fn ids(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|&id| id.to_owned()).collect()
}

#[test]
fn chart_unlocks_upgrades_refunds() {
    let chart = chart();
    let rich = bag(20, 10);
    let status = Status::new(&chart);
    assert_eq!(status.upgrades, ids(&["r"]));
    assert_eq!(status.open(&chart, &rich), ["r"].into());

    // Refusals before the major star: its cost, a path after it, a sphere before it opens.
    assert_eq!(status.unlock(&chart, "r.a", &bag(2, 0)), Err(Refusal::Cost));
    assert_eq!(
        status.unlock(&chart, "r.b", &rich),
        Err(Refusal::Requirement)
    );
    assert_eq!(status.upgrade(&chart, "r.a", &rich), Err(Refusal::Closed));

    // Its keys unlock it, pay its claim once, and open its minor stars.
    let unlocked = status.unlock(&chart, "r.a", &rich).unwrap();
    assert_eq!(
        (unlocked.take, unlocked.pay),
        (cost(KEY, 3), ids(&["fragment"]))
    );
    let status = unlocked.status;
    assert_eq!(
        status.open(&chart, &rich),
        ["r", "r.a", "r.a.0", "r.a.0.a"].into()
    );
    assert_eq!(status.unlock(&chart, "r.a.0", &rich), Err(Refusal::Open));

    // Spheres light the stars down the tree, a minor star only after its parent.
    assert_eq!(
        status.upgrade(&chart, "r.a.0.a", &rich),
        Err(Refusal::Parent)
    );
    let step = |status: &Status, id| status.upgrade(&chart, id, &rich).unwrap();
    let major = step(&status, "r.a");
    assert_eq!((major.take, major.wear), (cost(SPHERE, 1), ids(&["r.a"])));
    let minor = step(&major.status, "r.a.0");
    let light = step(&minor.status, "r.a.0.a");
    assert_eq!(light.pay, ids(&["pet"]));
    let status = light.status;
    assert_eq!(status.upgrade(&chart, "r.a.0.a", &rich), Err(Refusal::Held));

    // Downgrading the first minor star ends the second too and gives both spheres back.
    let down = status.downgrade(&chart, "r.a.0").unwrap();
    assert_eq!(
        (down.end, down.give),
        (ids(&["r.a.0.a", "r.a.0"]), cost(SPHERE, 2))
    );
    assert_eq!(down.status.upgrades, ids(&["r", "r.a"]));
    let again = step(&step(&down.status, "r.a.0").status, "r.a.0.a");
    assert!(again.pay.is_empty(), "a claim is paid once");

    // A refund takes its key and gives every sphere back; the path and the root stay.
    let status = again.status;
    assert_eq!(status.refund(&chart, &bag(0, 0)), Err(Refusal::Cost));
    let Change {
        status: refunded,
        take,
        give,
        wear,
        end,
        pay,
    } = status.refund(&chart, &rich).unwrap();
    assert_eq!((take, give), (cost(KEY, 1), cost(SPHERE, 3)));
    assert_eq!(end, ids(&["r.a.0.a", "r.a.0", "r.a"]));
    assert!(wear.is_empty() && pay.is_empty(), "the root stays on");
    assert_eq!(refunded.upgrades, ids(&["r"]));
    assert_eq!(refunded.unlocked, ids(&["r.a"]));
    assert_eq!(
        refunded.open(&chart, &rich),
        ["r", "r.a", "r.a.0", "r.a.0.a"].into()
    );
}

/// The exe's gate of a refund (`FUN_1405e3430` through `FUN_1405e35f0`): a status that holds
/// an upgrade, the system's reset mode 0 and the reset cost held. The roots alone pass and pay
/// the cost; a system of another mode refuses it whatever is held.
/// A node with a cost and no requirement is open, as the client has it, so its upgrade goes
/// through without an unlock (the runecrafting nodes).
#[test]
fn node_without_requirement_is_open() {
    let mut chart = chart();
    let node = chart.nodes.get_mut("r.b").unwrap();
    node.requirement = None;
    let (status, rich) = (Status::new(&chart), bag(20, 10));
    assert_eq!(status.open(&chart, &rich), ["r", "r.b"].into());
    let lit = status.upgrade(&chart, "r.b", &rich).unwrap();
    assert_eq!(lit.take, cost(SPHERE, 1));
}

#[test]
fn a_refund_follows_the_exe_gate() {
    let chart = chart();
    let rich = bag(20, 10);
    let fresh = Status::new(&chart);
    let refunded = fresh.refund(&chart, &rich).unwrap();
    assert_eq!(
        (refunded.take, refunded.give, refunded.end, refunded.wear),
        (cost(KEY, 1), Vec::new(), Vec::new(), Vec::new())
    );
    assert_eq!(refunded.status, fresh);
    assert_eq!(fresh.refund(&chart, &bag(0, 0)), Err(Refusal::Cost));
    assert_eq!(
        Status::default().refund(&chart, &rich),
        Err(Refusal::Nothing)
    );
    for mode in [1, 2] {
        let other = ProgressionSystem {
            reset_mode: mode,
            ..chart.clone()
        };
        assert_eq!(fresh.refund(&other, &rich), Err(Refusal::Reset));
    }
}

/// A client's `Downgrade` follows the system's f7 and a `ResetSystem` its reset mode f8 (the
/// sysdef reader `FUN_1408192d0` and the gates `FUN_140817780`, `FUN_1405e3430`). With f7 off a
/// downgrade is refused, and with it on it is the authority's. A reset asks mode 1, takes the
/// reset cost and gives nothing back. It holds the creation roots again, the unlocks kept.
#[test]
fn downgrade_and_reset_follow_sysdef() {
    let chart = chart();
    let rich = bag(20, 10);
    let mut status = Status::new(&chart);
    for (id, unlock) in [("r.a", true), ("r.a", false), ("r.a.0", false)] {
        let change = match unlock {
            true => status.unlock(&chart, id, &rich),
            false => status.upgrade(&chart, id, &rich),
        };
        status = change.unwrap().status;
    }
    assert_eq!(status.upgrades, ids(&["r", "r.a", "r.a.0"]));

    // f7 off (every file): refused. On: the minor star ends, its sphere back.
    assert_eq!(
        status.client_downgrade(&chart, "r.a.0"),
        Err(Refusal::Downgrade)
    );
    let allowing = ProgressionSystem {
        downgrade: true,
        ..chart.clone()
    };
    let down = status.client_downgrade(&allowing, "r.a.0").unwrap();
    assert_eq!((down.end, down.give), (ids(&["r.a.0"]), cost(SPHERE, 1)));

    // Mode 0 (the Star Chart's) refuses a reset; mode 1 takes the key and nothing comes back.
    assert_eq!(status.reset(&chart, &rich), Err(Refusal::Reset));
    let resetting = ProgressionSystem {
        reset_mode: 1,
        ..chart.clone()
    };
    assert_eq!(status.reset(&resetting, &bag(0, 0)), Err(Refusal::Cost));
    let reset = status.reset(&resetting, &rich).unwrap();
    assert_eq!(
        (reset.take, reset.give, reset.end, reset.wear),
        (cost(KEY, 1), Vec::new(), ids(&["r.a.0", "r.a"]), Vec::new())
    );
    assert_eq!(reset.status.upgrades, ids(&["r"]));
    assert_eq!(reset.status.unlocked, ids(&["r.a"]));
    assert_eq!(status.refund(&resetting, &rich), Err(Refusal::Reset));
}

/// `status` with `ids` upgraded in turn, each paid from a full bag.
fn lit(chart: &ProgressionSystem, status: &Status, ids: &[&str]) -> Status {
    ids.iter().fold(status.clone(), |status, id| {
        status.upgrade(chart, id, &bag(20, 10)).unwrap().status
    })
}

/// A chart of the knight's with `r.a` unlocked and the stars `ids` lit.
fn knights(chart: &ProgressionSystem, ids: &[&str]) -> Status {
    let new = Status {
        class: "knight".to_owned(),
        ..Status::new(chart)
    };
    let open = new.unlock(chart, "r.a", &bag(3, 0)).unwrap().status;
    lit(chart, &open, ids)
}

/// Each class has its own upgrades, paid from the same items. A class without its own starts with
/// the root alone and the items of the others' to spend. The nodes unlocked and the claims paid are
/// every class's, so no claim is paid twice.
#[test]
fn each_class_has_its_own_upgrades() {
    let chart = chart();
    let all = ["r.a", "r.a.0", "r.a.0.a"];
    let knight = knights(&chart, &all);
    let none = |_: &str| 0;

    // The first time as a bard: no star, and the knight's three spheres back.
    let first = knight.change_class(&chart, "bard", none);
    assert_eq!((first.take, first.give), (Vec::new(), cost(SPHERE, 3)));
    let bard = first.status;
    assert_eq!(
        (bard.class.as_str(), &bard.upgrades),
        ("bard", &ids(&["r"]))
    );
    assert_eq!(bard.unlocked, knight.unlocked);
    assert_eq!(
        bard.others,
        [("knight".to_owned(), knight.upgrades.clone())].into()
    );

    // The bard lights one star. The knight's come back for the two spheres left, and the bard's
    // one star for two spheres back.
    let bard = lit(&chart, &bard, &["r.a"]);
    let back = bard.change_class(&chart, "knight", |item| bag(0, 2).count(item));
    assert_eq!((back.take, back.give), (cost(SPHERE, 2), Vec::new()));
    assert_eq!(back.status.upgrades, knight.upgrades);
    let again = back.status.change_class(&chart, "bard", none);
    assert_eq!((again.take, again.give), (Vec::new(), cost(SPHERE, 2)));
    assert_eq!(again.status, bard);

    // A star whose claim the knight was paid pays the bard nothing.
    let bard = lit(&chart, &again.status, &["r.a.0"]);
    let light = bard.upgrade(&chart, "r.a.0.a", &bag(0, 1)).unwrap();
    assert!(light.pay.is_empty());
    assert_eq!(light.status.unlock_claims, knight.unlock_claims);
    assert_eq!(light.status.upgrade_claims, knight.upgrade_claims);

    // A path the bard opens is open to the knight.
    let opened = bard.unlock(&chart, "r.b", &bag(12, 0)).unwrap().status;
    let knight = opened.change_class(&chart, "knight", |item| bag(0, 9).count(item));
    assert_eq!(knight.status.unlocked, ids(&["r.a", "r.b"]));
}

/// A chart stored before each class had its own is the first class's that is played. The same
/// class changes nothing.
#[test]
fn a_chart_of_no_class_is_the_first_ones() {
    let chart = chart();
    let old = Status {
        class: String::new(),
        ..knights(&chart, &["r.a"])
    };
    let kept = old.change_class(&chart, "bard", |_| 0);
    let stamped = Status {
        class: "bard".to_owned(),
        ..old.clone()
    };
    assert_eq!(
        kept,
        Change {
            status: stamped.clone(),
            ..Change::default()
        }
    );
    assert_eq!(stamped.change_class(&chart, "bard", |_| 0), kept);

    // What the store holds: the old form reads, and a system without classes writes it still.
    let written = serde_json::to_value(&old).unwrap();
    let keys: Vec<&String> = written.as_object().unwrap().keys().collect();
    assert_eq!(keys.len(), 4, "{keys:?}");
    assert_eq!(serde_json::from_value::<Status>(written).unwrap(), old);
    let both = stamped.change_class(&chart, "knight", |_| 0).status;
    let written = serde_json::to_value(&both).unwrap();
    assert_eq!(serde_json::from_value::<Status>(written).unwrap(), both);
}

/// Spheres that went elsewhere light no star: as many as are left light, each after its parent.
#[test]
fn a_class_lights_what_it_can_pay() {
    let chart = chart();
    let knight = knights(&chart, &["r.a", "r.a.0", "r.a.0.a"]);
    let bard = knight.change_class(&chart, "bard", |_| 0).status;
    for (left, held) in [
        (0, &["r"][..]),
        (1, &["r", "r.a"]),
        (2, &["r", "r.a", "r.a.0"]),
        (3, &["r", "r.a", "r.a.0", "r.a.0.a"]),
        (9, &["r", "r.a", "r.a.0", "r.a.0.a"]),
    ] {
        let back = bard.change_class(&chart, "knight", |item| bag(0, left).count(item));
        assert_eq!(back.status.upgrades, ids(held), "{left} spheres");
        let paid = held.len() as i64 - 1;
        let take = if paid == 0 {
            Vec::new()
        } else {
            cost(SPHERE, paid)
        };
        assert_eq!((back.take, back.give), (take, Vec::new()), "{left} spheres");
    }
}

/// Whatever the classes light, refund and change to, the spheres held and lit stay as many, and
/// every star of a chart stands under its parent.
#[test]
fn class_changes_make_no_spheres() {
    let chart = chart();
    let (classes, stars) = (
        ["knight", "bard", "gunner"],
        ["r.a", "r.a.0", "r.a.0.a", "r.b"],
    );
    let mut status = knights(&chart, &[]);
    status.unlocked.push("r.b".to_owned());
    let (mut spheres, mut paid) = (3i64, BTreeMap::<String, usize>::new());
    // A fixed row of numbers that looks random (Knuth's multiplier).
    let mut seed = 1u32;
    for _ in 0..5_000 {
        seed = seed.wrapping_mul(2_654_435_761).wrapping_add(12_345);
        let pick = (seed >> 16) as usize;
        let change = match pick % 8 {
            0..=2 => Some(status.change_class(&chart, classes[pick / 8 % 3], |item| {
                bag(0, spheres).count(item)
            })),
            3 => status.refund(&chart, &bag(1, spheres)).ok(),
            _ => status
                .upgrade(&chart, stars[pick / 8 % 4], &bag(0, spheres))
                .ok(),
        };
        let Some(change) = change else { continue };
        let sum = |of: &[Material]| -> i64 {
            let spheres = of.iter().filter(|m| m.prefab == SPHERE);
            spheres.map(|m| m.count).sum()
        };
        spheres += sum(&change.give) - sum(&change.take);
        for claim in change.pay {
            *paid.entry(claim).or_default() += 1;
        }
        status = change.status;
        let lit = status.upgrades.len() as i64 - 1;
        assert!(spheres >= 0);
        assert_eq!(spheres + lit, 3);
        for id in &status.upgrades {
            let parent = chart.upgrades[id].parent.as_ref();
            assert!(parent.is_none_or(|parent| status.holds(parent)), "{id}");
        }
        assert!(!status.others.contains_key(&status.class));
    }
    assert_eq!(status.others.len(), 2);
    assert_eq!(paid, [("pet".to_owned(), 1)].into(), "a claim is paid once");
}

/// A class lights 40 stars at most, however many spheres the player has, and another class its own
/// 40. A chart that held more before keeps them, but lights no other.
#[test]
fn a_class_lights_forty_stars_at_most() {
    let mut chart = chart();
    chart.name = STAR_CHART.to_owned();
    let star = chart.upgrades["r.a"].clone();
    let stars: Vec<String> = (0..60).map(|n| format!("star{n}")).collect();
    for id in &stars {
        chart.nodes.insert(id.clone(), Node::default());
        let star = Upgrade {
            children: Vec::new(),
            ..star.clone()
        };
        chart.upgrades.insert(id.clone(), star);
    }
    let rich = bag(0, 500);
    let light_all = |mut status: Status| {
        for id in &stars {
            match status.upgrade(&chart, id, &rich) {
                Ok(change) => status = change.status,
                Err(refusal) => assert_eq!(refusal, Refusal::UpgradeCap),
            }
        }
        status
    };
    let knight = Status {
        class: "knight".to_owned(),
        ..Status::new(&chart)
    };
    let knight = light_all(knight);
    assert_eq!(knight.upgrades.len(), 41, "the root and 40 stars");
    let bard = knight.change_class(&chart, "bard", |_| 500);
    assert_eq!(bard.give, cost(SPHERE, 40));
    let bard = light_all(bard.status);
    assert_eq!(bard.upgrades.len(), 41);
    let back = bard.change_class(&chart, "knight", |_| 500);
    assert!(back.take.is_empty() && back.give.is_empty());
    assert_eq!(back.status.upgrades, knight.upgrades);

    let mut old = Status::new(&chart);
    old.upgrades.extend(stars[..50].iter().cloned());
    let refused = old.upgrade(&chart, &stars[55], &rich);
    assert_eq!(refused, Err(Refusal::UpgradeCap));
    let kept = old.change_class(&chart, "knight", |_| 0).status;
    assert_eq!(kept.upgrades, old.upgrades);
}

/// Ids an install no longer has go from every class's chart.
#[test]
fn unknown_ids_go_from_every_class() {
    let chart = chart();
    let mut status = knights(&chart, &["r.a"]);
    status.others = [("bard".to_owned(), ids(&["r", "gone", "r.a"]))].into();
    status.upgrades.push("gone".to_owned());
    assert_eq!(status.retain_known(&chart), 2);
    assert_eq!(status.upgrades, ids(&["r", "r.a"]));
    assert_eq!(status.others["bard"], ids(&["r", "r.a"]));
}
