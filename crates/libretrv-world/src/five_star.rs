//! The five-star dungeons (data/five_star.yaml): a console starts waves, each over once all its
//! quests are done and lost once its time is up. An ordinary wave has a quest in each of the run's
//! rooms, a boss's wave the boss alone. Between two waves the console waits to be used again.
//!
//! A run is over for good when a wave's time is up, or, where its row counts its waves, with the
//! last of them. Its clock runs on whether anybody is there (seen: a run ended with its players
//! 1,400 blocks away), so its dungeon stays awake until then.

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use serde::Deserialize;
use tracing::{debug, warn};

use crate::dungeon_runs::{ChestRole, Prop, RunKey, RunProp, stand};
use crate::dungeons::{KitClass, PlacedDungeon, Spot};
use crate::events::{EntityId, Outgoing, SessionId, WorldEvent};
use crate::instance::{Cleared, Instance};
use crate::kill_quests::{Born, DUNGEON_TAG, KillQuest, Objective, QuestRole, SWARM_TAG};
use crate::mobs::MobRole;
use crate::skulls::{Skulls, Totem};
use crate::world_quests::Swarm;
use crate::worldgen::mix;
use crate::worlds::{Biome, ZoneLevel};
use libretrv_store::AccountId;

const FIVE_STAR_YAML: &str = include_str!("../../../data/five_star.yaml");

/// The tag every creature of a five-star dungeon is born with (seen, beside [`DUNGEON_TAG`]).
pub const FIVE_STAR_TAG: &str = "5star_npc";

/// data/five_star.yaml.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FiveStarData {
    /// The lands that hold five-star dungeons.
    pub lands: BTreeMap<Biome, FiveStarRow>,
}

/// A land's five-star dungeons (the file's comments say what each key is).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FiveStarRow {
    pub shares: BTreeMap<u8, f64>,
    pub kits: BTreeMap<String, f64>,
    pub plug_y: i32,
    pub quest: String,
    pub reward: String,
    /// The master quest's lines: while a wave runs, before the first, and between two.
    pub texts: [String; 3],
    pub console: String,
    pub skull: String,
    pub chest: String,
    pub vault: VaultRow,
    pub waves: Waves,
    pub bosses: BossWaves,
    pub wave_s: u64,
    pub pause_s: u64,
    pub boss_pause_s: u64,
    pub rooms: usize,
    pub room_quests: Vec<QuestRow>,
    pub boss_quests: Vec<QuestRow>,
    pub dark: DarkRow,
}

/// The boss's chest.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultRow {
    pub chest: String,
    pub key: String,
    pub loot: String,
    pub lasts_s: u64,
}

/// How many waves a run has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(from = "WavesRow")]
pub enum Waves {
    Endless,
    /// It is won with the last of them.
    Of(u32),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WavesRow {
    Of(u32),
    Word(Endless),
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Endless {
    Endless,
}

impl From<WavesRow> for Waves {
    fn from(row: WavesRow) -> Self {
        match row {
            WavesRow::Of(waves) => Self::Of(waves),
            WavesRow::Word(Endless::Endless) => Self::Endless,
        }
    }
}

/// Which waves are the boss's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BossWaves {
    Primes,
    Never,
}

impl BossWaves {
    /// Whether the wave `wave` (from 1) is the boss's.
    #[must_use]
    pub fn holds(self, wave: u32) -> bool {
        let prime = |n: u32| n > 1 && (2..=n.isqrt()).all(|d| !n.is_multiple_of(d));
        self == Self::Primes && prime(wave)
    }

    /// How many of the waves up to `wave` are.
    #[must_use]
    pub fn begun(self, wave: u32) -> usize {
        (1..=wave).filter(|&wave| self.holds(wave)).count()
    }
}

/// A quest a room or the boss's place may ask: a swarm or one creature.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestRow {
    pub quest: String,
    pub weight: f64,
    #[serde(default)]
    pub swarm: Option<SwarmRow>,
    #[serde(default)]
    pub kill: Option<String>,
}

/// A swarm: how many must die, stand alive at most and come at a call.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwarmRow {
    pub mob: String,
    pub kills: u32,
    pub live: u32,
    pub call: u32,
}

/// What a run's creatures' Dark is of their level's.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DarkRow {
    pub swarm: f64,
    pub kill: f64,
    pub steps: Vec<f64>,
    pub tag: String,
}

impl FiveStarData {
    /// The data file built into the binary.
    #[must_use]
    pub fn builtin() -> &'static Self {
        static BUILTIN: LazyLock<FiveStarData> =
            LazyLock::new(|| FiveStarData::parse(FIVE_STAR_YAML).expect("data/five_star.yaml"));
        &BUILTIN
    }

    /// The data of `text`; a quest that asks nothing or two things, a share or weight out of range,
    /// or a run without waves refuses it.
    pub fn parse(text: &str) -> Result<Self, String> {
        let data: Self = serde_norway::from_str(text).map_err(|error| error.to_string())?;
        for (biome, row) in &data.lands {
            let refused = |why: &str| Err(format!("{}: {why}", biome.name()));
            let mut quests = row.room_quests.iter().chain(&row.boss_quests);
            if !quests.all(|quest| quest.swarm.is_some() != quest.kill.is_some()) {
                return refused("a quest asks a swarm or a kill");
            }
            if !row.shares.values().all(|share| (0.0..=1.0).contains(share)) {
                return refused("a share is from 0 to 1");
            }
            let weights = |quests: &[QuestRow]| quests.iter().map(|q| q.weight).sum::<f64>();
            if weights(&row.room_quests) <= 0.0 || weights(&row.boss_quests) <= 0.0 {
                return refused("its rooms and its boss need a quest to draw");
            }
            if row.waves == Waves::Of(0) || row.rooms == 0 || row.wave_s == 0 {
                return refused("a run has waves, rooms and time");
            }
        }
        Ok(data)
    }

    /// The prefabs its rows name but for its creatures, which mobs.yaml lists.
    pub(crate) fn prefabs(&self) -> impl Iterator<Item = String> {
        self.lands.values().flat_map(|row| {
            let props = [&row.console, &row.skull, &row.chest];
            let vault = [&row.vault.chest, &row.vault.loot];
            props.into_iter().chain(vault).cloned()
        })
    }

    /// Whether the kit `name` is one of a land's five-star kits.
    #[must_use]
    pub fn holds(&self, name: &str) -> bool {
        self.lands.values().any(|row| row.kits.contains_key(name))
    }

    /// The row of `biome`.
    #[must_use]
    pub fn land(&self, biome: Biome) -> Option<&FiveStarRow> {
        self.lands.get(&biome)
    }

    /// What decides where they stand, for the ground's digest.
    pub(crate) fn placing(&self) -> String {
        let rows = self.lands.iter();
        let rows = rows.map(|(biome, row)| (biome.name(), &row.shares, &row.kits, row.plug_y));
        format!("{:?}", rows.collect::<Vec<_>>())
    }
}

impl FiveStarRow {
    /// The share of the land's large sites that hold one at zone level `level`.
    #[must_use]
    pub fn share(&self, level: ZoneLevel) -> f64 {
        self.shares.get(&level.get()).copied().unwrap_or(0.0)
    }

    /// The prefab of `part`.
    #[must_use]
    pub fn prefab(&self, part: Part) -> &str {
        match part {
            Part::Console => &self.console,
            Part::Skull => &self.skull,
            Part::Chest => &self.chest,
            Part::Vault => &self.vault.chest,
        }
    }

    /// The factor on the level's Dark of a creature born in the wave `wave`, one of a swarm
    /// (`swarm`) or not.
    #[must_use]
    pub fn dark_at(&self, wave: u32, swarm: bool) -> f64 {
        let base = if swarm {
            self.dark.swarm
        } else {
            self.dark.kill
        };
        let last = self.dark.steps.last().copied().unwrap_or(0.0);
        let steps = self.dark.steps.iter().copied();
        let steps = steps.chain(std::iter::repeat(last));
        base + steps.take(self.bosses.begun(wave)).sum::<f64>()
    }
}

/// A run's prop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    /// The console, whose use starts a wave.
    Console,
    /// A room's skull, whose use starts its swarm.
    Skull,
    /// A room's chest.
    Chest,
    /// The boss's.
    Vault,
}

/// What a five-star dungeon's quest has beside a dungeon's ([`KillQuest`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartOf {
    /// The run's own quest, its 0x0C f2.
    pub master: EntityId,
    pub land: Biome,
    /// Whether it waits for a wave of its own, its 0xC0 f20.
    pub rests: bool,
}

/// Where a run stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The console was never used.
    Idle,
    /// A wave runs, since when and for how long.
    Wave(Instant, Duration),
    /// The console waits to start the next.
    Pause(Instant, Duration),
    /// It is over, at the end of this wave or pause.
    Over(Instant, Duration),
}

impl Phase {
    /// When its time is up, while it has one.
    fn until(self) -> Option<Instant> {
        match self {
            Self::Wave(since, lasts) | Self::Pause(since, lasts) => Some(since + lasts),
            Self::Idle | Self::Over(..) => None,
        }
    }
}

/// A run's own quest as its players are shown it: an entity of its own and an entry of the world
/// quest service (0xC6 f5).
#[derive(Debug, Clone, PartialEq)]
pub struct MasterQuest {
    pub quest: EntityId,
    pub land: Biome,
    /// The console's cell.
    pub at: [i32; 3],
    /// The dungeon's box, its lowest corner and its highest.
    pub region: ([i32; 3], [i32; 3]),
    /// The dungeon's world map record, and its hex there.
    pub record: [i32; 3],
    pub hex: crate::zones::Hex,
    /// Its quests, the boss's first, each with whether it is the boss's.
    pub quests: Vec<(EntityId, bool)>,
    /// The waves begun.
    pub wave: u32,
    pub phase: Phase,
    /// The quests of the wave that runs, and those of them done.
    pub active: Vec<EntityId>,
    pub done: Vec<EntityId>,
    /// How many runs the world's service lists, its own among them.
    pub listed: usize,
}

/// How a run changed ([`WorldEvent::MasterQuestChanged`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MasterChange {
    /// A wave began.
    Wave,
    /// A quest of it was done, at its cell, and whether it is the boss's.
    Done(EntityId, [i32; 3], bool),
    /// All were; the console waits.
    Pause,
    /// The run is over.
    Over,
}

/// A quest of a run.
#[derive(Debug, Clone)]
struct Asked {
    quest: KillQuest,
    /// The creature a kill quest asks, once born.
    target: Option<EntityId>,
}

impl Asked {
    fn boss(&self) -> bool {
        self.quest.role == QuestRole::Boss
    }

    fn rests(&mut self, rests: bool) {
        if let Some(part) = &mut self.quest.five_star {
            part.rests = rests;
        }
    }

    /// Whether the wave that runs asks it still.
    fn open(&self) -> bool {
        !self.quest.ended && self.quest.five_star.is_some_and(|part| !part.rests)
    }
}

/// A five-star dungeon's run ([`crate::dungeon_runs::Runs::five_stars`]), kept while the world
/// lasts.
#[derive(Debug, Clone)]
pub(crate) struct FiveStarRun {
    row: &'static FiveStarRow,
    level: u8,
    console_at: ([i32; 3], f32),
    pub(crate) console: Option<EntityId>,
    master: MasterQuest,
    /// The boss's quest, then the rooms'.
    asked: Vec<Asked>,
    /// The boss's waves each player stood in the dungeon at the end of, which its run pays.
    stood: BTreeMap<AccountId, Vec<u32>>,
    /// The bosses' chests standing, and when each goes.
    vaults: Vec<(Instant, EntityId)>,
}

impl FiveStarRun {
    /// Whether its clock runs, or a chest of it still waits to go.
    pub(crate) fn runs(&self) -> bool {
        self.master.phase.until().is_some() || !self.vaults.is_empty()
    }

    /// Whether the console may be used.
    fn waits(&self) -> bool {
        matches!(self.master.phase, Phase::Idle | Phase::Pause(..))
    }

    /// The waves won so far.
    fn won(&self) -> u32 {
        match self.master.phase {
            Phase::Wave(..) => self.master.wave.saturating_sub(1),
            _ => self.master.wave,
        }
    }

    /// Whether `at` lies in the dungeon's box.
    fn holds(&self, at: [f32; 3]) -> bool {
        let (low, high) = self.master.region;
        let at = at.map(|v| v.floor() as i32);
        (0..3).all(|axis| (low[axis]..=high[axis]).contains(&at[axis]))
    }

    /// The tags a creature of the wave `wave` is born with, its quest's first.
    fn tags(&self, wave: u32, swarm: bool) -> Vec<String> {
        let quest: &[&str] = if swarm { &[SWARM_TAG] } else { &["killquest"] };
        let steps = 1..=self.row.bosses.begun(wave);
        (quest.iter().copied())
            .chain([DUNGEON_TAG, FIVE_STAR_TAG, "quest"])
            .map(str::to_owned)
            .chain(steps.map(|step| format!("{}{step:02}", self.row.dark.tag)))
            .collect()
    }
}

/// The row of `quests` the fraction `unit` falls on, by their weights.
fn drawn(quests: &[QuestRow], unit: f64) -> Option<&QuestRow> {
    let mut left = unit * quests.iter().map(|quest| quest.weight).sum::<f64>();
    let hit = quests.iter().find(|quest| {
        left -= quest.weight;
        left < 0.0
    });
    hit.or(quests.last())
}

impl Instance {
    /// The land and row of the five-star dungeon `dungeon`; `None` for any other, or in a land
    /// without a row.
    pub(crate) fn five_star_row(
        &self,
        dungeon: &PlacedDungeon,
    ) -> Option<(Biome, &'static FiveStarRow)> {
        if dungeon.class != KitClass::FiveStar {
            return None;
        }
        let ground = self.adventure_ground()?;
        let [x, _, z] = dungeon.origin;
        let biome = ground.recipe().zones[ground.zone_at(x, z)?].biome;
        Some((biome, FiveStarData::builtin().land(biome)?))
    }

    /// The run of the five-star dungeon woken at `origin`, of zone level `level`: told of where it
    /// is new, its console up while it may be used.
    pub(crate) fn stand_five_star(
        &mut self,
        origin: [i32; 3],
        (land, row): (Biome, &'static FiveStarRow),
        level: u8,
    ) -> Vec<Outgoing> {
        let mut events = Vec::new();
        if !self.runs.five_stars.contains_key(&origin) {
            let Some(dungeon) = self
                .runs
                .runs
                .get(&origin)
                .map(|run| Arc::clone(&run.dungeon))
            else {
                return events;
            };
            let Some(run) = self.plan_five_star(&dungeon, land, row, level) else {
                warn!(world = %self.id(), kit = %dungeon.kit.name, "a five-star dungeon without a console or a boss's place");
                return events;
            };
            let asks = |asked: &Asked| (asked.quest.at, asked.quest.name.clone());
            let asked: Vec<_> = run.asked.iter().map(asks).collect();
            debug!(world = %self.id(), kit = %dungeon.kit.name, ?asked, "a five-star dungeon's run stands");
            self.runs.five_stars.insert(origin, run);
            let listed = self.runs.five_stars.len();
            for run in self.runs.five_stars.values_mut() {
                run.master.listed = listed;
            }
            let run = &self.runs.five_stars[&origin];
            let master = Box::new(run.master.clone());
            events.extend(self.to_all(&WorldEvent::MasterQuestListed(master)));
            for (event, at) in shown(run) {
                events.extend(self.column_told(at, &event));
            }
        }
        events.extend(self.raise_console(origin));
        events
    }

    /// The run of `dungeon` of `row` before its first wave: its rooms, what each asks and its boss,
    /// drawn for the run by the world's seed.
    fn plan_five_star(
        &mut self,
        dungeon: &PlacedDungeon,
        land: Biome,
        row: &'static FiveStarRow,
        level: u8,
    ) -> Option<FiveStarRun> {
        let console_at = dungeon.master_spot()?;
        let (boss_at, _) = dungeon.boss_spot()?;
        let ground = self.adventure_ground()?;
        let seed = u64::from(ground.world().seed);
        let unit = |at: [i32; 3], salt: u64| crate::instance::spot_draw(at, mix(seed ^ salt));
        let spots = dungeon.spots();
        let rooms = spots.iter().filter(|(spot, _)| *spot == Spot::Quest);
        let mut rooms: Vec<[i32; 3]> = rooms.map(|&(_, at)| at).collect();
        rooms.sort_by(|a, b| unit(*a, 0x5F01).total_cmp(&unit(*b, 0x5F01)));
        rooms.truncate(row.rooms);
        let portals = spots.iter();
        let portals = portals.filter(|(spot, _)| matches!(spot, Spot::Completion | Spot::Exit));
        let portals: Vec<_> = portals.copied().collect();
        let mut asks = vec![(boss_at, drawn(&row.boss_quests, unit(boss_at, 0x5F02))?)];
        for at in rooms {
            asks.push((at, drawn(&row.room_quests, unit(at, 0x5F03))?));
        }
        let (record, region) = (dungeon.record_spot(), dungeon.union_box());
        let quest = self.sim.ids.next();
        let part = PartOf {
            master: quest,
            land,
            rests: true,
        };
        let mut asked = Vec::new();
        for (index, (at, asks)) in asks.into_iter().enumerate() {
            let boss = index == 0;
            let (role, chest, region, portals) = if boss {
                (QuestRole::Boss, Part::Vault, region, portals.clone())
            } else {
                let room = dungeon.part_box(at).unwrap_or(region);
                (QuestRole::Lesser, Part::Chest, room, Vec::new())
            };
            let quest = KillQuest {
                quest: self.sim.ids.next(),
                role,
                name: Some(asks.quest.clone()),
                at,
                region,
                objective: self.objective(asks),
                chest: Prop::FiveStar(land, chest),
                chest_prefab: None,
                record,
                portals,
                traps: Vec::new(),
                ended: false,
                five_star: Some(part),
            };
            asked.push(Asked {
                quest,
                target: None,
            });
        }
        let [x, _, z] = dungeon.origin;
        let master = MasterQuest {
            quest,
            land,
            at: console_at.0,
            region,
            record,
            hex: ground.layout().cell_at(x as f32 + 0.5, z as f32 + 0.5),
            quests: (asked.iter())
                .map(|asked| (asked.quest.quest, asked.boss()))
                .collect(),
            wave: 0,
            phase: Phase::Idle,
            active: Vec::new(),
            done: Vec::new(),
            listed: 1,
        };
        Some(FiveStarRun {
            row,
            level,
            console_at,
            console: None,
            master,
            asked,
            stood: BTreeMap::new(),
            vaults: Vec::new(),
        })
    }

    /// What `asks` asks.
    fn objective(&self, asks: &QuestRow) -> Objective {
        if let Some(swarm) = &asks.swarm {
            return Objective::Swarm(Swarm {
                quest: asks.quest.clone(),
                mob: swarm.mob.trim_start_matches("npc/").to_owned(),
                kills: swarm.kills,
                live: swarm.live,
                call: swarm.call,
            });
        }
        let boss = asks.kill.clone().unwrap_or_default();
        let content = self.content();
        let kind = content.data.by_prefab(&boss);
        Objective::Kill {
            name: kind.map_or_else(String::new, |kind| content.mob_name(kind, true)),
            boss,
            adds: Vec::new(),
            born: None,
        }
    }

    /// The players in the dungeon woken at `origin`, whom its run pays: all in its box, whoever
    /// fought (seen: the 48 bosses' chests named them all and nobody else).
    fn five_star_players(&self, origin: [i32; 3]) -> Vec<SessionId> {
        let Some(run) = self.runs.five_stars.get(&origin) else {
            return Vec::new();
        };
        let players = self.sim.players.iter();
        let inside = players.filter(|(_, player)| run.holds(player.position.to_array()));
        inside.map(|(&session, _)| session).collect()
    }

    /// The console of the run at `origin` comes up where it may be used and none stands.
    fn raise_console(&mut self, origin: [i32; 3]) -> Vec<Outgoing> {
        let run = self.runs.five_stars.get(&origin);
        let Some(run) = run.filter(|run| run.waits() && run.console.is_none()) else {
            return Vec::new();
        };
        let ((at, _), land) = (run.console_at, run.master.land);
        let console = self.five_star_prop(origin, land, Part::Console, stand(at));
        if let Some(run) = self.runs.five_stars.get_mut(&origin) {
            run.console = Some(console);
        }
        self.portal_shown(console)
    }

    /// The prop `part` of the dungeon at `origin` comes into being at `at`, telling nobody.
    fn five_star_prop(
        &mut self,
        origin: [i32; 3],
        land: Biome,
        part: Part,
        at: [f32; 3],
    ) -> EntityId {
        let id = self.sim.ids.next();
        let entry = RunProp {
            prop: Prop::FiveStar(land, part),
            run: RunKey::Dungeon(origin),
            partner: None,
        };
        self.spawn_prop(id, entry, at);
        id
    }

    /// The prop `id` goes.
    fn five_star_gone(&mut self, id: EntityId) -> Vec<Outgoing> {
        self.runs.vaults.remove(&id);
        let Some(position) = self.sim.remove_prop(id) else {
            return Vec::new();
        };
        let gone = WorldEvent::PropRemoved {
            entity: id,
            position,
        };
        self.to_all(&gone)
    }

    /// The quest the console `prop` starts, which the client looks up at its use.
    pub(crate) fn console_quest(&self, prop: EntityId) -> Option<EntityId> {
        let mut runs = self.runs.five_stars.values();
        runs.find(|run| run.console == Some(prop))
            .map(|run| run.master.quest)
    }

    /// The Loot key or an interaction of the player of `session`: the console `named`, or without
    /// one any, within the dungeons' `interact_reach` starts the next wave.
    pub(crate) fn use_console(
        &mut self,
        session: SessionId,
        named: Option<EntityId>,
        now: Instant,
    ) -> Option<Vec<Outgoing>> {
        let reach = self.content().data.tuning().dungeons.interact_reach;
        let at = self.sim.players.get(&session)?.position.to_array();
        let mut runs = self.runs.five_stars.iter();
        let (&origin, _) = runs.find(|(_, run)| {
            let named = |console: EntityId| named.is_none_or(|named| named == console);
            run.console.is_some_and(named)
                && crate::mobs::distance(at, stand(run.console_at.0)) <= reach
        })?;
        Some(self.begin_wave(origin, now))
    }

    /// A hit on the prop `prop` of the dungeon at `origin`: a console's starts the next wave.
    pub(crate) fn strike_console(
        &mut self,
        origin: [i32; 3],
        prop: EntityId,
        now: Instant,
    ) -> Vec<Outgoing> {
        let run = self.runs.five_stars.get(&origin);
        if run.is_some_and(|run| run.console == Some(prop)) {
            self.begin_wave(origin, now)
        } else {
            Vec::new()
        }
    }

    /// The next wave of the run at `origin` begins: its console goes, its quests wake and its
    /// creatures come. A swarm waits for its skull's use.
    fn begin_wave(&mut self, origin: [i32; 3], now: Instant) -> Vec<Outgoing> {
        let reach = self.content().data.tuning().dungeons.skull_reach;
        let run = self.runs.five_stars.get_mut(&origin);
        let Some(run) = run.filter(|run| run.waits()) else {
            return Vec::new();
        };
        let console = run.console.take();
        let wave = run.master.wave + 1;
        let boss = run.row.bosses.holds(wave);
        run.master.wave = wave;
        run.master.phase = Phase::Wave(now, Duration::from_secs(run.row.wave_s));
        run.master.done.clear();
        run.master.active.clear();
        let mut skulls = Vec::new();
        let (tags, dark) = (run.tags(wave, true), run.row.dark_at(wave, true));
        for asked in run.asked.iter_mut().filter(|asked| asked.boss() == boss) {
            asked.rests(false);
            run.master.active.push(asked.quest.quest);
            if let Objective::Swarm(swarm) = &asked.quest.objective {
                let own = Skulls {
                    tags: tags.clone(),
                    dark: Some(dark),
                    swarm: Some(swarm.clone()),
                    ..Skulls::of_spot(asked.quest.name.clone(), Vec::new(), reach)
                };
                skulls.push((asked.quest.at, asked.quest.quest, Arc::new(own)));
            }
        }
        let (land, level) = (run.master.land, run.level);
        debug!(world = %self.id(), wave, boss, "a five-star wave");
        let mut events = Vec::new();
        if let Some(console) = console {
            events.extend(self.five_star_gone(console));
        }
        for (at, quest, skulls) in skulls {
            let prop = self.five_star_prop(origin, land, Part::Skull, stand(at));
            let totem = Totem {
                at,
                yaw: 0.0,
                boss: false,
                prop,
                quest,
                wave: None,
                skulls,
                level,
            };
            if let Some(run) = self.runs.runs.get_mut(&origin) {
                run.totems.push(totem);
            }
            events.extend(self.portal_shown(prop));
        }
        events.extend(self.bear_quarries(origin, now));
        events.extend(self.quests_turned(origin, |asked| asked.open()));
        events.extend(self.master_told(origin, MasterChange::Wave));
        events
    }

    /// The creatures that the wave of the run at `origin` asks and that are not born yet come,
    /// within the world's `max_mobs`; one without room comes at a later look.
    fn bear_quarries(&mut self, origin: [i32; 3], now: Instant) -> Vec<Outgoing> {
        let Some(run) = self.runs.five_stars.get(&origin) else {
            return Vec::new();
        };
        if !matches!(run.master.phase, Phase::Wave(..)) {
            return Vec::new();
        }
        let (wave, level) = (run.master.wave, run.level);
        let (tags, dark) = (run.tags(wave, false), run.row.dark_at(wave, false));
        let due = run.asked.iter().enumerate();
        let due = due.filter(|(_, asked)| asked.open() && asked.target.is_none());
        let due: Vec<(usize, [i32; 3], String, bool)> = due
            .filter_map(|(index, asked)| match &asked.quest.objective {
                Objective::Kill { boss, .. } => {
                    Some((index, asked.quest.at, boss.clone(), asked.boss()))
                }
                _ => None,
            })
            .collect();
        let content = Arc::clone(self.content());
        let mut events = Vec::new();
        for (index, at, prefab, boss) in due {
            let Some(kind) = content.data.by_prefab(&prefab) else {
                continue;
            };
            if self.sim.mobs_held(false) >= content.data.tuning().world.max_mobs {
                debug!(world = %self.id(), ?at, "a five-star creature finds no room yet");
                break;
            }
            let role = if boss {
                MobRole::DungeonBoss
            } else {
                MobRole::MiniBoss
            };
            let mut seed = (content.mob_seed(kind, level, role)).with_dark(&content.data, dark);
            for tag in &tags {
                if !seed.tags.contains(tag) {
                    seed.tags.push(tag.clone());
                }
            }
            let seed = content.data.spawn_layers().boss_affixed(seed, level);
            let view = self.born(&seed, stand(at), at, 0.0, now);
            let entity = view.entity;
            if boss && let Some(mind) = self.sim.ents.brain.get_mut(&entity) {
                mind.boss_of = Some(KitClass::FiveStar);
            }
            if let Some(run) = self.runs.runs.get_mut(&origin) {
                run.mobs.push(entity);
            }
            let activate = now + crate::dungeon_runs::ACTIVATE_AFTER;
            self.runs.activations.push((activate, entity, false));
            if let Some(run) = self.runs.five_stars.get_mut(&origin) {
                let asked = &mut run.asked[index];
                asked.target = Some(entity);
                if let Objective::Kill { born, .. } = &mut asked.quest.objective {
                    *born = Some(Born {
                        boss: entity,
                        adds: Vec::new(),
                    });
                }
            }
            events.extend(self.birth_told(&view, now));
        }
        events
    }

    /// The quests of the run at `origin` that `which` takes, told as they are now to those who hold
    /// them.
    fn quests_turned(&self, origin: [i32; 3], which: impl Fn(&Asked) -> bool) -> Vec<Outgoing> {
        let run = self.runs.five_stars.get(&origin);
        let asked = run.into_iter().flat_map(|run| &run.asked);
        let turned = asked.filter(|asked| which(asked)).flat_map(|asked| {
            let event = WorldEvent::KillQuestTurned(Box::new(asked.quest.clone()));
            self.column_told(asked.quest.at, &event)
        });
        turned.collect()
    }

    /// `change` of the run at `origin`, to the service of every player and the quest of those who
    /// hold it.
    fn master_told(&self, origin: [i32; 3], change: MasterChange) -> Vec<Outgoing> {
        let Some(run) = self.runs.five_stars.get(&origin) else {
            return Vec::new();
        };
        let master = Box::new(run.master.clone());
        let mut events = Vec::new();
        if !matches!(change, MasterChange::Done(..)) {
            let turned = WorldEvent::MasterQuestTurned(master.clone());
            events.extend(self.column_told(run.master.at, &turned));
        }
        events.extend(self.to_all(&WorldEvent::MasterQuestChanged { master, change }));
        events
    }

    /// The run of the dungeon woken at `origin`, looked at at `now`: its quests done, its wave's
    /// end, its time up, its chests gone.
    pub(crate) fn tick_five_star(&mut self, origin: [i32; 3], now: Instant) -> Vec<Outgoing> {
        let mut events = self.clear_vaults(origin, now);
        let Some(run) = self.runs.five_stars.get(&origin) else {
            return events;
        };
        let done = run.asked.iter().enumerate().filter(|(_, asked)| {
            asked.open()
                && match &asked.quest.objective {
                    Objective::Kill { .. } => {
                        // Its death's own frame goes first.
                        let settles = (self.sim.mob_deaths.iter())
                            .any(|death| Some(death.mob) == asked.target);
                        !settles && self.boss_fell(asked.target, now).is_some()
                    }
                    _ => self.runs.ended.contains(&asked.quest.at),
                }
        });
        let done: Vec<usize> = done.map(|(index, _)| index).collect();
        for index in done {
            events.extend(self.quest_done(origin, index, now));
        }
        let Some(run) = self.runs.five_stars.get(&origin) else {
            return events;
        };
        let up = run.master.phase.until().is_some_and(|until| now >= until);
        let whole = !run.asked.iter().any(Asked::open);
        if matches!(run.master.phase, Phase::Wave(..)) && whole {
            events.extend(self.wave_won(origin, now));
        } else if up {
            events.extend(self.run_over(origin, false, now));
        } else {
            let waited = |asked: &Asked| asked.open() && asked.target.is_none();
            let waited: Vec<EntityId> = (run.asked.iter())
                .filter(|asked| waited(asked))
                .map(|asked| asked.quest.quest)
                .collect();
            events.extend(self.bear_quarries(origin, now));
            events.extend(self.quests_turned(origin, |asked| {
                asked.target.is_some() && waited.contains(&asked.quest.quest)
            }));
        }
        events
    }

    /// Looks at once at the runs whose creatures are among `fallen`, their deaths just settled.
    pub(crate) fn five_star_fallen(&mut self, fallen: &[EntityId], now: Instant) -> Vec<Outgoing> {
        let runs = self.runs.five_stars.iter().filter(|(_, run)| {
            let mut targets = run.asked.iter().filter_map(|asked| asked.target);
            targets.any(|target| fallen.contains(&target))
        });
        let origins: Vec<[i32; 3]> = runs.map(|(&origin, _)| origin).collect();
        let looked = origins
            .into_iter()
            .map(|origin| self.tick_five_star(origin, now));
        looked.flatten().collect()
    }

    /// The bosses' chests of the run at `origin` whose time is up go, one being opened once it is.
    fn clear_vaults(&mut self, origin: [i32; 3], now: Instant) -> Vec<Outgoing> {
        let vaults = &self.runs.vaults;
        let opening = |id: &EntityId| vaults.get(id).is_some_and(crate::locks::Vault::opening);
        let Some(run) = self.runs.five_stars.get_mut(&origin) else {
            return Vec::new();
        };
        let (gone, stay): (Vec<_>, Vec<_>) =
            (run.vaults.drain(..)).partition(|(at, id)| *at <= now && !opening(id));
        run.vaults = stay;
        let gone = gone.into_iter().map(|(_, id)| self.five_star_gone(id));
        gone.flatten().collect()
    }

    /// The quest `index` of the run at `origin` is done: it pays the players there, its chest comes
    /// up, and its end is told.
    fn quest_done(&mut self, origin: [i32; 3], index: usize, now: Instant) -> Vec<Outgoing> {
        let present = self.five_star_players(origin);
        let Some(run) = self.runs.five_stars.get_mut(&origin) else {
            return Vec::new();
        };
        let asked = &mut run.asked[index];
        let boss = asked.boss();
        asked.quest.ended = true;
        asked.target = None;
        let quest = asked.quest.clone();
        let runs_on = matches!(run.master.phase, Phase::Wave(..));
        if runs_on {
            run.master.done.push(quest.quest);
        }
        let (row, land) = (run.row, run.master.land);
        self.runs.ended.remove(&quest.at);
        let (role, cleared, part) = if boss {
            (ChestRole::Large, Cleared::Large, Part::Vault)
        } else {
            (ChestRole::Room, Cleared::Room, Part::Chest)
        };
        let mut events =
            self.five_star_paid(&present, quest.name.as_deref(), (Some(role), cleared));
        let granted = quest.rewards();
        let chest = self.five_star_prop(origin, land, part, granted);
        if boss {
            self.lock_five_star_vault(chest, &row.vault, &present);
            let gone = now + Duration::from_secs(row.vault.lasts_s);
            if let Some(run) = self.runs.five_stars.get_mut(&origin) {
                run.vaults.push((gone, chest));
            }
        }
        events.extend(self.portal_shown(chest));
        debug!(world = %self.id(), at = ?quest.at, "a five-star quest done");
        let done = MasterChange::Done(quest.quest, quest.at, boss);
        let ended = WorldEvent::KillQuestEnded {
            quest: Box::new(quest.clone()),
            granted,
        };
        events.extend(self.column_told(quest.at, &ended));
        // The wave's last goes with the wave's end alone (seen in every wave).
        let last = self.runs.five_stars.get(&origin);
        let last = last.is_some_and(|run| !run.asked.iter().any(Asked::open));
        if runs_on && !last {
            events.extend(self.master_told(origin, done));
        }
        events
    }

    /// `$Quest_Complete` and the experience of `cleared` for each of `present`, for the quest
    /// `name` that leaves a chest of `role`.
    fn five_star_paid(
        &mut self,
        present: &[SessionId],
        name: Option<&str>,
        (role, cleared): (Option<ChestRole>, Cleared),
    ) -> Vec<Outgoing> {
        let zone = ZoneLevel::clamped(i64::from(self.sim.level));
        let per_kill = self.lair_per_kill();
        let mut events = Vec::new();
        for &session in present {
            let Some(player) = self.sim.players.get(&session).map(|player| player.entity) else {
                continue;
            };
            let done = WorldEvent::QuestCompleted {
                player,
                name: name.map(str::to_owned),
                chest: role,
            };
            events.push(Outgoing::new(session, done));
            events.extend((self.sim).clear_experience(session, zone, cleared, per_kill));
        }
        events
    }

    /// The wave of the run at `origin` is won: its quests rest again, and the console comes up for
    /// the next, or the run is won with its last.
    fn wave_won(&mut self, origin: [i32; 3], now: Instant) -> Vec<Outgoing> {
        let present = self.five_star_players(origin);
        let accounts = present.iter().filter_map(|session| {
            let player = self.sim.players.get(session)?;
            Some(player.account)
        });
        let accounts: Vec<AccountId> = accounts.collect();
        let Some(run) = self.runs.five_stars.get_mut(&origin) else {
            return Vec::new();
        };
        let wave = run.master.wave;
        let boss = run.row.bosses.holds(wave);
        if boss {
            for account in accounts {
                run.stood.entry(account).or_default().push(wave);
            }
        }
        let last = matches!(run.row.waves, Waves::Of(waves) if wave >= waves);
        let acts = present
            .iter()
            .map(|&session| (session, crate::Act::FiveStarWave { wave }));
        self.runs.five_star_acts.extend(acts);
        if last {
            return self.run_over(origin, true, now);
        }
        let pause = if boss {
            run.row.boss_pause_s
        } else {
            run.row.pause_s
        };
        run.master.phase = Phase::Pause(now, Duration::from_secs(pause));
        self.quests_rest(origin);
        let mut events = self.raise_console(origin);
        let of_wave = |asked: &Asked| asked.boss() == boss;
        events.extend(self.quests_turned(origin, of_wave));
        events.extend(self.master_told(origin, MasterChange::Pause));
        if let Some(run) = self.runs.five_stars.get_mut(&origin) {
            run.master.active.clear();
            run.master.done.clear();
        }
        events
    }

    /// The quests of the run at `origin` rest until a wave asks them.
    fn quests_rest(&mut self, origin: [i32; 3]) {
        let run = self.runs.five_stars.get_mut(&origin);
        for asked in run.into_iter().flat_map(|run| &mut run.asked) {
            asked.rests(true);
            asked.quest.ended = false;
            asked.target = None;
            if let Objective::Kill { born, .. } = &mut asked.quest.objective {
                *born = None;
            }
        }
    }

    /// The run at `origin` is over for good, `won` or its time up. The players there are paid for
    /// what was won, the creatures its quests still ask go, and a swarm goes on until its dungeon
    /// sleeps (seen: one finished 41 s after its run's end).
    fn run_over(&mut self, origin: [i32; 3], won: bool, now: Instant) -> Vec<Outgoing> {
        let present = self.five_star_players(origin);
        let Some(run) = self.runs.five_stars.get_mut(&origin) else {
            return Vec::new();
        };
        let waves = if won { run.master.wave } else { run.won() };
        let (Phase::Wave(since, lasts) | Phase::Pause(since, lasts)) = run.master.phase else {
            return Vec::new();
        };
        run.master.phase = Phase::Over(since, lasts);
        let console = run.console.take();
        let (mut gone, mut let_go) = (Vec::new(), Vec::new());
        for asked in run.asked.iter_mut().filter(|asked| asked.open()) {
            if let Objective::Kill { born, .. } = &mut asked.quest.objective {
                *born = None;
                gone.extend(asked.target.take());
                asked.rests(true);
                let_go.push(asked.quest.quest);
            }
        }
        let (name, stood) = (run.row.quest.clone(), std::mem::take(&mut run.stood));
        debug!(world = %self.id(), waves, won, "a five-star run is over");
        let mut events = Vec::new();
        // Nothing for a run without a wave won (chosen here: no recording shows one with its
        // players there).
        if waves > 0 {
            events.extend(self.five_star_paid(&present, Some(&name), (None, Cleared::Lair)));
            for &session in &present {
                let Some(player) = self.sim.players.get(&session) else {
                    continue;
                };
                let bosses = stood.get(&player.account).cloned().unwrap_or_default();
                let done = WorldEvent::DungeonCompleted {
                    player: player.entity,
                };
                events.push(Outgoing::new(session, done));
                let act = crate::Act::FiveStarCleared {
                    in_time: won,
                    bosses,
                };
                self.runs.five_star_acts.push((session, act));
            }
        }
        if let Some(console) = console {
            events.extend(self.five_star_gone(console));
        }
        events.extend(self.sim.take_away(gone, now));
        events.extend(self.quests_turned(origin, |asked| let_go.contains(&asked.quest.quest)));
        events.extend(self.master_told(origin, MasterChange::Over));
        self.clear_five_star(origin);
        events.extend(self.to_all(&WorldEvent::DungeonsCleared));
        events
    }

    /// The quests of the runs in the map columns `due`, as they are, with a running swarm after its
    /// own.
    pub(crate) fn five_stars_in(&self, due: impl Fn([i32; 2]) -> bool) -> Vec<WorldEvent> {
        let due = |at: [i32; 3]| due(crate::columns::column_origin(at[0], at[2]));
        let runs = self.runs.five_stars.iter();
        let shown = runs.flat_map(|(&origin, run)| {
            shown(run)
                .into_iter()
                .filter(|(_, at)| due(*at))
                .flat_map(move |(event, _)| {
                    let swarm = match &event {
                        WorldEvent::KillQuestShown(quest) => self.wave_shown(origin, quest.quest),
                        _ => None,
                    };
                    std::iter::once(event).chain(swarm)
                })
        });
        shown.collect()
    }

    /// The runs a player who comes finds in the world quest service.
    pub(crate) fn five_stars_listed(&self) -> Vec<WorldEvent> {
        let runs = self.runs.five_stars.values();
        let listed = runs.map(|run| Box::new(run.master.clone()));
        listed.map(WorldEvent::MasterQuestListed).collect()
    }

    /// Whether the dungeon at `origin` stays awake for its run.
    pub(crate) fn five_star_runs(&self, origin: [i32; 3]) -> bool {
        let run = self.runs.five_stars.get(&origin);
        run.is_some_and(FiveStarRun::runs)
    }

    /// The dungeon at `origin` slept: its console went with it, and the swarms of a run that is
    /// over.
    pub(crate) fn five_star_slept(&mut self, origin: [i32; 3]) -> Vec<Outgoing> {
        let Some(run) = self.runs.five_stars.get_mut(&origin) else {
            return Vec::new();
        };
        run.console = None;
        let over = run.asked.iter().any(Asked::open);
        self.quests_rest(origin);
        if over {
            self.quests_turned(origin, |asked| !asked.boss())
        } else {
            Vec::new()
        }
    }
}

/// What a player who holds its columns is shown of `run`, each with its cell: its own quest, then
/// the others.
fn shown(run: &FiveStarRun) -> Vec<(WorldEvent, [i32; 3])> {
    let master = WorldEvent::MasterQuestShown(Box::new(run.master.clone()));
    let asked = run.asked.iter().map(|asked| {
        let quest = Box::new(asked.quest.clone());
        (WorldEvent::KillQuestShown(quest), asked.quest.at)
    });
    std::iter::once((master, run.master.at))
        .chain(asked)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Uplands' row as the recordings give it: which waves are the boss's, and the Dark of a
    /// creature by its wave, exact in the births of waves 1 to 101.
    #[test]
    fn uplands_waves_as_recorded() {
        let row = FiveStarData::builtin().land(Biome::Giantlands).unwrap();
        let bosses: Vec<u32> = (1..=30).filter(|&wave| row.bosses.holds(wave)).collect();
        assert_eq!(bosses, [2, 3, 5, 7, 11, 13, 17, 19, 23, 29]);
        let dark = |wave, swarm| (row.dark_at(wave, swarm) * 1000.0).round() / 1000.0;
        let swarms = [(1, 1.03), (4, 1.07), (10, 1.13), (30, 1.43), (100, 2.97)];
        assert!(swarms.iter().all(|&(wave, seen)| dark(wave, true) == seen));
        let kills = [(1, 1.08), (2, 1.10), (13, 1.26), (89, 2.88), (101, 3.16)];
        assert!(kills.iter().all(|&(wave, seen)| dark(wave, false) == seen));
        let data = crate::data::Data::builtin();
        for quest in row.room_quests.iter().chain(&row.boss_quests) {
            let mob = quest
                .kill
                .as_ref()
                .or(quest.swarm.as_ref().map(|swarm| &swarm.mob));
            assert!(data.by_prefab(mob.unwrap()).is_some(), "{}", quest.quest);
        }
    }

    /// A land whose run is won with its last wave reads too, and one whose quest asks nothing
    /// doesn't.
    #[test]
    fn rows_of_counted_waves() {
        let counted = FIVE_STAR_YAML
            .replace("waves: endless ", "waves: 1 ")
            .replace("bosses: primes", "bosses: never");
        let data = FiveStarData::parse(&counted).unwrap();
        let row = data.land(Biome::Giantlands).unwrap();
        assert_eq!((row.waves, row.bosses.begun(100)), (Waves::Of(1), 0));
        let empty = FIVE_STAR_YAML.replace("kill: npc/giantlands/boot_radiant", "");
        assert!(FiveStarData::parse(&empty).is_err());
    }
}
