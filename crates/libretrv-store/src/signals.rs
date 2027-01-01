//! The signals (migration 0052): what trvd saw of an account that a fair player's client does not
//! do, or hardly ever, and what an admin made of it. They accuse nobody by themselves.

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, Row, params};
use time::{Duration, OffsetDateTime};

use crate::Store;
use crate::audit::{self, Actor};
use crate::error::{Result, StoreError};
use crate::ids::AccountId;
use crate::profile::map_account_fk;
use crate::ts::{self, Ts};

/// The longest note of a review, in characters.
pub const REVIEW_NOTE_MAX: usize = 500;

const COLUMNS: &str = "id, account_id, kind, world, first_at, last_at, count, worst, detail";

/// One episode of a kind.
#[derive(Clone, Debug, PartialEq)]
pub struct SignalRow {
    /// Its row; 0 for one not kept yet ([`Signals::keep`]).
    pub id: i64,
    pub account: AccountId,
    pub kind: String,
    /// The world it was in, by id; it may be gone since.
    pub world: Option<i64>,
    pub first_at: OffsetDateTime,
    pub last_at: OffsetDateTime,
    pub count: u32,
    /// The largest of its numbers, by its kind (blocks past the budget).
    pub worst: Option<f64>,
    /// What was asked for, by name.
    pub detail: String,
}

/// An admin's review of an account's signals up to `at`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignalReview {
    pub account: AccountId,
    pub at: OffsetDateTime,
    pub author: String,
    pub cheating: bool,
    pub note: String,
}

/// What an account's play gained of one item over a time, beside the others'.
#[derive(Clone, Debug, PartialEq)]
pub struct Gain {
    pub account: AccountId,
    pub prefab: String,
    pub gained: i64,
    /// The other accounts that gained it, and the middle one's gain (of two, the lower).
    pub others: usize,
    pub median: Option<i64>,
}

/// The signals; obtained from [`Store::signals`].
pub struct Signals<'s> {
    pub(crate) store: &'s mut Store,
}

fn signal_from_row(row: &Row<'_>) -> rusqlite::Result<SignalRow> {
    Ok(SignalRow {
        id: row.get(0)?,
        account: AccountId(row.get(1)?),
        kind: row.get(2)?,
        world: row.get(3)?,
        first_at: row.get::<_, Ts>(4)?.0,
        last_at: row.get::<_, Ts>(5)?.0,
        count: row.get(6)?,
        worst: row.get(7)?,
        detail: row.get(8)?,
    })
}

fn review_from_row(row: &Row<'_>) -> rusqlite::Result<SignalReview> {
    Ok(SignalReview {
        account: AccountId(row.get(0)?),
        at: row.get::<_, Ts>(1)?.0,
        author: row.get(2)?,
        cheating: row.get(3)?,
        note: row.get(4)?,
    })
}

/// Keeps `row`, a new one when its id is 0, and returns its id; 0 when its account is gone.
fn keep_one(conn: &Connection, row: &SignalRow) -> Result<i64> {
    let (first, last) = (Ts(row.first_at), Ts(row.last_at));
    if row.id != 0 {
        conn.prepare_cached(
            "UPDATE signals SET last_at = ?2, count = ?3, worst = ?4, detail = ?5 WHERE id = ?1",
        )?
        .execute(params![row.id, last, row.count, row.worst, row.detail])?;
        return Ok(row.id);
    }
    let made = conn
        .prepare_cached(
            "INSERT INTO signals (account_id, kind, world, first_at, last_at, count, worst, detail)
             SELECT id, ?2, ?3, ?4, ?5, ?6, ?7, ?8 FROM accounts WHERE id = ?1",
        )?
        .execute(params![
            row.account,
            row.kind,
            row.world,
            first,
            last,
            row.count,
            row.worst,
            row.detail
        ])?;
    Ok(if made == 0 {
        0
    } else {
        conn.last_insert_rowid()
    })
}

impl Signals<'_> {
    /// Keeps `rows` in one transaction ([`SignalRow::id`]); returns their ids, in order. Not
    /// audited.
    pub fn keep(&mut self, rows: &[SignalRow]) -> Result<Vec<i64>> {
        let tx = self.store.conn.transaction()?;
        let ids = rows.iter().map(|row| keep_one(&tx, row));
        let ids = ids.collect::<Result<Vec<_>>>()?;
        tx.commit()?;
        Ok(ids)
    }

    /// The signals last seen from `since` on, of `account` or of all, newest first.
    pub fn since(
        &self,
        since: OffsetDateTime,
        account: Option<AccountId>,
    ) -> Result<Vec<SignalRow>> {
        let mut statement = self.store.conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM signals
             WHERE last_at >= ?1 AND (?2 IS NULL OR account_id = ?2) ORDER BY last_at DESC, id DESC"
        ))?;
        let rows = statement.query_map(params![Ts(since), account], signal_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The last review of each account that has one.
    pub fn reviews(&self) -> Result<BTreeMap<AccountId, SignalReview>> {
        let mut statement = (self.store.conn)
            .prepare_cached("SELECT account_id, at, author, cheating, note FROM signal_reviews")?;
        let rows = statement.query_map([], review_from_row)?;
        let rows = rows.map(|row| row.map(|row| (row.account, row)));
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Reviews `account`'s signals so far, over an earlier review, audited as `watch.review`.
    pub fn review(
        &mut self,
        actor: Actor,
        account: AccountId,
        author: &str,
        cheating: bool,
        note: &str,
    ) -> Result<SignalReview> {
        if note.chars().count() > REVIEW_NOTE_MAX {
            return Err(StoreError::InvalidInput(format!(
                "a note holds at most {REVIEW_NOTE_MAX} characters"
            )));
        }
        let tx = self.store.conn.transaction()?;
        tx.execute(
            "INSERT INTO signal_reviews (account_id, at, author, cheating, note)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (account_id) DO UPDATE SET at = ?2, author = ?3, cheating = ?4, note = ?5",
            params![account, Ts(ts::now()), author, cheating, note],
        )
        .map_err(|err| map_account_fk(err, account))?;
        let verdict = if cheating { "cheating" } else { "harmless" };
        audit::note(&tx, actor, "watch.review", &account.audit_target(), verdict)?;
        let row = tx
            .query_row(
                "SELECT account_id, at, author, cheating, note FROM signal_reviews
                 WHERE account_id = ?1",
                [account],
                review_from_row,
            )
            .optional()?;
        tx.commit()?;
        row.ok_or(StoreError::AccountNotFound(account))
    }

    /// The accounts that logged in from an address or on a PC of an account of another player banned at `now`, each with that
    /// account; of the addresses still kept.
    pub fn beside_banned(&self, now: OffsetDateTime) -> Result<Vec<(AccountId, AccountId)>> {
        let mut statement = self.store.conn.prepare_cached(
            "WITH used (account_id, place) AS (
                 SELECT account_id, address FROM login_addresses
                 UNION ALL SELECT account_id, pc FROM login_pcs)
             SELECT DISTINCT other.account_id, own.account_id
             FROM sanctions ban
             JOIN used own ON own.account_id = ban.account_id
             JOIN used other ON other.place = own.place AND other.account_id != own.account_id
             WHERE NOT EXISTS (SELECT 1 FROM network_players a
                 JOIN network_players b ON b.player = a.player
                 WHERE a.account_id = own.account_id AND b.account_id = other.account_id)
               AND ban.kind = 'ban' AND ban.lifted_at IS NULL
               AND (ban.ends_at IS NULL OR ban.ends_at > ?1)
             ORDER BY 1, 2",
        )?;
        let rows = statement.query_map([Ts(now)], |row| {
            Ok((AccountId(row.get(0)?), AccountId(row.get(1)?)))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The `limit` largest gains from play since `since` ([`crate::ItemSource::World`], what went
    /// taken off), the farthest past the others' first: by how many times the middle one of the
    /// other accounts' gains, an item nobody else gained after them. One not past the middle is
    /// left out.
    pub fn gains(&self, since: OffsetDateTime, limit: usize) -> Result<Vec<Gain>> {
        let mut statement = self.store.conn.prepare_cached(
            "SELECT prefab, account_id, SUM(delta) FROM item_ledger
             WHERE at >= ?1 AND source = 'world'
             GROUP BY prefab, account_id HAVING SUM(delta) > 0 ORDER BY prefab, 3",
        )?;
        let rows = statement.query_map([Ts(since)], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (AccountId(row.get(1)?), row.get::<_, i64>(2)?),
            ))
        })?;
        let mut items = BTreeMap::<String, Vec<(AccountId, i64)>>::new();
        for row in rows {
            let (prefab, gain) = row?;
            items.entry(prefab).or_default().push(gain);
        }
        let mut gains = Vec::new();
        for (prefab, all) in &items {
            for (index, &(account, gained)) in all.iter().enumerate() {
                let others = all.len() - 1;
                // The middle of the others: `all` is sorted, and `index` stands out of it.
                let middle = others.saturating_sub(1) / 2;
                let middle = if middle >= index { middle + 1 } else { middle };
                let median = all.get(middle).map(|(_, gained)| *gained);
                if median.is_some_and(|median| gained <= median) {
                    continue;
                }
                gains.push(Gain {
                    account,
                    prefab: prefab.clone(),
                    gained,
                    others,
                    median,
                });
            }
        }
        #[expect(clippy::cast_precision_loss, reason = "a ranking")]
        let times = |gain: &Gain| gain.median.map_or(0.0, |m| gain.gained as f64 / m as f64);
        gains.sort_by(|a, b| {
            let by_times = times(b).total_cmp(&times(a));
            by_times.then_with(|| b.gained.cmp(&a.gained))
        });
        gains.truncate(limit);
        Ok(gains)
    }

    /// Drops the signals last seen over `days` days ago; returns how many. Not audited.
    pub fn prune(&mut self, days: i64) -> Result<usize> {
        let before = ts::now() - Duration::days(days);
        let gone =
            (self.store.conn).execute("DELETE FROM signals WHERE last_at < ?1", [Ts(before)])?;
        Ok(gone)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::ItemRow;
    use crate::moderation::{NewSanction, SanctionKind};

    const ADMIN: Actor = Actor::Admin { uid: 1, pid: 1 };

    fn store_with(names: &[&str]) -> (Store, Vec<AccountId>) {
        let mut store = Store::open_in_memory().unwrap();
        let ids = names.iter().zip(1000000000..).map(|(name, id): (_, u64)| {
            let made = store.accounts().allow(ADMIN, &id.to_string(), Some(name));
            made.unwrap().id
        });
        let ids = ids.collect();
        (store, ids)
    }

    #[test]
    fn signals_are_kept_added_to_reviewed_and_pruned() {
        let (mut store, ids) = store_with(&["Zed"]);
        let now = ts::now();
        let row = SignalRow {
            id: 0,
            account: ids[0],
            kind: "speed".into(),
            world: Some(4),
            first_at: now - Duration::minutes(5),
            last_at: now - Duration::minutes(4),
            count: 3,
            worst: Some(12.5),
            detail: String::new(),
        };
        let gone = SignalRow {
            account: AccountId(999),
            ..row.clone()
        };
        let kept = store.signals().keep(&[row.clone(), gone]).unwrap();
        assert_eq!(kept[1], 0, "an account that is gone keeps none");
        let more = SignalRow {
            id: kept[0],
            last_at: now,
            count: 7,
            worst: Some(80.0),
            ..row
        };
        assert_eq!(
            store.signals().keep(std::slice::from_ref(&more)).unwrap(),
            [kept[0]]
        );
        let since = now - Duration::days(1);
        assert_eq!(store.signals().since(since, None).unwrap().len(), 1);
        assert_eq!(store.signals().since(since, Some(ids[0])).unwrap(), [more]);

        let long = "x".repeat(REVIEW_NOTE_MAX + 1);
        assert!(
            store
                .signals()
                .review(ADMIN, ids[0], "a", true, &long)
                .is_err()
        );
        store
            .signals()
            .review(ADMIN, ids[0], "a", true, "flew")
            .unwrap();
        let last = store
            .signals()
            .review(ADMIN, ids[0], "b", false, "lag")
            .unwrap();
        assert_eq!(store.signals().reviews().unwrap(), [(ids[0], last)].into());

        assert_eq!(store.signals().prune(1).unwrap(), 0);
        assert_eq!(store.signals().prune(-1).unwrap(), 1);
    }

    #[test]
    fn an_account_beside_a_banned_one_shows_while_the_ban_holds() {
        let (mut store, ids) = store_with(&["Bad", "Alt", "Fair"]);
        let now = ts::now();
        for (account, address) in [(0, "192.0.2.1"), (1, "192.0.2.1"), (2, "192.0.2.9")] {
            let mut moderation = store.moderation();
            moderation
                .logged_in_from(ids[account], address, now)
                .unwrap();
        }
        assert!(store.signals().beside_banned(now).unwrap().is_empty());
        let ban = NewSanction {
            kind: SanctionKind::Ban,
            channel: None,
            reason: "cheats",
            ends_at: Some(now + Duration::hours(1)),
            told: None,
        };
        store.moderation().sanction(ADMIN, ids[0], &ban).unwrap();
        assert_eq!(
            store.signals().beside_banned(now).unwrap(),
            [(ids[1], ids[0])]
        );
        let later = now + Duration::hours(2);
        assert!(store.signals().beside_banned(later).unwrap().is_empty());
    }

    #[test]
    fn gains_rank_past_the_middle_of_the_others() {
        let (mut store, ids) = store_with(&["A", "B", "C", "D"]);
        for (account, count) in ids.iter().zip([10, 12, 14, 900]) {
            let row = |prefab: &str, slot, count| ItemRow {
                container: 203,
                slot,
                prefab: prefab.into(),
                count,
                data: None,
            };
            let mut filled = vec![row("item/ore", 0, count)];
            if *account == ids[0] {
                filled.push(row("item/rare", 1, 5000));
            }
            store.items().write(*account, &filled, &[]).unwrap();
        }
        let since = ts::now() - Duration::hours(1);
        let gains = store.signals().gains(since, 9).unwrap();
        let shown: Vec<_> = gains
            .iter()
            .map(|g| (g.account, g.prefab.as_str(), g.gained, g.others, g.median))
            .collect();
        assert_eq!(shown[0], (ids[3], "item/ore", 900, 3, Some(12)));
        assert_eq!(shown[1], (ids[2], "item/ore", 14, 3, Some(12)));
        assert_eq!(shown[2], (ids[0], "item/rare", 5000, 0, None));
        assert_eq!(store.signals().gains(since, 1).unwrap().len(), 1);
    }
}
