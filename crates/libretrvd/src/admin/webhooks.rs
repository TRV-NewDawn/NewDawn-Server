//! The admin methods of the webhooks (`crate::webhooks`).

use libretrv_admin::webhooks::{
    HookFormat, WebhookInfo, WebhookParams, WebhookSaveParams, WebhookSwitchParams, WebhookTested,
    Webhooks,
};
use libretrv_admin::{AdminError, Timestamp, to_result};
use libretrv_store::webhooks::{self, Hook, NewHook};
use libretrv_store::{Actor, EventKind};
use serde_json::Value;
use time::OffsetDateTime;

use super::Backend;
use super::admins::row_id;
use crate::webhooks::{host_of, new_key};

fn info(hook: Hook) -> WebhookInfo {
    let at = |at: OffsetDateTime| Timestamp::from_unix_seconds(at.unix_timestamp());
    WebhookInfo {
        id: hook.id.unsigned_abs(),
        name: hook.name,
        host: hook.host,
        format: match hook.format {
            webhooks::HookFormat::Json => HookFormat::Json,
            webhooks::HookFormat::Discord => HookFormat::Discord,
        },
        kinds: hook.kinds.iter().map(|kind| kind.to_string()).collect(),
        by: hook.created_by,
        on: hook.on,
        sent: hook.sent_at.and_then(at),
        tries: hook.tries,
        next: hook.next_at.filter(|_| hook.on).and_then(at),
        why: hook.why,
    }
}

impl Backend {
    /// `webhook.list`, and what the others return; `secret` is the one just made.
    pub(super) async fn webhooks(&self, secret: Option<String>) -> Result<Value, AdminError> {
        let hooks = self.store(|store| Ok(store.webhooks().list()?)).await?;
        let told = EventKind::ALL.iter().filter(|kind| kind.is_for_staff());
        to_result(&Webhooks {
            webhooks: hooks.into_iter().map(info).collect(),
            kinds: told.map(ToString::to_string).collect(),
            secret,
        })
    }

    /// `webhook.save`.
    pub(super) async fn save_webhook(
        &self,
        actor: Actor,
        params: WebhookSaveParams,
    ) -> Result<Value, AdminError> {
        let mut kinds: Vec<EventKind> = Vec::new();
        for kind in &params.kinds {
            let kind = kind
                .parse()
                .ok()
                .filter(|kind: &EventKind| kind.is_for_staff());
            let kind =
                kind.ok_or_else(|| AdminError::invalid_params("there is no such kind of event"))?;
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        let to = match params.url {
            None if params.id.is_none() => {
                return Err(AdminError::invalid_params(
                    "a new webhook needs its address",
                ));
            }
            None => None,
            Some(url) => {
                let url = url.0.trim().to_owned();
                let host = host_of(&url).map_err(AdminError::invalid_params)?;
                Some((url, host))
            }
        };
        let hook = NewHook {
            name: params.name.trim().to_owned(),
            to,
            format: match params.format {
                HookFormat::Json => webhooks::HookFormat::Json,
                HookFormat::Discord => webhooks::HookFormat::Discord,
            },
            kinds,
        };
        if let Some(id) = params.id.map(row_id) {
            self.store(move |store| Ok(store.webhooks().edit(actor, id, &hook)?))
                .await?;
            return self.webhooks(None).await;
        }
        let key = new_key().map_err(AdminError::internal)?;
        let by = self.author(actor).await?;
        let kept = key.clone();
        self.store(move |store| Ok(store.webhooks().add(actor, &by, &hook, &kept)?))
            .await?;
        self.webhooks(Some(key)).await
    }

    /// `webhook.secret`.
    pub(super) async fn webhook_secret(
        &self,
        actor: Actor,
        params: WebhookParams,
    ) -> Result<Value, AdminError> {
        let key = new_key().map_err(AdminError::internal)?;
        let (id, kept) = (row_id(params.id), key.clone());
        self.store(move |store| Ok(store.webhooks().set_key(actor, id, &kept)?))
            .await?;
        self.webhooks(Some(key)).await
    }

    /// `webhook.switch`.
    pub(super) async fn switch_webhook(
        &self,
        actor: Actor,
        params: WebhookSwitchParams,
    ) -> Result<Value, AdminError> {
        let id = row_id(params.id);
        self.store(move |store| Ok(store.webhooks().switch(actor, id, params.on)?))
            .await?;
        self.webhooks(None).await
    }

    /// `webhook.test`.
    pub(super) async fn test_webhook(&self, params: WebhookParams) -> Result<Value, AdminError> {
        let id = row_id(params.id);
        let hook = self
            .store(move |store| Ok(store.webhooks().get(id)?))
            .await?;
        let refused = self.shared.test_hook(&hook).await.err();
        to_result(&WebhookTested {
            ok: refused.is_none(),
            why: refused.unwrap_or_default(),
        })
    }

    /// `webhook.delete`.
    pub(super) async fn delete_webhook(
        &self,
        actor: Actor,
        params: WebhookParams,
    ) -> Result<Value, AdminError> {
        let id = row_id(params.id);
        self.store(move |store| Ok(store.webhooks().delete(actor, id)?))
            .await?;
        self.webhooks(None).await
    }
}
