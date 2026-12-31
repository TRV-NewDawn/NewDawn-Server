//! Capture the Flag: a match's flags, who carries them, where they lie and what they score.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use libretrv_codec::RawMessage;
use libretrv_entity::{BuildError, Val};
use libretrv_store::WorldId;
use libretrv_world::SessionId;
use libretrv_world::minigame::{self, FLAG_STAND_TAGS, FLAG_TAKE_TAGS};
use libretrv_world::pads::Pads;
use tracing::{debug, error, info};

use super::{Match, SCORE_FIELD, WorldHost};
use crate::protocol::flags::{self as wire, Carried, FlagEvent, NEUTRAL, Standing};
use crate::protocol::minigames::{Board, Row, State};
use crate::world::content::PvpFlags;

/// The scoreboard row's captured flags.
const CAPTURES_FIELD: u64 = 6;

#[derive(Debug, Clone, Copy, PartialEq)]
enum At {
    /// In the world, at its stand or `away` from it, then until `due`.
    Ground {
        entity: u64,
        cell: [i32; 3],
        due: Option<Instant>,
        since: f64,
    },
    Carried {
        session: SessionId,
        player: u64,
        item: u64,
        slot: usize,
    },
    /// Nowhere until `due`.
    Gone { due: Instant },
}

#[derive(Debug)]
struct Flag {
    team: i64,
    stand: [i32; 3],
    at: At,
}

/// The flags of a match.
#[derive(Debug)]
pub(super) struct Flags {
    flags: Vec<Flag>,
    /// Where each team takes the flags it carries.
    takes: BTreeMap<i64, Vec<[i32; 3]>>,
}

impl Flags {
    /// The flags the map `pads` has stands for, of the teams `teams`; `None` for a map on which
    /// not every team has a stand and a place to take flags to.
    pub(super) fn of_map(pads: &Pads, teams: &[i64]) -> Option<Self> {
        let room = &pads.rooms()[0];
        let gone = At::Gone {
            due: Instant::now(),
        };
        let [neutral, stands @ ..] = FLAG_STAND_TAGS;
        let mut flags = Vec::new();
        let mut takes = BTreeMap::new();
        for ((&team, stand), take) in teams.iter().zip(stands).zip(FLAG_TAKE_TAGS) {
            let stand = *room.tagged(stand).first()?;
            let at = room.tagged(take);
            if at.is_empty() {
                return None;
            }
            takes.insert(team, at);
            flags.push(Flag {
                team,
                stand,
                at: gone,
            });
        }
        flags.extend(room.tagged(neutral).first().map(|&stand| Flag {
            team: NEUTRAL,
            stand,
            at: gone,
        }));
        Some(Self { flags, takes })
    }

    #[cfg(test)]
    pub(super) fn at(stands: &[(i64, [i32; 3])], takes: &[(i64, [i32; 3])]) -> Self {
        let due = Instant::now();
        let flag = |&(team, stand): &(i64, [i32; 3])| Flag {
            team,
            stand,
            at: At::Gone { due },
        };
        Self {
            flags: stands.iter().map(flag).collect(),
            takes: takes.iter().map(|&(team, at)| (team, vec![at])).collect(),
        }
    }

    fn places(&self, service: u64) -> Result<RawMessage, BuildError> {
        let (mut carried, mut standing) = (Vec::new(), Vec::new());
        for flag in &self.flags {
            match flag.at {
                At::Ground {
                    entity,
                    cell,
                    due,
                    since,
                } => standing.push(Standing {
                    entity,
                    cell,
                    away: due.is_some(),
                    since,
                    team: flag.team,
                }),
                At::Carried { player, .. } => carried.push(Carried {
                    player,
                    team: flag.team,
                }),
                At::Gone { .. } => {}
            }
        }
        wire::places(service, &carried, &standing)
    }

    fn carried_by(&self, session: SessionId) -> Option<usize> {
        let carries =
            |flag: &Flag| matches!(flag.at, At::Carried { session: s, .. } if s == session);
        self.flags.iter().position(carries)
    }

    /// The bar's slot of the flag `session`'s player carries.
    pub(super) fn slot_of(&self, session: SessionId) -> Option<usize> {
        self.flags.iter().find_map(|flag| match flag.at {
            At::Carried {
                session: s, slot, ..
            } if s == session => Some(slot),
            _ => None,
        })
    }
}

/// Where a flag on the cell `cell` stands.
fn standing_at(cell: [i32; 3]) -> [f32; 3] {
    cell.map(|v| v as f32 + 0.5)
}

fn despawn(entity: u64, cell: [i32; 3]) -> RawMessage {
    crate::protocol::object_despawn(entity, standing_at(cell))
}

/// What a match's players are told of its flags.
#[derive(Default)]
struct Told(Vec<RawMessage>);

impl Told {
    fn say(&mut self, message: Result<RawMessage, BuildError>) {
        match message {
            Ok(message) => self.0.push(message),
            Err(error) => error!(%error, "a flag could not be shown"),
        }
    }

    /// The flag `entity` of `team` comes into being on the cell `cell`.
    fn stand(&mut self, entity: u64, team: i64, cell: [i32; 3], away: bool) {
        let at = standing_at(cell);
        self.say(wire::spawn(entity, team, at, away));
        self.0.push(wire::hop(entity, at));
    }
}

impl WorldHost {
    /// The flags of `world`'s match that are due at `now` go to their stands.
    pub(super) fn follow_flags(&mut self, world: WorldId, now: Instant) {
        let clock = self.clock_at(world, now);
        let Some(game) = self.matches.get_mut(&world) else {
            return;
        };
        let players: Vec<u64> = game.players.values().map(|f| f.entity).collect();
        let (playing, service) = (game.state == State::Playing, game.game_service);
        let Some(flags) = game.flags.as_mut().filter(|_| playing) else {
            return;
        };
        let mut told = Told::default();
        for flag in &mut flags.flags {
            match flag.at {
                At::Gone { due } if due <= now => {}
                At::Ground {
                    entity,
                    cell,
                    due: Some(due),
                    ..
                } if due <= now => told.0.push(despawn(entity, cell)),
                _ => continue,
            }
            let entity = self.registry.next_entity_id().0;
            let cell = flag.stand;
            flag.at = At::Ground {
                entity,
                cell,
                due: None,
                since: clock,
            };
            told.stand(entity, flag.team, cell, false);
            let spawned = |&player| wire::event(player, FlagEvent::Spawned, entity);
            told.0.extend(players.iter().map(spawned));
        }
        if !told.0.is_empty() {
            told.say(flags.places(service));
            self.tell_match(world, &told.0);
        }
    }

    /// `session`'s player, moving `from` one place `to` another, takes a flag it touches, sends its own
    /// team's home and scores with the one it carries.
    pub(super) fn touch_flags(
        &mut self,
        world: WorldId,
        session: SessionId,
        (from, to): ([f32; 3], [f32; 3]),
        now: Instant,
    ) {
        let Some(data) = self.minigames.as_ref().map(|m| m.data.pvp.flags) else {
            return;
        };
        let Some(slot) = self.free_slot(world, session, now) else {
            return;
        };
        let item = self.registry.next_entity_id().0;
        let Some(game) = self.matches.get_mut(&world) else {
            return;
        };
        let touched = |cell: [i32; 3]| minigame::touches(&data.reach, from, to, cell);
        let told = game.flag_touched(session, (item, slot), &data, now, &touched);
        let team = game.players.get(&session).map(|fighter| fighter.team);
        let won = team.is_some_and(|team| game.wins(game.team_score(team)));
        self.tell_match(world, &told);
        if won {
            info!(world = %world, "a PvP match is won on its flags");
            self.end_match(world, now);
        }
    }

    /// `session`'s player died or left: the flag it carries lies where it was.
    pub(super) fn drop_flag(&mut self, world: WorldId, session: SessionId, now: Instant) {
        let carried = |game: &Match| game.flags.as_ref()?.carried_by(session);
        let Some(index) = self.matches.get(&world).and_then(carried) else {
            return;
        };
        let Some(data) = self.pvp_data().map(|data| data.flags) else {
            return;
        };
        let clock = self.clock_at(world, now);
        let last = (self.matches.get(&world)).and_then(|game| game.players.get(&session)?.last);
        let entity = self.registry.next_entity_id().0;
        let feet = last.map(|at| at.map(|v| v.floor() as i32));
        let cell = feet.map(|cell| {
            let ground = self.on_ground(world, cell);
            [ground.x, ground.y, ground.z]
        });
        let Some(game) = self.matches.get_mut(&world) else {
            return;
        };
        let players: Vec<u64> = game.players.values().map(|f| f.entity).collect();
        let service = game.game_service;
        let Some(flags) = game.flags.as_mut() else {
            return;
        };
        let flag = &mut flags.flags[index];
        let At::Carried { player, slot, .. } = flag.at else {
            return;
        };
        let cell = cell.unwrap_or(flag.stand);
        flag.at = At::Ground {
            entity,
            cell,
            due: Some(now + Duration::from_secs_f64(data.loose_s)),
            since: clock,
        };
        let mut told = Told::default();
        told.stand(entity, flag.team, cell, true);
        let spawned = |&other| wire::event(other, FlagEvent::Spawned, entity);
        told.0.extend(players.iter().map(spawned));
        told.0.push(wire::event(player, FlagEvent::Dropped, entity));
        told.say(wire::held(player, slot, None));
        told.say(flags.places(service));
        debug!(world = %world, player, "a flag is dropped");
        self.tell_match(world, &told.0);
    }

    /// The flags as they are, for a newcomer to `world`'s match.
    pub(super) fn flags_for_newcomer(&self, world: WorldId) -> Vec<RawMessage> {
        let mut told = Told::default();
        let game = self.matches.get(&world);
        let Some((game, flags)) = game.and_then(|game| Some((game, game.flags.as_ref()?))) else {
            return told.0;
        };
        for flag in &flags.flags {
            match flag.at {
                At::Ground {
                    entity, cell, due, ..
                } => told.stand(entity, flag.team, cell, due.is_some()),
                At::Carried {
                    player, item, slot, ..
                } => {
                    told.say(wire::held(player, slot, Some((item, flag.team))));
                }
                At::Gone { .. } => {}
            }
        }
        told.say(flags.places(game.game_service));
        told.0
    }
}

impl Match {
    /// The flags leave their carriers at the match's end.
    pub(super) fn flags_down(&mut self) -> Vec<RawMessage> {
        let mut told = Told::default();
        for flag in self.flags.iter_mut().flat_map(|flags| &mut flags.flags) {
            if let At::Carried { player, slot, .. } = flag.at {
                flag.at = At::Gone {
                    due: Instant::now(),
                };
                told.say(wire::held(player, slot, None));
            }
        }
        told.0
    }

    /// What the player of `session` does with the flags whose cells it has `touched`: the
    /// messages for all. `item` is a new id and `slot` a free one of its bar, for a flag it takes.
    fn flag_touched(
        &mut self,
        session: SessionId,
        (item, slot): (u64, usize),
        data: &PvpFlags,
        now: Instant,
        touched: &dyn Fn([i32; 3]) -> bool,
    ) -> Vec<RawMessage> {
        let (service, board) = (self.game_service, self.board);
        let mut told = Told::default();
        let (Some(flags), Some(fighter)) = (self.flags.as_mut(), self.players.get_mut(&session))
        else {
            return told.0;
        };
        let (player, team) = (fighter.entity, fighter.team);
        let mut carried = flags.carried_by(session);
        let mut changed = false;
        for (index, flag) in flags.flags.iter_mut().enumerate() {
            let At::Ground {
                entity, cell, due, ..
            } = flag.at
            else {
                continue;
            };
            if !touched(cell) {
                continue;
            }
            if flag.team == team {
                // At its stand it stays there.
                if due.is_none() {
                    continue;
                }
                flag.at = At::Gone { due: now };
                fighter.returns += 1;
                told.0
                    .push(wire::event(player, FlagEvent::Returned, entity));
            } else {
                if carried.is_some() {
                    continue;
                }
                carried = Some(index);
                flag.at = At::Carried {
                    session,
                    player,
                    item,
                    slot,
                };
                told.0
                    .push(wire::event(player, FlagEvent::PickedUp, entity));
                told.say(wire::held(player, slot, Some((item, flag.team))));
            }
            told.0.push(despawn(entity, cell));
            changed = true;
        }
        let takes = flags.takes.get(&team).map_or(&[][..], Vec::as_slice);
        let scored = carried.filter(|_| takes.iter().any(|&cell| touched(cell)));
        if let Some(index) = scored
            && let At::Carried { item, slot, .. } = flags.flags[index].at
        {
            let flag = &mut flags.flags[index];
            let (points, back_s) = if flag.team == NEUTRAL {
                (data.neutral_points, data.neutral_back_s)
            } else {
                (data.team_points, data.team_back_s)
            };
            flag.at = At::Gone {
                due: now + Duration::from_secs_f64(back_s),
            };
            fighter.score += points;
            fighter.captures += 1;
            fighter.fought = true;
            let row = Row::default()
                .with(CAPTURES_FIELD, Val::Int(fighter.captures.into()))
                .with(SCORE_FIELD, Val::Int(fighter.score.into()));
            let key = fighter.key();
            told.0.push(wire::event(player, FlagEvent::Captured, item));
            told.say(wire::held(player, slot, None));
            changed = true;
            let score = self.team_score(team);
            let scored = Board::default()
                .patch(key, row)
                .team_score(team, score.into());
            match scored.update(board) {
                Ok(update) => told.0.extend(update),
                Err(error) => error!(%error, "a captured flag could not be counted"),
            }
        }
        if changed && let Some(flags) = &self.flags {
            told.say(flags.places(service));
        }
        told.0
    }
}
