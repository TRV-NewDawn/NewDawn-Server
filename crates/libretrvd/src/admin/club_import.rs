//! `club.import`: a recorded club world in place of a club's.

use libretrv_admin::results::ClubImported;
use libretrv_admin::{AdminError, ClubImportParams, to_result};
use libretrv_store::{Actor, NewGround};
use libretrv_world::clubs::{ClubId, Rank};
use serde_json::Value;

use super::{Backend, JobError, admin_world, no_club};

/// The folder beside the database that holds the worlds to import, a folder each.
const FOLDER: &str = "club-worlds";

impl Backend {
    pub(super) async fn club_import(
        &self,
        actor: Actor,
        params: ClubImportParams,
    ) -> Result<Value, AdminError> {
        let ClubImportParams {
            club,
            folder,
            replace,
        } = params;
        let beside = (self.shared.moderation.db_path()).and_then(|db| db.parent());
        let dir = beside
            .map(|dir| dir.join(FOLDER).join(&folder))
            .ok_or_else(|| AdminError::invalid_state("trvd keeps its data in memory".to_owned()))?;
        if !dir.is_dir() {
            return Err(AdminError::not_found(format!(
                "there is no folder {}",
                dir.display()
            )));
        }
        let found = {
            let book = self.shared.clubs.read();
            book.club(ClubId(club.cast_signed())).map(|found| {
                let mut members = found.members.iter();
                let master = members.find(|(_, member)| member.rank == Rank::MASTER);
                let stands = (found.fixtures.owned.values()).any(|owned| owned.place.is_some());
                (found.world, master.map(|(&account, _)| account), stands)
            })
        };
        let (world, master, stands) = found.ok_or_else(|| no_club(&club.to_string()))?;
        let master = master
            .ok_or_else(|| AdminError::invalid_state(format!("club {club} has no President")))?;
        if stands {
            return Err(AdminError::invalid_state(format!(
                "a fixture of club {club} stands in its world; take it up first"
            )));
        }
        let content = self
            .world(|_, host| Ok(host.registry().content().clone()))
            .await?;
        let read = tokio::task::spawn_blocking(move || {
            crate::world::club_import::read(&dir, master, &content)
        });
        let recorded = read
            .await
            .map_err(|error| AdminError::internal(error.to_string()))?
            .map_err(AdminError::invalid_params)?;
        // No world stops or comes back while it is looked at.
        let _changing = self.shared.worlds.idle_lock().write().await;
        if self.shared.worlds.get(world).is_some() {
            return Err(AdminError::invalid_state(format!(
                "club {club}'s world is open; import once everyone has left and it has closed"
            )));
        }
        let report = self
            .world(move |store, host| {
                let new = NewGround {
                    ground: recorded.ground,
                    columns: &recorded.columns,
                    terraforms: &recorded.terraforms,
                    objects: &recorded.objects,
                };
                let gone = host
                    .import_ground(store, actor, world, &new, replace)
                    .map_err(|error| JobError::Refused(error.to_string()))?;
                let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
                Ok(ClubImported {
                    club,
                    world: admin_world(world),
                    columns: count(recorded.columns.len()),
                    zones: count(recorded.terraforms.len()),
                    objects: count(recorded.objects.len()),
                    left_out: recorded.left_out,
                    edits_gone: count(gone.removed_chunks),
                    objects_gone: count(gone.removed_objects),
                })
            })
            .await?;
        to_result(&report)
    }
}
