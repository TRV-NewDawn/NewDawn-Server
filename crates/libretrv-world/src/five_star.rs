//! The five-star dungeons (data/five_star.yaml): a console starts waves, each over once all its
//! quests are done and lost once its time is up. The Uplands' ordinary wave has a quest in each of
//! the run's rooms and a boss's wave the boss alone. Between two waves the console waits to be used
//! again. Uber 12's and Geode Topside's have one wave, their bosses beside its rooms.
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
use crate::kill_quests::{
    ASSAULT_TAG, Born, DUNGEON_TAG, KillQuest, Objective, QuestRole, REWARDS, SWARM_TAG,
};
use crate::mobs::MobRole;
use crate::skulls::{Skulls, Totem, Wave};
use crate::world_quests::Swarm;
use crate::worldgen::mix;
use crate::worlds::{Biome, ZoneLevel};
use libretrv_store::AccountId;

pub(crate) const FIVE_STAR_YAML: &str = include_str!("../../../data/five_star.yaml");

/// The tag every creature of a five-star dungeon is born with (seen, beside [`DUNGEON_TAG`]).
pub const FIVE_STAR_TAG: &str = "5star_npc";

/// The name of a kind of five-star dungeon, its key in data/five_star.yaml.
pub type Kind = &'static str;

/// data/five_star.yaml.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FiveStarData {
    pub kinds: BTreeMap<String, FiveStarRow>,
}

/// A kind of five-star dungeon (the file's comments say what each key is).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FiveStarRow {
    pub shares: BTreeMap<Biome, BTreeMap<u8, f64>>,
    pub kits: BTreeMap<String, KitRow>,
    #[serde(default)]
    pub residents: BTreeMap<String, f64>,
    #[serde(default)]
    pub plug_y: Option<i32>,
    #[serde(default)]
    pub lowest_y: Option<i32>,
    pub reward: String,
    /// The master quest's lines: while a wave runs, before the first, and between two.
    pub texts: [String; 3],
    pub console: String,
    pub skull: String,
    pub chest: String,
    #[serde(default)]
    pub boss_chest: Option<String>,
    #[serde(default)]
    pub vault: Option<VaultRow>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub waves: Waves,
    pub bosses: BossWaves,
    pub wave_s: u64,
    #[serde(default)]
    pub pause_s: u64,
    #[serde(default)]
    pub boss_pause_s: u64,
    pub rooms: usize,
    pub room_quests: Vec<QuestRow>,
    pub boss_quests: Vec<Vec<QuestRow>>,
    #[serde(default)]
    pub portals: bool,
    pub dark: DarkRow,
}

/// A kit of a kind: how often it is drawn, and the quest its run is.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KitRow {
    pub weight: f64,
    pub quest: String,
    #[serde(default)]
    pub residents: Option<usize>,
    /// Its waves' seconds, where they are not its kind's.
    #[serde(default)]
    pub wave_s: Option<u64>,
}

/// The locked chest.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultRow {
    pub left_by: LeftBy,
    pub chest: String,
    pub keys: Vec<KeyRow>,
    /// Without it, it stays as any chest does.
    #[serde(default)]
    pub lasts_s: Option<u64>,
}

/// What leaves the locked chest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeftBy {
    /// Each boss, in place of its small one.
    Boss,
    /// The run, once won, where its console stood.
    Run,
}

/// A key of the locked chest and the item it opens it to.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyRow {
    pub key: String,
    pub loot: String,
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

/// Which waves are the bosses'.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BossWaves {
    Primes,
    Never,
    /// None is theirs alone: every wave asks them beside its rooms.
    Beside,
}

impl BossWaves {
    /// Whether the wave `wave` (from 1) is the boss's.
    #[must_use]
    pub fn holds(self, wave: u32) -> bool {
        let prime = |n: u32| n > 1 && (2..=n.isqrt()).all(|d| !n.is_multiple_of(d));
        self == Self::Primes && prime(wave)
    }

    /// Whether the wave `wave` asks a boss's quest (`boss`) or a room's.
    #[must_use]
    pub fn asks(self, wave: u32, boss: bool) -> bool {
        self == Self::Beside || self.holds(wave) == boss
    }

    /// How many of the waves up to `wave` are.
    #[must_use]
    pub fn begun(self, wave: u32) -> usize {
        (1..=wave).filter(|&wave| self.holds(wave)).count()
    }
}

/// A quest a room or the boss's place may ask: a swarm, an assault or one creature.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestRow {
    pub quest: String,
    pub weight: f64,
    #[serde(default)]
    pub swarm: Option<SwarmRow>,
    /// An assault's waves, each its creatures.
    #[serde(default)]
    pub assault: Vec<Vec<String>>,
    #[serde(default)]
    pub kill: Option<String>,
    /// The creatures `kill` calls once it fights.
    #[serde(default)]
    pub adds: Vec<String>,
}

impl QuestRow {
    /// Whether it asks one thing.
    fn asks_one(&self) -> bool {
        let assault = !self.assault.is_empty() && self.assault.iter().all(|w| !w.is_empty());
        let asks = [self.swarm.is_some(), self.kill.is_some(), assault];
        asks.iter().filter(|&&asks| asks).count() == 1
    }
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
    pub assault: f64,
    pub kill: f64,
    #[serde(default)]
    pub steps: Vec<f64>,
    #[serde(default)]
    pub tag: String,
}

impl FiveStarData {
    /// The data file trvd started with ([`crate::start_data`]).
    #[must_use]
    pub fn builtin() -> &'static Self {
        static BUILTIN: LazyLock<FiveStarData> = LazyLock::new(|| {
            let text = crate::start_data::text("five_star.yaml", FIVE_STAR_YAML);
            FiveStarData::parse(text).expect("data/five_star.yaml")
        });
        &BUILTIN
    }

    /// The data of `text`; a quest that asks nothing or two things, a share or weight out of range,
    /// or a run without waves refuses it.
    pub fn parse(text: &str) -> Result<Self, String> {
        let data: Self = serde_norway::from_str(text).map_err(|error| error.to_string())?;
        for (kind, row) in &data.kinds {
            let refused = |why: &str| Err(format!("{kind}: {why}"));
            if !row.quests().all(QuestRow::asks_one) {
                return refused("a quest asks a swarm, an assault or a kill");
            }
            let mut shares = row.shares.values().flat_map(BTreeMap::values);
            if !shares.all(|share| (0.0..=1.0).contains(share)) {
                return refused("a share is from 0 to 1");
            }
            let weights = |quests: &Vec<QuestRow>| quests.iter().map(|q| q.weight).sum::<f64>();
            let mut pools = row.boss_quests.iter().chain([&row.room_quests]);
            if row.boss_quests.is_empty() || !pools.all(|pool| weights(pool) > 0.0) {
                return refused("its rooms and its bosses need a quest to draw");
            }
            if row.waves == Waves::Of(0) || row.rooms == 0 || row.wave_s == 0 {
                return refused("a run has waves, rooms and time");
            }
            if row.vault.is_some() && row.boss_chest.is_some() {
                return refused("a boss leaves the locked chest or its own");
            }
            let shared = |(land, levels): (&Biome, &BTreeMap<u8, f64>)| {
                let kinds = || data.kinds.values().filter_map(|row| row.shares.get(land));
                let sum = |level| kinds().filter_map(|own| own.get(level)).sum::<f64>();
                levels.keys().all(|level| sum(level) <= 1.0)
            };
            if !row.shares.iter().all(shared) {
                return refused("a land's kinds share more than its large sites");
            }
            let mut others = data.kinds.iter().filter(|(other, _)| *other != kind);
            if others.any(|(_, other)| other.kits.keys().any(|kit| row.kits.contains_key(kit))) {
                return refused("a kit is of one kind");
            }
        }
        Ok(data)
    }

    /// The prefabs its rows name but for its creatures, which mobs.yaml lists.
    pub(crate) fn prefabs(&self) -> impl Iterator<Item = String> {
        self.kinds.values().flat_map(|row| {
            let props = [&row.console, &row.skull, &row.chest];
            let vault = row.vault.iter().flat_map(|vault| {
                let loot = vault.keys.iter().map(|key| &key.loot);
                std::iter::once(&vault.chest).chain(loot)
            });
            let props = props.into_iter().chain(&row.boss_chest).chain(vault);
            props.cloned()
        })
    }

    /// The row of `kind`.
    #[must_use]
    pub fn kind(&self, kind: &str) -> Option<&FiveStarRow> {
        self.kinds.get(kind)
    }

    /// The kind that the kit `name` is of, and its row.
    #[must_use]
    pub fn of_kit(&self, name: &str) -> Option<(&str, &FiveStarRow)> {
        let mut kinds = self.kinds.iter();
        let (kind, row) = kinds.find(|(_, row)| row.kits.contains_key(name))?;
        Some((kind, row))
    }

    /// The kind that a large site of `biome` holds at zone level `level`, the fraction `unit`
    /// drawn for it among their shares; `None` for an ordinary large dungeon.
    #[must_use]
    pub fn at(&self, biome: Biome, level: ZoneLevel, unit: f64) -> Option<&FiveStarRow> {
        let mut left = unit;
        self.kinds.values().find(|row| {
            left -= row.share(biome, level);
            left < 0.0
        })
    }

    /// What decides where they stand, for the ground's digest.
    pub(crate) fn placing(&self) -> String {
        let rows = self.kinds.iter();
        let rows = rows.map(|(kind, row)| {
            let kits = row.kits.iter().map(|(kit, row)| (kit, row.weight));
            let (plug_y, lowest_y) = (row.plug_y, row.lowest_y);
            (
                kind,
                &row.shares,
                kits.collect::<Vec<_>>(),
                plug_y,
                lowest_y,
            )
        });
        format!("{:?}", rows.collect::<Vec<_>>())
    }
}

impl FiveStarRow {
    /// The kind and row of the five-star dungeon `dungeon`; `None` for any other.
    pub(crate) fn of(dungeon: &PlacedDungeon) -> Option<(Kind, &'static Self)> {
        let five_star = dungeon.class == KitClass::FiveStar;
        five_star.then(|| FiveStarData::builtin().of_kit(&dungeon.kit.name))?
    }

    /// The share of `biome`'s large sites that hold one at zone level `level`.
    #[must_use]
    pub fn share(&self, biome: Biome, level: ZoneLevel) -> f64 {
        let levels = self.shares.get(&biome);
        let share = levels.and_then(|levels| levels.get(&level.get()));
        share.copied().unwrap_or(0.0)
    }

    /// The seconds of a wave in the kit `kit`.
    #[must_use]
    pub fn wave_s(&self, kit: &str) -> u64 {
        let own = self.kits.get(kit).and_then(|kit| kit.wave_s);
        own.unwrap_or(self.wave_s)
    }

    /// Whether `dungeon`'s layout has a console and a place for each of a run's quests.
    pub(crate) fn fits(&self, dungeon: &PlacedDungeon) -> bool {
        let spots = dungeon.spots();
        let rooms = spots.iter().filter(|(spot, _)| *spot == Spot::Quest);
        let places = rooms.count() + usize::from(dungeon.boss_spot().is_some());
        places >= self.boss_quests.len() + self.rooms && dungeon.master_spot().is_some()
    }

    /// The mob spots of `dungeon` that hold a resident, as many as its kit's row says, by the draws
    /// of `unit`; `None` where it doesn't say.
    pub(crate) fn crew(
        &self,
        dungeon: &PlacedDungeon,
        unit: impl Fn([i32; 3]) -> f64,
    ) -> Option<Vec<[i32; 3]>> {
        let count = self.kits.get(&dungeon.kit.name)?.residents?;
        let spots = dungeon.spots().into_iter();
        let mobs = spots.filter(|(spot, _)| *spot == Spot::Enemy);
        let mut mobs: Vec<[i32; 3]> = mobs.map(|(_, at)| at).collect();
        mobs.sort_by(|a, b| unit(*a).total_cmp(&unit(*b)));
        mobs.truncate(count);
        Some(mobs)
    }

    /// The resident the fraction `unit` falls on, by its prefab; `None` where they are the land's.
    pub(crate) fn resident(&self, unit: f64) -> Option<&str> {
        let mut left = unit * self.residents.values().sum::<f64>();
        let mut residents = self.residents.iter();
        let hit = residents.find(|(_, weight)| {
            left -= **weight;
            left < 0.0
        });
        hit.or(self.residents.last_key_value())
            .map(|(mob, _)| mob.as_str())
    }

    /// Every quest it may ask.
    pub fn quests(&self) -> impl Iterator<Item = &QuestRow> {
        self.room_quests
            .iter()
            .chain(self.boss_quests.iter().flatten())
    }

    /// The tags its creatures have beside their quests' in `dungeon`: its own and its zone's.
    pub(crate) fn creature_tags(
        &self,
        ground: &crate::AdventureGround,
        dungeon: &PlacedDungeon,
    ) -> Vec<String> {
        let zone = ground.zone_at(dungeon.origin[0], dungeon.origin[2]);
        let zone = zone.map_or(&[][..], |zone| &ground.recipe().zones[zone].tags);
        let zone = zone.iter().map(|tag| (*tag).to_owned());
        self.tags.iter().cloned().chain(zone).collect()
    }

    /// The prefab of `part`.
    #[must_use]
    pub fn prefab(&self, part: Part) -> &str {
        match part {
            Part::Console => &self.console,
            Part::Skull => &self.skull,
            Part::Chest => &self.chest,
            Part::BossChest => self.boss_chest.as_ref().unwrap_or(&self.chest),
            Part::Vault => self.vault.as_ref().map_or("", |vault| &vault.chest),
        }
    }

    /// What a boss leaves.
    fn boss_part(&self) -> Part {
        match &self.vault {
            Some(vault) if vault.left_by == LeftBy::Boss => Part::Vault,
            _ if self.boss_chest.is_some() => Part::BossChest,
            _ => Part::Chest,
        }
    }

    /// The factor on the level's Dark of a creature born in the wave `wave`, of `base` as its
    /// quest's form has it ([`DarkRow`]).
    #[must_use]
    pub fn dark_at(&self, wave: u32, base: f64) -> f64 {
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
    /// A boss's, where its kind has one of its own that is not locked.
    BossChest,
    /// The locked one.
    Vault,
}

/// What a five-star dungeon's quest has beside a dungeon's ([`KillQuest`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartOf {
    /// The run's own quest, its 0x0C f2.
    pub master: EntityId,
    pub kind: Kind,
    /// Whether it waits for a wave of its own, its 0xC0 f20.
    pub rests: bool,
    /// Whether its end places the dungeon's quest portals.
    pub portals: bool,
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
    pub kind: Kind,
    /// Its name, its 0xC0 f21.
    pub name: String,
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
    /// The seconds of a wave.
    pub wave_s: u64,
    /// Whether it was won, once it is over.
    pub won: bool,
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
    /// The chest it left last, a room's.
    chest: Option<EntityId>,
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
    land: Biome,
    /// Its creatures' tags beside their quest's: its kind's and its zone's (seen on every one).
    tags: Vec<String>,
    console_at: ([i32; 3], f32),
    pub(crate) console: Option<EntityId>,
    master: MasterQuest,
    /// The bosses' quests, then the rooms'.
    asked: Vec<Asked>,
    /// The boss's waves each player stood in the dungeon at the end of, which its run pays.
    stood: BTreeMap<AccountId, Vec<u32>>,
    /// The locked chests that stand for a time, and when each goes.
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

    /// The tags a creature of the wave `wave` is born with, its quest's own, `quest`, first.
    fn tags(&self, wave: u32, quest: &str) -> Vec<String> {
        let steps = 1..=self.row.bosses.begun(wave);
        ([quest].into_iter())
            .chain([DUNGEON_TAG, FIVE_STAR_TAG, "quest"])
            .map(str::to_owned)
            .chain(self.tags.iter().cloned())
            .chain(steps.map(|step| format!("{}{step:02}", self.row.dark.tag)))
            .collect()
    }
}

/// The row of `quests` the fraction `unit` falls on, by their weights.
fn drawn(quests: &'static [QuestRow], unit: f64) -> Option<&'static QuestRow> {
    let mut left = unit * quests.iter().map(|quest| quest.weight).sum::<f64>();
    let hit = quests.iter().find(|quest| {
        left -= quest.weight;
        left < 0.0
    });
    hit.or(quests.last())
}

impl Instance {
    /// The run of the five-star dungeon woken at `origin`, of zone level `level`: told of where it
    /// is new, its console up while it may be used. One whose run was over before its world stopped
    /// has none any more.
    pub(crate) fn stand_five_star(
        &mut self,
        origin: [i32; 3],
        (kind, row): (Kind, &'static FiveStarRow),
        level: u8,
        now: Instant,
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
            let Some(mut run) = self.plan_five_star(&dungeon, (kind, row), level) else {
                warn!(world = %self.id(), kit = %dungeon.kit.name, "a five-star dungeon without a console or a boss's place");
                return events;
            };
            // A world that stopped since knows of a run that is over only that it is.
            if self.runs.cleared.contains(&origin) {
                run.master.phase = Phase::Over(now, Duration::ZERO);
            }
            let asks = |asked: &Asked| (asked.quest.at, asked.quest.name.clone());
            let asked: Vec<_> = run.asked.iter().map(asks).collect();
            let console = run.console_at.0;
            debug!(world = %self.id(), kit = %dungeon.kit.name, ?console, ?asked, "a five-star dungeon's run stands");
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
        (kind, row): (Kind, &'static FiveStarRow),
        level: u8,
    ) -> Option<FiveStarRun> {
        let console_at = dungeon.master_spot()?;
        let ground = self.adventure_ground()?;
        let seed = u64::from(ground.world().seed);
        let unit = |at: [i32; 3], salt: u64| crate::instance::spot_draw(at, mix(seed ^ salt));
        let spots = dungeon.spots();
        let rooms = spots.iter().filter(|(spot, _)| *spot == Spot::Quest);
        let mut rooms: Vec<[i32; 3]> = rooms.map(|&(_, at)| at).collect();
        rooms.sort_by(|a, b| unit(*a, 0x5F01).total_cmp(&unit(*b, 0x5F01)));
        // The bosses stand at the boss's spot first, else in rooms of their own.
        let boss_at = dungeon.boss_spot().map(|(at, _)| at);
        let mut places = boss_at.into_iter().chain(rooms);
        let mut asks = Vec::new();
        let portals = spots.iter();
        let portals = portals.filter(|(spot, _)| matches!(spot, Spot::Completion | Spot::Exit));
        let portals: Vec<_> = portals.copied().collect();
        for pool in &row.boss_quests {
            let at = places.next()?;
            asks.push((at, drawn(pool, unit(at, 0x5F02))?, true));
        }
        for at in places.take(row.rooms) {
            asks.push((at, drawn(&row.room_quests, unit(at, 0x5F03))?, false));
        }
        let (record, region) = (dungeon.record_spot(), dungeon.union_box());
        let quest = self.sim.ids.next();
        let part = PartOf {
            master: quest,
            kind,
            rests: true,
            portals: false,
        };
        let mut asked = Vec::new();
        for (at, asks, boss) in asks {
            let (role, chest, region, portals) = if boss {
                (QuestRole::Boss, row.boss_part(), region, portals.clone())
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
                chest: Prop::FiveStar(kind, chest),
                chest_prefab: None,
                record,
                portals,
                traps: Vec::new(),
                ended: false,
                five_star: Some(PartOf {
                    portals: boss && row.portals,
                    ..part
                }),
            };
            asked.push(Asked {
                quest,
                target: None,
                chest: None,
            });
        }
        let [x, _, z] = dungeon.origin;
        let master = MasterQuest {
            quest,
            kind,
            name: row.kits.get(&dungeon.kit.name)?.quest.clone(),
            at: console_at.0,
            region,
            record,
            hex: ground.layout().cell_at(x as f32 + 0.5, z as f32 + 0.5),
            quests: (asked.iter())
                .map(|asked| (asked.quest.quest, asked.boss()))
                .collect(),
            wave: 0,
            phase: Phase::Idle,
            wave_s: row.wave_s(&dungeon.kit.name),
            won: false,
            active: Vec::new(),
            done: Vec::new(),
            listed: 1,
        };
        Some(FiveStarRun {
            row,
            level,
            land: ground.recipe().zones[ground.zone_at(x, z)?].biome,
            tags: row.creature_tags(&ground, dungeon),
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
        let Some(boss) = asks.kill.clone() else {
            return Objective::Skulls(asks.assault.clone());
        };
        let content = self.content();
        let kind = content.data.by_prefab(&boss);
        Objective::Kill {
            name: kind.map_or_else(String::new, |kind| content.mob_name(kind, true)),
            boss,
            adds: asks.adds.clone(),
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
        let ((at, _), kind) = (run.console_at, run.master.kind);
        let console = self.five_star_prop(origin, kind, Part::Console, stand(at));
        if let Some(run) = self.runs.five_stars.get_mut(&origin) {
            run.console = Some(console);
        }
        self.portal_shown(console)
    }

    /// The prop `part` of the dungeon at `origin` comes into being at `at`, telling nobody.
    fn five_star_prop(
        &mut self,
        origin: [i32; 3],
        kind: Kind,
        part: Part,
        at: [f32; 3],
    ) -> EntityId {
        let id = self.sim.ids.next();
        let entry = RunProp {
            prop: Prop::FiveStar(kind, part),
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
    /// creatures come. A swarm and an assault wait for their skull's use.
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
        run.master.phase = Phase::Wave(now, Duration::from_secs(run.master.wave_s));
        run.master.done.clear();
        run.master.active.clear();
        let mut skulls = Vec::new();
        let [swarm_tags, assault_tags] = [SWARM_TAG, ASSAULT_TAG].map(|tag| run.tags(wave, tag));
        let (row, bosses) = (run.row, run.row.bosses);
        let asked = run.asked.iter_mut();
        for asked in asked.filter(|asked| bosses.asks(wave, asked.boss())) {
            asked.rests(false);
            run.master.active.push(asked.quest.quest);
            let (tags, dark, swarm, waves) = match &asked.quest.objective {
                Objective::Swarm(swarm) => {
                    let swarm = Some(swarm.clone());
                    (&swarm_tags, row.dark.swarm, swarm, Vec::new())
                }
                Objective::Skulls(waves) => {
                    let wave = |mobs: &Vec<String>| Wave {
                        mobs: mobs.clone(),
                        role: MobRole::Wave,
                        loot: Vec::new(),
                        titan: None,
                    };
                    let waves = waves.iter().map(wave).collect();
                    (&assault_tags, row.dark.assault, None, waves)
                }
                _ => continue,
            };
            let own = Skulls {
                tags: tags.clone(),
                dark: Some(row.dark_at(wave, dark)),
                swarm,
                ..Skulls::of_spot(asked.quest.name.clone(), waves, reach)
            };
            skulls.push((asked.quest.at, asked.quest.quest, Arc::new(own)));
        }
        let (kind, level) = (run.master.kind, run.level);
        debug!(world = %self.id(), wave, boss, "a five-star wave");
        let mut events = Vec::new();
        if let Some(console) = console {
            events.extend(self.five_star_gone(console));
        }
        for (at, quest, skulls) in skulls {
            let prop = self.five_star_prop(origin, kind, Part::Skull, stand(at));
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
        let dark = run.row.dark_at(wave, run.row.dark.kill);
        let tags = run.tags(wave, "killquest");
        let due = run.asked.iter().enumerate();
        let due = due.filter(|(_, asked)| asked.open() && asked.target.is_none());
        let due: Vec<_> = due
            .filter_map(|(index, asked)| match &asked.quest.objective {
                Objective::Kill { boss, adds, .. } => {
                    let (boss, adds) = (boss.clone(), adds.clone());
                    Some((index, asked.quest.at, (boss, adds), asked.boss()))
                }
                _ => None,
            })
            .collect();
        let content = Arc::clone(self.content());
        let mut events = Vec::new();
        for (index, at, (prefab, adds), boss) in due {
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
            if let Some(mind) = self.sim.ents.brain.get_mut(&entity) {
                mind.boss_of = boss.then_some(KitClass::FiveStar);
                let adds = crate::kill_quests::seeds_of(&content, &adds, level, boss);
                mind.adds = (!adds.is_empty()).then_some((adds, None));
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

    /// The creature `boss` of the run at `origin` called `adds`, which its quest names.
    pub(crate) fn five_star_adds(&mut self, origin: [i32; 3], boss: EntityId, adds: &[EntityId]) {
        let run = self.runs.five_stars.get_mut(&origin);
        for asked in run.into_iter().flat_map(|run| &mut run.asked) {
            if let Objective::Kill { born, .. } = &mut asked.quest.objective
                && let Some(born) = born.as_mut().filter(|born| born.boss == boss)
            {
                born.adds = adds.to_vec();
            }
        }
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
        let (row, kind) = (run.row, run.master.kind);
        // The run's last wave: its end tells nothing of its last quest.
        let ends = matches!(row.waves, Waves::Of(waves) if run.master.wave >= waves);
        self.runs.ended.remove(&quest.at);
        let part = match quest.chest {
            Prop::FiveStar(_, part) => part,
            _ => Part::Chest,
        };
        let (role, cleared) = if boss {
            (ChestRole::Large, Cleared::Large)
        } else {
            (ChestRole::Room, Cleared::Room)
        };
        let mut events = self.five_star_paid(&present, quest.name.as_deref(), (role, cleared));
        if quest.five_star.is_some_and(|part| part.portals) {
            events.extend(self.stand_quest_portals(origin));
        }
        let granted = quest.rewards();
        let chest = self.five_star_prop(origin, kind, part, granted);
        if let Some(vault) = row.vault.as_ref().filter(|_| part == Part::Vault) {
            self.lock_five_star(origin, chest, vault, &present, now);
        } else if let Some(run) = self.runs.five_stars.get_mut(&origin)
            && let Some(old) = run.asked[index].chest.replace(chest)
        {
            // One nobody broke since the room's last wave makes way, or they would pile up (chosen
            // here: the recorded ones were all broken at once).
            events.extend(self.five_star_gone(old));
        }
        events.extend(self.portal_shown(chest));
        debug!(world = %self.id(), at = ?quest.at, "a five-star quest done");
        let done = MasterChange::Done(quest.quest, quest.at, boss);
        let ended = WorldEvent::KillQuestEnded {
            quest: Box::new(quest.clone()),
            granted,
        };
        events.extend(self.column_told(quest.at, &ended));
        // A wave's last goes with the wave's end alone, but for the run's last (seen in every one).
        let last = self.runs.five_stars.get(&origin);
        let last = last.is_some_and(|run| !run.asked.iter().any(Asked::open));
        if runs_on && (!last || ends) {
            events.extend(self.master_told(origin, done));
        }
        events
    }

    /// The locked chest `chest` of the run at `origin`, for those of `present`, which goes when its
    /// row says.
    fn lock_five_star(
        &mut self,
        origin: [i32; 3],
        chest: EntityId,
        row: &VaultRow,
        present: &[SessionId],
        now: Instant,
    ) {
        self.lock_five_star_vault(chest, row, present);
        if let Some(lasts) = row.lasts_s
            && let Some(run) = self.runs.five_stars.get_mut(&origin)
        {
            run.vaults.push((now + Duration::from_secs(lasts), chest));
        }
    }

    /// `$Quest_Complete` and the experience of `cleared` for each of `present`, for the quest
    /// `name` of `role`.
    fn five_star_paid(
        &mut self,
        present: &[SessionId],
        name: Option<&str>,
        (role, cleared): (ChestRole, Cleared),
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
                chest: Some(role),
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
        let bosses = run.row.bosses;
        self.quests_rest(origin);
        let mut events = self.raise_console(origin);
        let of_wave = |asked: &Asked| bosses.asks(wave, asked.boss());
        events.extend(self.quests_turned(origin, of_wave));
        events.extend(self.master_told(origin, MasterChange::Pause));
        if let Some(run) = self.runs.five_stars.get_mut(&origin) {
            run.master.active.clear();
            run.master.done.clear();
        }
        events
    }

    /// The quests of the run at `origin` rest until a wave asks them; those of a run won stay done.
    fn quests_rest(&mut self, origin: [i32; 3]) {
        let run = self.runs.five_stars.get_mut(&origin);
        let run = run.filter(|run| !run.master.won);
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
        run.master.won = won;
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
        let (name, stood) = (run.master.name.clone(), std::mem::take(&mut run.stood));
        let (row, kind, at) = (run.row, run.master.kind, run.master.at);
        let (land, level) = (run.land, run.level);
        debug!(world = %self.id(), waves, won, "a five-star run is over");
        let mut events = Vec::new();
        // Nothing for a run without a wave won (chosen here: no recording shows one with its
        // players there).
        if waves > 0 {
            events.extend(self.five_star_paid(
                &present,
                Some(&name),
                (ChestRole::FiveStar, Cleared::Lair),
            ));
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
                    kind,
                    land,
                    level,
                    in_time: won,
                    bosses,
                };
                self.runs.five_star_acts.push((session, act));
            }
        }
        if let Some(console) = console {
            events.extend(self.five_star_gone(console));
        }
        let vault = row.vault.as_ref();
        if let Some(row) = vault.filter(|vault| won && vault.left_by == LeftBy::Run) {
            let [x, y, z] = at.map(|v| v as f32);
            let [dx, dy, dz] = REWARDS;
            let left = [x + dx, y + dy, z + dz];
            let vault = self.five_star_prop(origin, kind, Part::Vault, left);
            self.lock_five_star(origin, vault, row, &present, now);
            events.extend(self.portal_shown(vault));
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
        let row = FiveStarData::builtin().kind("uplands").unwrap();
        let bosses: Vec<u32> = (1..=30).filter(|&wave| row.bosses.holds(wave)).collect();
        assert_eq!(bosses, [2, 3, 5, 7, 11, 13, 17, 19, 23, 29]);
        let dark = |wave, base| (row.dark_at(wave, base) * 1000.0).round() / 1000.0;
        let swarms = [(1, 1.03), (4, 1.07), (10, 1.13), (30, 1.43), (100, 2.97)];
        let swarm = |&(wave, seen): &(u32, f64)| dark(wave, row.dark.swarm) == seen;
        assert!(swarms.iter().all(swarm));
        let kills = [(1, 1.08), (2, 1.10), (13, 1.26), (89, 2.88), (101, 3.16)];
        let kill = |&(wave, seen): &(u32, f64)| dark(wave, row.dark.kill) == seen;
        assert!(kills.iter().all(kill));
    }

    /// Uber 12's as the recordings give it: one wave that asks two bosses beside three rooms, an
    /// assault of 15 creatures in four waves, and the strength of its creatures over their level's,
    /// in health, damage and Dark, exact in every birth without a power that changes it.
    #[test]
    fn depths_as_recorded() {
        let row = FiveStarData::builtin().kind("depths").unwrap();
        assert_eq!((row.waves, row.wave_s), (Waves::Of(1), 300));
        assert!(row.bosses.asks(1, true) && row.bosses.asks(1, false));
        assert_eq!((row.rooms, row.boss_quests.len()), (3, 2));
        let assaults = row.room_quests.iter().filter(|q| !q.assault.is_empty());
        let waves: Vec<Vec<usize>> = assaults
            .map(|quest| quest.assault.iter().map(Vec::len).collect())
            .collect();
        assert_eq!(waves, [[2, 3, 4, 6], [3, 3, 3, 6]]);
        let dark = [row.dark.swarm, row.dark.assault, row.dark.kill];
        assert_eq!(dark.map(|base| row.dark_at(1, base)), [1.03, 1.06, 1.08]);
        let data = crate::data::Data::builtin();
        let strength = |prefab: &str, role| {
            // A host's own row, a shooter's, would come after the prefab's.
            let host = libretrv_content::tables::Behaviour {
                class: "shooterBasic".into(),
                ..libretrv_content::tables::Behaviour::DEFAULT
            };
            let prefab = libretrv_content::tables::Prefab {
                path: prefab.into(),
                behaviour: Some(host),
                ..Default::default()
            };
            let stats = crate::mobs::TierStats::of(data, 15, role, Some(&prefab));
            let hits = f64::from(stats.stats.stat(crate::combat::OUTGOING_DAMAGE));
            [stats.max_health / 1e8, hits / 22_000.0].map(|v| (v * 1000.0).round() / 1000.0)
        };
        let tail = "npc/depths/biped_tail_depths_air";
        let boss = format!("{tail}_boss");
        assert_eq!(strength(&boss, MobRole::DungeonBoss), [4.8, 0.95]);
        assert_eq!(strength(tail, MobRole::MiniBoss), [2.8, 0.85]);
        assert_eq!(strength(tail, MobRole::Wave), [1.0, 0.5]);
    }

    /// Geode Topside's as the recordings give it: its own time in two of its kits, a boss's own
    /// chest and none that is locked, and at Uber 12 the depths' beside it.
    #[test]
    fn topside_as_recorded() {
        let five_stars = FiveStarData::builtin();
        let row = five_stars.kind("topside").unwrap();
        assert_eq!((row.waves, row.rooms, row.kits.len()), (Waves::Of(1), 3, 9));
        let times = ["flower", "biodomes", "ancientsrest"];
        let times = times.map(|kit| row.wave_s(&format!("geode/dungeon_fivestar/{kit}")));
        assert_eq!(times, [180, 200, 210]);
        assert_eq!(
            (row.boss_part(), row.vault.is_none()),
            (Part::BossChest, true)
        );
        let assaults = row.room_quests.iter().filter(|q| !q.assault.is_empty());
        let sizes = assaults.map(|quest| quest.assault.iter().map(Vec::len).collect());
        assert_eq!(sizes.collect::<Vec<Vec<usize>>>(), [[3, 4], [3, 4]]);
        let depths = five_stars.kind("depths").unwrap();
        let shares = |level| {
            let level = ZoneLevel::new(level).unwrap();
            [row, depths].map(|row| row.share(Biome::VugHollow, level))
        };
        assert_eq!(shares(10), [0.0, 0.0]);
        assert_eq!(shares(14), [0.67, 0.0]);
        assert_eq!(shares(15), [0.30, 0.51]);
        let drawn = |unit| {
            let level = ZoneLevel::new(15).unwrap();
            let drawn = five_stars.at(Biome::VugHollow, level, unit)?;
            Some(std::ptr::eq(drawn, depths))
        };
        let units = [0.0, 0.5, 0.52, 0.80, 0.82, 0.99].map(drawn);
        let (deep, own) = (Some(true), Some(false));
        assert_eq!(units, [deep, deep, own, own, None, None]);
    }

    /// Every creature the rows ask is in the roster, and a kind takes each land's level alone.
    #[test]
    fn creatures_and_lands() {
        let (five_stars, data) = (FiveStarData::builtin(), crate::data::Data::builtin());
        for quest in five_stars.kinds.values().flat_map(FiveStarRow::quests) {
            let swarm = quest.swarm.iter().map(|swarm| &swarm.mob);
            let mut mobs = swarm
                .chain(quest.kill.iter().chain(&quest.adds))
                .chain(quest.assault.iter().flatten());
            assert!(
                mobs.all(|mob| data.by_prefab(mob).is_some()),
                "{}",
                quest.quest
            );
        }
        let residents = (five_stars.kinds.values()).flat_map(|row| row.residents.keys());
        assert!(residents.clone().count() >= 18);
        assert!((residents.clone()).all(|mob| data.by_prefab(mob).is_some()));
        for level in 0..=15 {
            let level = ZoneLevel::new(level).unwrap();
            let kinds = five_stars.kinds.values();
            let shared = kinds.filter(|row| row.share(Biome::Giantlands, level) > 0.0);
            assert!(shared.count() <= 1, "two kinds in the Uplands at {level:?}");
        }
    }

    /// A row whose quest asks nothing, a kit of two kinds and shares over the whole refuse the file.
    #[test]
    fn rows_refused() {
        let empty = FIVE_STAR_YAML.replace("kill: npc/giantlands/boot_radiant", "");
        assert!(FiveStarData::parse(&empty).is_err());
        let twice = FIVE_STAR_YAML.replace("kraken_zephyr:", "fivestar_spacecraft:");
        assert!(FiveStarData::parse(&twice).is_err());
        let whole = FIVE_STAR_YAML.replace("15: 0.30}", "15: 0.50}");
        assert!(FiveStarData::parse(&whole).is_err());
    }
}
