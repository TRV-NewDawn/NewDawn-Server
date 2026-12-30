//! A full set of the highest gear and gems, an admin's gift (`claims.grant_all`): a hat, a face,
//! the class's weapon and twelve gems at their highest level, each stat at the top of its range.

use std::collections::BTreeSet;

use libretrv_content::tables::{ItemDef, item_type};
use serde::{Deserialize, Serialize};

use crate::content::WorldContent;
use crate::gear::stat_kind::{
    ATTACK_SPEED, CRITICAL_DAMAGE, CRITICAL_HIT, LIGHT, MAGIC_DAMAGE, MAXIMUM_HEALTH_PERCENT,
    PHYSICAL_DAMAGE,
};
use crate::gear::{self, GivenStat, LEVEL_MAX, PieceSpec, RARITY_MAX, StatKind};
use crate::gems::{self, GemElement, GemName, GemSpec};
use crate::inventory::ItemData;
use crate::loot::ItemStack;
use crate::lootbox::{GemRow, gems as gems_of};
use crate::sockets::ALL_CLASSES;

/// The rarity word of the set's gems.
const GEMS: &str = "Mystic";
/// The plain gems of each element, beside its empowered one.
const PLAIN: usize = 2;

/// The damage a set is made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetDamage {
    Physical,
    Magic,
}

/// The set for `damage` of the class `class`, whose weapons are of `weapon_type`; `None` when the
/// install lacks a part of it.
#[must_use]
pub fn set(
    content: &WorldContent,
    (class, weapon_type): (i64, i64),
    damage: SetDamage,
    seed: u64,
) -> Option<Vec<ItemStack>> {
    let damage = match damage {
        SetDamage::Physical => PHYSICAL_DAMAGE,
        SetDamage::Magic => MAGIC_DAMAGE,
    };
    let mut made = Vec::new();
    let mut seeds = (0_u32..).map(|at| seed.rotate_left(at * 7).wrapping_add(at.into()));
    let pieces = [
        (
            item_type::HAT,
            [CRITICAL_DAMAGE, MAXIMUM_HEALTH_PERCENT, ATTACK_SPEED],
        ),
        (item_type::FACE, [CRITICAL_DAMAGE, damage, ATTACK_SPEED]),
        (weapon_type, [CRITICAL_DAMAGE, CRITICAL_HIT, ATTACK_SPEED]),
    ];
    for (kind, stats) in pieces {
        let seed = seeds.next()?;
        // The other pieces have stats of their own.
        let loot = gear::loot_pieces(&content.items).filter(|def| {
            let rolled = def.gear.as_ref().is_some_and(|gear| gear.rolls.is_empty());
            def.item_type == kind && def.rarity_override == -1 && rolled
        });
        let def = pick(loot.collect(), seed)?;
        made.push(piece(content, def, &stats, seed)?);
    }
    let row = |element, empowered| GemRow {
        element: Some(element),
        empowered,
        rarity: Some(GEMS.to_owned()),
        tier: None,
        concentrated: false,
    };
    let tables = (&*content.items, &content.gem_tiers);
    let rolls = |gem: &(&ItemDef, GemName), damage| {
        let own = gem.0.gem.as_ref();
        let tier = own.and_then(|own| content.gem_tiers.get(own.tier));
        let pool = own.zip(tier);
        let pool = pool.map(|(own, tier)| gems::pool(&own.pool, tier, |_| false));
        pool.is_some_and(|pool| pool.iter().any(|(kind, _)| *kind == damage))
    };
    // One of the class's own gems, which roll its damage alone; a second would have the same power.
    let own = (GemElement::ALL.into_iter())
        .flat_map(|element| gems_of(tables, &row(element, true), class))
        .filter(|gem| class != ALL_CLASSES && rolls(gem, damage));
    let own = pick(own.collect(), seeds.next()?);
    let mut powers = BTreeSet::new();
    powers.extend(own.as_ref().and_then(|(_, name)| name.ability.clone()));
    for element in GemElement::ALL {
        let mine = own.clone().filter(|(_, name)| name.element == element);
        let seed = seeds.next()?;
        let big = mine.or_else(|| {
            let any = gems_of(tables, &row(element, true), ALL_CLASSES).into_iter();
            let any = any.filter(|gem| {
                let power = gem.1.ability.as_ref();
                rolls(gem, damage) && power.is_none_or(|power| !powers.contains(power))
            });
            pick(any.collect(), seed)
        });
        let (def, name) = big?;
        powers.extend(name.ability);
        made.push(gem(content, def, damage, seed)?);
        for _ in 0..PLAIN {
            let seed = seeds.next()?;
            let (def, _) = pick(gems_of(tables, &row(element, false), ALL_CLASSES), seed)?;
            made.push(gem(content, def, damage, seed)?);
        }
    }
    Some(made)
}

fn pick<T>(from: Vec<T>, seed: u64) -> Option<T> {
    let most = u64::try_from(from.len()).ok().filter(|&most| most > 0)?;
    let at = usize::try_from(seed % most).ok()?;
    from.into_iter().nth(at)
}

/// What a window lists of the set for `damage` ([`set`]) before a class takes it: all but the weapon,
/// each prefab with its count.
#[must_use]
pub fn shown(content: &WorldContent, damage: SetDamage, seed: u64) -> Option<Vec<(String, u32)>> {
    let made = set(
        content,
        (ALL_CLASSES, item_type::WEAPON_MELEE),
        damage,
        seed,
    )?;
    let mut listed: Vec<(String, u32)> = Vec::new();
    for stack in made {
        let def = content.items.get(&stack.prefab)?;
        if def.item_type == item_type::WEAPON_MELEE {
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

/// A piece of `def` of the highest rarity and level with `stats`, each at the top of its range.
fn piece(
    content: &WorldContent,
    def: &ItemDef,
    stats: &[StatKind],
    seed: u64,
) -> Option<ItemStack> {
    let tuning = &content.data.tuning().gear;
    let top = |kind: StatKind| GivenStat {
        kind,
        amount: Some(gear::range(kind, def.item_type, RARITY_MAX, LEVEL_MAX, tuning).1),
    };
    let first = gear::primary(def.item_type)?;
    let spec = PieceSpec {
        rarity: Some(RARITY_MAX),
        level: Some(LEVEL_MAX),
        stats: [first, LIGHT]
            .iter()
            .chain(stats)
            .map(|kind| top(*kind))
            .collect(),
        ..PieceSpec::default()
    };
    let looks = content.styles.get(&def.item_type);
    let looks = looks.map_or(&[][..], Vec::as_slice);
    let made = gear::make(def, &spec, looks, seed, tuning);
    let made = made.inspect_err(|error| tracing::warn!(%error, piece = %def.path, "a set's piece"));
    Some(ItemStack::new(def.path.clone(), 1).with_data(ItemData::Gear(made.ok()?)))
}

/// The gem `def` at its tier's highest level with `damage` and the critical stats, as far as it
/// rolls them, each at the top of its range.
fn gem(content: &WorldContent, def: &ItemDef, damage: StatKind, seed: u64) -> Option<ItemStack> {
    let own = def.gem.as_ref()?;
    let tier = content.gem_tiers.get(own.tier)?;
    let pool = gems::pool(&own.pool, tier, |_| false);
    let most = usize::try_from(tier.stat_count).ok()?;
    let stats = [LIGHT, damage, CRITICAL_DAMAGE, CRITICAL_HIT].into_iter();
    let stats = stats.filter(|stat| pool.iter().any(|(kind, _)| kind == stat));
    let spec = GemSpec {
        level: Some(tier.highest_level),
        stats: stats
            .take(most)
            .map(|kind| GivenStat { kind, amount: None })
            .collect(),
        ..GemSpec::default()
    };
    let made = gems::make(def, own.tier, Some(tier), &spec, seed);
    let made = made.inspect_err(|error| tracing::warn!(%error, gem = %def.path, "a set's gem"));
    let mut made = made.ok()?;
    for (roll, stat) in made.rolls.iter_mut().zip(&mut made.stats) {
        roll.ups
            .iter_mut()
            .filter(|up| **up >= 0.0)
            .for_each(|up| *up = 1.0);
        stat.amount = roll.value();
    }
    Some(ItemStack::new(def.path.clone(), 1).with_data(ItemData::Gem(made)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every class's two sets of the install: whole, at the highest level, of one damage alone.
    #[test]
    fn sets_are_whole() {
        let Some(root) = std::env::var_os("TRV_INSTALL") else {
            return;
        };
        let install = libretrv_content::Install::open(root).expect("the install opens");
        let content = WorldContent::from_install(&install, "en").expect("its content");
        let armour = [item_type::HAT, item_type::FACE];
        let weapons: BTreeSet<i64> = gear::loot_pieces(&content.items)
            .map(|def| def.item_type)
            .filter(|kind| !armour.contains(kind))
            .collect();
        assert!(!weapons.is_empty());
        assert!(shown(&content, SetDamage::Magic, 7).unwrap().len() >= 10);
        let mut own_gems = BTreeSet::new();
        for class in 0..20 {
            for &weapon in &weapons {
                for damage in [SetDamage::Physical, SetDamage::Magic] {
                    let made = set(
                        &content,
                        (class, weapon),
                        damage,
                        0x51ED * class.cast_unsigned() + 7,
                    );
                    let made = made.unwrap_or_else(|| panic!("{class} {weapon} {damage:?}"));
                    assert_eq!(made.len(), 15);
                    let (damage_stat, other) = match damage {
                        SetDamage::Physical => (PHYSICAL_DAMAGE, MAGIC_DAMAGE),
                        SetDamage::Magic => (MAGIC_DAMAGE, PHYSICAL_DAMAGE),
                    };
                    let powers: BTreeSet<_> = (made.iter())
                        .filter_map(|stack| GemName::of(&stack.prefab)?.ability)
                        .collect();
                    assert_eq!(powers.len(), 4, "{class}: {powers:?}");
                    let bound = made.iter().filter(|stack| {
                        let def = content.items.get(&stack.prefab).unwrap();
                        def.gem.as_ref().is_some_and(|gem| gem.class == class)
                    });
                    own_gems.insert((class, bound.count()));
                    for stack in &made {
                        let (level, stats) = match &stack.data {
                            ItemData::Gear(data) => (data.level, &data.stats),
                            ItemData::Gem(data) => (data.level, &data.stats),
                            other => panic!("{other:?}"),
                        };
                        if class == 0 && weapon == *weapons.first().unwrap() {
                            let stats: Vec<_> = (stats.iter())
                                .map(|s| {
                                    let kind = StatKind {
                                        stat: s.stat,
                                        op: s.op,
                                    };
                                    format!("{kind} {}", s.amount)
                                })
                                .collect();
                            println!("{damage:?} {} {level} {}", stack.prefab, stats.join(", "));
                        }
                        let held = |kind: StatKind| {
                            stats.iter().any(|s| (s.stat, s.op) == (kind.stat, kind.op))
                        };
                        if matches!(stack.data, ItemData::Gem(_)) {
                            assert!(held(damage_stat), "{}", stack.prefab);
                            assert!(!held(other), "{}", stack.prefab);
                            assert_eq!(stats.len(), 3, "{}", stack.prefab);
                        }
                        assert!(held(CRITICAL_DAMAGE), "{}", stack.prefab);
                    }
                }
            }
        }
        println!("own gems {own_gems:?}");
        assert!(own_gems.iter().all(|(_, count)| *count <= 1));
    }
}
