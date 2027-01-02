//! The public PvP queue's players here (`crate::pvp_queue`): the hub's Battle Mode portal and the client's own key
//! put one in, or take it out again, and it is shown so in every world it goes to. One that goes into another match,
//! a coin game, a delve or a run is out of it.

use std::sync::{MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use libretrv_store::{AccountId, Store, WorldKind};
use libretrv_world::{ObjectSpec, SessionId};
use tracing::{debug, info, warn};

use super::{Delivery, WorldHost};
use crate::protocol::delves::{gateway, queue};
use crate::protocol::minigames::State;
use crate::pvp_queue::PvpQueue;
use crate::world::content::PvpData;
use crate::world::net_event::{PVP_LEFT_EARLY, PVP_NOT_NOW, PVP_QUEUED};

impl WorldHost {
    fn queue(&self) -> MutexGuard<'_, PvpQueue> {
        (self.pvp_queue.lock()).unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the queue leaves `session`'s player where it is: in a match until it is over, a coin game, a delve
    /// or a run. Players were seen taken out of the hub and of open worlds.
    fn beyond_queue(&self, session: SessionId) -> bool {
        let Some(world) = self.registry.world_of(session) else {
            return true;
        };
        if let Some(game) = self.matches.get(&world) {
            return game.state != State::Over;
        }
        let kind = (self.registry.instance(world)).map(|instance| instance.kind());
        matches!(
            kind,
            Some(WorldKind::Minigame | WorldKind::Delve | WorldKind::Run)
        )
    }

    /// `account` left a match early: the queue takes it no more for a while.
    pub(super) fn bar_from_queue(&self, account: AccountId, data: &PvpData) {
        let long = Duration::from_secs_f64(data.queue.leaver_s.max(0.0));
        self.queue().bar(account, Instant::now(), long);
    }

    /// `session`'s player's use of a placed object of `prefab`: whether it was the hub's portal of the queue, used.
    pub(super) fn queue_portal_use(&mut self, session: SessionId, prefab: Option<&str>) -> bool {
        let (Some(data), Some(prefab)) = (self.pvp_data(), prefab) else {
            return false;
        };
        let path = prefab.trim_start_matches("prefabs/");
        let hub = (self.registry.world_of(session))
            .and_then(|world| self.registry.instance(world))
            .is_some_and(|instance| instance.kind() == WorldKind::Hub);
        if !hub || !path.eq_ignore_ascii_case(&data.queue.portal) {
            return false;
        }
        self.pvp_queue_asked(session);
        true
    }

    /// `session`'s player asks for a match: into the queue, or out of it. Not one below the portal's mastery, in a
    /// delve's queue, in what the queue takes nobody out of or barred for leaving a match early.
    pub(crate) fn pvp_queue_asked(&mut self, session: SessionId) {
        let Some(data) = self.pvp_data() else {
            return;
        };
        if self.lacks_mastery(session, data.mastery) || self.delve_queued_refuses_pvp(session) {
            return;
        }
        let Some((account, entity)) = (self.members.get(&session)).map(|m| (m.account, m.entity.0))
        else {
            return;
        };
        let barred = self.queue().barred(account, Instant::now());
        let refused = match barred {
            Some(left) => {
                let minutes = left.as_secs().div_ceil(60).max(1);
                Some(gateway::notice(
                    PVP_LEFT_EARLY,
                    &[minutes.to_string()],
                    false,
                ))
            }
            None => self
                .beyond_queue(session)
                .then(|| gateway::notice(PVP_NOT_NOW, &[], false)),
        };
        if let Some(notice) = refused {
            debug!(session = %session, ?barred, "the PvP queue refuses a player");
            return self.deliver_frame(session, vec![notice], Delivery::Reliable);
        }
        let queued = self.queue().turn(account);
        let mut frame = vec![gateway::pvp_queue_flag(entity, queued)];
        if queued {
            frame.insert(0, queue::notice(PVP_QUEUED));
        }
        debug!(session = %session, queued, "the PvP queue");
        self.deliver_frame(session, frame, Delivery::Reliable);
        if !queued {
            self.queue_line(session, "You left the PvP queue.");
        }
    }

    /// `session`'s player came into a world while it is in the queue: its new entity shows it, or it is out of it
    /// there ([`WorldHost::beyond_queue`]).
    pub(super) fn show_pvp_queued(&mut self, session: SessionId) {
        let Some((account, entity)) = (self.members.get(&session)).map(|m| (m.account, m.entity.0))
        else {
            return;
        };
        if !self.queue().holds(account) {
            return;
        }
        if self.beyond_queue(session) {
            self.queue().take(&[account]);
            return self.queue_line(session, "You left the PvP queue.");
        }
        let flag = gateway::pvp_queue_flag(entity, true);
        self.deliver_frame(session, vec![flag], Delivery::Reliable);
    }

    /// Each hub here stands the queue's portal.
    pub(super) fn follow_queue_portal(&mut self, store: &mut Store) {
        let Some(minigames) = self.minigames.clone() else {
            return;
        };
        let data = &minigames.data.pvp;
        let apart = [minigames.data.portal_at, data.portal_at];
        let hubs = self.hubs();
        self.queue_portals.retain(|hub| hubs.contains(hub));
        for hub in hubs {
            if !self.queue_portals.insert(hub) {
                continue;
            }
            // One a stop left standing goes first.
            let portal = &data.queue.portal;
            let ours = |path: &str| portal.eq_ignore_ascii_case(path);
            let mut events = self.registry.take_objects(store, hub, ours);
            if let Some(cell) = self.portal_cell(hub, data.queue.portal_at, &apart) {
                let spec = ObjectSpec {
                    path: portal.clone(),
                    cell,
                    rotation: data.queue.portal_turn,
                    tilt: 0,
                };
                events.extend(self.registry.stand_object(store, hub, &spec));
                info!(world = %hub, portal, ?cell, "the hub stands the PvP queue's portal");
            } else {
                warn!(world = %hub, portal, "no room in the hub for the PvP queue's portal");
            }
            self.route(events, None);
        }
    }
}
