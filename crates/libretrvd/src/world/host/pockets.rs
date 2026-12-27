//! Pockets on the server's side of the wire (`libretrv_world::pockets`): an admin's command stands
//! an owner's other slots, and takes a player into one and out again.

use std::time::Instant;

use libretrv_admin::PocketAction;
use libretrv_store::{AccountId, Store};
use libretrv_world::{Outgoing, Position, SLOTS, SessionId, WorldError};

use super::{Delivery, WorldHost};
use crate::protocol;

/// What an owner's builds do after a command of `cornerstone.pocket`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pockets {
    /// The slot that stands on the plot it claimed.
    pub(crate) home: Option<u8>,
    /// The slots in pockets.
    pub(crate) pockets: Vec<u8>,
}

impl WorldHost {
    /// `cornerstone.pocket`: `account`'s player is taken into the pocket of `owner`'s `slot` or out
    /// of the one it is in, or `owner`'s builds of `slot`, of each other slot without one, stand in
    /// pockets or are taken up again. An owner's own slot stands when it goes in.
    pub(crate) fn pocket(
        &mut self,
        store: &mut Store,
        (account, owner): (AccountId, AccountId),
        action: PocketAction,
        slot: Option<u8>,
    ) -> Result<Pockets, WorldError> {
        let now = Instant::now();
        let (standing, home) = self.registry.standing_slots(owner);
        let here = |session: Option<SessionId>| session.ok_or(WorldError::AccountDenied(account));
        match action {
            PocketAction::Show => {}
            PocketAction::Stand => {
                let others = (0..SLOTS as u8).filter(|slot| !standing.contains(slot));
                for slot in slot.map_or_else(|| others.collect(), |slot| vec![slot]) {
                    self.registry.stand_pocket(store, owner, slot, now)?;
                }
            }
            PocketAction::Close => {
                let pockets = standing.into_iter().filter(|slot| Some(*slot) != home);
                for slot in slot.map_or_else(|| pockets.collect(), |slot| vec![slot]) {
                    let events = self.registry.close_pocket(store, owner, slot)?;
                    self.route_joined(events);
                }
            }
            PocketAction::Enter => {
                let session = here(self.session_of_account(account))?;
                let slot = slot.unwrap_or_default();
                if account == owner && !standing.contains(&slot) {
                    self.registry.stand_pocket(store, owner, slot, now)?;
                }
                let (to, events) = self.registry.enter_pocket(session, owner, slot, now)?;
                self.bring(session, to, events);
            }
            PocketAction::Leave => {
                let session = here(self.session_of_account(account))?;
                if let Some((to, events)) = self.registry.leave_pocket(session, now)? {
                    self.bring(session, to, events);
                }
            }
        }
        let (standing, home) = self.registry.standing_slots(owner);
        let pockets = standing.into_iter().filter(|slot| Some(*slot) != home);
        Ok(Pockets {
            home,
            pockets: pockets.collect(),
        })
    }

    /// `session`'s player is at `to` now, in another space, as `events` tell the others: its client
    /// goes there and gets the columns.
    fn bring(&mut self, session: SessionId, to: Position, events: Vec<Outgoing>) {
        let Some(entity) = self.members.get(&session).map(|member| member.entity.0) else {
            return;
        };
        let to = to.to_array();
        let teleport = protocol::teleport_to(entity, to);
        self.deliver_frame(session, vec![teleport], Delivery::Reliable);
        self.route_joined(events);
        self.send_burst(session, to);
    }
}
