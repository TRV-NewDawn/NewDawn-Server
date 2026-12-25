//! Where money comes from and goes, and the days on which one source moved far more of it than usual.

use std::collections::HashMap;

use rusqlite::params;
use time::{Date, Duration};

use crate::Store;
use crate::error::Result;
use crate::history::{FLUX_PREFAB, first_day};
use crate::ids::AccountId;
use crate::operations::{ERASE_ACTION, RESTORE_ACTION};
use crate::profile::RESET_ACTION;
use crate::shop::{STORE_GRANT_ACTION, WALLET_GRANT_ACTION};

/// How many times its usual amount a jump is at least.
pub const JUMP_TIMES: i64 = 5;

/// The days before a day whose median is its usual amount.
pub const JUMP_DAYS: u16 = 28;

/// The days of money kept before a day that it takes to call one a jump.
pub const JUMP_DAYS_MIN: u16 = 7;

/// The least that is a jump, by currency.
pub const JUMP_LEAST: [(&str, i64); 3] = [("TWC", 1000), ("TWP", 5000), ("FLUX", 100_000)];

/// The accounts named for each jump, and the most jumps.
const MOVERS: usize = 5;
const JUMPS: usize = 50;

/// Whose doing a reason is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoneyKind {
    /// Players earned or spent it.
    Play,
    /// It went from one player to another.
    Between,
    /// An admin gave or took it.
    Admin,
    /// An account was put back, emptied or erased.
    Account,
}

impl MoneyKind {
    fn of(reason: &str) -> Self {
        match reason {
            "trade" | "market" => Self::Between,
            WALLET_GRANT_ACTION | STORE_GRANT_ACTION => Self::Admin,
            "restore" | RESTORE_ACTION | ERASE_ACTION | RESET_ACTION => Self::Account,
            _ => Self::Play,
        }
    }
}

/// What one reason moved in the days asked for, and in as many before them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoneyFlow {
    /// `TWC` (credits), `TWP` (cubits) or `FLUX`.
    pub currency: String,
    pub reason: String,
    pub kind: MoneyKind,
    pub came: i64,
    pub went: i64,
    pub came_before: i64,
    pub went_before: i64,
}

/// A day on which a reason moved far more than usual.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoneyJump {
    pub day: Date,
    pub currency: String,
    pub reason: String,
    /// Whether it came to the players, else it went from them.
    pub came: bool,
    pub amount: i64,
    /// The median of the days before.
    pub usual: i64,
    /// Who moved the most of it, the most first; empty once their moves are no longer kept.
    pub movers: Vec<(AccountId, i64)>,
}

/// `TWC`, `TWP` and `FLUX` by reason, each direction by day.
type Days = HashMap<(String, String), HashMap<String, (i64, i64)>>;

/// The middle of `amounts`, the lower of two.
fn median(mut amounts: Vec<i64>) -> i64 {
    amounts.sort_unstable();
    amounts
        .get(amounts.len().saturating_sub(1) / 2)
        .copied()
        .unwrap_or(0)
}

impl Store {
    /// The flows of the last `days` days until `today` and the jumps among them, the last day first.
    pub fn money_watch(
        &mut self,
        today: Date,
        days: u16,
    ) -> Result<(Vec<MoneyFlow>, Vec<MoneyJump>)> {
        let first = first_day(today, days);
        let before = first_day(today, days * 2);
        let mut read = self.conn.prepare_cached(
            "SELECT currency, reason, sum(iif(day >= ?1, came, 0)), sum(iif(day >= ?1, went, 0)),
                    sum(iif(day < ?1, came, 0)), sum(iif(day < ?1, went, 0))
             FROM money_days WHERE day >= ?2 GROUP BY 1, 2 ORDER BY 1, 2",
        )?;
        let flows = read
            .query_map([&first, &before], |row| {
                let reason: String = row.get(1)?;
                Ok(MoneyFlow {
                    currency: row.get(0)?,
                    kind: MoneyKind::of(&reason),
                    reason,
                    came: row.get(2)?,
                    went: row.get(3)?,
                    came_before: row.get(4)?,
                    went_before: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut jumps = self.jumps(today, days)?;
        for jump in &mut jumps {
            jump.movers = self.movers(jump)?;
        }
        Ok((flows, jumps))
    }

    fn jumps(&self, today: Date, days: u16) -> Result<Vec<MoneyJump>> {
        let kept: Option<String> =
            self.conn
                .query_row("SELECT min(day) FROM money_days", [], |row| row.get(0))?;
        let Some(kept) = kept else {
            return Ok(Vec::new());
        };
        let mut moved = Days::new();
        let mut read = self.conn.prepare_cached(
            "SELECT currency, reason, day, came, went FROM money_days WHERE day >= ?1",
        )?;
        let mut rows = read.query([first_day(today, days + JUMP_DAYS)])?;
        while let Some(row) = rows.next()? {
            let of = (row.get(0)?, row.get::<_, String>(1)?);
            if matches!(MoneyKind::of(&of.1), MoneyKind::Play | MoneyKind::Admin) {
                let day = moved.entry(of).or_default();
                day.insert(row.get(2)?, (row.get(3)?, row.get(4)?));
            }
        }
        let mut jumps = Vec::new();
        for ((currency, reason), by_day) in &moved {
            let least = JUMP_LEAST.iter().find(|(code, _)| code == currency);
            let Some((_, least)) = least else { continue };
            for back in 0..i64::from(days) {
                let day = today - Duration::days(back);
                let Some(&(came, went)) = by_day.get(&day.to_string()) else {
                    continue;
                };
                let earlier: Vec<(i64, i64)> = (1..=i64::from(JUMP_DAYS))
                    .map(|n| (day - Duration::days(n)).to_string())
                    .take_while(|day| *day >= kept)
                    .map(|day| by_day.get(&day).copied().unwrap_or_default())
                    .collect();
                if earlier.len() < usize::from(JUMP_DAYS_MIN) {
                    continue;
                }
                let usual = (
                    median(earlier.iter().map(|day| day.0).collect()),
                    median(earlier.iter().map(|day| day.1).collect()),
                );
                for (into, amount, usual) in [(true, came, usual.0), (false, went, usual.1)] {
                    if amount >= *least && amount >= usual.saturating_mul(JUMP_TIMES) {
                        jumps.push(MoneyJump {
                            day,
                            currency: currency.clone(),
                            reason: reason.clone(),
                            came: into,
                            amount,
                            usual,
                            movers: Vec::new(),
                        });
                    }
                }
            }
        }
        jumps.sort_by(|a, b| {
            (b.day, &a.currency, &a.reason, b.came).cmp(&(a.day, &b.currency, &b.reason, a.came))
        });
        jumps.truncate(JUMPS);
        Ok(jumps)
    }

    fn movers(&self, jump: &MoneyJump) -> Result<Vec<(AccountId, i64)>> {
        let flux = jump.currency == "FLUX";
        let (table, what, reason) = if flux {
            ("item_ledger", "prefab", "source")
        } else {
            ("wallet_ledger", "currency", "reason")
        };
        let what_is = if flux { FLUX_PREFAB } else { &jump.currency };
        let sign = if jump.came { 1 } else { -1 };
        let mut read = self.conn.prepare_cached(&format!(
            "SELECT l.account_id, sum(l.delta * ?5) AS moved FROM {table} l JOIN accounts a ON a.id = l.account_id
             WHERE l.at >= ?1 AND l.at < ?2 AND l.{what} = ?3 AND l.{reason} = ?4 AND l.delta * ?5 > 0
               AND a.glyph_account_id NOT LIKE 'bench:%'
             GROUP BY 1 ORDER BY moved DESC, 1 LIMIT {MOVERS}"
        ))?;
        let (from, to) = (jump.day.to_string(), (jump.day + Duration::DAY).to_string());
        let rows = read.query_map(params![from, to, what_is, jump.reason, sign], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use time::OffsetDateTime;

    use super::*;
    use crate::{Actor, Currency};

    fn day(store: &Store, day: Date, reason: &str, came: i64) {
        let sql = "INSERT INTO money_days VALUES (?1, 'TWP', ?2, ?3, 0)
                   ON CONFLICT DO UPDATE SET came = came + excluded.came";
        let moved = params![day.to_string(), reason, came];
        store.conn.execute(sql, moved).unwrap();
    }

    #[test]
    fn a_day_far_over_the_usual_is_a_jump_with_its_movers() {
        let mut store = Store::open_in_memory().unwrap();
        let id = |store: &mut Store, id| store.accounts().allow(Actor::server(), id, None);
        let (big, small) = (id(&mut store, "zq1"), id(&mut store, "zq2"));
        let (big, small) = (big.unwrap().id, small.unwrap().id);
        let bench = store.bench_accounts(1).unwrap()[0];
        for (account, delta) in [(small, 1000), (big, 9000), (bench, 9999)] {
            let moved = (Currency::Cubits, delta);
            crate::shop::apply(&store.conn, account, moved, "store.claim", None).unwrap();
        }
        let today = OffsetDateTime::now_utc().date();
        assert!(store.money_watch(today, 2).unwrap().1.is_empty());
        for back in 2..=9 {
            day(&store, today - Duration::days(back), "store.claim", 2000);
            day(&store, today - Duration::days(back), "market", 1);
        }
        day(&store, today, "market", 90_000);
        let (flows, jumps) = store.money_watch(today, 3).unwrap();
        // The test may run over midnight.
        assert_eq!(jumps.len(), 1, "{jumps:?}");
        let jump = &jumps[0];
        assert_eq!((jump.amount, jump.usual, jump.came), (10_000, 2000, true));
        assert_eq!(jump.movers, [(big, 9000), (small, 1000)]);
        let of = |reason: &str| flows.iter().find(|flow| flow.reason == reason).unwrap();
        let claim = of("store.claim");
        assert_eq!((claim.came, claim.came_before), (12_000, 6000));
        assert_eq!(of("market").kind, MoneyKind::Between);
    }

    #[test]
    fn the_median_is_the_lower_middle() {
        assert_eq!(median(vec![9, 1, 5]), 5);
        assert_eq!(median(vec![9, 1, 5, 7]), 5);
        assert_eq!(median(Vec::new()), 0);
    }
}
