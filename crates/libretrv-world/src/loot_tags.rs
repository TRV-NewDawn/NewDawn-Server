//! What a loot item's tags hold (data/loot_tags.yaml).

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;

use crate::content::WorldContent;
use crate::data::DataError;
use crate::gear::Wearer;
use crate::loot::ItemStack;
use crate::worldgen::mix;
use crate::worlds::{Biome, WorldKey, ZoneLevel};

/// One roll of a tag.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Roll {
    /// The difficulty it holds at alone, by its index; any when left out.
    #[serde(default)]
    pub difficulty: Option<usize>,
    /// The lowest and highest zone level it holds at; any when left out.
    #[serde(default)]
    pub zones: Option<[u8; 2]>,
    /// The biomes it holds in alone, a dungeon chest's or a mob's ground's ([`RollAt::biome`]);
    /// any when left out.
    #[serde(default)]
    pub biomes: Vec<Biome>,
    /// The world loot table it is a row of (`LootTable_World_Curselands`): it holds alone in a
    /// world whose scenario lists the table (WORLD_DATA scenario f1, an adventure2 file's
    /// `scenario.loot`; [`RollAt::world`]); any world when left out.
    #[serde(default)]
    pub table: Option<String>,
    /// Its chance in percent.
    #[serde(default = "always")]
    pub chance: f32,
    /// The rarities its loot piece lies between; no piece when left out.
    #[serde(default, deserialize_with = "crate::data::rarities")]
    pub gear: Vec<i64>,
    /// Its items, each with the counts it lies between.
    #[serde(default)]
    pub items: BTreeMap<String, [u32; 2]>,
    /// Whether it gives one of its items alone, each as likely, in place of them all.
    #[serde(default)]
    pub one: bool,
    /// The step its items' counts go up by from their low (1 when left out).
    #[serde(default = "one")]
    pub step: u32,
    /// The odds of each of its items' counts from their low, a step at a time; each as likely
    /// when left out.
    #[serde(default)]
    pub odds: Vec<u32>,
    /// The counts of the zone level's gem box it lies between (loot.yaml `gem_boxes`); none when
    /// left out.
    #[serde(default)]
    pub gem_box: Option<[u32; 2]>,
    /// Whether its gem box is a prime world's, any of the three alike, in place of the world's own.
    #[serde(default)]
    pub prime: bool,
    /// The weights of the rarities of one gem bound to its finder's active class: Stellar, Crystal
    /// and Mystic, as no other gem is bound to a class; none when left out.
    #[serde(default)]
    pub class_gem: BTreeMap<String, u32>,
    /// What its finder is told when it hits; nothing when left out.
    #[serde(default)]
    pub found: Option<Found>,
    /// The game weekdays it holds on alone, Monday 0 ([`crate::crafting::weekday`]); any when
    /// left out.
    #[serde(default)]
    pub days: Vec<u8>,
    /// The most times a player finds it a game day, and a Patron's, counted by its first item;
    /// no most when left out. It holds only where its finder's day is counted
    /// ([`RollAt::finds`]).
    #[serde(default)]
    pub daily: Option<[u32; 2]>,
}

impl Roll {
    /// Its first fault. Faults are zones past the highest zone level, a gear row of other than
    /// two rarities, and zones, rarities or counts whose low is above their high. So are a step
    /// of 0 or one that does not reach an item's high from its low, odds of more or fewer counts
    /// than an item has, and a day past Sunday (6).
    /// So are one of fewer than two items, a daily most with no item to count it by and a table no built-in world lists.
    #[must_use]
    pub fn fault(&self) -> Option<String> {
        if let Some(table) = &self.table
            && !WorldKey::all().any(|key| key.file().scenario.loot.contains(table))
        {
            return Some(format!("no world lists the table {table}"));
        }
        if let Some(day) = self.days.iter().find(|&&day| day > 6) {
            return Some(format!("day {day} is past Sunday (6)"));
        }
        if self.daily.is_some() && self.items.is_empty() {
            return Some("a daily most with no item to count it by".to_owned());
        }
        if self.one && self.items.len() < 2 {
            return Some("one of fewer than two items".to_owned());
        }
        let max = ZoneLevel::MAX.get();
        let step = self.step;
        let off_step = (self.items.iter()).find(|(_, [low, high])| {
            step == 0 || high.checked_sub(*low).is_some_and(|span| span % step != 0)
        });
        if let Some((item, [low, high])) = off_step {
            return Some(format!("{item}: a step of {step} from {low} misses {high}"));
        }
        let odds = self.odds.len();
        let mut spans = self
            .items
            .values()
            .map(|[low, high]| high.saturating_sub(*low) / step);
        if odds > 0 && (self.odds.iter().all(|&o| o == 0) || spans.any(|s| s as usize + 1 != odds))
        {
            return Some(format!("{odds} odds are not one for each count"));
        }
        if let Some([low, high]) = self.zones
            && high > max
        {
            return Some(format!("zones {low} to {high} go past {max}"));
        }
        let gear = match self.gear[..] {
            [] => None,
            [low, high] => Some(("gear", [low, high])),
            _ => return Some(format!("gear names {} rarities, not two", self.gear.len())),
        };
        let zones = self.zones.map(|zones| ("zones", zones.map(i64::from)));
        let items =
            (self.items.iter()).map(|(item, counts)| (item.as_str(), counts.map(i64::from)));
        let gem_box = self
            .gem_box
            .map(|counts| ("gem_box", counts.map(i64::from)));
        let mut spans = zones.into_iter().chain(gear).chain(items).chain(gem_box);
        let backwards = spans.find(|(_, [low, high])| low > high);
        backwards.map(|(what, [low, high])| format!("{what}: {low} is above {high}"))
    }
}

/// What a find tells its finder's own client, which plays the particles and the sound and shows
/// the text ([`crate::WorldEvent::ItemFound`]).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Found {
    /// The particles' file.
    pub particles: String,
    /// The sound's event.
    pub sound: String,
    /// The text's key.
    pub text: String,
}

/// Where loot fell, which a Daily Bonus row may name ([`Boost::from`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// A dead mob's.
    Kill,
    /// A broken dungeon or lair chest's.
    Chest,
    /// A Shadow Tower vault's.
    Vault,
    /// A Shadow Tower wave's.
    Wave,
    /// A broken ore's: its own item and its rolls.
    Ore,
    /// A broken plant's, or a garden plot's or a wild plant's harvest.
    Plant,
    /// A delve coin's (crate::delves::coins).
    Coin,
}

/// What a [`Boost`] multiplies.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoostOn {
    /// A roll's chance, its part past 100 % the roll's counts.
    #[default]
    Chance,
    /// A roll's counts alone.
    Count,
}

/// A row of a Daily Bonus loot table (loot.yaml `daily_bonus`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Boost {
    /// The items it boosts, each a path or the start of paths; any item when left out.
    #[serde(default)]
    pub items: Vec<String>,
    /// The sources it holds on; any of [`Source`] when left out.
    #[serde(default)]
    pub from: Vec<Source>,
    /// What it multiplies.
    #[serde(default)]
    pub on: BoostOn,
    /// Its factor, 1 or more.
    pub factor: f32,
}

impl Boost {
    /// Whether it boosts `item`.
    fn names(&self, item: &str) -> bool {
        self.items.is_empty()
            || self
                .items
                .iter()
                .any(|start| item.starts_with(start.as_str()))
    }
}

/// loot.yaml's `daily_bonus`: the rows of the weekday Daily Bonus's loot tables.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DailyLoot {
    /// A Patron's factor of a row of factor `f` is `1 + (f - 1) * patron`.
    pub patron: f32,
    /// Each table's rows by its name, as the install's `dailybonus` names the tables.
    pub tables: BTreeMap<String, Vec<Boost>>,
}

impl DailyLoot {
    /// Its first fault: a factor under 1 or a Patron's multiplier under 1.
    pub(crate) fn fault(&self) -> Option<String> {
        if self.patron < 1.0 {
            return Some(format!("daily_bonus.patron {} is under 1", self.patron));
        }
        let rows = self
            .tables
            .iter()
            .flat_map(|(table, rows)| rows.iter().map(move |row| (table, row)));
        let mut low = rows.filter(|(_, row)| row.factor < 1.0);
        let low = low.next();
        low.map(|(table, row)| {
            format!("daily_bonus.{table}: a factor of {} is under 1", row.factor)
        })
    }

    /// The rows on for loot of `source` on the weekdays `days` (a bit each, Monday's the lowest),
    /// the days' tables named by `days_tables`, with the factor of each, a Patron's for `patron`.
    fn on(
        &self,
        days_tables: &libretrv_content::tables::DailyBonuses,
        (days, source, patron): (u8, Source, bool),
    ) -> Vec<(&Boost, f32)> {
        let weekdays = (0..7_i64).filter(|day| (days >> day) & 1 == 1);
        let names = weekdays.flat_map(|day| days_tables.tables_on(day));
        let rows = names.filter_map(|name| self.tables.get(name)).flatten();
        let rows = rows.filter(|row| row.from.is_empty() || row.from.contains(&source));
        let factor = |row: &Boost| {
            if patron {
                1.0 + (row.factor - 1.0) * self.patron
            } else {
                row.factor
            }
        };
        rows.map(|row| (row, factor(row))).collect()
    }
}

/// The most of the factors of `boosts` on `on` that boost `item`, 1 for none.
fn most(boosts: &[(&Boost, f32)], on: BoostOn, item: &str) -> f32 {
    let named = boosts
        .iter()
        .filter(|(row, _)| row.on == on && row.names(item));
    named.map(|(_, factor)| *factor).fold(1.0, f32::max)
}

/// A draw below its span from `seed`'s stream.
fn dice(seed: u64) -> impl FnMut(u64) -> u64 {
    let mut state = mix(seed);
    move |span: u64| {
        state = mix(state.wrapping_add(0x9E37_79B9_7F4A_7C15));
        state % span.max(1)
    }
}

/// `count` times `factor`: its whole part, and one more at the rest's chance, drawn with `draw`
/// only when there is a rest.
fn times(count: u32, factor: f32, draw: &mut impl FnMut(u64) -> u64) -> u32 {
    if factor <= 1.0 {
        return count;
    }
    let made = count as f32 * factor;
    let rest = made.fract();
    let more = rest > 0.0 && (draw(10_000) as f32) < rest * 10_000.0;
    made as u32 + u32::from(more)
}

/// What rolls gave: the stacks, and what the rolls that hit tell their finder, in turn.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Drawn {
    /// The stacks.
    pub items: Vec<ItemStack>,
    /// The finds' effects.
    pub found: Vec<Found>,
    /// The places in `items` of the gear pieces Magic Find raised ([`crate::drops`]), rising.
    pub raised: Vec<usize>,
    /// The items that count the daily rolls that hit ([`Roll::daily`]), one each.
    pub daily: Vec<String>,
}

fn always() -> f32 {
    100.0
}

fn one() -> u32 {
    1
}

/// Where rolls are drawn: the loot item's difficulty, the zone level, the biome of a dungeon
/// chest, how many loot pieces a roll's gear gives and who wears them. Also the game weekdays
/// on, what its finder found today and the gem world it fell in.
#[derive(Clone, Copy)]
pub struct RollAt<'a> {
    /// The Shadow Tower difficulty's index, Normal's (0) outside a run.
    pub difficulty: usize,
    /// The zone level.
    pub zone: u8,
    /// The biome of the dungeon whose chest broke, or of the ground where a mob fell; `None` for
    /// any other loot, where a roll of `biomes` holds nowhere.
    pub biome: Option<Biome>,
    /// The pieces a roll's gear gives: one, or a Shadow Tower vault's loot item's 0x4E f7.
    pub pieces: u32,
    /// What the owner's active class wears, its pieces' types ([`crate::drops::wears`]); any
    /// loot piece when `None`.
    pub(crate) wearer: Option<&'a Wearer>,
    /// The owner's active class as a class gem names it; `None` where a roll of `class_gem` gives
    /// none.
    pub class: Option<usize>,
    /// The game weekdays on, a bit each, Monday's the lowest: today's, or every day's in a
    /// Bonus Week; none, where a roll of `days` holds nowhere.
    pub days: u8,
    /// The finder's finds of the game day by item, and whether it is a Patron; `None` where its
    /// day is not counted, where a roll of `daily` holds nowhere.
    pub finds: Option<(&'a BTreeMap<String, u32>, bool)>,
    /// Where the loot fell, which the Daily Bonus boosts; `None` for loot it
    /// leaves alone, a box's or a craft's.
    pub source: Option<Source>,
    /// Whether its finder is a Patron, whose Daily Bonus boosts are the larger.
    pub patron: bool,
    /// The key of the adventure2 world a mob or a chest fell in (its file's, `drowned`). A
    /// `gem_box` roll gives its own gem boxes (data/loot.yaml `gem_box_colours`), and a roll of
    /// [`Roll::table`] names its scenario's tables. `None` for any other loot, where such a roll
    /// holds nowhere.
    pub world: Option<&'a str>,
}

impl RollAt<'_> {
    /// At `difficulty` and zone level `zone`, a roll's gear one piece of any loot item.
    #[must_use]
    pub fn new(difficulty: usize, zone: u8) -> Self {
        Self {
            difficulty,
            zone,
            biome: None,
            pieces: 1,
            wearer: None,
            class: None,
            days: 0,
            finds: None,
            source: None,
            patron: false,
            world: None,
        }
    }

    /// `items`, sure drops beside any roll (a broken ore's own item), with the Daily Bonus's
    /// factors on their counts, a chance row's as a sure roll's; drawn from `seed`.
    pub fn boost(&self, content: &WorldContent, items: &mut [ItemStack], seed: u64) {
        let boosts = self.boosts(content);
        let mut draw = dice(seed);
        for item in items.iter_mut().filter(|_| !boosts.is_empty()) {
            let on = |on| most(&boosts, on, &item.prefab);
            let factor = on(BoostOn::Chance) * on(BoostOn::Count);
            item.count = times(item.count, factor, &mut draw);
        }
    }

    /// The Daily Bonus rows on here, each with its factor.
    fn boosts<'c>(&self, content: &'c WorldContent) -> Vec<(&'c Boost, f32)> {
        let Some(source) = self.source.filter(|_| self.days != 0) else {
            return Vec::new();
        };
        let daily = &content.data.loot().daily_bonus;
        daily.on(&content.daily_bonus, (self.days, source, self.patron))
    }
}

/// data/loot_tags.yaml, read: each tag's rolls.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LootTags(BTreeMap<String, Vec<Roll>>);

/// The prime adventure worlds, by their files' keys (data/adventure2).
const PRIME_WORLDS: [&str; 3] = ["drowned", "skylands", "igneous"];

const LOOT_TAGS_YAML: &str = include_str!("../../../data/loot_tags.yaml");

impl LootTags {
    /// The data file built into the binary.
    pub fn builtin() -> &'static Self {
        static BUILTIN: LazyLock<LootTags> =
            LazyLock::new(|| LootTags::parse(LOOT_TAGS_YAML).expect("built-in loot tags"));
        &BUILTIN
    }

    /// The tables of the file's text.
    pub fn parse(text: &str) -> Result<Self, DataError> {
        let tags: Self = serde_norway::from_str(text)
            .map_err(|error| DataError(format!("loot_tags.yaml: {error}")))?;
        let mut faults = (tags.0.iter()).flat_map(|(tag, rolls)| {
            let faults = rolls.iter().filter_map(Roll::fault);
            faults.map(move |fault| DataError(format!("loot_tags.yaml: {tag}: {fault}")))
        });
        faults.next().map_or(Ok(tags), Err)
    }

    /// Every item its rolls name.
    pub fn items(&self) -> impl Iterator<Item = &str> {
        let rolls = self.0.values().flatten();
        rolls.flat_map(|roll| roll.items.keys().map(String::as_str))
    }

    /// The rolls of `tag`; none for a tag the file lacks.
    #[must_use]
    pub fn rolls(&self, tag: &str) -> &[Roll] {
        self.0.get(tag).map_or(&[], Vec::as_slice)
    }

    /// What `tags` give `at`, drawn from `seed`: the tags' rolls in turn, a tag the
    /// file lacks giving nothing.
    #[must_use]
    pub fn roll(
        &self,
        tags: &[String],
        at: RollAt<'_>,
        seed: u64,
        content: &WorldContent,
    ) -> Drawn {
        let rolls = tags.iter().flat_map(|tag| self.rolls(tag));
        Self::roll_each(rolls, at, seed, content)
    }

    /// What `rolls` give `at`, drawn from `seed`, in turn.
    #[must_use]
    pub fn roll_each<'a>(
        rolls: impl IntoIterator<Item = &'a Roll>,
        at: RollAt<'_>,
        seed: u64,
        content: &WorldContent,
    ) -> Drawn {
        let mut draw = dice(seed);
        let rolls = rolls.into_iter();
        let holds = |roll: &&Roll| {
            roll.difficulty.is_none_or(|only| only == at.difficulty)
                && roll
                    .zones
                    .is_none_or(|[low, high]| (low..=high).contains(&at.zone))
                && (roll.biomes.is_empty()
                    || at.biome.is_some_and(|biome| roll.biomes.contains(&biome)))
                && roll.table.as_ref().is_none_or(|table| {
                    let file = at.world.and_then(WorldKey::of).map(WorldKey::file);
                    file.is_some_and(|file| file.scenario.loot.contains(table))
                })
                && (roll.days.is_empty() || roll.days.iter().any(|&day| (at.days >> day) & 1 == 1))
                && roll.daily.is_none_or(|[most, patron_most]| {
                    at.finds.is_some_and(|(found, patron)| {
                        let counted = roll.items.keys().next();
                        let found = counted.and_then(|item| found.get(item)).copied();
                        found.unwrap_or(0) < if patron { patron_most } else { most }
                    })
                })
        };
        let rolls = rolls.filter(holds);
        let boosts = at.boosts(content);
        let own_box = content.data.loot().gem_box(at.zone, at.world);
        let mut drawn = Drawn::default();
        for roll in rolls {
            let gem_box = if roll.prime {
                let world = PRIME_WORLDS[draw(PRIME_WORLDS.len() as u64) as usize];
                content.data.loot().gem_box(at.zone, Some(world))
            } else {
                own_box.clone()
            };
            // The Daily Bonus's chance factor, the most of the roll's items'.
            let named =
                (roll.items.keys().map(String::as_str)).chain(roll.gem_box.and(gem_box.as_deref()));
            let chance_factor = named
                .map(|item| most(&boosts, BoostOn::Chance, item))
                .fold(1.0, f32::max);
            let chance = roll.chance * chance_factor;
            if draw(10_000) as f32 >= chance * 100.0 {
                continue;
            }
            drawn.found.extend(roll.found.clone());
            if roll.daily.is_some() {
                drawn.daily.extend(roll.items.keys().next().cloned());
            }
            if let [low, high] = roll.gear[..] {
                for _ in 0..at.pieces {
                    let span = u64::try_from(high - low + 1).unwrap_or(1);
                    let rarity = low + i64::try_from(draw(span)).unwrap_or(0);
                    let (pick, seed) = (draw(u64::MAX), draw(u64::MAX));
                    let def = match at.wearer {
                        Some(wearer) => content.pick_piece_of(crate::drops::wears(wearer), pick),
                        None => content.pick_piece(None, pick),
                    };
                    let from = crate::drops::LookFrom::Fell {
                        drawn: rarity,
                        biome: at.biome,
                    };
                    let piece = def
                        .and_then(|def| crate::drops::piece(content, def, (rarity, 0), from, seed));
                    drawn.items.extend(piece);
                }
            }
            // A boosted chance's part past 100 % multiplies the counts of the items it boosts.
            let factor = |item: &str| {
                let boosted = most(&boosts, BoostOn::Chance, item);
                let past = (boosted > 1.0).then(|| boosted * roll.chance / 100.0);
                past.unwrap_or(1.0).max(1.0) * most(&boosts, BoostOn::Count, item)
            };
            let picked = (roll.one).then(|| draw(roll.items.len() as u64) as usize);
            let given = roll.items.iter().enumerate();
            let given = given.filter(|&(at, _)| picked.is_none_or(|picked| picked == at));
            for (_, (item, &[low, high])) in given {
                let steps = if roll.odds.is_empty() {
                    between(&mut draw, [0, (high - low) / roll.step])
                } else {
                    by_odds(&mut draw, &roll.odds)
                };
                let count = times(low + steps * roll.step, factor(item), &mut draw);
                drawn.items.push(ItemStack::new(item, count));
            }
            if let Some(class) = at.class.filter(|_| !roll.class_gem.is_empty()) {
                let weights: Vec<u32> = roll.class_gem.values().copied().collect();
                let at = by_odds(&mut draw, &weights) as usize;
                let (rarity, seed) = (roll.class_gem.keys().nth(at), draw(u64::MAX));
                let gem = rarity
                    .and_then(|rarity| crate::lootbox::class_gem(content, class, rarity, seed));
                drawn.items.extend(gem);
            }
            if let (Some(counts), Some(gem_box)) = (roll.gem_box, &gem_box) {
                let count = between(&mut draw, counts);
                let count = times(count, factor(gem_box), &mut draw);
                drawn
                    .items
                    .extend((count > 0).then(|| ItemStack::new(gem_box, count)));
            }
        }
        drawn
    }
}

/// A place in `odds`, each as likely as its share of them, drawn with `draw`.
fn by_odds(draw: &mut impl FnMut(u64) -> u64, odds: &[u32]) -> u32 {
    let mut left = draw(odds.iter().map(|&odds| u64::from(odds)).sum());
    for (at, &odds) in (0..).zip(odds) {
        match left.checked_sub(u64::from(odds)) {
            Some(rest) => left = rest,
            None => return at,
        }
    }
    0
}

/// A count from `low` to `high`, drawn with `draw`.
fn between(draw: &mut impl FnMut(u64) -> u64, [low, high]: [u32; 2]) -> u32 {
    low + u32::try_from(draw(u64::from(high.saturating_sub(low)) + 1)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_follow_their_odds() {
        let shares = |odds: &[u32]| {
            let mut counts = [0; 3];
            for left in 0..odds.iter().sum::<u32>() {
                counts[by_odds(&mut |_| u64::from(left), odds) as usize] += 1;
            }
            counts
        };
        assert_eq!(shares(&[5, 0, 2]), [5, 0, 2]);
        assert_eq!(shares(&[1, 3, 4]), [1, 3, 4]);
    }

    #[test]
    fn odds_name_every_count() {
        let fault = |odds: &str| {
            let tags = format!("zq: [{{items: {{item/zq: [1, 3]}}, odds: {odds}}}]");
            LootTags::parse(&tags).err().map(|error| error.0)
        };
        assert_eq!(fault("[1, 2, 3]"), None);
        assert!(fault("[1, 2]").is_some_and(|fault| fault.contains("2 odds")));
        assert!(fault("[0, 0, 0]").is_some());
    }

    /// An Uber 12 lair chest's rows, by the official shares: 4 to 7 gearcrafting boxes, the
    /// world's gem box and 1 to 3 Runic Key Fragments always.
    #[test]
    fn uber_12_lair_chests_give_the_official_items() {
        let at = |zone: u8| {
            let rows = LootTags::builtin().rolls("lairchest");
            let held = rows
                .iter()
                .filter(move |row| row.zones.is_none_or(|[a, b]| (a..=b).contains(&zone)));
            held.collect::<Vec<_>>()
        };
        let counts = |zone, item: &str| {
            let rows = at(zone).into_iter().filter(|row| row.chance > 99.0);
            rows.filter_map(|row| row.items.get(item).copied())
                .collect::<Vec<_>>()
        };
        assert_eq!(counts(15, "item/lootbox/gearcrafting"), [[4, 7]]);
        assert_eq!(counts(14, "item/lootbox/gearcrafting"), [[1, 3]]);
        assert_eq!(counts(15, "item/crafting/runekeyfragment"), [[1, 3]]);
        let boxes = at(15).into_iter().filter(|row| row.gem_box.is_some());
        assert_eq!(
            boxes.map(|row| row.chance > 99.0).collect::<Vec<_>>(),
            [true]
        );
    }
}
