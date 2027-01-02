//! The Community Chest that stands in every hub (`world.commons_takes`): what players leave for one
//! another, the same in each hub and after a restart (`libretrv_world::chests`).

use std::collections::HashSet;

use libretrv_store::{Store, WorldId};
use libretrv_world::chests::{COMMUNITY_CHESTS, ChestError};
use libretrv_world::{EntityId, ObjectSpec, SessionId};
use tracing::{info, warn};

use super::{Delivery, WorldHost};
use crate::broadcasts::Shout;
use crate::protocol;

/// A host's part of it.
#[derive(Debug, Default)]
pub(super) struct Commons {
    /// How often a day a player may take something (`world.commons_takes`); 0 stands no chest.
    takes: u32,
    /// The hubs seen to.
    stood: HashSet<WorldId>,
}

impl WorldHost {
    pub(crate) fn set_commons_takes(&mut self, takes: u32) {
        self.commons.takes = takes;
        self.registry.set_commons_takes(takes);
    }

    /// Stands the chest in each new hub here, or takes away the one a stop left in it.
    pub(super) fn follow_commons(&mut self, store: &mut Store) {
        let hubs = self.hubs();
        self.commons.stood.retain(|hub| hubs.contains(hub));
        for hub in hubs {
            if !self.commons.stood.insert(hub) {
                continue;
            }
            let chest = COMMUNITY_CHESTS[0];
            let gone =
                (self.registry).take_objects(store, hub, |path| path.eq_ignore_ascii_case(chest));
            self.route(gone, None);
            if self.commons.takes == 0 {
                continue;
            }
            let content = self.registry.content().clone();
            let tuning = &content.data.tuning().commons;
            // Always the same place: players look for it there, whatever stands beside it.
            let cell = self.on_ground(hub, tuning.at);
            let spec = ObjectSpec {
                path: chest.to_owned(),
                cell,
                rotation: tuning.rotation,
                tilt: 0,
            };
            let stood = self.registry.stand_object(store, hub, &spec);
            self.route(stood, None);
            let instance = self.registry.instance(hub);
            let there = instance.and_then(|instance| instance.object_at(cell));
            if !there.is_some_and(|object| object.path == chest) {
                warn!(world = %hub, ?cell, "the Community Chest's place in the hub is taken");
                continue;
            }
            info!(world = %hub, ?cell, "the hub stands the Community Chest");
        }
    }

    /// Shows the chest anew to everybody here who has it open: somebody moved something there, maybe
    /// in another hub.
    pub(crate) fn commons_changed(&mut self, store: &mut Store) {
        let open: Vec<(SessionId, EntityId)> = (self.members.iter())
            .filter_map(|(session, member)| Some((*session, member.open_chest?)))
            .filter(|(session, chest)| self.registry.shows_commons(*session, *chest))
            .collect();
        for (session, chest) in open {
            self.show_open_chest(store, session, chest);
        }
    }

    /// After `session`'s player's move in `chest`, or the refusal of it: has every hub show the
    /// commons as they are now, or the player alone with the reason.
    pub(super) fn commons_moved(
        &mut self,
        store: &mut Store,
        session: SessionId,
        chest: EntityId,
        refused: Option<&ChestError>,
    ) {
        match refused {
            None => match &self.shouts {
                Some(shouts) => shouts.shout(Shout::Commons),
                None => self.commons_changed(store),
            },
            Some(ChestError::Changed) => self.show_open_chest(store, session, chest),
            Some(ChestError::Share(most)) => {
                let text = format!(
                    "You have taken {most} things from the Community Chest today. You may again after the daily reset."
                );
                let line = protocol::world_line(&text);
                self.deliver_frame(session, vec![line], Delivery::Reliable);
            }
            Some(_) => {}
        }
    }
}
