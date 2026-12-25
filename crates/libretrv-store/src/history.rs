//! Numbers over time: who played, how busy the server was and what money came and went, kept in steps of a bounded
//! number and without a name.

use rusqlite::{Connection, OptionalExtension, params};
use time::{Date, Duration, OffsetDateTime};

use crate::Store;
use crate::error::Result;
use crate::ids::AccountId;
use crate::operations::{ERASE_ACTION, RESTORE_ACTION};
use crate::profile::RESET_ACTION;

/// How many days are kept of the hours and days, today among them.
pub const HISTORY_DAYS: u16 = 400;

/// How long the steps of [`FINE`] seconds are kept.
const FINE_KEPT: Duration = Duration::days(3);
const FINE: i64 = 300;
const HOUR: i64 = 3600;

/// The prefab counted as `FLUX`.
pub(crate) const FLUX_PREFAB: &str = "item/crafting/flux";

/// What moves money without a player earning or spending it: between players, and an account put back, emptied or gone.
const NOT_MADE: [&str; 6] = [
    "trade",
    "market",
    "restore",
    RESTORE_ACTION,
    ERASE_ACTION,
    RESET_ACTION,
];

/// The server over one step of time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadStep {
    /// When it starts.
    pub at: OffsetDateTime,
    /// The minutes looked at.
    pub samples: i64,
    /// The players of each of them, added up.
    pub players: i64,
    /// Most players at once.
    pub players_max: i64,
    /// How busy the busiest thread was in each of them, in hundredths of a percent, added up.
    pub busy: i64,
    /// The busiest minute.
    pub busy_max: i64,
}

/// One UTC day.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DayNumbers {
    /// `YYYY-MM-DD`.
    pub day: String,
    /// The accounts made that day that still exist.
    pub sign_ups: i64,
    /// Accounts that came into the game, `None` before they were counted.
    pub players: Option<i64>,
    /// Those of them that had joined before that day.
    pub returning: Option<i64>,
}

/// What came to and went from the accounts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoneyDay {
    /// The UTC day, `YYYY-MM-DD`.
    pub day: String,
    /// `TWC` (credits), `TWP` (cubits) or `FLUX`.
    pub currency: String,
    /// How much came.
    pub came: i64,
    /// How much went.
    pub went: i64,
}

/// [`Store::history`].
#[derive(Debug)]
pub struct History<'a> {
    pub(crate) store: &'a mut Store,
}

/// Adds a move of `delta` by `account` to its day, but a load test account's, in the caller's transaction.
pub(crate) fn money_moved(
    conn: &Connection,
    account: AccountId,
    now: OffsetDateTime,
    (currency, delta): (&str, i64),
    reason: &str,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO money_days (day, currency, reason, came, went)
         SELECT ?2, ?3, ?4, ?5, ?6 FROM accounts WHERE id = ?1 AND glyph_account_id NOT LIKE 'bench:%'
         ON CONFLICT (day, currency, reason) DO UPDATE SET came = came + excluded.came, went = went + excluded.went",
    )?
    .execute(params![
        account,
        now.date().to_string(),
        currency,
        reason,
        delta.max(0),
        delta.min(0).saturating_neg()
    ])?;
    Ok(())
}

/// Counts a login of `account` at `now` if it is its first of the day, in the caller's transaction and before
/// `last_login` moves.
pub(crate) fn player_came(
    conn: &Connection,
    account: AccountId,
    now: OffsetDateTime,
) -> Result<()> {
    let day = now.date().to_string();
    let returning: Option<bool> = conn
        .prepare_cached(
            "SELECT substr(created_at, 1, 10) < ?2 FROM accounts
             WHERE id = ?1 AND glyph_account_id NOT LIKE 'bench:%'
               AND (last_login IS NULL OR substr(last_login, 1, 10) < ?2)",
        )?
        .query_row(params![account, day], |row| row.get(0))
        .optional()?;
    if let Some(returning) = returning {
        conn.prepare_cached(
            "INSERT INTO player_days (day, players, came_back) VALUES (?1, 1, ?2)
             ON CONFLICT (day) DO UPDATE SET players = players + 1, came_back = came_back + excluded.came_back",
        )?
        .execute(params![day, returning])?;
    }
    Ok(())
}

impl History<'_> {
    /// Adds a look at the server at `now`: the accounts `in_game`, of which the load test's do not count, and how
    /// `busy` its busiest thread was, in hundredths of a percent.
    pub fn sample(&mut self, now: OffsetDateTime, in_game: &[AccountId], busy: u16) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        {
            let mut real = tx.prepare_cached(
                "SELECT count(*) FROM accounts WHERE id = ?1 AND glyph_account_id NOT LIKE 'bench:%'",
            )?;
            let mut players: i64 = 0;
            for account in in_game {
                players += real.query_row([account], |row| row.get::<_, i64>(0))?;
            }
            let mut add = tx.prepare_cached(
                "INSERT INTO load_samples (span, at, samples, players, players_max, busy, busy_max)
                 VALUES (?1, ?2, 1, ?3, ?3, ?4, ?4)
                 ON CONFLICT (span, at) DO UPDATE SET samples = samples + 1, players = players + excluded.players,
                     players_max = max(players_max, excluded.players_max), busy = busy + excluded.busy,
                     busy_max = max(busy_max, excluded.busy_max)",
            )?;
            for span in [FINE, HOUR] {
                let at = now.unix_timestamp().div_euclid(span) * span;
                add.execute(params![span, at, players, busy])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Drops what is older at `now` than it is kept.
    pub fn prune(&mut self, now: OffsetDateTime) -> Result<()> {
        let first = first_day(now.date(), HISTORY_DAYS);
        let tx = self.store.conn.transaction()?;
        for (span, kept) in [
            (FINE, FINE_KEPT),
            (HOUR, Duration::days(i64::from(HISTORY_DAYS))),
        ] {
            tx.execute(
                "DELETE FROM load_samples WHERE span = ?1 AND at < ?2",
                params![span, (now - kept).unix_timestamp()],
            )?;
        }
        tx.execute("DELETE FROM player_days WHERE day < ?1", [&first])?;
        tx.execute("DELETE FROM money_days WHERE day < ?1", [&first])?;
        tx.commit()?;
        Ok(())
    }

    /// The server over the last `days` days at `now` in steps of `step` seconds, a multiple of an hour or five minutes
    /// for at most two days. A step in which the server did not run is left out.
    pub fn load(&self, now: OffsetDateTime, days: u16, step: i64) -> Result<Vec<LoadStep>> {
        let span = if step < HOUR { FINE } else { HOUR };
        let mut read = self.store.conn.prepare_cached(
            "SELECT at / ?2 * ?2, sum(samples), sum(players), max(players_max), sum(busy), max(busy_max)
             FROM load_samples WHERE span = ?1 AND at >= ?3 GROUP BY 1 ORDER BY 1",
        )?;
        let since = (now - Duration::days(i64::from(days))).unix_timestamp();
        let since = (since.div_euclid(step) + 1) * step;
        let rows = read.query_map(params![span, step, since], |row| {
            let at: i64 = row.get(0)?;
            Ok(LoadStep {
                at: OffsetDateTime::from_unix_timestamp(at)
                    .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, at))?,
                samples: row.get(1)?,
                players: row.get(2)?,
                players_max: row.get(3)?,
                busy: row.get(4)?,
                busy_max: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Each of the last `days` days until `today`, the first first.
    pub fn days(&self, today: Date, days: u16) -> Result<Vec<DayNumbers>> {
        let conn = &self.store.conn;
        let counted: Option<String> =
            conn.query_row("SELECT min(day) FROM player_days", [], |row| row.get(0))?;
        let mut read = conn.prepare_cached(
            "WITH RECURSIVE days (day) AS (
                 SELECT ?1 UNION ALL SELECT date(day, '+1 day') FROM days WHERE day < ?2
             ), joined (day, n) AS (
                 SELECT substr(l.created_at, 1, 10), count(*) FROM account_logins l
                 JOIN accounts a ON a.id = l.account_id
                 WHERE l.provisional_until IS NULL AND l.created_at >= ?1 AND a.glyph_account_id NOT LIKE 'bench:%'
                 GROUP BY 1
             )
             SELECT d.day, coalesce(j.n, 0), coalesce(p.players, 0), coalesce(p.came_back, 0)
             FROM days d LEFT JOIN joined j ON j.day = d.day LEFT JOIN player_days p ON p.day = d.day
             ORDER BY d.day",
        )?;
        let first = first_day(today, days);
        let rows = read.query_map(params![first, today.to_string()], |row| {
            let day: String = row.get(0)?;
            let known = counted.as_ref().is_some_and(|counted| *counted <= day);
            let (players, returning): (i64, i64) = (row.get(2)?, row.get(3)?);
            Ok(DayNumbers {
                day,
                sign_ups: row.get(1)?,
                players: known.then_some(players),
                returning: known.then_some(returning),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// What players earned and spent on each of the last `days` days until `today` that had any, the first first:
    /// not what moved between them, nor what an account put back, emptied or erased moved.
    pub fn money(&self, today: Date, days: u16) -> Result<Vec<MoneyDay>> {
        let left_out = NOT_MADE.map(|reason| format!("'{reason}'")).join(", ");
        let mut read = self.store.conn.prepare_cached(&format!(
            "SELECT day, currency, sum(came), sum(went) FROM money_days
             WHERE day >= ?1 AND reason NOT IN ({left_out}) GROUP BY 1, 2 ORDER BY 1, 2"
        ))?;
        let rows = read.query_map([first_day(today, days)], |row| {
            Ok(MoneyDay {
                day: row.get(0)?,
                currency: row.get(1)?,
                came: row.get(2)?,
                went: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

pub(crate) fn first_day(today: Date, days: u16) -> String {
    (today - Duration::days(i64::from(days.max(1)) - 1)).to_string()
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;
    use crate::{Actor, Currency};

    fn account(store: &mut Store, id: &str, made: &str) -> AccountId {
        let id = store
            .accounts()
            .allow(Actor::server(), id, None)
            .unwrap()
            .id;
        let sql = "UPDATE accounts SET created_at = ?2 WHERE id = ?1";
        store.conn.execute(sql, params![id, made]).unwrap();
        id
    }

    #[test]
    fn steps_add_up_without_the_load_test_and_the_old_ones_go() {
        let mut store = Store::open_in_memory().unwrap();
        let player = account(&mut store, "zq1", "2026-01-01T00:00:00.000000Z");
        let bench = store.bench_accounts(1).unwrap()[0];
        let now = datetime!(2026-03-10 12:01 UTC);
        let mut history = store.history();
        history.sample(now, &[player, bench], 500).unwrap();
        history
            .sample(now + Duration::minutes(1), &[bench], 1500)
            .unwrap();
        history
            .sample(now + Duration::minutes(6), &[player], 100)
            .unwrap();
        let later = now + Duration::minutes(7);
        let fine = history.load(later, 1, FINE).unwrap();
        let of = |at, samples, players, players_max, busy, busy_max| LoadStep {
            at,
            samples,
            players,
            players_max,
            busy,
            busy_max,
        };
        let noon = datetime!(2026-03-10 12:00 UTC);
        let second = noon + Duration::minutes(5);
        let expected = [of(noon, 2, 1, 1, 2000, 1500), of(second, 1, 1, 1, 100, 100)];
        assert_eq!(fine, expected);
        assert_eq!(
            history.load(later, 7, HOUR).unwrap(),
            [of(noon, 3, 2, 1, 2100, 1500)]
        );
        history.prune(now + Duration::days(4)).unwrap();
        assert!(history.load(later, 1, FINE).unwrap().is_empty());
        assert_eq!(history.load(later, 7, HOUR).unwrap().len(), 1);
        history.prune(now + Duration::days(401)).unwrap();
        assert!(history.load(later, 7, HOUR).unwrap().is_empty());
    }

    #[test]
    fn a_player_counts_once_a_day_and_the_load_test_never() {
        let mut store = Store::open_in_memory().unwrap();
        let now = datetime!(2026-03-10 23:00 UTC);
        let old = account(&mut store, "zq1", "2026-01-01T00:00:00.000000Z");
        let new = account(&mut store, "zq2", "2026-03-10T09:00:00.000000Z");
        let bench = store.bench_accounts(1).unwrap()[0];
        for id in [old, new, bench] {
            player_came(&store.conn, id, now).unwrap();
        }
        let sql = "UPDATE accounts SET last_login = '2026-03-10T23:00:00.000000Z'";
        store.conn.execute(sql, []).unwrap();
        player_came(&store.conn, old, now).unwrap();
        player_came(&store.conn, new, now + Duration::days(1)).unwrap();
        let days = store
            .history()
            .days(datetime!(2026-03-12 0:00 UTC).date(), 4)
            .unwrap();
        let seen: Vec<_> = days
            .iter()
            .map(|day| (&*day.day, day.players, day.returning))
            .collect();
        let expected = [
            ("2026-03-09", None, None),
            ("2026-03-10", Some(2), Some(1)),
            ("2026-03-11", Some(1), Some(1)),
            ("2026-03-12", Some(0), Some(0)),
        ];
        assert_eq!(seen, expected);
    }

    #[test]
    fn money_adds_up_but_for_what_moved_between_players() {
        let mut store = Store::open_in_memory().unwrap();
        let player = account(&mut store, "zq1", "2026-01-01T00:00:00.000000Z");
        let bench = store.bench_accounts(1).unwrap()[0];
        for (id, delta, reason) in [
            (player, 100, "store.claim"),
            (player, -30, "store.item"),
            (player, 70, RESTORE_ACTION),
            (bench, 900, "store.claim"),
        ] {
            crate::shop::apply(&store.conn, id, (Currency::Cubits, delta), reason, None).unwrap();
        }
        let today = OffsetDateTime::now_utc().date();
        let expected = MoneyDay {
            day: today.to_string(),
            currency: "TWP".to_owned(),
            came: 100,
            went: 30,
        };
        // The test may run over midnight.
        let mut money = store.history().money(today, 2).unwrap();
        money.retain(|day| day.day == expected.day);
        assert_eq!(money, [expected]);
    }
}
