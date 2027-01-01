//! The admin methods of the data files (`crate::data_files`).

use libretrv_admin::data_files::{
    DataCheckParams, DataChecked, DataRestoreParams, DataSaveParams, DataShowParams, DataText,
};
use libretrv_admin::{AdminError, to_result};
use libretrv_store::Actor;
use serde_json::Value;

use super::{Backend, audit};
use crate::reload::{self, DataError, NewText};

fn refused(refusal: DataError) -> AdminError {
    match refusal {
        DataError::Missing(why) => AdminError::not_found(why),
        DataError::Refused(why) => AdminError::invalid_state(why),
    }
}

impl Backend {
    /// `data.files`.
    pub(super) async fn data_files(&self) -> Result<Value, AdminError> {
        to_result(&reload::data_rows(&self.shared).await.map_err(refused)?)
    }

    /// `data.show`.
    pub(super) async fn data_file(&self, params: DataShowParams) -> Result<Value, AdminError> {
        let shown = reload::data_file(&self.shared, &params.file, params.which).await;
        to_result(&shown.map_err(refused)?)
    }

    /// `data.check`.
    pub(super) async fn check_data(&self, params: DataCheckParams) -> Result<Value, AdminError> {
        let checked = reload::check_data(&self.shared, &params.file, params.text).await;
        let (when, notes) = checked.map_err(refused)?;
        to_result(&DataChecked { when, notes })
    }

    /// `data.save`, audited.
    pub(super) async fn save_data(
        &self,
        actor: Actor,
        params: DataSaveParams,
    ) -> Result<Value, AdminError> {
        let note = format!("{} bytes", params.text.len());
        let new = NewText::Text(params.text);
        let file = params.file;
        self.change_data(actor, "data.save", file, (params.hash, new), note)
            .await
    }

    /// `data.restore`, audited.
    pub(super) async fn restore_data(
        &self,
        actor: Actor,
        params: DataRestoreParams,
    ) -> Result<Value, AdminError> {
        let note = match params.to {
            DataText::Before => "the text before the last change",
            _ => "the built-in text",
        };
        let new = (params.hash, NewText::Of(params.to));
        self.change_data(actor, "data.restore", params.file, new, note.to_owned())
            .await
    }

    async fn change_data(
        &self,
        actor: Actor,
        action: &'static str,
        file: String,
        (over, new): (Option<String>, NewText),
        note: String,
    ) -> Result<Value, AdminError> {
        let report = reload::save_data(&self.shared, &file, over.as_deref(), new)
            .await
            .map_err(refused)?;
        self.store(move |store| Ok(audit(store, actor, action, &file, &note)?))
            .await?;
        to_result(&report)
    }
}
