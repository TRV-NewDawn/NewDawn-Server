//! What all players work toward together: a goal adds up some of the counters that play moves ([`crate::metrics`]).
//! Its sum rises in the commit that writes them, so a restart neither loses nor doubles any.

use rusqlite::{Connection, OptionalExtension, params};

use crate::Store;
use crate::audit::{self, Actor};
use crate::claims::{self, ClaimRow};
use crate::error::{Result, StoreError};
use crate::ids::AccountId;
use crate::metrics::MAY_PLAY;
use crate::ts::{self, Ts};

/// Most goals kept, and most that are not over yet.
pub const GOALS_MAX: i64 = 200;
pub const GOALS_OPEN_MAX: i64 = 10;

const REFUSED_FIXED: &str = "a goal that has begun keeps what it counts and its start; one that was reached keeps its target, end and gift too";

/// A goal as an admin sets it. Times are Unix ms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewGoal {
    pub title: String,
    pub text: String,
    /// The name of what it counts, and the counters it adds up.
    pub counts: String,
    pub metrics: Vec<i64>,
    pub target: i64,
    pub starts_at: i64,
    pub ends_at: i64,
    /// What a player adds at least to have taken part.
    pub least: i64,
    /// The gift, as its maker writes it.
    pub gift: Option<String>,
    /// Whether everyone gets it, not only who took part.
    pub for_all: bool,
}

/// A goal and how it stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Goal {
    pub id: i64,
    pub goal: NewGoal,
    pub counted: i64,
    /// The players who took part.
    pub players: i64,
    /// The gifts given.
    pub gifts: i64,
    pub reached_at: Option<i64>,
    pub paid_at: Option<i64>,
}

/// What is to be told in chat of a goal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoalStep {
    Started,
    /// So many quarters of it, 1 to 3.
    Quarter(u8),
    Reached,
}

impl Goal {
    /// The last step it came to at `now`, by the number the store keeps.
    fn step(&self, now: i64) -> (i64, Option<GoalStep>) {
        if self.reached_at.is_some() {
            return (5, Some(GoalStep::Reached));
        }
        if now < self.goal.starts_at {
            return (0, None);
        }
        let quarters = i128::from(self.counted) * 4 / i128::from(self.goal.target.max(1));
        match u8::try_from(quarters.min(3)) {
            Ok(quarters @ 1..=3) => (1 + i64::from(quarters), Some(GoalStep::Quarter(quarters))),
            _ => (1, Some(GoalStep::Started)),
        }
    }
}

/// Adds what the counters of `rows` rise by to the goals that run at `now`, before they are written.
pub(crate) fn count(
    tx: &Connection,
    rows: &[(AccountId, Vec<(i64, i64)>)],
    now: i64,
) -> Result<()> {
    let goals: Vec<(i64, Vec<i64>)> = tx
        .prepare_cached(
            "SELECT id, metrics FROM goals
             WHERE running = 1 AND reached_at IS NULL AND starts_at <= ?1 AND ends_at > ?1",
        )?
        .query_map([now], |row| {
            let metrics: String = row.get(1)?;
            Ok((
                row.get(0)?,
                serde_json::from_str(&metrics).unwrap_or_default(),
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    if goals.is_empty() {
        return Ok(());
    }
    let mut held = tx
        .prepare_cached("SELECT value FROM player_metrics WHERE account_id = ?1 AND metric = ?2")?;
    let mut plays = tx.prepare_cached(
        "SELECT 1 FROM accounts WHERE id = ?1 AND glyph_account_id NOT LIKE 'bench:%'",
    )?;
    let mut part = tx.prepare_cached(
        "INSERT INTO goal_parts (goal_id, account_id, amount) VALUES (?1, ?2, ?3)
         ON CONFLICT (goal_id, account_id) DO UPDATE SET amount = amount + excluded.amount",
    )?;
    let mut sums = vec![0i64; goals.len()];
    for (account, values) in rows {
        let mut rose = vec![0i64; goals.len()];
        for &(metric, value) in values {
            if !goals.iter().any(|(_, metrics)| metrics.contains(&metric)) {
                continue;
            }
            let before: Option<i64> = held
                .query_row(params![account, metric], |row| row.get(0))
                .optional()?;
            let more = value.saturating_sub(before.unwrap_or_default()).max(0);
            for (rose, (_, metrics)) in rose.iter_mut().zip(&goals) {
                if metrics.contains(&metric) {
                    *rose = rose.saturating_add(more);
                }
            }
        }
        if rose.iter().all(|more| *more == 0) || !plays.exists([account])? {
            continue;
        }
        for ((more, sum), (goal, _)) in rose.iter().zip(&mut sums).zip(&goals) {
            if *more > 0 {
                part.execute(params![goal, account, more])?;
                *sum = sum.saturating_add(*more);
            }
        }
    }
    for (sum, (goal, _)) in sums.iter().zip(&goals).filter(|(sum, _)| **sum > 0) {
        tx.prepare_cached(
            "UPDATE goals SET counted = counted + ?2,
             reached_at = CASE WHEN counted + ?2 >= target THEN ?3 END WHERE id = ?1",
        )?
        .execute(params![goal, sum, now])?;
    }
    Ok(())
}

const COLUMNS: &str =
    "g.id, g.title, g.text, g.counts, g.metrics, g.target, g.starts_at, g.ends_at, g.least, g.gift,
    g.for_all, g.counted, g.reached_at, g.paid_at,
    (SELECT count(*) FROM goal_parts p WHERE p.goal_id = g.id AND p.amount >= g.least),
    (SELECT count(*) FROM goal_gifts p WHERE p.goal_id = g.id)";

fn goal_in(row: &rusqlite::Row<'_>) -> rusqlite::Result<Goal> {
    let metrics: String = row.get(4)?;
    Ok(Goal {
        id: row.get(0)?,
        goal: NewGoal {
            title: row.get(1)?,
            text: row.get(2)?,
            counts: row.get(3)?,
            metrics: serde_json::from_str(&metrics).unwrap_or_default(),
            target: row.get(5)?,
            starts_at: row.get(6)?,
            ends_at: row.get(7)?,
            least: row.get(8)?,
            gift: row.get(9)?,
            for_all: row.get(10)?,
        },
        counted: row.get(11)?,
        reached_at: row.get(12)?,
        paid_at: row.get(13)?,
        players: row.get(14)?,
        gifts: row.get(15)?,
    })
}

/// The goals; obtained from [`Store::goals`].
pub struct Goals<'s> {
    pub(crate) store: &'s mut Store,
}

impl Goals<'_> {
    /// Every goal, the newest first.
    pub fn all(&self) -> Result<Vec<Goal>> {
        let sql = format!("SELECT {COLUMNS} FROM goals g ORDER BY g.id DESC");
        let mut read = self.store.conn.prepare_cached(&sql)?;
        let goals = read.query_map([], goal_in)?;
        Ok(goals.collect::<rusqlite::Result<_>>()?)
    }

    /// Sets a goal, or changes the one numbered `id`; `None` when there is none to change. One that has begun at `now`
    /// keeps what it counts and its start, and one that was reached all but its words. Audited as `goals.save`.
    pub fn save(
        &mut self,
        actor: Actor,
        id: Option<i64>,
        goal: &NewGoal,
        now: i64,
    ) -> Result<Option<i64>> {
        let tx = self.store.conn.transaction()?;
        let metrics = serde_json::json!(goal.metrics).to_string();
        let open: i64 = tx.query_row(
            "SELECT count(*) FROM goals WHERE reached_at IS NULL AND ends_at > ?1 AND id IS NOT ?2",
            params![now, id],
            |row| row.get(0),
        )?;
        if goal.ends_at > now && open >= GOALS_OPEN_MAX {
            let full = format!("{GOALS_OPEN_MAX} goals are planned or run already");
            return Err(StoreError::InvalidInput(full));
        }
        let id = match id {
            Some(id) => {
                let sql = format!("SELECT {COLUMNS} FROM goals g WHERE g.id = ?1");
                let Some(before) = tx.query_row(&sql, [id], goal_in).optional()? else {
                    return Ok(None);
                };
                let was = &before.goal;
                let begun = was.starts_at <= now;
                let moved = goal.counts != was.counts || goal.starts_at != was.starts_at;
                let settled = goal.target != was.target
                    || goal.ends_at != was.ends_at
                    || goal.least != was.least
                    || goal.gift != was.gift
                    || goal.for_all != was.for_all;
                if (begun && moved) || (before.reached_at.is_some() && settled) {
                    return Err(StoreError::InvalidInput(REFUSED_FIXED.to_owned()));
                }
                if before.reached_at.is_none() && goal.target <= before.counted {
                    let why = format!(
                        "{} are counted already; set a higher target",
                        before.counted
                    );
                    return Err(StoreError::InvalidInput(why));
                }
                let metrics = if begun {
                    serde_json::json!(was.metrics).to_string()
                } else {
                    metrics
                };
                tx.execute(
                    "UPDATE goals SET title = ?2, text = ?3, counts = ?4, metrics = ?5, target = ?6, starts_at = ?7,
                     ends_at = ?8, least = ?9, gift = ?10, for_all = ?11 WHERE id = ?1",
                    params![
                        id, goal.title, goal.text, goal.counts, metrics, goal.target, goal.starts_at,
                        goal.ends_at, goal.least, goal.gift, goal.for_all
                    ],
                )?;
                id
            }
            None => {
                let kept: i64 = tx.query_row("SELECT count(*) FROM goals", [], |row| row.get(0))?;
                if kept >= GOALS_MAX {
                    let full = format!("there are {GOALS_MAX} goals already; delete an old one");
                    return Err(StoreError::InvalidInput(full));
                }
                tx.execute(
                    "INSERT INTO goals (title, text, counts, metrics, target, starts_at, ends_at, least, gift, for_all,
                     running) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1)",
                    params![
                        goal.title, goal.text, goal.counts, metrics, goal.target, goal.starts_at,
                        goal.ends_at, goal.least, goal.gift, goal.for_all
                    ],
                )?;
                tx.last_insert_rowid()
            }
        };
        let gift = match (&goal.gift, goal.for_all) {
            (None, _) => "no gift",
            (Some(_), true) => "a gift for everyone",
            (Some(_), false) => "a gift for who takes part",
        };
        let note = format!("{}: {} of {}, {gift}", goal.title, goal.target, goal.counts);
        audit::note(&tx, actor, "goals.save", &format!("goal:{id}"), &note)?;
        tx.commit()?;
        Ok(Some(id))
    }

    /// Deletes the goal numbered `id` with who took part; whether there was one. Audited as `goals.delete`.
    pub fn delete(&mut self, actor: Actor, id: i64) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        let title: Option<String> = tx
            .query_row("SELECT title FROM goals WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        let Some(title) = title else {
            return Ok(false);
        };
        tx.execute("DELETE FROM goals WHERE id = ?1", [id])?;
        audit::note(&tx, actor, "goals.delete", &format!("goal:{id}"), &title)?;
        tx.commit()?;
        Ok(true)
    }

    /// Lets the goals count, or rest while the feature is off; which have a step to be told of at `now`, each step
    /// given once.
    pub fn turn(&mut self, on: bool, now: i64) -> Result<Vec<(Goal, GoalStep)>> {
        let resting = !on;
        let sql = "UPDATE goals SET running = ?1 WHERE running = ?2";
        self.store
            .conn
            .prepare_cached(sql)?
            .execute(params![on, resting])?;
        if resting {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT {COLUMNS}, g.told FROM goals g
             WHERE g.told < 5 AND g.starts_at <= ?1 AND (g.ends_at > ?1 OR g.reached_at IS NOT NULL)"
        );
        let due: Vec<(Goal, i64)> = self
            .store
            .conn
            .prepare_cached(&sql)?
            .query_map([now], |row| Ok((goal_in(row)?, row.get(16)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut steps = Vec::new();
        for (goal, told) in due {
            if let (step, Some(what)) = goal.step(now)
                && step > told
            {
                let sql = "UPDATE goals SET told = ?2 WHERE id = ?1";
                self.store.conn.execute(sql, [goal.id, step])?;
                steps.push((goal, what));
            }
        }
        Ok(steps)
    }

    /// Up to `most` accounts after `after` that are due `goal`'s gift: those who may play now, had an account when it was reached and,
    /// unless it is for everyone, took part.
    pub fn due(&self, goal: &Goal, after: Option<AccountId>, most: u32) -> Result<Vec<AccountId>> {
        let reached = goal.reached_at.unwrap_or_default();
        let reached =
            time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(reached) * 1_000_000)
                .unwrap_or_else(|_| ts::now());
        let sql = format!(
            "SELECT a.id FROM accounts a
             WHERE {MAY_PLAY} AND a.glyph_account_id NOT LIKE 'bench:%' AND a.created_at <= ?4 AND a.id > ?7
             AND NOT EXISTS (SELECT 1 FROM goal_gifts g WHERE g.goal_id = ?1 AND g.account_id = a.id)
             AND (?3 OR EXISTS (SELECT 1 FROM goal_parts p
                 WHERE p.goal_id = ?1 AND p.account_id = a.id AND p.amount >= ?6))
             ORDER BY a.id LIMIT ?5"
        );
        let mut read = self.store.conn.prepare_cached(&sql)?;
        let with = params![
            goal.id,
            Ts(ts::now()),
            goal.goal.for_all,
            Ts(reached),
            most,
            goal.goal.least,
            after.unwrap_or(AccountId(0))
        ];
        let due = read.query_map(with, |row| row.get(0))?;
        Ok(due.collect::<rusqlite::Result<_>>()?)
    }

    /// Stores `claim` for `account` as the gift of the goal numbered `goal`, once, in one transaction with the note that
    /// it was; its `seq`, `None` when it had it. Audited as `goals.gift`.
    pub fn give(
        &mut self,
        goal: i64,
        account: AccountId,
        claim: &ClaimRow,
        now: i64,
    ) -> Result<Option<i64>> {
        let tx = self.store.conn.transaction()?;
        let new = tx.execute(
            "INSERT INTO goal_gifts (goal_id, account_id, given_at)
             SELECT id, ?2, ?3 FROM goals WHERE id = ?1 AND reached_at IS NOT NULL
             ON CONFLICT (goal_id, account_id) DO NOTHING",
            params![goal, account, now],
        )?;
        if new == 0 {
            return Ok(None);
        }
        let seq = claims::insert(&tx, account, claim)?;
        let target = account.audit_target();
        audit::note(
            &tx,
            Actor::server(),
            "goals.gift",
            &target,
            &format!("goal {goal}"),
        )?;
        tx.commit()?;
        Ok(Some(seq))
    }

    /// Notes that every gift of the goal numbered `goal` was given.
    pub fn paid(&mut self, goal: i64, now: i64) -> Result<()> {
        let sql = "UPDATE goals SET paid_at = ?2 WHERE id = ?1 AND paid_at IS NULL";
        self.store.conn.execute(sql, [goal, now])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORE: i64 = 38;
    const FLUX: i64 = 41;

    fn goal(target: i64) -> NewGoal {
        NewGoal {
            title: "Zq ore".to_owned(),
            text: String::new(),
            counts: "ore".to_owned(),
            metrics: vec![ORE, ORE + 1],
            target,
            starts_at: 0,
            ends_at: i64::MAX,
            least: 5,
            gift: Some("{}".to_owned()),
            for_all: false,
        }
    }

    fn account(store: &mut Store, name: &str) -> AccountId {
        let sql = "INSERT INTO accounts (glyph_account_id, allowed, created_at)
                   VALUES (?1, 1, '2026-01-01T00:00:00.000000Z')";
        store.conn.execute(sql, [name]).unwrap();
        AccountId(store.conn.last_insert_rowid())
    }

    fn mine(store: &mut Store, account: AccountId, metric: i64, value: i64) {
        store
            .metrics()
            .upsert(&[(account, vec![(metric, value)])], &[])
            .unwrap();
    }

    #[test]
    fn a_goal_counts_what_the_counters_rise_by_and_nothing_else() {
        let mut store = Store::open_in_memory().unwrap();
        let ann = account(&mut store, "test-ann");
        let bob = account(&mut store, "test-bob");
        let test = account(&mut store, "bench:1");
        mine(&mut store, ann, ORE, 50);
        let now = 1_000;
        store
            .goals()
            .save(Actor::server(), None, &goal(100), now)
            .unwrap();
        for value in [60, 60, 55, 70] {
            mine(&mut store, ann, ORE, value);
        }
        mine(&mut store, ann, ORE + 1, 5);
        mine(&mut store, ann, FLUX, 500);
        mine(&mut store, bob, ORE, 4);
        mine(&mut store, test, ORE, 1_000);
        // What an admin sets is not mined.
        store.metrics().put(ann, ORE, 9_000).unwrap();
        mine(&mut store, ann, ORE, 9_000);
        let stands = store.goals().all().unwrap().remove(0);
        assert_eq!((stands.counted, stands.players), (10 + 15 + 5 + 4, 1));

        store.goals().turn(false, now).unwrap();
        mine(&mut store, bob, ORE, 50);
        assert_eq!(
            store.goals().all().unwrap()[0].counted,
            34,
            "it rests while off"
        );
    }

    #[test]
    fn each_step_is_told_once_and_a_gift_given_once() {
        let mut store = Store::open_in_memory().unwrap();
        let ann = account(&mut store, "test-ann");
        let bob = account(&mut store, "test-bob");
        let idle = account(&mut store, "test-idle");
        let now = 1_800_000_000_000;
        store
            .goals()
            .save(Actor::server(), None, &goal(100), now)
            .unwrap();
        let step = |store: &mut Store| {
            let steps = store.goals().turn(true, now).unwrap();
            steps.into_iter().map(|(_, step)| step).collect::<Vec<_>>()
        };
        assert_eq!(step(&mut store), [GoalStep::Started]);
        assert_eq!(step(&mut store), []);
        mine(&mut store, bob, ORE, 4);
        mine(&mut store, ann, ORE, 60);
        assert_eq!(step(&mut store), [GoalStep::Quarter(2)]);
        let mut lower = goal(64);
        assert!(
            store
                .goals()
                .save(Actor::server(), Some(1), &lower, now)
                .is_err()
        );
        lower = goal(100);
        lower.counts = "flux".to_owned();
        assert!(
            store
                .goals()
                .save(Actor::server(), Some(1), &lower, now)
                .is_err()
        );
        mine(&mut store, ann, ORE, 200);
        assert_eq!(step(&mut store), [GoalStep::Reached]);
        assert_eq!(step(&mut store), []);
        mine(&mut store, idle, ORE, 200);

        let reached = store.goals().all().unwrap().remove(0);
        assert_eq!(reached.counted, 204, "nothing counts once it is reached");
        assert_eq!(store.goals().due(&reached, None, 9).unwrap(), [ann]);
        let all = Goal {
            goal: NewGoal {
                for_all: true,
                ..reached.goal.clone()
            },
            ..reached.clone()
        };
        assert_eq!(store.goals().due(&all, None, 9).unwrap(), [ann, bob, idle]);
        let claim = ClaimRow {
            id: "0".repeat(36),
            ..ClaimRow::default()
        };
        let mut give = || store.goals().give(reached.id, ann, &claim, now).unwrap();
        assert!(give().is_some());
        assert!(give().is_none());
        assert_eq!(store.claims().list(ann).unwrap().len(), 1);
        assert!(store.goals().due(&reached, None, 9).unwrap().is_empty());
        store.goals().paid(reached.id, now).unwrap();
        assert!(store.goals().all().unwrap()[0].paid_at.is_some());
        assert!(store.goals().delete(Actor::server(), 1).unwrap());
        assert!(!store.goals().delete(Actor::server(), 1).unwrap());
    }
}
