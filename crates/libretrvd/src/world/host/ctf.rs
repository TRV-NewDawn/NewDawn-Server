//! Capture the Flag's flags (data/minigames.yaml `pvp.flags`): each team's own and a neutral one, at the flag
//! tags of a PvP match's map ([`super::pvp`]). A flag stands at its place, is carried, lies loose where its
//! carrier lost it, or is away for a while after it was brought. Seen in 7 recorded matches.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use libretrv_codec::RawMessage;
use libretrv_entity::Val;
use libretrv_store::WorldId;
use libretrv_world::minigame::{
    FLAG_CAPTURE_TAGS, FLAG_SPAWN_TAGS, NEUTRAL_FLAG_TAG, body_meets_ball, body_meets_cell,
    capture_cell,
};
use libretrv_world::{BlockPos, SessionId};
use tracing::{debug, error, info};

use super::WorldHost;
use super::pvp::{CAPTURES_FIELD, Match, RETURNS_FIELD, SCORE_FIELD};
use super::tally::{MatchKind, PvpCount};
use crate::protocol;
use crate::protocol::minigames::{self as wire, Board, NO_TEAM, Row, StandingFlag, State, Team};
use crate::world::content::{ByFlag, PvpFlags};
use crate::world::net_event::{
    FLAG_CAPTURED, FLAG_DROPPED, FLAG_PICKED_UP, FLAG_RETURNED, FLAG_SPAWNED,
};

/// The player's own dodge, which drops a carried flag (seen: 0.3 s after the key).
pub(super) const DODGE_PATH: &str = "ability_dodge";

/// The longest move between two looks swept for flags; a longer one is a teleport, which touches only
/// what is where it ends.
const LONGEST_SWEEP: f32 = 8.0;

/// A match's flags and the blocks they are brought to.
#[derive(Debug)]
pub(super) struct Flags {
    flags: Vec<Flag>,
    /// The capture blocks' cells, each with the team that brings flags there.
    goals: Vec<([i32; 3], i64)>,
}

#[derive(Debug)]
struct Flag {
    /// Its team, [`NO_TEAM`] for the neutral one.
    team: i64,
    /// The cells it may stand at, one drawn each time.
    spots: Vec<[i32; 3]>,
    place: Place,
}

#[derive(Debug, Clone, Copy)]
enum Place {
    /// Nowhere until then, for good without a time.
    Away(Option<Instant>),
    /// In the world; loose since then when it isn't at its place.
    Stands(StandingFlag, Option<Instant>),
    Carried {
        by: SessionId,
        /// Its entity before it was taken up.
        was: u64,
    },
}

impl Flag {
    /// What of `values` is this flag's.
    fn of<T: Copy>(&self, values: ByFlag<T>) -> T {
        if self.team == NO_TEAM {
            values.neutral
        } else {
            values.team
        }
    }
}

impl Flags {
    /// The flags of `teams` and the neutral one on a map whose cells of a gameplay tag `cells` gives.
    pub(super) fn on(teams: &[Team], cells: impl Fn(u8) -> Vec<[i32; 3]>) -> Self {
        let own = (teams.iter().zip(FLAG_SPAWN_TAGS)).map(|(team, tag)| (team.id, tag));
        let flag = |(team, tag): (i64, u8)| Flag {
            team,
            spots: cells(tag),
            place: Place::Away(None),
        };
        let flags = own.chain([(NO_TEAM, NEUTRAL_FLAG_TAG)]).map(flag);
        let goals = (teams.iter().zip(FLAG_CAPTURE_TAGS)).flat_map(|(team, tag)| {
            let cells = cells(tag).into_iter();
            cells.map(|cell| (cell, team.id))
        });
        Self {
            flags: flags.filter(|flag| !flag.spots.is_empty()).collect(),
            goals: goals.collect(),
        }
    }

    /// Whether every team has a flag to lose and a block to bring one to.
    pub(super) fn playable(&self) -> bool {
        let teams = self
            .flags
            .iter()
            .filter(|flag| flag.team != NO_TEAM)
            .count();
        let goals: std::collections::BTreeSet<i64> = self.goals.iter().map(|goal| goal.1).collect();
        teams >= 2 && goals.len() >= teams
    }

    /// The flag `session`'s player carries.
    fn carried_by(&self, session: SessionId) -> Option<usize> {
        let carries =
            |flag: &Flag| matches!(flag.place, Place::Carried { by, .. } if by == session);
        self.flags.iter().position(carries)
    }
}

impl Match {
    /// The flags as the game service's f4 tells them.
    fn flags_told(&self) -> Option<RawMessage> {
        let flags = &self.flags.as_ref()?.flags;
        let carried = flags.iter().filter_map(|flag| match flag.place {
            Place::Carried { by, .. } => Some((self.players.get(&by)?.entity, flag.team)),
            _ => None,
        });
        let standing = flags.iter().filter_map(|flag| match flag.place {
            Place::Stands(standing, _) => Some(standing),
            _ => None,
        });
        let (carried, standing): (Vec<_>, Vec<_>) = (carried.collect(), standing.collect());
        let told = wire::flags_state(self.game_service, &carried, &standing);
        told.inspect_err(|error| error!(%error, "no flags for a match"))
            .ok()
    }

    /// `name` of the flag entity `flag` on every player.
    fn on_everyone(&self, name: &str, flag: u64) -> Vec<RawMessage> {
        let players = self.players.values();
        players
            .map(|f| wire::flag_event(f.entity, name, flag))
            .collect()
    }
}

impl WorldHost {
    /// The match of `world` begins: its flags stand at their places.
    pub(super) fn raise_flags(&mut self, world: WorldId, now: Instant) {
        let count = (self.matches.get(&world))
            .and_then(|game| game.flags.as_ref())
            .map_or(0, |flags| flags.flags.len());
        let mut frame = Vec::new();
        for index in 0..count {
            frame.extend(self.stand_flag(world, index, None, now));
        }
        self.tell_flags(world, frame);
    }

    /// The capture blocks of the match of `world` shown, once its lobby is over.
    pub(super) fn show_captures(&mut self, world: WorldId) {
        let game = self.matches.get(&world);
        let Some(goals) = game
            .and_then(|game| game.flags.as_ref())
            .map(|f| f.goals.clone())
        else {
            return;
        };
        let mut events = Vec::new();
        for ([x, y, z], team) in goals {
            let shown = Some(capture_cell(team));
            events.extend(
                self.registry
                    .show_cell(world, BlockPos::new(x, y, z), shown),
            );
        }
        self.route(events, None);
    }

    /// The flag `index` of the match of `world` in the world as a new entity: `loose` in that cell, or at one of
    /// its places. What everyone is told, but for the service's state.
    fn stand_flag(
        &mut self,
        world: WorldId,
        index: usize,
        loose: Option<[i32; 3]>,
        now: Instant,
    ) -> Vec<RawMessage> {
        let since = self.clock_at(world, now);
        let entity = self.registry.next_entity_id().0;
        let mut drawn = [0; 4];
        let _ = getrandom::fill(&mut drawn);
        let drawn = u32::from_le_bytes(drawn) as usize;
        let Some(game) = self.matches.get_mut(&world) else {
            return Vec::new();
        };
        let Some(flag) = (game.flags.as_mut()).and_then(|flags| flags.flags.get_mut(index)) else {
            return Vec::new();
        };
        let cell = loose.unwrap_or_else(|| flag.spots[drawn % flag.spots.len()]);
        let standing = StandingFlag {
            entity,
            cell,
            loose: loose.is_some(),
            since,
            team: flag.team,
        };
        flag.place = Place::Stands(standing, loose.map(|_| now));
        let born = wire::flag_spawn(&standing);
        let born = born.inspect_err(|error| error!(%error, "a flag could not be built"));
        let mut frame: Vec<RawMessage> = born.into_iter().flatten().collect();
        frame.extend(game.on_everyone(FLAG_SPAWNED, entity));
        frame
    }

    /// `frame` and the flags' state after it, for everyone in the match of `world`.
    fn tell_flags(&mut self, world: WorldId, mut frame: Vec<RawMessage>) {
        if frame.is_empty() {
            return;
        }
        frame.extend(self.matches.get(&world).and_then(Match::flags_told));
        self.tell_match(world, &frame);
    }

    /// The flag `session`'s player carries lies loose where it is: it died, dodged or left. Lost below the
    /// ground it is away as a captured one is.
    pub(super) fn drop_flag(&mut self, session: SessionId, now: Instant) {
        let Some(world) = self.registry.world_of(session) else {
            return;
        };
        let Some(game) = self.matches.get(&world) else {
            return;
        };
        let index = (game.flags.as_ref()).and_then(|flags| flags.carried_by(session));
        let (Some(index), Some(carrier)) = (index, game.players.get(&session)) else {
            return;
        };
        let carrier = carrier.entity;
        let Some(rules) = self.pvp_data().map(|data| data.flags) else {
            return;
        };
        let feet = (self.registry.instance(world))
            .and_then(|instance| instance.player(session))
            .map(|player| player.position.to_array());
        let mut frame: Vec<RawMessage> = wire::carries(carrier, None).into_iter().collect();
        match feet.filter(|feet| feet[1] >= 0.0) {
            Some(feet) => {
                let cell = feet.map(|v| v.floor() as i32);
                frame.extend(self.stand_flag(world, index, Some(cell), now));
                let flag = (self.matches.get(&world))
                    .and_then(|game| game.flags.as_ref())
                    .map(|flags| flags.flags[index].place);
                if let Some(Place::Stands(flag, _)) = flag {
                    frame.push(wire::flag_event(carrier, FLAG_DROPPED, flag.entity));
                }
            }
            None => {
                if let Some(flags) = self.matches.get_mut(&world).and_then(|m| m.flags.as_mut()) {
                    let flag = &mut flags.flags[index];
                    let back = Duration::from_secs_f64(flag.of(rules.back_s));
                    flag.place = Place::Away(Some(now + back));
                }
            }
        }
        debug!(world = %world, session = %session, "a flag was dropped");
        self.tell_flags(world, frame);
    }

    /// What the match of `world` has to tell a player who comes while it plays: the flags in the world, those
    /// carried and the service's state.
    pub(super) fn flags_for_newcomer(&self, world: WorldId) -> Vec<RawMessage> {
        let Some(game) = self.matches.get(&world) else {
            return Vec::new();
        };
        let (Some(flags), State::Playing) = (&game.flags, game.state) else {
            return Vec::new();
        };
        let mut told = Vec::new();
        for flag in &flags.flags {
            match flag.place {
                Place::Stands(standing, _) => {
                    told.extend(wire::flag_spawn(&standing).into_iter().flatten());
                }
                Place::Carried { by, was } => {
                    let carrier = game.players.get(&by).map(|fighter| fighter.entity);
                    let held = carrier.map(|entity| wire::carries(entity, Some((was, flag.team))));
                    told.extend(held.and_then(Result::ok));
                }
                Place::Away(_) => {}
            }
        }
        told.extend(game.flags_told());
        told
    }

    /// The flags of the match of `world` at `now`: those touched on the way since the last look are taken up,
    /// sent home or brought, and those due stand at their places again.
    pub(super) fn follow_flags(&mut self, world: WorldId, now: Instant) {
        let Some(rules) = self.pvp_data().map(|data| data.flags) else {
            return;
        };
        let Some(game) = self.matches.get_mut(&world) else {
            return;
        };
        if game.flags.is_none() || game.state != State::Playing {
            return;
        }
        let Some(instance) = self.registry.instance(world) else {
            return;
        };
        let mut walks: BTreeMap<SessionId, ([f32; 3], [f32; 3])> = BTreeMap::new();
        for (&session, fighter) in &mut game.players {
            let living = instance
                .player(session)
                .filter(|_| !self.registry.is_dead(session));
            let Some(at) = living.map(|player| player.position.to_array()) else {
                fighter.last = None;
                continue;
            };
            let from = fighter.last.replace(at).unwrap_or(at);
            let far = (0..3).any(|axis| (at[axis] - from[axis]).abs() > LONGEST_SWEEP);
            walks.insert(session, (if far { at } else { from }, at));
        }
        for (session, walk) in walks {
            self.touch_flags(world, session, walk, &rules, now);
        }
        self.flags_due(world, &rules, now);
    }

    /// `session`'s player walked `from` to `at`: a carrier who touched a capture block of its team has brought its
    /// flag; another takes up an enemy's or the neutral flag it touched, or sends its own team's loose one home.
    fn touch_flags(
        &mut self,
        world: WorldId,
        session: SessionId,
        (from, at): ([f32; 3], [f32; 3]),
        rules: &PvpFlags,
        now: Instant,
    ) {
        let Some(game) = self.matches.get_mut(&world) else {
            return;
        };
        if game.state != State::Playing {
            return;
        }
        let (Some(flags), Some(fighter)) = (&mut game.flags, game.players.get_mut(&session)) else {
            return;
        };
        let (own, team) = (fighter.entity, fighter.team);
        if let Some(index) = flags.carried_by(session) {
            let brought = (flags.goals.iter())
                .any(|&(cell, of)| of == team && body_meets_cell(from, at, cell));
            if brought {
                self.capture(world, session, index, rules, now);
            }
            return;
        }
        let touched = flags.flags.iter().enumerate().find_map(|(index, flag)| {
            let Place::Stands(standing, loose) = flag.place else {
                return None;
            };
            let middle = standing.cell.map(|v| v as f32 + 0.5);
            let matters = flag.team != team || loose.is_some();
            let near = matters && body_meets_ball(from, at, middle, rules.touch);
            near.then_some((index, standing))
        });
        let Some((index, standing)) = touched else {
            return;
        };
        let middle = standing.cell.map(|v| v as f32 + 0.5);
        let gone = protocol::object_despawn(standing.entity, middle);
        if flags.flags[index].team != team {
            flags.flags[index].place = Place::Carried {
                by: session,
                was: standing.entity,
            };
            fighter.flagged = true;
            let of = standing.team;
            let mut frame = vec![wire::flag_event(own, FLAG_PICKED_UP, standing.entity)];
            frame.extend(wire::carries(own, Some((standing.entity, of))).ok());
            frame.push(gone);
            debug!(world = %world, session = %session, of, "a flag is taken up");
            self.tell_flags(world, frame);
            return;
        }
        fighter.returns += 1;
        let row = Row::default().with(RETURNS_FIELD, Val::Int(fighter.returns.into()));
        let row = Board::default()
            .patch(fighter.key(), row)
            .update(game.board);
        let mut frame = vec![wire::flag_event(own, FLAG_RETURNED, standing.entity)];
        frame.extend(row.ok().flatten());
        frame.push(gone);
        debug!(world = %world, session = %session, "a flag is sent home");
        frame.extend(self.stand_flag(world, index, None, now));
        self.tell_flags(world, frame);
        self.count_pvp(session, PvpCount::Returned, 1, MatchKind::Flags);
    }

    /// `session`'s player brought the flag `index` of the match of `world`: its points, and the match's end when
    /// they are enough.
    fn capture(
        &mut self,
        world: WorldId,
        session: SessionId,
        index: usize,
        rules: &PvpFlags,
        now: Instant,
    ) {
        let Some(game) = self.matches.get_mut(&world) else {
            return;
        };
        let Some(flag) = (game.flags.as_mut()).and_then(|flags| flags.flags.get_mut(index)) else {
            return;
        };
        let Place::Carried { was, .. } = flag.place else {
            return;
        };
        let (of, points) = (flag.team, flag.of(rules.points));
        let back = Duration::from_secs_f64(flag.of(rules.back_s));
        flag.place = Place::Away(Some(now + back));
        let total = game.score(session, points);
        let won = game.won_by(total);
        let Some(fighter) = game.players.get_mut(&session) else {
            return;
        };
        fighter.captures += 1;
        let row = Row::default()
            .with(CAPTURES_FIELD, Val::Int(fighter.captures.into()))
            .with(SCORE_FIELD, Val::Int(fighter.points));
        let (own, key, team) = (fighter.entity, fighter.key(), fighter.team);
        let board = Board::default().patch(key, row).team_score(team, total);
        let mut frame = vec![wire::flag_event(own, FLAG_CAPTURED, was)];
        frame.extend(wire::carries(own, None).ok());
        match board.update(game.board) {
            Ok(update) => frame.extend(update),
            Err(error) => error!(%error, "a captured flag could not be shown"),
        }
        info!(world = %world, session = %session, of, team, total, "a flag is captured");
        self.tell_flags(world, frame);
        self.count_pvp(session, PvpCount::Captured, 1, MatchKind::Flags);
        if won {
            info!(world = %world, team, "a match is won by its flags");
            self.end_match(world, now);
        }
    }

    /// The flags of the match of `world` away long enough stand at their places again, and a loose one nobody
    /// touched goes home.
    fn flags_due(&mut self, world: WorldId, rules: &PvpFlags, now: Instant) {
        let Some(game) = self
            .matches
            .get(&world)
            .filter(|game| game.state == State::Playing)
        else {
            return;
        };
        let loose = Duration::from_secs_f64(rules.loose_s);
        let flags = game
            .flags
            .iter()
            .flat_map(|flags| flags.flags.iter().enumerate());
        let due: Vec<(usize, Option<StandingFlag>)> = flags
            .filter_map(|(index, flag)| match flag.place {
                Place::Away(Some(back)) if back <= now => Some((index, None)),
                Place::Stands(standing, Some(since)) if since + loose <= now => {
                    Some((index, Some(standing)))
                }
                _ => None,
            })
            .collect();
        let mut frame = Vec::new();
        for (index, lay) in due {
            if let Some(lay) = lay {
                let middle = lay.cell.map(|v| v as f32 + 0.5);
                frame.push(protocol::object_despawn(lay.entity, middle));
            }
            frame.extend(self.stand_flag(world, index, None, now));
        }
        self.tell_flags(world, frame);
    }
}
