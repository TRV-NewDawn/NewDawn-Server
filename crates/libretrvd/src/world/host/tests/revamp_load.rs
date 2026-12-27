//! What Final Technique's slashes cost the world's thread and the players' lines, beside the
//! game's own kit: the Vengeful Pinata God with its minions, and a crowd in one place. A
//! measurement, printed as a table, so it runs only when asked for, on the install:
//!
//! ```text
//! TRV_INSTALL=... cargo test --release -p libretrvd --lib revamp_load -- --ignored --nocapture
//! ```

use std::io::Write as _;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use libretrv_codec::revamp;
use libretrv_content::Install;
use libretrv_content::revamp::Revamp;
use libretrv_content::tables::DamageInfo;
use libretrv_world::abilities::{AbilityInput, PickedBy};
use libretrv_world::ability_entities::ShotHit;

use super::*;
use crate::world::content::testing::entry;
use crate::world::content::{MobCatalog, PlayerBuilder};

/// The most players a Shadow Tower takes.
const PARTY: u64 = 8;

/// What the ninjas do in the busiest second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Nothing,
    /// The game's kit: Final Technique's swords, one every swing.
    Swords,
    /// The swords, and Stasis Blade as often as the energy lasts.
    SwordsAndDashes,
    /// A Stasis Blade each, all within a second: what the revamp's dash alone would cost.
    Dash,
    /// The revamp: all charged, three stars, let go within one second.
    Slashes,
}

#[derive(Clone, Copy, Debug)]
enum Scene {
    /// The Vengeful Pinata God at 15 % of its health, all 91 of its minions out.
    Pinata,
    /// So many of its minions at one spot.
    Crowd(usize),
}

/// One player's line: what it was sent, message by message, think by think.
struct Line {
    reader: OutboxReader,
    packed: ZlibEncoder<Vec<u8>>,
    /// Messages, bytes and bytes deflated of each think.
    sent: Vec<[usize; 3]>,
    /// The slashes it was told of, and their hits.
    slashes: [usize; 2],
}

impl Line {
    fn read(&mut self) {
        let messages = drain(&mut self.reader);
        let mut bytes = 0;
        for message in &messages {
            let encoded = message.encode().unwrap();
            bytes += encoded.len();
            if let Some(slash) = revamp::Slash::from_raw(message) {
                self.slashes[0] += 1;
                self.slashes[1] += slash.hits.len();
            }
            self.packed.write_all(&encoded).unwrap();
        }
        self.packed.flush().unwrap();
        let packed = std::mem::take(self.packed.get_mut()).len();
        self.sent.push([messages.len(), bytes, packed]);
    }

    /// The most of each it was sent within a second.
    fn busiest(&self) -> [usize; 3] {
        let sum = |second: &[[usize; 3]], at: usize| second.iter().map(|think| think[at]).sum();
        [0, 1, 2].map(|at| self.sent.windows(25).map(|w| sum(w, at)).max().unwrap_or(0))
    }
}

struct Run {
    f: Fixture,
    lines: Vec<Line>,
    /// The sim's clock.
    now: Instant,
    thinks: Vec<Duration>,
    counter: i64,
}

impl Run {
    fn think(&mut self) {
        self.now += Duration::from_millis(40);
        let began = Instant::now();
        self.f.host.think(&mut self.f.store, self.now);
        self.thinks.push(began.elapsed());
        self.lines.iter_mut().for_each(Line::read);
    }

    fn thinks(&mut self, seconds: f32) {
        for _ in 0..(seconds * 25.0) as usize {
            self.think();
        }
    }

    fn input(&self, session: u64, input: AbilityInput) {
        let inbox = self.f.host.inbox(SessionId(session)).unwrap();
        assert!(inbox.push(input, self.now));
    }

    /// The item at `path` on `session`'s player's bar.
    fn item(&self, session: u64, path: &str) -> u64 {
        let bar = self.f.host.usable_bar(SessionId(session)).unwrap();
        let held = bar.iter().find(|(held, _)| held.as_str() == path);
        held.unwrap_or_else(|| panic!("no {path} on {bar:?}")).1
    }

    fn begin(&mut self, session: u64, path: &str) -> i64 {
        self.counter += 1;
        let (item, counter) = (self.item(session, path), self.counter);
        self.input(session, begin(item, counter, path));
        counter
    }

    fn end(&self, session: u64, counter: i64, path: &str) {
        let path = path.to_owned();
        let until = None;
        self.input(
            session,
            AbilityInput::End {
                counter,
                path,
                until,
            },
        );
    }

    fn at(&self, session: u64) -> [f32; 3] {
        let instance = self.f.host.registry.instance(self.f.hub).unwrap();
        instance
            .player(SessionId(session))
            .unwrap()
            .position
            .to_array()
    }

    /// Which way `session`'s player goes to dash through the others, by its number.
    fn way(session: u64) -> [f32; 3] {
        let yaw = session as f32 * std::f32::consts::TAU / PARTY as f32;
        [yaw.sin(), 0.0, yaw.cos()]
    }

    fn dash(&mut self, session: u64, counter: i64, path: &str) {
        let (position, way) = (self.at(session), Self::way(session));
        let target = [0, 1, 2].map(|k| position[k] + way[k] * 8.0);
        let aim = AbilityInput::PositionTarget {
            counter,
            target,
            position,
        };
        self.input(session, aim);
        self.end(session, counter, path);
    }

    /// A swing of the basic attack while Final Technique lasts, which throws a sword.
    fn sword(&mut self, session: u64) {
        let [picker, sword] = ["basic_attack", "mark_for_death_effect_shoot"]
            .map(|name| format!("abilities/neonninja/{name}"));
        self.counter += 1;
        let counter = self.counter;
        let picked = AbilityInput::Picked {
            item: self.item(session, &sword),
            counter,
            path: sword.clone(),
            hit: ShotHit::Full,
            picker: PickedBy {
                item: self.item(session, &picker),
                path: picker,
                fuel: None,
            },
        };
        self.input(session, picked);
        let [x, y, z] = self.at(session);
        let shot = AbilityInput::Shot {
            counter,
            origin: [x, y + 1.0, z],
            direction: Self::way(session),
        };
        self.input(session, shot);
        self.end(session, counter, &sword);
    }

    /// `count` mobs of `seed` beside the first player.
    fn bear(&mut self, seed: libretrv_world::mobs::MobSeed, count: usize) {
        let registry = &mut self.f.host.registry;
        let born = registry
            .spawn_mobs(SessionId(1), seed, count, self.now)
            .unwrap();
        self.f.host.route(born.events, None);
        let mobs: Vec<u64> = born.mobs.iter().map(|mob| mob.entity.0).collect();
        self.think();
        self.f.host.activate_objects(born.world, &mobs, &born.told);
    }

    /// `seconds` of all swinging about themselves once a second.
    fn fight(&mut self, seconds: u32) {
        let swing = b"abilities/neonninja/basic_attack_normal";
        for _ in 0..seconds {
            for session in 1..=PARTY {
                let strike = Strike::Swing { yaw: None };
                let (session, now) = (SessionId(session), self.now);
                (self.f.host).strike(&mut self.f.store, session, strike, Some(swing), now);
            }
            self.thinks(1.0);
        }
    }

    /// The measured part: `act` by all within a second, and what follows of it.
    fn act(&mut self, act: Act) {
        let ninja = |name: &str| format!("abilities/neonninja/{name}");
        let technique = ninja("revamp/final_technique");
        let mut held = BTreeMap::new();
        if act == Act::Slashes {
            for _ in 0..3 {
                for session in 1..=PARTY {
                    let counter = self.begin(session, &ninja("shadow_flip"));
                    self.end(session, counter, &ninja("shadow_flip"));
                }
                self.thinks(0.7);
            }
            for session in 1..=PARTY {
                held.insert(session, self.begin(session, &technique));
            }
            self.thinks(1.5);
        } else {
            // As long, so that the scene is as far on.
            self.thinks(3.6);
        }
        self.thinks.clear();
        self.lines.iter_mut().for_each(|line| {
            line.sent.clear();
        });
        if matches!(act, Act::Swords | Act::SwordsAndDashes) {
            for session in 1..=PARTY {
                let counter = self.begin(session, &ninja("mark_for_death"));
                self.end(session, counter, &ninja("mark_for_death"));
            }
        }
        for think in 0..75u64 {
            for session in 1..=PARTY {
                // Each a tick or three after the one before it.
                let own = think.checked_sub(1 + session * 2);
                match (act, own) {
                    (Act::Slashes, Some(0)) => self.dash(session, held[&session], &technique),
                    (Act::Swords, Some(n)) if n % 20 == 0 => self.sword(session),
                    (Act::SwordsAndDashes, Some(n)) if n % 20 == 0 => self.sword(session),
                    (Act::SwordsAndDashes, Some(5 | 25)) | (Act::Dash, Some(0)) => {
                        let counter = self.begin(session, &ninja("stasis_blade"));
                        self.dash(session, counter, &ninja("stasis_blade"));
                    }
                    _ => {}
                }
            }
            self.think();
        }
    }
}

/// The install's content, its players and its mobs, with the revamps when `on`.
struct Game {
    content: Arc<libretrv_world::WorldContent>,
    hub: Arc<HubEntry>,
    mobs: Arc<MobCatalog>,
}

impl Game {
    fn load(root: &std::path::Path, on: bool) -> Self {
        let mut install = Install::open(root).unwrap();
        if on {
            install = install.with_revamps(Revamp::all()).unwrap();
        }
        let mut content = (*tables::of_install(&install).unwrap()).clone();
        // Room for more mobs than a world keeps.
        let tuning = Data::builtin_text("tuning.yaml").unwrap();
        let tuning = tuning.replace("max_mobs: 160", "max_mobs: 400");
        let data = Data::parse_files(&|file| match file {
            "tuning.yaml" => &tuning,
            file => Data::builtin_text(file).unwrap(),
        });
        content.data = Arc::new(data.unwrap());
        let content = Arc::new(content);
        let players = PlayerBuilder::load(&install, BaseStats::of(Data::builtin())).unwrap();
        let players = players.with_world(&content);
        let players = players.with_swapped_swings(&install, &content.abilities);
        let ninja = Some(4);
        Self {
            mobs: Arc::new(MobCatalog::of(&content.prefabs, &content.data)),
            hub: Arc::new(entry::hub(players, ninja)),
            content,
        }
    }

    /// The party in `scene`, ninjas of level 30 who know the revamp, and one more player who only
    /// looks on and knows nothing.
    fn run(&self, scene: Scene, act: Act) -> Run {
        let content = Arc::clone(&self.content);
        let mut f =
            Fixture::start_with_content(None, Arc::clone(&self.hub), Some(4), FIRST_ID, content);
        f.host.set_mobs(Arc::clone(&self.mobs));
        f.host.set_player_death(false);
        let names: Vec<String> = Revamp::all().iter().map(|revamp| revamp.name()).collect();
        let mut lines = Vec::new();
        for session in 1..=PARTY + 1 {
            let account = f.account(&format!("Ninja{session}"));
            if session <= PARTY {
                f.known.insert(session, names.clone());
            }
            let (reader, _) = f.join(session, account, 40 + session);
            let level = libretrv_world::progress::ProgressChange::SetLevel(30);
            let admin = Actor::server();
            (f.host
                .change_progress(&mut f.store, admin, "test", account, None, level))
            .unwrap();
            lines.push(Line {
                reader,
                packed: ZlibEncoder::new(Vec::new(), Compression::fast()),
                sent: Vec::new(),
                slashes: [0; 2],
            });
        }
        let mut run = Run {
            f,
            lines,
            now: Instant::now(),
            thinks: Vec::new(),
            counter: 0,
        };
        run.thinks(1.0);
        match scene {
            Scene::Pinata => {
                let floors = &libretrv_world::tower::TowerData::builtin().floors;
                let titan = "npc/shadowtitan/pinatagod";
                let floor = floors
                    .iter()
                    .position(|floor| floor.titan == titan)
                    .unwrap();
                let ultra = libretrv_world::tower::Difficulty::ALL[2];
                let (_, seed) = self.content.titan_seed(floor + 1, ultra).unwrap();
                run.bear(seed, 1);
                // Its waves come as a hit takes it past their shares.
                let mut blow = DamageInfo::DEFAULT;
                (blow.health_share, blow.damage_type) = (0.85, 0);
                let (first, now) = (SessionId(1), run.now);
                let registry = &mut run.f.host.registry;
                let struck = registry.strike(first, Strike::Ability, Some(&blow), now, &|_| true);
                run.f.host.route(struck.unwrap().events, None);
                run.fight(6);
            }
            Scene::Crowd(count) => {
                let role = libretrv_world::mobs::MobRole::Normal;
                let mut seed = self.content.mob_seed(mob("primordial_pinman"), 9, role);
                seed.max_health = 1e9;
                for _ in 0..count.div_ceil(5) {
                    run.bear(seed.clone(), 5);
                }
                run.fight(6);
            }
        }
        run.act(act);
        run
    }
}

fn ms(time: Duration) -> f64 {
    time.as_secs_f64() * 1000.0
}

#[test]
#[ignore = "a measurement, on the install"]
fn slashes_beside_the_games_kit() {
    let root = std::env::var_os("TRV_INSTALL").expect("TRV_INSTALL names the install");
    let games = [false, true].map(|on| Game::load(root.as_ref(), on));
    println!(
        "{:<12} {:<16} {:>5} {:>7} {:>7} {:>7}  {:>21}  {:>21}  slashes, hits",
        "scene",
        "act",
        "mobs",
        "median",
        "p99",
        "worst",
        "a ninja's second",
        "an onlooker's second"
    );
    for scene in [
        Scene::Pinata,
        Scene::Crowd(100),
        Scene::Crowd(160),
        Scene::Crowd(200),
    ] {
        for act in [
            Act::Nothing,
            Act::Swords,
            Act::SwordsAndDashes,
            Act::Dash,
            Act::Slashes,
        ] {
            let game = &games[usize::from(act == Act::Slashes)];
            let (mut thinks, mut worst) = (Vec::new(), Vec::new());
            let (mut ninjas, mut others, mut mobs) = ([0; 3], [0; 3], 0);
            let mut slashes = [0; 2];
            for _ in 0..5 {
                let run = game.run(scene, act);
                let instance = run.f.host.registry.instance(run.f.hub).unwrap();
                mobs = mobs.max(instance.mob_count());
                (0..2).for_each(|k| slashes[k] += run.lines[0].slashes[k]);
                worst.push(run.thinks.iter().max().copied().unwrap());
                thinks.extend(&run.thinks);
                for (at, line) in run.lines.iter().enumerate() {
                    let most = if at < PARTY as usize {
                        &mut ninjas
                    } else {
                        &mut others
                    };
                    let busiest = line.busiest();
                    (0..3).for_each(|k| most[k] = most[k].max(busiest[k]));
                }
            }
            thinks.sort_unstable();
            worst.sort_unstable();
            let at = |share: f64| thinks[((thinks.len() - 1) as f64 * share) as usize];
            let second = |[messages, bytes, packed]: [usize; 3]| {
                let [bytes, packed] = [bytes, packed].map(|bytes| bytes as f64 / 1024.0);
                format!("{messages:>5} {bytes:>6.0} K {packed:>5.0} K")
            };
            println!(
                "{:<12} {:<16} {mobs:>5} {:>7.2} {:>7.2} {:>7.2}  {}  {}  {slashes:?}",
                format!("{scene:?}"),
                format!("{act:?}"),
                ms(at(0.5)),
                ms(at(0.99)),
                ms(worst[worst.len() - 1]),
                second(ninjas),
                second(others),
            );
        }
    }
}
