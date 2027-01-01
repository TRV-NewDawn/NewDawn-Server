//! data/used_on_grant.yaml on the install's content (`TRV_INSTALL`, else skipped).

use std::collections::BTreeMap;
use std::sync::Arc;

use libretrv_world::WorldContent;
use libretrv_world::used_on_grant::{Use, UsedOnGrant, use_of};

use crate::common::install_root;

/// Every item the file names is the install's, marked, and its use is served. The exception is a
/// group that says why not (`unserved`), whose items' uses are all unserved. A group trvd comes to
/// serve fails until its reason goes.
#[test]
fn grant_uses_served_or_explained() {
    let Some(root) = install_root() else {
        return;
    };
    let install = libretrv_content::Install::open(root).expect("the install opens");
    let content = Arc::new(WorldContent::from_install(&install, "en").expect("the content"));
    let (mut missing, mut wrong) = (Vec::new(), Vec::new());
    let mut kinds = BTreeMap::<&str, usize>::new();
    for group in &UsedOnGrant::builtin().groups {
        for item in &group.items {
            let Some(def) = content.items.get(item).filter(|def| def.used_on_grant) else {
                missing.push(item);
                continue;
            };
            let used = use_of(&content, def);
            if used.served() == group.unserved.is_some() {
                wrong.push(format!("{item}: {used:?}, unserved {:?}", group.unserved));
            }
            let kind = match used {
                Use::Adventure(_) => "adventure",
                Use::Crate(_) => "crate",
                Use::Product(_) => "product",
                Use::Pick(_) => "pick",
                Use::Ring => "ring",
                Use::Puts { .. } => "puts",
                Use::Gone => "gone",
                Use::Unserved(_) => "unserved",
            };
            *kinds.entry(kind).or_default() += 1;
        }
    }
    eprintln!("{kinds:?}");
    assert!(missing.is_empty(), "not the install's: {missing:#?}");
    assert!(wrong.is_empty(), "{}: {wrong:#?}", wrong.len());
}

/// Every class's box gives its class's ring at the box's rarity, a craft's own box too: a pair of
/// abilities the install has and one of the four secondaries, the fourth pair on mystic rings
/// alone.
#[test]
fn class_boxes_give_class_rings() {
    use libretrv_content::tables::Readiness;
    use libretrv_world::ItemData;

    let Some(root) = install_root() else {
        return;
    };
    let install = libretrv_content::Install::open(root).expect("the install opens");
    let content = Arc::new(WorldContent::from_install(&install, "en").expect("the content"));
    let mut pairs = BTreeMap::<(i64, String), usize>::new();
    let boxes: Vec<_> = (content.items.under("item/lootbox/newrings/"))
        .filter(|def| content.lootboxes.ring_box(&content.prefabs, def))
        .filter(|def| def.path.contains("/crystal/") || def.path.contains("/mystic/"))
        .collect();
    assert!(boxes.len() >= 18 * 6, "{}", boxes.len());
    for def in &boxes {
        let name = def.path.rsplit('/').next().unwrap();
        let name = name.trim_end_matches("_autoconsume");
        let class = name.rsplit('_').next().unwrap();
        let level = name.split('_').find_map(|part| part.parse::<i64>().ok());
        let first = if name.starts_with("mystic") { 27 } else { 22 };
        for seed in 0..40 {
            let ring = content.lootboxes.ring(&content, def, seed * 7_919).unwrap();
            let ItemData::Gear(gear) = &ring.data else {
                panic!("no gear of {}", def.path);
            };
            assert_eq!(gear.class(), Some(class), "{}", def.path);
            assert_eq!(gear.rarity, first + level.unwrap_or(1) - 1, "{}", def.path);
            assert_eq!((gear.level, gear.secondaries, gear.rolls.len()), (5, 1, 3));
            assert!([5, 7, 9, 13].contains(&gear.rolls[2].stat), "{gear:?}");
            let tree = gear.tree.clone().unwrap();
            let nodes = &content.upgrade_trees.get(&tree).expect("its tree").nodes;
            assert_eq!(nodes.len(), 2, "{tree}");
            let pair = tree.split_once("_root_").unwrap().1[..2].to_owned();
            *pairs.entry((first, pair)).or_default() += 1;
        }
    }
    let of = |rarity| pairs.keys().filter(|(first, _)| *first == rarity).count();
    assert_eq!((of(22), of(27)), (3, 4), "{pairs:?}");

    let (mut runs, mut left) = (0, Vec::new());
    for (node, grant) in &content.suit.grants {
        if !node.contains("_branch_") {
            continue;
        }
        let ready = |path: &String| Readiness::of_chain(path, &content.prefabs).chain_ready();
        match grant.effects.iter().all(ready) {
            true => runs += 1,
            false => left.push(node),
        }
    }
    eprintln!("{runs} ring abilities run, {} do not: {left:?}", left.len());
}
