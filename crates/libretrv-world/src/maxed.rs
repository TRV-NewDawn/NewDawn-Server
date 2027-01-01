//! A full set of the highest gear and gems, an admin's gift (`claims.grant_all`): a hat, a face,
//! the class's weapon, a ring and twelve gems at their highest level, each stat at the top of its
//! range and the gems' boosts where a damage build has them.

use libretrv_content::tables::{Appearance, ItemDef, item_rarity, item_type};
use serde::{Deserialize, Serialize};

use crate::content::WorldContent;
use crate::gear::stat_kind::{
    ATTACK_SPEED, CRITICAL_DAMAGE, CRITICAL_HIT, LIGHT, MAGIC_DAMAGE, MAXIMUM_HEALTH_PERCENT,
    PHYSICAL_DAMAGE,
};
use crate::gear::{self, GivenStat, LEVEL_MAX, PieceSpec, StatKind};
use crate::gems::{self, GemElement, GemName, GemSpec};
use crate::inventory::{GemRoll, ItemData};
use crate::loot::ItemStack;
use crate::lootbox::{GemRow, gems as gems_of, retired};
use crate::sockets::ALL_CLASSES;

/// The rarity word of the set's gems.
const GEMS: &str = "Mystic";
/// The gear's rarity: the highest whose official values are known (data/gear_values.yaml).
const GEAR: i64 = item_rarity::MYSTIC1;
/// The plain gems of each element, beside its empowered one.
const PLAIN: usize = 2;
/// The boosts of the six plain gems that are not cosmic which go to damage, one a gem; the others
/// go to critical damage. With the empowered gems' all on damage it is the build 9/0/2/16.
const PLAIN_ON_DAMAGE: usize = 2;
/// The boosts of a gem at its highest level.
const BOOSTS: usize = 3;

/// The damage a set is made for. The first sets given are stored without `tuned`, and give the
/// same as the later ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetDamage {
    /// Physical.
    #[serde(alias = "physical")]
    TunedPhysical,
    /// Magic.
    #[serde(alias = "magic")]
    TunedMagic,
}

impl SetDamage {
    /// The damage stat.
    #[must_use]
    pub fn stat(self) -> StatKind {
        match self {
            Self::TunedPhysical => PHYSICAL_DAMAGE,
            Self::TunedMagic => MAGIC_DAMAGE,
        }
    }
}

/// The class a set is made for.
#[derive(Debug, Clone, Copy)]
pub struct Wearer<'a> {
    /// Its number on the wire.
    pub class: i64,
    /// Its file stem.
    pub stem: &'a str,
    /// The item types of the weapons it gets, one of each ([`weapons`]).
    pub weapons: &'a [i64],
}

/// The item types of the weapons the class `stem` wields that loot has, in its prefab's order.
#[must_use]
pub fn weapons(content: &WorldContent, stem: &str) -> Vec<i64> {
    let kinds = content
        .class_gear
        .get(stem)
        .map_or(&[][..], |gear| &gear.item_types);
    let armour = [item_type::HAT, item_type::FACE];
    let looted = |kind: i64| gear::loot_pieces(&content.items).any(|def| def.item_type == kind);
    let kinds = kinds.iter().copied();
    kinds
        .filter(|kind| !armour.contains(kind) && looted(*kind))
        .collect()
}

/// The set for `damage` of `wearer`; `None` when the install lacks a part of it.
#[must_use]
pub fn set(
    content: &WorldContent,
    wearer: Wearer<'_>,
    damage: SetDamage,
    seed: u64,
) -> Option<Vec<ItemStack>> {
    let stat = damage.stat();
    let mut seeds = (0_u32..).map(|at| seed.rotate_left(at * 7).wrapping_add(at.into()));
    let mut made = Vec::new();
    let armour = [
        (
            item_type::HAT,
            [CRITICAL_DAMAGE, MAXIMUM_HEALTH_PERCENT, ATTACK_SPEED],
        ),
        (item_type::FACE, [CRITICAL_DAMAGE, stat, ATTACK_SPEED]),
    ];
    let armed = [CRITICAL_DAMAGE, CRITICAL_HIT, ATTACK_SPEED];
    let weapons = wearer.weapons.iter().map(|kind| (*kind, armed));
    for (kind, stats) in armour.into_iter().chain(weapons) {
        let seed = seeds.next()?;
        // The other pieces have stats of their own.
        let loot = gear::loot_pieces(&content.items).filter(|def| {
            let rolled = def.gear.as_ref().is_some_and(|gear| gear.rolls.is_empty());
            def.item_type == kind && def.rarity_override == -1 && rolled
        });
        let def = pick(loot.collect(), seed)?;
        made.push(piece(content, def, &stats, None, seed)?);
    }
    made.push(ring(content, wearer.stem, stat, seeds.next()?)?);
    let mut plain = 0;
    for element in GemElement::ALL {
        let cosmic = element == GemElement::Cosmic;
        let def = empowered(content, element, wearer.class, stat, seeds.next()?)?;
        let boosted = if cosmic { LIGHT } else { stat };
        made.push(gem(content, def, stat, [boosted; BOOSTS], seeds.next()?)?);
        for _ in 0..PLAIN {
            let row = row(element, false);
            let tables = (&*content.items, &content.gem_tiers, retired(content));
            let (def, _) = pick(gems_of(tables, &row, ALL_CLASSES), seeds.next()?)?;
            let mut boosts = [if cosmic { LIGHT } else { CRITICAL_DAMAGE }; BOOSTS];
            if !cosmic {
                if plain < PLAIN_ON_DAMAGE {
                    boosts[0] = stat;
                }
                plain += 1;
            }
            made.push(gem(content, def, stat, boosts, seeds.next()?)?);
        }
    }
    Some(made)
}

fn row(element: GemElement, empowered: bool) -> GemRow {
    GemRow {
        element: Some(element),
        empowered,
        rarity: Some(GEMS.to_owned()),
        tier: None,
        concentrated: false,
    }
}

/// The ability of the empowered gem of `element`; `None` for fire's, the class's own.
fn power(element: GemElement) -> Option<&'static str> {
    match element {
        GemElement::Fire => None,
        // Pyrodisc, Explosive Epilogue and Berserker Battler.
        GemElement::Water => Some("npcdeath_damage_aura"),
        GemElement::Air => Some("npcdeath_explosion"),
        GemElement::Cosmic => Some("battle_frenzy"),
    }
}

/// The set's empowered gem of `element`: that of its [`power`], or for fire one of the class
/// `class`, which rolls the class's damage alone. A class without one of `damage` gets a fire gem
/// of a power the set lacks.
fn empowered(
    content: &WorldContent,
    element: GemElement,
    class: i64,
    damage: StatKind,
    seed: u64,
) -> Option<&ItemDef> {
    let tables = (&*content.items, &content.gem_tiers, retired(content));
    let row = row(element, true);
    let any = || gems_of(tables, &row, ALL_CLASSES).into_iter();
    if let Some(power) = power(element) {
        let named = any().find(|(_, name)| name.ability.as_deref() == Some(power));
        return Some(named?.0);
    }
    let own = gems_of(tables, &row, class).into_iter();
    let own = own.filter(|(def, _)| class != ALL_CLASSES && rolls(content, def, damage));
    let own: Vec<_> = own.collect();
    let gems = if own.is_empty() {
        let held = |name: &GemName| {
            GemElement::ALL
                .iter()
                .any(|element| power(*element).is_some_and(|p| name.ability.as_deref() == Some(p)))
        };
        any().filter(|(_, name)| !held(name)).collect()
    } else {
        own
    };
    Some(pick(gems, seed)?.0)
}

fn pick<T>(from: Vec<T>, seed: u64) -> Option<T> {
    let most = u64::try_from(from.len()).ok().filter(|&most| most > 0)?;
    let at = usize::try_from(seed % most).ok()?;
    from.into_iter().nth(at)
}

/// Whether the gem `def` can roll `stat`.
fn rolls(content: &WorldContent, def: &ItemDef, stat: StatKind) -> bool {
    let own = def.gem.as_ref();
    let tier = own.and_then(|own| content.gem_tiers.get(own.tier));
    own.zip(tier).is_some_and(|(own, tier)| {
        let pool = gems::pool(&own.pool, tier, |_| false);
        pool.iter().any(|(kind, _)| *kind == stat)
    })
}

/// What a window lists of the set for `damage` ([`set`]) before a class takes it, each prefab with
/// its count: all but the weapon and, of the tuned one, the class's gem.
#[must_use]
pub fn shown(content: &WorldContent, damage: SetDamage, seed: u64) -> Option<Vec<(String, u32)>> {
    let wearer = Wearer {
        class: ALL_CLASSES,
        stem: "",
        weapons: &[item_type::WEAPON_MELEE],
    };
    let mut listed: Vec<(String, u32)> = Vec::new();
    for stack in set(content, wearer, damage, seed)? {
        let def = content.items.get(&stack.prefab)?;
        let of_class = GemName::of(&stack.prefab)
            .is_some_and(|name| name.element == GemElement::Fire && name.ability.is_some());
        if def.item_type == item_type::WEAPON_MELEE || of_class {
            continue;
        }
        match listed
            .iter_mut()
            .find(|(prefab, _)| *prefab == stack.prefab)
        {
            Some((_, count)) => *count += 1,
            None => listed.push((stack.prefab, 1)),
        }
    }
    Some(listed)
}

/// A piece of `def` of the rarity [`GEAR`] and the highest level with `stats`, each at the top of
/// its range, looking as `look` or as one of its type's styles.
fn piece(
    content: &WorldContent,
    def: &ItemDef,
    stats: &[StatKind],
    look: Option<Appearance>,
    seed: u64,
) -> Option<ItemStack> {
    let tuning = &content.data.tuning().gear;
    let top = |kind: StatKind| GivenStat {
        kind,
        amount: Some(gear::range(kind, def.item_type, GEAR, LEVEL_MAX, tuning).1),
    };
    let first = gear::primary(def.item_type)?;
    let spec = PieceSpec {
        rarity: Some(GEAR),
        level: Some(LEVEL_MAX),
        stats: [first, LIGHT]
            .iter()
            .chain(stats)
            .map(|kind| top(*kind))
            .collect(),
        look,
        ..PieceSpec::default()
    };
    let looks = content.styles.get(&def.item_type);
    let looks = looks.map_or(&[][..], Vec::as_slice);
    let made = gear::make(def, &spec, looks, seed, tuning);
    let made = made.inspect_err(|error| tracing::warn!(%error, piece = %def.path, "a set's piece"));
    Some(ItemStack::new(def.path.clone(), 1).with_data(ItemData::Gear(made.ok()?)))
}

/// The ring of `damage`, with the look of the Mystic ring of the class `stem` when the game has
/// one, else of a Stellar ring.
fn ring(content: &WorldContent, stem: &str, damage: StatKind, seed: u64) -> Option<ItemStack> {
    let (kind, word) = if damage == MAGIC_DAMAGE {
        (item_type::RING_MAGIC_DAMAGE, "magic")
    } else {
        (item_type::RING_PHYSICAL_DAMAGE, "physical")
    };
    let def = content.items.get(&gear::generated_ring_path(kind)?)?;
    let boxed = format!("item/lootbox/newrings/mystic/mystic_1_{stem}");
    let blueprint = if content.items.get(&boxed).is_some() {
        format!("2026/equipment/equipment_rings_mystic_{stem}_great.blueprint")
    } else {
        format!("equipment/ring/ring_stellar5_{word}.blueprint")
    };
    // The last ring names the game has, the fifth Stellar's.
    let key = |end| {
        let name = item_type::name(kind).unwrap_or_default();
        format!("$prefabs_loot_{name}_20_great_{end}")
    };
    let look = Appearance {
        blueprint,
        name_key: key("name"),
        description_key: key("desc"),
        appearance_type: -1,
        tags: Vec::new(),
        prefab: String::new(),
    };
    piece(content, def, &[CRITICAL_HIT], Some(look), seed)
}

/// The gem `def` at its tier's highest level with `damage`, critical damage and critical hit, a
/// cosmic one with light in place of the last, each at the top of its range. Its boosts go to
/// `boosts`.
fn gem(
    content: &WorldContent,
    def: &ItemDef,
    damage: StatKind,
    boosts: [StatKind; BOOSTS],
    seed: u64,
) -> Option<ItemStack> {
    let own = def.gem.as_ref()?;
    let tier = content.gem_tiers.get(own.tier)?;
    let cosmic = GemName::of(&def.path)?.element == GemElement::Cosmic;
    let last = if cosmic { LIGHT } else { CRITICAL_HIT };
    let spec = GemSpec {
        level: Some(tier.highest_level),
        stats: [damage, CRITICAL_DAMAGE, last]
            .map(|kind| GivenStat { kind, amount: None })
            .into(),
        // The plain cosmic gems' own list lacks light, though their tier has a range of it.
        unchecked: cosmic,
    };
    let made = gems::make(def, own.tier, Some(tier), &spec, seed);
    let made = made.inspect_err(|error| tracing::warn!(%error, gem = %def.path, "a set's gem"));
    let mut made = made.ok()?;
    let mut places = Vec::new();
    for roll in &mut made.rolls {
        let mut at = 0;
        let mut first = true;
        roll.ups.retain(|up| {
            let boost = *up >= 0.0 && !std::mem::take(&mut first);
            if boost {
                places.push(at);
            }
            at += 1;
            !boost
        });
    }
    places.sort_unstable();
    if places.len() != BOOSTS {
        tracing::warn!(gem = %def.path, boosts = places.len(), "a set's gem has other boosts");
        return None;
    }
    for (at, kind) in places.into_iter().zip(boosts) {
        let mut held = made.rolls.iter_mut();
        let roll = held.find(|roll| (roll.stat, roll.op) == (kind.stat, kind.op))?;
        roll.ups.insert(at.min(roll.ups.len()), 1.0);
    }
    for (roll, stat) in made.rolls.iter_mut().zip(&mut made.stats) {
        let mut ups = std::mem::take(&mut roll.ups);
        ups.iter_mut()
            .filter(|up| **up >= 0.0)
            .for_each(|up| *up = 1.0);
        *roll = GemRoll::of(tier.range(roll.stat, roll.op)?, ups);
        stat.amount = roll.value();
    }
    Some(ItemStack::new(def.path.clone(), 1).with_data(ItemData::Gem(made)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first sets given out read as the ones of now.
    #[test]
    fn first_sets_are_read() {
        let read = |stored: &str| serde_json::from_str::<SetDamage>(stored).unwrap();
        assert_eq!(read("\"magic\""), SetDamage::TunedMagic);
        assert_eq!(read("\"physical\""), SetDamage::TunedPhysical);
        assert_eq!(read("\"tuned_magic\""), SetDamage::TunedMagic);
    }

    /// Every class's own tuned set of the install, and the other damage's: the gems asked, their
    /// boosts 9/0/2/16 with the cosmic ones' on light, gear of the known values and a ring.
    #[test]
    fn sets_are_built_for_damage() {
        let Some(root) = std::env::var_os("TRV_INSTALL") else {
            return;
        };
        let install = libretrv_content::Install::open(root).expect("the install opens");
        let content = WorldContent::from_install(&install, "en").expect("its content");
        for damage in [SetDamage::TunedMagic, SetDamage::TunedPhysical] {
            let listed = shown(&content, damage, 7).unwrap();
            println!("{listed:?}");
            assert_eq!(listed.iter().map(|(_, count)| count).sum::<u32>(), 14);
            let mut own = 0;
            for (class, stem) in classes() {
                let weapons = weapons(&content, stem);
                let deals: Vec<_> = weapons.iter().map(|kind| gear::primary(*kind)).collect();
                println!("{stem} wields {weapons:?} {deals:?}");
                assert!(!weapons.is_empty(), "{stem}");
                assert!(deals.iter().all(|stat| *stat == deals[0]), "{stem}");
                let wearer = Wearer {
                    class,
                    stem,
                    weapons: &weapons,
                };
                let made = set(&content, wearer, damage, 0x51ED * class.cast_unsigned() + 7);
                let made = made.unwrap_or_else(|| panic!("{stem} {damage:?}"));
                assert_eq!(made.len(), 15 + weapons.len(), "{stem}");
                let stat = damage.stat();
                let (mut big, mut small, mut light) = ([0; 2], [0; 2], 0);
                let mut powers = Vec::new();
                for stack in &made {
                    let gem = match &stack.data {
                        ItemData::Gear(piece) => {
                            assert_eq!((piece.rarity, piece.level), (GEAR, LEVEL_MAX));
                            if class == 0 {
                                let stats = piece.stats.iter();
                                let stats: Vec<_> =
                                    stats.map(|s| (s.stat, s.op, s.amount)).collect();
                                let look = piece.look.as_ref().map(|look| &look.blueprint);
                                println!("{damage:?} {} {look:?} {stats:?}", stack.prefab);
                                if let Some(look) = look {
                                    let path = format!("blueprints/{look}");
                                    assert!(install.entry(&path).is_some(), "{path}");
                                }
                            }
                            continue;
                        }
                        ItemData::Gem(gem) => gem,
                        other => panic!("{other:?}"),
                    };
                    let name = GemName::of(&stack.prefab).unwrap();
                    let boosts = |kind: StatKind| {
                        let roll = gem.roll(kind.stat, kind.op);
                        roll.map_or(0, |roll| roll.fractions() - 1)
                    };
                    let held = |kind: StatKind| gem.roll(kind.stat, kind.op).is_some();
                    assert_eq!(gem.stats.len(), 3, "{}", stack.prefab);
                    assert!(held(stat) && held(CRITICAL_DAMAGE), "{}", stack.prefab);
                    let cosmic = name.element == GemElement::Cosmic;
                    assert_eq!((held(LIGHT), held(CRITICAL_HIT)), (cosmic, !cosmic));
                    if cosmic {
                        light += boosts(LIGHT);
                    } else {
                        let sums = if name.ability.is_some() {
                            &mut big
                        } else {
                            &mut small
                        };
                        sums[0] += boosts(stat);
                        sums[1] += boosts(CRITICAL_DAMAGE);
                    }
                    if class == 0 {
                        let amounts: Vec<_> =
                            gem.stats.iter().map(|s| (s.stat, s.amount)).collect();
                        println!("{damage:?} {} {} {amounts:?}", stack.prefab, gem.level);
                    }
                    if let Some(power) = name.ability {
                        let bound = content.items.get(&stack.prefab).unwrap().gem.as_ref();
                        own += usize::from(bound.is_some_and(|gem| gem.class == class));
                        powers.push((name.element, power));
                    }
                }
                assert_eq!((big, small, light), ([9, 0], [2, 16], 9), "{stem}");
                for (element, power) in &powers {
                    let asked = super::power(*element);
                    assert!(asked.is_none_or(|asked| asked == power), "{stem} {power}");
                }
                println!("{damage:?} {stem} {}", powers[0].1);
            }
            println!("{damage:?}: {own} classes have a fire gem of it");
            assert!(own > 0);
        }
    }

    fn classes() -> impl Iterator<Item = (i64, &'static str)> {
        [
            "knight",
            "gunslinger",
            "faetrickster",
            "dracolyte",
            "neonninja",
            "candybarbarian",
            "icemage",
            "shadowhunter",
            "piratelord",
            "adventurer",
            "tombraiser",
            "lunarlancer",
            "spirittank",
            "chloromancer",
            "dinotamer",
            "crimefighter",
            "bard",
            "solarion",
        ]
        .into_iter()
        .zip(0..)
        .map(|(stem, class)| (class, stem))
    }
}
