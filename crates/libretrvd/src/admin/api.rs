//! The admin methods of the HTTP API (`crate::web::api`): its switch and its apps.

use libretrv_admin::{
    AdminError, ApiApp, ApiAppAddParams, ApiAppEditParams, ApiAppIssued, ApiAppLimitParams,
    ApiAppParams, ApiAppSecretParams, ApiAppSwitchParams, ApiAppUsage, ApiAppUsageParams,
    ApiOpenIdKeyParams, ApiPart, ApiPartInfo, ApiScope, ApiSetParams, ApiStatus, Timestamp,
    to_result,
};
use libretrv_store::auth::digest;
use libretrv_store::oauth::{App, AppEdit, NewApp};
use libretrv_store::{Actor, SiteSetting};
use serde_json::Value;
use tracing::info;

use super::Backend;
use crate::web::api::made;

/// The start of an app's id and of its secret.
pub(super) const CLIENT: &str = "trv-";
pub(crate) const SECRET: &str = "trvs_";

pub(super) fn shown(app: App) -> ApiApp {
    let old = app.old_secret.map(|(_, until)| until);
    let old = old.filter(|until| *until > time::OffsetDateTime::now_utc());
    ApiApp {
        id: app.id,
        client_id: app.client_id,
        name: app.name,
        about: app.about,
        homepage: app.homepage,
        redirects: app.redirects,
        scopes: app.scopes,
        public: app.secret.is_none(),
        on: app.disabled_at.is_none(),
        created_at: Timestamp::from_unix_seconds(app.created_at.unix_timestamp())
            .unwrap_or_else(Timestamp::now),
        players: app.players,
        per_minute: app.per_minute,
        owner: app.owner.map(super::admin_account),
        verified: app.verified,
        old_secret_until: old.and_then(|at| Timestamp::from_unix_seconds(at.unix_timestamp())),
    }
}

fn names_of(mut scopes: Vec<ApiScope>) -> Vec<String> {
    scopes.sort_unstable();
    scopes.dedup();
    scopes.iter().map(ToString::to_string).collect()
}

pub(super) fn no_random(error: crate::token::RandomError) -> AdminError {
    AdminError::internal(error.to_string())
}

impl Backend {
    /// `api.status`.
    pub(super) async fn api_status(&self) -> Result<Value, AdminError> {
        let apps = self.store(|store| Ok(store.oauth().apps()?)).await?;
        let site = self.shared.auth.public_url.as_deref();
        to_result(&ApiStatus {
            on: self.shared.api_on(),
            switched: self.shared.web_sign_ups.setup().api.is_some(),
            address: site.map(|site| format!("{site}/api")),
            parts: ApiPart::all()
                .filter(|part| self.shared.api_has(*part))
                .map(|part| ApiPartInfo {
                    name: part.name().to_owned(),
                    text: part.text().to_owned(),
                    scope: matches!(part, ApiPart::Own(_)),
                    on: self.shared.api_part_on(part),
                })
                .collect(),
            apps: apps.into_iter().map(shown).collect(),
        })
    }

    /// `api.set`.
    pub(super) async fn api_set(
        &self,
        actor: Actor,
        params: ApiSetParams,
    ) -> Result<Value, AdminError> {
        let on = params.on;
        if !params.parts.is_empty() {
            return self.api_set_parts(actor, params).await;
        }
        self.store(move |store| {
            let switch = [(SiteSetting::Api, Some(if on { "1" } else { "0" }))];
            Ok(store.moderation().set_site_settings(actor, &switch)?)
        })
        .await?;
        (self.shared.web_sign_ups).set_setup(|setup| setup.api = Some(on));
        info!(on, "an admin switched the API");
        self.api_status().await
    }

    async fn api_set_parts(
        &self,
        actor: Actor,
        ApiSetParams { on, parts }: ApiSetParams,
    ) -> Result<Value, AdminError> {
        let off = ApiPart::all().filter(|part| {
            if parts.contains(part) {
                !on
            } else {
                !self.shared.api_part_switched(*part)
            }
        });
        let off: Vec<ApiPart> = off.collect();
        let kept = match &*off {
            [] => "none".to_owned(),
            off => off
                .iter()
                .map(|part| part.name())
                .collect::<Vec<_>>()
                .join(" "),
        };
        self.store(move |store| {
            let switch = [(SiteSetting::ApiOff, Some(kept.as_str()))];
            Ok(store.moderation().set_site_settings(actor, &switch)?)
        })
        .await?;
        (self.shared.web_sign_ups).set_setup(|setup| setup.api_off = Some(off));
        info!(on, ?parts, "an admin switched parts of the API");
        self.api_status().await
    }

    /// `api.app_add`.
    pub(super) async fn api_app_add(
        &self,
        actor: Actor,
        params: ApiAppAddParams,
    ) -> Result<Value, AdminError> {
        let mut id = [0u8; 12];
        crate::token::fill_random(&mut id).map_err(no_random)?;
        let client_id = format!("{CLIENT}{}", hex::encode(id));
        let secret = (!params.public).then(|| made(SECRET));
        let secret = secret.transpose().map_err(no_random)?;
        let hash = secret.as_ref().map(|secret| digest(secret));
        let made = self
            .store(move |store| {
                let homepage = params.homepage.map(String::from);
                let redirects = params.redirects.into_iter().map(String::from);
                let app = NewApp {
                    client_id: &client_id,
                    name: params.name.trim(),
                    about: params.about.trim(),
                    homepage: homepage.as_deref(),
                    secret: hash,
                    redirects: &redirects.collect::<Vec<_>>(),
                    scopes: &names_of(params.scopes),
                };
                Ok(store.oauth().add_app(actor, &app)?)
            })
            .await?;
        info!(app = made.id, "an admin registered an app");
        to_result(&ApiAppIssued {
            app: shown(made),
            secret: secret.map(|secret| secret.to_string()),
        })
    }

    /// `api.app_edit`.
    pub(super) async fn api_app_edit(
        &self,
        actor: Actor,
        params: ApiAppEditParams,
    ) -> Result<Value, AdminError> {
        let app = self
            .store(move |store| {
                let homepage = params.homepage.map(String::from);
                let homepage = match (&homepage, params.no_homepage) {
                    (None, false) => None,
                    (page, _) => Some(page.as_deref()),
                };
                let redirects: Option<Vec<String>> = params
                    .redirects
                    .map(|list| list.into_iter().map(String::from).collect());
                let scopes = params.scopes.map(names_of);
                let edit = AppEdit {
                    name: params.name.as_deref().map(str::trim),
                    about: params.about.as_deref().map(str::trim),
                    homepage,
                    redirects: redirects.as_deref(),
                    scopes: scopes.as_deref(),
                };
                Ok(store.oauth().edit_app(actor, params.id, &edit)?)
            })
            .await?;
        info!(app = app.id, "an admin changed an app");
        to_result(&shown(app))
    }

    /// `api.app_switch`.
    pub(super) async fn api_app_switch(
        &self,
        actor: Actor,
        params: ApiAppSwitchParams,
    ) -> Result<Value, AdminError> {
        let app = self
            .store(move |store| Ok(store.oauth().switch_app(actor, params.id, params.on)?))
            .await?;
        info!(app = app.id, on = params.on, "an admin switched an app");
        to_result(&shown(app))
    }

    /// `api.app_limit`.
    pub(super) async fn api_app_limit(
        &self,
        actor: Actor,
        ApiAppLimitParams { id, per_minute }: ApiAppLimitParams,
    ) -> Result<Value, AdminError> {
        let app = self
            .store(move |store| Ok(store.oauth().limit_app(actor, id, per_minute)?))
            .await?;
        info!(app = app.id, ?per_minute, "an admin gave an app its limit");
        to_result(&shown(app))
    }

    /// `api.app_secret`.
    pub(super) async fn api_app_secret(
        &self,
        actor: Actor,
        ApiAppSecretParams { id, keep_hours }: ApiAppSecretParams,
    ) -> Result<Value, AdminError> {
        let secret = made(SECRET).map_err(no_random)?;
        let hash = digest(&secret);
        let keep = time::Duration::hours(keep_hours.into());
        let app = self
            .store(move |store| Ok(store.oauth().renew_secret(actor, id, hash, keep)?))
            .await?;
        info!(
            app = app.id,
            keep_hours, "an admin gave an app another secret"
        );
        to_result(&ApiAppIssued {
            app: shown(app),
            secret: Some(secret.to_string()),
        })
    }

    /// `api.app_usage`.
    pub(super) async fn api_app_usage(
        &self,
        ApiAppUsageParams { id, days }: ApiAppUsageParams,
    ) -> Result<Value, AdminError> {
        self.shared.api_usage.flush(&self.shared.store).await;
        let used = self
            .store(move |store| {
                store.oauth().app_of_id(id)?;
                let today = time::OffsetDateTime::now_utc().date();
                Ok(store.oauth().use_of(id, today, days)?)
            })
            .await?;
        to_result(&ApiAppUsage {
            id,
            days: crate::web::api::days_shown(used),
        })
    }

    /// `api.openid_key`.
    pub(super) async fn api_openid_key(
        &self,
        actor: Actor,
        ApiOpenIdKeyParams { drop_old }: ApiOpenIdKeyParams,
    ) -> Result<Value, AdminError> {
        let shared = &self.shared;
        to_result(&shared.openid.renew(shared, actor, drop_old).await?)
    }

    /// `api.app_remove`.
    pub(super) async fn api_app_remove(
        &self,
        actor: Actor,
        params: ApiAppParams,
    ) -> Result<Value, AdminError> {
        let app = self
            .store(move |store| Ok(store.oauth().remove_app(actor, params.id)?))
            .await?;
        info!(app = app.id, "an admin removed an app");
        to_result(&shown(app))
    }
}
