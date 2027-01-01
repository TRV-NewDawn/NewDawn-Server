//! `name.search`: the names the setting methods take, from the tables those methods check.

use libretrv_admin::results::{NameMatch, NameMatches};
use libretrv_admin::{AdminError, NameSearchKind, NameSearchParams, Request, to_result};
use serde_json::{Value, json};

use super::{Backend, JobError};
use crate::world::host::Named;

/// How many names `name.search` returns when it is not told.
const NAME_SEARCH_LIMIT: u32 = 30;

impl Backend {
    pub(super) async fn name_search(&self, params: NameSearchParams) -> Result<Value, AdminError> {
        let NameSearchParams {
            kind,
            query,
            within,
            limit,
        } = params;
        let mut names = self.names_of(kind, within.clone()).await?;
        let query = query.trim().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        names.retain(|(name, text)| {
            let text = text.as_deref().unwrap_or_default();
            let found = format!("{name}\n{text}").to_lowercase();
            words.iter().all(|word| found.contains(word))
                && setting(kind, within.as_deref(), name).is_ok()
        });
        if kind == NameSearchKind::Gift {
            names = self
                .world(move |_, host| Ok(host.gifts_among(names)))
                .await?;
        }
        names.sort_by_key(|(name, _)| !name.to_lowercase().starts_with(&query));
        let total = u32::try_from(names.len()).unwrap_or(u32::MAX);
        let limit = usize::try_from(limit.unwrap_or(NAME_SEARCH_LIMIT)).unwrap_or(usize::MAX);
        let names = (names.into_iter().take(limit))
            .map(|(name, text)| NameMatch { name, text })
            .collect();
        to_result(&NameMatches { names, total })
    }

    async fn names_of(
        &self,
        kind: NameSearchKind,
        within: Option<String>,
    ) -> Result<Vec<Named>, AdminError> {
        let content = self.shared.world_content.get();
        let product = |product: &crate::world::content::Product| {
            let text = content.text(&product.keys[0]).map(str::to_owned);
            (product.id.clone(), text)
        };
        let unnamed = |names: Vec<String>| names.into_iter().map(|name| (name, None)).collect();
        Ok(match kind {
            NameSearchKind::Product => self.shared.catalog.products().map(product).collect(),
            NameSearchKind::Entitlement => self.shared.catalog.lists().map(product).collect(),
            NameSearchKind::Dungeon => unnamed(self.shared.threads.dungeon_kits()),
            NameSearchKind::PvpMap => {
                let games = self.shared.minigames.as_ref();
                unnamed(
                    games
                        .map(|games| games.pvp_maps().to_vec())
                        .unwrap_or_default(),
                )
            }
            NameSearchKind::Command => (crate::chat::commands().into_iter())
                .map(|(name, usage)| {
                    let usage = usage.trim_start_matches("Usage: ");
                    (name.to_owned(), Some(usage.to_owned()))
                })
                .collect(),
            _ => {
                self.world(move |_, host| {
                    host.names_of(kind, within.as_deref())
                        .map_err(JobError::Refused)
                })
                .await?
            }
        })
    }
}

/// The request that sets `name` of `kind`, or why the protocol refuses such a name: the tables
/// hold some no request can carry.
fn setting(kind: NameSearchKind, within: Option<&str>, name: &str) -> Result<Request, AdminError> {
    let (method, params) = match kind {
        NameSearchKind::Star => (
            "progression.set",
            json!({"account": 1, "system": within, "node": name, "action": "unlock"}),
        ),
        NameSearchKind::Adventure => ("adventures.grant", json!({"account": 1, "id": name})),
        NameSearchKind::StoryStep => ("goldenthread.set", json!({"account": 1, "step": name})),
        NameSearchKind::Counter => (
            "metrics.set",
            json!({"account": 1, "metric": name, "value": 0}),
        ),
        NameSearchKind::Badge => (
            "badges.grant",
            json!({"account": 1, "group": name, "rank": 0}),
        ),
        NameSearchKind::Title => ("titles.grant", json!({"account": 1, "title": name})),
        NameSearchKind::Gift => ("claims.grant", json!({"account": 1, "key": name})),
        NameSearchKind::Product => ("store.grant", json!({"account": 1, "product": name})),
        NameSearchKind::Entitlement => ("store.grant", json!({"account": 1, "entitlement": name})),
        NameSearchKind::Dungeon => ("world.dungeon_place", json!({"world": 1, "kit": name})),
        NameSearchKind::Costume => (
            "puppet.act",
            json!({"puppet": 1, "action": {"kind": "costume", "costume": name}}),
        ),
        NameSearchKind::Command => ("player.command", json!({"account": 1, "line": name})),
        NameSearchKind::Collectable => (
            "collection.grant",
            json!({"account": 1, "kind": within, "prefab": name}),
        ),
        NameSearchKind::GemAbility => ("gem.grant", json!({"account": 1, "ability": name})),
        NameSearchKind::PvpMap => ("pvp.open", json!({"mode": "ctf", "map": name})),
    };
    let request = Request::from_method_params(method, Some(params))?;
    request.validate()?;
    Ok(request)
}
