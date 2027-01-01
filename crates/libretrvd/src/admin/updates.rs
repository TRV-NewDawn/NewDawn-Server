//! The admin methods of the update log that launchers show, which the Network passes on.

use libretrv_admin::{
    AdminError, Timestamp, Update, UpdateLog, UpdatePart, UpdatesDeleteParams, UpdatesSaveParams,
    to_result,
};
use libretrv_store::{Actor, Store, UPDATES_MAX};
use serde_json::Value;
use time::OffsetDateTime;

use super::Backend;

/// Up to `most` updates that the store keeps, the newest first.
pub(crate) fn load(store: &mut Store, most: i64) -> libretrv_store::Result<Vec<Update>> {
    let updates = store.updates().newest(most)?.into_iter().map(|one| Update {
        of: match one.part {
            libretrv_store::UpdatePart::Game => UpdatePart::Game,
            libretrv_store::UpdatePart::Launcher => UpdatePart::Launcher,
            libretrv_store::UpdatePart::Server => UpdatePart::Server,
        },
        version: one.version,
        title: one.title,
        at: (one.at).and_then(|ms| Timestamp::from_unix_seconds(ms.div_euclid(1000))),
        changes: serde_json::from_str(&one.changes).unwrap_or_default(),
    });
    Ok(updates.collect())
}

fn part(of: UpdatePart) -> libretrv_store::UpdatePart {
    match of {
        UpdatePart::Game => libretrv_store::UpdatePart::Game,
        UpdatePart::Launcher => libretrv_store::UpdatePart::Launcher,
        UpdatePart::Server => libretrv_store::UpdatePart::Server,
    }
}

impl Backend {
    /// `updates.list`.
    pub(super) async fn updates(&self) -> Result<Value, AdminError> {
        let read = self.store(|store| Ok(load(store, UPDATES_MAX)?));
        to_result(&UpdateLog {
            updates: read.await?,
        })
    }

    /// `updates.save`.
    pub(super) async fn save_updates(
        &self,
        actor: Actor,
        params: UpdatesSaveParams,
    ) -> Result<Value, AdminError> {
        let updates = params.updates.into_iter().map(|one| {
            Ok(libretrv_store::Update {
                part: part(one.of),
                version: one.version,
                title: one.title,
                at: one
                    .at
                    .map(|at| OffsetDateTime::from(at).unix_timestamp() * 1000),
                changes: serde_json::to_string(&one.changes)?,
            })
        });
        let updates = updates.collect::<Result<Vec<_>, serde_json::Error>>();
        let updates = updates.map_err(|error| AdminError::internal(error.to_string()))?;
        self.store(move |store| Ok(store.updates().save(actor, &updates)?))
            .await?;
        self.shared.network.something_changed();
        self.updates().await
    }

    /// `updates.delete`.
    pub(super) async fn delete_update(
        &self,
        actor: Actor,
        params: UpdatesDeleteParams,
    ) -> Result<Value, AdminError> {
        let (of, version) = (part(params.of), params.version);
        let deleted =
            self.store(move |store| Ok(store.updates().delete(actor, of, version.trim())?));
        if !deleted.await? {
            return Err(AdminError::not_found("the log has no such update"));
        }
        self.shared.network.something_changed();
        self.updates().await
    }
}
