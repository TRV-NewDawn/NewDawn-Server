//! The Rally Blade (`placeable/friendstone_interactive`): a press takes its player to another one
//! of its world, holding the key switches whether others may be taken to its player. The begin on
//! the blade starts the FriendFinder ability of the player's slot 25 (`ability_friend_finder`,
//! 0x1DC, `FUN_1406da920`), whose key the server times (`FUN_14063b1b0`). The switch is the player
//! entity's s1 f11, true by default (`FUN_1406dac70`), which its client shows on the blade itself
//! (`FUN_14024ba70`).

use std::time::{Duration, Instant};

use libretrv_store::{Store, StoreError};
use libretrv_world::SessionId;
use libretrv_world::inventory::ContainerKind;
use tracing::{debug, warn};

use super::prefs::FlagChange;
use super::{Delivery, WorldHost, map_now};
use crate::protocol;
use crate::world::net_event::{self, Param};

/// The blade as the world spawns it.
const RALLY_BLADE: &str = "placeable/friendstone_interactive";

/// How long the key is held for the switch (0x1DC s1 f0 of the ability's prefab).
const HELD: Duration = Duration::from_secs(1);

/// The soonest a press takes effect after its begin (0x1DC s1 f13).
const PRESSED: Duration = Duration::from_millis(350);

/// The distance in blocks, height aside, from which a player goes before every nearer one (the
/// ability's 0x1B0, its FriendFinder's 100).
const FAR: f32 = 100.0;

/// How near a dungeon's map record a player is at it, in blocks (`FUN_1406c9a00`).
const AT_DUNGEON: f32 = 20.0;

/// A player's use of a Rally Blade under way.
#[derive(Debug, Clone, Copy)]
pub(super) struct BladeUse {
    counter: i64,
    began: Instant,
    /// When its client let the key go.
    let_go: Option<Instant>,
}

/// Which of the players at `others` a blade used at `from` takes its player to (`FUN_1406c9a00`):
/// those [`FAR`] away if there are any, of these a random one of those at a dungeon of the world,
/// whose map records are at `dungeons`, else the nearest to one. Any of them in a world without
/// dungeons, where the original takes the farthest: chosen here, as the blade's sign says a random
/// player. `below` draws a number under the one it is given.
fn pick(
    from: [f32; 3],
    others: &[[f32; 3]],
    dungeons: &[[i32; 3]],
    below: impl Fn(usize) -> usize,
) -> Option<usize> {
    let across = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).hypot(a[2] - b[2]);
    let mut picked: Vec<usize> = (0..others.len())
        .filter(|&at| across(from, others[at]) >= FAR)
        .collect();
    if picked.is_empty() {
        picked.extend(0..others.len());
    }
    let to_dungeon = |at: usize| {
        let spots = dungeons.iter().map(|spot| spot.map(|n| n as f32));
        let spots = spots.map(|spot| (across(others[at], spot), spot[1] - others[at][1]));
        spots.min_by(|a, b| a.0.total_cmp(&b.0))
    };
    let at_one =
        |at: &usize| to_dungeon(*at).is_some_and(|(across, up)| across.hypot(up) <= AT_DUNGEON);
    if dungeons.is_empty() {
    } else if picked.iter().any(at_one) {
        picked.retain(at_one);
    } else {
        let nearest = |at: &usize| to_dungeon(*at).map_or(f32::MAX, |(across, _)| across);
        return picked
            .into_iter()
            .min_by(|a, b| nearest(a).total_cmp(&nearest(b)));
    }
    let drawn = (!picked.is_empty()).then(|| below(picked.len()))?;
    picked.get(drawn).copied()
}

impl WorldHost {
    /// `session`'s player began at `now` the use `counter` of the thing of `prefab`: a blade's,
    /// which the ticks and the key's end carry on. `false` for any other thing.
    pub(super) fn begin_blade(
        &mut self,
        session: SessionId,
        prefab: Option<&str>,
        counter: i64,
        now: Instant,
    ) -> bool {
        let blade = prefab.map(|prefab| prefab.trim_start_matches("prefabs/"));
        if !blade.is_some_and(|prefab| prefab.eq_ignore_ascii_case(RALLY_BLADE)) {
            return false;
        }
        if let Some(member) = self.members.get_mut(&session) {
            member.blade = Some(BladeUse {
                counter,
                began: now,
                let_go: None,
            });
        }
        true
    }

    /// `session`'s client let the key of its use `counter` go at `now`.
    pub(super) fn end_blade(&mut self, session: SessionId, counter: i64, now: Instant) {
        let blade = self
            .members
            .get_mut(&session)
            .and_then(|m| m.blade.as_mut());
        if let Some(blade) = blade.filter(|blade| blade.counter == counter) {
            blade.let_go = Some(now);
        }
    }

    /// The blades' uses that are due at `now`: a key held long enough switches, one let go before
    /// teleports.
    pub(super) fn blades_due(&mut self, store: &mut Store, now: Instant) {
        let mut due = Vec::new();
        for (&session, member) in &mut self.members {
            let Some(blade) = member.blade else { continue };
            let since = |at: Instant| at.saturating_duration_since(blade.began);
            let held = since(blade.let_go.unwrap_or(now)) >= HELD;
            if held || (blade.let_go.is_some() && since(now) >= PRESSED) {
                member.blade = None;
                due.push((session, held));
            }
        }
        due.sort_unstable_by_key(|&(session, _)| session);
        for (session, held) in due {
            if self.registry.is_dead(session) {
                continue;
            }
            if !held {
                self.rally(session);
            } else if let Err(error) = self.switch_findable(store, session) {
                warn!(%error, "whether a player may be found is not kept");
            }
        }
    }

    /// Takes `session`'s player to another one of its world who may be found ([`pick`]), or tells
    /// it that there is none.
    fn rally(&mut self, session: SessionId) {
        let world = self.registry.world_of(session);
        let instance = world.and_then(|world| self.registry.instance(world));
        let Some((world, instance)) = world.zip(instance) else {
            return;
        };
        let findable = |at: &SessionId| {
            let member = self.members.get(at);
            *at != session && member.is_some_and(|member| !member.flags.unfindable)
        };
        let others: Vec<[f32; 3]> = (instance.players())
            .filter(|(at, _)| findable(at))
            .map(|(_, view)| view.position.to_array())
            .collect();
        let Some(from) = instance
            .player(session)
            .map(|view| view.position.to_array())
        else {
            return;
        };
        let mapped = map_now(&self.registry, world).map_or(Vec::new(), |(records, _)| records);
        let dungeons: Vec<[i32; 3]> = mapped.iter().map(|record| record.at).collect();
        match pick(from, &others, &dungeons, crate::token::random_below) {
            Some(at) => {
                debug!(session = %session, of = others.len(), "a Rally Blade's teleport");
                self.through_portal(session, others[at]);
            }
            None => self.blade_says(session, net_event::ON_NO_TARGETS_FOUND, &[]),
        }
    }

    /// Switches whether the others' blades may take them to `session`'s player.
    fn switch_findable(&mut self, store: &mut Store, session: SessionId) -> Result<(), StoreError> {
        let Some(member) = self.members.get(&session) else {
            return Ok(());
        };
        let on = member.flags.unfindable;
        debug!(session = %session, on, "a Rally Blade's switch");
        let kept = self.client_flag(store, session, FlagChange::Findable(on));
        let told = [Param::Uint(u64::from(on))];
        self.blade_says(session, net_event::ON_ACTIVE_CHANGED, &told);
        kept
    }

    /// Tells `session`'s player the event `name` of its FriendFinder ability, which the client puts
    /// into words (`FUN_14024bc30`).
    fn blade_says(&mut self, session: SessionId, name: &str, params: &[Param]) {
        let role = self.entry.players().friend_finder_role();
        let Some(member) = self.members.get(&session) else {
            return;
        };
        let ability = role.and_then(|role| member.embedded.get(role));
        let ability = ability.map_or(0, |id| id.cast_signed());
        let said = protocol::item_rpc_reply(
            member.entity.0,
            ContainerKind::Bar.index(),
            ability,
            name,
            net_event::FRIEND_FINDER_COMPONENT,
            params,
        );
        self.deliver_frame(session, vec![said], Delivery::Reliable);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn far_players_at_dungeons_first() {
        let first = |_: usize| 0;
        let last = |n: usize| n - 1;
        let (near, far) = ([50.0, 90.0, 0.0], [0.0, 10.0, 100.0]);
        assert_eq!(pick([0.0; 3], &[], &[], first), None);
        assert_eq!(pick([0.0; 3], &[near], &[], first), Some(0));
        assert_eq!(pick([0.0; 3], &[near, far, near], &[], last), Some(1));
        assert_eq!(pick([0.0; 3], &[near, near], &[], last), Some(1));
        // Three far ones: the two at a dungeon, whichever is drawn; with none at one the nearest.
        let others = [far, [300.0, 80.0, 0.0], [500.0, 80.0, 0.0]];
        let dungeons = [[310, 90, 0], [500, 80, 15]];
        assert_eq!(pick([0.0; 3], &others, &dungeons, first), Some(1));
        assert_eq!(pick([0.0; 3], &others, &dungeons, last), Some(2));
        let away = [[330, 80, 0], [0, 10, 200]];
        assert_eq!(pick([0.0; 3], &others, &away, last), Some(1));
    }
}
