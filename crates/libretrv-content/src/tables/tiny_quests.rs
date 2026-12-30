//! Tiny Quests: the machines that offer them (0x838), the quests themselves and what a start
//! costs and gives. The client works the same numbers out and tells them with `NotifyStartQuest`.

use std::collections::BTreeMap;

use serde::Serialize;

use super::catalog::{float, int, strings, text};
use super::effects::prefab_key;
use super::language::parse_language_file;
use crate::binfab::{self, Binfab, Object, Value};
use crate::{Error, Install};

/// The rules.
pub const TINY_QUESTS_PATH: &str = "prefabs/meta/tinyquests.binfab";
/// The quests.
pub const TINY_QUEST_LIST_PATH: &str = "prefabs/meta/activities/tinyquests.binfab";
/// A machine's offer.
pub const TINY_OFFER_COMPONENT: u64 = 0x838;
/// The seconds until an entity goes, f0.
const GONE_COMPONENT: u64 = 0x142;
const OFFERS: &str = "prefabs/gameplay/tinyquest/**";

/// The most places for allies, and for items.
const PLACES: i64 = 7;
/// Where the allies' English names are.
const NAMES: [&str; 2] = [
    "languages/en/prefabs_collections_pet.binfab",
    "languages/en/prefabs_item_pet.binfab",
];
/// The missing levels past which an ally costs no more.
const PRICED: i64 = 1000;

/// The fields of an object, of all its sections in one.
fn flat<'a>(value: &Value<'a>) -> Option<Object<'a>> {
    value.as_object().cloned().or_else(|| {
        let sections = value.as_sections()?;
        let fields = sections.iter().flat_map(|own| own.fields.clone());
        Some(Object {
            fields: fields.collect(),
        })
    })
}

fn child<'a>(own: &Object<'a>, number: u64) -> Option<Object<'a>> {
    flat(own.get(number)?)
}

fn children<'a>(own: &Object<'a>, number: u64) -> Vec<Object<'a>> {
    let items = own.items(number).unwrap_or_default();
    items.iter().filter_map(flat).collect()
}

fn named<'v, 'a>(own: &'v Object<'a>, number: u64) -> Vec<(String, &'v Value<'a>)> {
    let Some(Value::StringMap { entries, .. }) = own.get(number) else {
        return Vec::new();
    };
    let name = |name: &[u8]| String::from_utf8_lossy(name).into_owned();
    let entries = entries.iter();
    entries.map(|(own, value)| (name(own), value)).collect()
}

fn pair(value: &Value<'_>) -> Option<[i64; 2]> {
    let items = value.as_items()?;
    Some([items.first()?.as_zigzag()?, items.get(1)?.as_zigzag()?])
}

fn number(own: &Object<'_>, field: u64) -> f32 {
    float(own, field).unwrap_or_default()
}

/// When a machine may offer a quest.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum OfferWhen {
    /// In a zone of one of these tags.
    Tagged(Vec<String>),
    /// In a zone of such a level.
    Level([i64; 2]),
    Any(Vec<OfferWhen>),
    None(Vec<OfferWhen>),
    /// Of a kind trvd does not know: never.
    Unknown(String),
}

impl OfferWhen {
    /// A requirement's fields: 0 its kind, 1 its base's, and then its own, which count from 0
    /// again.
    fn read(value: &Value<'_>) -> Option<Self> {
        let all = flat(value)?;
        let kind = text(&all, 0);
        let own = Object {
            fields: all.fields.get(2..).unwrap_or_default().to_vec(),
        };
        let inner = || {
            let items = own.items(0).unwrap_or_default().iter();
            items.filter_map(Self::read).collect()
        };
        Some(match kind.to_ascii_lowercase().as_str() {
            "null" | "" => return None,
            "zonetag" => Self::Tagged(strings(&own, 0)),
            "zonelevel" => {
                Self::Level([int(&own, 0).unwrap_or(0), int(&own, 1).unwrap_or(i64::MAX)])
            }
            "setany" => Self::Any(inner()),
            "setnone" => Self::None(inner()),
            _ => Self::Unknown(kind),
        })
    }

    /// Whether it holds in a zone of `level` with `tags`.
    #[must_use]
    pub fn holds(&self, level: i64, tags: &[&str]) -> bool {
        match self {
            Self::Tagged(any) => any
                .iter()
                .any(|own| tags.iter().any(|tag| own.eq_ignore_ascii_case(tag))),
            Self::Level([least, most]) => (*least..=*most).contains(&level),
            Self::Any(all) => all.iter().any(|own| own.holds(level, tags)),
            Self::None(all) => !all.iter().any(|own| own.holds(level, tags)),
            Self::Unknown(_) => false,
        }
    }
}

/// One quest of a machine's pool.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Offered {
    pub quest: String,
    pub weight: f32,
    pub when: Vec<OfferWhen>,
}

/// A machine: what it may offer, and the seconds it stands.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TinyOffer {
    pub pool: Vec<Offered>,
    pub seconds: f64,
}

impl TinyOffer {
    fn read(data: &[u8]) -> Option<Self> {
        let Binfab::Entity { components, .. } = binfab::parse(data) else {
            return None;
        };
        let of = |kind| components.iter().find(|own| own.kind == kind);
        let offer = of(TINY_OFFER_COMPONENT)?.parse();
        let pool = children(offer.sections.get(1)?, 1);
        let pool = pool.iter().map(|own| Offered {
            quest: text(own, 1),
            weight: float(own, 2).unwrap_or(1.0),
            when: own
                .items(3)
                .unwrap_or_default()
                .iter()
                .filter_map(OfferWhen::read)
                .collect(),
        });
        let gone = of(GONE_COMPONENT).map(|own| own.parse());
        let gone = gone.and_then(|own| own.root()?.get(0)?.as_f64());
        Some(Self {
            pool: pool.collect(),
            seconds: gone.unwrap_or(300.0),
        })
    }

    /// The quest it offers in a zone of `level` with `tags`, by weight with the uniform `draw`
    /// (0 to 1); `None` when none may be.
    #[must_use]
    pub fn drawn(&self, level: i64, tags: &[&str], draw: f64) -> Option<&str> {
        let fits = |own: &&Offered| own.when.iter().all(|when| when.holds(level, tags));
        let fitting: Vec<_> = self.pool.iter().filter(fits).collect();
        let total: f64 = fitting
            .iter()
            .map(|own| f64::from(own.weight.max(0.0)))
            .sum();
        let mut left = draw * total;
        let picked = fitting.iter().find(|own| {
            left -= f64::from(own.weight.max(0.0));
            left < 0.0
        });
        picked.or(fitting.last()).map(|own| own.quest.as_str())
    }
}

/// A quest as its file has it.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TinyQuest {
    pub id: String,
    /// Keys.
    pub name: String,
    pub description: String,
    /// `Standard`, `3Star` or `5Star`.
    pub difficulty: String,
    /// What it adds to its zone's.
    pub level: i64,
    pub seconds: i64,
    pub experience: f32,
    /// What a start takes besides its fee.
    pub required: Vec<(String, i64)>,
    synergies: Vec<String>,
    /// The least and most needed places, then the least and most further ones.
    places: [i64; 4],
}

impl TinyQuest {
    fn read(own: &Object<'_>) -> Self {
        let gifts = child(own, 30);
        let needs = |number| -> Vec<(String, i64)> {
            let all = child(own, number).map(|own| children(&own, 2));
            let all = all.unwrap_or_default();
            let need = |own: &Object<'_>| (text(own, 0), int(own, 1).unwrap_or_default());
            all.iter().map(need).collect()
        };
        let mut required = needs(29);
        if required.is_empty() {
            required = needs(31);
        }
        let difficulty = Some(text(own, 32)).filter(|own| !own.is_empty());
        let place = |number, unset| int(own, number).unwrap_or(unset);
        Self {
            id: text(own, 0),
            name: text(own, 1),
            description: text(own, 2),
            difficulty: difficulty.unwrap_or_else(|| "Standard".into()),
            level: int(own, 23).unwrap_or_default(),
            seconds: int(own, 22).unwrap_or_default(),
            experience: gifts.as_ref().map_or(0.0, |own| number(own, 0)),
            required,
            synergies: gifts.map(|own| strings(&own, 2)).unwrap_or_default(),
            places: [place(24, 1), place(25, 1), place(26, 0), place(27, 0)],
        }
    }
}

/// How a quest grows with its level.
#[derive(Debug, Clone, PartialEq, Serialize)]
struct Scale {
    levels: [i64; 2],
    /// Of a place, of the first level an ally lacks, and how much more each further one is.
    costs: [f32; 3],
    seconds: f32,
    experience: f32,
    score: f32,
    reward: f32,
    places: [f32; 4],
    more_reward: i64,
    more_seconds: i64,
    more_experience: i64,
    more_cost: i64,
    /// Once, when an ally lacks a level.
    too_low: i64,
}

impl Scale {
    fn read(own: &Object<'_>) -> Self {
        let own_int = |field| int(own, field).unwrap_or_default();
        Self {
            levels: own.get(0).and_then(pair).unwrap_or_default(),
            costs: [1, 2, 3].map(|field| number(own, field)),
            seconds: number(own, 4),
            experience: number(own, 5),
            score: number(own, 6),
            reward: number(own, 7),
            places: [9, 10, 11, 12].map(|field| number(own, field)),
            more_reward: own_int(8),
            more_seconds: own_int(15),
            more_experience: own_int(16),
            more_cost: own_int(17),
            too_low: own_int(18),
        }
    }
}

/// What gives points; `items` whether those that go with the allies count too.
#[derive(Debug, Clone, PartialEq, Serialize)]
enum Rule {
    Levels { items: bool },
    Stat { stat: i64, items: bool },
    Tags { tags: Vec<String>, items: bool },
}

impl Rule {
    fn read(own: &Object<'_>) -> Option<Self> {
        let items = |field| int(own, field).is_none_or(|own| own != 0);
        Some(match int(own, 0).unwrap_or_default() {
            0 => Self::Levels { items: items(1) },
            1 => Self::Stat {
                stat: int(own, 2).unwrap_or(47),
                items: items(6),
            },
            2 => Self::Tags {
                tags: strings(own, 5),
                items: items(7),
            },
            _ => return None,
        })
    }
}

/// What so many points give.
#[derive(Debug, Clone, PartialEq, Serialize)]
struct Prize {
    points: f32,
    claim: String,
    count: i64,
    item: String,
    less_time: f32,
    more_experience: f32,
}

/// Allies and items that go well together, and what comes of it.
#[derive(Debug, Clone, PartialEq, Serialize)]
struct Synergy {
    grows: i64,
    rules: Vec<Rule>,
    prizes: Vec<Prize>,
}

impl Synergy {
    fn read(own: &Object<'_>) -> Self {
        let prize = |own: &Object<'_>| Prize {
            points: number(own, 0),
            claim: text(own, 1),
            count: int(own, 2).unwrap_or_default(),
            item: text(own, 3),
            less_time: number(own, 6),
            more_experience: number(own, 7),
        };
        Self {
            grows: int(own, 2).unwrap_or_default(),
            rules: children(own, 3).iter().filter_map(Rule::read).collect(),
            prizes: children(own, 4).iter().map(prize).collect(),
        }
    }

    /// The last prize in a row that `points` reach. 0x140163930
    fn prize(&self, points: f32, scale: &Scale, level: i64) -> Option<&Prize> {
        let reached = |prize: &&Prize| {
            points
                >= match self.grows {
                    0 | 2 => prize.points,
                    _ => scale.score * prize.points * level as f32,
                }
        };
        self.prizes.iter().take_while(reached).last()
    }
}

/// A bonus of an ally or an item: its stat, how it counts (0 added, 1 a share, 4 a factor) and
/// how much.
pub type SentBonus = (i64, i64, f32);

/// An ally or an item that goes on a quest.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sent {
    /// An ally's level, 0 for what is none; an item's rarity.
    pub level: i64,
    pub stats: Vec<SentBonus>,
    pub tags: Vec<String>,
}

/// What a start costs and gives.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TinyOutcome {
    pub seconds: f32,
    pub experience: f32,
    /// In [`TinyQuests::fee`].
    pub cost: i64,
    /// What its end gives: a claim and how many of it.
    pub claims: BTreeMap<String, i64>,
    /// A reward that is not counted, the prize's item.
    pub special: Option<String>,
}

/// Every Tiny Quest and its rules.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TinyQuests {
    /// The tag of the items that can go with an ally.
    pub tag: String,
    /// The item a start costs.
    pub fee: String,
    /// The item that ends one early.
    pub token: String,
    /// The seconds one of them takes off.
    pub token_seconds: f32,
    /// What giving an offer up gives.
    pub refusal: Vec<(String, i64)>,
    /// By id.
    pub quests: BTreeMap<String, TinyQuest>,
    /// By prefab path, below `prefabs/` without the extension.
    pub offers: BTreeMap<String, TinyOffer>,
    /// A claim's item.
    pub items: BTreeMap<String, String>,
    /// The allies' English names by their name's key: the server tells what one gained in words.
    pub names: BTreeMap<String, String>,
    levels: Vec<[i64; 2]>,
    costs: [i64; 2],
    step: f32,
    scales: BTreeMap<String, Vec<Scale>>,
    synergies: BTreeMap<String, Synergy>,
}

/// The sums of a stat: what is added, and what it is multiplied by.
fn stat_of(sent: &[Sent], stat: i64) -> (f32, f32) {
    let all = sent.iter().flat_map(|sent| &sent.stats);
    let all = all.filter(|(own, ..)| *own == stat);
    all.fold((0.0, 1.0), |(add, times), (_, kind, value)| match kind {
        0 => (add + value, times),
        1 => (add, times + value),
        4 => (add, times * value),
        _ => (add, times),
    })
}

/// The levels an item of `rarity` adds to its ally. 0x140821f20
fn levels_of(rarity: i64) -> i64 {
    match rarity {
        0..=7 => rarity,
        8..=11 => 7,
        12 | 14 | 16 | 18 | 20 => 8,
        13 | 15 | 17 | 19 | 21 => 9,
        22..=26 => 10,
        27..=31 => 11,
        _ => -1,
    }
}

/// The highest level an ally reaches.
pub const ALLY_LEVELS: i64 = 30;
/// The most experience an ally holds: every one recorded at the last level had just this.
pub const ALLY_MOST: f64 = 1_000_000.0;

/// The experience an ally of `level` has at least. Neither the client nor its files have it: this
/// is a fit within what 200 recorded allies of 17 levels leave open, a few hundred points.
#[must_use]
pub fn ally_from(level: i64) -> f64 {
    let done = (level - 1).clamp(0, ALLY_LEVELS - 1) as f64;
    done * 3_276.0 + done * (done - 1.0) / 2.0 * 2_229.0
}

/// The level of an ally with `experience`.
#[must_use]
pub fn ally_level(experience: f64) -> i64 {
    let reached = |level: &i64| ally_from(*level) <= experience;
    (1..=ALLY_LEVELS).rev().find(reached).unwrap_or(1)
}

/// Windows' `rand`, which gives everybody the same places.
struct Rand(u32);

impl Rand {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(214_013).wrapping_add(2_531_011);
        self.0 >> 16 & 0x7fff
    }

    /// From `a` to below `b`, as the client's. 0x14093a130
    fn between(&mut self, a: i64, b: i64) -> i64 {
        if a == b {
            return a;
        }
        let [first, second, third] = [self.next(), self.next(), self.next()];
        let drawn = third & 3 | (second | first << 15) << 2;
        a.min(b) + i64::from(drawn) % (a - b).abs()
    }
}

impl TinyQuests {
    /// Reads the rules, the quests and the machines; empty where the install lacks them.
    pub fn load(install: &Install) -> Result<Self, Error> {
        let mut out = Self::default();
        if install.entry(TINY_QUESTS_PATH).is_none()
            || install.entry(TINY_QUEST_LIST_PATH).is_none()
        {
            return Ok(out);
        }
        out.add_rules(&install.read(TINY_QUESTS_PATH)?);
        out.add_quests(&install.read(TINY_QUEST_LIST_PATH)?);
        for entry in install.entries(OFFERS)? {
            if let Some(mut offer) = TinyOffer::read(&install.read_entry(entry)?) {
                // `offer_delve` names `tq_delve_tinydelve`, which no file has.
                (offer.pool).retain(|own| out.quests.contains_key(&own.quest));
                out.offers.insert(prefab_key(entry.path()), offer);
            }
        }
        for path in NAMES
            .into_iter()
            .filter(|path| install.entry(path).is_some())
        {
            let data = install.read(path)?;
            let entries = parse_language_file(&data).entries.into_iter();
            let names = entries.filter(|(key, _)| key.ends_with("_name"));
            (out.names).extend(names.map(|(key, name)| (key.into_owned(), name.into_owned())));
        }
        Ok(out)
    }

    fn add_rules(&mut self, data: &[u8]) {
        let Binfab::Sections(doc) = binfab::parse(data) else {
            return;
        };
        let Some(table) = doc.root() else {
            return;
        };
        self.tag = text(table, 0);
        self.fee = text(table, 4);
        self.token = text(table, 6);
        self.token_seconds = number(table, 7);
        let levels = table.items(3).unwrap_or_default();
        self.levels = levels.iter().filter_map(pair).collect();
        if let Some(cost) = child(table, 8) {
            self.costs = [0, 1].map(|field| int(&cost, field).unwrap_or_default());
            self.step = number(&cost, 2);
        }
        for (name, own) in named(table, 9) {
            let scales = flat(own).map(|own| children(&own, 0)).unwrap_or_default();
            let scales = scales.iter().map(Scale::read).collect();
            self.scales.insert(name, scales);
        }
        let refusal = children(table, 10);
        let refusal = refusal.iter();
        self.refusal = refusal
            .map(|own| (text(own, 0), int(own, 1).unwrap_or_default()))
            .collect();
        let synergies = child(table, 11);
        for (name, own) in synergies.iter().flat_map(|own| named(own, 0)) {
            let Some(own) = flat(own) else { continue };
            let synergy = Synergy::read(&own);
            for prize in &synergy.prizes {
                if !prize.claim.is_empty() && !prize.item.is_empty() {
                    let item = self.items.entry(prize.claim.clone());
                    item.or_insert_with(|| prize.item.clone());
                }
            }
            self.synergies.insert(name, synergy);
        }
    }

    fn add_quests(&mut self, data: &[u8]) {
        let doc = binfab::parse_polymorphic_table(data);
        let Some(root) = doc.root() else {
            return;
        };
        for own in children(root, 1) {
            let quest = TinyQuest::read(&own);
            self.quests.insert(quest.id.clone(), quest);
        }
    }

    /// The level `quest` has in a zone of `zone`. 0x1402b4a80
    #[must_use]
    pub fn level_in(&self, quest: &TinyQuest, zone: i64) -> i64 {
        let mut levels = self.levels.iter();
        let own = levels.find(|[own, _]| *own == zone);
        own.map_or(0, |own| own[1]) + quest.level
    }

    fn scale(&self, quest: &TinyQuest, level: i64) -> Option<&Scale> {
        let mut scales = self.scales.get(&quest.difficulty)?.iter();
        scales.find(|own| (own.levels[0]..=own.levels[1]).contains(&level))
    }

    /// The places an offer of `seed` has: those that have to be filled, and all. 0x1401627a0
    #[must_use]
    pub fn places(&self, quest: &TinyQuest, level: i64, seed: u32) -> Option<(usize, usize)> {
        let scale = self.scale(quest, level)?;
        let place = |i: usize| {
            let count = quest.places[i] as f32 + scale.places[i];
            (count as i64).clamp(i64::from(i < 2), PLACES)
        };
        let mut rand = Rand(seed);
        let needed = rand.between(place(0), place(1));
        let all = (rand.between(place(2), place(3)) + needed).min(PLACES);
        Some((needed as usize, all as usize))
    }

    /// 0x14015ffb0
    fn cost(&self, scale: &Scale, level: i64, allies: &[Sent], items: &[Sent]) -> i64 {
        let place = (self.costs[0] * level) as f32 * scale.costs[0];
        let place = (place + scale.more_cost as f32).round() as i64;
        let first = (self.costs[1] as f32 * scale.costs[1]).round() as i64;
        let step = (level as f32 * self.step * scale.costs[2]).round() as i64;
        let price = |missing: i64| match missing {
            ..1 => 0,
            _ => (1..missing.min(PRICED)).fold(first, |sum, n| sum + first * step * n),
        };
        let mut all = 0;
        let mut low = false;
        for (i, ally) in allies.iter().enumerate() {
            let more = items.get(i).map_or(0, |item| levels_of(item.level));
            let own = if ally.level == 0 {
                0
            } else {
                ally.level + more
            };
            low |= own < level;
            all += place + price(level - own);
        }
        all + if low { scale.too_low } else { 0 }
    }

    fn points(rules: &[Rule], allies: &[Sent], items: &[Sent]) -> f32 {
        let levels = |sent: &[Sent]| sent.iter().map(|own| own.level).sum::<i64>() as f32;
        let count = |sent: &[Sent], tag: &String| {
            let tags = sent.iter().flat_map(|sent| &sent.tags);
            tags.filter(|own| *own == tag).count() as f32
        };
        rules.iter().fold(0.0, |points, rule| match rule {
            Rule::Levels { items: false } => points + levels(allies),
            Rule::Levels { items: true } => points + levels(allies) + levels(items),
            Rule::Stat { stat, items: false } => {
                let (add, times) = stat_of(allies, *stat);
                (add + 1.0) * times + points - 1.0
            }
            Rule::Stat { stat, items: true } => {
                let [own, other] = [allies, items].map(|sent| stat_of(sent, *stat));
                (other.0 + own.0 + 1.0) * (own.1 + other.1) + points - 2.0
            }
            Rule::Tags { tags, items: with } => tags.iter().fold(points, |points, tag| {
                let more = if *with { count(items, tag) } else { 0.0 };
                points + count(allies, tag) + more
            }),
        })
    }

    /// What `quest` at `level` costs and gives with `allies` and `items`; `None` when nothing
    /// tells how it grows. 0x1401606f0, 0x1401605a0, 0x1401620c0
    #[must_use]
    pub fn outcome(
        &self,
        quest: &TinyQuest,
        level: i64,
        allies: &[Sent],
        items: &[Sent],
    ) -> Option<TinyOutcome> {
        let scale = self.scale(quest, level)?;
        let mut out = TinyOutcome {
            cost: self.cost(scale, level, allies, items),
            ..TinyOutcome::default()
        };
        let (mut time, mut experience) = (1.0_f32, 1.0_f32);
        let synergies = quest.synergies.iter();
        for synergy in synergies.filter_map(|own| self.synergies.get(own)) {
            let points = Self::points(&synergy.rules, allies, items);
            let Some(prize) = synergy.prize(points, scale, level) else {
                continue;
            };
            if prize.count == -1 {
                out.special = Some(prize.item.clone());
            }
            let grown = (prize.count as f32 * scale.reward * level as f32).floor() as i64;
            let count = match synergy.grows {
                0 => prize.count,
                2 => prize.count + scale.more_reward,
                3 => grown,
                _ => grown + scale.more_reward,
            };
            if !prize.claim.is_empty() {
                *out.claims.entry(prize.claim.clone()).or_default() += count;
            }
            experience += prize.more_experience;
            time -= prize.less_time;
        }
        let seconds = level as f32 * quest.seconds as f32 * scale.seconds;
        out.seconds = (seconds + scale.more_seconds as f32).round() * time.max(0.0);
        let own = level as f32 * scale.experience * quest.experience.trunc();
        out.experience = (own + scale.more_experience as f32) * experience;
        Some(out)
    }

    /// The tokens that end a quest with so many `seconds` left.
    #[must_use]
    pub fn tokens(&self, seconds: f32) -> i64 {
        (seconds / self.token_seconds).ceil() as i64
    }
}
