//! data/challenges.yaml and the hourly schedule it makes of the install's challenges.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use libretrv_content::tables::{ChallengeGoal, Challenges, Claims};
use libretrv_world::data::MobId;
use libretrv_world::dungeon_runs::ChestRole;
use libretrv_world::rampages::Rampage;
use libretrv_world::worlds::{Biome, ZoneLevel};
use serde::Deserialize;
use tracing::{info, warn};

pub(crate) const CHALLENGES_YAML: &str = include_str!("../../../../../data/challenges.yaml");

const DAY_S: u32 = 86_400;
const DAY_MS: i64 = 86_400_000;

/// When a Trove day starts, 11:00 UTC, ms.
const DAY_STARTS_MS: i64 = 11 * 3_600_000;

/// The zone levels the points table covers, 0 Novice to 15 Uber 12.
const LEVELS: usize = 16;

/// data/challenges.yaml (the file's comments say what each row does).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChallengesData {
    /// Seconds from one run's start to the next.
    pub period_s: u32,
    /// Seconds past the period's start a run starts.
    pub starts_s: u32,
    /// Seconds a run lasts.
    pub lasts_s: u32,
    /// What a day's runs are dealt from.
    pub daily: Daily,
    /// Trove Friday's Rampages, between its other runs.
    pub friday: Friday,
    /// The TRV mastery level a player takes part from.
    pub min_mastery: u32,
    /// What one dungeon cleared gives, by zone level.
    pub points: Vec<i64>,
    /// The chests that count as a dungeon cleared.
    pub roles: Vec<ChestRole>,
    /// By status level, the zone level a status of that level and up counts from.
    pub gates: BTreeMap<i64, u8>,
    /// The bonus classes each player draws a run.
    pub bonus_classes: usize,
    /// What a bonus class multiplies the points by.
    pub bonus_factor: i64,
    /// The kill challenges that are Rampages (`libretrv_world::rampages`).
    pub rampages: BTreeMap<String, RampageRow>,
    /// The keys taken out of the rotation.
    pub off: Vec<String>,
    /// The keys kept to worlds of these zone levels, from and to.
    pub tiers: BTreeMap<String, [u8; 2]>,
}

/// The bag each Trove day shuffles and deals its runs from (`daily`).
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Daily {
    /// How often each dungeon challenge is in it.
    pub each_dungeon: usize,
    /// How many coin games are in it.
    pub games: usize,
    /// How many Rampages are in it; none on a Friday.
    pub rampages: usize,
}

/// Friday's Rampages (`friday`): one each `every_s`, `starts_s` past one of its periods.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Friday {
    pub every_s: u32,
    pub starts_s: u32,
}

/// A Rampage of data/challenges.yaml.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RampageRow {
    /// The tag of the zones it comes to.
    pub zone: String,
    /// Its bosses in turn, roster names.
    pub bosses: Vec<String>,
}

impl ChallengesData {
    /// The data file built into the binary.
    pub fn builtin() -> &'static Self {
        static BUILTIN: LazyLock<ChallengesData> = LazyLock::new(|| {
            ChallengesData::parse(CHALLENGES_YAML).expect("built-in challenges data")
        });
        &BUILTIN
    }

    /// The data file trvd started with (`crate::data_files`).
    pub fn at_start() -> &'static Self {
        static AT_START: LazyLock<ChallengesData> = LazyLock::new(|| {
            let text = libretrv_world::start_data::text("challenges.yaml", CHALLENGES_YAML);
            ChallengesData::parse(text).expect("challenges data checked at the start")
        });
        &AT_START
    }

    /// The challenge data of `text`; a period of 0, a run longer than its period, a start past
    /// it, a points table not of 16 levels, a factor below 1 or a tier past Uber 12 refuses it.
    pub fn parse(text: &str) -> Result<Self, String> {
        let data: Self = serde_norway::from_str(text).map_err(|error| error.to_string())?;
        let top = ZoneLevel::MAX.get();
        let wrong = if data.period_s == 0 || data.lasts_s == 0 || data.lasts_s > data.period_s {
            Some("a run must last from 1 s to its period".to_owned())
        } else if data.starts_s >= data.period_s {
            Some("a run must start within its period".to_owned())
        } else if !DAY_S.is_multiple_of(data.period_s) {
            Some("the period must divide a day".to_owned())
        } else if data.friday.every_s == 0
            || !DAY_S.is_multiple_of(data.friday.every_s)
            || !data.friday.every_s.is_multiple_of(data.period_s)
            || data.friday.starts_s >= data.period_s
        {
            Some("friday: every_s of whole periods in a day, a start within a period".to_owned())
        } else if data.points.len() != LEVELS {
            Some(format!(
                "points holds {} levels, not {LEVELS}",
                data.points.len()
            ))
        } else if data.bonus_factor < 1 {
            Some("the bonus factor is below 1".to_owned())
        } else if data.gates.values().any(|&level| level > top) {
            Some("a gate names a zone level past Uber 12".to_owned())
        } else {
            let bad = data
                .tiers
                .iter()
                .find(|(_, [from, to])| from > to || *to > top);
            bad.map(|(key, _)| format!("the tiers of {key} are not two zone levels in order"))
        };
        wrong.map_or(Ok(data), Err)
    }
}

/// One challenge of the rotation.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Rotating {
    key: String,
    /// The biomes a dungeon cleared counts in; empty for any.
    biomes: Vec<Biome>,
    /// The zone levels of the worlds it runs in, from and to; `None` for every world.
    tiers: Option<[u8; 2]>,
    kind: Kind,
}

/// How a challenge of the rotation is played.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    /// Dungeons cleared.
    Dungeons,
    /// A coin game, played in its own world through the hub's portal.
    Game,
    /// Bosses killed as they come.
    Rampage(Rampage),
}

/// A [`Kind`] without what it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KindOf {
    Dungeons,
    Game,
    Rampage,
}

impl Kind {
    fn of(&self) -> KindOf {
        match self {
            Self::Dungeons => KindOf::Dungeons,
            Self::Game => KindOf::Game,
            Self::Rampage(_) => KindOf::Rampage,
        }
    }
}

/// Whether the Trove day `day` since 1970 is a Friday.
fn is_friday(day: i64) -> bool {
    (day + 3).rem_euclid(7) == 4
}

impl Rotating {
    fn fits(&self, tier: Option<ZoneLevel>) -> bool {
        match (self.tiers, tier) {
            (None, _) => true,
            (Some([from, to]), Some(tier)) => (from..=to).contains(&tier.get()),
            (Some(_), None) => false,
        }
    }
}

/// A run of a challenge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// The challenge key.
    pub key: String,
    /// The start, Unix ms: the run id (0x250 f4, 0x24E f5).
    pub starts_ms: i64,
    /// The end, Unix ms.
    pub ends_ms: i64,
}

/// An admin's hold on the schedule, one cell shared by every host
/// so that every world, a world made later too, sees it at its next tick ([`Schedule::run_with`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Override {
    /// The schedule runs as it is.
    #[default]
    None,
    /// A run an admin started (`challenge.start`): on in every hub and adventure world until its
    /// own end, whatever the schedule says.
    Run(Run),
    /// The schedule stopped (`challenge.stop`) until `until_ms`, the end of the run it stopped.
    Stopped {
        /// Unix ms.
        until_ms: i64,
    },
}

/// The hourly schedule: the data's timing and scoring and the rotation built from the install's
/// table, once at startup.
#[derive(Debug, Clone)]
pub struct Schedule {
    data: ChallengesData,
    rotation: Vec<Rotating>,
}

/// SplitMix64's mix of `x` (Steele, Lea and Flood's constants): an even draw per period that
/// every world makes alike, and a player's bonus classes.
pub(crate) fn splitmix64(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// `drawn` as one of `count` places, `None` of none.
fn pick(drawn: u64, count: usize) -> Option<usize> {
    let count = u64::try_from(count).ok()?;
    usize::try_from(drawn.checked_rem(count)?).ok()
}

impl Schedule {
    /// A schedule that runs nothing, a world host's until it is given trvd's.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            data: ChallengesData::builtin().clone(),
            rotation: Vec::new(),
        }
    }

    /// The schedule of `data` over the table `challenges`, in the table's order. It holds every
    /// `quest` whose biome paths name a trvd biome and every `minigame` that `plays` takes (a
    /// coin game whose map trvd has). Its levels' claims are templates of `claims`. Those `off`
    /// are left out.
    #[must_use]
    pub fn new(
        data: &ChallengesData,
        challenges: &Challenges,
        claims: &Claims,
        plays: &dyn Fn(&str) -> bool,
        mob: &dyn Fn(&str) -> Option<MobId>,
    ) -> Self {
        let off = |key: &str| data.off.iter().any(|off| off.eq_ignore_ascii_case(key));
        let tiers = |key: &str| {
            let row = data
                .tiers
                .iter()
                .find(|(of, _)| of.eq_ignore_ascii_case(key));
            row.map(|(_, tiers)| *tiers)
        };
        for key in data.off.iter().chain(data.tiers.keys()) {
            if challenges.get(key).is_none() {
                warn!(%key, "a challenge data key the install's table lacks, ignored");
            }
        }
        let mut rotation = Vec::new();
        let mut other_kinds = 0;
        let template = |claim: &str| claims.get(claim).is_some_and(|c| !c.object.is_empty());
        for challenge in &challenges.list {
            let key = challenge.key.as_str();
            let paid = !challenge.levels.is_empty()
                && challenge.levels.iter().all(|level| template(&level.claim));
            if matches!(challenge.goal, ChallengeGoal::Minigame { .. }) && plays(key) {
                if off(key) {
                    warn!(%key, "a challenge taken off by data/challenges.yaml, left out");
                } else if !paid {
                    warn!(%key, "a coin game whose tiers pay no template claim, left out");
                } else {
                    let tiers = tiers(key);
                    let key = key.to_owned();
                    let biomes = Vec::new();
                    let kind = Kind::Game;
                    rotation.push(Rotating {
                        key,
                        biomes,
                        tiers,
                        kind,
                    });
                }
                continue;
            }
            let row = (data.rampages.iter()).find(|(of, _)| of.eq_ignore_ascii_case(key));
            if let (ChallengeGoal::Kill { .. }, Some((_, row))) = (&challenge.goal, row) {
                let bosses: Option<Vec<MobId>> = row.bosses.iter().map(|name| mob(name)).collect();
                let bosses = bosses.filter(|bosses| !bosses.is_empty());
                match bosses {
                    Some(bosses) if paid && !off(key) => rotation.push(Rotating {
                        key: key.to_owned(),
                        biomes: Vec::new(),
                        tiers: tiers(key),
                        kind: Kind::Rampage(Rampage {
                            bosses,
                            zone: row.zone.clone(),
                        }),
                    }),
                    _ if off(key) => {
                        warn!(%key, "a challenge taken off by data/challenges.yaml, left out");
                    }
                    _ => warn!(%key, "a rampage without its bosses or claims, left out"),
                }
                continue;
            }
            let ChallengeGoal::Quest { biomes: paths } = &challenge.goal else {
                other_kinds += 1;
                continue;
            };
            let mut biomes: Vec<Biome> = paths
                .iter()
                .filter_map(|path| Biome::of_official_path(path))
                .collect();
            biomes.sort_unstable();
            biomes.dedup();
            if off(key) {
                warn!(%key, "a challenge taken off by data/challenges.yaml, left out");
            } else if biomes.is_empty() && !paths.is_empty() {
                warn!(%key, "a dungeon challenge of no trvd biome, left out");
            } else if !paid {
                warn!(%key, "a dungeon challenge whose tiers pay no template claim, left out");
            } else {
                let tiers = tiers(key);
                let key = key.to_owned();
                let kind = Kind::Dungeons;
                rotation.push(Rotating {
                    key,
                    biomes,
                    tiers,
                    kind,
                });
            }
        }
        info!(
            rotation = rotation.len(),
            games = rotation.iter().filter(|r| r.kind == Kind::Game).count(),
            other_kinds,
            "the hourly challenges trvd runs (the Geodes' rampage and the games trvd lacks not run)"
        );
        Self {
            data: data.clone(),
            rotation,
        }
    }

    /// The run on at `now_ms` in a world of zone level `tier`, `None` for the hub. Each Trove day
    /// shuffles its bag (data/challenges.yaml `daily`) and deals it a period each, the same for
    /// every world; a Friday's holds no Rampage, which come between its runs instead (`friday`).
    /// A key with a `tiers` row fits only in its tiers, never the hub: elsewhere another of its
    /// kind runs, else any that fits. `None` between runs and when no key fits.
    #[must_use]
    pub fn run_at(&self, now_ms: i64, tier: Option<ZoneLevel>) -> Option<Run> {
        let lasts = self.lasts_ms();
        let hourly = self.period_at(now_ms);
        let (dealt, starts_ms) = if now_ms - hourly < lasts {
            (self.dealt(hourly)?, hourly)
        } else {
            let mut friday = self.friday_near(now_ms);
            let on = friday.find(|&start| (start..start + lasts).contains(&now_ms))?;
            let rampages = self.of_kind(KindOf::Rampage);
            let drawn = splitmix64(on.cast_unsigned());
            (*rampages.get(pick(drawn, rampages.len())?)?, on)
        };
        let rotating = if dealt.fits(tier) {
            dealt
        } else {
            let fitting: Vec<_> = self.rotation.iter().filter(|r| r.fits(tier)).collect();
            let alike: Vec<_> = (fitting.iter().copied())
                .filter(|r| r.kind.of() == dealt.kind.of())
                .collect();
            let among = if alike.is_empty() { fitting } else { alike };
            let drawn = splitmix64(starts_ms.cast_unsigned());
            *among.get(pick(drawn, among.len())?)?
        };
        Some(Run {
            key: rotating.key.clone(),
            starts_ms,
            ends_ms: starts_ms + lasts,
        })
    }

    /// The rotation's challenges of `kind`.
    fn of_kind(&self, kind: KindOf) -> Vec<&Rotating> {
        (self.rotation.iter())
            .filter(|r| r.kind.of() == kind)
            .collect()
    }

    /// What the period starting at `starts_ms` is dealt from its day's bag, which starts again
    /// when it is shorter than the day.
    fn dealt(&self, starts_ms: i64) -> Option<&Rotating> {
        let day = (starts_ms - DAY_STARTS_MS).div_euclid(DAY_MS);
        let into = (starts_ms - DAY_STARTS_MS).rem_euclid(DAY_MS);
        let turn = usize::try_from(into / (i64::from(self.data.period_s) * 1000)).ok()?;
        let mut drawn = splitmix64(day.cast_unsigned());
        let mut shuffle = |bag: &mut Vec<&Rotating>| {
            for last in (1..bag.len()).rev() {
                drawn = splitmix64(drawn);
                bag.swap(last, pick(drawn, last + 1).unwrap_or(last));
            }
        };
        let daily = self.data.daily;
        let mut games = self.of_kind(KindOf::Game);
        shuffle(&mut games);
        let dungeons = self.of_kind(KindOf::Dungeons);
        let count = dungeons.len() * daily.each_dungeon;
        let mut bag: Vec<_> = dungeons.into_iter().cycle().take(count).collect();
        bag.extend(games.into_iter().cycle().take(daily.games));
        if !is_friday(day) || bag.is_empty() {
            let rampages = self.of_kind(KindOf::Rampage);
            bag.extend(rampages.into_iter().cycle().take(daily.rampages));
        }
        shuffle(&mut bag);
        bag.get(turn.checked_rem(bag.len())?).copied()
    }

    /// The starts of the Friday Rampages of the days from `now_ms`'s to the next week's, in order.
    fn friday_near(&self, now_ms: i64) -> impl Iterator<Item = i64> + use<> {
        let friday = self.data.friday;
        let period = i64::from(self.data.period_s) * 1000;
        let every = i64::from(friday.every_s) * 1000;
        let starts = i64::from(friday.starts_s) * 1000;
        let any = self.data.daily.rampages > 0 && !self.of_kind(KindOf::Rampage).is_empty();
        let day = (now_ms - DAY_STARTS_MS).div_euclid(DAY_MS);
        (day..=day + 7)
            .filter(move |&day| any && is_friday(day))
            .flat_map(move |day| {
                (0..DAY_MS / every).map(move |turn| {
                    let from = day * DAY_MS + DAY_STARTS_MS + turn * every;
                    let drawn = splitmix64(from.cast_unsigned()) % (every / period).cast_unsigned();
                    from + drawn.cast_signed() * period + starts
                })
            })
    }

    /// The run on at `now_ms` in a world of zone level `tier` under the admin's hold `held`: its
    /// run while that is on, nothing while the schedule is stopped, else [`Schedule::run_at`].
    #[must_use]
    pub fn run_with(&self, held: &Override, now_ms: i64, tier: Option<ZoneLevel>) -> Option<Run> {
        match held {
            Override::Run(run) if now_ms < run.ends_ms => Some(run.clone()),
            Override::Stopped { until_ms } if now_ms < *until_ms => None,
            _ => self.run_at(now_ms, tier),
        }
    }

    /// When the run of the period `now_ms` is in starts, Unix ms.
    fn period_at(&self, now_ms: i64) -> i64 {
        let period = i64::from(self.data.period_s) * 1000;
        let offset = i64::from(self.data.starts_s) * 1000;
        (now_ms - offset).div_euclid(period) * period + offset
    }

    /// How long a scheduled run lasts, ms.
    #[must_use]
    pub fn lasts_ms(&self) -> i64 {
        i64::from(self.data.lasts_s) * 1000
    }

    /// When the scheduled run on at `now_ms` ends, `None` between runs.
    #[must_use]
    pub fn window_ends(&self, now_ms: i64) -> Option<i64> {
        let lasts = self.lasts_ms();
        let on = std::iter::once(self.period_at(now_ms)).chain(self.friday_near(now_ms));
        on.map(|start| (start, start + lasts))
            .find(|&(start, end)| (start..end).contains(&now_ms))
            .map(|(_, end)| end)
    }

    /// The next scheduled start after `now_ms`, Unix ms.
    #[must_use]
    pub fn next_start(&self, now_ms: i64) -> i64 {
        let next = self.period_at(now_ms) + i64::from(self.data.period_s) * 1000;
        let friday = self.friday_near(now_ms).find(|&start| start > now_ms);
        friday.map_or(next, |start| start.min(next))
    }

    /// What one dungeon cleared gives in a world of zone level `tier`.
    #[must_use]
    pub fn points(&self, tier: ZoneLevel) -> i64 {
        self.data.points[usize::from(tier.get())]
    }

    /// Whether a chest of `role` counts as a dungeon cleared.
    #[must_use]
    pub fn counts(&self, role: ChestRole) -> bool {
        self.data.roles.contains(&role)
    }

    /// Whether a status at `level` counts in a world of zone level `tier`
    /// (`FUN_140635940`).
    #[must_use]
    pub fn gate_ok(&self, level: i64, tier: ZoneLevel) -> bool {
        (self.data.gates.iter())
            .filter(|&(&from, _)| level >= from)
            .all(|(_, &zone)| tier.get() >= zone)
    }

    /// The biomes a dungeon cleared counts in for the rotation's `key`, empty for any; `None`
    /// for a key not in the rotation, and for a coin game, where no dungeon counts.
    #[must_use]
    pub fn biomes(&self, key: &str) -> Option<&[Biome]> {
        let rotating = self
            .rotation
            .iter()
            .find(|r| r.key.eq_ignore_ascii_case(key) && r.kind == Kind::Dungeons)?;
        Some(&rotating.biomes)
    }

    /// The bonus classes each player draws a run of `key`: none for a coin game or a
    /// Rampage (0x250 f1 empty at its start, where a dungeon run's holds 2).
    #[must_use]
    pub fn bonus_classes(&self, key: &str) -> usize {
        if self.is_minigame(key) || self.rampage(key).is_some() {
            0
        } else {
            self.data.bonus_classes
        }
    }

    /// Whether the rotation's `key` is a coin game.
    #[must_use]
    pub fn is_minigame(&self, key: &str) -> bool {
        (self.rotation.iter()).any(|r| r.kind == Kind::Game && r.key.eq_ignore_ascii_case(key))
    }

    /// The Rampage the rotation's `key` is, if it is one.
    #[must_use]
    pub fn rampage(&self, key: &str) -> Option<&Rampage> {
        let rotating = (self.rotation.iter()).find(|r| r.key.eq_ignore_ascii_case(key))?;
        match &rotating.kind {
            Kind::Rampage(rampage) => Some(rampage),
            _ => None,
        }
    }

    /// The rotation's Rampages.
    pub fn rampages(&self) -> impl Iterator<Item = &Rampage> {
        (self.rotation.iter()).filter_map(|r| match &r.kind {
            Kind::Rampage(rampage) => Some(rampage),
            _ => None,
        })
    }

    /// What a bonus class multiplies the points by.
    #[must_use]
    pub fn bonus_factor(&self) -> i64 {
        self.data.bonus_factor
    }

    /// The TRV mastery level a player takes part from.
    #[must_use]
    pub fn min_mastery(&self) -> u32 {
        self.data.min_mastery
    }

    /// The rotation's keys, in the table's order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.rotation.iter().map(|r| r.key.as_str())
    }

    /// The rotation's key `key` names, in any case; `None` for a key not in the rotation.
    #[must_use]
    pub fn key(&self, key: &str) -> Option<&str> {
        self.keys().find(|of| of.eq_ignore_ascii_case(key))
    }
}

#[cfg(test)]
mod tests {
    use libretrv_content::Install;
    use libretrv_content::tables::{Challenge, ChallengeLevel, ChallengeShow, Claim};

    use super::*;

    /// The install `TRV_INSTALL` names (a 103-457 one), if it is set and there.
    fn install() -> Option<Install> {
        let Some(root) = std::env::var_os("TRV_INSTALL") else {
            eprintln!("TRV_INSTALL is not set: skipped");
            return None;
        };
        let root = std::path::PathBuf::from(root);
        if !root.join("manifest.txt").is_file() {
            eprintln!("no TRV install at {}: skipped", root.display());
            return None;
        }
        Some(Install::open(root).expect("the install opens"))
    }

    /// The data's own `off` and `tiers`.
    const OFF: &str = "off: [dragon_quest, dino_quest, giantlands_quest]\ntiers: {}\n";

    fn quest(key: &str, paths: &[&str]) -> Challenge {
        let levels = (1..=3)
            .map(|level| ChallengeLevel {
                goal: [5, 40, 99][level - 1],
                claim: format!("challenge_level_{level}"),
                ..ChallengeLevel::default()
            })
            .collect();
        Challenge {
            key: key.to_owned(),
            levels,
            goal: ChallengeGoal::Quest {
                biomes: paths.iter().map(|path| (*path).to_owned()).collect(),
            },
            show: ChallengeShow::None,
        }
    }

    fn claims() -> Claims {
        Claims::from_claims((1..=3).map(|level| {
            let claim = Claim {
                object: vec![1],
                ..Claim::default()
            };
            (format!("challenge_level_{level}"), claim)
        }))
    }

    fn schedule(extra: &str, table: Vec<Challenge>) -> Schedule {
        let text = CHALLENGES_YAML.replace(OFF, extra);
        let data = ChallengesData::parse(&text).expect("the data reads");
        let challenges = Challenges {
            list: table,
            ..Challenges::default()
        };
        Schedule::new(&data, &challenges, &claims(), &|_| false, &|_| None)
    }

    /// 2025-11-24 (a Monday) at `hh:mm` UTC, Unix ms.
    fn at(hh: i64, mm: i64) -> i64 {
        1_763_942_400_000 + (hh * 60 + mm) * 60_000
    }

    #[test]
    fn run_starts_hourly_lasts_twenty() {
        let tier = |level| ZoneLevel::new(level);
        let table = || {
            vec![
                quest(
                    "highlands_quest",
                    &["biome/highlands01", "biome/highlands_oxbow"],
                ),
                quest("tundra_quest", &["biome/tundra01"]),
                quest("lunar_quest", &["biome/lunar01"]),
                quest("dragon_quest", &["biome/dragon01"]),
            ]
        };
        let plain = schedule("off: []\ntiers: {}\n", table());
        let keys: Vec<_> = plain.keys().collect();
        assert_eq!(keys, ["highlands_quest", "tundra_quest", "dragon_quest"]);
        assert_eq!(
            plain.biomes("highlands_quest"),
            Some(&[Biome::Highlands][..])
        );

        let run = plain.run_at(at(14, 5), tier(3)).expect("a run at 14:05");
        assert_eq!((run.starts_ms, run.ends_ms), (at(14, 0), at(14, 20)));
        assert_eq!(plain.run_at(at(14, 5), tier(10)), Some(run.clone()));
        assert_eq!(plain.run_at(at(14, 5), None), Some(run));
        assert_eq!(plain.run_at(at(14, 25), tier(3)), None);

        // A key kept to Uber 5 and up is never drawn in a tier 3 world or the hub, and a key
        // taken off never at all.
        let kept = schedule(
            "off: [tundra_quest]\ntiers: {dragon_quest: [8, 15]}\n",
            table(),
        );
        for hour in 0..48 {
            let start = at(0, 0) + hour * 3_600_000;
            let low = kept.run_at(start, tier(3)).expect("a run on the hour");
            assert_eq!(low.key, "highlands_quest");
            let hub = kept.run_at(start, None).expect("a run in the hub");
            assert_eq!(hub.key, "highlands_quest");
            let high = kept.run_at(start, tier(12)).expect("a run in Uber 9");
            assert_ne!(high.key, "tundra_quest");
        }
    }

    /// The day's bag as recorded over 88 days: of 14 dungeon runs (7 biomes twice), 14 coin games
    /// and 7 Rampages 24 are dealt; a Friday's six Rampages come at a half hour, one each 4 hours.
    #[test]
    fn day_is_dealt_from_its_bag() {
        let rampage = Kind::Rampage(Rampage {
            bosses: Vec::new(),
            zone: String::new(),
        });
        let of = |kind: Kind, count: usize| {
            (0..count).map(move |n| Rotating {
                key: format!("{:?}{n}", kind.of()),
                biomes: Vec::new(),
                tiers: None,
                kind: kind.clone(),
            })
        };
        let rotation = of(Kind::Dungeons, 7).chain(of(Kind::Game, 23));
        let mixed = Schedule {
            rotation: rotation.chain(of(rampage, 1)).collect(),
            ..Schedule::empty()
        };
        let (hour, half) = (3_600_000, 1_800_000);
        let mut rampages = 0;
        // Mondays first, from 11:00 UTC.
        for day in 0..350 {
            let start = at(11, 0) + day * DAY_MS;
            let runs = |from: i64| -> Vec<Option<Run>> {
                (0..24)
                    .map(|turn| mixed.run_at(start + from + turn * hour, None))
                    .collect()
            };
            let mut counts = std::collections::BTreeMap::new();
            for run in runs(0) {
                *counts
                    .entry(run.expect("a run on the hour").key)
                    .or_insert(0) += 1;
            }
            let count = |kind: &str| -> i32 {
                let of = counts.iter().filter(|(key, _)| key.starts_with(kind));
                of.map(|(_, count)| count).sum()
            };
            let dungeons = counts.iter().filter(|(key, _)| key.starts_with("Dungeons"));
            assert!(dungeons.into_iter().all(|(_, &count)| count <= 2));
            let games = counts.iter().filter(|(key, _)| key.starts_with("Game"));
            assert!(games.into_iter().all(|(_, &count)| count == 1));
            let halves = runs(half);
            if day % 7 == 4 {
                assert_eq!(count("Rampage"), 0);
                assert!(count("Dungeons") >= 10 && count("Game") >= 10);
                for four in halves.chunks(4) {
                    let on: Vec<_> = four.iter().flatten().collect();
                    assert_eq!(on.len(), 1);
                    assert!(on[0].key.starts_with("Rampage"));
                    assert_eq!(on[0].ends_ms - on[0].starts_ms, 1_200_000);
                    assert_eq!(mixed.window_ends(on[0].starts_ms), Some(on[0].ends_ms));
                    assert_eq!(mixed.next_start(on[0].starts_ms - 1), on[0].starts_ms);
                }
            } else {
                assert!(halves.iter().all(Option::is_none));
                assert!(count("Rampage") <= 7);
                rampages += count("Rampage");
            }
        }
        // 24 of 35 hold 4.8 of its 7.
        assert!((1_380..1_500).contains(&rampages), "{rampages} in 300 days");
    }

    #[test]
    fn rotation_has_seven_dungeons() {
        let Some(install) = install() else { return };
        let challenges = Challenges::load(&install).expect("the table reads");
        let claims = Claims::load(&install).expect("the claims read");
        let built = Schedule::new(
            ChallengesData::builtin(),
            &challenges,
            &claims,
            &|_| false,
            &|_| None,
        );
        let keys: Vec<_> = built.keys().collect();
        let want = [
            "highlands_quest",
            "cursed_vale_quest",
            "faewilds_quest",
            "frontier_quest",
            "tundra_quest",
            "candy_quest",
            "neon_quest",
        ];
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        let mut wanted = want.to_vec();
        wanted.sort_unstable();
        assert_eq!(
            sorted, wanted,
            "the rotation, in the table's order: {keys:?}"
        );
        for key in keys {
            let biomes = built.biomes(key).expect("in the rotation");
            let stands = ZoneLevel::all().any(|tier| {
                let recipe = libretrv_world::worlds::Recipe::newest(tier);
                biomes
                    .iter()
                    .any(|&biome| recipe.zones.iter().any(|zone| zone.biome == biome))
            });
            assert!(stands, "{key}'s biomes stand in no tier");
        }
    }
}
