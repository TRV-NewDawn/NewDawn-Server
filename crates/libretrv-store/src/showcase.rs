//! Builds that players show and vote on, in rounds that admins open and close: each with a picture of it as it was
//! when it was sent, seen by nobody else until an admin or a moderator lets it.

use rusqlite::{Connection, OptionalExtension, params};

use crate::Store;
use crate::audit::{self, Actor};
use crate::error::{Result, StoreError};
use crate::ids::{AccountId, ClubId};
use crate::ts::{self, Ts};
use crate::visibility::SHOWABLE;

/// Most entries of a round that wait at once.
const WAITING_MAX: i64 = 200;

text_enum! {
    /// Where an entry is.
    pub enum EntryState("entry state") {
        Waiting => "waiting",
        Shown => "shown",
        /// Refused, or taken away again.
        Refused => "refused",
    }
}

/// A round.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Round {
    pub id: i64,
    pub title: String,
    /// What a voter has played at least.
    pub minutes: i64,
    /// How many places it has.
    pub winners: i64,
    pub opened_at: i64,
    pub closed_at: Option<i64>,
    /// The entries shown and those that wait.
    pub shown: i64,
    pub waiting: i64,
    pub votes: i64,
}

/// What an entry shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Build {
    /// The cornerstone in this slot.
    Cornerstone(u8),
    /// The world of this club, `None` for one that is gone, and the club's name then.
    Club(Option<ClubId>, String),
}

/// An entry as a player sends it.
#[derive(Clone, Debug)]
pub struct NewEntry {
    pub build: Build,
    pub title: String,
    pub text: String,
    pub png: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: i64,
    pub round: i64,
    pub account: AccountId,
    /// The player's name in game; empty for one without.
    pub name: String,
    pub build: Build,
    pub title: String,
    pub text: String,
    pub state: EntryState,
    /// Why it was refused.
    pub reason: Option<String>,
    pub submitted_at: i64,
    pub votes: i64,
    /// Its place once the round is over.
    pub place: Option<i64>,
}

/// What came of sending an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submitted {
    Filed(i64),
    /// No round is open.
    Closed,
    /// The player has one in it.
    Already,
    /// The club has one in it.
    ClubHasOne,
    /// Too many wait.
    Full,
    /// Nobody may see the player now.
    KeptOut,
}

/// What came of a vote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Voted {
    Cast,
    /// There is no such entry in a round that is open.
    Gone,
    Own,
    /// The voter has to have played this many minutes.
    TooNew(i64),
    KeptOut,
}

const ROUND: &str = "r.id, r.title, r.minutes, r.winners, r.opened_at, r.closed_at,
    (SELECT count(*) FROM showcase_entries e WHERE e.round_id = r.id AND e.state = 'shown'),
    (SELECT count(*) FROM showcase_entries e WHERE e.round_id = r.id AND e.state = 'waiting'),
    (SELECT count(*) FROM showcase_votes v WHERE v.round_id = r.id)";

fn round_in(row: &rusqlite::Row<'_>) -> rusqlite::Result<Round> {
    Ok(Round {
        id: row.get(0)?,
        title: row.get(1)?,
        minutes: row.get(2)?,
        winners: row.get(3)?,
        opened_at: row.get(4)?,
        closed_at: row.get(5)?,
        shown: row.get(6)?,
        waiting: row.get(7)?,
        votes: row.get(8)?,
    })
}

const ENTRY: &str =
    "e.id, e.round_id, e.account_id, coalesce(a.display_name, ''), e.slot, e.club_id,
    coalesce(c.name, e.club_name, ''), e.title, e.text, e.state, e.reason, e.submitted_at,
    coalesce(e.votes, (SELECT count(*) FROM showcase_votes v WHERE v.entry_id = e.id)), e.place
    FROM showcase_entries e JOIN accounts a ON a.id = e.account_id
    LEFT JOIN clubs c ON c.id = e.club_id AND c.disbanded_at IS NULL";

fn entry_in(row: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        id: row.get(0)?,
        round: row.get(1)?,
        account: row.get(2)?,
        name: row.get(3)?,
        build: match row.get::<_, Option<u8>>(4)? {
            Some(slot) => Build::Cornerstone(slot),
            None => Build::Club(row.get(5)?, row.get(6)?),
        },
        title: row.get(7)?,
        text: row.get(8)?,
        state: row.get(9)?,
        reason: row.get(10)?,
        submitted_at: row.get(11)?,
        votes: row.get(12)?,
        place: row.get(13)?,
    })
}

fn showable(conn: &Connection, account: AccountId) -> Result<bool> {
    let sql = format!("SELECT 1 FROM accounts a WHERE a.id = ?2 AND {SHOWABLE}");
    Ok(conn
        .prepare_cached(&sql)?
        .exists(params![Ts(ts::now()), account])?)
}

fn open_round(conn: &Connection) -> Result<Option<(i64, i64)>> {
    let sql = "SELECT id, minutes FROM showcase_rounds WHERE closed_at IS NULL";
    let mut read = conn.prepare_cached(sql)?;
    Ok(read
        .query_row([], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?)
}

/// The showcase; obtained from [`Store::showcase`].
pub struct Showcase<'s> {
    pub(crate) store: &'s mut Store,
}

impl Showcase<'_> {
    /// The rounds, the newest first.
    pub fn rounds(&self) -> Result<Vec<Round>> {
        let sql = format!("SELECT {ROUND} FROM showcase_rounds r ORDER BY r.id DESC");
        let mut read = self.store.conn.prepare_cached(&sql)?;
        let rounds = read.query_map([], round_in)?;
        Ok(rounds.collect::<rusqlite::Result<_>>()?)
    }

    /// Opens a round; refused while one is open. Audited as `showcase.open`.
    pub fn open(
        &mut self,
        actor: Actor,
        title: &str,
        (minutes, winners): (i64, i64),
        now: i64,
    ) -> Result<i64> {
        let tx = self.store.conn.transaction()?;
        if open_round(&tx)?.is_some() {
            let why = "a round is open already; close it first".to_owned();
            return Err(StoreError::InvalidInput(why));
        }
        tx.execute(
            "INSERT INTO showcase_rounds (title, minutes, winners, opened_at) VALUES (?1, ?2, ?3, ?4)",
            params![title, minutes, winners, now],
        )?;
        let id = tx.last_insert_rowid();
        audit::note(&tx, actor, "showcase.open", &format!("round:{id}"), title)?;
        tx.commit()?;
        Ok(id)
    }

    /// Closes the round `id` and gives its places: by votes, and by who sent it first among as many. An entry without a
    /// vote gets none. Whether it was open. Audited as `showcase.close`.
    pub fn close(&mut self, actor: Actor, id: i64, now: i64) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        let sql = "UPDATE showcase_rounds SET closed_at = ?2 WHERE id = ?1 AND closed_at IS NULL";
        if tx.execute(sql, [id, now])? == 0 {
            return Ok(false);
        }
        tx.execute(
            "UPDATE showcase_entries SET votes =
             (SELECT count(*) FROM showcase_votes v WHERE v.entry_id = showcase_entries.id) WHERE round_id = ?1",
            [id],
        )?;
        let sql = format!(
            "UPDATE showcase_entries SET place = w.place FROM (
                SELECT e.id, row_number() OVER (ORDER BY e.votes DESC, e.submitted_at, e.id) AS place
                FROM showcase_entries e JOIN accounts a ON a.id = e.account_id
                WHERE e.round_id = ?2 AND e.state = 'shown' AND e.votes > 0 AND {SHOWABLE}) w
             WHERE w.id = showcase_entries.id
             AND w.place <= (SELECT winners FROM showcase_rounds WHERE id = ?2)"
        );
        let placed = tx.execute(&sql, params![Ts(ts::now()), id])?;
        let note = format!("{placed} winners");
        audit::note(&tx, actor, "showcase.close", &format!("round:{id}"), &note)?;
        tx.commit()?;
        Ok(true)
    }

    fn read(&self, which: &str, with: impl rusqlite::Params) -> Result<Vec<Entry>> {
        let sql = format!("SELECT {ENTRY} WHERE {which}");
        let mut read = self.store.conn.prepare_cached(&sql)?;
        let entries = read.query_map(with, entry_in)?;
        Ok(entries.collect::<rusqlite::Result<_>>()?)
    }

    /// Every entry of the round `round`: those that wait first, the oldest first, then the newest first.
    pub fn all(&self, round: i64) -> Result<Vec<Entry>> {
        let which = "e.round_id = ?1 ORDER BY e.state <> 'waiting', e.place IS NULL, e.place,
            CASE e.state WHEN 'waiting' THEN e.id ELSE -e.id END";
        self.read(which, [round])
    }

    /// The entries of the round `round` that anyone may see: the winners, then the newest first.
    pub fn shown(&self, round: i64) -> Result<Vec<Entry>> {
        let which = format!(
            "e.round_id = ?2 AND e.state = 'shown' AND {SHOWABLE} ORDER BY e.place IS NULL, e.place, e.id DESC"
        );
        self.read(&which, params![Ts(ts::now()), round])
    }

    /// The entry `id` that anyone may see.
    pub fn shown_one(&self, id: i64) -> Result<Option<Entry>> {
        let which = format!("e.id = ?2 AND e.state = 'shown' AND {SHOWABLE}");
        Ok(self.read(&which, params![Ts(ts::now()), id])?.pop())
    }

    /// The entries of `account`, the newest first.
    pub fn of(&self, account: AccountId) -> Result<Vec<Entry>> {
        self.read("e.account_id = ?1 ORDER BY e.id DESC", [account])
    }

    /// The picture of the entry `id`, which anyone may see or is `of`'s own; any entry's for `admin`.
    pub fn picture(&self, id: i64, of: Option<AccountId>, admin: bool) -> Result<Option<Vec<u8>>> {
        let sql = format!(
            "SELECT p.png FROM showcase_pictures p JOIN showcase_entries e ON e.id = p.entry_id
             JOIN accounts a ON a.id = e.account_id
             WHERE e.id = ?2 AND (?4 OR e.account_id = ?3 OR (e.state = 'shown' AND {SHOWABLE}))"
        );
        let mut read = self.store.conn.prepare_cached(&sql)?;
        let with = params![Ts(ts::now()), id, of, admin];
        Ok(read.query_row(with, |row| row.get(0)).optional()?)
    }

    /// Whether `account` could send an entry now, `club`'s with one: [`Submitted::Filed`] of the round when so.
    pub fn may_submit(&self, account: AccountId, club: Option<ClubId>) -> Result<Submitted> {
        may_submit(&self.store.conn, account, club)
    }

    /// Files `entry` of `account` in the round that is open, in place of one of its that was refused.
    pub fn submit(&mut self, account: AccountId, entry: &NewEntry, now: i64) -> Result<Submitted> {
        let tx = self.store.conn.transaction()?;
        let (slot, club, club_name) = match &entry.build {
            Build::Cornerstone(slot) => (Some(*slot), None, None),
            Build::Club(club, name) => (None, *club, Some(name)),
        };
        let round = match may_submit(&tx, account, club)? {
            Submitted::Filed(round) => round,
            refused => return Ok(refused),
        };
        tx.execute(
            "DELETE FROM showcase_entries WHERE round_id = ?1 AND account_id = ?2 AND state = 'refused'",
            params![round, account],
        )?;
        tx.execute(
            "INSERT INTO showcase_entries (round_id, account_id, slot, club_id, club_name, title, text, submitted_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![round, account, slot, club, club_name, entry.title, entry.text, now],
        )?;
        let id = tx.last_insert_rowid();
        let sql = "INSERT INTO showcase_pictures (entry_id, png) VALUES (?1, ?2)";
        tx.execute(sql, params![id, entry.png])?;
        tx.commit()?;
        Ok(Submitted::Filed(id))
    }

    /// Deletes the entry `id` of `account` with its votes; whether it had it.
    pub fn withdraw(&mut self, account: AccountId, id: i64) -> Result<bool> {
        let sql = "DELETE FROM showcase_entries WHERE id = ?1 AND account_id = ?2";
        Ok(self.store.conn.execute(sql, params![id, account])? > 0)
    }

    /// The vote of `account` in the round that is open: the entry.
    pub fn vote_of(&self, account: AccountId) -> Result<Option<i64>> {
        let sql =
            "SELECT v.entry_id FROM showcase_votes v JOIN showcase_rounds r ON r.id = v.round_id
                   WHERE v.account_id = ?1 AND r.closed_at IS NULL";
        let mut read = self.store.conn.prepare_cached(sql)?;
        Ok(read.query_row([account], |row| row.get(0)).optional()?)
    }

    /// The vote of `account` for the entry `entry`, in place of the one it had in that round. `played` is the counter of
    /// the seconds played.
    pub fn vote(&mut self, account: AccountId, entry: i64, played: i64, now: i64) -> Result<Voted> {
        let tx = self.store.conn.transaction()?;
        let Some((round, minutes)) = open_round(&tx)? else {
            return Ok(Voted::Gone);
        };
        let sql = format!(
            "SELECT e.account_id FROM showcase_entries e JOIN accounts a ON a.id = e.account_id
             WHERE e.id = ?2 AND e.round_id = ?3 AND e.state = 'shown' AND {SHOWABLE}"
        );
        let owner: Option<AccountId> = tx
            .query_row(&sql, params![Ts(ts::now()), entry, round], |row| row.get(0))
            .optional()?;
        let Some(owner) = owner else {
            return Ok(Voted::Gone);
        };
        if owner == account {
            return Ok(Voted::Own);
        }
        if !showable(&tx, account)? {
            return Ok(Voted::KeptOut);
        }
        let seconds: Option<i64> = tx
            .query_row(
                "SELECT value FROM player_metrics WHERE account_id = ?1 AND metric = ?2",
                params![account, played],
                |row| row.get(0),
            )
            .optional()?;
        if seconds.unwrap_or_default() < minutes.saturating_mul(60) {
            return Ok(Voted::TooNew(minutes));
        }
        tx.execute(
            "INSERT INTO showcase_votes (round_id, account_id, entry_id, voted_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (round_id, account_id) DO UPDATE SET entry_id = excluded.entry_id, voted_at = excluded.voted_at",
            params![round, account, entry, now],
        )?;
        tx.commit()?;
        Ok(Voted::Cast)
    }

    /// Lets anyone see the entry `id`, or nobody, for `reason`, which its player reads. Audited as `showcase.decide`.
    pub fn decide(&mut self, actor: Actor, id: i64, refused: Option<&str>) -> Result<Entry> {
        let tx = self.store.conn.transaction()?;
        let sql = format!("SELECT {ENTRY} WHERE e.id = ?1");
        let entry = tx.query_row(&sql, [id], entry_in).optional()?;
        let Some(entry) = entry else {
            let why = "there is no such entry; its player may have taken it back".to_owned();
            return Err(StoreError::InvalidInput(why));
        };
        let over = "SELECT 1 FROM showcase_rounds WHERE id = ?1 AND closed_at IS NOT NULL";
        if refused.is_none() && tx.prepare(over)?.exists([entry.round])? {
            let why = "its round is over; nothing new is shown in it".to_owned();
            return Err(StoreError::InvalidInput(why));
        }
        let state = match refused {
            None => EntryState::Shown,
            Some(_) => EntryState::Refused,
        };
        let taken = "SELECT 1 FROM showcase_entries e JOIN showcase_entries o
            ON o.round_id = e.round_id AND o.club_id = e.club_id AND o.id <> e.id AND o.state <> 'refused'
            WHERE e.id = ?1";
        if refused.is_none() && tx.prepare(taken)?.exists([id])? {
            let why = "the club has another entry in this round".to_owned();
            return Err(StoreError::InvalidInput(why));
        }
        tx.execute(
            "UPDATE showcase_entries SET state = ?2, reason = ?3, place = CASE WHEN ?3 IS NULL THEN place END
             WHERE id = ?1",
            params![id, state, refused],
        )?;
        let note = match refused {
            None => format!("{}: shown", entry.title),
            Some(why) => format!("{}: not shown, {why}", entry.title),
        };
        let target = entry.account.audit_target();
        audit::note(&tx, actor, "showcase.decide", &target, &note)?;
        tx.commit()?;
        Ok(Entry {
            state,
            reason: refused.map(str::to_owned),
            ..entry
        })
    }
}

fn may_submit(conn: &Connection, account: AccountId, club: Option<ClubId>) -> Result<Submitted> {
    let Some((round, _)) = open_round(conn)? else {
        return Ok(Submitted::Closed);
    };
    if !showable(conn, account)? {
        return Ok(Submitted::KeptOut);
    }
    let sql = "SELECT 1 FROM showcase_entries WHERE round_id = ?1 AND account_id = ?2 AND state <> 'refused'";
    if conn.prepare_cached(sql)?.exists(params![round, account])? {
        return Ok(Submitted::Already);
    }
    let sql = "SELECT 1 FROM showcase_entries WHERE round_id = ?1 AND club_id = ?2 AND state <> 'refused'";
    if club.is_some() && conn.prepare_cached(sql)?.exists(params![round, club])? {
        return Ok(Submitted::ClubHasOne);
    }
    let sql = "SELECT count(*) FROM showcase_entries WHERE round_id = ?1 AND state = 'waiting'";
    let waiting: i64 = conn.query_row(sql, [round], |row| row.get(0))?;
    Ok(match waiting >= WAITING_MAX {
        true => Submitted::Full,
        false => Submitted::Filed(round),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAYED: i64 = 17;

    fn account(store: &mut Store, name: &str, minutes: i64) -> AccountId {
        let sql = "INSERT INTO accounts (glyph_account_id, display_name, allowed, created_at)
                   VALUES (?1, ?1, 1, '2026-01-01T00:00:00.000000Z')";
        store.conn.execute(sql, [name]).unwrap();
        let id = AccountId(store.conn.last_insert_rowid());
        store.metrics().put(id, PLAYED, minutes * 60).unwrap();
        id
    }

    fn entry(title: &str) -> NewEntry {
        NewEntry {
            build: Build::Cornerstone(0),
            title: title.to_owned(),
            text: String::new(),
            png: vec![1, 2, 3],
        }
    }

    #[test]
    fn a_round_goes_from_its_entries_to_its_winners() {
        let mut store = Store::open_in_memory().unwrap();
        let admin = Actor::server();
        let [ann, bob, cat, new] = [("ann", 90), ("bob", 90), ("cat", 90), ("new", 1)]
            .map(|(name, minutes)| account(&mut store, name, minutes));
        let filed = |store: &mut Store, who, title: &str| match store
            .showcase()
            .submit(who, &entry(title), 5)
            .unwrap()
        {
            Submitted::Filed(id) => id,
            other => panic!("{other:?}"),
        };
        let closed = store.showcase().submit(ann, &entry("Zq"), 5).unwrap();
        assert_eq!(closed, Submitted::Closed);
        let round = store
            .showcase()
            .open(admin, "Zq round", (60, 1), 1)
            .unwrap();
        assert!(store.showcase().open(admin, "Zq two", (60, 1), 1).is_err());

        let first = filed(&mut store, ann, "Zq castle");
        assert_eq!(
            store.showcase().submit(ann, &entry("Zq more"), 5).unwrap(),
            Submitted::Already
        );
        assert!(store.showcase().shown(round).unwrap().is_empty());
        assert!(
            store
                .showcase()
                .picture(first, None, false)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .showcase()
                .picture(first, Some(bob), false)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .showcase()
                .picture(first, Some(ann), false)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            store.showcase().vote(bob, first, PLAYED, 6).unwrap(),
            Voted::Gone
        );

        store
            .showcase()
            .decide(admin, first, Some("too small"))
            .unwrap();
        let first = filed(&mut store, ann, "Zq castle");
        let second = filed(&mut store, bob, "Zq tower");
        for id in [first, second] {
            store.showcase().decide(admin, id, None).unwrap();
        }
        assert!(
            store
                .showcase()
                .picture(first, None, false)
                .unwrap()
                .is_some()
        );
        let mut vote = |who, id| store.showcase().vote(who, id, PLAYED, 6).unwrap();
        assert_eq!(vote(ann, first), Voted::Own);
        assert_eq!(vote(new, first), Voted::TooNew(60));
        assert_eq!(vote(bob, first), Voted::Cast);
        assert_eq!(vote(cat, second), Voted::Cast);
        assert_eq!(vote(cat, first), Voted::Cast, "a vote can move");
        assert_eq!(store.showcase().vote_of(cat).unwrap(), Some(first));
        let votes = |store: &mut Store| {
            let shown = store.showcase().shown(round).unwrap();
            shown
                .iter()
                .map(|e| (e.id, e.votes, e.place))
                .collect::<Vec<_>>()
        };
        assert_eq!(votes(&mut store), [(second, 0, None), (first, 2, None)]);

        assert!(store.showcase().close(admin, round, 9).unwrap());
        assert!(!store.showcase().close(admin, round, 9).unwrap());
        assert_eq!(votes(&mut store), [(first, 2, Some(1)), (second, 0, None)]);
        assert_eq!(
            store.showcase().vote(cat, second, PLAYED, 9).unwrap(),
            Voted::Gone
        );
        store
            .showcase()
            .decide(admin, first, Some("copied"))
            .unwrap();
        assert_eq!(votes(&mut store), [(second, 0, None)]);
        assert!(store.showcase().decide(admin, first, None).is_err());
        assert!(!store.showcase().withdraw(ann, second).unwrap());
        assert!(store.showcase().withdraw(bob, second).unwrap());
        assert!(votes(&mut store).is_empty());
    }
}
