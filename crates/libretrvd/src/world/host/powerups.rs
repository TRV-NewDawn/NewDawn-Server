//! The power-ups of a PvP match (data/minigames.yaml `pvp.powerups`), at the power-up tags of its map from the
//! set-up on (`super::pvp`): a player who touches one holds one of a few consumables, the last it took, and uses
//! it by its key. Seen in 3 recorded matches, 199 taken.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use libretrv_codec::RawMessage;
use libretrv_store::WorldId;

use libretrv_world::minigame::{POWERUP_TAG, body_meets_ball, spawn_at};
use libretrv_world::{EntityId, ItemData, LootCube, Outgoing, Position, SessionId, WorldEvent};
use tracing::{debug, error};

use super::pvp::Walk;
use super::{Delivery, WorldHost};
use crate::protocol::minigames::{self as wire, State};

/// How long a cube taken flies to its player.
const FLIGHT: Duration = Duration::from_millis(100);

/// A match's power-ups.
#[derive(Debug, Default)]
pub(super) struct Powerups {
    places: Vec<Place>,
}

#[derive(Debug)]
struct Place {
    cell: [i32; 3],
    /// What stands there, and until when it still does once it was taken.
    cube: Option<(EntityId, Option<Instant>)>,
    /// When the next comes.
    next: Option<Instant>,
}

/// The consumable a player holds: its item's entity and its place in the data's table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Held {
    item: u64,
    kind: usize,
}

impl Powerups {
    /// The power-ups of a map whose cells of a gameplay tag `cells` gives.
    pub(super) fn on(cells: impl Fn(u8) -> Vec<[i32; 3]>) -> Self {
        let place = |cell| Place {
            cell,
            cube: None,
            next: None,
        };
        Self {
            places: cells(POWERUP_TAG).into_iter().map(place).collect(),
        }
    }
}

/// Where a power-up of the cell `cell` stands.
fn standing(cell: [i32; 3]) -> Position {
    let [x, y, z] = spawn_at(cell);
    Position::new(x, y, z)
}

impl WorldHost {
    /// The first power-ups of the match of `world` stand, at its set-up.
    pub(super) fn raise_powerups(&mut self, world: WorldId, now: Instant) {
        if let Some(game) = self.matches.get_mut(&world) {
            for place in &mut game.powerups.places {
                place.next = Some(now);
            }
        }
        self.powerups_due(world, now);
    }

    /// The cube of the entity `cube` at `cell`, as it is born.
    fn powerup_cube(&self, cube: EntityId, cell: [i32; 3]) -> Option<LootCube> {
        let rules = self.pvp_data()?.powerups;
        Some(LootCube {
            cube,
            item: self.registry.next_entity_id(),
            owner: EntityId(0),
            prefab: rules.cube,
            count: 1,
            data: ItemData::Plain,
            collects_itself: true,
            at: standing(cell),
            toss: [0.0; 3],
            flight: 0.0,
            particles: String::new(),
            sound: String::new(),
        })
    }

    /// `event` for every player of the match of `world`.
    fn tell_powerup(&mut self, world: WorldId, event: &WorldEvent) {
        let Some(game) = self.matches.get(&world) else {
            return;
        };
        let players = game.players.keys().copied();
        let told: Vec<Outgoing> = players.map(|to| Outgoing::new(to, event.clone())).collect();
        self.route(told, None);
    }

    /// The match of `world` at `now`: the power-ups touched on `walks` are taken, those taken go once they flew,
    /// and the next stand when they are due.
    pub(super) fn follow_powerups(
        &mut self,
        world: WorldId,
        walks: &BTreeMap<SessionId, Walk>,
        now: Instant,
    ) {
        let Some(rules) = self.pvp_data().map(|data| data.powerups) else {
            return;
        };
        let Some(game) = self.matches.get_mut(&world) else {
            return;
        };
        if game.powerups.places.is_empty() || !matches!(game.state, State::Spawned | State::Playing)
        {
            return;
        }
        let mut taken = Vec::new();
        for place in &mut game.powerups.places {
            let Some((cube, None)) = place.cube else {
                continue;
            };
            let at = standing(place.cell).to_array();
            let taker = walks
                .iter()
                .find(|(_, (from, to))| body_meets_ball(*from, *to, at, rules.touch));
            if let Some((&session, _)) = taker {
                place.cube = Some((cube, Some(now + FLIGHT)));
                place.next = Some(now + Duration::from_secs_f64(rules.back_s));
                taken.push((session, cube));
            }
        }
        for (session, cube) in taken {
            self.take_powerup(world, session, cube);
        }
        self.powerups_due(world, now);
    }

    /// `session`'s player takes the power-up `cube`: one of the consumables, drawn, in place of what it held.
    fn take_powerup(&mut self, world: WorldId, session: SessionId, cube: EntityId) {
        let Some(rules) = self.pvp_data().map(|data| data.powerups) else {
            return;
        };
        let item = self.registry.next_entity_id().0;
        let kind = crate::pvp_queue::drawn(rules.items.len());
        let fighter =
            (self.matches.get_mut(&world)).and_then(|game| game.players.get_mut(&session));
        let (Some(fighter), Some(path)) = (fighter, rules.items.keys().nth(kind)) else {
            return;
        };
        fighter.power = Some(Held { item, kind });
        let own = fighter.entity;
        debug!(world = %world, session = %session, path, "a power-up is taken");
        let flown = WorldEvent::LootPickedUp {
            cube,
            collector: EntityId(own),
            flight: FLIGHT.as_secs_f32(),
        };
        self.tell_powerup(world, &flown);
        self.show_powerup(world, session, own, Some((path, item)));
    }

    /// `session`'s player `own` holds the consumable `held`, or none now: its bar's slot for everyone, and for
    /// itself the key it lies on.
    fn show_powerup(
        &mut self,
        world: WorldId,
        session: SessionId,
        own: u64,
        held: Option<(&str, u64)>,
    ) {
        let (all, bound) = match (
            wire::powerup(own, held),
            wire::powerup_key(own, held.is_some()),
        ) {
            (Ok(all), Ok(bound)) => (all, bound),
            (Err(error), _) | (_, Err(error)) => {
                return error!(%error, "a power-up could not be shown");
            }
        };
        self.tell_match(world, &[all]);
        let mut frame: Vec<RawMessage> = vec![bound];
        frame.extend(held.map(|_| wire::powerup_changed(own)));
        self.deliver_frame(session, frame, Delivery::Reliable);
    }

    /// `session`'s player uses the consumable `path`, when it is the one it holds: its effect comes over the player
    /// and the slot is empty.
    pub(super) fn use_powerup(&mut self, session: SessionId, path: &str, now: Instant) {
        let Some(world) = self.registry.world_of(session) else {
            return;
        };
        let Some(rules) = self.pvp_data().map(|data| data.powerups) else {
            return;
        };
        let fighter =
            (self.matches.get_mut(&world)).and_then(|game| game.players.get_mut(&session));
        let Some(fighter) = fighter else {
            return;
        };
        let held = fighter
            .power
            .and_then(|held| rules.items.iter().nth(held.kind));
        let Some((_, effect)) = held.filter(|(item, _)| item.eq_ignore_ascii_case(path)) else {
            debug!(session = %session, path, "a power-up it doesn't hold; ignored");
            return;
        };
        fighter.power = None;
        let own = fighter.entity;
        let told = self.registry.give_effect(session, effect, now);
        self.route(told, None);
        self.show_powerup(world, session, own, None);
    }

    /// The power-ups that stand in the match of `world`, for a player who came while it plays.
    pub(super) fn powerups_for_newcomer(&mut self, world: WorldId, session: SessionId) {
        let Some(game) = self.matches.get(&world) else {
            return;
        };
        let up = game.powerups.places.iter();
        let up = up.filter_map(|place| Some((place.cube?.0, place.cell)));
        let cubes: Vec<LootCube> = up
            .filter_map(|(cube, cell)| self.powerup_cube(cube, cell))
            .collect();
        let told = cubes
            .into_iter()
            .map(|cube| WorldEvent::LootSpawned(Box::new(cube)));
        let told: Vec<Outgoing> = told.map(|event| Outgoing::new(session, event)).collect();
        self.route(told, None);
    }

    /// The cubes of the match of `world` that flew by `now` go, and the next stand where they are due.
    fn powerups_due(&mut self, world: WorldId, now: Instant) {
        let Some(game) = self.matches.get_mut(&world) else {
            return;
        };
        let (mut gone, mut due) = (Vec::new(), Vec::new());
        for (index, place) in game.powerups.places.iter_mut().enumerate() {
            if let Some((cube, Some(_))) = place
                .cube
                .filter(|(_, goes)| goes.is_some_and(|at| at <= now))
            {
                place.cube = None;
                gone.push((cube, place.cell));
            }
            if place.cube.is_none() && place.next.is_some_and(|at| at <= now) {
                place.next = None;
                due.push((index, place.cell));
            }
        }
        for (cube, cell) in gone {
            let at = standing(cell);
            self.tell_powerup(world, &WorldEvent::LootGone { cube, at });
        }
        for (index, cell) in due {
            let cube = self.registry.next_entity_id();
            if let Some(game) = self.matches.get_mut(&world) {
                game.powerups.places[index].cube = Some((cube, None));
            }
            if let Some(cube) = self.powerup_cube(cube, cell) {
                self.tell_powerup(world, &WorldEvent::LootSpawned(Box::new(cube)));
            }
        }
    }
}
