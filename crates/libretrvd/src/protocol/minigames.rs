//! A coin game's and a PvP match's wire forms: its world's services, their updates and the
//! announcer's events. The services are the game (0x286), the scoreboard (0x29E), the teams
//! (0x2EE) and the respawn rule (0x28A). The forms follow the official FountainIsland game.
//! The fields come from the schema's classes, their meanings where that game shows them. A
//! match's use of them is trvd's own.

use std::borrow::Cow;

use libretrv_codec::RawMessage;
use libretrv_content::binfab::{self, Field, Object, Value};
use libretrv_entity::wires::{EQUIPMENT, RIGID_BODY, TRANSFORM};
use libretrv_entity::{Body, BuildError, Delta, Obj, UpdateBuilder, Val};

use super::claims::delta_update;
use super::entities::{CLASS_COMPONENT, entity_update, object_spawn};
use super::events::net_event_message;
use super::stats::STATS_WIRE;
use crate::world::content::{BAR_BASE, BAR_SLOTS, SLOT_TYPES, ServiceEntity};
use crate::world::net_event::{self, Param};

/// The game's service, `minigame_pickup` (index 323).
pub const GAME_COMPONENT: u64 = 0x286;
/// The scoreboard service (index 335).
pub const SCOREBOARD_COMPONENT: u64 = 0x29E;
/// The teams service, `pvpteams` (index 375).
pub const TEAMS_COMPONENT: u64 = 0x2EE;
/// The respawn rule of the game's `respawn_controller` (index 325).
pub const RESPAWN_COMPONENT: u64 = 0x28A;
/// A player's team (index 6, f1 the team).
const TEAM_COMPONENT: u64 = 0xC;
/// A player's PvP state (index 292).
const PVP_STATE_COMPONENT: u64 = 0x248;

/// The ability bar, in whose last slot a carried flag lies.
const BAR_COMPONENT: u64 = 0x194;
/// See [`BAR_COMPONENT`].
const FLAG_SLOT: u64 = BAR_SLOTS as u64 - 1;
/// The bar's slot of the power-up a player holds, before the flag's, and the slot type it is bound at.
const POWERUP_SLOT: u64 = FLAG_SLOT - 1;
const POWERUP_KEY: u64 = 32;
/// An effect an entity shows (f0 its key, f3 its offset).
const EFFECT_COMPONENT: u64 = 0x2C;

/// The entity kind byte of a world service.
const SERVICE_KIND: u8 = 0x36;

/// The folder of a scenario service's path, its 0x0 f0 (officially
/// `/kiwi/bin/server_data/scenario/services/minigame_pickup`).
const SERVICE_FOLDER: &str = "/kiwi/bin/server_data/scenario/services/";

/// The game's service names, as the scenario's f6 lists them and their paths end.
pub const GAME_SERVICE: &str = "minigame_pickup";
/// See [`GAME_SERVICE`].
pub const SCOREBOARD_SERVICE: &str = "scoreboard";
/// The respawn service's kind in a coin game.
pub const RESPAWN_KIND: &str = "respawn_minigame";

/// The team every player of a coin game plays on (`pvpteams`' one team, 11, set at the
/// spawn; the lobby's rows hold the default 10).
pub const GAME_TEAM: i64 = 11;

/// The team of nobody: a player's in the lobby, the neutral flag's.
pub const NO_TEAM: i64 = 10;

/// The first team id of a player on a team of its own (seen: 21 to 24 for four of them).
pub const LONE_TEAMS: i64 = 21;

/// The trail behind a player on a team of its own (seen).
pub const LONE_TRAIL: &str = "$VFX_PVP_TEAMTRAIL_TEAMNONE";

/// The team's colour, `0xRRGGBBAA` (grey).
pub const TEAM_COLOUR: u32 = 0x8080_80FF;

/// A team of a game's `pvpteams`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Team {
    /// Its id, the players' 0x0C f1 and the scoreboard's team key.
    pub id: i64,
    /// `0xRRGGBBAA`.
    pub colour: u32,
    /// Its name, a key, and the effect behind its players; empty for none (a coin game's three letters are
    /// not shown).
    pub name: Cow<'static, str>,
    /// See [`Team::name`].
    pub trail: Cow<'static, str>,
}

/// A coin game's teams: its one, [`GAME_TEAM`], grey.
pub const COIN_TEAMS: [Team; 1] = [Team {
    id: GAME_TEAM,
    colour: TEAM_COLOUR,
    name: Cow::Borrowed(""),
    trail: Cow::Borrowed(""),
}];

/// The scoreboard's type, f8, of a coin game (1); a PvP match keeps the default 0.
pub const COIN_BOARD: i64 = 1;
/// See [`COIN_BOARD`].
pub const PVP_BOARD: i64 = 0;

/// The scoreboard timer's label, probably the language's `$Minigame_Time`, "Time" (14
/// characters).
const TIMER_LABEL: &str = "$Minigame_Time";

/// The game's state, 0x286 f1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    /// Waiting for players.
    Lobby = 0,
    /// The lobby ended.
    Closed = 1,
    /// "GET READY".
    Prepare = 2,
    /// The coins counted.
    Ready = 3,
    /// The players at their spawns, the countdown on.
    Spawned = 4,
    /// "BEGIN!": coins count.
    Playing = 5,
    /// The game ended.
    Over = 7,
}

/// The teams service's name (its path empty).
const TEAMS_SERVICE: &str = "pvpteams";

/// The `[0x0, wire]` entity of a world service `id` whose path ends in `name`, its own
/// component `body`.
fn service(id: u64, name: &str, body: &Body) -> ServiceEntity {
    service_at(id, name, &format!("{SERVICE_FOLDER}{name}"), body)
}

/// [`service`] whose path is `path`.
fn service_at(id: u64, name: &str, path: &str, body: &Body) -> ServiceEntity {
    let own = Object {
        fields: vec![
            Field {
                number: 0,
                value: Value::Bytes(path.as_bytes()),
            },
            // Seen 2, as every service's.
            Field {
                number: 2,
                value: Value::Varint(4),
            },
        ],
    };
    let mut entity = libretrv_entity::EntityBuilder::new(SERVICE_KIND, id.cast_signed());
    entity.push_raw(0x0, binfab::encode_sections(&[own]));
    entity.push(body);
    ServiceEntity {
        id,
        name: Some(name.to_owned()),
        entity: entity.assemble().into(),
    }
}

/// The game's service `id` on the map `map` (the table's path) with its times, in the lobby:
/// f1 the state, f2 the countdown, f3 the game, f5 the map, f6 the lobby, f17 the after-game
/// time.
/// A match's names what it pays besides (`pays`): f11 the claims by place, f18 and f20 the day's
/// first completed and won, f19 and f21 their lines (seen, with f12 2 and f13 3 in every match).
pub fn game_service(
    id: u64,
    map: &str,
    [countdown, play, lobby, after]: [f32; 4],
    pays: Option<([&str; 4], [&str; 2])>,
) -> Result<ServiceEntity, BuildError> {
    let mut body = Body::new(GAME_COMPONENT)?;
    body.set(1, Val::Int(State::Lobby as i64))?
        .set(2, Val::F32(countdown))?
        .set(3, Val::F32(play))?
        .set(5, Val::Str(map.to_owned()))?
        .set(6, Val::F32(lobby))?
        .set(17, Val::F32(after))?;
    if let Some((places, [completed, won])) = pays {
        let text = |text: &str| Val::Str(text.to_owned());
        body.set(11, Val::List(places.map(text).to_vec()))?
            .set(12, Val::Int(2))?
            .set(13, Val::Int(3))?
            .set(18, text(completed))?
            .set(19, text("$PVP_FirstGameOfDay"))?
            .set(20, text(won))?
            .set(21, text("$PVP_FirstWinOfDay"))?;
    }
    Ok(service(id, GAME_SERVICE, &body))
}

/// A flag that stands or lies in the world, for the game service's f4.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StandingFlag {
    /// Its entity.
    pub entity: u64,
    pub cell: [i32; 3],
    /// Whether it lies where it was lost.
    pub loose: bool,
    /// The world's clock when it came there.
    pub since: f64,
    pub team: i64,
}

/// The game service `service`'s flags (f4, `CTFFlagManager`): the `carried`, each its carrier's entity and
/// its team, and the `standing`. A carried one's f1 is the bar's slot it lies in, as the equipment counts it.
pub fn flags_state(
    service: u64,
    carried: &[(u64, i64)],
    standing: &[StandingFlag],
) -> Result<RawMessage, BuildError> {
    let carried = carried.iter().map(|&(carrier, team)| {
        Val::Obj(
            Obj::new()
                .with(0, Val::I64(carrier.cast_signed()))
                .with(1, Val::Int(BAR_BASE + FLAG_SLOT as i64))
                .with(2, Val::I64(team)),
        )
    });
    let standing = standing.iter().map(|flag| {
        Val::Obj(
            Obj::new()
                .with(0, Val::I64(flag.entity.cast_signed()))
                .with(1, Val::Ints(flag.cell.map(i64::from).to_vec()))
                .with(2, Val::Bool(flag.loose))
                .with(3, Val::F64(flag.since))
                .with(4, Val::I64(flag.team)),
        )
    });
    let tracked = Obj::new()
        .with(0, Val::List(carried.collect()))
        .with(1, Val::List(standing.collect()));
    let mut delta = Delta::new(GAME_COMPONENT)?;
    delta.set(4, Val::Obj(Obj::new().with(0, Val::Obj(tracked))))?;
    Ok(delta_update(service, &delta))
}

/// A flag's prefab and, `loose` or at its place, its effect: team 0's from [`GAME_TEAM`] on, the neutral
/// one's for any lower team.
#[must_use]
pub fn flag_looks(team: i64, loose: bool) -> (String, String) {
    let own = team.checked_sub(GAME_TEAM).filter(|team| *team >= 0);
    let place = if loose { "LOOSE" } else { "ATHOME" };
    match own {
        Some(team) => (
            format!("pvp/ctf_flag_team{team}"),
            format!("$VFX_PVP_CTF_FLAG{place}_TEAM{team}"),
        ),
        None => (
            "pvp/ctf_flag_noteam".to_owned(),
            format!("$VFX_PVP_CTF_FLAG{place}_TEAMNONE"),
        ),
    }
}

/// A flag's birth in the middle of its cell, with its effect half a block down, its collision group and
/// mask, and no gravity (seen, every flag alike).
pub fn flag_spawn(flag: &StandingFlag) -> Result<[RawMessage; 2], BuildError> {
    let (prefab, effect) = flag_looks(flag.team, flag.loose);
    let at = flag.cell.map(|v| v as f32 + 0.5);
    let mut transform = Delta::new(TRANSFORM)?;
    transform.set(0, Val::Floats(at.to_vec()))?;
    let mut rigid = Delta::new(RIGID_BODY)?;
    rigid.set(11, Val::Int(1))?.set(12, Val::Int(1038))?;
    let mut shown = Delta::new(EFFECT_COMPONENT)?;
    shown
        .set(0, Val::Str(effect))?
        .set(3, Val::Floats(vec![0.0, -0.49, 0.0]))?;
    let mut over = UpdateBuilder::new();
    over.push_delta(&transform)
        .push_delta(&rigid)
        .push_delta(&shown);
    let mut still = Delta::new(TRANSFORM)?;
    still.set(5, Val::Bool(false))?;
    let mut run = UpdateBuilder::new();
    run.push_delta(&still);
    Ok([
        object_spawn(flag.entity, &prefab, over.bytes(), at),
        entity_update(flag.entity, &[run.bytes()]),
    ])
}

/// The flag of `team` whose entity was `flag` in the last slot of the bar of the player `carrier`, or that
/// slot empty again for `None` (seen: the first slot the class leaves free, the flag its item's prefab).
pub fn carries(carrier: u64, flag: Option<(u64, i64)>) -> Result<RawMessage, BuildError> {
    let looks = flag.map(|(flag, team)| (flag_looks(team, false).0, flag));
    let held = looks.as_ref().map(|(prefab, flag)| (&prefab[..], *flag));
    bar_slot(carrier, FLAG_SLOT, held)
}

/// The power-up `held`, its consumable's prefab and entity, in its slot of the bar of the player `holder`, or that
/// slot empty for `None`.
pub fn powerup(holder: u64, held: Option<(&str, u64)>) -> Result<RawMessage, BuildError> {
    bar_slot(holder, POWERUP_SLOT, held)
}

/// The slot `slot` of the bar of the player `holder` holds the item `held`, its prefab and entity, or nothing.
fn bar_slot(holder: u64, slot: u64, held: Option<(&str, u64)>) -> Result<RawMessage, BuildError> {
    let held = match held {
        Some((prefab, item)) => Obj::new()
            .with(0, Val::prefab_with(prefab, item.cast_signed(), Vec::new()))
            .with(1, Val::Int(1)),
        None => Obj::new().with(0, Val::Null).with(1, Val::Int(0)),
    };
    let mut bar = Delta::new(BAR_COMPONENT)?;
    bar.set_index(0, BAR_SLOTS as u64, slot, Val::Obj(held))?;
    let mut run = UpdateBuilder::new();
    run.push_delta(&bar);
    Ok(entity_update(holder, &[run.bytes()]))
}

/// The own player `own`'s power-up slot type bound to its power-up's slot of the bar, or to none (seen: 422 for the
/// bar's slot 22, -1 after its use).
pub fn powerup_key(own: u64, held: bool) -> Result<RawMessage, BuildError> {
    let slot = if held {
        BAR_BASE + POWERUP_SLOT as i64
    } else {
        -1
    };
    let mut worn = Delta::new(EQUIPMENT)?;
    worn.set_index(0, SLOT_TYPES as u64, POWERUP_KEY, Val::Int(slot))?;
    let mut run = UpdateBuilder::new();
    run.push_delta(&worn);
    Ok(entity_update(own, &[run.bytes()]))
}

/// `NotifyPowerupChange ("")` on the player's own entity `own`, when it took a power-up.
#[must_use]
pub fn powerup_changed(own: u64) -> RawMessage {
    let id = net_event::POWERUP_COMPONENT_ID;
    let none = [Param::Text(Vec::new().into())];
    net_event_message(own, net_event::NOTIFY_POWERUP_CHANGE, &none, id)
}

/// The event `name` ([`net_event::FLAG_SPAWNED`] and its like) of the flag entity `flag` on the player
/// `entity`.
#[must_use]
pub fn flag_event(entity: u64, name: &str, flag: u64) -> RawMessage {
    announced(entity, name, &[Param::Int64(flag.cast_signed())])
}

/// The line of the player `dead`'s death on the scoreboard `service` ([`net_event::ON_DEATH_MESSAGE`]):
/// `killer` dealt it, or nobody; `fell` when the void took it.
#[must_use]
pub fn death_message(service: u64, dead: u64, killer: Option<u64>, fell: bool) -> RawMessage {
    let how = match killer {
        Some(_) => 0,
        None if fell => 2,
        None => 1,
    };
    let params = [
        Param::Int64(dead.cast_signed()),
        Param::Int64(killer.unwrap_or(0).cast_signed()),
        Param::Int(how),
        Param::Int(1),
    ];
    let id = net_event::SCOREBOARD_COMPONENT_ID;
    net_event_message(service, net_event::ON_DEATH_MESSAGE, &params, id)
}

/// The game service `service`'s state now `state`.
pub fn game_state(service: u64, state: State) -> Result<RawMessage, BuildError> {
    let mut delta = Delta::new(GAME_COMPONENT)?;
    delta.set(1, Val::Int(state as i64))?;
    Ok(delta_update(service, &delta))
}

/// The scoreboard service `id` of the challenge `key`, of the type `kind` ([`COIN_BOARD`],
/// [`PVP_BOARD`]), no player in it yet (f8 the type, f10 the key; a coin game's f9 and f11 0; the
/// others at their defaults).
pub fn scoreboard_service(id: u64, key: &str, kind: i64) -> Result<ServiceEntity, BuildError> {
    let mut body = Body::new(SCOREBOARD_COMPONENT)?;
    body.set(8, Val::Int(kind))?
        .set(10, Val::Str(key.to_owned()))?;
    // f9 and f11 are the personal score's, which a match would show over its teams' scores: their
    // default, -1, shows none.
    if kind == COIN_BOARD {
        body.set(9, Val::Int(0))?.set(11, Val::Int(0))?;
    }
    Ok(service(id, SCOREBOARD_SERVICE, &body))
}

/// The `pvpteams` body of the teams `teams`, as a coin game's one, [`COIN_TEAMS`] (f1
/// 1, but 2 from [`LONE_TEAMS`] on, f3 the trail, f4 the name).
pub fn teams_body(teams: &[Team]) -> Result<Vec<u8>, BuildError> {
    Ok(teams_of(teams)?.encode())
}

fn teams_of(teams: &[Team]) -> Result<Body, BuildError> {
    let team = |team: &Team| {
        let named = [(3, &team.trail), (4, &team.name)];
        let named = named.into_iter().filter(|(_, text)| !text.is_empty());
        let shown = Obj::new()
            .with(0, Val::I64(team.id))
            // 2: each player for itself, of whose teams the client shows its own and the best
            // other (103-475 `0x14029e490`).
            .with(1, Val::Int(if team.id >= LONE_TEAMS { 2 } else { 1 }))
            .with(2, Val::Color(team.colour));
        Val::Obj(named.fold(shown, |shown, (num, text)| {
            shown.with(num, Val::Str(text.to_string()))
        }))
    };
    let mut body = Body::new(TEAMS_COMPONENT)?;
    body.set(0, Val::List(teams.iter().map(team).collect()))?;
    Ok(body)
}

/// The `pvpteams` service `id` of [`teams_body`], for an entry that holds none (its
/// path empty).
pub fn teams_service(id: u64, teams: &[Team]) -> Result<ServiceEntity, BuildError> {
    Ok(service_at(id, TEAMS_SERVICE, "", &teams_of(teams)?))
}

/// A coin game's respawn rule: f0 0 at the origin, a respawn `after_s` seconds after a death
/// (s1 f0 3.0, data/minigames.yaml's `respawn_s`).
pub fn respawn_body(after_s: f64) -> Result<Vec<u8>, BuildError> {
    let mut body = Body::new(RESPAWN_COMPONENT)?;
    body.set_in(0, 0, Val::Int(0))?
        .set(3, Val::Floats(vec![0.0; 3]))?
        .set_in(1, 0, Val::F64(after_s))?;
    Ok(body.encode())
}

/// The key of the scoreboard row of the player of `account` (f4's key, the row's f11). It is the
/// social id its entity carries (s1 f3, the local account id, at least 1). The client finds its
/// own row by its entity's social id (103-457 `FUN_140738f60`, `[entity+0x530]` as f4's key;
/// 103-475 `0x14076b530`). The personal score under the timer shows that row's f10 only (103-475
/// `0x1402a2490`). With any other key the counter stays hidden.
#[must_use]
pub fn row_key(account: i64) -> u64 {
    account.max(1).cast_unsigned()
}

/// A scoreboard row's change: the fields set, by number.
#[derive(Debug, Clone, Default)]
pub struct Row {
    fields: Obj,
}

impl Row {
    /// A new player's row (seen at a join: f0 its entity, f2, f27 and f28 its name, f8 the
    /// world's clock, f11 its key).
    #[must_use]
    pub fn joined(entity: u64, key: u64, name: &str, clock: f64) -> Self {
        let fields = Obj::new()
            .with(0, Val::I64(entity.cast_signed()))
            .with(2, Val::Str(name.to_owned()))
            .with(8, Val::F64(clock))
            .with(11, Val::I64(key.cast_signed()))
            .with(27, Val::Str(name.to_owned()))
            .with(28, Val::Str(name.to_owned()));
        Self { fields }
    }

    /// This row with field `num` set to `value`.
    #[must_use]
    pub fn with(self, num: u64, value: Val) -> Self {
        Self {
            fields: self.fields.with(num, value),
        }
    }

    /// This row with its score `score` and its pickups' counts `counts` by value (f10, f12).
    #[must_use]
    pub fn scored(self, score: i64, counts: &[(u32, i64)]) -> Self {
        let counts = counts
            .iter()
            .map(|&(value, count)| {
                (
                    u64::from(value),
                    Val::Obj(Obj::new().with(0, Val::Int(count))),
                )
            })
            .collect();
        self.with(10, Val::Int(score))
            .with(12, Val::Entries(counts))
    }
}

/// A change of the scoreboard: rows inserted or patched, the timer, the teams and their scores,
/// the end.
#[derive(Debug, Clone, Default)]
pub struct Board {
    inserted: Vec<(u64, Row)>,
    patched: Vec<(u64, Row)>,
    team_scores: Vec<(i64, i64)>,
    teams_added: Vec<i64>,
    timer: Option<Option<f64>>,
    winner: Option<i64>,
}

impl Board {
    /// The row of `key` inserted.
    #[must_use]
    pub fn insert(mut self, key: u64, row: Row) -> Self {
        self.inserted.push((key, row));
        self
    }

    /// The row of `key` patched.
    #[must_use]
    pub fn patch(mut self, key: u64, row: Row) -> Self {
        self.patched.push((key, row));
        self
    }

    /// The team `team` added to f0.
    #[must_use]
    pub fn team(mut self, team: i64) -> Self {
        self.teams_added.push(team);
        self
    }

    /// The team `team`'s score now `score` (f0's entry f1, at each pickup).
    #[must_use]
    pub fn team_score(mut self, team: i64, score: i64) -> Self {
        self.team_scores.push((team, score));
        self
    }

    /// The game's timer ending at `ends` on the world's clock, or taken away (set at
    /// "BEGIN!", removed at the end).
    #[must_use]
    pub fn timer(mut self, ends: Option<f64>) -> Self {
        self.timer = Some(ends);
        self
    }

    /// The game over and won by the team `winner` (f3, f6; seen [`GAME_TEAM`] in a coin
    /// game).
    #[must_use]
    pub fn over(mut self, winner: i64) -> Self {
        self.winner = Some(winner);
        self
    }

    /// The update of the scoreboard service `service`; `None` when it changes nothing.
    pub fn update(self, service: u64) -> Result<Option<RawMessage>, BuildError> {
        let mut delta = Delta::new(SCOREBOARD_COMPONENT)?;
        for id in self.teams_added {
            let team = Obj::new().with(0, Val::I64(id));
            delta.insert_entry(0, id.cast_unsigned(), Val::Obj(team))?;
        }
        for (id, score) in self.team_scores {
            // An int: the client skips a 64-bit number there (103-475 `0x140951fa0`).
            let team = Obj::new().with(1, Val::Int(score));
            delta.patch_entry(0, id.cast_unsigned(), Val::Obj(team))?;
        }
        match self.timer {
            Some(Some(ends)) => {
                let timer = Obj::new()
                    .with(1, Val::Str(TIMER_LABEL.to_owned()))
                    .with(2, Val::F64(ends));
                delta.insert_entry(1, 0, Val::Obj(timer))?;
            }
            Some(None) => {
                delta.remove_entry(1, 0)?;
            }
            None => {}
        }
        for (key, row) in self.inserted {
            delta.insert_entry(4, key, Val::Obj(row.fields))?;
        }
        for (key, row) in self.patched {
            delta.patch_entry(4, key, Val::Obj(row.fields))?;
        }
        if let Some(winner) = self.winner {
            delta.set(3, Val::Bool(true))?.set(6, Val::I64(winner))?;
        }
        Ok((!delta.is_empty()).then(|| delta_update(service, &delta)))
    }
}

/// The own entity `own`'s slot types `slots` locked (0x14 f7 `{slot: {0: 1}}`; seen at a coin
/// game's join, slots 1, 2 and 3). 103-457: the client disables the item its bar binds at a
/// locked slot type (`FUN_1406460a0` reads f7, `FUN_140647da0` applies it). It keeps it so until
/// the entry is gone. A new world's entity carries none.
pub fn slot_locks(own: u64, slots: &[u64]) -> Result<RawMessage, BuildError> {
    let mut delta = Delta::new(CLASS_COMPONENT)?;
    for &slot in slots {
        delta.insert_entry(7, slot, Val::Obj(Obj::new().with(0, Val::Int(1))))?;
    }
    let mut run = UpdateBuilder::new();
    run.push_delta(&delta);
    Ok(entity_update(own, &[run.bytes()]))
}

/// `entity`'s team now `team` (the player's own 0x0C f1 11 at a coin game's spawn).
pub fn team_change(entity: u64, team: i64) -> Result<RawMessage, BuildError> {
    let mut delta = Delta::new(TEAM_COMPONENT)?;
    delta.set(1, Val::I64(team))?;
    let mut run = UpdateBuilder::new();
    run.push_delta(&delta);
    Ok(entity_update(entity, &[run.bytes()]))
}

/// An announcer event `name` with `params` on the player `entity`.
fn announced(entity: u64, name: &str, params: &[Param]) -> RawMessage {
    net_event_message(entity, name, params, net_event::ANNOUNCER_COMPONENT_ID)
}

/// `Waiting (seats left, auto start, true)` on the player's own entity `own` ([`net_event::WAITING`]). The
/// start is -1 while the lobby waits for players (seen).
#[must_use]
pub fn waiting(own: u64, short: usize, starts: Option<f64>) -> RawMessage {
    let short = i64::try_from(short).unwrap_or(0);
    let starts = starts.unwrap_or(-1.0);
    // A true bool travels as 2 (`02 02`).
    let params = [Param::Int(short), Param::F64(starts), Param::Uint(2)];
    announced(own, net_event::WAITING, &params)
}

/// `AnnouncePrepare ()` on the player's own entity `own`.
#[must_use]
pub fn announce_prepare(own: u64) -> RawMessage {
    announced(own, net_event::ANNOUNCE_PREPARE, &[])
}

/// `UpdateCountdown (n)` on the player's own entity `own`.
#[must_use]
pub fn update_countdown(own: u64, n: u32) -> RawMessage {
    announced(
        own,
        net_event::UPDATE_COUNTDOWN,
        &[Param::Int(i64::from(n))],
    )
}

/// `PlayerSpawned ()` on the player `entity`.
#[must_use]
pub fn player_spawned(entity: u64) -> RawMessage {
    announced(entity, net_event::PLAYER_SPAWNED, &[])
}

/// `BeginGame ()` on the player `entity`.
#[must_use]
pub fn begin_game(entity: u64) -> RawMessage {
    announced(entity, net_event::BEGIN_GAME, &[])
}

/// `TimeWarning ()` on the player's own entity `own`.
#[must_use]
pub fn time_warning(own: u64) -> RawMessage {
    announced(own, net_event::TIME_WARNING, &[])
}

/// `TeamVictory (team)` on the player `entity` ([`GAME_TEAM`] in a coin game).
#[must_use]
pub fn team_victory(entity: u64, team: i64) -> RawMessage {
    announced(entity, net_event::TEAM_VICTORY, &[Param::Int64(team)])
}

/// `IndividualVictory (winner)` on the player `entity`: the free-for-all's winner, its entity.
#[must_use]
pub fn individual_victory(entity: u64, winner: u64) -> RawMessage {
    let winner = Param::Int64(winner.cast_signed());
    announced(entity, net_event::INDIVIDUAL_VICTORY, &[winner])
}

/// `SendInfo (text)` on the player's own entity `own`.
#[must_use]
pub fn send_info(own: u64, text: &str) -> RawMessage {
    let text = Param::Text(text.as_bytes().to_vec().into());
    announced(own, net_event::SEND_INFO, &[text])
}

/// `ResetParticles ()` on the player `entity`'s PvP state.
#[must_use]
pub fn reset_particles(entity: u64) -> RawMessage {
    let id = net_event::PVP_STATE_COMPONENT_ID;
    net_event_message(entity, net_event::RESET_PARTICLES, &[], id)
}

/// `SetDyingVFX (on)` on the player `entity` (a bool travels as 0 or 2, seen).
#[must_use]
pub fn dying_vfx(entity: u64, on: bool) -> RawMessage {
    let id = net_event::DYING_VFX_COMPONENT_ID;
    let on = Param::Uint(if on { 2 } else { 0 });
    net_event_message(entity, net_event::SET_DYING_VFX, &[on], id)
}

/// `ShowDeathUI (on)` on the player's own entity `own`.
#[must_use]
pub fn death_ui(own: u64, on: bool) -> RawMessage {
    let id = net_event::DEATH_UI_COMPONENT_ID;
    let on = Param::Uint(if on { 2 } else { 0 });
    net_event_message(own, net_event::SHOW_DEATH_UI, &[on], id)
}

/// The own player `own`'s PvP state 0x248 f1, "in a PvP match", now `on` (the death screen
/// and the leave prompt probably read it).
pub fn in_match(own: u64, on: bool) -> Result<RawMessage, BuildError> {
    let mut delta = Delta::new(PVP_STATE_COMPONENT)?;
    delta.set(1, Val::Bool(on))?;
    let mut run = UpdateBuilder::new();
    run.push_delta(&delta);
    Ok(entity_update(own, &[run.bytes()]))
}

/// `SyncTimer (0, clock)` on the scoreboard service `service`.
#[must_use]
pub fn sync_timer(service: u64, clock: f64) -> RawMessage {
    let params = [Param::Int(0), Param::F64(clock)];
    let id = net_event::SCOREBOARD_COMPONENT_ID;
    net_event_message(service, net_event::SYNC_TIMER, &params, id)
}

/// `SetShowFlagScores (on)` on the scoreboard service `service`: whether the card shows the flags returned.
#[must_use]
pub fn show_flag_scores(service: u64, on: bool) -> RawMessage {
    let id = net_event::SCOREBOARD_COMPONENT_ID;
    let on = Param::Uint(if on { 2 } else { 0 });
    net_event_message(service, net_event::SET_SHOW_FLAG_SCORES, &[on], id)
}

/// `SetStatRescaler (2)` on the player's own entity `own`: the minigame's stat ranges.
#[must_use]
pub fn minigame_stats(own: u64) -> RawMessage {
    stat_ranges(own, MINIGAME_RANGES)
}

/// `SetStatRescaler (ranges)` on the player's own entity `own`: [`MINIGAME_RANGES`] or
/// [`PVP_RANGES`]; the server rescales its own sheet alike (`Registry::set_stat_rescaler`).
#[must_use]
pub fn stat_ranges(own: u64, ranges: i64) -> RawMessage {
    let id = net_event::STAT_RESCALER_COMPONENT_ID;
    let ranges = [Param::Int(ranges)];
    net_event_message(own, net_event::SET_STAT_RESCALER, &ranges, id)
}

/// The own entity `own`'s stat rule of `ranges` for a player of the class number `class`: 0x0E f3
/// `{0: {0: "\"minigame\"", 1: {0: class}}}`, by which the client bends its own stats, the walking
/// speed among them (seen in coin games and PvP matches). A new world's entity carries none.
pub fn stat_rule(own: u64, ranges: i64, class: i64) -> Result<RawMessage, BuildError> {
    let rule = if ranges == PVP_RANGES {
        "\"pvp\""
    } else {
        "\"minigame\""
    };
    let of_class = match class {
        0 => Obj::new(),
        _ => Obj::new().with(0, Val::Int(class)),
    };
    let rule = Obj::new().with(0, Val::Str(rule.to_owned()));
    let mut delta = Delta::new(STATS_WIRE)?;
    delta.insert_entry(3, 0, Val::Obj(rule.with(1, Val::Obj(of_class))))?;
    let mut run = UpdateBuilder::new();
    run.push_delta(&delta);
    Ok(entity_update(own, &[run.bytes()]))
}

/// The minigame's stat ranges, `SetStatRescaler`'s 2 (a coin game;
/// `FUN_14072f450`: `minigame`).
pub const MINIGAME_RANGES: i64 = 2;
/// The PvP stat ranges, 1 (`FUN_14072f450`: `pvp`).
pub const PVP_RANGES: i64 = 1;

#[cfg(test)]
mod tests {
    use super::*;

    /// The rules captured in a coin game and in PvP matches.
    #[test]
    fn stat_rules_match_the_captures() {
        let hex = |ranges, class| {
            let update = stat_rule(70, ranges, class).unwrap();
            let run = update.field(1).and_then(|field| field.value.as_bytes());
            let run = run.unwrap().iter();
            run.map(|b| format!("{b:02x}")).collect::<String>()
        };
        let captured = "ce03ae0102080a226d696e6967616d6522ae01000c1e1e081e";
        assert!(hex(MINIGAME_RANGES, 6).ends_with(captured), "{}", hex(2, 6));
        let captured = "ce03ae010208052270767022ae0100221e1e081e";
        assert!(hex(PVP_RANGES, 17).ends_with(captured), "{}", hex(1, 17));
        let captured = "ce03ae010208052270767022ae011e1e081e";
        assert!(hex(PVP_RANGES, 0).ends_with(captured), "{}", hex(1, 0));
    }

    /// The services and changes build against the schema, and the lobby line's parameters are
    /// the captured form: `00 10` (8), `0c` and a double, `02 02` (true).
    #[test]
    fn a_coin_games_forms_build() {
        game_service(43, "poi/a_map", [3.0, 105.0, 20.0, 60.0], None).unwrap();
        scoreboard_service(46, "minigame_collect_a", COIN_BOARD).unwrap();
        teams_body(&COIN_TEAMS).unwrap();
        respawn_body(3.0).unwrap();
        game_state(43, State::Playing).unwrap();
        team_change(70, GAME_TEAM).unwrap();
        slot_locks(70, &[1, 2, 3]).unwrap();
        in_match(70, true).unwrap();
        let row = Row::joined(70, 70, "Tester", 7.5).scored(6, &[(2, 1), (3, 1)]);
        let board = Board::default()
            .insert(70, row)
            .team(GAME_TEAM)
            .team_score(GAME_TEAM, 6)
            .timer(Some(9.0));
        assert!(board.update(46).unwrap().is_some());
        let end = Board::default().timer(None).over(GAME_TEAM);
        assert!(end.update(46).unwrap().is_some());
        // The score as the schema has it.
        let scored = Board::default().team_score(GAME_TEAM, 6).update(46);
        let scored = scored.unwrap().unwrap();
        let run = scored.field(1).and_then(|field| field.value.as_bytes());
        let update = libretrv_entity::UpdateView::parse(run.unwrap()).unwrap();
        assert_eq!(update.component(SCOREBOARD_COMPONENT).unwrap().notes(), []);
        // SetDyingVFX's false and true as the official server writes them: `02
        // 00`, `02 02`.
        let vfx = |on| net_event::encode_params(&[Param::Uint(if on { 2 } else { 0 })]);
        assert_eq!(
            (vfx(false), vfx(true)),
            (vec![0x02, 0x00], vec![0x02, 0x02])
        );
        let params = net_event::encode_params(&[Param::Int(8), Param::F64(1.5), Param::Uint(2)]);
        assert_eq!(&params[..3], &[0x00, 0x10, 0x0c]);
        assert_eq!(&params[11..], &[0x02, 0x02]);
    }
}
