//! What there is to collect, in the game's own groups, and where the server gives it (`collection_tracker`). It is
//! read once from the game's files and the server's own data, off the worlds' threads; what a player has comes from
//! its world host.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, PoisonError, RwLock};

use libretrv_admin::CollectionKindName;
use libretrv_content::tables::{
    Claim, ItemDef, Lockbox, Recipe, collection_type, recipe_item_type as result,
};
use libretrv_world::WorldContent;
use libretrv_world::gear::loot_pieces;
use serde::Serialize;

use crate::server::Shared;
use crate::texts::{count, escape, t};
use crate::world::content::{
    Catalog, GRANT_ITEM, GRANT_RECIPE, HubEntry, PlayerBuilder, granted_collectable,
};
use crate::world::host::merchants::{HubStores, shops};
use crate::world::host::names::{collectable_name, item_name};

/// How a collectable is come by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Way {
    Start,
    Class,
    Crafting,
    Store,
    Merchant,
    LootBox,
    Gear,
    Enemy,
    Fishing,
    Badge,
    Mastery,
}

impl Way {
    pub(crate) const ALL: [Self; 11] = [
        Self::Start,
        Self::Class,
        Self::Crafting,
        Self::Store,
        Self::Merchant,
        Self::LootBox,
        Self::Gear,
        Self::Enemy,
        Self::Fishing,
        Self::Badge,
        Self::Mastery,
    ];

    /// Its name in addresses and the API.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Class => "class",
            Self::Crafting => "crafting",
            Self::Store => "store",
            Self::Merchant => "merchant",
            Self::LootBox => "loot_box",
            Self::Gear => "gear",
            Self::Enemy => "enemy",
            Self::Fishing => "fishing",
            Self::Badge => "badge",
            Self::Mastery => "mastery",
        }
    }

    /// What a player reads.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Start => t!("ways.start"),
            Self::Class => t!("ways.class"),
            Self::Crafting => t!("ways.crafting"),
            Self::Store => t!("ways.store"),
            Self::Merchant => t!("ways.merchant"),
            Self::LootBox => t!("ways.loot_box"),
            Self::Gear => t!("ways.gear"),
            Self::Enemy => t!("ways.enemy"),
            Self::Fishing => t!("ways.fishing"),
            Self::Badge => t!("ways.badge"),
            Self::Mastery => t!("ways.mastery"),
        }
    }
}

/// A place a collectable comes from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub(crate) struct Source {
    #[serde(rename = "way")]
    pub(crate) way: Way,
    /// What of it: the box, the product, the enemy. None where the server has no name for it.
    #[serde(rename = "name")]
    pub(crate) from: Option<String>,
    /// When a product is for sale, Unix milliseconds.
    #[serde(skip)]
    window: [Option<i64>; 2],
    /// Set where `from` is the server's own words and no name of the game's.
    #[serde(skip)]
    own: Option<Own>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Own {
    Gear,
    Liquid(String),
    Level(usize),
    GeodeLevel(usize),
}

impl Own {
    /// The API's words, in English in every language.
    fn english(&self) -> String {
        match self {
            Self::Gear => "gear".to_owned(),
            Self::Liquid(liquid) => format!("in {liquid}"),
            Self::Level(level) => format!("level {level}"),
            Self::GeodeLevel(level) => format!("Geode level {level}"),
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Gear => t!("ways.of_gear").to_owned(),
            Self::Liquid(liquid) => match liquid.as_str() {
                "water" => t!("ways.in_water").to_owned(),
                "lava" => t!("ways.in_lava").to_owned(),
                "chocolate" => t!("ways.in_chocolate").to_owned(),
                "plasma" => t!("ways.in_plasma").to_owned(),
                other => escape(other).into(),
            },
            Self::Level(level) => t!("ways.level", level = count(*level)).into(),
            Self::GeodeLevel(level) => t!("ways.geode_level", level = count(*level)).into(),
        }
    }
}

impl Source {
    fn new(way: Way, from: Option<String>) -> Self {
        Self {
            way,
            from,
            window: [None, None],
            own: None,
        }
    }

    fn own(way: Way, own: Own) -> Self {
        Self {
            own: Some(own.clone()),
            ..Self::new(way, Some(own.english()))
        }
    }

    /// Where from as a page shows it, escaped.
    pub(crate) fn place(&self) -> Option<String> {
        match &self.own {
            Some(own) => Some(own.label()),
            None => self.from.as_deref().map(|from| escape(from).into()),
        }
    }

    pub(crate) fn open(&self, now_ms: i64) -> bool {
        let [from, until] = self.window;
        from.is_none_or(|from| from <= now_ms) && until.is_none_or(|until| now_ms < until)
    }
}

#[derive(Debug)]
pub(crate) struct Entry {
    pub(crate) key: String,
    /// What the game calls it, or its key where the game has no name.
    pub(crate) name: String,
    /// The name in lower case, which a search looks in.
    folded: String,
    /// Its group's place in [`Kind::groups`].
    pub(crate) group: usize,
    pub(crate) sources: Vec<Source>,
}

/// One collection, its entries by group and then by name.
#[derive(Debug)]
pub(crate) struct Kind {
    pub(crate) kind: CollectionKindName,
    pub(crate) groups: Vec<String>,
    pub(crate) entries: Vec<Entry>,
}

#[derive(Debug, Default)]
pub(crate) struct Book {
    pub(crate) kinds: Vec<Kind>,
}

/// The group of what the game's tables put in none.
const OTHER: &str = "Other";

/// The groups of what the game does not show its players: unfinished or put away. What of them the server gives none the
/// less stands under [`OTHER`]; the rest is left out, as is what has neither a name nor a known source.
const UNSHOWN: [&str; 7] = [
    "InProgress",
    "InProgressAuras",
    "ReadyForGame",
    "ReadyForGameAuras",
    "Hidden",
    "NEEDS_AUDIO",
    "READY_FOR_GAME",
];

/// The collection table that groups `kind`.
fn table_of(kind: CollectionKindName) -> &'static str {
    match kind {
        CollectionKindName::Recipe => "recipe",
        CollectionKindName::Mount => "mount",
        CollectionKindName::Ally => "pet",
        CollectionKindName::Magrider => "cart",
        CollectionKindName::Flask => "flask",
        CollectionKindName::Wings => "wings",
        CollectionKindName::Tome => "tome",
        CollectionKindName::Boat => "boat",
        CollectionKindName::Sail => "sail",
        CollectionKindName::FishingPole => "fishingpole",
        CollectionKindName::Fish => "fish",
        CollectionKindName::Emblem => "flaskeffect",
        CollectionKindName::Badge => "badge",
        CollectionKindName::Aura => "aura",
        CollectionKindName::Style => "equipmentappearance",
        CollectionKindName::Costume => "skin",
        CollectionKindName::SecondarySkin => "secondaryskin",
        CollectionKindName::GeodeCompanion => "geodecompanion",
        CollectionKindName::Memento => "memento",
    }
}

type Found = BTreeMap<(i64, String), BTreeSet<Source>>;

struct Finder<'a> {
    content: &'a WorldContent,
    players: &'a PlayerBuilder,
    /// The keys as the server spells them, by kind and in lower case.
    spelled: HashMap<(i64, String), &'a str>,
    /// What using or holding each item gives, by its path in lower case.
    gives: HashMap<String, Vec<(i64, String)>>,
    found: Found,
}

impl<'a> Finder<'a> {
    fn key(&self, kind: i64, key: &str) -> Option<&'a str> {
        self.spelled.get(&(kind, key.to_ascii_lowercase())).copied()
    }

    fn collectable(&mut self, kind: i64, key: &str, source: &Source) {
        let Some(key) = self.key(kind, key) else {
            return;
        };
        let mut given = vec![(kind, key.to_owned())];
        if kind != collection_type::RECIPE {
            given.extend(self.players.collectables_given([(kind, key)]));
        }
        for given in given {
            self.found.entry(given).or_default().insert(source.clone());
        }
    }

    fn item(&mut self, path: &str, source: &Source) {
        let gives = self.gives.get(&path.to_ascii_lowercase());
        for (kind, key) in gives.cloned().unwrap_or_default() {
            self.collectable(kind, &key, source);
        }
    }

    fn claim(&mut self, claim: &Claim, items: bool, source: &Source) {
        for given in &claim.collectables {
            self.collectable(given.kind, &given.key, source);
        }
        if items {
            for (item, _) in &claim.items {
                self.item(item, source);
            }
        }
    }

    /// What `def` gives of its own, but for a stash's draw.
    fn given_by(&self, def: &ItemDef) -> Vec<(i64, String)> {
        let unlocks = def.unlocks.iter().map(|one| (one.kind, one.key.clone()));
        let teaches = def.teaches.iter();
        let teaches = teaches.map(|recipe| (collection_type::RECIPE, recipe.clone()));
        let companion = (collection_type::GEODE_COMPANION, def.path.clone());
        let all = unlocks.chain(teaches).chain([companion]);
        all.filter(|(kind, key)| self.key(*kind, key).is_some())
            .collect()
    }

    fn crafted(&mut self) {
        let content = self.content;
        for recipe in content
            .recipes
            .iter()
            .filter(|recipe| makeable(content, recipe))
        {
            let source = Source::new(
                Way::Crafting,
                match (recipe.needs_unlock, recipe.event.is_empty()) {
                    (_, false) => Some("during its event".to_owned()),
                    (true, true) => Some("with a recipe to learn".to_owned()),
                    (false, true) => None,
                },
            );
            for made in &recipe.results {
                match made.kind {
                    result::PREFAB => self.item(&made.prefab, &source),
                    result::COLLECTABLE => {
                        self.collectable(made.collectable.kind, &made.collectable.key, &source);
                    }
                    result::CLAIM => {
                        if let Some(claim) = content.claims.get(&made.claim) {
                            self.claim(claim, false, &source);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn product(&mut self, catalog: &Catalog, id: &str, way: Way, from: Option<&str>) {
        let Some(product) = catalog.product(id) else {
            return;
        };
        let name = self.content.text(&product.keys[0]);
        let mut source = Source::new(way, from.or(name).map(str::to_owned));
        source.window = product.window;
        for (kind, target, _) in &product.grants {
            if *kind == GRANT_ITEM {
                self.item(target, &source);
            } else if *kind == GRANT_RECIPE {
                self.collectable(collection_type::RECIPE, target, &source);
            } else if let Some((kind, key)) = granted_collectable(self.players, *kind, target) {
                self.collectable(kind, key, &source);
            }
        }
        for (kind, key) in &product.collectables {
            self.collectable(*kind, key, &source);
        }
    }

    fn sold(&mut self, catalog: &Catalog, stores: &HubStores) {
        let listed: Vec<String> = catalog
            .products()
            .filter(|product| product.tab.is_some())
            .map(|product| product.id.clone())
            .collect();
        for id in listed {
            self.product(catalog, &id, Way::Store, None);
        }
        for shop in shops(stores) {
            let prefab = self.content.prefabs.get(&shop.prefab);
            let name = prefab.and_then(|prefab| self.content.text(prefab.name.as_deref()?));
            let name = name.map(str::to_owned);
            let source = Source::new(Way::Merchant, name.clone());
            for item in &shop.items {
                self.item(item, &source);
            }
            for id in &shop.products {
                self.product(catalog, id, Way::Merchant, name.as_deref());
            }
        }
    }

    /// The items `lockbox` may give.
    fn within(&self, lockbox: &Lockbox) -> BTreeSet<String> {
        let book = &self.content.lootboxes;
        let mut due: Vec<&String> = lockbox
            .rules
            .iter()
            .filter(|rule| book.serves(lockbox, rule))
            .flat_map(|rule| {
                let (lowest, highest) = rule.tiers;
                let tag = |tier: i64| lockbox.tiers.get(usize::try_from(tier).ok()?);
                (lowest..=highest).filter_map(tag)
            })
            .collect();
        let (mut seen, mut items) = (BTreeSet::new(), BTreeSet::new());
        while let Some(tag) = due.pop() {
            let Some(table) = book.tables().get(tag).filter(|_| seen.insert(tag)) else {
                continue;
            };
            for row in &table.rows {
                items.extend(row.item.clone());
                due.extend(row.tables());
            }
        }
        items
    }

    fn boxed(&mut self) {
        let content = self.content;
        // The game's files keep a few boxes of its makers' tests, which carry the names of real ones.
        let tried = |def: &&ItemDef| {
            !def.path
                .rsplit('/')
                .next()
                .unwrap_or("")
                .starts_with("test_")
        };
        for def in content.items.items.iter().filter(tried) {
            let source = Source::new(Way::LootBox, item_name(content, &def.path));
            for (kind, key) in crate::world::host::unlocks::drawn_from(content, self.players, def) {
                self.collectable(kind, &key, &source);
            }
            if let Some(lockbox) = def
                .lockbox
                .as_ref()
                .filter(|one| content.lootboxes.opens(one))
            {
                for item in self.within(lockbox) {
                    self.item(&item, &source);
                }
            }
        }
    }

    /// The styles that the gear of play is dressed in.
    fn worn(&mut self) {
        let rules = &self.content.data.loot().gear.looks;
        let types: BTreeSet<i64> = loot_pieces(&self.content.items)
            .map(|def| def.item_type)
            .collect();
        let found = |group: &str| {
            let rarity = rules.rarities.values().any(|name| name == group);
            let place = rules.biomes.values().any(|name| name == group);
            if rules.crafted.iter().any(|name| name == group) {
                return Some(Source::own(Way::Crafting, Own::Gear));
            }
            (rarity || place).then(|| Source::new(Way::Gear, Some(group.to_owned())))
        };
        for (item_type, groups) in &self.content.style_groups {
            if !types.contains(item_type) {
                continue;
            }
            for (group, looks) in groups {
                let Some(source) = found(group) else {
                    continue;
                };
                for look in looks {
                    self.collectable(
                        collection_type::EQUIPMENT_APPEARANCE,
                        &look.blueprint,
                        &source,
                    );
                }
            }
        }
    }

    fn dropped(&mut self) {
        let content = self.content;
        for (id, mob) in content.data.roster() {
            let tags = content.prefabs.get(&mob.prefab).map(|prefab| &prefab.tags);
            let rolls = tags.into_iter().flatten();
            let rolls = rolls.flat_map(|tag| content.loot_tags.rolls(tag));
            let items: BTreeSet<&String> = rolls.flat_map(|roll| roll.items.keys()).collect();
            if items.is_empty() {
                continue;
            }
            let name = content.text(&content.mob_name(id, false));
            let source = Source::new(Way::Enemy, name.map(str::to_owned));
            for item in items {
                self.item(item, &source);
            }
        }
    }

    fn fished(&mut self) {
        let caught = self.content.data.fishing().caught(&self.content.fishing);
        for (path, liquids) in caught {
            for liquid in liquids {
                let source = Source::own(Way::Fishing, Own::Liquid(liquid.clone()));
                self.collectable(collection_type::FISH, &path, &source);
            }
        }
    }

    fn rewarded(&mut self, catalog: &Catalog) {
        let content = self.content;
        for group in &content.badges.groups {
            for tier in &group.tiers {
                let badge = content.badges.prefab(&group.id, tier.rank);
                let source = Source::new(
                    Way::Badge,
                    badge.and_then(|badge| item_name(content, badge)),
                );
                if let Some(badge) = badge {
                    self.collectable(collection_type::BADGE, badge, &source);
                }
                for reward in &tier.rewards {
                    let key = content.badges.claim_key(reward);
                    if let Some(claim) = key.and_then(|key| content.claims.get(key)) {
                        self.claim(claim, true, &source);
                    }
                }
            }
        }
        let tracks = [
            (
                catalog.mastery_prefix(),
                &content.mastery,
                Own::Level as fn(usize) -> Own,
            ),
            (
                catalog.geode_mastery_prefix(),
                &content.geode_mastery,
                Own::GeodeLevel,
            ),
        ];
        for (prefix, track, own) in tracks {
            let Some(prefix) = prefix else { continue };
            for (level, rewards) in track.level_rewards.iter().enumerate() {
                let source = Source::own(Way::Mastery, own(level));
                for id in rewards {
                    if let Some(claim) = content.claims.get(&format!("{prefix}{id}")) {
                        self.claim(claim, false, &source);
                    }
                }
            }
        }
    }
}

/// Whether a station of the install or the player's own window offers `recipe`.
fn makeable(content: &WorldContent, recipe: &Recipe) -> bool {
    let profession = content.professions.of(&recipe.id).map(|(of, _)| of);
    if !recipe.needs_station && profession.is_none() {
        return true;
    }
    content
        .stations
        .iter()
        .any(|(_, station)| match station.lists_tiers() {
            true => profession == Some(station.profession),
            false => station.lists(&recipe.id),
        })
}

/// The keys of `kind` that a player may have.
fn keys_of<'a>(
    content: &'a WorldContent,
    players: &'a PlayerBuilder,
    kind: CollectionKindName,
) -> Vec<&'a str> {
    match kind {
        CollectionKindName::Recipe => content
            .recipes
            .iter()
            .filter(|recipe| recipe.needs_unlock)
            .map(|recipe| recipe.id.as_str())
            .collect(),
        kind => players.collectables_of(kind.kind()),
    }
}

/// The groups of `kind`'s keys, in lower case, with the names of them in the game's order.
fn groups_of(
    content: &WorldContent,
    players: &PlayerBuilder,
    kind: CollectionKindName,
) -> (Vec<String>, HashMap<String, usize>) {
    let shown = |name: &str| content.text(name).unwrap_or(name).to_owned();
    let (mut names, mut places) = (Vec::<String>::new(), HashMap::new());
    let mut put = |name: String, key: &str| {
        let at = names.iter().position(|one| *one == name);
        let at = at.unwrap_or_else(|| {
            names.push(name);
            names.len() - 1
        });
        places.entry(key.to_ascii_lowercase()).or_insert(at);
    };
    if kind == CollectionKindName::Style {
        for style in players.looks().styles() {
            put(shown(&style.group), style.name());
        }
        return (names, places);
    }
    for (name, keys) in content
        .collections
        .get(table_of(kind))
        .into_iter()
        .flatten()
    {
        for key in keys {
            put(shown(name), key);
        }
    }
    (names, places)
}

impl Book {
    fn of(
        content: &WorldContent,
        players: &PlayerBuilder,
        stores: &HubStores,
        catalog: &Catalog,
    ) -> Self {
        let mut finder = Finder {
            content,
            players,
            spelled: HashMap::new(),
            gives: HashMap::new(),
            found: Found::new(),
        };
        for kind in CollectionKindName::ALL {
            for key in keys_of(content, players, kind) {
                let folded = (kind.kind(), key.to_ascii_lowercase());
                finder.spelled.insert(folded, key);
            }
        }
        for def in &content.items.items {
            let given = finder.given_by(def);
            if !given.is_empty() {
                finder.gives.insert(def.path.to_ascii_lowercase(), given);
            }
        }
        finder.crafted();
        finder.sold(catalog, stores);
        finder.boxed();
        finder.worn();
        finder.dropped();
        finder.fished();
        finder.rewarded(catalog);
        for class in players.classes() {
            let source = Source::new(Way::Class, None);
            for skin in players.level_skins(class, 0, u32::MAX) {
                finder.collectable(collection_type::SKIN, skin, &source);
            }
        }
        let mut found = finder.found;
        let kinds = CollectionKindName::ALL.into_iter().filter_map(|kind| {
            let (mut groups, places) = groups_of(content, players, kind);
            let mut entries: Vec<Entry> = keys_of(content, players, kind)
                .into_iter()
                .filter_map(|key| {
                    let start = players.is_default(kind.kind(), key);
                    let sources = found.remove(&(kind.kind(), key.to_owned()));
                    let mut sources: Vec<Source> = match start {
                        true => vec![Source::new(Way::Start, None)],
                        false => sources.unwrap_or_default().into_iter().collect(),
                    };
                    let name = match kind {
                        CollectionKindName::Recipe => recipe_name(content, players, key),
                        kind => collectable_name(content, players, kind.kind(), key),
                    };
                    if name.is_none() && sources.is_empty() {
                        return None;
                    }
                    let name = name.unwrap_or_else(|| key.to_owned());
                    for source in &mut sources {
                        source.from.take_if(|from| *from == name);
                    }
                    let place = places.get(&key.to_ascii_lowercase()).copied();
                    let unshown = place.is_some_and(|at| UNSHOWN.contains(&groups[at].as_str()));
                    if unshown && sources.is_empty() {
                        return None;
                    }
                    Some(Entry {
                        folded: name.to_lowercase(),
                        group: place.filter(|_| !unshown).unwrap_or(usize::MAX),
                        key: key.to_owned(),
                        name,
                        sources,
                    })
                })
                .collect();
            if entries.is_empty() {
                return None;
            }
            // Groups of the game's table that hold nothing a player can have here are left out.
            let used: BTreeSet<usize> = entries.iter().map(|entry| entry.group).collect();
            let at: HashMap<usize, usize> =
                used.iter().enumerate().map(|(at, of)| (*of, at)).collect();
            groups.push(OTHER.to_owned());
            let last = groups.len() - 1;
            let names = used
                .iter()
                .map(|of| groups[(*of).min(last)].clone())
                .collect();
            for entry in &mut entries {
                entry.group = at[&entry.group];
            }
            entries.sort_by(|a, b| (a.group, &a.folded, &a.key).cmp(&(b.group, &b.folded, &b.key)));
            Some(Kind {
                kind,
                groups: names,
                entries,
            })
        });
        Self {
            kinds: kinds.collect(),
        }
    }

    pub(crate) fn kind(&self, kind: CollectionKindName) -> Option<&Kind> {
        self.kinds.iter().find(|one| one.kind == kind)
    }
}

/// What the recipe `id` makes.
fn recipe_name(content: &WorldContent, players: &PlayerBuilder, id: &str) -> Option<String> {
    let recipe = content.recipes.get(id)?;
    recipe.results.iter().find_map(|made| match made.kind {
        result::PREFAB => item_name(content, &made.prefab),
        result::COLLECTABLE => {
            let made = &made.collectable;
            collectable_name(content, players, made.kind, &made.key)
        }
        _ => None,
    })
}

/// What a player has: the keys of each kind.
pub(crate) type Held = HashMap<CollectionKindName, BTreeSet<String>>;

/// Which entries to show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Filter {
    pub(crate) kind: Option<CollectionKindName>,
    pub(crate) group: Option<usize>,
    /// Part of the name.
    pub(crate) name: String,
    pub(crate) have: Option<bool>,
    pub(crate) from: Option<Origin>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    Way(Way),
    /// Those the server knows no source of.
    Unknown,
}

pub(crate) const UNKNOWN: &str = "unknown";

impl std::str::FromStr for Origin {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, String> {
        if name == UNKNOWN {
            return Ok(Self::Unknown);
        }
        let way = Way::ALL.into_iter().find(|way| way.as_str() == name);
        way.map(Self::Way)
            .ok_or_else(|| "from is no way to come by a collectable".to_owned())
    }
}

/// An entry that a filter lets through.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Row<'a> {
    pub(crate) kind: &'a Kind,
    pub(crate) entry: &'a Entry,
    pub(crate) have: bool,
}

impl Row<'_> {
    pub(crate) fn group(&self) -> &str {
        &self.kind.groups[self.entry.group]
    }

    /// Its sources that are open now.
    pub(crate) fn sources(&self, now_ms: i64) -> impl Iterator<Item = &Source> {
        self.entry
            .sources
            .iter()
            .filter(move |source| source.open(now_ms))
    }
}

impl Kind {
    /// How many of each group `held` has, and how many there are.
    pub(crate) fn counts(&self, held: &Held) -> Vec<(usize, usize)> {
        let keys = held.get(&self.kind);
        let mut counts = vec![(0, 0); self.groups.len()];
        for entry in &self.entries {
            let count = &mut counts[entry.group];
            count.0 += usize::from(keys.is_some_and(|keys| keys.contains(&entry.key)));
            count.1 += 1;
        }
        counts
    }
}

impl Book {
    pub(crate) fn rows<'a>(&'a self, held: &Held, filter: &Filter, now_ms: i64) -> Vec<Row<'a>> {
        let name = filter.name.trim().to_lowercase();
        let mut rows = Vec::new();
        for kind in &self.kinds {
            if filter.kind.is_some_and(|only| only != kind.kind) {
                continue;
            }
            let keys = held.get(&kind.kind);
            for entry in &kind.entries {
                let have = keys.is_some_and(|keys| keys.contains(&entry.key));
                let row = Row { kind, entry, have };
                let from = match filter.from {
                    None => true,
                    Some(Origin::Unknown) => row.sources(now_ms).next().is_none(),
                    Some(Origin::Way(way)) => row.sources(now_ms).any(|source| source.way == way),
                };
                if from
                    && filter.have.is_none_or(|wanted| wanted == have)
                    && filter.group.is_none_or(|group| group == entry.group)
                    && entry.folded.contains(&name)
                {
                    rows.push(row);
                }
            }
        }
        rows
    }
}

/// The book, made at the first use and again once the content changed.
#[derive(Debug, Default)]
pub(crate) struct Tracker {
    made: RwLock<Option<(Arc<WorldContent>, Arc<Book>)>>,
    making: tokio::sync::Mutex<()>,
}

impl Tracker {
    fn kept(&self, content: &Arc<WorldContent>) -> Option<Arc<Book>> {
        let made = self.made.read().unwrap_or_else(PoisonError::into_inner);
        let (of, book) = made.as_ref()?;
        Arc::ptr_eq(of, content).then(|| Arc::clone(book))
    }

    /// The book; `None` when making it failed.
    pub(crate) async fn book(shared: &Shared) -> Option<Arc<Book>> {
        let content = shared.world_content.get();
        let tracker = &shared.collectables;
        if let Some(book) = tracker.kept(&content) {
            return Some(book);
        }
        let _one = tracker.making.lock().await;
        if let Some(book) = tracker.kept(&content) {
            return Some(book);
        }
        let entry: Arc<HubEntry> = Arc::clone(&shared.hub_entry);
        let (geode, catalog) = (shared.geode_entry.clone(), Arc::clone(&shared.catalog));
        let of = Arc::clone(&content);
        let book = tokio::task::spawn_blocking(move || {
            let hubs = std::iter::once(entry.as_ref()).chain(geode.as_deref());
            Book::of(&of, entry.players(), &HubStores::of(hubs), &catalog)
        });
        let book = Arc::new(book.await.ok()?);
        let mut made = tracker.made.write().unwrap_or_else(PoisonError::into_inner);
        *made = Some((content, Arc::clone(&book)));
        Some(book)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::classes::CLASS_NUMBERS;
    use crate::world::content::{BaseStats, CLASS_PAGE, ClassPage, StoreData};

    /// The book of the install that `TRV_INSTALL` names, without the hub's merchants.
    fn installed() -> Option<Book> {
        let root = std::path::PathBuf::from(std::env::var_os("TRV_INSTALL")?);
        if !root.join("manifest.txt").is_file() {
            return None;
        }
        let content = crate::world::tables::from_install(&root).unwrap();
        let install = libretrv_content::Install::open(&root).unwrap();
        let stats = BaseStats::of(libretrv_world::data::Data::builtin());
        let players = PlayerBuilder::load(&install, stats).unwrap();
        let players = players.with_world(&content);
        let data = StoreData::builtin();
        let classes = ClassPage::build(CLASS_NUMBERS, CLASS_PAGE, data.class_page()).unwrap();
        let catalog = Catalog::load(classes, data, &content, &players).unwrap();
        let begun = std::time::Instant::now();
        let book = Book::of(&content, &players, &HubStores::default(), &catalog);
        println!("made in {:?}", begun.elapsed());
        Some(book)
    }

    #[test]
    fn the_install_groups_and_places_its_collections() {
        let Some(book) = installed() else {
            eprintln!("TRV_INSTALL is not set: skipped");
            return;
        };
        for kind in &book.kinds {
            let known = kind
                .entries
                .iter()
                .filter(|entry| !entry.sources.is_empty());
            let known = known.count();
            println!(
                "{} {known} of {} in {} groups",
                kind.kind,
                kind.entries.len(),
                kind.groups.len()
            );
            println!("   {:?}", &kind.groups[..kind.groups.len().min(12)]);
            for entry in kind.entries.iter().step_by(kind.entries.len().div_ceil(6)) {
                println!("   {} [{}] {:?}", entry.name, entry.key, entry.sources);
            }
        }
        let mounts = book.kind(CollectionKindName::Mount).unwrap();
        assert!(mounts.entries.len() > 500 && mounts.groups.len() > 1);
        let known = |way: Way| {
            let sources = mounts.entries.iter().flat_map(|entry| &entry.sources);
            sources.filter(|source| source.way == way).count()
        };
        assert!(known(Way::Crafting) > 50 && known(Way::Store) > 10 && known(Way::LootBox) > 50);
        let held = Held::new();
        for kind in &book.kinds {
            let total: usize = kind.counts(&held).iter().map(|(_, all)| all).sum();
            assert_eq!(total, kind.entries.len());
        }
    }

    #[test]
    fn a_filter_finds_by_name_group_and_way() {
        let entry = |name: &str, group, sources| Entry {
            key: format!("zq/{name}"),
            name: name.to_owned(),
            folded: name.to_lowercase(),
            group,
            sources,
        };
        let mut sale = Source::new(Way::Store, Some("Zq".to_owned()));
        sale.window = [Some(10), Some(20)];
        let book = Book {
            kinds: vec![Kind {
                kind: CollectionKindName::Mount,
                groups: vec!["Zq".to_owned(), OTHER.to_owned()],
                entries: vec![entry("Horse", 0, vec![sale]), entry("Boar", 1, Vec::new())],
            }],
        };
        let keys = BTreeSet::from(["zq/Horse".to_owned()]);
        let held = Held::from([(CollectionKindName::Mount, keys)]);
        let found = |filter: Filter, now| {
            let rows = book.rows(&held, &filter, now).into_iter();
            rows.map(|row| row.entry.name.clone()).collect::<Vec<_>>()
        };
        let all = Filter::default;
        assert_eq!(found(all(), 0), ["Horse", "Boar"]);
        assert_eq!(
            found(
                Filter {
                    name: " hoR".to_owned(),
                    ..all()
                },
                0
            ),
            ["Horse"]
        );
        assert_eq!(
            found(
                Filter {
                    have: Some(false),
                    ..all()
                },
                0
            ),
            ["Boar"]
        );
        assert_eq!(
            found(
                Filter {
                    group: Some(1),
                    ..all()
                },
                0
            ),
            ["Boar"]
        );
        let store = Some(Origin::Way(Way::Store));
        assert_eq!(
            found(
                Filter {
                    from: store,
                    ..all()
                },
                15
            ),
            ["Horse"]
        );
        assert!(
            found(
                Filter {
                    from: store,
                    ..all()
                },
                25
            )
            .is_empty()
        );
        let unknown = Some(Origin::Unknown);
        assert_eq!(
            found(
                Filter {
                    from: unknown,
                    ..all()
                },
                25
            )
            .len(),
            2
        );
        assert_eq!(book.kinds[0].counts(&held), [(1, 1), (0, 1)]);
    }

    #[test]
    fn a_source_is_in_the_readers_language_and_the_api_in_english() {
        let level = Source::own(Way::Mastery, Own::Level(1570));
        let lava = Source::own(Way::Fishing, Own::Liquid("lava".to_owned()));
        let odd = Source::own(Way::Fishing, Own::Liquid("<tar>".to_owned()));
        let named = Source::new(Way::LootBox, Some("<b>Box</b>".to_owned()));
        crate::texts::speak(crate::texts::Language::German, || {
            assert_eq!(level.place().unwrap(), "Level 1.570");
            assert_eq!(lava.place().unwrap(), "in Lava");
            assert_eq!(odd.place().unwrap(), "&lt;tar&gt;");
            assert_eq!(named.place().unwrap(), "&lt;b&gt;Box&lt;/b&gt;");
            let api = serde_json::to_value(&level).unwrap();
            assert_eq!(api["name"], "level 1570");
        });
        assert_eq!(lava.place().unwrap(), "in lava");
    }
}
