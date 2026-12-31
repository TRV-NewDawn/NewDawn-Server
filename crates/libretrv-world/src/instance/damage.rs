//! The damage players do to creatures, fight by fight, while the world runs.

use super::{EntityId, Instance, SessionId};
use crate::ClassId;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// How long after its last hit a fight that is not a boss's is over.
const IDLE: Duration = Duration::from_secs(15);
/// How long a boss's fight is kept after its last hit.
const BOSS_KEPT: Duration = Duration::from_secs(300);
/// The most players told of one fight; the rest are one line.
const ROWS: usize = 50;

/// What one player took from one creature in a tick.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Loss {
    pub(super) amount: f64,
    /// The creature's home cell.
    pub(super) home: [i32; 3],
    pub(super) boss: bool,
    pub(super) died: bool,
}

/// What a [`DamageBoard`] is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DamageKind {
    Target = 0,
    Dungeon = 1,
    Boss = 2,
    DeadBoss = 3,
}

/// A fight as its players are told of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DamageBoard {
    pub kind: DamageKind,
    /// From the first hit to the last, a second at least.
    pub elapsed_ms: u64,
    /// The group's best second.
    pub peak: u64,
    /// The creature's entity id; 0 for a dungeon.
    pub target: u64,
    /// The most damage first.
    pub rows: Vec<DamageRow>,
}

/// A player's part in a fight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DamageRow {
    pub name: String,
    pub class: Option<ClassId>,
    pub total: u64,
    /// In the last second.
    pub live: u64,
    /// In its best second.
    pub peak: u64,
    /// In each of the last 60 seconds of the fight, the newest last.
    pub seconds: Vec<u64>,
}

/// `rows`, those past [`ROWS`] but `own` in one.
fn folded(mut rows: Vec<(bool, DamageRow)>) -> Vec<DamageRow> {
    let mut kept = Vec::new();
    let mut rest: Option<DamageRow> = None;
    rows.sort_by(|(_, a), (_, b)| b.total.cmp(&a.total).then_with(|| a.name.cmp(&b.name)));
    for (at, (own, row)) in rows.into_iter().enumerate() {
        if at < ROWS || own {
            kept.push(row);
        } else if let Some(rest) = &mut rest {
            rest.total += row.total;
            rest.live += row.live;
            rest.peak += row.peak;
            for (sum, n) in rest.seconds.iter_mut().zip(row.seconds) {
                *sum += n;
            }
        } else {
            rest = Some(DamageRow {
                name: "Others".to_owned(),
                class: None,
                ..row
            });
        }
    }
    kept.extend(rest);
    kept
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Scope {
    Target(EntityId),
    Boss(EntityId),
    Dungeon([i32; 3]),
}

#[derive(Default)]
struct Counter {
    name: Option<String>,
    class: Option<ClassId>,
    total: f64,
    peak: f64,
    bins: std::collections::VecDeque<(u64, f64)>,
    recent: std::collections::VecDeque<(Instant, f64)>,
}
impl Counter {
    fn add(&mut self, second: u64, now: Instant, amount: f64) {
        self.total += amount;
        while self.bins.front().is_some_and(|b| second - b.0 >= 60) {
            self.bins.pop_front();
        }
        if self.bins.back().is_none_or(|b| b.0 != second) {
            self.bins.push_back((second, 0.));
        }
        self.bins.back_mut().unwrap().1 += amount;
        self.recent.push_back((now, amount));
        while self
            .recent
            .front()
            .is_some_and(|b| now.duration_since(b.0) >= Duration::from_secs(1))
        {
            self.recent.pop_front();
        }
        self.peak = self.peak.max(self.live(now));
    }
    fn live(&self, now: Instant) -> f64 {
        self.recent
            .iter()
            .filter(|b| now.duration_since(b.0) < Duration::from_secs(1))
            .map(|b| b.1)
            .sum()
    }
    fn samples(&self, second: u64) -> Vec<u64> {
        let mut values = vec![0; (second + 1).min(60) as usize];
        for &(at, value) in &self.bins {
            let age = (second - at) as usize;
            if age < values.len() {
                let i = values.len() - 1 - age;
                values[i] = value.round() as u64;
            }
        }
        values
    }
}
struct Fight {
    done: bool,
    group: Counter,
    first: Instant,
    last: Instant,
    damage: BTreeMap<SessionId, Counter>,
}

#[derive(Default)]
pub(super) struct Meter {
    fights: BTreeMap<Scope, Fight>,
    boss: BTreeMap<Scope, Scope>,
    personal: BTreeMap<SessionId, Scope>,
    latest: BTreeMap<SessionId, Scope>,
    sweep: Option<Instant>,
}

impl Meter {
    fn hit(&mut self, scope: Scope, session: SessionId, amount: f64, now: Instant) -> &mut Counter {
        let fight = self.fights.entry(scope).or_insert_with(|| Fight {
            first: now,
            done: false,
            group: Counter::default(),
            last: now,
            damage: BTreeMap::new(),
        });
        if !matches!(scope, Scope::Boss(_)) && now.saturating_duration_since(fight.last) >= IDLE {
            fight.damage.clear();
            fight.group = Counter::default();
            fight.first = now;
        }
        fight.last = now;
        let second = now.duration_since(fight.first).as_secs();
        fight
            .damage
            .entry(session)
            .or_default()
            .add(second, now, amount);
        fight.group.add(second, now, amount);
        if matches!(scope, Scope::Boss(_)) {
            self.personal.insert(session, scope);
        } else {
            self.latest.insert(session, scope);
        }
        fight.damage.get_mut(&session).unwrap()
    }

    fn expire(&mut self, now: Instant) {
        if self.fights.is_empty() || self.sweep.is_some_and(|at| now < at) {
            return;
        }
        self.sweep = Some(now + Duration::from_secs(1));
        self.fights.retain(|k, f| {
            now.saturating_duration_since(f.last)
                < if matches!(k, Scope::Boss(_)) {
                    BOSS_KEPT
                } else {
                    IDLE
                }
        });
        self.boss.retain(|_, k| self.fights.contains_key(k));
        self.personal.retain(|_, k| self.fights.contains_key(k));
        self.latest
            .retain(|s, k| self.fights.get(k).is_some_and(|f| f.damage.contains_key(s)));
    }
}

impl Instance {
    fn combat_scope(&self, mob: EntityId, home: [i32; 3]) -> Scope {
        // Match a spawned target before using a quest region, which may overlap another.
        for (origin, run) in &self.runs.runs {
            if run.boss == Some(mob) || run.mobs.contains(&mob) {
                return Scope::Dungeon(*origin);
            }
        }
        for (origin, quests) in &self.runs.quests {
            if quests.iter().any(|q| q.target == Some(mob)) {
                return Scope::Dungeon(*origin);
            }
        }
        for (origin, quests) in &self.runs.quests {
            if quests.iter().any(|q| {
                let (low, high) = q.quest.region;
                (0..3).all(|axis| (low[axis]..=high[axis]).contains(&home[axis]))
            }) {
                return Scope::Dungeon(*origin);
            }
        }
        if let Some(ground) = self.sim.ground.as_ref()
            && let Some(dungeon) = ground.dungeons_covering(home[0], home[2], 0).first()
        {
            return Scope::Dungeon(dungeon.origin);
        }
        Scope::Target(mob)
    }

    pub(super) fn collect_damage(&mut self, now: Instant) {
        self.damage.expire(now);
        let mut last = None;
        for ((mob, session), lost) in std::mem::take(&mut self.sim.damage) {
            let Loss {
                amount,
                home,
                boss,
                died,
            } = lost;
            let scope = match last {
                Some((id, scope)) if id == mob => scope,
                _ => self.combat_scope(mob, home),
            };
            last = Some((mob, scope));
            let who = self.sim.players.get(&session).map(|p| {
                let name = p.name.clone();
                (
                    name.unwrap_or_else(|| format!("Player {}", p.entity.0)),
                    p.class,
                )
            });
            let told = |counter: &mut Counter| {
                if let Some((name, class)) = &who {
                    counter.name.get_or_insert_with(|| name.clone());
                    counter.class = Some(*class);
                }
            };
            told(self.damage.hit(scope, session, amount, now));
            if boss || self.runs.runs.values().any(|r| r.boss == Some(mob)) {
                let key = Scope::Boss(mob);
                told(self.damage.hit(key, session, amount, now));
                self.damage.boss.insert(scope, key);
                if died {
                    self.damage.fights.get_mut(&key).unwrap().done = true;
                }
            }
        }
    }

    /// The fight of `session`'s player, or its boss's when `boss`; `None` when it has none.
    #[must_use]
    pub fn damage_board(&self, session: SessionId, boss: bool) -> Option<DamageBoard> {
        if self.damage.fights.is_empty() {
            return None;
        }
        let player = self.sim.players.get(&session)?;
        let area = self
            .dungeons_at(player.position.to_array())
            .into_iter()
            .map(Scope::Dungeon)
            .find(|k| self.damage.fights.contains_key(k));
        let current = area.or_else(|| self.damage.latest.get(&session).copied());
        let scope = if boss {
            current
                .and_then(|k| self.damage.boss.get(&k))
                .or_else(|| self.damage.personal.get(&session))
                .copied()?
        } else {
            current?
        };
        let fight = self.damage.fights.get(&scope)?;
        let now = if fight.done {
            fight.last
        } else {
            Instant::now().max(fight.last)
        };
        let elapsed = fight
            .last
            .saturating_duration_since(fight.first)
            .as_millis()
            .max(1000);
        let second = now.duration_since(fight.first).as_secs();
        let rows = (fight.damage.iter())
            .filter_map(|(of, value)| {
                let row = DamageRow {
                    name: value.name.clone()?,
                    class: value.class,
                    total: value.total.round() as u64,
                    live: if fight.done {
                        0
                    } else {
                        value.live(now).round() as u64
                    },
                    peak: value.peak.round() as u64,
                    seconds: value.samples(second),
                };
                Some((*of == session, row))
            })
            .collect();
        Some(DamageBoard {
            kind: match scope {
                Scope::Boss(_) if fight.done => DamageKind::DeadBoss,
                Scope::Boss(_) => DamageKind::Boss,
                Scope::Dungeon(_) => DamageKind::Dungeon,
                Scope::Target(_) => DamageKind::Target,
            },
            elapsed_ms: u64::try_from(elapsed).unwrap_or(u64::MAX),
            peak: fight.group.peak.round() as u64,
            target: match scope {
                Scope::Boss(id) | Scope::Target(id) => id.0,
                Scope::Dungeon(_) => 0,
            },
            rows: folded(rows),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn damage_meter_keeps_boss_separate() {
        let mut meter = Meter::default();
        let now = Instant::now();
        let id = SessionId(1);
        let boss = Scope::Boss(EntityId(11));
        meter.hit(boss, id, 50., now);
        meter.hit(Scope::Dungeon([0; 3]), id, 500., now);
        meter.expire(now + IDLE);
        assert_eq!(meter.fights[&meter.personal[&id]].group.total, 50.);
        meter.hit(Scope::Boss(EntityId(12)), id, 3., now + IDLE);
        assert_eq!(meter.fights[&meter.personal[&id]].group.total, 3.);
    }
    #[test]
    fn damage_meter_combines_one_dungeon_and_expires() {
        let mut meter = Meter::default();
        let now = Instant::now();
        let room = Scope::Dungeon([1, 2, 3]);
        let other = Scope::Target(EntityId(55));
        meter.hit(room, SessionId(1), 15., now);
        meter.hit(room, SessionId(2), 30., now);
        meter.hit(room, SessionId(1), 5., now + Duration::from_secs(2));
        meter.hit(other, SessionId(3), 60., now);
        assert_eq!(meter.fights[&room].damage.len(), 2);
        assert_eq!(meter.fights[&room].damage[&SessionId(1)].total, 20.);
        let group = &meter.fights[&room].group;
        assert_eq!(group.samples(2), [45, 0, 5]);
        assert_eq!(group.peak, 45.);
        assert_eq!(group.live(now + Duration::from_secs(2)), 5.);
        assert_eq!(group.samples(62), vec![0; 60]);
        meter.expire(now + IDLE);
        assert_eq!(meter.fights.len(), 1);
        assert_eq!(meter.latest.len(), 2);
        meter.expire(now + IDLE + Duration::from_secs(2));
        assert!(meter.latest.is_empty());
    }

    #[test]
    fn a_crowd_is_one_line_but_the_asker_keeps_its_own() {
        let row = |n: u64| DamageRow {
            name: format!("{n:03}"),
            class: None,
            total: 1000 - n,
            live: 1,
            peak: 2,
            seconds: vec![n],
        };
        let rows = folded((0..60).map(|n| (n == 58, row(n))).collect());
        assert_eq!(rows.len(), ROWS + 2);
        assert_eq!(rows[ROWS].name, "058");
        let others = &rows[ROWS + 1];
        assert_eq!((others.name.as_str(), others.live), ("Others", 9));
        assert_eq!(others.seconds, [(50..60).sum::<u64>() - 58]);
    }
}
