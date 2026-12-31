//! The names an admin's setting methods take (`name.search`), each kind read from the table its
//! method checks, with what the game calls each.

use std::time::Instant;

use libretrv_admin::{CollectionKindName, NameSearchKind};
use libretrv_content::binfab;
use libretrv_content::tables::{
    Claim, PLAYER_METRICS, Recipe, collection_type, recipe_item_type as result,
};
use libretrv_world::WorldContent;
use libretrv_world::gems::GemName;
use libretrv_world::golden_thread::ThreadData;

use super::{DRAGONS, SOULS_ROW, WorldHost, progression, row_name};
use crate::world::content::PlayerBuilder;

/// A name and the game's text of it.
pub(crate) type Named = (String, Option<String>);

impl WorldHost {
    /// The names of `kind` in their table's order, `within` the system or the collection kind it
    /// asks for; none of a kind no host holds. Else why `within` is refused.
    pub(crate) fn names_of(
        &self,
        kind: NameSearchKind,
        within: Option<&str>,
    ) -> Result<Vec<Named>, String> {
        let content = self.registry.content();
        let text = |key: &str| content.text(key).map(str::to_owned);
        let names = match kind {
            NameSearchKind::Star => {
                let served =
                    within.filter(|system| progression::served().iter().any(|s| s == system));
                let system = served.and_then(|system| content.progression.get(system));
                let system = system.ok_or("no progression system of that name is served")?;
                let both = |node: &&String| system.upgrades.contains_key(*node);
                (system.nodes.keys().filter(both))
                    .map(|node| (node.clone(), star_text(content, node)))
                    .collect()
            }
            NameSearchKind::Adventure => (content.activities.by_id.values())
                .map(|activity| (activity.id.clone(), text(&activity.name)))
                .collect(),
            NameSearchKind::StoryStep => {
                let steps = content
                    .activities
                    .threads
                    .get(&ThreadData::builtin().tracked);
                let name = |step: &str| text(&content.activities.get(step)?.name);
                (steps.into_iter().flatten())
                    .map(|step| (step.clone(), name(step)))
                    .collect()
            }
            NameSearchKind::Counter => {
                let metrics = PLAYER_METRICS
                    .iter()
                    .skip(1)
                    .filter(|name| !name.is_empty());
                let metrics = metrics.map(|name| {
                    let name = (*name).to_owned();
                    let shown = text(&format!("$Metrics_{name}"));
                    (name, shown)
                });
                let souls = (SOULS_ROW..).take(DRAGONS).map(|row| (row_name(row), None));
                metrics.chain(souls).collect()
            }
            NameSearchKind::Badge => {
                let badge = |group: &str, rank| {
                    let item = content.badges.prefab(group, rank)?;
                    self.item_text(item)
                };
                (content.badges.groups.iter())
                    .map(|group| {
                        let shown = group
                            .tiers
                            .iter()
                            .find_map(|tier| badge(&group.id, tier.rank));
                        (group.id.clone(), shown)
                    })
                    .collect()
            }
            NameSearchKind::Title => (self.titles.iter())
                .map(|title| {
                    let name = text(&title.name);
                    let name = name.or_else(|| title.plain_name().map(str::to_owned));
                    (title.id.clone(), name)
                })
                .collect(),
            NameSearchKind::Gift => (content.claims.keys())
                .filter_map(|key| Some((key.to_owned(), self.claim_text(content.claims.get(key)?))))
                .collect(),
            NameSearchKind::Costume => {
                let costumes = self.entry.players().costumes();
                (costumes.skin_names())
                    .filter(|name| costumes.skin(name).is_some_and(|skin| skin.class.is_some()))
                    .map(|name| {
                        let shown = self.collectable_text(collection_type::SKIN, name);
                        (name.to_owned(), shown)
                    })
                    .collect()
            }
            NameSearchKind::Collectable => {
                let kind = within.and_then(|kind| kind.parse::<CollectionKindName>().ok());
                match kind.ok_or("no collection kind of that name")? {
                    CollectionKindName::Recipe => (content.recipes.iter())
                        .filter(|recipe| recipe.needs_unlock)
                        .map(|recipe| (format!("recipes/{}", recipe.id), self.recipe_text(recipe)))
                        .collect(),
                    kind => (self
                        .entry
                        .players()
                        .collectables_of(kind.kind())
                        .into_iter())
                    .map(|key| (key.to_owned(), self.collectable_text(kind.kind(), key)))
                    .collect(),
                }
            }
            NameSearchKind::GemAbility => {
                let gems = content
                    .items
                    .under("item/gem/")
                    .filter(|def| def.gem.is_some());
                let mut abilities: Vec<Named> = gems
                    .filter_map(|def| {
                        let shown = content.item_name(def).map(str::to_owned);
                        Some((GemName::of(&def.path)?.ability?, shown))
                    })
                    .collect();
                abilities.sort();
                abilities.dedup_by(|a, b| a.0 == b.0);
                abilities
            }
            NameSearchKind::Product
            | NameSearchKind::Entitlement
            | NameSearchKind::Dungeon
            | NameSearchKind::Command
            | NameSearchKind::PvpMap => Vec::new(),
        };
        Ok(names)
    }

    /// The claim templates of `names` an admin's gift gives ([`WorldHost::gives_template`]).
    pub(crate) fn gifts_among(&self, mut names: Vec<Named>) -> Vec<Named> {
        let now = self.registry.wall_ms(Instant::now());
        names.retain(|(key, _)| self.gives_template(key, now));
        names
    }

    pub(crate) fn item_text(&self, path: &str) -> Option<String> {
        item_name(self.registry.content(), path)
    }

    /// What the collectable `key` of the `KCollectionType` `kind` is called.
    pub(super) fn collectable_text(&self, kind: i64, key: &str) -> Option<String> {
        collectable_name(self.registry.content(), self.entry.players(), kind, key)
    }

    /// What `recipe` makes.
    fn recipe_text(&self, recipe: &Recipe) -> Option<String> {
        let content = self.registry.content();
        recipe.results.iter().find_map(|made| match made.kind {
            result::PREFAB => self.item_text(&made.prefab),
            result::COLLECTABLE => {
                self.collectable_text(made.collectable.kind, &made.collectable.key)
            }
            result::TITLE => {
                let title = self.titles.get(&made.title)?;
                content.text(&title.name).map(str::to_owned)
            }
            _ => None,
        })
    }

    /// `claim`'s own text, or what it gives first.
    pub(super) fn claim_text(&self, claim: &Claim) -> Option<String> {
        let content = self.registry.content();
        let sections = binfab::parse_sections(&claim.object).sections;
        let own = (sections.iter().flat_map(|section| &section.fields))
            .filter_map(|field| field.value.as_str())
            .filter(|key| key.starts_with('$'))
            .find_map(|key| content.text(key));
        let given = || {
            let (item, _) = claim.items.first()?;
            self.item_text(item)
        };
        let collected = || {
            let first = claim.collectables.first()?;
            self.collectable_text(first.kind, &first.key)
        };
        own.map(str::to_owned).or_else(given).or_else(collected)
    }
}

/// What the item at `path` is called.
pub(crate) fn item_name(content: &WorldContent, path: &str) -> Option<String> {
    let name = content.item_name(content.items.get(path)?);
    name.filter(|name| !name.is_empty()).map(str::to_owned)
}

/// What the collectable `key` of the `KCollectionType` `kind` is called.
pub(crate) fn collectable_name(
    content: &WorldContent,
    players: &PlayerBuilder,
    kind: i64,
    key: &str,
) -> Option<String> {
    let key = match kind {
        collection_type::EQUIPMENT_APPEARANCE => &players.looks().style(key)?.appearance.name_key,
        collection_type::SKIN => &players.costumes().skin(key)?.name_key,
        collection_type::SECONDARY_SKIN => &players.costumes().secondary(key)?.name_key,
        _ => return item_name(content, key),
    };
    content.text(key).map(str::to_owned)
}

/// The name of the progression node `node`: the language keys it as `$<node>.name`, as
/// `$<node>_name` or with `_` for its dots.
fn star_text(content: &WorldContent, node: &str) -> Option<String> {
    let flat = node.replace('.', "_");
    [
        format!("${node}.name"),
        format!("${node}_name"),
        format!("${flat}_name"),
    ]
    .iter()
    .find_map(|key| content.text(key))
    .map(str::to_owned)
}
