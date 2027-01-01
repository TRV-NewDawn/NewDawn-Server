//! `network.set`: how the server is shown on the Network's list.

use libretrv_admin::network::NetworkCard;
use libretrv_admin::{AdminError, to_result};
use libretrv_store::{Actor, SiteSecret, SiteSetting};
use serde_json::Value;

use super::Backend;
use crate::network::Kept;

impl Backend {
    pub(super) async fn set_network(
        &self,
        actor: Actor,
        card: NetworkCard,
    ) -> Result<Value, AdminError> {
        let kept = match self.shared.network.kept() {
            Some(kept) => kept.with(card),
            None => Kept::new(card).map_err(AdminError::internal)?,
        };
        let text = kept.text();
        let key = kept.secret();
        self.store(move |store| {
            let settings = [(SiteSetting::Network, Some(text.as_str()))];
            let secrets = [(SiteSecret::NetworkKey, Some(key.as_str()))];
            Ok(store.moderation().set_site(actor, &settings, &secrets)?)
        })
        .await?;
        self.shared.network.keep(kept);
        crate::network::tell(&self.shared).await;
        self.shared.network.something_changed();
        to_result(&self.shared.network.state())
    }
}
