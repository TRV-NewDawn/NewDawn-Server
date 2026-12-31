//! The admin methods of what the launcher is told about mods, Discord and the next build
//! (`crate::web::launcher`).

use std::sync::Arc;

use libretrv_admin::results::{BannedMod, BannedMods};
use libretrv_admin::{
    AdminError, ChatLinksParams, DiscordAppParams, LauncherColoursParams, ModAllowParams,
    ModBanParams, NextBuildParams, to_result,
};
use libretrv_store::moderation::BANNED_MODS_MAX;
use libretrv_store::{Actor, SiteSetting, Store, StoreError};
use serde_json::Value;

use super::Backend;

/// The kept list; one that cannot be read bans nothing.
pub(crate) fn read(kept: Option<String>) -> Vec<BannedMod> {
    let Some(kept) = kept else { return Vec::new() };
    serde_json::from_str(&kept).unwrap_or_else(|error| {
        tracing::error!(%error, "the list of banned mods cannot be read, so no mod is banned");
        Vec::new()
    })
}

fn kept(store: &mut Store) -> Result<Vec<BannedMod>, StoreError> {
    let list = store.moderation().site_setting(SiteSetting::BannedMods)?;
    Ok(read(list))
}

/// The ban of `params`, as the launcher reads it.
fn ban(params: ModBanParams, number: u32) -> Result<BannedMod, &'static str> {
    let text = |text: Option<String>| {
        text.map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    };
    let fits = |text: &str, most: usize| {
        text.chars().count() <= most && !text.chars().any(char::is_control)
    };
    let name = text(Some(params.name)).filter(|name| fits(name, 60));
    let name = name.ok_or("a name is 1 to 60 characters")?;
    let why = text(params.why);
    if !why.as_ref().is_none_or(|why| fits(why, 120)) {
        return Err("a reason is at most 120 characters");
    }
    let id = text(params.id);
    let part = |part: &str| !part.is_empty() && part != "." && part != ".." && !part.contains('/');
    let is_id = |id: &String| {
        fits(id, 255)
            && !id.contains('\\')
            && (id.split_once('/')).is_some_and(|(owner, name)| part(owner) && part(name))
    };
    if !id.as_ref().is_none_or(is_id) {
        return Err("a mod's id is owner/name, as in its address on the Mods hub");
    }
    let sha256 = text(params.sha256).map(|hash| hash.to_ascii_lowercase());
    let is_hash = |hash: &String| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
    if !sha256.as_ref().is_none_or(is_hash) {
        return Err("a SHA-256 is 64 hexadecimal digits");
    }
    let path = text(params.path).map(|path| path.replace('\\', "/"));
    if !path.as_ref().is_none_or(|path| fits(path, 255)) {
        return Err("a path is at most 255 characters");
    }
    if id.is_none() && sha256.is_none() && path.is_none() {
        return Err("name the mod, a SHA-256 or a path");
    }
    Ok(BannedMod {
        number,
        name,
        why,
        id,
        sha256,
        path,
    })
}

/// The two colours of `kept`, `#rrggbb #rrggbb`.
pub(crate) fn colours(kept: &str) -> Option<[String; 2]> {
    let is_one = |text: &str| {
        let digits = text.strip_prefix('#');
        digits.is_some_and(|text| text.len() == 6 && text.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    let (accent, main) = kept.split_once(' ')?;
    (is_one(accent) && is_one(main)).then(|| [accent, main].map(str::to_ascii_lowercase))
}

impl Backend {
    /// `site.launcher_colours`.
    pub(super) async fn launcher_colours(
        &self,
        actor: Actor,
        params: LauncherColoursParams,
    ) -> Result<Value, AdminError> {
        let picked = match (params.accent, params.main) {
            (None, None) => None,
            (Some(accent), Some(main)) => {
                let read = colours(&format!("{accent} {main}"));
                let why = "a colour is like #ffc526";
                Some(read.ok_or_else(|| AdminError::invalid_params(why))?)
            }
            _ => return Err(AdminError::invalid_params("set both colours, or neither")),
        };
        let kept = picked.as_ref().map(|picked| picked.join(" "));
        self.store(move |store| {
            let settings = [(SiteSetting::LauncherColours, kept.as_deref())];
            Ok(store.moderation().set_site_settings(actor, &settings)?)
        })
        .await?;
        (self.shared.moderation).set_site(|site| site.launcher_colours = picked);
        to_result(&self.server_state().await?)
    }

    /// `site.discord_app`.
    pub(super) async fn discord_app(
        &self,
        actor: Actor,
        params: DiscordAppParams,
    ) -> Result<Value, AdminError> {
        let app = params.app;
        let is_app = |app: &String| {
            (15..=20).contains(&app.len()) && app.bytes().all(|b| b.is_ascii_digit())
        };
        if !app.as_ref().is_none_or(is_app) {
            return Err(AdminError::invalid_params(
                "an application id is 15 to 20 digits",
            ));
        }
        let kept = app.clone();
        self.store(move |store| {
            let settings = [(SiteSetting::DiscordApp, kept.as_deref())];
            Ok(store.moderation().set_site_settings(actor, &settings)?)
        })
        .await?;
        (self.shared.moderation).set_site(|site| site.discord_app = app);
        to_result(&self.server_state().await?)
    }

    /// `site.next_build`.
    pub(super) async fn next_build(
        &self,
        actor: Actor,
        params: NextBuildParams,
    ) -> Result<Value, AdminError> {
        let build = params.build;
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        let is_build = |build: &String| {
            (1..=100).contains(&build.len()) && !build.starts_with('.') && build.chars().all(plain)
        };
        if !build.as_ref().is_none_or(is_build) {
            return Err(AdminError::invalid_params(
                "a build's name has letters, digits, dots, dashes and underscores",
            ));
        }
        let kept = build.clone();
        self.store(move |store| {
            let settings = [(SiteSetting::NextBuild, kept.as_deref())];
            Ok(store.moderation().set_site_settings(actor, &settings)?)
        })
        .await?;
        (self.shared.moderation).set_site(|site| site.next_build = build);
        to_result(&self.server_state().await?)
    }

    /// `site.chat_links`.
    pub(super) async fn chat_links(
        &self,
        actor: Actor,
        params: ChatLinksParams,
    ) -> Result<Value, AdminError> {
        let sites = (params.sites.as_deref())
            .map(crate::chat_links::sites)
            .transpose()
            .map_err(AdminError::invalid_params)?;
        let kept = sites.as_ref().map(|sites| sites.join(" "));
        self.store(move |store| {
            let settings = [(SiteSetting::ChatLinks, kept.as_deref())];
            Ok(store.moderation().set_site_settings(actor, &settings)?)
        })
        .await?;
        (self.shared.moderation).set_site(|site| site.chat_links = sites);
        to_result(&self.server_state().await?)
    }

    /// `mods.banned`.
    pub(super) fn banned_mods(&self) -> Result<Value, AdminError> {
        let mods = self.shared.moderation.site().banned_mods;
        to_result(&BannedMods {
            mods: mods.to_vec(),
        })
    }

    /// `mods.ban`.
    pub(super) async fn ban_mod(
        &self,
        actor: Actor,
        params: ModBanParams,
    ) -> Result<Value, AdminError> {
        self.change_bans(actor, "mods.ban", |list| {
            let number = list.iter().map(|one| one.number).max().unwrap_or(0) + 1;
            let new = ban(params, number).map_err(AdminError::invalid_params)?;
            let same = |one: &BannedMod| {
                (&one.id, &one.sha256, &one.path) == (&new.id, &new.sha256, &new.path)
            };
            if list.iter().any(same) {
                return Err(AdminError::invalid_state("that is banned already"));
            }
            let note = format!("banned {}", new.name);
            list.push(new);
            Ok(note)
        })
        .await
    }

    /// `mods.allow`.
    pub(super) async fn allow_mod(
        &self,
        actor: Actor,
        params: ModAllowParams,
    ) -> Result<Value, AdminError> {
        self.change_bans(actor, "mods.allow", move |list| {
            let at = list.iter().position(|one| one.number == params.number);
            let at = at.ok_or_else(|| AdminError::not_found("no ban has that number"))?;
            Ok(format!("allowed {}", list.remove(at).name))
        })
        .await
    }

    async fn change_bans(
        &self,
        actor: Actor,
        action: &'static str,
        change: impl FnOnce(&mut Vec<BannedMod>) -> Result<String, AdminError> + Send + 'static,
    ) -> Result<Value, AdminError> {
        let moderation = &self.shared.moderation;
        let list = self
            .store(move |store| {
                let mut list = kept(store)?;
                let note = match change(&mut list) {
                    Ok(note) => note,
                    Err(refused) => return Ok(Err(refused)),
                };
                let json = serde_json::to_string(&list)
                    .map_err(|error| StoreError::InvalidInput(error.to_string()))?;
                if json.chars().count() > BANNED_MODS_MAX {
                    return Ok(Err(AdminError::invalid_state("the list is full")));
                }
                let json = (!list.is_empty()).then_some(json);
                let mut store = store.moderation();
                store.set_banned_mods(actor, action, &note, json.as_deref())?;
                Ok(Ok(list))
            })
            .await??;
        moderation.set_site(|site| site.banned_mods = Arc::new(list));
        self.banned_mods()
    }
}
