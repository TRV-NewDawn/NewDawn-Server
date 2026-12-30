//! The sets as first given: what a claim of them still gives until the tuned ones replace them.

use std::collections::BTreeSet;

use libretrv_content::tables::{ItemDef, item_type};

use crate::content::WorldContent;
use crate::gear::stat_kind::{
    ATTACK_SPEED, CRITICAL_DAMAGE, CRITICAL_HIT, LIGHT, MAXIMUM_HEALTH_PERCENT,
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

/// The set for `damage` of the class `class`, whose weapons are of `weapon_type`; `None` when the
/// install lacks a part of it.
#[must_use]
pub(super) fn set(
    content: &WorldContent,
    (class, weapon_type): (i64, i64),
    damage: StatKind,
    seed: u64,
) -> Option<Vec<ItemStack>> {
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

pub(super) fn pick<T>(from: Vec<T>, seed: u64) -> Option<T> {
    let most = u64::try_from(from.len()).ok().filter(|&most| most > 0)?;
    let at = usize::try_from(seed % most).ok()?;
    from.into_iter().nth(at)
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
