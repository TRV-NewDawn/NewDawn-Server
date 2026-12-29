//! The Rampages of the hourly challenge ([`libretrv_world::rampages`]): on in each adventure world
//! with zones it comes to while the run on there is one, each boss's death a point for every player
//! it was near.

use std::time::Instant;

use libretrv_store::{Store, WorldId};
use libretrv_world::SessionId;
use libretrv_world::worlds::ZoneLevel;

use super::{Delivery, WorldHost};
use crate::protocol;

impl WorldHost {
    /// Each world's Rampage on or off as its run says, then brought up to `now`, each warning told
    /// to the world.
    pub(super) fn rampage(&mut self, now: Instant) {
        let Some(service) = self.rampage_service else {
            return;
        };
        let wall = self.registry.wall_ms(now);
        let worlds: Vec<WorldId> = (self.registry.instances())
            .map(|instance| instance.world().id)
            .collect();
        for world in worlds {
            let run = (self.run_in(world, wall)).filter(|_| !self.invasions_held.contains(&world));
            let rampage = run.and_then(|run| self.schedule.rampage(&run.key).cloned());
            let rampage = rampage.filter(|rampage| {
                let instance = self.registry.instance(world);
                instance.is_some_and(|instance| instance.has_zone_tagged(&rampage.zone))
            });
            if rampage.is_none() && !self.registry.rampaging(world) {
                continue;
            }
            self.registry.set_rampage(world, rampage, now);
            let tick = self.registry.tick_rampage(world, now);
            self.route(tick.events, None);
            if tick.warned.is_empty() {
                continue;
            }
            let frame: Vec<_> = (tick.warned.iter())
                .map(|&point| protocol::will_spawn_rampage(service, point))
                .collect();
            let players: Vec<SessionId> = (self.registry.instance(world))
                .map(|instance| instance.players().map(|(session, _)| session).collect())
                .unwrap_or_default();
            for player in players {
                self.deliver_frame(player, frame.clone(), Delivery::Reliable);
            }
        }
    }

    /// A Rampage's boss died near `session`'s player: a point while the run is on.
    pub(super) fn rampage_killed(&mut self, store: &mut Store, session: SessionId) {
        let wall = self.registry.wall_ms(Instant::now());
        let Some(world) = self.registry.world_of(session) else {
            return;
        };
        let run = self.run_in(world, wall);
        let Some(run) = run.filter(|run| self.schedule.rampage(&run.key).is_some()) else {
            return;
        };
        let instance = self.registry.instance(world);
        let tier = instance.and_then(|instance| instance.world().tier.and_then(ZoneLevel::new));
        if let Some(tier) = tier {
            self.score_challenge(store, session, &run, tier, 1, wall);
        }
    }
}
