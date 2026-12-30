//! A match of Capture the Flag through the world host, on a clock of the test's own (`ctf`, `pvp`).

use libretrv_entity::{Change, UpdateView, Val};
use libretrv_world::abilities::AbilityInput;

use super::*;
use crate::protocol::minigames::{GAME_COMPONENT, SCOREBOARD_COMPONENT};
use crate::world::content::{Minigames, MinigamesData};

/// The flag tags' cells from the spawn's: the reds' (team 11) flag west, the blues' east, the neutral one
/// north; each team brings flags to its own side, south. A power-up stands in the south's middle.
const CELLS: [(u8, [i32; 3]); 6] = [
    (25, [0, 0, -8]),
    (21, [-8, 0, 0]),
    (22, [8, 0, 0]),
    (20, [0, 0, 8]),
    (12, [-8, 0, -8]),
    (13, [8, 0, -8]),
];

struct Played {
    f: Fixture,
    readers: Vec<OutboxReader>,
    now: Instant,
}

impl Played {
    /// The match's looks up to `after` seconds from here, ten a second; what the first player was told.
    fn pass(&mut self, after: f64) -> Vec<RawMessage> {
        let mut told = Vec::new();
        for _ in 0..(after * 10.0).round() as usize {
            self.now += Duration::from_millis(100);
            let Fixture { host, store, .. } = &mut self.f;
            host.follow_matches(store, self.now);
            let mut readers = self.readers.iter_mut().map(drain);
            told.extend(readers.next().unwrap_or_default());
            readers.for_each(drop);
        }
        told
    }

    /// `player` walks to the cell of `tag`; what the first player was told.
    fn walks(&mut self, player: u64, tag: u8) -> Vec<RawMessage> {
        let (_, cell) = CELLS.iter().find(|(of, _)| *of == tag).unwrap();
        self.f.step(player, cell.map(|v| v as f32));
        self.pass(0.1)
    }

    fn points(&self) -> Vec<i64> {
        let report = self.f.host.pvp_report(self.f.hub).unwrap();
        report.players.iter().map(|player| player.points).collect()
    }
}

/// The flag events among `messages`, each once: who they are on, but for the births everyone is told.
fn flagged(messages: &[RawMessage]) -> Vec<(String, u64)> {
    let events = messages
        .iter()
        .filter_map(|m| wire::WorldNetEvent::from_raw(m).ok());
    let events = events.filter(|event| event.event_name.starts_with("Flag"));
    let mut told: Vec<(String, u64)> = events
        .map(|event| match &*event.event_name {
            "FlagSpawned" => (event.event_name, 0),
            _ => (event.event_name, event.entity_id),
        })
        .collect();
    told.dedup();
    told
}

/// How many flags the last state of the game service among `messages` has carried and standing.
fn flags_told(messages: &[RawMessage]) -> Option<(usize, usize)> {
    let mut states = messages.iter().filter_map(|message| {
        let run = message.field(1)?.value.as_bytes()?;
        let update = UpdateView::parse(run).ok()?;
        let Val::Obj(manager) = update.component(GAME_COMPONENT)?.field(4)?.clone() else {
            return None;
        };
        let Some(Val::Obj(tracked)) = manager.get(0, 0) else {
            return None;
        };
        let count = |num| match tracked.get(0, num) {
            Some(Val::List(flags)) => flags.len(),
            _ => 0,
        };
        Some((count(0), count(1)))
    });
    states.next_back()
}

/// The teams' points the scoreboard was told in `messages`.
fn team_points(messages: &[RawMessage]) -> Vec<(u64, i64)> {
    let mut points = Vec::new();
    for message in messages {
        let Some(run) = message.field(1).and_then(|field| field.value.as_bytes()) else {
            continue;
        };
        let Ok(update) = UpdateView::parse(run) else {
            continue;
        };
        let board = update.component(SCOREBOARD_COMPONENT);
        let teams = board.and_then(|board| board.patch(0, 0));
        for (team, change) in teams.into_iter().flat_map(|teams| teams.entries) {
            if let Change::Update(Val::Obj(team_)) = change
                && let Some(Val::Int(n)) = team_.get(0, 1)
            {
                points.push((team, *n));
            }
        }
    }
    points
}

/// Four players in the lobby of a match: Ann and Cid the reds, Bea and Dan the blues.
fn four() -> Played {
    let mut f = Fixture::start(None);
    let mut data = MinigamesData::builtin().clone();
    // A death is timed by the real clock: nobody's flag goes home by itself.
    data.pvp.flags.loose_s = 1e6;
    let none = std::path::Path::new("/nonexistent");
    let minigames = Minigames::new(&data, none, &Default::default(), &[]);
    f.host.set_minigames(Some(Arc::new(minigames)));
    let spawn = f.spawn;
    let cells = move |tag: u8| {
        let own = CELLS.iter().filter(move |(of, _)| *of == tag);
        let from = spawn.map(|v| v.floor() as i32);
        own.map(|(_, at)| [0, 1, 2].map(|axis| from[axis] + at[axis]))
            .collect()
    };
    f.host.open_test_match(f.hub, "ctf_3v3", 6, spawn, &cells);
    let mut readers = Vec::new();
    for (n, name) in (1..).zip(["Ann", "Bea", "Cid"]) {
        let account = f.account(name);
        readers.push(f.join(n, account, 40 + n).0);
    }
    let mut played = Played {
        f,
        readers,
        now: Instant::now(),
    };
    // Three wait without a clock; the fourth starts it.
    let told = played.pass(60.0);
    assert!(names(&told).contains(&"Waiting".to_owned()));
    assert_eq!(
        played.f.host.pvp_report(played.f.hub).unwrap().phase,
        "lobby"
    );
    let dan = played.f.account("Dan");
    let reader = played.f.join(4, dan, 44).0;
    played.readers.push(reader);
    played
}

/// A match won by the time: a flag taken, lost by a death and by a dodge, sent home by a team mate's touch, brought
/// for 3 points and the neutral one for 1, each back when it is due.
#[test]
fn a_match_of_capture_the_flag_by_time() {
    let mut p = four();
    let (reds, blues) = ([1, 3], [2, 4]);
    let team = |p: &Played, n: u64| p.f.host.pvp_team(SessionId(n)).unwrap();
    assert!(reds.iter().all(|&n| team(&p, n) == 11) && blues.iter().all(|&n| team(&p, n) == 12));
    // 30 s of lobby from the fourth's arrival by the real clock, already past on the test's: the spawn, ten
    // numbers and the play.
    let told = p.pass(10.5);
    let counted = names(&told)
        .iter()
        .filter(|name| *name == "UpdateCountdown")
        .count();
    assert_eq!(counted, 10);
    assert_eq!(p.f.host.pvp_report(p.f.hub).unwrap().phase, "playing");
    assert_eq!(flags_told(&told), Some((0, 3)));

    // The reds' own flag at its place is nothing to a red. The others stand apart.
    p.f.step(3, [0.0, 0.0, -4.0]);
    p.f.step(4, [8.0, 0.0, 5.0]);
    assert_eq!(flagged(&p.walks(1, 21)), []);
    // A blue takes it, falls dead and leaves it there; a second blue may take it on, a red sends it home.
    let told = p.walks(2, 21);
    assert_eq!(flagged(&told), [("FlagPickedUp".to_owned(), 42)]);
    assert_eq!(flags_told(&told), Some((1, 2)));
    p.f.step(1, [0.0, 0.0, -4.0]);
    p.f.step(2, [-2.0, 0.0, 0.0]);
    let fell = (p.f.host.registry)
        .kill_player(SessionId(2), Instant::now())
        .unwrap();
    p.f.host.route(fell, None);
    let told = p.pass(0.1);
    let grave = protocol::MATCH_TOMBSTONE_PREFAB.as_bytes();
    let prefab = |m: &RawMessage| m.field(2).and_then(|f| f.value.as_bytes().cloned());
    let named = |m: &RawMessage| prefab(m).is_some_and(|named| named[..] == *grave);
    assert!(told.iter().any(named), "a match's own tombstone");
    let lost = [
        ("FlagSpawned".to_owned(), 0),
        ("FlagDropped".to_owned(), 42),
    ];
    assert_eq!(flagged(&told), lost);
    assert_eq!(flags_told(&told), Some((0, 3)));
    p.f.step(4, [-2.0, 0.0, 0.0]);
    assert_eq!(flagged(&p.pass(0.1)), [("FlagPickedUp".to_owned(), 44)]);
    // It dodges with the flag.
    p.f.step(4, [0.0, 0.0, 0.0]);
    let dodge = AbilityInput::Other {
        counter: 9,
        path: "ability_dodge".into(),
        slot_type: None,
    };
    let inbox = p.f.host.members[&SessionId(4)].inbox.clone();
    assert!(inbox.push(dodge, p.now));
    let Fixture { host, store, .. } = &mut p.f;
    host.drain_inbox(store, SessionId(4));
    let lost = [
        ("FlagSpawned".to_owned(), 0),
        ("FlagDropped".to_owned(), 44),
    ];
    assert_eq!(flagged(&drain(&mut p.readers[0])), lost);
    p.f.step(4, [8.0, 0.0, 4.0]);
    p.f.step(3, [0.0, 0.0, 0.0]);
    let home = [
        ("FlagReturned".to_owned(), 43),
        ("FlagSpawned".to_owned(), 0),
    ];
    let told = p.pass(0.1);
    assert_eq!(flagged(&told), home);
    assert_eq!(flags_told(&told), Some((0, 3)));

    // The blues' flag brought: 3 points. The neutral one: 1.
    assert_eq!(flagged(&p.walks(3, 22)), [("FlagPickedUp".to_owned(), 43)]);
    assert_eq!(flagged(&p.walks(3, 13)), [], "the blues' own block");
    let told = p.walks(3, 12);
    assert_eq!(flagged(&told), [("FlagCaptured".to_owned(), 43)]);
    assert_eq!(
        (team_points(&told), flags_told(&told)),
        (vec![(11, 3)], Some((0, 2)))
    );
    assert_eq!(flagged(&p.walks(1, 20)), [("FlagPickedUp".to_owned(), 41)]);
    assert_eq!(team_points(&p.walks(1, 12)), [(11, 4)]);
    assert_eq!(p.points(), [1, 0, 3, 0]);
    // The team's flag is back 5 s after, the neutral one 30 s.
    assert_eq!(flagged(&p.pass(4.5)), []);
    assert_eq!(flags_told(&p.pass(0.6)), Some((0, 2)));
    assert_eq!(flags_told(&p.pass(25.5)), Some((0, 3)));

    // Ann takes the power-up, uses it by the path it has and holds none; the next stands there 11 s after.
    let took = |told: &[RawMessage]| names(told).contains(&"NotifyPowerupChange".to_owned());
    assert!(took(&p.walks(1, 25)));
    let held = p.f.host.pvp_data().unwrap().powerups.items.into_keys();
    let inbox = p.f.host.members[&SessionId(1)].inbox.clone();
    for (counter, path) in (20..).zip(held) {
        let slot_type = None;
        let used = AbilityInput::Other {
            counter,
            path,
            slot_type,
        };
        assert!(inbox.push(used, p.now));
    }
    let Fixture { host, store, .. } = &mut p.f;
    host.drain_inbox(store, SessionId(1));
    let emptied = deltas(&drain(&mut p.readers[0]), 41, 0x84);
    assert_eq!(
        emptied.len(),
        1,
        "used once, though every kind was asked for"
    );
    assert!(!took(&p.pass(10.8)));
    assert!(took(&p.pass(0.4)), "she still stands there");

    // The time ends it.
    let told = p.pass(260.0);
    let told = names(&told);
    assert!(told.contains(&"TimeWarning".to_owned()) && told.contains(&"TeamVictory".to_owned()));
    let over = p.f.host.pvp_report(p.f.hub).unwrap();
    assert_eq!(over.phase, "over");
    assert_eq!(p.points(), [1, 0, 3, 0]);
}
