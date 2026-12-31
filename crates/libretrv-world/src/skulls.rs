//! The Cursed Skulls of a Shadow Tower run's rooms (wiki ST).

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tracing::{debug, info, warn};

use crate::content::WorldContent;
use crate::dungeon_runs::{ChestRole, Prop, Run, RunProp, stand};
use crate::dungeons::{KitClass, PlacedDungeon, Spot};
use crate::events::{EntityId, Outgoing, SessionId, WorldEvent};
use crate::geom::BlockPos;
use crate::instance::{Cleared, Instance, spot_draw as draw};
use crate::loot_tags::Roll;
use crate::mobs::{MobRole, MobSeed};
use crate::pads::RoomRun;
use crate::tower::{Difficulty, FloorQuest, RoomKind, TowerData};
use crate::worlds::Biome;

/// The salts of an adventure dungeon spot's draws of its skulls and of their quest.
const SKULLS_DRAW: u64 = 0x5c11;
const SKULL_QUEST_DRAW: u64 = 0x3a0b_0000;

/// How long after a Pinnacle's dead player was taken to its room's arrival it lives again.
pub const RAISE_AFTER: Duration = Duration::from_millis(100);

/// A wave: its mobs' prefabs, one a mob, their role, what each player in its room rolls at the
/// death of one, and a Pinnacle's floor.
#[derive(Debug, Clone, PartialEq)]
pub struct Wave {
    /// The prefabs.
    pub mobs: Vec<String>,
    pub role: MobRole,
    /// The rolls.
    pub loot: Vec<Roll>,
    /// A Pinnacle's: its floor, from 1, whose Titan is its one mob.
    pub titan: Option<usize>,
}

/// A room's Cursed Skulls: the waves at its quest spots and at its boss spot, how
/// far around a totem a wave's mobs stand, and who stands in for a Titan that cannot be born.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Skulls {
    /// A tag 3's waves.
    pub quest: Vec<Wave>,
    /// The tag 4's waves.
    pub boss: Vec<Wave>,
    /// How far around its totem a wave's mobs stand, in blocks.
    pub reach: i32,
    /// Where its quests leave their rewards, from their totems' cells.
    pub rewards: [f32; 3],
    /// The prefab born in a Titan's place when it cannot be: the Dream Monster's.
    pub stand_in: String,
    /// How long after a Pinnacle's last death its wipe comes.
    pub wipe_after: Duration,
    /// A Pinnacle's quest's text and region.
    pub titan_quest: Option<FloorQuest>,
    /// A tag 3's quest's name, its 0xC0 f21 ([`crate::world_quests`]).
    pub quest_name: Option<String>,
    /// The tag 4's quest's name.
    pub boss_name: Option<String>,
    /// The Shadow Colosseum's: its one wave is an invasion ([`crate::invasions`]).
    pub invasion: Option<Arc<crate::worlds::adventure2::Colosseum>>,
    /// The tags its waves' mobs are born with beside their prefabs' (a gem kit's assault's).
    pub tags: Vec<String>,
    /// A gem kit's swarm, which it runs in place of waves ([`crate::kill_quests`]).
    pub swarm: Option<crate::world_quests::Swarm>,
    /// Role of this totem in a multi-room five-star ship encounter, if any.
    pub five_star: Option<FiveStarRole>,
}

/// Role of a totem inside a multi-room five-star dungeon encounter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FiveStarRole {
    /// Central activation skull: striking/using it starts round 1 in the ship's side rooms.
    Activator,
    /// The depths' console ([`crate::depths_run`]).
    DepthsActivator,
    /// The Topside's own.
    TopsideActivator,
    /// A Cursed Skulls totem spawned for an active round (side room or center boss room).
    Round,
}

impl FiveStarRole {
    /// The role of the console of `dungeon`.
    pub(crate) fn activator(dungeon: &PlacedDungeon) -> Self {
        dungeon.site().map_or(Self::Activator, Self::of_site)
    }

    /// The role of the console of `site`.
    fn of_site(site: &crate::depths_run::Site) -> Self {
        if site.topside {
            Self::TopsideActivator
        } else {
            Self::DepthsActivator
        }
    }

    /// Whether it starts a round.
    pub(crate) fn starts(self) -> bool {
        self != Self::Round
    }
}

/// Phase of a multi-room Sundered Uplands five-star encounter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FiveStarPhase {
    /// Waiting for the initial Master Console activation (`round == 0`).
    Idle,
    /// Wave in progress (120-second countdown).
    Active,
    /// Wave cleared; 30-second window to interact with the Master Console for `round + 1`
    /// (and to open the Boss Room's Sunder-Ark Cache on prime waves).
    Intermission,
}

/// What a side room holds, the same for the whole run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FiveStarRoomKind {
    /// 30 [`FIVE_STAR_SWARM_MOB`], 10 at a time, about a `quest_trigger_giantlands`.
    Swarm,
    /// One mini boss.
    MiniBoss,
    /// A depths room's boss or lesser boss, its prefab.
    Depths(&'static str, MobRole),
    /// A depths room's assault ([`Instance::depths_assault`]).
    Assault(usize),
}

/// A mob a five-star wave asks for: the Boss Room's boss or a side room's mini boss.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FiveStarMob {
    pub(crate) entity: EntityId,
    pub(crate) quest: EntityId,
    pub(crate) at: [i32; 3],
    pub(crate) boss: bool,
}

/// Multi-room state of a Sundered Uplands five-star encounter (`fivestar_spacecraft`,
/// `fivestar_miningdrones`).
#[derive(Debug, Clone)]
pub(crate) struct FiveStarRun {
    pub(crate) master_id: EntityId,
    pub(crate) bounds: ([i32; 3], [i32; 3]),
    pub(crate) biome: Biome,
    pub(crate) level: u8,
    /// Master Console room (`MASTER_QUEST` tag 77): where the console spawns before wave 1 and
    /// re-appears during each 30-second intermission.
    pub(crate) master_spot: ([i32; 3], f32),
    /// Main Boss room (`Spot::Boss` tag 4, red star).
    pub(crate) boss_room: ([i32; 3], f32),
    /// Boss prefab fixed for this dungeon run (picked from [`FIVE_STAR_BOSS_PREFABS`]).
    pub(crate) boss_prefab: String,
    /// Fixed 5 active side rooms (`Spot::Quest` tag 3) and their fixed objective types.
    pub(crate) rooms: Vec<([i32; 3], FiveStarRoomKind)>,
    /// The depths' or the Topside's it is ([`crate::depths_run`]): one round, no waves.
    pub(crate) site: Option<&'static crate::depths_run::Site>,
    pub(crate) phase: FiveStarPhase,
    pub(crate) round: u32,
    pub(crate) phase_started: Option<Instant>,
    /// Active Cursed Skull totems for the current wave.
    pub(crate) active_totems: Vec<EntityId>,
    /// The wave's boss or mini bosses still up.
    pub(crate) active_mobs: Vec<FiveStarMob>,
    /// Keyed Sunder-Ark Cache (`Prop::FiveStarVault`) spawned in the Boss Room during the 30s
    /// intermission after a prime wave.
    pub(crate) boss_vault: Option<EntityId>,
    /// Current round's `(quest_id, shape)` list for the 0xC6 f5 castle HUD.
    pub(crate) round_quests: Vec<(EntityId, i64)>,
    /// Cleared quest IDs in the current round (red X in the castle HUD).
    pub(crate) done_quests: Vec<EntityId>,
}

impl FiveStarRun {
    /// How long a round may take.
    pub(crate) fn limit(&self) -> Duration {
        let site = self.site.map(crate::depths_run::Site::limit);
        site.unwrap_or(FIVE_STAR_ROUND_DURATION)
    }
}

/// Sundered Uplands five-star Boss Room bosses (`prefabs/npc/giantlands/`).
pub(crate) const FIVE_STAR_BOSS_PREFABS: &[&str] = &[
    "npc/giantlands/lobster_giantlands",
    "npc/giantlands/luna_stars",
    "npc/giantlands/dream_monster_ultra",
    "npc/giantlands/dream_monster_ultrafrost",
    "npc/giantlands/dream_monster_ultrafire",
];

/// The creature of every recorded five-star swarm.
const FIVE_STAR_SWARM_MOB: &str = "giantlands/foxspirit_radiantfish";

/// The mini bosses of the recorded side rooms.
const FIVE_STAR_MINI_BOSSES: [&str; 2] = [
    "npc/giantlands/boot_radiant",
    "npc/giantlands/pentapod_radiant",
];

/// How often a side room is a swarm: 14 of the 20 rooms recorded.
const FIVE_STAR_SWARM_CHANCE: f64 = 0.7;

/// Time limit for each active five-star wave (2 minutes).
pub(crate) const FIVE_STAR_ROUND_DURATION: Duration = Duration::from_secs(120);

/// Intermission window after clearing a wave to press the Master Console for the next wave
/// (and to open the Boss Room's keyed Sunder-Ark Cache on prime waves): 30 seconds.
pub(crate) const FIVE_STAR_INTERMISSION: Duration = Duration::from_secs(30);

/// Picks the fixed 5 active side rooms (with their fixed objective types) and fixed Boss Room
/// boss for a five-star run woken at `origin`.
pub(crate) fn plan_five_star_run(
    origin: [i32; 3],
    all_rooms: &[[i32; 3]],
) -> (String, Vec<([i32; 3], FiveStarRoomKind)>) {
    let boss_idx = (draw(origin, 0x5f_b055) * FIVE_STAR_BOSS_PREFABS.len() as f64) as usize;
    let boss_prefab = FIVE_STAR_BOSS_PREFABS
        [boss_idx.min(FIVE_STAR_BOSS_PREFABS.len().saturating_sub(1))]
    .to_owned();

    // Pick 5 distinct rooms from the available spots (at most 5), fixed for the entire run.
    let mut ranked: Vec<(f64, [i32; 3])> = all_rooms
        .iter()
        .copied()
        .map(|at| (draw(at, 0x5f_5001), at))
        .collect();
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
    let rooms = ranked
        .into_iter()
        .take(5)
        .map(|(_, at)| {
            let kind = if draw(at, 0x5f_5002) < FIVE_STAR_SWARM_CHANCE {
                FiveStarRoomKind::Swarm
            } else {
                FiveStarRoomKind::MiniBoss
            };
            (at, kind)
        })
        .collect();
    (boss_prefab, rooms)
}

/// The boss waves up to wave `round`, itself with them.
fn five_star_buffs(round: u32) -> u32 {
    let primes = (2..=round).filter(|&wave| is_prime(wave)).count();
    u32::try_from(primes).unwrap_or(u32::MAX)
}

/// The share of its level's Dark (stat 40) that a mob of wave `round` has beyond its role's. The
/// nth boss wave adds (n + 3) / 2 percent, rounded down. Seen over 90 waves, where health and
/// damage never moved.
fn five_star_dark(round: u32) -> f32 {
    let percent: u32 = (1..=five_star_buffs(round)).map(|n| (n + 3) / 2).sum();
    percent as f32 / 100.0
}

/// Makes `seed`, of zone level `level`, a mob of the five-star wave `round`.
pub(crate) fn five_star_mob(seed: &mut MobSeed, data: &crate::data::Data, level: u8, round: u32) {
    let zone = crate::worlds::ZoneLevel::clamped(i64::from(level));
    let dark = seed.stats.stat(crate::combat::DARK);
    let more = data.mob_tier(zone).dark * five_star_dark(round);
    seed.stats = seed.stats.with_stat(crate::combat::DARK, dark + more);
    let waves = (1..=five_star_buffs(round)).map(|n| format!("gl_5star_wavebuff_prime_{n:02}"));
    let tags = ["dungeon", "5star_npc", "quest"].map(str::to_owned);
    for tag in tags.into_iter().chain(waves) {
        if !seed.tags.contains(&tag) {
            seed.tags.push(tag);
        }
    }
}

fn is_prime(n: u32) -> bool {
    if n < 2 {
        return false;
    }
    let mut d = 2;
    while d * d <= n {
        if n.is_multiple_of(d) {
            return false;
        }
        d += 1;
    }
    true
}

impl Skulls {
    /// The Cursed Skulls of a room of `kind` of `tower`: a dungeon's two tag-3 waves
    /// and the Dream Monster's, a Pinnacle's one tag-4 wave of its floor's Titan; none for a floor
    /// or floor type the data lacks.
    #[must_use]
    pub fn of(kind: RoomKind, tower: &TowerData) -> Self {
        let wave = |mobs, role, loot: &[Roll], titan| Wave {
            mobs,
            role,
            loot: loot.to_vec(),
            titan,
        };
        let (mut titan_quest, mut quest_name, mut boss_name) = (None, None, None);
        let (quest, boss) = match kind {
            RoomKind::Pinnacle(floor) => {
                let row = floor.checked_sub(1).and_then(|at| tower.floors.get(at));
                let Some(row) = row else {
                    return Self::default();
                };
                titan_quest = Some(row.quest.clone());
                boss_name = Some(row.set.clone());
                let titan = wave(vec![row.titan.clone()], MobRole::Boss, &[], Some(floor));
                (Vec::new(), vec![titan])
            }
            RoomKind::Dungeon(_) => {
                let Some(kind) = kind.floor_type(tower) else {
                    return Self::default();
                };
                quest_name = Some(kind.quest.clone());
                let [mobs, mini_bosses] = kind.waves();
                let quest = vec![
                    wave(mobs, MobRole::Wave, &[], None),
                    wave(mini_bosses, MobRole::MiniBoss, &tower.drops, None),
                ];
                let dream = vec![tower.dream_monster.clone()];
                (
                    quest,
                    vec![wave(dream, MobRole::MiniBoss, &tower.drops, None)],
                )
            }
        };
        Self {
            quest,
            boss,
            reach: tower.wave_reach,
            rewards: tower.rewards,
            stand_in: tower.dream_monster.clone(),
            wipe_after: Duration::try_from_secs_f32(tower.wipe_after).unwrap_or_default(),
            titan_quest,
            quest_name,
            boss_name,
            invasion: None,
            tags: Vec::new(),
            swarm: None,
            five_star: None,
        }
    }

    /// An adventure dungeon spot's Cursed Skulls: the quest `name` of `waves`, at a
    /// quest spot or a boss spot alike, their mobs within `reach` of its totem, its rewards at its
    /// quest's ([`crate::kill_quests::REWARDS`]).
    #[must_use]
    pub fn of_spot(name: Option<String>, waves: Vec<Wave>, reach: i32) -> Self {
        Self {
            quest: waves.clone(),
            boss: waves,
            reach,
            rewards: crate::kill_quests::REWARDS,
            quest_name: name.clone(),
            boss_name: name,
            ..Self::default()
        }
    }

    /// The Shadow Colosseum's skull ([`crate::invasions`]): its quest, one wave of its invaders.
    #[must_use]
    pub fn invaded(colosseum: &crate::worlds::adventure2::Colosseum, reach: i32) -> Self {
        let wave = Wave {
            mobs: colosseum.invaders(),
            role: MobRole::Wave,
            loot: Vec::new(),
            titan: None,
        };
        Self {
            invasion: Some(Arc::new(colosseum.clone())),
            ..Self::of_spot(Some(colosseum.quest.clone()), vec![wave], reach)
        }
    }

    /// The name of a tag 4's quest at `boss`, else a tag 3's.
    #[must_use]
    pub fn name(&self, boss: bool) -> Option<&str> {
        if boss {
            &self.boss_name
        } else {
            &self.quest_name
        }
        .as_deref()
    }

    /// Its waves' mobs, as its quest names them.
    #[must_use]
    pub fn mobs(&self, boss: bool) -> Vec<Vec<String>> {
        self.waves(boss)
            .iter()
            .map(|wave| wave.mobs.clone())
            .collect()
    }

    /// Whether its boss spot brings a Titan: a Pinnacle's.
    #[must_use]
    pub(crate) fn is_pinnacle(&self) -> bool {
        self.boss.iter().any(|wave| wave.titan.is_some())
    }

    /// Where the quest of a totem at the spot `at` leaves its rewards.
    #[must_use]
    pub fn rewards_at(&self, at: [i32; 3]) -> [f32; 3] {
        let [x, y, z] = at.map(|at| at as f32);
        let [dx, dy, dz] = self.rewards;
        [x + dx, y + dy, z + dz]
    }

    /// A tag 4's waves at `boss`, else a tag 3's.
    fn waves(&self, boss: bool) -> &[Wave] {
        if boss { &self.boss } else { &self.quest }
    }
}

/// Where a totem's quest stands ([`WorldEvent::QuestChanged`]).
#[derive(Debug, Clone, PartialEq)]
pub enum Stage {
    /// No wave runs: a wipe armed it again.
    Waiting,
    /// A wave of it runs, as it began or for a player who comes later.
    Wave {
        /// Which of its waves.
        index: usize,
        /// Its mobs, each with whether it died.
        mobs: Vec<(EntityId, bool)>,
    },
    /// Mobs of its running wave died.
    Killed {
        /// Which of its waves.
        index: usize,
        /// How many mobs the wave has.
        count: usize,
        /// Their places in it.
        places: Vec<usize>,
    },
    /// It ended.
    Ended {
        /// At the end itself, where its rewards are ([`Skulls::rewards_at`]); `None` for a player
        /// who comes later.
        granted: Option<[f32; 3]>,
    },
    /// A swarm's, as it runs or waits ([`crate::kill_quests`]).
    Swarm {
        /// Its mobs alive.
        live: Vec<EntityId>,
        /// How many of its mobs died.
        killed: usize,
        /// Whether it runs.
        running: bool,
    },
}

/// The collision mask of an armed totem's body, its prefab's 0x0A f11 (209); `None` for a
/// prefab with no rigid body. A totem's is 0 while its waves run.
#[must_use]
pub fn armed_mask(content: &WorldContent) -> Option<i64> {
    let path = content.data.prop_prefab(Prop::Skulls);
    let prefab = content.prefabs.get(path)?;
    prefab.rigid_body.as_ref().map(|body| body.mask)
}

/// Whether `totem`, among the room's standing `totems`, may start once no wave of it runs: at the
/// boss spot, once every tag-3 quest of the room has ended.
pub(crate) fn unlocked(totems: &[Totem], totem: &Totem) -> bool {
    !totem.boss || totems.iter().all(|other| other.boss)
}

/// The change of `totem`'s quest to `stage`.
pub(crate) fn changed(totem: &Totem, stage: Stage) -> WorldEvent {
    WorldEvent::QuestChanged {
        quest: totem.quest,
        totem: totem.prop,
        stage,
    }
}

/// The change of `totem`'s quest back to waiting, at a wipe or its dungeon's sleep: the
/// Colosseum's in its own form ([`crate::invasions`]).
pub(crate) fn waiting(totem: &Totem) -> WorldEvent {
    if totem.skulls.swarm.is_some() {
        return changed(totem, crate::kill_quests::swarm_stage(&[], false));
    }
    if totem.skulls.invasion.is_none() {
        return changed(totem, Stage::Waiting);
    }
    WorldEvent::InvasionChanged {
        quest: totem.quest,
        totem: totem.prop,
        change: crate::invasions::InvasionChange::Waiting,
    }
}

/// A wave's loot due to a player where its mob fell, the registry's to roll and
/// drop ([`Instance::take_wave_loot`]).
#[derive(Debug)]
pub(crate) struct WaveLoot {
    pub(crate) owner: SessionId,
    pub(crate) at: [f32; 3],
    pub(crate) rolls: Vec<Roll>,
    pub(crate) difficulty: Difficulty,
}

/// An adventure dungeon's spots that hold Cursed Skulls, each with its own.
pub(crate) type SkullSpots = Vec<([i32; 3], Arc<Skulls>)>;

/// A totem standing in an awake room or adventure dungeon.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Totem {
    pub(crate) at: [i32; 3],
    /// The yaw its spot faces: a boss spot's ([`PlacedDungeon::boss_spot`]), else 0.
    pub(crate) yaw: f32,
    /// Whether it stands at the boss spot (tag 4).
    pub(crate) boss: bool,
    pub(crate) prop: EntityId,
    pub(crate) quest: EntityId,
    /// Its wave while one runs.
    pub(crate) wave: Option<Running>,
    /// Its waves: its room's, or its spot's own.
    pub(crate) skulls: Arc<Skulls>,
    /// Its waves' mobs' zone level.
    pub(crate) level: u8,
    /// When wave 0 of this totem started (used for five-star bonus time limit; cleared on wipe).
    pub(crate) started: Option<Instant>,
}

/// A totem's wave that runs.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Running {
    pub(crate) index: usize,
    /// Its mobs, each with whether its quest told it died.
    pub(crate) mobs: Vec<(EntityId, bool)>,
    pub(crate) since: Instant,
    pub(crate) titan: bool,
    /// The Shadow Colosseum's invaders' calls ([`crate::invasions`]).
    pub(crate) called: Option<crate::invasions::Called>,
}

impl Running {
    /// The wave as its quest tells it.
    pub(crate) fn stage(&self) -> Stage {
        let (index, mobs) = (self.index, self.mobs.clone());
        Stage::Wave { index, mobs }
    }
}

impl Instance {
    /// The totems of the room `dungeon`, woken at `origin` as `room`, whose quests have not
    /// ended, told of by the caller ([`Instance::quest_shown`]).
    pub(crate) fn raise_skulls(
        &mut self,
        origin: [i32; 3],
        dungeon: &PlacedDungeon,
        room: &RoomRun,
    ) -> Vec<Totem> {
        let skulls = Arc::new(room.skulls.clone());
        let spots = dungeon.spots();
        let quests = spots.iter().filter(|(spot, _)| *spot == Spot::Quest);
        let quests = quests
            .filter(|_| !skulls.quest.is_empty())
            .map(|&(_, at)| (at, 0.0, false));
        let boss = dungeon.boss_spot().filter(|_| !skulls.boss.is_empty());
        let boss = boss.map(|(at, yaw)| (at, yaw, true));
        let mut totems = Vec::new();
        for (at, yaw, boss) in quests.chain(boss) {
            if self.runs.ended.contains(&at) {
                continue;
            }
            let (prop, quest) = (self.sim.ids.next(), self.sim.ids.next());
            totems.push(self.raise_totem(
                origin,
                Totem {
                    at,
                    yaw,
                    boss,
                    prop,
                    quest,
                    wave: None,
                    skulls: Arc::clone(&skulls),
                    level: room.level,
                    started: None,
                },
            ));
        }
        totems
    }

    /// `totem` stands in the run woken at `origin`.
    pub(crate) fn raise_totem(&mut self, origin: [i32; 3], totem: Totem) -> Totem {
        let prop_kind = match totem.skulls.five_star {
            Some(FiveStarRole::Activator) => Prop::MasterConsole,
            Some(FiveStarRole::DepthsActivator) => Prop::DepthsConsole,
            Some(FiveStarRole::TopsideActivator) => Prop::TopsideConsole,
            Some(FiveStarRole::Round)
                if (totem.skulls.swarm.as_ref()).is_some_and(|swarm| swarm.in_giantlands()) =>
            {
                Prop::GiantlandsSkulls
            }
            _ => Prop::Skulls,
        };
        let entry = RunProp {
            prop: prop_kind,
            run: crate::dungeon_runs::RunKey::Dungeon(origin),
            partner: None,
        };
        self.spawn_prop(totem.prop, entry, stand(totem.at));
        totem
    }

    /// The spots of the adventure dungeon `dungeon` of `biome` that hold Cursed Skulls in place of
    /// a boss, with their quest. A lair's boss spot `boss` holds them at the biome's `lair` share,
    /// and a large dungeon's lesser spots `lesser` at its `lesser` share. Each goes by its own
    /// draw and draws its quest among the biome's assaults. None for a biome with no assault.
    pub(crate) fn skull_spots(
        &self,
        dungeon: &PlacedDungeon,
        biome: Biome,
        boss: Option<[i32; 3]>,
        lesser: &[[i32; 3]],
    ) -> SkullSpots {
        let data = &self.content().data;
        let reach = data.tuning().dungeons.skull_reach;
        // The Shadow Colosseum's one skull, always ([`crate::invasions`]).
        if let Some(colosseum) = crate::invasions::colosseum_of(dungeon) {
            let skulls = Arc::new(Skulls::invaded(colosseum, reach));
            return boss.map(|at| (at, skulls)).into_iter().collect();
        }
        // Five-star ship (`fivestar_spacecraft`): only place the central activation skull on wake.
        // Side-room Cursed Skulls and center-room boss waves spawn round-by-round after activation.
        if dungeon.five_star() {
            let activator = Skulls {
                five_star: Some(FiveStarRole::activator(dungeon)),
                ..Skulls::of_spot(None, Vec::new(), reach)
            };
            return boss
                .map(|at| (at, Arc::new(activator)))
                .into_iter()
                .collect();
        }
        let shares = data.dungeon_row(biome).skulls;
        let spots: Vec<[i32; 3]> = match dungeon.class {
            KitClass::Lair => (boss.into_iter())
                .filter(|&at| draw(at, SKULLS_DRAW) < shares.lair)
                .collect(),
            KitClass::Large => (lesser.iter().copied())
                .filter(|&at| draw(at, SKULLS_DRAW) < shares.lesser)
                .collect(),
            _ => Vec::new(),
        };
        let assaults = crate::world_quests::WorldQuests::builtin().assaults(biome);
        let skulls = |at: [i32; 3]| {
            let at_most = assaults.len().saturating_sub(1);
            let pick = (draw(at, SKULL_QUEST_DRAW) * assaults.len() as f64) as usize;
            let assault = assaults.get(pick.min(at_most))?;
            let wave = |mobs| Wave {
                mobs,
                role: MobRole::Wave,
                loot: Vec::new(),
                titan: None,
            };
            let waves = assault.mobs().into_iter().map(wave).collect();
            let name = assault.quest.clone();
            Some((at, Arc::new(Skulls::of_spot(name, waves, reach))))
        };
        spots.into_iter().filter_map(skulls).collect()
    }

    /// A five-star side room's swarm.
    fn five_star_room_swarm(reach: i32) -> Skulls {
        let swarm = crate::world_quests::Swarm {
            quest: String::new(),
            mob: FIVE_STAR_SWARM_MOB.to_owned(),
            kills: 30,
            live: 10,
            call: 10,
        };
        Skulls {
            five_star: Some(FiveStarRole::Round),
            swarm: Some(swarm),
            ..Skulls::of_spot(None, Vec::new(), reach)
        }
    }

    /// A five-star side room's mini boss at `at`, the same one every wave.
    fn spawn_five_star_mini(
        &mut self,
        (level, round): (u8, u32),
        at: [i32; 3],
        now: Instant,
    ) -> Option<(EntityId, Vec<Outgoing>)> {
        let content = std::sync::Arc::clone(self.content());
        let kinds = FIVE_STAR_MINI_BOSSES;
        let index = (draw(at, 0x5f_a000) * kinds.len() as f64) as usize;
        let mob = content.data.by_prefab(kinds[index.min(kinds.len() - 1)])?;
        let mut seed = content.mob_seed(mob, level, MobRole::MiniBoss);
        five_star_mob(&mut seed, &content.data, level, round);
        let view = self.born(&seed, stand(at), at, 0.0, now);
        let entity = view.entity;
        let events = self.birth_told(&view, now);
        let due = now + crate::dungeon_runs::ACTIVATE_AFTER;
        self.runs.activations.push((due, entity, false));
        Some((entity, events))
    }

    /// Spawns the prime-wave Boss Room boss of wave `round`, with `world_health` enabled so the
    /// client displays and clears the boss health bar on death.
    fn spawn_five_star_boss(
        &mut self,
        (biome, level, round): (Biome, u8, u32),
        (at, yaw): ([i32; 3], f32),
        boss_prefab: &str,
        now: Instant,
    ) -> Option<(EntityId, Vec<Outgoing>)> {
        let content = std::sync::Arc::clone(self.content());
        let data = &content.data;
        let kinds = data.biome(biome);
        let mob_id = data.by_prefab(boss_prefab).or_else(|| {
            let table = kinds.large_bosses.or(&kinds.bosses).or(&kinds.dungeon_mobs);
            table.pick(draw(at, 0x5f_b000 + u64::from(round)))
        })?;
        let mut seed = content.mob_seed(mob_id, level, MobRole::FiveStarBoss);
        five_star_mob(&mut seed, data, level, round);
        let mut view = self.born(&seed, stand(at), at, yaw, now);
        let entity = view.entity;
        view.world_health = true;
        if let Some(mind) = self.sim.ents.brain.get_mut(&entity) {
            mind.world_health = true;
            mind.view.world_health = true;
            mind.boss_of = Some(KitClass::FiveStar);
        }
        let mut events = self.birth_told(&view, now);
        let due = now + crate::dungeon_runs::ACTIVATE_AFTER;
        self.runs.activations.push((due, entity, false));
        events.extend(self.tell_world_health());
        Some((entity, events))
    }

    /// Activates the five-star dungeon's Master Console when idle (starts wave 1) or during the
    /// 30-second intermission (starts `round + 1`). Removes the Master Console prop for the
    /// duration of the active wave; it re-spawns fresh in [`Self::enter_five_star_intermission`].
    fn activate_five_star(
        &mut self,
        origin: [i32; 3],
        prop: EntityId,
        now: Instant,
    ) -> Vec<Outgoing> {
        let Some((next_round, old_vault)) = self
            .runs
            .runs
            .get_mut(&origin)
            .and_then(|run| run.five_star.as_mut())
            .filter(|fs| fs.phase != FiveStarPhase::Active)
            .map(|fs| (fs.round + 1, fs.boss_vault.take()))
        else {
            return Vec::new();
        };
        if let Some(run) = self.runs.runs.get_mut(&origin)
            && let Some(index) = run.totems.iter().position(|t| t.prop == prop)
        {
            run.totems.remove(index);
        }
        let mut events = Vec::new();
        if let Some(position) = self.sim.remove_prop(prop) {
            let removed = WorldEvent::PropRemoved {
                entity: prop,
                position,
            };
            events.extend(self.to_all(&removed));
        }
        if let Some(vault) = old_vault {
            self.runs.vaults.remove(&vault);
            if let Some(position) = self.sim.remove_prop(vault) {
                let removed = WorldEvent::PropRemoved {
                    entity: vault,
                    position,
                };
                events.extend(self.to_all(&removed));
            }
        }
        events.extend(self.start_five_star_round(origin, next_round, now));
        events
    }

    /// Starts wave `round` (120-second timer):
    /// - Prime waves (2, 3, 5, 7, 11, ...): spawns ONLY the fixed Boss Room boss directly in
    ///   `boss_room` (no Cursed Skull, with world health boss bar).
    /// - Other waves (1, 4, 6, 8, ...): the 5 side rooms alone, each a swarm or a mini boss, all of
    ///   which come at once.
    fn start_five_star_round(
        &mut self,
        origin: [i32; 3],
        round: u32,
        now: Instant,
    ) -> Vec<Outgoing> {
        let reach = self.content().data.tuning().dungeons.skull_reach;
        let limit = self.five_star_limit(origin);
        let site = (self.runs.runs.get(&origin))
            .and_then(|run| run.five_star.as_ref())
            .and_then(|fs| fs.site);
        let Some((master_id, bounds, biome, level, master_spot, boss_room, boss_prefab, rooms)) =
            self.runs
                .runs
                .get_mut(&origin)
                .and_then(|run| run.five_star.as_mut())
                .map(|fs| {
                    fs.phase = FiveStarPhase::Active;
                    fs.round = round;
                    fs.phase_started = Some(now);
                    fs.active_totems.clear();
                    fs.active_mobs.clear();
                    fs.round_quests.clear();
                    fs.done_quests.clear();
                    (
                        fs.master_id,
                        fs.bounds,
                        fs.biome,
                        fs.level,
                        fs.master_spot,
                        fs.boss_room,
                        fs.boss_prefab.clone(),
                        fs.rooms.clone(),
                    )
                })
        else {
            return Vec::new();
        };

        let mut raised_props = Vec::new();
        let mut new_totems = Vec::new();
        let mut new_mobs = Vec::new();
        let mut round_quests = Vec::new();
        let mut events = Vec::new();

        let mut assaults = Vec::new();
        if (is_prime(round) || rooms.is_empty()) && site.is_none() {
            // Prime wave: Boss Room only — immediate boss spawn with boss bar, no Cursed Skull.
            let quest = self.sim.ids.next();
            if let Some((entity, mob_events)) =
                self.spawn_five_star_boss((biome, level, round), boss_room, &boss_prefab, now)
            {
                events.extend(mob_events);
                new_mobs.push(FiveStarMob {
                    entity,
                    quest,
                    at: boss_room.0,
                    boss: true,
                });
                round_quests.push((quest, 5));
            }
        } else {
            for (at, kind) in rooms {
                let alone = match kind {
                    FiveStarRoomKind::MiniBoss => {
                        Some(self.spawn_five_star_mini((level, round), at, now))
                    }
                    FiveStarRoomKind::Depths(prefab, role) => site.map(|site| {
                        self.spawn_depths_boss((site, origin), (prefab, role), level, at, now)
                    }),
                    FiveStarRoomKind::Swarm | FiveStarRoomKind::Assault(_) => None,
                };
                if let Some(alone) = alone {
                    let quest = self.sim.ids.next();
                    if let Some((entity, born)) = alone {
                        events.extend(born);
                        new_mobs.push(FiveStarMob {
                            entity,
                            quest,
                            at,
                            boss: false,
                        });
                        let boss = matches!(kind, FiveStarRoomKind::Depths(_, MobRole::DepthsBoss));
                        round_quests.push((quest, if boss { 5 } else { 4 }));
                    }
                    continue;
                }
                let skulls = match (kind, site) {
                    (FiveStarRoomKind::Assault(index), Some(site)) => {
                        self.depths_assault(site, at, index, reach)
                    }
                    (_, Some(site)) => self.topside_swarm(site, at, reach),
                    _ => Self::five_star_room_swarm(reach),
                };
                let assault = skulls.swarm.is_none();
                let prop = self.sim.ids.next();
                let quest = self.sim.ids.next();
                let totem = Totem {
                    at,
                    yaw: 0.0,
                    boss: false,
                    prop,
                    quest,
                    wave: None,
                    skulls: Arc::new(skulls),
                    level,
                    started: None,
                };
                let raised = self.raise_totem(origin, totem);
                raised_props.push(raised.prop);
                if assault {
                    assaults.push(raised.prop);
                }
                round_quests.push((quest, 4));
                new_totems.push(raised);
            }
        }

        if let Some(run) = self.runs.runs.get_mut(&origin) {
            run.totems.extend(new_totems);
            if let Some(fs) = run.five_star.as_mut() {
                fs.active_totems.extend(raised_props.iter().copied());
                fs.active_mobs.extend(new_mobs);
                fs.round_quests = round_quests.clone();
            }
        }

        let mut shown = Vec::new();
        for &prop in &raised_props {
            shown.extend(self.shown_with_quest(prop));
        }
        shown.push(WorldEvent::MasterQuestChanged {
            master: master_id,
            bounds,
            center: stand(master_spot.0),
            quests: round_quests,
            done: Vec::new(),
            wave: round,
            started: now,
            duration_s: limit.as_secs_f64(),
            remove: false,
        });
        events.extend(shown.iter().flat_map(|event| self.to_all(event)));
        for prop in raised_props {
            if assaults.contains(&prop) {
                events.extend(self.wave(origin, prop, 0, now));
            } else {
                events.extend(self.call_swarm(origin, prop, false, now));
            }
        }
        events
    }

    /// How long a round of the run woken at `origin` may take.
    fn five_star_limit(&self, origin: [i32; 3]) -> Duration {
        let run = self.runs.runs.get(&origin);
        let run = run.and_then(|run| run.five_star.as_ref());
        run.map_or(FIVE_STAR_ROUND_DURATION, FiveStarRun::limit)
    }

    /// Transitions a cleared five-star wave into the 30-second intermission: pays `FiveStarWave`
    /// to present players (which awards prime-wave Sundercharge Crystal claims), re-spawns a fresh
    /// Master Console so players can start `round + 1`, and resets the castle HUD countdown to 30s.
    fn enter_five_star_intermission(
        &mut self,
        origin: [i32; 3],
        present: &[SessionId],
        now: Instant,
    ) -> Vec<Outgoing> {
        if (self.runs.runs.get(&origin))
            .is_some_and(|run| run.five_star.as_ref().is_some_and(|fs| fs.site.is_some()))
        {
            return self.finish_depths(origin, present, now);
        }
        let Some((master_id, bounds, master_spot, level, round, round_quests, done_quests)) = self
            .runs
            .runs
            .get_mut(&origin)
            .and_then(|run| run.five_star.as_mut())
            .map(|fs| {
                fs.phase = FiveStarPhase::Intermission;
                fs.phase_started = Some(now);
                (
                    fs.master_id,
                    fs.bounds,
                    fs.master_spot,
                    fs.level,
                    fs.round,
                    fs.round_quests.clone(),
                    fs.done_quests.clone(),
                )
            })
        else {
            return Vec::new();
        };
        for &session in present {
            self.runs
                .five_star_acts
                .push((session, crate::Act::FiveStarWave { wave: round }));
        }
        // Re-spawn a fresh Master Console prop for the 30-second intermission.
        let mut shown = self.raise_console(origin, FiveStarRole::Activator, master_spot, level);
        shown.push(WorldEvent::MasterQuestChanged {
            master: master_id,
            bounds,
            center: stand(master_spot.0),
            quests: round_quests,
            done: done_quests,
            wave: round,
            started: now,
            duration_s: FIVE_STAR_INTERMISSION.as_secs_f64(),
            remove: false,
        });
        shown.iter().flat_map(|event| self.to_all(event)).collect()
    }

    /// A fresh console of the run woken at `origin`, as every player is shown it.
    fn raise_console(
        &mut self,
        origin: [i32; 3],
        role: FiveStarRole,
        (at, yaw): ([i32; 3], f32),
        level: u8,
    ) -> Vec<WorldEvent> {
        let reach = self.content().data.tuning().dungeons.skull_reach;
        let activator = Skulls {
            five_star: Some(role),
            ..Skulls::of_spot(None, Vec::new(), reach)
        };
        let prop = self.sim.ids.next();
        let totem = Totem {
            at,
            yaw,
            boss: false,
            prop,
            quest: self.sim.ids.next(),
            wave: None,
            skulls: Arc::new(activator),
            level,
            started: None,
        };
        let raised = self.raise_totem(origin, totem);
        if let Some(run) = self.runs.runs.get_mut(&origin) {
            run.totems.push(raised);
        }
        self.shown_with_quest(prop)
    }

    /// Credits a five-star objective clear (side-room Cursed Skull or prime-wave Boss Room boss)
    /// to every player in the dungeon: emits `QuestCompleted` (Star Bar, Tome charge,
    /// `$Quest_Complete`, and quest counters) followed immediately by `clear_experience`, before
    /// the chest prop spawns so `libretrvd`'s `quest_grants_end` groups them in one frame.
    pub(crate) fn credit_five_star_clear(
        &mut self,
        present: &[SessionId],
        name: Option<&str>,
        chest: ChestRole,
        cleared: Cleared,
    ) -> Vec<Outgoing> {
        let zone = crate::worlds::ZoneLevel::clamped(i64::from(self.sim.level));
        let per_kill = self.lair_per_kill();
        let mut events = Vec::new();
        for &session in present {
            let Some(player) = self.sim.players.get(&session).map(|p| p.entity) else {
                continue;
            };
            events.push(Outgoing::new(
                session,
                WorldEvent::QuestCompleted {
                    player,
                    name: name.map(str::to_owned),
                    chest: Some(chest),
                },
            ));
            events.extend(self.sim.clear_experience(session, zone, cleared, per_kill));
        }
        events
    }

    /// The name of the quest of the room at `at` of the five-star run woken at `origin`.
    fn five_star_quest(&self, origin: [i32; 3], at: [i32; 3]) -> Option<&'static str> {
        let run = self.runs.runs.get(&origin)?.five_star.as_ref()?;
        let (_, kind) = run.rooms.iter().find(|(room, _)| *room == at)?;
        run.site?.quest(*kind)
    }

    /// The small chest of a five-star side room cleared at `at`.
    fn five_star_sub_chest(&mut self, origin: [i32; 3], at: [i32; 3]) -> Vec<Outgoing> {
        let run = (self.runs.runs.get(&origin)).and_then(|run| run.five_star.as_ref());
        let own = run.and_then(|fs| {
            let (_, kind) = fs.rooms.iter().find(|(room, _)| *room == at)?;
            Some(fs.site?.chest(*kind))
        });
        let chest = self.sim.ids.next();
        let entry = RunProp {
            prop: own.unwrap_or(Prop::FiveStarSubChest),
            run: crate::dungeon_runs::RunKey::Dungeon(origin),
            partner: None,
        };
        self.spawn_prop(chest, entry, stand(at));
        let shown = self.prop_shown(chest);
        shown.iter().flat_map(|event| self.to_all(event)).collect()
    }

    /// Handles completion of a five-star side-room Cursed Skull: removes the totem, credits
    /// `QuestCompleted` + lair clear XP, drops a small `Prop::FiveStarSubChest`
    /// (`chest_quest_gl_5star_sub`), updates the 0xC6 f5 castle HUD, and enters the 30s
    /// intermission once every objective of the wave is cleared.
    fn finish_five_star_totem(
        &mut self,
        origin: [i32; 3],
        prop: EntityId,
        present: &[SessionId],
        now: Instant,
    ) -> Vec<Outgoing> {
        let Some(run) = self.runs.runs.get_mut(&origin) else {
            return Vec::new();
        };
        let Some(index) = run.totems.iter().position(|t| t.prop == prop) else {
            return Vec::new();
        };
        let totem = run.totems.remove(index);
        let hud_and_done = run.five_star.as_mut().map(|fs| {
            fs.active_totems.retain(|&id| id != prop);
            if !fs.done_quests.contains(&totem.quest) {
                fs.done_quests.push(totem.quest);
            }
            (
                fs.master_id,
                fs.bounds,
                fs.master_spot.0,
                fs.round,
                fs.phase_started.unwrap_or(now),
                fs.round_quests.clone(),
                fs.done_quests.clone(),
                fs.active_totems.is_empty() && fs.active_mobs.is_empty(),
            )
        });

        let mut events = Vec::new();
        if let Some(position) = self.sim.remove_prop(prop) {
            let removed = WorldEvent::PropRemoved {
                entity: prop,
                position,
            };
            events.extend(self.to_all(&removed));
        }

        // Credit QuestCompleted (Star Bar + Tome charge) and lair clear XP before the chest.
        let name = self.five_star_quest(origin, totem.at);
        events.extend(self.credit_five_star_clear(
            present,
            name,
            ChestRole::QuestChest,
            Cleared::Room,
        ));

        events.extend(self.five_star_sub_chest(origin, totem.at));

        let Some((
            master_id,
            bounds,
            boss_at,
            round,
            started,
            round_quests,
            done_quests,
            round_done,
        )) = hud_and_done
        else {
            return events;
        };

        if round_done {
            events.extend(self.enter_five_star_intermission(origin, present, now));
        } else {
            let hud = WorldEvent::MasterQuestChanged {
                master: master_id,
                bounds,
                center: stand(boss_at),
                quests: round_quests,
                done: done_quests,
                wave: round,
                started,
                duration_s: self.five_star_limit(origin).as_secs_f64(),
                remove: false,
            };
            events.extend(self.to_all(&hud));
        }
        events
    }

    /// Ends a five-star run when its 120s active timer or 30s intermission timer expires: clears
    /// remaining totems, mobs, Boss Vault and Master Console, removes the castle HUD, emits
    /// `FiveStarCleared`, and marks the dungeon ended.
    fn expire_five_star(
        &mut self,
        origin: [i32; 3],
        present: &[SessionId],
        now: Instant,
    ) -> Vec<Outgoing> {
        let Some(run) = self.runs.runs.get_mut(&origin) else {
            return Vec::new();
        };
        let Some(fs) = run
            .five_star
            .as_mut()
            .filter(|fs| fs.phase != FiveStarPhase::Idle)
        else {
            return Vec::new();
        };
        let again = fs
            .site
            .map(|site| (FiveStarRole::of_site(site), fs.master_spot, fs.level));
        let (master_id, bounds, master_at, boss_at, round, started) = (
            fs.master_id,
            fs.bounds,
            fs.master_spot.0,
            fs.boss_room.0,
            fs.round,
            fs.phase_started.unwrap_or(now),
        );
        let active_totems: Vec<EntityId> = std::mem::take(&mut fs.active_totems);
        let active_mobs: Vec<FiveStarMob> = std::mem::take(&mut fs.active_mobs);
        let boss_vault = fs.boss_vault.take();
        fs.phase = FiveStarPhase::Idle;
        fs.phase_started = None;
        fs.round_quests.clear();
        fs.done_quests.clear();

        let mut gone_mobs: Vec<EntityId> = active_mobs.iter().map(|m| m.entity).collect();
        let mut removed_props = Vec::new();
        run.totems.retain(|totem| {
            let remove = active_totems.contains(&totem.prop)
                || totem.skulls.five_star.is_some_and(FiveStarRole::starts);
            if remove {
                if let Some(wave) = &totem.wave {
                    gone_mobs.extend(wave.mobs.iter().map(|&(mob, _)| mob));
                }
                removed_props.push(totem.prop);
                false
            } else {
                true
            }
        });

        let mut events = self.sim.take_away(gone_mobs, now);
        events.extend(self.tell_world_health());
        if let Some(vault) = boss_vault {
            self.runs.vaults.remove(&vault);
            removed_props.push(vault);
        }
        for prop in removed_props {
            if let Some(position) = self.sim.remove_prop(prop) {
                let removed = WorldEvent::PropRemoved {
                    entity: prop,
                    position,
                };
                events.extend(self.to_all(&removed));
            }
        }
        let clear_hud = WorldEvent::MasterQuestChanged {
            master: master_id,
            bounds,
            center: stand(master_at),
            quests: Vec::new(),
            done: Vec::new(),
            wave: round,
            started,
            duration_s: FIVE_STAR_ROUND_DURATION.as_secs_f64(),
            remove: true,
        };
        events.extend(self.to_all(&clear_hud));
        if let Some((role, spot, level)) = again {
            let shown = self.raise_console(origin, role, spot, level);
            events.extend(shown.iter().flat_map(|event| self.to_all(event)));
            return events;
        }
        let in_time = round >= 2;
        for &session in present {
            self.runs
                .five_star_acts
                .push((session, crate::Act::FiveStarCleared { in_time }));
        }
        self.runs.ended.insert(boss_at);
        events
    }

    /// The skull spots of a gem world's kit planned as `plan` ([`crate::dungeon_runs::KitPlan`]),
    /// in a zone of `zone_tags`, in a world made during the events `live`. Each is a controller
    /// whose quest is an assault, its waves its row's. Their mobs are born tagged `assaultquest`,
    /// `dungeon` in a Large, `quest` and the zone's tags (seen in the Drowned World: a room
    /// assault's mobs [assaultquest, dungeon, quest, zone tags]). Their kills pay nothing
    /// ([`crate::kill_quests::pays`]). Or it is a swarm, its mobs so tagged with its own tag
    /// first.
    pub(crate) fn planned_skulls(
        &self,
        dungeon: &PlacedDungeon,
        plan: &crate::dungeon_runs::KitPlan,
        zone_tags: &[&str],
        live: &[&str],
    ) -> SkullSpots {
        use crate::kill_quests::{ASSAULT_TAG, DUNGEON_TAG, SWARM_TAG};
        let reach = self.content().data.tuning().dungeons.skull_reach;
        let quests = crate::world_quests::WorldQuests::builtin();
        let large = (dungeon.class == KitClass::Large).then_some(DUNGEON_TAG);
        let tagged = |first| {
            let tags = [first].into_iter().chain(large).chain(["quest"]);
            (tags.chain(zone_tags.iter().copied()))
                .map(str::to_owned)
                .collect::<Vec<String>>()
        };
        let tags = tagged(ASSAULT_TAG);
        let controllers = plan.boss.iter().chain(&plan.rooms);
        let spots = controllers.filter_map(|controller| {
            let quest = controller.quest.as_deref()?;
            if let Some(swarm) = quests.swarm_named(quest) {
                let skulls = Skulls {
                    tags: tagged(SWARM_TAG),
                    swarm: Some(swarm.clone()),
                    ..Skulls::of_spot(Some(swarm.quest.clone()), Vec::new(), reach)
                };
                return Some((controller.at, Arc::new(skulls)));
            }
            let assault = quests.assault_named(quest, live)?;
            let wave = |mobs| Wave {
                mobs,
                role: MobRole::Wave,
                loot: Vec::new(),
                titan: None,
            };
            let waves = assault.mobs().into_iter().map(wave).collect();
            let skulls = Skulls {
                tags: tags.clone(),
                ..Skulls::of_spot(assault.quest.clone(), waves, reach)
            };
            Some((controller.at, Arc::new(skulls)))
        });
        spots.collect()
    }

    /// The totems of the adventure dungeon woken at `origin` at its skull `spots`, its boss spot
    /// and its yaw `boss`, each naming its spot's quest ([`crate::kill_quests`]), with its waves'
    /// mobs at `level`; none at a spot whose quest ended. Told of by the caller.
    pub(crate) fn raise_spot_skulls(
        &mut self,
        origin: [i32; 3],
        spots: SkullSpots,
        boss: Option<([i32; 3], f32)>,
        level: u8,
    ) -> Vec<Totem> {
        let mut totems = Vec::new();
        for (at, skulls) in spots {
            let kills = self.runs.quests.get(&origin).into_iter().flatten();
            let mut open = kills.filter(|kill| !kill.quest.ended);
            let Some(quest) = open
                .find(|kill| kill.quest.at == at)
                .map(|kill| kill.quest.quest)
            else {
                continue;
            };
            let yaw = boss.filter(|&(spot, _)| spot == at).map(|(_, yaw)| yaw);
            let totem = Totem {
                at,
                yaw: yaw.unwrap_or(0.0),
                boss: yaw.is_some(),
                prop: self.sim.ids.next(),
                quest,
                wave: None,
                skulls,
                level,
                started: None,
            };
            totems.push(self.raise_totem(origin, totem));
        }
        totems
    }

    /// The standing totem `prop`, and its room's run.
    pub(crate) fn standing(&self, prop: EntityId) -> Option<(&Run, &Totem)> {
        let run = self
            .runs
            .runs
            .get(&self.sim.ents.prop.get(&prop)?.run.dungeon()?)?;
        Some((run, run.totems.iter().find(|totem| totem.prop == prop)?))
    }

    /// What a player is told of the quest of the totem `prop`, after the totem: the
    /// quest once the totem may start, then its wave while one runs.
    pub(crate) fn quest_shown(&self, prop: EntityId) -> Vec<WorldEvent> {
        let Some((run, totem)) = self.standing(prop) else {
            return Vec::new();
        };
        self.shown(run, totem)
    }

    /// What a player who comes is shown of the awake rooms' ended quests.
    pub(crate) fn ended_quests_shown(&self) -> Vec<WorldEvent> {
        let runs = self.runs.runs.values();
        let ended = runs.flat_map(|run| run.ended_quests.iter().map(move |totem| (run, totem)));
        let shown = ended.flat_map(|(run, totem)| self.shown(run, totem));
        shown.collect()
    }

    /// The quest of `totem` of `run` once the totem may start or it ended, then its wave or end; an
    /// adventure dungeon's goes with its column instead, its wave with it
    /// ([`Instance::wave_shown`]).
    fn shown(&self, run: &Run, totem: &Totem) -> Vec<WorldEvent> {
        if (run.room.is_none() && totem.skulls.five_star.is_none()) || !unlocked(&run.totems, totem)
        {
            return Vec::new();
        }
        let mut shown = vec![WorldEvent::QuestShown {
            quest: totem.quest,
            at: totem.at,
            name: totem.skulls.name(totem.boss).map(str::to_owned),
            waves: totem.skulls.mobs(totem.boss),
            titan: totem.skulls.titan_quest.clone().filter(|_| totem.boss),
        }];
        if let Some(wave) = &totem.wave {
            shown.push(changed(totem, wave.stage()));
        } else if run.ended_quests.contains(totem) {
            shown.push(changed(totem, Stage::Ended { granted: None }));
        }
        shown
    }

    /// The running wave of the totem naming `quest` in the dungeon woken at `origin`, as a player
    /// who comes is shown it after the quest.
    pub(crate) fn wave_shown(&self, origin: [i32; 3], quest: EntityId) -> Option<WorldEvent> {
        let run = self.runs.runs.get(&origin)?;
        let totem = run.totems.iter().find(|totem| totem.quest == quest)?;
        let wave = totem.wave.as_ref()?;
        if totem.skulls.swarm.is_some() {
            let stage = crate::kill_quests::swarm_stage(&wave.mobs, true);
            return Some(changed(totem, stage));
        }
        let Some(called) = &wave.called else {
            return Some(changed(totem, wave.stage()));
        };
        let state = called.state(wave.since, &wave.mobs);
        Some(WorldEvent::InvasionChanged {
            quest,
            totem: totem.prop,
            change: crate::invasions::InvasionChange::Running(state),
        })
    }

    /// `event` about the quest of the totem at `at` of the run woken at `origin` to the players
    /// who hold the quest: a room's every player, an adventure dungeon's the holders of its column
    /// ([`crate::kill_quests`]).
    pub(crate) fn quest_told(
        &self,
        origin: [i32; 3],
        at: [i32; 3],
        event: &WorldEvent,
    ) -> Vec<Outgoing> {
        let run = self.runs.runs.get(&origin);
        if run.is_some_and(|run| run.room.is_some() || run.five_star.is_some()) {
            self.to_all(event)
        } else {
            self.column_told(at, event)
        }
    }

    /// The Loot key or an interaction of the player of `session` at `now`. The waves of the totem
    /// `named`, or without one of the nearest, that may start within the dungeons'
    /// `interact_reach` begin. Else a Dark Heart's quest begins so ([`Instance::use_heart`]).
    /// `None` when none does (or the player is dead), so that a portal in reach takes the key.
    pub(crate) fn use_skulls(
        &mut self,
        session: SessionId,
        named: Option<EntityId>,
        now: Instant,
    ) -> Option<Vec<Outgoing>> {
        let reach = self.content().data.tuning().dungeons.interact_reach;
        let player = self.sim.players.get(&session)?;
        let at = player.position.to_array();
        if player.death.is_some() {
            return None;
        }
        let mut near: Vec<(f32, [i32; 3], EntityId)> = Vec::new();
        for (&origin, run) in &self.runs.runs {
            let totems = run.totems.iter();
            let totems = totems.filter(|totem| named.is_none_or(|named| totem.prop == named));
            let away = totems.map(|totem| (crate::mobs::distance(at, stand(totem.at)), totem));
            let within = away.filter(|(away, _)| *away <= reach);
            near.extend(within.map(|(away, totem)| (away, origin, totem.prop)));
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut near = near.into_iter();
        match near.find(|&(_, origin, prop)| self.may_start(origin, prop)) {
            Some((_, origin, prop)) => Some(self.wave(origin, prop, 0, now)),
            // Else a Dark Heart's quest (crate::dark_hearts).
            None => self.use_heart(session, named, now),
        }
    }

    /// The totems players' hits struck since the last call
    /// ([`crate::instance::Sim::struck_totems`]) start their waves at `now`.
    pub(crate) fn skulls_struck(&mut self, now: Instant) -> Vec<Outgoing> {
        let mut events = self.hearts_struck(now);
        for prop in std::mem::take(&mut self.sim.struck_totems) {
            let run = (self.sim.ents.prop.get(&prop)).and_then(|entry| entry.run.dungeon());
            if let Some(origin) = run.filter(|&origin| self.may_start(origin, prop)) {
                events.extend(self.wave(origin, prop, 0, now));
            } else if let Some((_, totem)) = self.standing(prop) {
                let (at, boss) = (totem.at, totem.boss);
                debug!(world = %self.id(), ?at, boss, "a struck totem may not start yet");
            }
        }
        events
    }

    /// Whether the totem `prop` of the room woken at `origin` may start: no wave of it runs, and at
    /// the boss spot every tag-3 quest of the room has ended.
    fn may_start(&self, origin: [i32; 3], prop: EntityId) -> bool {
        let Some(run) = self.runs.runs.get(&origin) else {
            return false;
        };
        let Some(totem) = run.totems.iter().find(|totem| totem.prop == prop) else {
            return false;
        };
        if totem.skulls.five_star.is_some_and(FiveStarRole::starts) {
            return run
                .five_star
                .as_ref()
                .is_some_and(|fs| fs.phase != FiveStarPhase::Active);
        }
        totem.wave.is_none() && unlocked(&run.totems, totem)
    }

    /// The wave `index` of the totem `prop` of the room woken at `origin` begins at `now` (module
    /// docs): its mobs, born within the world's `max_mobs`, to every player present.
    fn wave(
        &mut self,
        origin: [i32; 3],
        prop: EntityId,
        index: usize,
        now: Instant,
    ) -> Vec<Outgoing> {
        let run = self.runs.runs.get(&origin);
        let Some(totem) = run.and_then(|run| run.totems.iter().find(|t| t.prop == prop)) else {
            return Vec::new();
        };
        let (at, yaw, level) = (totem.at, totem.yaw, totem.level);
        let skulls = Arc::clone(&totem.skulls);
        if skulls.five_star.is_some_and(FiveStarRole::starts) {
            return self.activate_five_star(origin, prop, now);
        }
        if skulls.invasion.is_some() {
            return self.begin_invasion_quest(origin, prop, now);
        }
        if skulls.swarm.is_some() {
            return self.call_swarm(origin, prop, false, now);
        }
        let Some(wave) = skulls.waves(totem.boss).get(index) else {
            return Vec::new();
        };
        let content = std::sync::Arc::clone(self.content());
        let room_left = content
            .data
            .tuning()
            .world
            .max_mobs
            .saturating_sub(self.sim.mobs_held(false));
        let (count, reach) = (wave.mobs.len(), skulls.reach);
        let (places, yaw) = if wave.titan.is_some() {
            (vec![at; count], yaw)
        } else {
            (self.wave_places(at, reach, count), 0.0)
        };
        let mut born = Vec::new();
        let (class, adventure) = match self.runs.runs.get(&origin) {
            Some(run) => (Some(run.dungeon.class), run.room.is_none()),
            None => (None, false),
        };
        for (mob, cell) in wave.mobs.iter().zip(places).take(room_left) {
            let Some((seed, fights)) = self.wave_seed((&skulls, level), wave, mob) else {
                continue;
            };
            let view = self.born(&seed, stand(cell), cell, yaw, now);
            // A Titan is its room's boss.
            if let Some(mind) = self.sim.ents.brain.get_mut(&view.entity) {
                mind.boss_of = class.filter(|_| seed.boss);
            }
            born.push((view, fights));
        }
        if born.is_empty() && wave.titan.is_some() {
            // Else it would end at the next look and leave the vault for nothing.
            warn!(world = %self.id(), ?at, "a Pinnacle's Titan is not born; its skulls stay armed");
            return Vec::new();
        }
        if born.is_empty() && adventure {
            // Else its quest would end at the next look with no fight.
            debug!(world = %self.id(), ?at, "a wave's mobs find no room; its skulls stay armed");
            return Vec::new();
        }
        let mobs: Vec<EntityId> = born.iter().map(|(view, _)| view.entity).collect();
        debug!(world = %self.id(), ?at, index, mobs = mobs.len(), "a totem's wave");
        let mut change = None;
        if let Some(run) = self.runs.runs.get_mut(&origin) {
            run.mobs.extend(&mobs);
            if let Some(totem) = run.totems.iter_mut().find(|totem| totem.prop == prop) {
                let titan = wave.titan.is_some();
                let wave = Running {
                    index,
                    mobs: mobs.into_iter().map(|mob| (mob, false)).collect(),
                    since: now,
                    titan,
                    called: None,
                };
                change = Some(changed(totem, wave.stage()));
                if index == 0 {
                    totem.started = Some(now);
                }
                totem.wave = Some(wave);
            }
        }
        self.runs.started.get_or_insert(now);
        self.arm(prop, false);
        let floor = wave.titan.and_then(|floor| floor.checked_sub(1));
        let search = floor.and_then(|floor| TowerData::builtin().floors.get(floor)?.search);
        let mut told = Vec::new();
        for (view, fights) in &born {
            told.extend(self.birth_told(view, now));
            let (mob, mut due) = (view.entity, now + crate::dungeon_runs::ACTIVATE_AFTER);
            let mut fighting = false;
            if *fights {
                // Born fighting, it takes its target in its birth's frame, and its activation
                // comes at the next tick, before its first think (crate::mobs).
                let (sim, blocks) = self.sim_and_blocks();
                let target = sim.wake_fighting(&blocks, mob, now);
                told.extend(self.to_all(&WorldEvent::MobAwoke {
                    mob,
                    search,
                    target,
                }));
                (due, fighting) = (now, target.is_some());
            }
            self.runs.activations.push((due, mob, fighting));
        }
        told.extend(
            change
                .iter()
                .flat_map(|event| self.quest_told(origin, at, event)),
        );
        told
    }

    /// The totem `prop`'s body meets hits again when `armed`, else none.
    pub(crate) fn arm(&mut self, prop: EntityId, armed: bool) {
        let mask = if armed {
            armed_mask(self.content()).unwrap_or(0)
        } else {
            0
        };
        if let Some(body) = self.sim.ents.body.get_mut(&prop) {
            body.mask = mask;
        }
    }

    /// The seed of the mob `mob` of `wave` of `skulls` at `level`, and whether it is born
    /// fighting. A Titan is seeded as `!titan` seeds it, at the run's difficulty
    /// ([`crate::WorldContent::titan_seed`]), and wakes after tuning.yaml's `titan_wake_ms`. Else
    /// its stand-in is seeded. Any other is at the level and the wave's role.
    fn wave_seed(
        &self,
        (skulls, level): (&Skulls, u8),
        wave: &Wave,
        mob: &str,
    ) -> Option<(MobSeed, bool)> {
        let content = self.content();
        let at_level = |mob| {
            let mut seed = content.mob_seed(content.data.by_prefab(mob)?, level, wave.role);
            for tag in &skulls.tags {
                if !seed.tags.contains(tag) {
                    seed.tags.push(tag.clone());
                }
            }
            Some((seed, false))
        };
        let Some(floor) = wave.titan else {
            return at_level(mob);
        };
        let difficulty = self.pads().and_then(|pads| pads.difficulty());
        let Some((_, mut seed)) =
            difficulty.and_then(|difficulty| content.titan_seed(floor, difficulty))
        else {
            warn!(
                world = %self.id(),
                floor,
                "a Pinnacle's Titan cannot be born; the Dream Monster comes"
            );
            return at_level(&skulls.stand_in);
        };
        let sequences = seed.plan.as_ref().map_or(&[][..], |plan| &plan.sequences);
        let engine = sequences.iter();
        let engine = engine.filter(|sequence| sequence.moves.first().is_some_and(|mv| mv.engine));
        let (engine, sequences) = (engine.count(), sequences.len());
        info!(
            world = %self.id(),
            floor,
            titan = %seed.kind,
            sequences,
            engine,
            "a Pinnacle's Titan, its sequences, those on the engine"
        );
        seed.ai.wake = content.data.tuning().ai.titan_wake;
        Some((seed, true))
    }

    /// Where `count` mobs of a wave stand around the totem at `at`. They take the cells within
    /// `reach` on its level with a block under them and air at feet and head, nearest first.
    /// Those are cells that a walk from the totem over such cells side by side reaches (none
    /// behind a wall or a barricade). They are taken in turn when they are fewer, and the totem's
    /// own without any.
    pub(crate) fn wave_places(&self, at: [i32; 3], reach: i32, count: usize) -> Vec<[i32; 3]> {
        let [x, y, z] = at;
        let open = self.is_open();
        let solid = |dx, dy, dz| {
            let cell = self.cell_at(BlockPos::new(x + dx, y + dy, z + dz), open);
            cell.is_some_and(|cell| cell.is_solid())
        };
        let free = |[dx, dz]: [i32; 2]| {
            let within = dx.abs().max(dz.abs()) <= reach;
            within && solid(dx, -1, dz) && !solid(dx, 0, dz) && !solid(dx, 1, dz)
        };
        let (mut reached, mut edge) = (BTreeSet::from([[0, 0]]), vec![[0, 0]]);
        while let Some([dx, dz]) = edge.pop() {
            for side in [[dx + 1, dz], [dx - 1, dz], [dx, dz + 1], [dx, dz - 1]] {
                if free(side) && reached.insert(side) {
                    edge.push(side);
                }
            }
        }
        reached.remove(&[0, 0]);
        let mut free: Vec<[i32; 2]> = reached.into_iter().collect();
        free.sort_by_key(|&[dx, dz]| (dx * dx + dz * dz, dx, dz));
        if free.is_empty() {
            free.push([0, 0]);
        }
        let cells = free.iter().cycle().take(count);
        cells.map(|[dx, dz]| [x + dx, y, z + dz]).collect()
    }

    /// The Cursed Skulls of the run woken at `origin`, looked at at `now`. A wipe takes the
    /// waves' mobs away, with their casts and the mobs they own (a Pinnacle's without the
    /// casts, once its `wipe_after` passed). It arms their totems again. A wave whose mobs are
    /// all gone brings the next. After the last, its totem goes and its quest has ended.
    pub(crate) fn tick_skulls(&mut self, origin: [i32; 3], now: Instant) -> Vec<Outgoing> {
        let pads = self.pads().cloned();
        let run = self.runs.runs.get(&origin);
        let five_star_running = run
            .and_then(|r| r.five_star.as_ref())
            .is_some_and(|fs| fs.phase != FiveStarPhase::Idle);
        let five_star_expired = run.and_then(|r| r.five_star.as_ref()).is_some_and(|fs| {
            let limit = match fs.phase {
                FiveStarPhase::Idle => return false,
                FiveStarPhase::Active => fs.limit(),
                FiveStarPhase::Intermission => FIVE_STAR_INTERMISSION,
            };
            fs.phase_started
                .is_some_and(|s| now.saturating_duration_since(s) >= limit)
        });
        let Some(run) = run
            .filter(|run| five_star_running || run.totems.iter().any(|totem| totem.wave.is_some()))
        else {
            return Vec::new();
        };
        let present = self.players_in_run(run, pads.as_deref());
        if five_star_expired {
            return self.expire_five_star(origin, &present, now);
        }
        // The wave's fallen boss or mini bosses.
        let mut five_star_events = Vec::new();
        let fallen_fs_mobs: Vec<FiveStarMob> = {
            let ents = &self.sim.ents;
            let alive = |mob: EntityId| ents.brain.contains_key(&mob) && !ents.dead(mob);
            self.runs
                .runs
                .get_mut(&origin)
                .and_then(|r| r.five_star.as_mut())
                .filter(|fs| fs.phase == FiveStarPhase::Active && !fs.active_mobs.is_empty())
                .map(|fs| {
                    let mut dead = Vec::new();
                    fs.active_mobs.retain(|m| {
                        if alive(m.entity) {
                            true
                        } else {
                            dead.push(*m);
                            if !fs.done_quests.contains(&m.quest) {
                                fs.done_quests.push(m.quest);
                            }
                            false
                        }
                    });
                    dead
                })
                .unwrap_or_default()
        };
        if !fallen_fs_mobs.is_empty() {
            let mut prime_dead = Vec::new();
            for mob in fallen_fs_mobs {
                if !mob.boss {
                    let name = self.five_star_quest(origin, mob.at);
                    five_star_events.extend(self.credit_five_star_clear(
                        &present,
                        name,
                        ChestRole::QuestChest,
                        Cleared::Room,
                    ));
                    five_star_events.extend(self.five_star_sub_chest(origin, mob.at));
                    continue;
                }
                // Clear WorldHealth and despawn the boss entity immediately on death so the
                // client boss bar (and DPS meter mods) reset right away.
                if let Some(mind) = self.sim.ents.brain.get_mut(&mob.entity) {
                    mind.world_health = false;
                }
                prime_dead.push(mob.entity);
                // Credit QuestCompleted (Star Bar + Tome charge) and boss clear XP before the
                // keyed Sunder-Ark Cache spawns.
                five_star_events.extend(self.credit_five_star_clear(
                    &present,
                    None,
                    ChestRole::Large,
                    Cleared::Large,
                ));
                let vault = self.sim.ids.next();
                let entry = RunProp {
                    prop: Prop::FiveStarVault,
                    run: crate::dungeon_runs::RunKey::Dungeon(origin),
                    partner: None,
                };
                self.spawn_prop(vault, entry, stand(mob.at));
                self.lock_five_star_vault((vault, Prop::FiveStarVault), origin);
                if let Some(fs) = self
                    .runs
                    .runs
                    .get_mut(&origin)
                    .and_then(|r| r.five_star.as_mut())
                {
                    fs.boss_vault = Some(vault);
                }
                let shown = self.prop_shown(vault);
                five_star_events.extend(shown.iter().flat_map(|e| self.to_all(e)));
            }
            if !prime_dead.is_empty() {
                five_star_events.extend(self.sim.take_away(prime_dead, now));
                five_star_events.extend(self.tell_world_health());
            }
            let hud_state = self
                .runs
                .runs
                .get(&origin)
                .and_then(|r| r.five_star.as_ref())
                .map(|fs| {
                    (
                        fs.master_id,
                        fs.bounds,
                        fs.master_spot.0,
                        fs.round,
                        fs.phase_started.unwrap_or(now),
                        fs.round_quests.clone(),
                        fs.done_quests.clone(),
                        fs.active_totems.is_empty() && fs.active_mobs.is_empty(),
                    )
                });
            if let Some((
                master_id,
                bounds,
                boss_at,
                round,
                started,
                round_quests,
                done_quests,
                round_done,
            )) = hud_state
            {
                if round_done {
                    five_star_events
                        .extend(self.enter_five_star_intermission(origin, &present, now));
                } else {
                    let hud = WorldEvent::MasterQuestChanged {
                        master: master_id,
                        bounds,
                        center: stand(boss_at),
                        quests: round_quests,
                        done: done_quests,
                        wave: round,
                        started,
                        duration_s: self.five_star_limit(origin).as_secs_f64(),
                        remove: false,
                    };
                    five_star_events.extend(self.to_all(&hud));
                }
            }
        }
        if !self
            .runs
            .runs
            .get(&origin)
            .is_some_and(|run| run.totems.iter().any(|totem| totem.wave.is_some()))
        {
            return five_star_events;
        }
        let players = present
            .iter()
            .filter_map(|session| self.sim.players.get(session));
        let here: Vec<_> = players
            .map(|player| player.death.as_ref().map(|death| death.at))
            .collect();
        let wiped = !here.iter().any(Option::is_none);
        // A Pinnacle's wipe comes `wipe_after` after the room's last death.
        let last_death = here.into_iter().flatten().max();
        let Some(run) = self.runs.runs.get_mut(&origin) else {
            return Vec::new();
        };
        let ents = &self.sim.ents;
        let alive = |mob: &EntityId| ents.brain.contains_key(mob) && !ents.dead(*mob);
        let (mut gone, mut lifted) = (Vec::new(), Vec::new());
        let mut told = Vec::new();
        let mut next = Vec::new();
        let mut looted = Vec::new();
        let mut look_at = None;
        // The swarms that call again, each with whether mobs of it died.
        let mut calls = Vec::new();
        for totem in &mut run.totems {
            let Some(wave) = &mut totem.wave else {
                continue;
            };
            let titan_wipe = last_death.map_or(now, |at| at + totem.skulls.wipe_after);
            if wiped && wave.titan && now < titan_wipe {
                look_at = Some(titan_wipe);
            } else if wiped {
                let mobs = wave.mobs.iter().map(|&(mob, _)| mob).filter(alive);
                if wave.titan {
                    lifted.extend(mobs);
                } else {
                    gone.extend(mobs);
                }
                next.push((totem.prop, None));
                continue;
            }
            let mut places = Vec::new();
            for (at, (mob, died)) in wave.mobs.iter_mut().enumerate() {
                if !*died && !alive(mob) {
                    *died = true;
                    places.push(at);
                }
            }
            let (index, count) = (wave.index, wave.mobs.len());
            let rolls = totem
                .skulls
                .waves(totem.boss)
                .get(index)
                .map(|wave| &wave.loot);
            if let Some(rolls) = rolls.filter(|rolls| !rolls.is_empty()) {
                let dead = places
                    .iter()
                    .map(|&place| (wave.mobs[place].0, rolls.clone()));
                looted.extend(dead);
            }
            let swarm = totem.skulls.swarm.as_ref();
            let over = match (&wave.called, &totem.skulls.invasion, swarm) {
                (Some(called), Some(colosseum), _) => {
                    called.won(colosseum, &wave.mobs, wave.since, now)
                }
                (.., Some(swarm)) => crate::kill_quests::swarm_won(swarm, &wave.mobs),
                _ => wave.mobs.iter().all(|&(_, died)| died),
            };
            if swarm.is_some() {
                // A swarm tells its deaths with its next call (crate::kill_quests).
                if !over {
                    calls.push((totem.prop, !places.is_empty()));
                }
            } else if !places.is_empty() {
                let event = match &wave.called {
                    // The Colosseum's quest counts its invaders and golems instead (crate::invasions).
                    Some(called) => {
                        let gone = places.iter().map(|&place| wave.mobs[place].0).collect();
                        WorldEvent::InvasionChanged {
                            quest: totem.quest,
                            totem: totem.prop,
                            change: called.gone(gone, &wave.mobs),
                        }
                    }
                    None => {
                        let killed = Stage::Killed {
                            index,
                            count,
                            places,
                        };
                        changed(totem, killed)
                    }
                };
                told.push((totem.at, event));
            }
            if over {
                next.push((totem.prop, Some(index + 1)));
            }
        }
        // A pending wipe is looked at when it is due.
        if let Some(due) = look_at {
            let next = self.runs.next_check.map_or(due, |next| next.min(due));
            self.runs.next_check = Some(next);
        }
        // A wipe's mobs go with the mobs they own and what all of them cast; a Pinnacle's casts
        // stay.
        let mut events = five_star_events;
        events.extend(self.sim.take_away(gone, now));
        events.extend(self.sim.take_away_leaving_casts(lifted, now));
        let difficulty = pads.as_ref().and_then(|pads| pads.difficulty());
        for (mob, rolls) in looted {
            let (Some(at), Some(difficulty)) = (self.boss_fell(Some(mob), now), difficulty) else {
                continue;
            };
            let loot = present.iter().map(|&owner| WaveLoot {
                owner,
                at,
                rolls: rolls.clone(),
                difficulty,
            });
            self.runs.wave_loot.extend(loot);
        }
        events.extend(
            told.iter()
                .flat_map(|(at, event)| self.quest_told(origin, *at, event)),
        );
        for (prop, index) in next {
            let run = self.runs.runs.get_mut(&origin);
            let totem = run.and_then(|run| run.totems.iter_mut().find(|totem| totem.prop == prop));
            let Some(totem) = totem else {
                continue;
            };
            let (at, armed_again) = (totem.at, waiting(totem));
            let ran = totem.wave.take();
            let (skulls, boss, quest) = (Arc::clone(&totem.skulls), totem.boss, totem.quest);
            match index {
                None => {
                    totem.started = None;
                    debug!(world = %self.id(), ?at, "a wipe; the totem is armed again");
                    self.arm(prop, true);
                    events.extend(self.quest_told(origin, at, &armed_again));
                }
                Some(index) if index < skulls.waves(boss).len() => {
                    events.extend(self.wave(origin, prop, index, now));
                }
                Some(_) if skulls.five_star == Some(FiveStarRole::Round) => {
                    events.extend(self.finish_five_star_totem(origin, prop, &present, now));
                }
                Some(_) => {
                    // The Colosseum's invaders still alive leave its count (crate::invasions).
                    if let Some(ran) = ran.filter(|ran| ran.called.is_some()) {
                        let ended = (prop, quest, at);
                        events.extend(self.end_invasion(origin, ended, &ran.mobs));
                    }
                    events.extend(self.end_quest(origin, prop, skulls.rewards_at(at)));
                }
            }
        }
        for (prop, died) in calls {
            events.extend(self.call_swarm(origin, prop, died, now));
        }
        events.extend(self.call_invaders(origin, now));
        events
    }

    /// The players in the run `run`: a room's in its room, an adventure dungeon's within the
    /// dungeons' `wake_reach` of it.
    pub(crate) fn players_in_run(
        &self,
        run: &Run,
        pads: Option<&crate::pads::Pads>,
    ) -> Vec<SessionId> {
        let reach = self.content().data.tuning().dungeons.wake_reach;
        let inside = |player: &crate::instance::Player| match (run.room, pads) {
            (Some(room), Some(pads)) => pads.room_at(player.position.x) == Some(room),
            (Some(_), None) => false,
            (None, _) => {
                let [x, _, z] = player.position.to_array().map(|v| v.floor() as i32);
                run.dungeon.covers(x, z, reach)
            }
        };
        let players = self.sim.players.iter().filter(|(_, player)| inside(player));
        players.map(|(&session, _)| session).collect()
    }

    /// The quest of the totem `prop` of the run woken at `origin` has ended, its rewards at
    /// `rewards`: its totem goes.
    fn end_quest(&mut self, origin: [i32; 3], prop: EntityId, rewards: [f32; 3]) -> Vec<Outgoing> {
        let Some(run) = self.runs.runs.get_mut(&origin) else {
            return Vec::new();
        };
        let Some(index) = run.totems.iter().position(|totem| totem.prop == prop) else {
            return Vec::new();
        };
        let totem = run.totems.remove(index);
        let last = !totem.boss && run.totems.iter().all(|other| other.boss);
        let freed: Vec<EntityId> = if last {
            run.totems.iter().map(|totem| totem.prop).collect()
        } else {
            Vec::new()
        };
        let room = run.room;
        if room.is_some() {
            run.ended_quests.push(totem.clone());
        }
        self.runs.ended.insert(totem.at);
        debug!(world = %self.id(), at = ?totem.at, "a totem's quest ended");
        // The Colosseum's skull's cell goes with it (crate::invasions).
        let unanchored = match totem.skulls.invasion {
            Some(_) => self.stand_skull_cell(totem.at, None),
            None => Vec::new(),
        };
        let Some(position) = self.sim.remove_prop(prop) else {
            return unanchored;
        };
        let removed = WorldEvent::PropRemoved {
            entity: prop,
            position,
        };
        if room.is_none() {
            let mut told = self.to_all(&removed);
            told.extend(unanchored);
            return told;
        }
        let granted = Some(rewards);
        let mut told = vec![changed(&totem, Stage::Ended { granted })];
        if !totem.boss {
            let chest = self.sim.ids.next();
            let entry = RunProp {
                prop: Prop::QuestChest,
                run: crate::dungeon_runs::RunKey::Dungeon(origin),
                partner: None,
            };
            self.spawn_prop(chest, entry, rewards);
            debug!(world = %self.id(), at = ?rewards, "a quest's chest");
            told.extend(self.prop_shown(chest));
        }
        told.push(removed);
        told.extend(freed.into_iter().flat_map(|prop| self.quest_shown(prop)));
        let mut events: Vec<Outgoing> = told.iter().flat_map(|event| self.to_all(event)).collect();
        if !totem.boss {
            let (name, chest) = (totem.skulls.name(false), Some(ChestRole::QuestChest));
            events.extend(self.quest_completed(origin, name, chest));
        }
        events
    }

    /// A quest of the run woken at `origin` ended. Its end is credited, `$Quest_Complete` told, to
    /// each player in the run, with its `name` and the role of the chest it left
    /// ([`WorldEvent::QuestCompleted`]). A room's are the players in its room, an adventure
    /// dungeon's those in it.
    pub(crate) fn quest_completed(
        &self,
        origin: [i32; 3],
        name: Option<&str>,
        chest: Option<ChestRole>,
    ) -> Vec<Outgoing> {
        let Some(run) = self.runs.runs.get(&origin) else {
            return Vec::new();
        };
        let players = match run.room {
            Some(_) => self.players_in_run(run, self.pads().map(|pads| &**pads)),
            None => self.players_in_dungeons(&[origin]),
        };
        let players = players.into_iter().filter_map(|session| {
            let player = self.sim.players.get(&session)?.entity;
            let done = WorldEvent::QuestCompleted {
                player,
                name: name.map(str::to_owned),
                chest,
            };
            Some(Outgoing::new(session, done))
        });
        players.collect()
    }

    /// The waves' loot due since the last call.
    pub(crate) fn take_wave_loot(&mut self) -> Vec<WaveLoot> {
        std::mem::take(&mut self.runs.wave_loot)
    }

    /// Five-star wave and completion acts due since the last call.
    pub(crate) fn take_five_star_acts(&mut self) -> Vec<(SessionId, crate::Act)> {
        std::mem::take(&mut self.runs.five_star_acts)
    }

    /// The dead players a wave holds: those who died in a room during the wave
    /// running there.
    pub(crate) fn held_by_waves(&self) -> BTreeSet<SessionId> {
        let Some(pads) = self.pads() else {
            return BTreeSet::new();
        };
        let runs = self.runs.runs.values();
        let waves = runs.flat_map(|run| {
            let totems = run.totems.iter();
            totems.filter_map(move |totem| Some((run.room?, totem.wave.as_ref()?.since)))
        });
        let waves: Vec<(usize, Instant)> = waves.collect();
        let players = self.sim.players.iter();
        let held = players.filter(|(_, player)| {
            let room = pads.room_at(player.position.x);
            player.death.as_ref().is_some_and(|death| {
                let during =
                    |&(at, since): &(usize, Instant)| Some(at) == room && death.at >= since;
                waves.iter().any(during)
            })
        });
        held.map(|(&session, _)| session).collect()
    }

    /// Whether the Titan of a running wave died or went since the last look.
    pub(crate) fn titan_fell(&self) -> bool {
        let ents = &self.sim.ents;
        let runs = self.runs.runs.values();
        let waves = runs.flat_map(|run| run.totems.iter().filter_map(|totem| totem.wave.as_ref()));
        let mut titans = waves.filter(|wave| wave.titan).flat_map(|wave| &wave.mobs);
        titans.any(|&(mob, told)| !told && (!ents.brain.contains_key(&mob) || ents.dead(mob)))
    }

    /// The dead a Pinnacle's server raises itself, at `now`: those taken
    /// [`RAISE_AFTER`] ago live again where they went; then each dead player in a Pinnacle that
    /// no wave holds goes to its room's arrival, its `wipe_after` after its death.
    pub(crate) fn raise_dead(&mut self, now: Instant) -> Vec<Outgoing> {
        let raising = std::mem::take(&mut self.runs.raising);
        let (due, waiting): (Vec<_>, Vec<_>) = raising.into_iter().partition(|&(at, _)| at <= now);
        self.runs.raising = waiting;
        let mut events = Vec::new();
        for (_, session) in due {
            events.extend(self.live_again(session, None, now));
        }
        let Some(pads) = self.pads().cloned() else {
            return events;
        };
        let held = self.held_by_waves();
        let mut taken = Vec::new();
        for (&session, player) in &mut self.sim.players {
            let room = pads.run_at(player.position.x);
            let (Some(death), Some(room)) = (player.death.as_ref(), room) else {
                continue;
            };
            let waits = self
                .runs
                .raising
                .iter()
                .any(|&(_, raised)| raised == session);
            let due = death.at + room.skulls.wipe_after;
            if !room.skulls.is_pinnacle() || waits || held.contains(&session) || now < due {
                continue;
            }
            let [x, y, z] = room.arrival;
            player.position = crate::geom::Position::new(x, y, z);
            taken.push((session, player.entity, player.position));
        }
        for (session, entity, spawn) in taken {
            debug!(world = %self.id(), player = %entity, "a Pinnacle's dead is taken to be raised");
            self.runs.raising.push((now + RAISE_AFTER, session));
            events.extend(self.to_all(&WorldEvent::PlayerTaken { entity, spawn }));
        }
        events
    }
}

#[cfg(test)]
mod five_star_tests {
    use super::*;

    #[test]
    fn plan_picks_five_fixed_rooms_and_valid_boss() {
        let spots = [
            [10, 80, 10],
            [20, 80, 10],
            [30, 80, 10],
            [10, 80, 20],
            [20, 80, 20],
            [30, 80, 20],
        ];
        let (boss, rooms) = plan_five_star_run([0, 80, 0], &spots);
        assert!(FIVE_STAR_BOSS_PREFABS.contains(&boss.as_str()));
        assert_eq!(rooms.len(), 5);
        // Deterministic across calls for the same dungeon origin.
        let (boss2, rooms2) = plan_five_star_run([0, 80, 0], &spots);
        assert_eq!(boss, boss2);
        assert_eq!(rooms, rooms2);
        // Every boss prefab exists in builtin mobs.yaml.
        let data = crate::data::Data::builtin();
        for &prefab in FIVE_STAR_BOSS_PREFABS {
            assert!(data.by_prefab(prefab).is_some(), "missing {prefab}");
        }
    }

    #[test]
    fn boss_waves_are_prime() {
        assert!(!is_prime(1));
        assert!(is_prime(2));
        assert!(is_prime(3));
        assert!(!is_prime(4));
        assert!(is_prime(5));
        assert!(!is_prime(6));
        assert!(is_prime(7));
        assert!(is_prime(73));
        assert!(is_prime(113));
    }

    /// The Dark of recorded births at zone level 13 (7,620), by wave.
    #[test]
    fn boss_waves_darken_later_mobs() {
        let data = crate::data::Data::builtin();
        let born = |mob: &str, role, round| {
            let prefab = libretrv_content::tables::Prefab {
                path: mob.to_owned(),
                ..Default::default()
            };
            let mut seed = MobSeed::of_tier(mob, data, 13, role, Some(&prefab));
            five_star_mob(&mut seed, data, 13, round);
            seed
        };
        let swarm = format!("npc/{FIVE_STAR_SWARM_MOB}");
        for (wave, dark) in [
            (1, 7848.6),
            (4, 8153.4),
            (10, 8610.6),
            (28, 10439.4),
            (90, 21564.6),
        ] {
            let seed = born(&swarm, MobRole::Swarmer, wave);
            assert!(
                (seed.stats.stat(crate::combat::DARK) - dark).abs() < 0.1,
                "wave {wave}"
            );
            assert_eq!(seed.max_health, 4_875_000.0);
            assert_eq!(seed.stats.stat(crate::combat::OUTGOING_DAMAGE), 5400.0);
        }
        for (wave, dark) in [(2, 8382.0), (89, 21945.6)] {
            let seed = born(FIVE_STAR_BOSS_PREFABS[2], MobRole::FiveStarBoss, wave);
            assert!(
                (seed.stats.stat(crate::combat::DARK) - dark).abs() < 0.1,
                "wave {wave}"
            );
            assert!((seed.max_health - 220_350_000.0).abs() < 1.0);
        }
        let last = born(&swarm, MobRole::Swarmer, 7);
        assert!(
            last.tags
                .iter()
                .any(|tag| tag == "gl_5star_wavebuff_prime_04")
        );
        assert!(
            !last
                .tags
                .iter()
                .any(|tag| tag == "gl_5star_wavebuff_prime_05")
        );
    }
}
