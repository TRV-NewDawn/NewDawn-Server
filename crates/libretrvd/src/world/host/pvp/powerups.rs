//! A match's powerups: boxes at the map's marks, each with one of three items that its taker holds
//! on its bar until it uses it or takes another.

use std::time::{Duration, Instant};

use libretrv_codec::RawMessage;
use libretrv_entity::BuildError;
use libretrv_store::WorldId;
use libretrv_world::minigame::{self, POWERUP_TAG, POWERUPS};
use libretrv_world::pads::Pads;
use libretrv_world::{EntityId, SessionId};
use tracing::{debug, error};

use super::super::WorldHost;
use crate::protocol::minigames::State;
use crate::protocol::powerups::{self as wire, InSlot};
use crate::protocol::{loot_cube_collected, object_despawn};
use crate::pvp_queue::pick;

/// How long a taken box flies to its taker, and when it is gone.
const FLIGHT_S: f32 = 0.1;
const GONE_AFTER: Duration = Duration::from_millis(160);

/// How long after its use an item leaves its slot.
const SPENT_AFTER: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy)]
enum At {
    Stands(u64),
    Back(Instant),
}

/// The boxes of a match.
#[derive(Debug)]
pub(super) struct Powerups {
    spots: Vec<([i32; 3], At)>,
    /// What every player is told later.
    later: Vec<(Instant, RawMessage)>,
}

/// The item a player holds.
#[derive(Debug, Clone, Copy)]
pub(super) struct Held {
    slot: usize,
    item: u64,
    prefab: &'static str,
    effect: &'static str,
}

/// A player's slots for what a match gives it.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Hand {
    held: Option<Held>,
    /// The slot of an item just used, and until when it is taken.
    spent: Option<(usize, Instant)>,
}

impl Hand {
    pub(super) fn slots(&self, now: Instant) -> impl Iterator<Item = usize> {
        let spent = self.spent.filter(|(_, until)| *until > now);
        let held = self.held.map(|held| held.slot);
        held.into_iter().chain(spent.map(|(slot, _)| slot))
    }
}

fn standing_at(cell: [i32; 3]) -> [f32; 3] {
    cell.map(|v| v as f32 + 0.5)
}

fn say(told: &mut Vec<RawMessage>, message: Result<RawMessage, BuildError>) {
    match message {
        Ok(message) => told.push(message),
        Err(error) => error!(%error, "a powerup could not be shown"),
    }
}

impl Powerups {
    /// The boxes at the marks of the map `pads`; `None` for a map without any.
    pub(super) fn of_map(pads: &Pads) -> Option<Self> {
        Self::at(&pads.rooms()[0].tagged(POWERUP_TAG))
    }

    pub(super) fn at(cells: &[[i32; 3]]) -> Option<Self> {
        let now = Instant::now();
        let spots: Vec<_> = cells.iter().map(|&cell| (cell, At::Back(now))).collect();
        (!spots.is_empty()).then_some(Self {
            spots,
            later: Vec::new(),
        })
    }

    /// The first box standing on a cell that is `touched`.
    pub(super) fn touched(&self, touched: impl Fn([i32; 3]) -> bool) -> Option<usize> {
        (self.spots.iter()).position(|&(cell, at)| matches!(at, At::Stands(_)) && touched(cell))
    }
}

impl WorldHost {
    /// The boxes of `world`'s match that are due at `now` stand again, for a player who waits
    /// there at once, and what was to be told later is.
    pub(in crate::world::host) fn follow_powerups(&mut self, world: WorldId, now: Instant) {
        let Some(game) = self.matches.get_mut(&world) else {
            return;
        };
        let Some(powerups) = game.powerups.as_mut() else {
            return;
        };
        let mut told = Vec::new();
        powerups.later.retain(|(due, message)| {
            let waits = *due > now;
            if !waits {
                told.push(message.clone());
            }
            waits
        });
        let mut back = false;
        for (cell, at) in &mut powerups.spots {
            if matches!(at, At::Back(due) if *due <= now) {
                let entity = self.registry.next_entity_id().0;
                *at = At::Stands(entity);
                say(&mut told, wire::spawn(entity, standing_at(*cell)));
                back = true;
            }
        }
        let waiting: Vec<_> = (game.players.iter())
            .filter(|_| back && game.state == State::Playing)
            .filter(|(_, fighter)| fighter.back.is_none_or(|due| due <= now))
            .filter_map(|(&session, fighter)| Some((session, fighter.last?)))
            .collect();
        self.tell_match(world, &told);
        for (session, at) in waiting {
            self.take_powerups(world, session, (at, at), now);
        }
    }

    /// `session`'s player, moving `from` one place `to` another, takes the boxes it touches.
    pub(super) fn take_powerups(
        &mut self,
        world: WorldId,
        session: SessionId,
        (from, to): ([f32; 3], [f32; 3]),
        now: Instant,
    ) {
        let Some(data) = self.minigames.as_ref().map(|m| m.data.pvp.powerups) else {
            return;
        };
        loop {
            let touched = |cell| minigame::touches(&data.reach, from, to, cell);
            let game = self.matches.get(&world);
            let Some(index) = game.and_then(|game| game.powerups.as_ref()?.touched(touched)) else {
                return;
            };
            let Some(slot) = self.free_slot(world, session, now) else {
                return;
            };
            let item = self.registry.next_entity_id().0;
            let Some(game) = self.matches.get_mut(&world) else {
                return;
            };
            let (Some(powerups), Some(fighter)) =
                (game.powerups.as_mut(), game.players.get_mut(&session))
            else {
                return;
            };
            let (cell, at) = &mut powerups.spots[index];
            let (At::Stands(entity), Some(&(prefab, effect))) = (*at, pick(&POWERUPS)) else {
                return;
            };
            *at = At::Back(now + Duration::from_secs_f64(data.back_s));
            let despawn = object_despawn(entity, standing_at(*cell));
            powerups.later.push((now + GONE_AFTER, despawn));
            let held = Held {
                slot,
                item,
                prefab,
                effect,
            };
            let mut slots = vec![(slot, InSlot::Item(prefab, item))];
            let before = fighter.hand.held.replace(held);
            slots.extend(before.map(|before| (before.slot, InSlot::Empty)));
            let player = fighter.entity;
            let mut told = vec![loot_cube_collected(entity, player, FLIGHT_S)];
            say(&mut told, wire::bar(player, &slots));
            debug!(world = %world, player, prefab, "a powerup is taken");
            self.deliver_frame(
                session,
                vec![wire::changed(player)],
                super::Delivery::Reliable,
            );
            self.tell_match(world, &told);
        }
    }

    /// Whether `item` is the powerup `session`'s player holds, which it then used with its
    /// interaction `counter`.
    pub(in crate::world::host) fn use_powerup(
        &mut self,
        session: SessionId,
        item: i64,
        counter: i64,
    ) -> bool {
        let now = Instant::now();
        let world = self.registry.world_of(session);
        let Some(game) = world.and_then(|world| self.matches.get_mut(&world)) else {
            return false;
        };
        let playing = game.state == State::Playing;
        let (Some(powerups), Some(fighter)) =
            (game.powerups.as_mut(), game.players.get_mut(&session))
        else {
            return false;
        };
        let ours = |held: &Held| held.item.cast_signed() == item;
        let Some(held) = fighter.hand.held.filter(ours) else {
            return false;
        };
        let player = fighter.entity;
        if !playing || fighter.back.is_some_and(|back| back > now) {
            self.cancel_interaction(session, EntityId(player), counter);
            return true;
        }
        let empty = now + SPENT_AFTER;
        fighter.hand = Hand {
            held: None,
            spent: Some((held.slot, empty)),
        };
        let (mut told, mut later) = (Vec::new(), Vec::new());
        say(&mut told, wire::bar(player, &[(held.slot, InSlot::Used)]));
        say(&mut later, wire::bar(player, &[(held.slot, InSlot::Gone)]));
        (powerups.later).extend(later.into_iter().map(|message| (empty, message)));
        if let Some(world) = world {
            self.tell_match(world, &told);
        }
        let (_, events) = self.registry.put_system_effect(session, held.effect, now);
        self.route(events, None);
        debug!(player, prefab = held.prefab, "a powerup is used");
        true
    }

    /// The boxes and the held items as they are, for a newcomer to `world`'s match.
    pub(super) fn powerups_for_newcomer(&self, world: WorldId) -> Vec<RawMessage> {
        let mut told = Vec::new();
        let Some(game) = self.matches.get(&world) else {
            return told;
        };
        for &(cell, at) in game.powerups.iter().flat_map(|powerups| &powerups.spots) {
            if let At::Stands(entity) = at {
                say(&mut told, wire::spawn(entity, standing_at(cell)));
            }
        }
        for fighter in game.players.values() {
            if let Some(held) = fighter.hand.held {
                let slot = (held.slot, InSlot::Item(held.prefab, held.item));
                say(&mut told, wire::bar(fighter.entity, &[slot]));
            }
        }
        told
    }
}
