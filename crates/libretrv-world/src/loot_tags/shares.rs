//! Our tables rolled some 10,000 times, held against what the recordings of 26 to 28 December 2026 show.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use libretrv_content::tables::{ClassInfo, Equip, Gear, ItemCatalog, ItemDef};
use libretrv_content::tables::{item_rarity, item_type, slot_type};

use super::{LootTags, RollAt, Tired};
use crate::block::BlockKey;
use crate::content::WorldContent;
use crate::gear::Wearer;
use crate::inventory::ItemData;
use crate::loot::ItemStack;
use crate::worldgen::mix;
use crate::{BlockCatalog, ClassCatalog};

const ROLLS: u64 = 20_000;
const VAULT: &str = "item/lootbox/gearcrafting";
const GLIM: &str = "item/crafting/warpseed";
const RUNE: &str = "item/crafting/runekeyfragment";
const DELVE: &str = "item/crafting/delvekey_01_fragment";
const BOXES: &str = "item/lootbox/adventure/";
const CRYSTAL: &str = "equipment/geode/crystal_";

/// The tags the prefabs give a small and a large chest, by which their shares are rolled.
const SMALL: [&str; 8] = [
    "raredrop",
    "smallchest",
    "lairchest",
    "astralechoesdrop",
    "astralechoesdroplong",
    "fluxrockcommon",
    "fluxrockuncommon",
    "fluxrockrare",
];
const LARGE: [&str; 8] = [
    "raredrop",
    "largechest",
    "dungeonchest",
    "astralechoesdrop",
    "astralechoesdroplong",
    "fluxrockcommon",
    "fluxrockuncommon",
    "fluxrockrare",
];

/// A content of the Crystal hats and swords alone, and who wears them.
fn content() -> (WorldContent, Wearer) {
    let piece = |slot: &str, kind, place, level: i64| ItemDef {
        category: "Equipment".into(),
        name_key: "$prefabs_equipment_crystal_name".into(),
        item_type: kind,
        rarity: item_rarity::CRYSTAL1 + level - 1,
        equip: Some(Equip {
            slot_type: place,
            modifiers: Vec::new(),
            power_rank_key: 0,
            class: -1,
        }),
        gear: Some(Gear {
            level_requirement: 0,
            upgrades: 0,
            level: 0,
            rolls: Vec::new(),
            effects: String::new(),
            bound: true,
        }),
        ..ItemDef::new(&format!("{CRYSTAL}{slot}_drop_0{level}"))
    };
    let items = (1..=5).flat_map(|level| {
        [
            piece("helm", item_type::HAT, slot_type::HAT, level),
            piece(
                "weapon_bow",
                item_type::WEAPON_BOW,
                slot_type::WEAPON,
                level,
            ),
        ]
    });
    let class = ClassInfo {
        id: "zq".into(),
        display_key: None,
        display_name: None,
        is_variant: false,
    };
    let blocks = BlockCatalog::from_keys([BlockKey::path("placeable/block/zq")]).unwrap();
    let content = WorldContent::new(blocks, ClassCatalog::from_classes(&[class]).unwrap())
        .with_items(ItemCatalog::from_items(items.collect()));
    (content, Wearer::of_types(&[item_type::WEAPON_MELEE]))
}

/// Where a share fell: its source's drop factor, its zone level and its world.
type At = (f32, u8, Option<&'static str>);

/// [`ROLLS`] shares of `tags`.
fn shares(tags: &[&str], (factor, zone, world): At) -> Vec<Vec<ItemStack>> {
    let (content, wearer) = content();
    let tags: Vec<String> = tags.iter().map(|&tag| tag.to_owned()).collect();
    let at = RollAt {
        factor,
        world,
        wearer: Some(&wearer),
        ..RollAt::new(0, zone)
    };
    (0..ROLLS)
        .map(|seed| {
            LootTags::builtin()
                .roll(&tags, at, mix(seed), &content)
                .items
        })
        .collect()
}

fn count(share: &[ItemStack], item: &str) -> u32 {
    let named = share.iter().filter(|stack| stack.prefab.starts_with(item));
    named.map(|stack| stack.count).sum()
}

/// Ours, the share of `shares` that `hit`, is the recordings' `seen` of `of`, as far as chance goes: 4 deviations.
fn holds(
    what: &str,
    shares: &[Vec<ItemStack>],
    hit: impl Fn(&[ItemStack]) -> bool,
    seen: [u32; 2],
) {
    let ours = shares.iter().filter(|share| hit(share)).count() as f64 / shares.len() as f64;
    let [seen, of] = seen.map(f64::from);
    let theirs = seen / of;
    let mean = (ours * shares.len() as f64 + seen) / (shares.len() as f64 + of);
    let deviation = (mean * (1.0 - mean) * (1.0 / of + 1.0 / shares.len() as f64)).sqrt();
    assert!(
        (ours - theirs).abs() <= 4.0 * deviation.max(1e-9),
        "{what}: ours {ours:.4}, seen {seen} of {of} = {theirs:.4}"
    );
}

/// Each count of `item` in `shares` as often as `seen`.
fn counts(what: &str, shares: &[Vec<ItemStack>], item: &str, seen: &[(u32, u32)]) {
    let of = seen.iter().map(|(_, seen)| seen).sum();
    for &(n, seen) in seen {
        let what = format!("{what}: {n} of {item}");
        holds(&what, shares, |share| count(share, item) == n, [seen, of]);
    }
}

/// The Uplands' five-star small chest, the most seen: 21,528 shares at level 13, 8,747 of them on a Saturday, whose
/// Daily Bonus leaves chests alone.
#[test]
fn uplands_chests_give_the_seen_shares() {
    let chest: Vec<&str> = (SMALL.into_iter())
        .chain(["gl_5star_crystal_small", "chaoschestdrop"])
        .collect();
    let got = shares(&chest, (1.5, 13, None));
    counts("vaults", &got, VAULT, &[(2, 14_201), (3, 2_589)]);
    counts("Glim", &got, GLIM, &[(3, 21_448)]);
    counts(
        "delve keys",
        &got,
        DELVE,
        &[(2, 7_132), (3, 7_210), (4, 7_148)],
    );
    let generic = "item/lootbox/gems/tier10_generic";
    counts(
        "gem boxes",
        &got,
        generic,
        &[(0, 16_430), (1, 4_762), (2, 336)],
    );
    for (item, seen) in [
        ("item/fluxrock_01", [420, 8_747]),
        ("item/fluxrock_02", [169, 8_747]),
        ("item/fluxrock_03", [38, 8_747]),
        (BOXES, [355, 21_528]),
        ("placeable/matchmaker/depth_t13", [141, 21_528]),
        ("item/lootbox/gems/tier10_blue", [0, 21_528]),
        // Seen in 316 of them, but the owner's servers give Chaos Chests by the Chaos Factor alone.
        ("item/lootbox/chaoschest", [0, 21_528]),
        ("equipment/geode/crystal_helm_drop_04", [0, 21_528]),
    ] {
        holds(item, &got, |share| count(share, item) > 0, seen);
    }
    holds(
        "Crystal",
        &got,
        |share| count(share, CRYSTAL) > 0,
        [1_103, 21_528],
    );
}

/// The Uplands' key chest, the Unstable Sunder-Ark Cache, by its loot item's tags: 136 shares at level 13.
#[test]
fn sunder_ark_caches_give_the_seen_shares() {
    let cache: Vec<&str> = (LARGE.into_iter())
        .chain(["gl_5star_crystal", "gl_5star_crystal_small", "gl_5star_key"])
        .collect();
    let got = shares(&cache, (1.0, 13, None));
    counts("cache", &got, VAULT, &[(2, 101), (3, 35)]);
    counts("cache", &got, DELVE, &[(7, 36), (8, 35), (9, 29), (11, 36)]);
    let generic = "item/lootbox/gems/tier10_generic";
    counts("cache", &got, generic, &[(0, 117), (1, 18), (2, 1)]);
    counts("cache", &got, CRYSTAL, &[(0, 111), (1, 25)]);
    let (key, crystals) = (
        "item/key/giantlands_01",
        "item/crafting/gl_sundercharge_crystal",
    );
    counts("cache", &got, key, &[(0, 99), (1, 37)]);
    counts("cache", &got, crystals, &[(0, 120), (1, 13), (2, 3)]);
    holds(
        "flux",
        &got,
        |share| count(share, "item/fluxrock_01") > 0,
        [8, 92],
    );
}

/// A small chest at Uber 12: in the Cursed Skylands, a world with a gem box of its own, and in Long Shade.
#[test]
fn uber_12_small_chests_give_the_seen_shares() {
    let sky = shares(&SMALL, (5.0, 15, Some("skylands")));
    counts("sky", &sky, VAULT, &[(4, 469), (5, 199), (6, 33), (7, 2)]);
    counts("sky", &sky, "item/lootbox/gems/tier12_yellow", &[(1, 708)]);
    counts(
        "sky",
        &sky,
        "item/lootbox/gems/tier12_generic",
        &[(0, 436), (1, 272)],
    );
    counts("sky", &sky, RUNE, &[(1, 265), (2, 313), (3, 130)]);
    let egg = "item/dragon/egg/atmos_notrade_fragment";
    counts("sky", &sky, egg, &[(0, 470), (1, 125), (2, 73), (3, 40)]);
    holds("sky", &sky, |share| count(share, CRYSTAL) > 0, [0, 708]);
    let shade = shares(&SMALL, (5.0, 15, None));
    counts("shade", &shade, RUNE, &[(2, 59), (3, 48), (4, 38)]);
    counts(
        "shade",
        &shade,
        "item/lootbox/gems/tier12_generic",
        &[(0, 42), (1, 81), (2, 22)],
    );
    holds(
        "shade",
        &shade,
        |share| count(share, CRYSTAL) > 0,
        [60, 146],
    );
    for (item, seen) in [
        ("item/fluxrock_01", [41, 342]),
        ("item/fluxrock_02", [23, 342]),
    ] {
        holds(item, &shade, |share| count(share, item) > 0, seen);
    }
    holds(
        "adventure boxes",
        &shade,
        |share| count(share, BOXES) > 0,
        [157, 2_016],
    );
}

/// The large chests, and the small ones of the lower levels.
#[test]
fn large_and_low_chests_give_the_seen_shares() {
    let shade = shares(&LARGE, (10.0, 15, None));
    counts("large", &shade, VAULT, &[(4, 21), (5, 18)]);
    counts("large", &shade, GLIM, &[(7, 7)]);
    let sea = shares(&LARGE, (10.0, 7, Some("drowned")));
    counts("sea", &sea, "item/lootbox/gems/tier4_blue", &[(2, 8)]);
    counts(
        "sea",
        &sea,
        "item/lootbox/gems/tier4_generic",
        &[(0, 2), (1, 6)],
    );
    counts("sea", &sea, DELVE, &[(7, 70), (8, 80), (9, 70), (11, 70)]);
    holds(
        "large",
        &shade,
        |share| count(share, "item/fluxrock_01") > 0,
        [11, 35],
    );
    let low = shares(&SMALL, (5.0, 2, None));
    counts("low", &low, VAULT, &[(0, 21)]);
    counts("low", &low, "item/lootbox/gems/", &[(0, 21)]);
    let six = shares(&SMALL, (5.0, 6, None));
    counts("six", &six, VAULT, &[(1, 58), (2, 18)]);
    counts(
        "six",
        &six,
        "item/lootbox/gems/tier3_generic",
        &[(0, 18), (1, 15), (2, 5)],
    );
    // Snowfest's Present Dungeons: 44 gem boxes in 43 shares, by a roll of their own beside the large chest's two.
    let present: Vec<&str> = (LARGE.into_iter())
        .chain(["snowfest_tree_dungeon"])
        .collect();
    let present = shares(&present, (5.0, 6, None));
    let boxes = present
        .iter()
        .map(|share| count(share, "item/lootbox/gems/"));
    let mean = f64::from(boxes.sum::<u32>()) / ROLLS as f64;
    assert!((mean - 44.0 / 43.0).abs() < 0.1, "{mean}");
}

/// The five-star bosses' egg fragment: 59 of the 1,050 looters that 419 with Glim tell of, one or three each.
#[test]
fn five_star_bosses_give_the_seen_fragments() {
    let got = shares(&["phoenixmote_boss"], (1.0, 13, None));
    let fragment = "item/dragon/egg/dragon_stainedglass_fragment_notrade";
    counts("boss", &got, fragment, &[(0, 991), (1, 49), (3, 10)]);
    let three = got.iter().any(|share| count(share, fragment) == 3);
    assert!(three && got.iter().all(|share| count(share, fragment) != 2));
}

/// Creatures by their prefabs' factors: a skeleton of the open ground, a delve's, one without smallcubits, and a
/// skeleton that is a world boss.
#[test]
fn creatures_give_the_seen_shares() {
    let skeleton = [
        "raredrop",
        "commondrop_npc",
        "smallcubits",
        "skeleton",
        "skeltrophy",
    ];
    let open = shares(&skeleton, (1.0, 15, None));
    holds("Glim", &open, |share| count(share, GLIM) > 0, [281, 736]);
    holds(
        "bones",
        &open,
        |share| count(share, "item/crafting/bones") > 0,
        [67, 434],
    );
    holds(
        "bombs",
        &open,
        |share| count(share, "item/bomb") > 0,
        [32, 4_862],
    );
    holds("boxes", &open, |share| count(share, BOXES) > 0, [43, 4_880]);
    holds(
        "trophies",
        &open,
        |share| count(share, "placeable/deco/") > 0,
        [23, 3_377],
    );
    holds(
        "vaults",
        &open,
        |share| count(share, "item/lootbox/g") > 0,
        [0, 7_900],
    );
    let delve = shares(&skeleton, (0.25, 15, None));
    holds(
        "a delve's Glim",
        &delve,
        |share| count(share, GLIM) > 0,
        [42, 471],
    );
    let plain = shares(&["raredrop", "commondrop_npc"], (1.0, 13, None));
    holds(
        "plain Glim",
        &plain,
        |share| count(share, GLIM) > 0,
        [93, 1_413],
    );
    let boss: Vec<&str> = skeleton
        .into_iter()
        .chain(["worldboss", "smallchest", "lairchest"])
        .collect();
    let boss = shares(&boss, (5.0, 15, Some("skylands")));
    counts("a boss", &boss, GLIM, &[(4, 88), (5, 52)]);
    holds(
        "a boss's bones",
        &boss,
        |share| count(share, "item/crafting/bones") > 0,
        [19, 28],
    );
    let mana = "item/unlocker/mysticism/mana_expansion";
    counts("a boss", &boss, mana, &[(2, 88), (3, 75), (4, 24)]);
    counts(
        "a boss",
        &boss,
        "item/lootbox/gems/tier12_yellow",
        &[(1, 30)],
    );
}

/// Astral Echoes follow a player's rest: 9.8 % at the first chest, some 2 % while farming one each six seconds, never
/// a 20 within 200 seconds of the last.
#[test]
fn astral_echoes_follow_rest() {
    const ECHOES: &str = "item/currency/progression/progression_essence";
    let (content, _) = content();
    let tags = ["astralechoesdrop", "astralechoesdroplong"].map(str::to_owned);
    let began = Instant::now();
    let (mut first, mut later) = (0, 0);
    const PLAYERS: u64 = 400;
    const CHESTS: u64 = 300;
    for player in 0..PLAYERS {
        let mut tired = Tired::new();
        let mut last = None;
        for chest in 0..CHESTS {
            let now = began + Duration::from_secs(6 * chest);
            let at = RollAt {
                tired: Some((&tired, now)),
                ..RollAt::new(0, 13)
            };
            let drawn = LootTags::builtin().roll(&tags, at, mix(player << 32 | chest), &content);
            tired.extend(drawn.tired);
            let counts: Vec<u32> = drawn.items.iter().map(|stack| stack.count).collect();
            assert!(drawn.items.iter().all(|stack| stack.prefab == ECHOES));
            if counts.iter().any(|count| [20, 25].contains(count)) {
                let rested = last.is_none_or(|last| now - last >= Duration::from_secs(200));
                assert!(rested, "two finds within 200 seconds");
                last = Some(now);
            }
            let found = u64::from(!counts.is_empty());
            *(if chest == 0 { &mut first } else { &mut later }) += found;
        }
    }
    let first = first as f64 / PLAYERS as f64;
    let later = later as f64 / (PLAYERS * (CHESTS - 1)) as f64;
    assert!((0.08..0.19).contains(&first), "{first}");
    assert!((0.012..0.028).contains(&later), "{later}");
}

/// A dropped piece's rarity by the drawn ones seen, and Magic Find's steps by the 34,900 pieces.
#[test]
fn pieces_have_the_seen_rarities() {
    let (content, _) = content();
    let rules = &content.data.loot().gear;
    let kind = libretrv_store::WorldKind::Adventure;
    let mut drawn: BTreeMap<i64, u32> = BTreeMap::new();
    for seed in 0..ROLLS {
        let mut dice = crate::gear::Dice(mix(seed));
        *drawn
            .entry(rules.rarity_at(kind, 15, &mut dice).unwrap())
            .or_default() += 1;
    }
    let share = |rarity| f64::from(drawn[&rarity]) / ROLLS as f64;
    for (rarity, seen) in [
        (item_rarity::LEGENDARY, 0.343),
        (item_rarity::RELIC, 0.353),
        (item_rarity::RESPLENDENT, 0.172),
        (item_rarity::SHADOW1, 0.071),
    ] {
        assert!(
            (share(rarity) - seen).abs() < 0.015,
            "{rarity}: {}",
            share(rarity)
        );
    }
    assert!((0..=15).all(|zone| rules.most_at(zone) == item_rarity::STELLAR3));
    let find = &content.data.tuning().loot.magic_find;
    for (magic_find, seen) in [
        (1_010.0, 0.285),
        (1_966.0, 0.400),
        (3_355.0, 0.541),
        (7_087.0, 0.703),
        (23_229.0, 0.887),
    ] {
        let ours = find.chance(magic_find);
        assert!(
            (ours - seen).abs() < 0.04,
            "{magic_find}: {ours}, seen {seen}"
        );
    }
    assert!(find.chance(-5.0) == 0.0);
}

/// A Crystal piece has no stars and is one its finder wears.
#[test]
fn crystal_pieces_have_no_stars() {
    let got = shares(&["lairchest"], (5.0, 15, None));
    let pieces = got
        .iter()
        .flatten()
        .filter(|s| s.prefab.starts_with(CRYSTAL));
    for piece in pieces {
        let ItemData::Gear(gear) = &piece.data else {
            panic!("{piece:?} is no gear");
        };
        assert!(gear.level == 0 && gear.rarity >= item_rarity::CRYSTAL1);
        assert!(piece.prefab.contains("helm"), "a knight wears no bow");
    }
}
