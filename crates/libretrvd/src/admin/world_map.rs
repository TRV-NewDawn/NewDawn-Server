//! The admin methods of the world maps (`crate::web::map`).

use std::sync::Arc;

use libretrv_admin::world_map::{MapEndParams, MapLink, MapLinkParams, MapLinks, WorldMapParams};
use libretrv_admin::{AdminError, Timestamp, WorldRef, to_result};
use libretrv_store::{Actor, World};
use serde_json::Value;
use time::{Duration, OffsetDateTime};

use super::admins::row_id;
use super::{Backend, admin_kind, admin_world, resolve_world};
use crate::web::map::{ROOT, Seen, look};
use crate::web::session::new_token;

impl Backend {
    /// The map of the world `target` names, which has to be served now: looking wakes none.
    async fn map_of(&self, target: WorldRef) -> Result<(World, Arc<Seen>), AdminError> {
        let world = self
            .store(move |store| resolve_world(store, &target))
            .await?;
        let closed = || {
            AdminError::invalid_state(format!(
                "world #{} {:?} is not open now",
                world.id, world.name
            ))
        };
        if admin_kind(world.kind).is_none() {
            return Err(closed());
        }
        match look(&self.shared, world.id).await {
            Ok(Some(seen)) => Ok((world, seen)),
            Ok(None) => Err(closed()),
            Err(_) => Err(AdminError::invalid_state(
                "the world does not answer now; try again",
            )),
        }
    }

    /// `world.map`.
    pub(super) async fn world_map(&self, params: WorldMapParams) -> Result<Value, AdminError> {
        let (_, seen) = self.map_of(params.world).await?;
        to_result(&seen.map(params.places_only))
    }

    /// `world.map_links`, and what the others return.
    pub(super) async fn map_links(&self) -> Result<Value, AdminError> {
        let site = self.shared.auth.public_url.clone().unwrap_or_default();
        let site = site.trim_end_matches('/').to_owned();
        let now = OffsetDateTime::now_utc();
        let links = self
            .store(move |store| Ok(store.maps().links(now)?))
            .await?;
        let at = |at: OffsetDateTime| Timestamp::from_unix_seconds(at.unix_timestamp());
        let links = links.into_iter().map(|link| MapLink {
            id: link.id.unsigned_abs(),
            world: admin_world(link.world),
            world_name: link.world_name,
            url: format!("{site}{ROOT}{}", link.key),
            by: link.created_by,
            made: at(link.created_at),
            ends: at(link.ends_at),
        });
        to_result(&MapLinks {
            links: links.collect(),
        })
    }

    /// `world.map_link`.
    pub(super) async fn make_map_link(
        &self,
        actor: Actor,
        params: MapLinkParams,
    ) -> Result<Value, AdminError> {
        let (world, _) = self.map_of(params.world).await?;
        let key = new_token().map_err(|error| AdminError::internal(error.to_string()))?;
        let by = self.author(actor).await?;
        let now = OffsetDateTime::now_utc();
        let ends = now + Duration::hours(i64::from(params.hours));
        self.store(move |store| {
            Ok(store
                .maps()
                .link(actor, &by, (world.id, &key), (now, ends))?)
        })
        .await?;
        self.shared.maps.renew();
        self.map_links().await
    }

    /// `world.map_end`.
    pub(super) async fn end_map_link(
        &self,
        actor: Actor,
        params: MapEndParams,
    ) -> Result<Value, AdminError> {
        let id = row_id(params.id);
        self.store(move |store| Ok(store.maps().end(actor, id)?))
            .await?;
        self.shared.maps.renew();
        self.map_links().await
    }
}
