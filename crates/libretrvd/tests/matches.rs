//! Whole matches of Capture the Flag with four puppets on a map of the test's own: one won at 100 points and paid,
//! one ended by its time after a carrier's death.

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use libretrv_admin::results::{MasteryReport, MetricsReport, PuppetStatus, PvpReport};
use libretrv_admin::{
    AccountId, AccountParams, AccountRef, DisplayName, MasteryGrantParams, MasteryTrackName,
    PuppetActParams, PuppetAction, PuppetAddParams, PuppetParams, PvpOpenParams, Request, WorldRef,
};
use libretrv_content::tables::MasteryTable;
use libretrvd::world::content::MinigamesData;

use support::*;

/// The map's tags: each its value and its cell, x and z, on the floor. The reds' (team 0) west, the blues' east.
const TAGS: [(u8, [i32; 2]); 7] = [
    (16, [-14, 0]),
    (17, [14, 0]),
    (21, [-14, -14]),
    (22, [14, -14]),
    (20, [0, 14]),
    (12, [-14, 14]),
    (13, [14, 14]),
];

/// A floor with the tags of Capture the Flag, in the archive folder `poi`.
fn write_map(poi: &std::path::Path, name: &str) {
    use libretrv_content::blueprint::{self, Blueprint, Colour, Voxel};
    let voxel = |pos, block_type, b| Voxel {
        pos,
        block_type,
        colour: Colour { r: 0, g: 0, b },
        flags: 0,
    };
    let floor = (-18..=18).flat_map(|x| (-18..=18).map(move |z| voxel([x, 0, z], 3, 9)));
    let tags = TAGS.map(|(tag, [x, z])| voxel([x, 1, z], 38, tag));
    let map = Blueprint::from_voxels(floor.chain(tags).collect::<Vec<_>>(), Vec::new());
    let file = poi.join(format!("{name}.blueprint"));
    std::fs::write(file, blueprint::encode(&map).unwrap()).unwrap();
}

/// Where a player stands on the tag `tag` in the match's world (data/minigames.yaml `offset`).
fn on(tag: u8) -> [f32; 3] {
    let (_, [x, z]) = TAGS.iter().find(|(of, _)| *of == tag).unwrap();
    [64.5 + *x as f32, 91.0, 64.5 + *z as f32]
}

struct Game {
    harness: Harness,
    puppets: Vec<u32>,
    world: libretrv_admin::WorldId,
    _archive: tempfile::TempDir,
}

impl Game {
    /// Four puppets in a match of Capture the Flag that plays: accounts 1 and 3 the reds, 2 and 4 the blues.
    async fn start(goal: Option<u32>, play_s: f64) -> Self {
        let archive = tempfile::tempdir().unwrap();
        write_map(archive.path(), "e_g_pvp_flags");
        let mut rules = MinigamesData::builtin().clone();
        rules.pvp.lobby_s = 0.5;
        rules.pvp.countdown_s = 1;
        rules.pvp.play_s = play_s;
        rules.pvp.warning_s = play_s / 2.0;
        rules.pvp.respawn_s = 0.5;
        rules.pvp.least_s = 0.0;
        rules.pvp.flags.back_s.team = 0.05;
        // The install's first Battle Levels and its points of a win, a loss and an idle player.
        let battle = MasteryTable {
            deltas: vec![0, 0, 700, 1000],
            level_rewards: vec![Vec::new(); 4],
            points: BTreeMap::from([(23, 750), (24, 500), (25, 250)]),
            ..MasteryTable::default()
        };
        let content = Arc::unwrap_or_clone(libretrvd::world::tables::placeholder());
        let harness = Harness::start_with(Options {
            minigame_archive: Some(archive.path().to_owned()),
            minigame_data: Some(rules),
            world_content: Some(Arc::new(content.with_pvp_mastery(battle))),
            ..Options::default()
        })
        .await;
        let mut puppets = Vec::new();
        for (n, name) in (1..).zip(["Ann", "Bea", "Cid", "Dan"]) {
            let account = 900_000_000_000_600 + n;
            assert_eq!(harness.allow_and_skip(account, name).await, n);
            let add = Request::PuppetAdd(PuppetAddParams {
                account: AccountRef::Id(AccountId(n)),
                world: None,
                name: Some(DisplayName::new(name).unwrap()),
                visible: true,
            });
            let puppet: PuppetStatus = harness.admin().await.call_as(&add).await.unwrap();
            puppets.push(puppet.id);
        }
        let open = Request::PvpOpen(PvpOpenParams {
            mode: "ctf_3v3".into(),
            map: Some("e_g_pvp_flags".into()),
            kills: goal,
            minutes: None,
        });
        let opened: PvpReport = harness.admin().await.call_as(&open).await.unwrap();
        let game = Self {
            harness,
            puppets,
            world: opened.world,
            _archive: archive,
        };
        for player in 1..=4 {
            let world = WorldRef::Id(game.world);
            game.act(player, PuppetAction::World { world }).await;
        }
        game.until(Duration::from_secs(20), |report| report.phase == "playing")
            .await;
        game
    }

    async fn act(&self, player: usize, action: PuppetAction) -> PuppetStatus {
        let puppet = self.puppets[player - 1];
        let act = Request::PuppetAct(PuppetActParams { puppet, action });
        self.harness.admin().await.call_as(&act).await.unwrap()
    }

    /// `player` stands on the tag `tag` for a few ticks of the world.
    async fn at(&self, player: usize, tag: u8) {
        let [x, y, z] = on(tag);
        self.act(player, PuppetAction::Teleport { x, y, z }).await;
        tokio::time::sleep(Duration::from_millis(120)).await;
    }

    async fn report(&self) -> PvpReport {
        let mut admin = self.harness.admin().await;
        let shown: Vec<PvpReport> = admin.call_as(&Request::PvpShow).await.unwrap();
        shown.into_iter().find(|m| m.world == self.world).unwrap()
    }

    async fn until(&self, wait: Duration, done: impl Fn(&PvpReport) -> bool) -> PvpReport {
        let deadline = Instant::now() + wait;
        loop {
            let report = self.report().await;
            if done(&report) {
                return report;
            }
            assert!(Instant::now() < deadline, "{report:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn metrics(&self, player: u64) -> BTreeMap<String, i64> {
        let account = AccountRef::Id(AccountId(player));
        let show = Request::MetricsShow(AccountParams { account });
        let report: MetricsReport = self.harness.admin().await.call_as(&show).await.unwrap();
        report.metrics
    }

    /// The Battle XP of `player` before one point more.
    async fn battle(&self, player: u64) -> (u32, u32) {
        let grant = Request::MasteryGrant(MasteryGrantParams {
            account: AccountRef::Id(AccountId(player)),
            amount: 1,
            track: MasteryTrackName::Battle,
        });
        let report: MasteryReport = self.harness.admin().await.call_as(&grant).await.unwrap();
        (report.before.level, report.before.xp)
    }
}

/// The points of the players 1 to 4.
fn points(report: &PvpReport) -> [i64; 4] {
    [1, 2, 3, 4].map(|id| {
        let player = report.players.iter().find(|player| player.account.0 == id);
        player.map_or(0, |player| player.points)
    })
}

/// Ann brings the blues' flag home until the reds have 100: over at once, at 102. She and Cid win, but Cid did
/// nothing and is paid as idle; so are the blues, Bea for a flag she took and never brought as a loser.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn capture_the_flag_is_won_at_a_hundred() {
    let game = Game::start(None, 300.0).await;
    game.at(2, 20).await;
    let mut report = game.report().await;
    assert_eq!(report.kills, 100);
    let deadline = Instant::now() + Duration::from_secs(60);
    while report.phase == "playing" {
        assert!(Instant::now() < deadline, "{report:?}");
        game.at(1, 22).await;
        game.at(1, 12).await;
        report = game.report().await;
    }
    assert_eq!(report.phase, "over");
    assert_eq!(points(&report), [102, 0, 0, 0]);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !game.metrics(1).await.contains_key("PVPGamesWon") {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let counted = game.metrics(1).await;
    let names = [
        "PVPCTFGamesWon",
        "PVPFlagsCaptured",
        "PVPPointsScored",
        "PVPGamesAFK",
    ];
    let counted = names.map(|name| counted.get(name).copied());
    assert_eq!(counted, [Some(1), Some(34), Some(102), None]);
    assert_eq!(game.metrics(3).await.get("PVPGamesAFK"), Some(&1));
    let paid = [(1, (2, 50)), (2, (1, 500)), (3, (1, 250)), (4, (1, 250))];
    for (player, battle) in paid {
        assert_eq!(game.battle(player).await, battle, "player {player}");
    }
}

/// Bea takes the reds' flag and Ann strikes her down on the way: the flag lies there, Cid's touch sends it home. Dan
/// brings it once and the time ends the match, 3 to 0 for the blues.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dead_carrier_loses_the_flag() {
    let game = Game::start(None, 25.0).await;
    game.at(2, 21).await;
    // She is on her way, in the middle of the map.
    let [x, y, z] = [64.5, 91.0, 64.5];
    game.act(2, PuppetAction::Teleport { x, y, z }).await;
    let deadline = Instant::now() + Duration::from_secs(15);
    while game
        .report()
        .await
        .players
        .iter()
        .all(|player| player.deaths == 0)
    {
        assert!(Instant::now() < deadline, "{:?}", game.report().await);
        let beside = PuppetAction::Teleport { x: x + 1.0, y, z };
        game.act(1, beside).await;
        let (path, aim) = (None, None);
        game.act(1, PuppetAction::Ability { path, aim }).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Ann stood beside her: her own touch sent the flag home, or Cid's does.
    game.act(3, PuppetAction::Teleport { x, y, z }).await;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (ann, cid) = (game.metrics(1).await, game.metrics(3).await);
        let returned = |counts: &BTreeMap<String, i64>| counts.get("PVPFlagsReturned").copied();
        if returned(&ann).or(returned(&cid)) == Some(1) {
            break;
        }
        assert!(Instant::now() < deadline, "{ann:?} {cid:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    game.at(4, 21).await;
    game.at(4, 13).await;
    let over = game
        .until(Duration::from_secs(40), |report| report.phase != "playing")
        .await;
    assert_eq!(points(&over), [0, 0, 0, 3]);
    let alive = Request::PuppetStatus(PuppetParams {
        puppet: game.puppets[1],
    });
    let _: PuppetStatus = game.harness.admin().await.call_as(&alive).await.unwrap();
}

/// The next message of the type `kind` on `conn`, others skipped.
async fn next_of(conn: &mut Client, kind: u32) -> libretrv_codec::RawMessage {
    loop {
        let message = conn.next().await;
        if message.type_id == kind {
            return message;
        }
    }
}

/// Two players ask for a match by the client's key: each is told it is queued and shown so, and once the queue has
/// waited they are taken to a free-for-all, the one mode two players fill. A third who asks while it plays goes in
/// too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_players_are_taken_to_a_match() {
    use libretrv_codec::Message;
    use libretrv_codec::generated::exe_103_457 as wire;
    use libretrvd::protocol;
    use libretrvd::world::net_event;

    let archive = tempfile::tempdir().unwrap();
    write_map(archive.path(), "e_g_pvp_flags");
    let mut rules = MinigamesData::builtin().clone();
    rules.pvp.mastery = 0;
    rules.pvp.queue.gather_s = 1.0;
    rules.pvp.map = "e_g_pvp_flags".into();
    let harness = Harness::start_with(Options {
        minigame_archive: Some(archive.path().to_owned()),
        minigame_data: Some(rules),
        ..Options::default()
    })
    .await;
    let mut players = Vec::new();
    for (n, name) in (1..).zip(["Ann", "Bea", "Cid"]) {
        let account = 900_000_000_000_700 + n;
        harness.allow_and_skip(account, name).await;
        let mail = format!("{name}@example.invalid");
        players.push(enter(&harness, account, &mail, n as i64).await);
    }
    let ask = |entity: u64| {
        let state = net_event::PVP_STATE_COMPONENT_ID;
        protocol::net_event_message(entity, net_event::REQUEST_PVP_SESSION, &[], state)
    };
    for player in &mut players[..2] {
        player.world.send(&ask(player.entity)).await;
        let notice = next_of(&mut player.world, wire::WorldLocNotification::TYPE_ID).await;
        let notice = wire::WorldLocNotification::from_raw(&notice).unwrap();
        assert_eq!(notice.key, net_event::PVP_QUEUED);
    }
    let shown = async || {
        let mut admin = harness.admin().await;
        let shown: Vec<PvpReport> = admin.call_as(&Request::PvpShow).await.unwrap();
        shown
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while shown().await.is_empty() {
        assert!(Instant::now() < deadline, "no match");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let made = shown().await;
    assert_eq!((made.len(), &*made[0].mode), (1, "dm_10"));
    for player in &mut players[..2] {
        next_of(&mut player.world, wire::WorldTransfer::TYPE_ID).await;
    }
    let late = &mut players[2];
    late.world.send(&ask(late.entity)).await;
    next_of(&mut late.world, wire::WorldTransfer::TYPE_ID).await;
    assert_eq!(shown().await.len(), 1);
}
