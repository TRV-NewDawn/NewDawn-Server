//! The public PvP queue's players here (`crate::pvp_queue`): the hub's Battle Mode portal and the client's own key
//! put one in, or take it out again, and it is shown so in every world it goes to.

use std::sync::PoisonError;

use libretrv_store::{Store, WorldKind};
use libretrv_world::{ObjectSpec, SessionId};
use tracing::{debug, info};

use super::{Delivery, WorldHost};
use crate::protocol::delves::{gateway, queue};
use crate::world::net_event::PVP_QUEUED;

impl WorldHost {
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
    /// delve's queue or in a match.
    pub(crate) fn pvp_queue_asked(&mut self, session: SessionId) {
        let Some(data) = self.pvp_data() else {
            return;
        };
        let world = self.registry.world_of(session);
        if world.is_none_or(|world| self.matches.contains_key(&world))
            || self.lacks_mastery(session, data.mastery)
            || self.delve_queued_refuses_pvp(session)
        {
            return;
        }
        let Some((account, entity)) = (self.members.get(&session)).map(|m| (m.account, m.entity.0))
        else {
            return;
        };
        let queued = {
            let mut queue = self.pvp_queue.lock();
            queue
                .as_mut()
                .unwrap_or_else(|error| error.get_mut())
                .turn(account)
        };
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

    /// `session`'s player came into a world while it is in the queue: its new entity shows it.
    pub(super) fn show_pvp_queued(&mut self, session: SessionId) {
        let Some((account, entity)) = (self.members.get(&session)).map(|m| (m.account, m.entity.0))
        else {
            return;
        };
        let queue = self
            .pvp_queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let queued = queue.holds(account);
        drop(queue);
        if queued {
            let flag = gateway::pvp_queue_flag(entity, true);
            self.deliver_frame(session, vec![flag], Delivery::Reliable);
        }
    }

    /// Each hub here stands the queue's portal.
    pub(super) fn follow_queue_portal(&mut self, store: &mut Store) {
        let Some(data) = self.pvp_data() else {
            return;
        };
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
            let spec = ObjectSpec {
                path: portal.clone(),
                cell: self.on_ground(hub, data.queue.portal_at),
                rotation: 0,
                tilt: 0,
            };
            events.extend(self.registry.stand_object(store, hub, &spec));
            info!(world = %hub, portal, "the hub stands the PvP queue's portal");
            self.route(events, None);
        }
    }
}
