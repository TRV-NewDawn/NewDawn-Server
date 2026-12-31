//! The PvP matches an admin opens (data/minigames.yaml's `pvp:`, "PvP match").

mod flags;
mod powerups;

use std::collections::BTreeMap;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use libretrv_admin::results::{PvpPlayer, PvpReport};
use libretrv_codec::RawMessage;
use libretrv_content::dungeon::{KitLimits, load_poi};
use libretrv_entity::Val;
use libretrv_store::{AccountId, Store, WorldId, WorldKind};
use libretrv_world::dungeons::FilePieces;
use libretrv_world::minigame::{self, CLASS_RULE_TAG, SPAWN_TAG, Side};
use libretrv_world::pads::Pads;
use libretrv_world::{EntityId, ObjectSpec, SessionId, WorldError};
use tracing::{debug, error, info, warn};

use super::minigame::{LONGEST_SWEEP, centre_top};
use super::tally::{PvpCount, PvpKind};
use super::{Delivery, GameMap, HostedWorld, WorldHost};
use crate::protocol;
use crate::protocol::minigames::{self as wire, Board, GAME_TEAM, LONE_TEAMS, Row, State, Team};
use crate::world::content::{BAR_SLOTS, PvpData, PvpMode};

/// The label of a match's world, its name's stem.
const LABEL: &str = "pvp";

/// The scoreboard row's kills, deaths and score.
const KILLS_FIELD: u64 = 4;
const DEATHS_FIELD: u64 = 5;

/// The scoreboard row's place at a free-for-all's end, from 1.
const PLACE_FIELD: u64 = 26;
const SCORE_FIELD: u64 = 10;

/// The match whose lobby the hub's portal leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpenMatch {
    pub(crate) world: WorldId,
    /// The hub's portal of its mode.
    pub(crate) portal: String,
}

/// What an admin's `pvp.open` asks for, its defaults filled in.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MatchSetup {
    pub(crate) mode: String,
    /// The map, an archive file's stem.
    pub(crate) map: String,
    pub(crate) kills: u32,
    /// The longest play, in seconds.
    pub(crate) play_s: f64,
    /// Whether the queue made it: its wins count as quick games won.
    pub(crate) queued: bool,
}

/// Why an admin's `pvp.open` was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum PvpRefusal {
    #[error(
        "PvP matches are played on the dungeon archive's maps; world.dungeon_archive is not set"
    )]
    NoArchive,
    #[error("no PvP mode {0:?} in data/minigames.yaml")]
    NoMode(String),
    #[error("world.dungeon_archive holds no map {0:?}")]
    NoMap(String),
    #[error("the match's world cannot be served (NM_WORLD_INFO code {0}); see trvd's log")]
    Unserved(i32),
}

/// What comes next in a match's course, after its lobby.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Beat {
    Close,
    Prepare,
    Spawn,
    /// The countdown's number `n`, after the spawn's.
    Count(u32),
    Begin,
    Warn,
    End,
    Home,
    Done,
}

impl Beat {
    /// Seconds from the lobby's end to this beat by `data`, for a play of `play_s`; `None` for
    /// the way home, due `exit_s` after the end, whenever it came.
    fn after(self, data: &PvpData, play_s: f64) -> Option<f64> {
        let begins = data.spawn_s + f64::from(data.countdown_s);
        match self {
            Self::Close => Some(0.0),
            Self::Prepare => Some(data.announce_s),
            Self::Spawn => Some(data.spawn_s),
            Self::Count(n) => Some(data.spawn_s + f64::from(data.countdown_s.saturating_sub(n))),
            Self::Begin => Some(begins),
            Self::Warn => Some(begins + (play_s - data.warning_s).max(0.0)),
            Self::End => Some(begins + play_s),
            Self::Home | Self::Done => None,
        }
    }

    /// The beat after this one.
    fn next(self, data: &PvpData) -> Self {
        match self {
            Self::Close => Self::Prepare,
            Self::Prepare => Self::Spawn,
            Self::Spawn if data.countdown_s > 1 => Self::Count(data.countdown_s - 1),
            Self::Count(n) if n > 1 => Self::Count(n - 1),
            Self::Spawn | Self::Count(_) => Self::Begin,
            Self::Begin => Self::Warn,
            Self::Warn => Self::End,
            Self::End => Self::Home,
            Self::Home | Self::Done => Self::Done,
        }
    }
}

/// A match's player.
#[derive(Debug, Clone)]
struct Fighter {
    entity: u64,
    account: AccountId,
    team: i64,
    kills: u32,
    deaths: u32,
    /// Its kills; in Capture the Flag the points of its flags.
    score: i32,
    captures: u32,
    /// Its own team's flags it sent home.
    returns: u32,
    /// Where it last was.
    last: Option<[f32; 3]>,
    /// Whether it hit another player.
    fought: bool,
    /// When it may come back from its death.
    back: Option<Instant>,
    hand: powerups::Hand,
    /// Its arrival.
    since: Instant,
}

impl Fighter {
    /// Its scoreboard row's key ([`wire::row_key`]).
    fn key(&self) -> u64 {
        wire::row_key(self.account.0)
    }
}

/// Where a match's end placed a player still in it, for its pay (`super::battle`).
#[derive(Debug, Clone)]
pub(super) struct Placing {
    pub(super) session: SessionId,
    pub(super) account: AccountId,
    /// Whether the match was a team match.
    pub(super) team: bool,
    pub(super) kind: PvpKind,
    pub(super) queued: bool,
    pub(super) captures: u32,
    pub(super) returns: u32,
    pub(super) points: i32,
    /// Whether it won: the winner, or a player of the winning team.
    pub(super) won: bool,
    /// Its place: 0 the winners, 1 a free-for-all's runner-up, 2 every other player.
    pub(super) place: u8,
    /// Whether it hit another player.
    pub(super) fought: bool,
    /// Whether it made the match's first kill.
    pub(super) first_blood: bool,
    /// Its seconds in the match from the players' spawn on, the countdown among them.
    pub(super) seconds: i64,
}

/// One PvP match, its world's.
#[derive(Debug)]
pub(super) struct Match {
    setup: MatchSetup,
    look: PvpMode,
    teams: Vec<Team>,
    /// The free-for-all's spawns, where the lobby takes its players.
    spawns: Vec<[f32; 3]>,
    /// Each team's spawns.
    sides: BTreeMap<i64, Vec<[f32; 3]>>,
    barred: u8,
    /// Capture the Flag's.
    flags: Option<flags::Flags>,
    powerups: Option<powerups::Powerups>,
    /// The scores of those who left, by team.
    left: BTreeMap<i64, i32>,
    game_service: u64,
    board: u64,
    state: State,
    opened: Instant,
    /// The lobby's end, set at the first arrival.
    starts: Option<Instant>,
    next: Beat,
    /// When the players go home, set at the end.
    home: Option<Instant>,
    next_waiting: Option<Instant>,
    next_sync: Option<Instant>,
    /// The seats promised to accounts on their way in, each until its world login is due, with
    /// the account's PvP team mates (`crate::pvp_teams`), which pick its side.
    promised: BTreeMap<AccountId, (Instant, Vec<AccountId>)>,
    players: BTreeMap<SessionId, Fighter>,
    arrivals: usize,
    /// When its players were sent to their spawns, the countdown before its play.
    spawned: Option<Instant>,
    first_kill: Option<SessionId>,
    /// Its players as its end placed them, until paid.
    placings: Vec<Placing>,
}

impl Match {
    /// A match of `setup` in the mode `look` whose lobby waits for its first player: `teams`, its
    /// lobby's `spawns` and each team's `sides`; no ride barred, its services still to be named.
    fn lobby(
        setup: MatchSetup,
        look: PvpMode,
        teams: Vec<Team>,
        spawns: Vec<[f32; 3]>,
        sides: BTreeMap<i64, Vec<[f32; 3]>>,
    ) -> Self {
        Self {
            setup,
            look,
            teams,
            spawns,
            sides,
            barred: 0,
            flags: None,
            powerups: None,
            left: BTreeMap::new(),
            game_service: 0,
            board: 0,
            state: State::Lobby,
            opened: Instant::now(),
            starts: None,
            next: Beat::Close,
            home: None,
            next_waiting: None,
            next_sync: None,
            promised: BTreeMap::new(),
            players: BTreeMap::new(),
            arrivals: 0,
            spawned: None,
            first_kill: None,
            placings: Vec::new(),
        }
    }

    /// Whether it takes another player through the portal: in its lobby with a seat left.
    fn open(&self) -> bool {
        self.state == State::Lobby && self.promised.len() + self.players.len() < self.look.capacity
    }

    /// The team of the next player, whose PvP team mates are `mates`: a mate's team while it has
    /// room, else the team with fewest players, the lower id first; a team of its own in a
    /// free-for-all.
    fn team_for_next(&self, mates: &[AccountId]) -> i64 {
        let taken = |team: i64| (self.players.values()).filter(|f| f.team == team).count();
        if self.look.teams == 0 {
            return (LONE_TEAMS..)
                .find(|&team| taken(team) == 0)
                .unwrap_or(LONE_TEAMS);
        }
        let room = self.look.capacity / self.look.teams.max(1);
        let mates_team = (self.players.values())
            .filter(|fighter| mates.contains(&fighter.account))
            .map(|fighter| fighter.team)
            .find(|&team| taken(team) < room);
        if let Some(team) = mates_team {
            return team;
        }
        (self.teams.iter())
            .map(|team| team.id)
            .min_by_key(|&team| (taken(team), team))
            .unwrap_or(0)
    }

    /// The side of `team`: its spawns, the free-for-all's for a team of its own.
    fn side(&self, team: i64) -> Side {
        let spawns = self.sides.get(&team).unwrap_or(&self.spawns).clone();
        Side { team, spawns }
    }

    /// The score of `team`, its players' together, those who left included.
    fn team_score(&self, team: i64) -> i32 {
        (self.players.values())
            .filter(|fighter| fighter.team == team)
            .map(|fighter| fighter.score)
            .sum::<i32>()
            + self.left.get(&team).copied().unwrap_or(0)
    }

    /// Its kind for its players' counters.
    fn kind(&self) -> PvpKind {
        match (self.look.flags, self.look.teams) {
            (true, _) => PvpKind::CaptureFlag,
            (false, 0) => PvpKind::Deathmatch,
            (false, _) => PvpKind::TeamDeathmatch,
        }
    }

    /// Whether `points`, a player's or a team's, win it.
    fn wins(&self, points: i32) -> bool {
        self.setup.kills > 0 && i64::from(points) >= i64::from(self.setup.kills)
    }

    /// Where the match is, in words.
    fn phase(&self) -> &'static str {
        match (self.state, self.next) {
            (State::Lobby, _) => "lobby",
            (State::Playing, _) => "playing",
            (State::Over, Beat::Home) => "over",
            (State::Over, _) => "going home",
            _ => "starting",
        }
    }

    /// Each player's place at the end `now` ([`Placing`]): the winners first; in a
    /// free-for-all the most points of the rest second, the earlier player first on a tie.
    fn placings(&self, now: Instant) -> Vec<Placing> {
        let (team, winner) = self.winner();
        let won = |f: &Fighter| winner.map_or(f.team == team, |entity| f.entity == entity);
        let spawned = self.spawned.unwrap_or(now);
        let runner_up = (self.look.teams == 0)
            .then(|| {
                let rest = self.players.values().filter(|f| !won(f));
                rest.fold(None::<&Fighter>, |best, f| match best {
                    Some(best) if best.score >= f.score => Some(best),
                    _ => Some(f),
                })
            })
            .flatten()
            .map(|f| f.entity);
        let placing = |(&session, f): (&SessionId, &Fighter)| {
            let place = if won(f) {
                0
            } else if runner_up == Some(f.entity) {
                1
            } else {
                2
            };
            let from = f.since.max(spawned);
            Placing {
                session,
                account: f.account,
                team: self.look.teams > 0,
                kind: self.kind(),
                queued: self.setup.queued,
                captures: f.captures,
                returns: f.returns,
                points: f.score,
                won: won(f),
                place,
                fought: f.fought,
                first_blood: self.first_kill == Some(session),
                seconds: now.saturating_duration_since(from).as_secs() as i64,
            }
        };
        self.players.iter().map(placing).collect()
    }

    /// The winning team, and in a free-for-all its one player's entity: the highest
    /// score, the earlier player or lower team first on a tie. A team that all left does not win.
    fn winner(&self) -> (i64, Option<u64>) {
        if self.look.teams == 0 {
            let best = (self.players.values()).fold(None::<&Fighter>, |best, fighter| match best {
                Some(best) if best.score >= fighter.score => Some(best),
                _ => Some(fighter),
            });
            return best.map_or((LONE_TEAMS, None), |f| (f.team, Some(f.entity)));
        }
        let team = (self.teams.iter())
            .map(|team| team.id)
            .filter(|&id| self.players.values().any(|fighter| fighter.team == id))
            .fold(None::<(i64, i32)>, |best, team| {
                let score = self.team_score(team);
                match best {
                    Some(best) if best.1 >= score => Some(best),
                    _ => Some((team, score)),
                }
            });
        (team.map_or(0, |(team, _)| team), None)
    }
}

/// The teams of a match of the mode `look`: each player's own in a free-for-all, from
/// [`LONE_TEAMS`] in `data`'s lone colour, else the mode's from [`GAME_TEAM`] in `data`'s colours.
fn teams_of(look: &PvpMode, data: &PvpData) -> Vec<Team> {
    if look.teams == 0 {
        (0..look.capacity)
            .map(|n| Team {
                id: LONE_TEAMS + i64::try_from(n).unwrap_or(0),
                colour: data.lone_colour,
                name: wire::LONE_LOOK.0,
                trail: wire::LONE_LOOK.1,
            })
            .collect()
    } else {
        (data.colours.iter().take(look.teams).enumerate())
            .map(|(id, &colour)| {
                let (name, trail) = wire::TEAM_LOOKS.get(id).copied().unwrap_or_default();
                Team {
                    // The client counts its teams from 11 on (103-475 `0x140852790`).
                    id: GAME_TEAM + i64::try_from(id).unwrap_or(0),
                    colour,
                    name,
                    trail,
                }
            })
            .collect()
    }
}

impl WorldHost {
    /// The match whose lobby the hub's portal leads to, the cell every host shares.
    fn open_match(&self) -> Option<OpenMatch> {
        self.pvp_open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The lobby of `world` no longer takes players through the hub's portal.
    fn close_portal_of(&self, world: WorldId) {
        let mut open = self.pvp_open.lock().unwrap_or_else(PoisonError::into_inner);
        if open.as_ref().is_some_and(|open| open.world == world) {
            *open = None;
        }
    }

    /// The PvP data, `None` without the dungeon archive.
    pub(super) fn pvp_data(&self) -> Option<PvpData> {
        self.minigames.as_ref().map(|m| m.data.pvp.clone())
    }

    /// How often a running timer syncs, a coin game's.
    fn sync_every(&self) -> Duration {
        let every = self.minigames.as_ref().map_or(1.0, |m| m.data.sync_every_s);
        Duration::from_secs_f64(every)
    }

    /// A world for one match of `setup`. Its map is read from the archive and stamped as a coin
    /// game's ([`WorldHost::serve_minigame`]). The lobby is at its free-for-all spawn tags (else
    /// the team spawns, else on top of its centre). Each team's side is at its team's spawn tags
    /// (else the free-for-all's). It has the rides its rule tags allow, and is loaded with the
    /// game and scoreboard services and the mode's teams.
    pub(crate) fn serve_pvp(
        &mut self,
        store: &mut Store,
        setup: MatchSetup,
    ) -> Result<HostedWorld, WorldError> {
        let Some(minigames) = self.minigames.clone() else {
            return Err(WorldError::InvalidConfig("no dungeon archive".to_owned()));
        };
        let data = &minigames.data.pvp;
        let look = (data.modes.get(&setup.mode).cloned())
            .ok_or_else(|| WorldError::InvalidConfig(format!("no PvP mode {}", setup.mode)))?;
        let file = (minigames.pvp_map(&setup.map))
            .ok_or_else(|| WorldError::InvalidConfig(format!("no PvP map {}", setup.map)))?;
        let limits = KitLimits::DEFAULT;
        let kit = load_poi(&file, &limits)
            .map_err(|error| WorldError::InvalidConfig(format!("{}: {error}", file.display())))?;
        let source = FilePieces::new(limits);
        let offset = minigame::fitted_offset(&kit, minigames.data.offset);
        let pads = Pads::poi(Arc::new(kit), offset, &source, minigame::stand_record)?;
        let room = &pads.rooms()[0];
        let at = |tag: u8| -> Vec<[f32; 3]> {
            room.tagged(tag)
                .into_iter()
                .map(minigame::spawn_at)
                .collect()
        };
        let team_spawns: Vec<Vec<[f32; 3]>> = minigame::TEAM_SPAWN_TAGS.map(at).to_vec();
        let mut spawns = at(SPAWN_TAG);
        if spawns.is_empty() {
            spawns = team_spawns.concat();
        }
        if spawns.is_empty() {
            spawns.push(centre_top(&pads, offset));
        }
        let barred = minigame::map_barred_rides(&pads);
        let ids: Vec<i64> = (teams_of(&look, data).iter().take(look.teams))
            .map(|team| team.id)
            .collect();
        let flags = (look.flags.then(|| flags::Flags::of_map(&pads, &ids))).flatten();
        if look.flags && flags.is_none() {
            warn!(
                map = setup.map,
                "a map without the stands of Capture the Flag"
            );
        }
        let on = &self.registry.content().pvp_powerups_on;
        let powerups = (on.load(std::sync::atomic::Ordering::Relaxed))
            .then(|| powerups::Powerups::of_map(&pads))
            .flatten();
        if !room.tagged(CLASS_RULE_TAG).is_empty() {
            warn!(
                map = setup.map,
                "a PvP map forces a class trvd cannot name; not played"
            );
        }
        let teams = teams_of(&look, data);
        let sides = (teams.iter().take(look.teams))
            .zip(&team_spawns)
            .map(|(team, at)| {
                let at = if at.is_empty() { &spawns } else { at };
                (team.id, at.clone())
            })
            .collect();
        let pads = pads.arriving_at(spawns[0]);
        let id = self
            .registry
            .open_pads(store, pads, LABEL, WorldKind::Minigame)?;
        let hosted = self.hosted(store, id)?;
        let (game_service, board) = (
            self.registry.next_entity_id().0,
            self.registry.next_entity_id().0,
        );
        let path = format!("poi/{}", setup.map.to_ascii_lowercase());
        let times = [
            data.countdown_s as f32,
            setup.play_s as f32,
            data.lobby_s as f32,
            data.exit_s as f32,
        ];
        let mut services = wire::game_service(game_service, &path, times)
            .and_then(|service| {
                let board = wire::scoreboard_service(board, &look.scenario, wire::PVP_BOARD)?;
                Ok(vec![service, board])
            })
            .map_err(|error| WorldError::InvalidContent(error.to_string()))?;
        if self.service_holding(wire::TEAMS_COMPONENT).is_none() {
            let held = wire::teams_service(self.registry.next_entity_id().0, &teams);
            services.extend(held.inspect_err(|e| error!(%e, "no teams for a PvP match")));
        }
        info!(world = %id, mode = setup.mode, map = setup.map, spawns = spawns.len(), barred, "a PvP match's world is made");
        let entry = GameMap {
            path,
            pvp: Some([look.scenario.clone(), look.name.clone()]),
            respawn_s: data.respawn_s,
            teams: teams.clone(),
        };
        let made = Match {
            barred,
            flags,
            powerups,
            left: BTreeMap::new(),
            game_service,
            board,
            ..Match::lobby(setup, look, teams, spawns, sides)
        };
        self.matches.insert(id, made);
        Ok(HostedWorld {
            services,
            map: Some(entry),
            ..hosted
        })
    }

    /// A seat in the match of `world` for `account`'s player on its way in through the hub's
    /// portal, held for `hold`, while its lobby has one; whether it was given.
    pub(crate) fn pvp_seat(
        &mut self,
        world: WorldId,
        account: AccountId,
        mates: Vec<AccountId>,
        hold: Duration,
    ) -> bool {
        let Some(game) = self.matches.get_mut(&world) else {
            return false;
        };
        let now = Instant::now();
        (game.promised).retain(|holder, (due, _)| *holder != account && *due > now);
        let open = game.open();
        if open {
            game.promised.insert(account, (now + hold, mates));
        }
        open
    }

    /// `session`'s player is in a match's world (its client loaded it, or a puppet joined). It
    /// gets its team and row, the PvP stat ranges, the death effects off and the rides the map
    /// bars. It stands at a lobby spawn with the lobby's line. When the match has begun, it
    /// stands at its side's spawn with its team. The first arrival starts the lobby. A full
    /// lobby ends now.
    pub(super) fn pvp_joined(&mut self, session: SessionId) {
        let world = self.registry.world_of(session);
        let Some(world) = world.filter(|world| self.matches.contains_key(world)) else {
            return;
        };
        let Some(data) = self.pvp_data() else {
            return;
        };
        let now = Instant::now();
        let clock = self.clock_at(world, now);
        let Some(member) = self.members.get(&session) else {
            return;
        };
        let (account, inbox) = (member.account, member.inbox.clone());
        let Some((entity, name)) = self.shown_owner(account) else {
            return;
        };
        let Some(game) = self.matches.get_mut(&world) else {
            return;
        };
        if game.players.contains_key(&session) {
            return;
        }
        // The players before it, whose rows its scoreboard lacks (its entry held none).
        let others: Vec<Fighter> = game.players.values().cloned().collect();
        let mates = (game.promised.remove(&account)).map_or_else(Vec::new, |(_, mates)| mates);
        let team = game.team_for_next(&mates);
        let starts = *game
            .starts
            .get_or_insert(now + Duration::from_secs_f64(data.lobby_s));
        game.next_waiting
            .get_or_insert(now + Duration::from_secs_f64(data.waiting_every_s));
        let fighter = Fighter {
            entity,
            account,
            team,
            kills: 0,
            deaths: 0,
            score: 0,
            captures: 0,
            returns: 0,
            last: None,
            fought: false,
            back: None,
            hand: powerups::Hand::default(),
            since: now,
        };
        game.players.insert(session, fighter);
        game.arrivals += 1;
        if game.state == State::Lobby && game.players.len() >= game.look.capacity {
            game.starts = Some(now.min(starts));
        }
        let began = !matches!(
            game.state,
            State::Lobby | State::Closed | State::Prepare | State::Ready
        );
        let side = game.side(team);
        let spawn = if began {
            side.spawns[game.arrivals % side.spawns.len()]
        } else {
            game.spawns[game.arrivals % game.spawns.len()]
        };
        let (board, barred, state) = (game.board, game.barred, game.state);
        let flag_scores = game.look.flags;
        let short = game.look.capacity.saturating_sub(game.players.len());
        let starts_clock = clock
            + game
                .starts
                .map_or(0.0, |at| (at - now.min(at)).as_secs_f64());
        let key = wire::row_key(account.0);
        let row = Row::joined(entity, key, &name, clock)
            .with(1, Val::I64(team))
            .with(KILLS_FIELD, Val::Int(0))
            .with(DEATHS_FIELD, Val::Int(0))
            .with(SCORE_FIELD, Val::Int(0));
        let mut all = vec![wire::dying_vfx(entity, began)];
        match Board::default().insert(key, row).update(board) {
            Ok(update) => all.extend(update),
            Err(error) => error!(%error, "a PvP match's row could not be built"),
        }
        let mut own = vec![
            wire::show_flag_scores(board, flag_scores),
            wire::stat_ranges(entity, wire::PVP_RANGES),
            wire::death_ui(entity, began),
            protocol::no_ride_update(entity, barred),
            protocol::teleport_to(entity, spawn),
        ];
        own.extend(self.stat_rule(session, wire::PVP_RANGES));
        own.extend(wire::in_match(entity, true).ok());
        if state == State::Lobby {
            own.push(wire::waiting(entity, short, starts_clock));
        }
        if began {
            all.extend(wire::team_change(entity, team).ok());
            if !others.iter().any(|other| other.team == team) {
                all.extend(Board::default().team(team).update(board).ok().flatten());
            }
            if let Err(error) = self.registry.set_side(session, Some(side)) {
                debug!(session = %session, %error, "no side for a late player");
            }
        }
        own.extend(self.rows_for_newcomer(&others, began, board));
        if state == State::Playing {
            own.extend(self.flags_for_newcomer(world));
        }
        own.extend(self.powerups_for_newcomer(world));
        inbox.bar_rides(barred);
        self.deliver_frame(session, own, Delivery::Reliable);
        self.registry.set_stat_rescaler(session, wire::PVP_RANGES);
        self.send_burst(session, spawn);
        self.tell_match(world, &all);
        debug!(session = %session, world = %world, team, "a player is in a PvP match");
    }

    /// The scoreboard as it stands of the players `others`, for a newcomer's: their rows with
    /// their kills and deaths and, once the match `began`, their teams with their scores.
    fn rows_for_newcomer(&self, others: &[Fighter], began: bool, board: u64) -> Option<RawMessage> {
        let mut caught_up = Board::default();
        let mut teams: BTreeMap<i64, i64> = BTreeMap::new();
        for other in others {
            let Some((_, name)) = self.shown_owner(other.account) else {
                continue;
            };
            let row = Row::joined(other.entity, other.key(), &name, 0.0)
                .with(1, Val::I64(other.team))
                .with(KILLS_FIELD, Val::Int(other.kills.into()))
                .with(DEATHS_FIELD, Val::Int(other.deaths.into()))
                .with(SCORE_FIELD, Val::Int(other.score.into()));
            caught_up = caught_up.insert(other.key(), row);
            *teams.entry(other.team).or_default() += i64::from(other.score);
        }
        if began {
            for (team, score) in teams {
                caught_up = caught_up.team(team).team_score(team, score);
            }
        }
        caught_up.update(board).ok().flatten()
    }

    /// `session`'s player leaves its match: its row stays, out of the game (f3 false), and a
    /// match left with fewer than `min_players` ends.
    pub(super) fn pvp_left(&mut self, session: SessionId) {
        let Some(world) = self.registry.world_of(session) else {
            return;
        };
        let Some(min_players) = self.pvp_data().map(|data| data.min_players) else {
            return;
        };
        self.drop_flag(world, session, Instant::now());
        let Some(game) = self.matches.get_mut(&world) else {
            return;
        };
        let Some(fighter) = game.players.remove(&session) else {
            return;
        };
        *game.left.entry(fighter.team).or_default() += fighter.score;
        let (board, playing) = (game.board, game.state == State::Playing);
        let short = game.players.len() < min_players;
        let _ = self.registry.set_side(session, None);
        let row = Row::default().with(3, Val::Bool(false));
        match Board::default().patch(fighter.key(), row).update(board) {
            Ok(Some(update)) => self.tell_match(world, &[update]),
            Ok(None) => {}
            Err(error) => error!(%error, "a PvP match's leaver could not be shown"),
        }
        if playing && short {
            info!(world = %world, "a PvP match ends: too few players are left");
            self.end_match(world, Instant::now());
        }
    }

    /// The player of `session` died, `killer` dealing the hit. In a match that plays, its death
    /// and its killer's kill are counted and the scoreboard told. The match ends once the
    /// killer (each for itself) or its team reaches the points that win.
    pub(super) fn pvp_died(&mut self, session: SessionId, killer: EntityId) {
        let Some(world) = self.registry.world_of(session) else {
            return;
        };
        if !self.matches.contains_key(&world) {
            return;
        }
        let Some(respawn) = self.pvp_data().map(|data| data.respawn_s) else {
            return;
        };
        let respawn = Duration::from_secs_f64(respawn);
        let hitter = self.registry.hitter_of(world, killer).0;
        let Some(game) = self.matches.get_mut(&world) else {
            return;
        };
        if game.state != State::Playing {
            return;
        }
        let kind = Some(game.kind());
        let Some(victim) = game.players.get_mut(&session) else {
            return;
        };
        victim.deaths += 1;
        victim.back = Some(Instant::now() + respawn);
        let (dead, deaths, victim_key) = (victim.entity, victim.deaths, victim.key());
        let mut died = Row::default().with(DEATHS_FIELD, Val::Int(deaths.into()));
        let mut board = Board::default();
        // A fall's, a mob's or its own hit counts no kill.
        let scorer =
            (game.players.iter_mut()).find(|(_, f)| f.entity == hitter && f.entity != dead);
        let mut won = false;
        let mut killer_session = None;
        if let Some((&scorer_session, scorer)) = scorer {
            killer_session = Some(scorer_session);
            game.first_kill.get_or_insert(scorer_session);
            scorer.kills += 1;
            scorer.fought = true;
            let (entity, key, team, kills) =
                (scorer.entity, scorer.key(), scorer.team, scorer.kills);
            let mut row = Row::default().with(KILLS_FIELD, Val::Int(kills.into()));
            if !game.look.flags {
                scorer.score += 1;
                let score = scorer.score;
                row = row.with(SCORE_FIELD, Val::Int(score.into()));
                let team_score = game.team_score(team);
                board = board.team_score(team, team_score.into());
                let reached = if game.look.teams == 0 {
                    score
                } else {
                    team_score
                };
                won = game.wins(reached);
            }
            board = board.patch(key, row);
            debug!(world = %world, killer = entity, dead, kills, "a PvP kill");
        } else if kind == Some(PvpKind::Deathmatch)
            && let Some(victim) = game.players.get_mut(&session)
        {
            // Recorded: a death no player dealt costs a lone player a point, below 0 too.
            victim.score -= 1;
            died = died.with(SCORE_FIELD, Val::Int(victim.score.into()));
            let team = victim.team;
            board = board.team_score(team, game.team_score(team).into());
        }
        board = board.patch(victim_key, died);
        let by = killer_session.map_or(0, |_| hitter);
        let mut told = vec![wire::death_message(game.board, dead, by)];
        match board.update(game.board) {
            Ok(update) => told.extend(update),
            Err(error) => error!(%error, "a PvP match's kill could not be shown"),
        }
        self.tell_match(world, &told);
        self.drop_flag(world, session, Instant::now());
        self.count_pvp(session, PvpCount::Death, 1, kind);
        if let Some(killer) = killer_session {
            self.count_pvp(killer, PvpCount::Kill, 1, kind);
        }
        if won {
            info!(world = %world, "a PvP match is won on its kills");
            self.end_match(world, Instant::now());
        }
    }

    /// `session`'s player saw `victim` take `amount` from `attacker`: when that hit was its own on
    /// another player of its match while it plays, it counts as its PvP damage.
    pub(super) fn pvp_hurt(
        &mut self,
        session: SessionId,
        (victim, attacker): (EntityId, EntityId),
        amount: f64,
    ) {
        let Some(world) = self.registry.world_of(session) else {
            return;
        };
        let hitter = self.registry.hitter_of(world, attacker).0;
        let Some(game) = self.matches.get_mut(&world) else {
            return;
        };
        let own = game.players.get(&session).map(|f| f.entity);
        let hurt = (game.players.values()).any(|f| f.entity == victim.0 && Some(f.entity) != own);
        if game.state == State::Playing && own == Some(hitter) && hurt {
            if let Some(fighter) = game.players.get_mut(&session) {
                fighter.fought = true;
            }
            let kind = Some(game.kind());
            let amount = amount.round() as i64;
            self.count_pvp(session, PvpCount::Damage, amount, kind);
        }
    }

    /// Whether `session`'s dead player must still wait in its match at `now`; a little early is on
    /// time, as its client counts by itself.
    pub(super) fn pvp_must_wait(&self, session: SessionId, now: Instant) -> bool {
        let game = (self.registry.world_of(session)).and_then(|world| self.matches.get(&world));
        let fighter = game
            .filter(|game| game.state == State::Playing)
            .and_then(|game| game.players.get(&session));
        let back = fighter.and_then(|fighter| fighter.back);
        back.is_some_and(|back| back > now + Duration::from_secs(1))
    }

    /// `session`'s player moved to `at`: in a match that plays it takes the flags and the powerups it
    /// touches.
    pub(super) fn match_moved(&mut self, session: SessionId, at: [f32; 3]) {
        if self.matches.is_empty() {
            return;
        }
        let Some(world) = self.registry.world_of(session) else {
            return;
        };
        let now = Instant::now();
        let Some(game) = self.matches.get_mut(&world) else {
            return;
        };
        let (flags, powerups) = (game.flags.is_some(), game.powerups.is_some());
        let Some(fighter) = game.players.get_mut(&session) else {
            return;
        };
        let from = fighter.last.replace(at).unwrap_or(at);
        let dead = fighter.back.is_some_and(|back| back > now);
        if game.state != State::Playing || dead {
            return;
        }
        let long = (0..3).any(|axis| (at[axis] - from[axis]).abs() > LONGEST_SWEEP);
        let from = if long { at } else { from };
        if flags {
            self.touch_flags(world, session, (from, at), now);
        }
        if powerups {
            self.take_powerups(world, session, (from, at), now);
        }
    }

    /// The first slot free at `now` of the bar of `session`'s player in the match of `world`, where
    /// the original put a flag or a powerup.
    fn free_slot(&self, world: WorldId, session: SessionId, now: Instant) -> Option<usize> {
        let mut taken = self.taken_slots(session)?;
        let game = self.matches.get(&world)?;
        taken.extend(game.players.get(&session)?.hand.slots(now));
        taken.extend(game.flags.as_ref().and_then(|flags| flags.slot_of(session)));
        (0..BAR_SLOTS).find(|slot| !taken.contains(slot))
    }

    /// Queues `frame` for every player of the match of `world`.
    fn tell_match(&mut self, world: WorldId, frame: &[RawMessage]) {
        if frame.is_empty() {
            return;
        }
        let Some(game) = self.matches.get(&world) else {
            return;
        };
        let sessions: Vec<SessionId> = game.players.keys().copied().collect();
        for session in sessions {
            self.deliver_frame(session, frame.to_vec(), Delivery::Reliable);
        }
    }

    /// The conveyance kinds the match or coin game of `world` bars, a bit each, or its delve's
    /// (`delves::rules`); none elsewhere.
    pub(super) fn barred_rides(&self, world: WorldId) -> u8 {
        let game = self.games.get(&world).map(|game| game.barred);
        game.or_else(|| self.matches.get(&world).map(|game| game.barred))
            .unwrap_or_else(|| self.delve_barred_rides(world))
    }

    /// Whether a match here has started its lobby's clock and has beats left.
    pub(super) fn matches_running(&self) -> bool {
        (self.matches.values()).any(|game| game.starts.is_some() && game.next != Beat::Done)
    }

    /// The hub's portal and each match here, at `now`; the players of a match that
    /// ended paid.
    pub(super) fn follow_matches(&mut self, store: &mut Store, now: Instant) {
        self.follow_pvp_portal(store);
        let worlds: Vec<WorldId> = self.matches.keys().copied().collect();
        for world in worlds {
            self.follow_match(world, now);
            let placings =
                (self.matches.get_mut(&world)).map(|game| std::mem::take(&mut game.placings));
            for placing in placings.unwrap_or_default() {
                self.pay_placing(store, &placing, now);
            }
        }
    }

    /// Each hub here stands the portal of the match whose lobby takes players, and only that.
    fn follow_pvp_portal(&mut self, store: &mut Store) {
        let Some(minigames) = self.minigames.clone() else {
            return;
        };
        let hubs = self.hubs();
        self.pvp_portals.retain(|hub, _| hubs.contains(hub));
        let wanted = self.open_match().map(|open| open.portal);
        let data = &minigames.data.pvp;
        let is_portal =
            |path: &str| (data.modes.values()).any(|mode| mode.portal.eq_ignore_ascii_case(path));
        for hub in hubs {
            if self.pvp_portals.get(&hub) == Some(&wanted) {
                continue;
            }
            let mut events = self.registry.take_objects(store, hub, is_portal);
            if let Some(portal) = &wanted {
                let apart = [minigames.data.portal_at];
                if let Some(cell) = self.portal_cell(hub, data.portal_at, &apart) {
                    let spec = ObjectSpec {
                        path: portal.clone(),
                        cell,
                        rotation: 0,
                        tilt: 0,
                    };
                    events.extend(self.registry.stand_object(store, hub, &spec));
                    info!(world = %hub, portal, ?cell, "the hub stands a PvP match's portal");
                } else {
                    warn!(world = %hub, portal, "no room in the hub for a PvP match's portal");
                }
            }
            self.route(events, None);
            self.pvp_portals.insert(hub, wanted.clone());
        }
    }

    /// The match the placed object shown as `subject` in `session`'s player's hub leads to, the
    /// open match's portal, and the TRV mastery it asks (`MetaLevel` 10 in the portals' 0x1DE).
    pub(super) fn pvp_portal_use(
        &self,
        session: SessionId,
        subject: i64,
    ) -> Option<(WorldId, u32)> {
        let data = self.pvp_data()?;
        let subject = u64::try_from(subject).ok()?;
        let world = self.registry.world_of(session)?;
        let instance = (self.registry.instance(world)).filter(|at| at.kind() == WorldKind::Hub)?;
        let open = self.open_match()?;
        let portal = (instance.objects()).any(|object| {
            object.entity.map(|entity| entity.0) == Some(subject)
                && object.path.eq_ignore_ascii_case(&open.portal)
        });
        portal.then_some((open.world, data.mastery))
    }

    /// The match of `world` at `now`: the lobby's wait, its line and the timer's sync, then each
    /// beat due.
    fn follow_match(&mut self, world: WorldId, now: Instant) {
        let Some(data) = self.pvp_data() else {
            return;
        };
        let clock = self.clock_at(world, now);
        let sync_every = self.sync_every();
        let Some(game) = self.matches.get_mut(&world) else {
            return;
        };
        let Some(mut starts) = game.starts else {
            return;
        };
        // The lobby waits on for its players.
        if game.state == State::Lobby && now >= starts && game.players.len() < data.min_players {
            starts = now + Duration::from_secs_f64(data.waiting_every_s);
            game.starts = Some(starts);
        }
        let mut lines: Vec<(SessionId, RawMessage)> = Vec::new();
        if game.state == State::Lobby && game.next_waiting.is_some_and(|at| at <= now) {
            game.next_waiting = Some(now + Duration::from_secs_f64(data.waiting_every_s));
            let short = game.look.capacity.saturating_sub(game.players.len());
            let starts_clock = clock + starts.saturating_duration_since(now).as_secs_f64();
            lines.extend(
                (game.players.iter())
                    .map(|(&s, fighter)| (s, wire::waiting(fighter.entity, short, starts_clock))),
            );
        }
        if game.state == State::Playing && game.next_sync.is_some_and(|at| at <= now) {
            game.next_sync = Some(now + sync_every);
            let sync = wire::sync_timer(game.board, clock);
            lines.extend(game.players.keys().map(|&s| (s, sync.clone())));
        }
        for (session, line) in lines {
            self.deliver_frame(session, vec![line], Delivery::Reliable);
        }
        self.follow_flags(world, now);
        self.follow_powerups(world, now);
        loop {
            let Some(game) = self.matches.get_mut(&world) else {
                return;
            };
            let beat = game.next;
            let due = match beat.after(&data, game.setup.play_s) {
                Some(after) => Some(starts + Duration::from_secs_f64(after)),
                None if beat == Beat::Home => game.home,
                None => None,
            };
            let Some(due) = due.filter(|&due| now >= due) else {
                return;
            };
            game.next = beat.next(&data);
            self.match_beat(world, beat, &data, now, due);
            if beat == Beat::Begin {
                self.follow_flags(world, now);
            }
        }
    }

    /// The beat `beat` of the match of `world`, due at `due`.
    fn match_beat(
        &mut self,
        world: WorldId,
        beat: Beat,
        data: &PvpData,
        now: Instant,
        due: Instant,
    ) {
        let clock = self.clock_at(world, now);
        let sync_every = self.sync_every();
        let Some(game) = self.matches.get_mut(&world) else {
            return;
        };
        let fighters: Vec<(SessionId, Fighter)> = (game.players.iter())
            .map(|(&session, fighter)| (session, fighter.clone()))
            .collect();
        let (service, board) = (game.game_service, game.board);
        let state = |state: State| wire::game_state(service, state).ok();
        let mut all = Vec::new();
        let mut own: Vec<(SessionId, RawMessage)> = Vec::new();
        let mut sent: Vec<(SessionId, [f32; 3])> = Vec::new();
        let mut sides: Vec<(SessionId, Side)> = Vec::new();
        match beat {
            Beat::Close => {
                game.state = State::Closed;
                all.extend(state(State::Closed));
                for (session, f) in &fighters {
                    all.push(wire::dying_vfx(f.entity, false));
                    own.push((*session, wire::death_ui(f.entity, false)));
                }
                self.close_portal_of(world);
            }
            Beat::Prepare => {
                game.state = State::Prepare;
                all.extend(state(State::Prepare));
                for (session, f) in &fighters {
                    own.push((*session, wire::reset_particles(f.entity)));
                    own.push((*session, wire::announce_prepare(f.entity)));
                    own.push((*session, wire::send_info(f.entity, &game.look.info)));
                }
            }
            Beat::Spawn => {
                game.state = State::Spawned;
                game.spawned = Some(now);
                all.extend(state(State::Ready));
                all.extend(state(State::Spawned));
                let mut teamed = Board::default();
                let mut placed: BTreeMap<i64, usize> = BTreeMap::new();
                let entities: Vec<_> = (fighters.iter()).map(|(s, f)| (*s, f.entity)).collect();
                own.extend(protocol::stand_up(&entities));
                for (session, f) in &fighters {
                    if !placed.contains_key(&f.team) {
                        teamed = teamed.team(f.team);
                    }
                    let nth = placed.entry(f.team).or_default();
                    let side = game.side(f.team);
                    let spawn = side.spawns[*nth % side.spawns.len()];
                    *nth += 1;
                    teamed = teamed.patch(f.key(), Row::default().with(1, Val::I64(f.team)));
                    all.extend(wire::team_change(f.entity, f.team).ok());
                    all.push(wire::player_spawned(f.entity));
                    all.push(wire::dying_vfx(f.entity, true));
                    own.push((*session, wire::death_ui(f.entity, true)));
                    own.push((*session, protocol::teleport_to(f.entity, spawn)));
                    own.push((*session, wire::update_countdown(f.entity, data.countdown_s)));
                    sent.push((*session, spawn));
                    sides.push((*session, side));
                }
                all.extend(teamed.update(board).ok().flatten());
            }
            Beat::Count(n) => {
                own.extend(
                    (fighters.iter()).map(|(s, f)| (*s, wire::update_countdown(f.entity, n))),
                );
            }
            Beat::Begin => {
                game.state = State::Playing;
                game.next_sync = Some(now + sync_every);
                all.extend(state(State::Playing));
                all.extend(fighters.iter().map(|(_, f)| wire::begin_game(f.entity)));
                let begun = (fighters.iter()).fold(Board::default(), |board, (_, f)| {
                    board.patch(f.key(), Row::default().with(13, Val::F64(clock)))
                });
                let ends = clock + game.setup.play_s;
                all.extend(begun.timer(Some(ends)).update(board).ok().flatten());
                all.push(wire::sync_timer(board, clock));
                self.registry.hold_pvp(world, true);
                info!(world = %world, players = fighters.len(), "a PvP match begins");
            }
            Beat::Warn => {
                own.extend((fighters.iter()).map(|(s, f)| (*s, wire::time_warning(f.entity))));
            }
            Beat::End => return self.end_match(world, due),
            Beat::Home => {
                for (session, _) in &fighters {
                    self.take_trip(*session, crate::travel::Destination::Hub);
                }
                return;
            }
            Beat::Done => return,
        }
        for (session, side) in sides {
            if let Err(error) = self.registry.set_side(session, Some(side)) {
                debug!(session = %session, %error, "no side for a PvP player");
            }
        }
        self.tell_match(world, &all);
        for (session, message) in own {
            self.deliver_frame(session, vec![message], Delivery::Reliable);
        }
        for (session, spawn) in sent {
            self.send_burst(session, spawn);
        }
    }

    /// The end of the match of `world` at `now`: PvP off, [7], the victory, the death effects off
    /// and the scoreboard's end; the way home `exit_s` later.
    fn end_match(&mut self, world: WorldId, now: Instant) {
        let Some(exit_s) = self.pvp_data().map(|data| data.exit_s) else {
            return;
        };
        let clock = self.clock_at(world, now);
        let Some(game) = self.matches.get_mut(&world) else {
            return;
        };
        if game.state == State::Over {
            return;
        }
        let played = game.state == State::Playing;
        game.state = State::Over;
        game.next = Beat::Home;
        game.home = Some(now + Duration::from_secs_f64(exit_s));
        let placings = game.placings(now);
        let (team, _) = game.winner();
        let mut frame: Vec<RawMessage> = wire::game_state(game.game_service, State::Over)
            .ok()
            .into_iter()
            .collect();
        frame.extend(game.flags_down());
        let mut ended = Board::default().timer(None).over(team);
        for fighter in game.players.values() {
            frame.push(wire::team_victory(fighter.entity, team));
            frame.push(wire::dying_vfx(fighter.entity, false));
            let mut row = Row::default()
                .with(14, Val::F64(clock))
                .with(21, Val::Bool(true));
            // The card marks a free-for-all's reward by the row's place, 1 the winner's
            // (103-475 `0x140762900`).
            let placing = placings.iter().find(|p| p.account == fighter.account);
            if let Some(placing) = placing.filter(|placing| !placing.team) {
                row = row.with(PLACE_FIELD, Val::Int(i64::from(placing.place) + 1));
            }
            ended = ended.patch(fighter.key(), row);
        }
        // Only a match that played pays (a lobby or countdown left is no match).
        if played {
            game.placings = placings;
        }
        match ended.update(game.board) {
            Ok(update) => frame.extend(update),
            Err(error) => error!(%error, "a PvP match's end could not be built"),
        }
        self.registry.hold_pvp(world, false);
        self.close_portal_of(world);
        info!(world = %world, team, "a PvP match ends");
        self.tell_match(world, &frame);
    }

    /// The opened matches' worlds whose lobby has had no player yet and is younger than the
    /// data's `open_s` at `now`: kept from their idle end.
    pub(super) fn keep_open_lobbies(&mut self, now: Instant) {
        let Some(open_s) = self.pvp_data().map(|data| data.open_s) else {
            return;
        };
        let open = Duration::from_secs_f64(open_s);
        let waiting: Vec<WorldId> = (self.matches.iter())
            .filter(|(_, game)| game.state == State::Lobby && game.players.is_empty())
            .filter(|(_, game)| now.saturating_duration_since(game.opened) < open)
            .map(|(&world, _)| world)
            .collect();
        for world in waiting {
            self.registry.keep_run(world);
        }
    }

    /// The match of `world`, ended with its world, is gone.
    pub(super) fn forget_match(&mut self, world: WorldId) {
        if self.matches.remove(&world).is_some() {
            self.close_portal_of(world);
        }
    }

    /// The match of `world` as `pvp.show` reports it; `None` for another world.
    pub(crate) fn pvp_report(&self, world: WorldId) -> Option<PvpReport> {
        let game = self.matches.get(&world)?;
        let players = (game.players.values())
            .map(|fighter| PvpPlayer {
                account: crate::admin::admin_account(fighter.account),
                team: fighter.team,
                kills: fighter.kills,
                deaths: fighter.deaths,
            })
            .collect();
        Some(PvpReport {
            world: crate::admin::admin_world(world),
            mode: game.setup.mode.clone(),
            map: game.setup.map.clone(),
            phase: game.phase().to_owned(),
            kills: game.setup.kills,
            seconds: game.setup.play_s as u32,
            players,
        })
    }

    /// Whether `world` holds a PvP match (a coin game's world is of the same kind).
    pub(crate) fn holds_match(&self, world: WorldId) -> bool {
        self.matches.contains_key(&world)
    }

    /// A match of the mode `mode` with room for `capacity` in `world`, its lobby waiting, every
    /// spawn at `at`: a test's, with no map read.
    #[cfg(test)]
    pub(crate) fn open_test_match(
        &mut self,
        world: WorldId,
        mode: &str,
        capacity: usize,
        at: [f32; 3],
    ) {
        let Some(data) = self.pvp_data() else {
            return;
        };
        let look = PvpMode {
            capacity,
            ..data.modes[mode].clone()
        };
        let setup = MatchSetup {
            mode: mode.to_owned(),
            map: data.map.clone(),
            kills: look.kills,
            play_s: data.play_s,
            queued: false,
        };
        let teams = teams_of(&look, &data);
        let sides = (teams.iter().take(look.teams))
            .map(|team| (team.id, vec![at]))
            .collect();
        let made = Match::lobby(setup, look, teams, vec![at], sides);
        self.matches.insert(world, made);
    }

    /// The match of `world` ended now, as its time running out ends it.
    #[cfg(test)]
    pub(crate) fn end_test_match(&mut self, world: WorldId) {
        self.end_match(world, Instant::now());
    }

    /// The match of `world` is won at `points`.
    #[cfg(test)]
    pub(crate) fn win_test_match_at(&mut self, world: WorldId, points: u32) {
        if let Some(game) = self.matches.get_mut(&world) {
            game.setup.kills = points;
        }
    }

    /// The match of `world` plays now, Capture the Flag with a flag at each of `stands` and a
    /// place to take flags to at each of `takes`, each a team's.
    #[cfg(test)]
    pub(crate) fn play_test_flags(
        &mut self,
        world: WorldId,
        stands: &[(i64, [i32; 3])],
        takes: &[(i64, [i32; 3])],
    ) {
        let Some(game) = self.matches.get_mut(&world) else {
            return;
        };
        game.state = State::Playing;
        game.flags = Some(flags::Flags::at(stands, takes));
        self.follow_flags(world, Instant::now());
    }

    /// The match of `world` plays now, with a powerup's box at each of `cells`.
    #[cfg(test)]
    pub(crate) fn play_test_powerups(&mut self, world: WorldId, cells: &[[i32; 3]]) {
        if let Some(game) = self.matches.get_mut(&world) {
            game.state = State::Playing;
            game.powerups = powerups::Powerups::at(cells);
        }
        self.follow_powerups(world, Instant::now());
    }

    /// The score of `session`'s player in the match of its world.
    #[cfg(test)]
    pub(crate) fn pvp_score(&self, session: SessionId) -> Option<i32> {
        let game = self.matches.get(&self.registry.world_of(session)?)?;
        game.players.get(&session).map(|fighter| fighter.score)
    }

    /// The team of `session`'s player in the match of its world.
    #[cfg(test)]
    pub(crate) fn pvp_team(&self, session: SessionId) -> Option<i64> {
        let game = self.matches.get(&self.registry.world_of(session)?)?;
        game.players.get(&session).map(|fighter| fighter.team)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::content::MinigamesData;

    /// A match's course from its lobby's end, by the built-in data: the countdown's numbers a
    /// second apart after the spawn, "BEGIN!" after the last, the warning before the end, and the
    /// way home after the end whenever it came.
    #[test]
    fn a_matchs_beats_follow_the_data() {
        let data = &MinigamesData::builtin().pvp;
        let mut beats = vec![Beat::Close];
        while *beats.last().unwrap() != Beat::Done {
            beats.push(beats.last().unwrap().next(data));
        }
        let want = [
            Beat::Close,
            Beat::Prepare,
            Beat::Spawn,
            Beat::Count(9),
            Beat::Count(8),
            Beat::Count(7),
            Beat::Count(6),
            Beat::Count(5),
            Beat::Count(4),
            Beat::Count(3),
            Beat::Count(2),
            Beat::Count(1),
            Beat::Begin,
            Beat::Warn,
            Beat::End,
            Beat::Home,
            Beat::Done,
        ];
        assert_eq!(beats, want);
        let at = |beat: Beat| beat.after(data, 120.0).unwrap();
        assert_eq!(at(Beat::Begin) - at(Beat::Count(1)), 1.0);
        assert_eq!(at(Beat::End) - at(Beat::Begin), 120.0);
        assert_eq!(at(Beat::End) - at(Beat::Warn), data.warning_s);
        assert_eq!(Beat::Home.after(data, 120.0), None);
    }
}
