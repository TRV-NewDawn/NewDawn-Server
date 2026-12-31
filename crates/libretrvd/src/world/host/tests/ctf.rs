//! PvP matches through the world host, on a clock of the test's own: Capture the Flag (`ctf`, `pvp`), what a match's
//! end pays (`battle`) and the public queue (`pvp_queue`).

use libretrv_entity::{Change, UpdateView, Val};
use libretrv_world::abilities::AbilityInput;

use super::*;
use crate::protocol::minigames::{GAME_COMPONENT, SCOREBOARD_COMPONENT};
use crate::world::content::{Minigames, MinigamesData, PvpData};
use crate::world::net_event::{PVP_LEFT_EARLY, PVP_NOT_NOW, PVP_QUEUED};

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
    /// A match of `mode` by the rules `data`, with room for `capacity`, on a map with [`CELLS`]; nobody is in it yet.
    fn on(mut f: Fixture, data: &MinigamesData, mode: &str, capacity: usize) -> Self {
        set_rules(&mut f, data);
        let spawn = f.spawn;
        let cells = move |tag: u8| {
            let own = CELLS.iter().filter(move |(of, _)| *of == tag);
            let from = spawn.map(|v| v.floor() as i32);
            own.map(|(_, at)| [0, 1, 2].map(|axis| from[axis] + at[axis]))
                .collect()
        };
        f.host.open_test_match(f.hub, mode, capacity, spawn, &cells);
        Self {
            f,
            readers: Vec::new(),
            now: Instant::now(),
        }
    }

    /// The player `n` comes, a new account called `name`.
    fn comes(&mut self, n: u64, name: &str) -> AccountId {
        let account = self.f.account(name);
        self.readers.push(self.f.join(n, account, 40 + n).0);
        account
    }

    fn leaves(&mut self, n: u64) {
        let Fixture { host, store, .. } = &mut self.f;
        host.leave(store, SessionId(n));
    }

    fn phase(&self) -> String {
        self.f.host.pvp_report(self.f.hub).unwrap().phase
    }

    /// The world's whole think in which `player` dodges, on the spot; what the first player was told.
    fn dodges(&mut self, player: u64) -> Vec<RawMessage> {
        let dodge = AbilityInput::Other {
            counter: 9,
            path: "ability_dodge".into(),
            slot_type: None,
        };
        let inbox = self.f.host.members[&SessionId(player)].inbox.clone();
        assert!(inbox.push(dodge, self.now));
        self.now += Duration::from_millis(100);
        let Fixture { host, store, .. } = &mut self.f;
        host.think(store, self.now);
        drain(&mut self.readers[0])
    }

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

fn set_rules(f: &mut Fixture, data: &MinigamesData) {
    let none = std::path::Path::new("/nonexistent");
    let minigames = Minigames::new(data, none, &Default::default(), &[]);
    f.host.set_minigames(Some(Arc::new(minigames)));
}

/// Four players in the lobby of a match: Ann and Cid the reds, Bea and Dan the blues.
fn four() -> Played {
    let mut data = MinigamesData::builtin().clone();
    // A death is timed by the real clock: nobody's flag goes home by itself.
    data.pvp.flags.loose_s = 1e6;
    let mut played = Played::on(Fixture::start(None), &data, "ctf_3v3", 6);
    for (n, name) in (1..).zip(["Ann", "Bea", "Cid"]) {
        played.comes(n, name);
    }
    // Three wait without a clock; the fourth starts it.
    let told = played.pass(60.0);
    assert!(names(&told).contains(&"Waiting".to_owned()));
    assert_eq!(played.phase(), "lobby");
    played.comes(4, "Dan");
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
    assert_eq!(p.phase(), "playing");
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
    // It dodges with the flag, which lies at its feet and isn't its again before it has been away from it.
    let lost = [
        ("FlagSpawned".to_owned(), 0),
        ("FlagDropped".to_owned(), 44),
    ];
    for _ in 0..2 {
        p.f.step(4, [0.0, 0.0, 0.0]);
        let told = p.dodges(4);
        assert_eq!(
            (flagged(&told), flags_told(&told)),
            (lost.to_vec(), Some((0, 3)))
        );
        assert_eq!(flagged(&p.pass(1.0)), [], "it still stands there");
        p.f.step(4, [8.0, 0.0, 4.0]);
        assert_eq!(flagged(&p.pass(0.2)), []);
        p.f.step(4, [0.0, 0.0, 0.0]);
        assert_eq!(flagged(&p.pass(0.1)), [("FlagPickedUp".to_owned(), 44)]);
    }
    p.dodges(4);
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
    assert_eq!(p.phase(), "over");
    assert_eq!(p.points(), [1, 0, 3, 0]);
}

/// The notices among `messages`, each its key and what it names.
fn notices(messages: &[RawMessage]) -> Vec<(String, Vec<String>)> {
    let notices = messages
        .iter()
        .filter_map(|m| wire::WorldLocNotification::from_raw(m).ok());
    notices
        .map(|notice| (notice.key, notice.unknown_4.unwrap_or_default()))
        .collect()
}

/// The claims of a match's end.
fn paying(data: &PvpData) -> [String; 5] {
    let (place, day) = (data.placement.clone(), data.daily.clone());
    [place.win, place.second, place.rest, day.complete, day.win]
}

/// What Ann is paid of a free-for-all that Bea leaves `after` seconds from its beginning, having struck her or not, in
/// a public match or a private one, and whether she gets stars; and what the queue tells Bea then.
fn given_up(after: f64, struck: bool, public: bool) -> (Vec<String>, bool, String) {
    use crate::world::content::{Catalog, PlayerBuilder, StoreData};
    use libretrv_content::tables::{Claim, Claims};

    let mut data = MinigamesData::builtin().clone();
    data.pvp.mastery = 0;
    let claim = || Claim {
        kind: "ClaimTitleColor".into(),
        title_colour: Some(2),
        ..Claim::default()
    };
    let mut content = Arc::unwrap_or_clone(tables::placeholder());
    content.claims = Claims::from_claims(paying(&data.pvp).map(|key| (key, claim())));
    let mut f = Fixture::start_with_content(None, synthetic(), None, FIRST_ID, Arc::new(content));
    let (content, players) = (f.host.registry().content(), PlayerBuilder::synthetic());
    let catalog = Catalog::load(class_page(), StoreData::builtin(), content, &players);
    f.host.set_catalog(Arc::new(catalog.unwrap()));

    let mut p = Played::on(f, &data, "dm_10", 10);
    p.f.host.matches.get_mut(&p.f.hub).unwrap().setup.public = public;
    let ann = p.comes(1, "Ann");
    let bea = p.comes(2, "Bea");
    p.pass(10.3);
    p.pass(after);
    if struck {
        let hit = (EntityId(42), EntityId(41));
        p.f.host.pvp_hurt(SessionId(1), hit, 10.0);
    }
    p.leaves(2);
    let stars = !deltas(&p.pass(0.2), 41, 0x148).is_empty();
    assert_eq!(p.phase(), "over");

    let rows = p.f.store.claims().list(ann).unwrap();
    let rows: Vec<String> = rows.iter().map(|row| format!("{row:?}")).collect();
    let paid = paying(&data.pvp).into_iter();
    let paid = paid.filter(|key| rows.iter().any(|row| row.contains(&**key)));
    let paid = paid.collect();
    let mut reader = p.f.join(3, bea, 43).0;
    drain(&mut reader);
    p.f.host.pvp_queue_asked(SessionId(3));
    let answer = notices(&drain(&mut reader)).remove(0);
    (paid, stars, [vec![answer.0], answer.1].concat().join(" "))
}

/// Who is left alone in a match has won it. That pays only who was in the play long enough and did something, and
/// nothing in a private match. The queue doesn't take who leaves a public one for a while.
#[test]
fn a_match_given_up_pays_by_its_play() {
    let data = &MinigamesData::builtin().pvp;
    let (early, long) = (data.least_s - 5.0, data.least_s + 5.0);
    let [gold, _, _, complete, win] = paying(data);
    let barred = format!("{PVP_LEFT_EARLY} {}", data.queue.leaver_s / 60.0);
    let nothing = || (Vec::new(), false, barred.clone());
    assert_eq!(given_up(-5.0, false, true), nothing(), "in the countdown");
    assert_eq!(given_up(early, true, true), nothing());
    assert_eq!(given_up(long, false, true), nothing(), "she did nothing");
    let paid = (vec![gold, complete, win], true, barred.clone());
    assert_eq!(given_up(long, true, true), paid);
    let private = (Vec::new(), false, PVP_QUEUED.to_owned());
    assert_eq!(given_up(long, true, false), private);
}

/// A match takes players while it plays, but none with too little time left.
#[test]
fn a_match_near_its_end_takes_nobody() {
    let data = MinigamesData::builtin();
    let mut p = Played::on(Fixture::start(None), data, "dm_10", 10);
    let [_, _, cid] = [(1, "Ann"), (2, "Bea"), (3, "Cid")].map(|(n, name)| p.comes(n, name));
    p.leaves(3);
    let mut seat = |after: f64| {
        p.pass(after);
        let held = (p.now, Duration::from_secs(1));
        p.f.host.pvp_seat(p.f.hub, cid, Vec::new(), held)
    };
    assert!(seat(10.3 + data.pvp.play_s - data.pvp.late_s - 5.0));
    assert!(!seat(10.0));
}

/// A team alone has won, whatever the points, as the last of the others leaves.
#[test]
fn a_team_alone_has_won() {
    let mut p = four();
    p.pass(10.5);
    p.walks(2, 21);
    assert_eq!(team_points(&p.walks(2, 13)), [(12, 3)]);
    p.leaves(2);
    p.pass(0.2);
    assert_eq!(p.phase(), "playing");
    p.leaves(4);
    let told = p.pass(0.2);
    assert_eq!(p.phase(), "over");
    let reds = crate::protocol::minigames::team_victory(41, 11);
    assert!(told.contains(&reds));
}

/// A queued player stays so from world to world, but not into a match, where the queue takes nobody in before the end.
#[test]
fn a_match_takes_its_player_out_of_the_queue() {
    let mut data = MinigamesData::builtin().clone();
    data.pvp.mastery = 0;
    let mut f = Fixture::start(None);
    set_rules(&mut f, &data);
    let ann = f.account("Ann");
    let queued = |f: &Fixture| f.host.pvp_queue.lock().unwrap().holds(ann);
    let ask = |f: &mut Fixture, reader: &mut OutboxReader| {
        drain(reader);
        f.host.pvp_queue_asked(SessionId(1));
        notices(&drain(reader)).remove(0).0
    };
    let mut reader = f.join(1, ann, 41).0;
    assert_eq!(ask(&mut f, &mut reader), PVP_QUEUED);
    f.host.leave(&mut f.store, SessionId(1));
    f.join(1, ann, 41);
    assert!(queued(&f));
    f.host.leave(&mut f.store, SessionId(1));

    let mut p = Played::on(f, &data, "dm_2", 2);
    let mut reader = p.f.join(1, ann, 41).0;
    assert!(!queued(&p.f));
    assert_eq!(ask(&mut p.f, &mut reader), PVP_NOT_NOW);
    p.f.host.end_test_match(p.f.hub);
    assert_eq!(ask(&mut p.f, &mut reader), PVP_QUEUED);
}
