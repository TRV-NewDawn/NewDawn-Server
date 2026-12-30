//! The admin methods of the looks of players' names (`crate::world::host::name_styles`).

use libretrv_admin::results::{NameStyleLook, NameStyleReport, NameStyleSet};
use libretrv_admin::{AccountParams, AdminError, NameStyleParams, to_result};
use libretrv_store::{AccountId, Actor};
use serde_json::Value;

use super::{Backend, JobError, existing, label};
use crate::name_style::{Styled, prepare};
use crate::world::host::name_styles::NameStyle;

impl Backend {
    /// `account.name_style`: the style as it was written, and the name.
    pub(super) async fn name_style(&self, params: AccountParams) -> Result<Value, AdminError> {
        let id = self.account_id(params.account).await?;
        let report = self
            .for_account(id, move |store, host| {
                let account = existing(store, id)?;
                let style = host.stored_name_style(store, id);
                Ok(NameStyleReport {
                    account: label(&account),
                    name: account.display_name.unwrap_or_default(),
                    markup: style.markup,
                    css: style.css,
                })
            })
            .await?;
        to_result(&report)
    }

    /// `account.name_style_check`: the style as clients show it, or why they would not.
    pub(super) async fn name_style_check(
        &self,
        params: NameStyleParams,
    ) -> Result<Value, AdminError> {
        let id = self.account_id(params.account).await?;
        let looks = self
            .store(move |store| {
                let name = existing(store, id)?.display_name;
                checked(id, name.as_deref(), &params.markup, &params.css)
            })
            .await?;
        to_result(&NameStyleLook {
            markup: looks.markup,
            css: looks.css,
        })
    }

    /// `account.name_style_set`: gives the style, or with both texts empty the plain name back.
    pub(super) async fn name_style_set(
        &self,
        actor: Actor,
        params: NameStyleParams,
    ) -> Result<Value, AdminError> {
        let id = self.account_id(params.account).await?;
        let report = self
            .for_account(id, move |store, host| {
                let account = existing(store, id)?;
                let style = NameStyle {
                    name: account.display_name.clone().unwrap_or_default(),
                    markup: params.markup.trim().to_owned(),
                    css: params.css.trim().to_owned(),
                };
                let plain = style.markup.is_empty() && style.css.is_empty();
                if !plain {
                    let name = account.display_name.as_deref();
                    checked(id, name, &style.markup, &style.css)?;
                }
                let online = host.change_name_style(store, actor, id, style)?;
                Ok(NameStyleSet {
                    account: label(&account),
                    online,
                    plain,
                })
            })
            .await?;
        to_result(&report)
    }
}

fn checked(id: AccountId, name: Option<&str>, markup: &str, css: &str) -> Result<Styled, JobError> {
    let name = name.ok_or_else(|| JobError::Refused("the player has no name yet".to_owned()))?;
    prepare(id.0, name, markup, css).map_err(JobError::Refused)
}
