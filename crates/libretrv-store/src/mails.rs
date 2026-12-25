//! The mails trvd sends in the background, and what became of each (`mails`).

use rusqlite::{OptionalExtension, params};
use time::{Duration, OffsetDateTime};

use crate::ts::Ts;
use crate::{AccountId, Result, Store};

/// The pauses after a mail's first tries; the last one repeats.
const PAUSES: [Duration; 6] = [
    Duration::minutes(1),
    Duration::minutes(5),
    Duration::minutes(15),
    Duration::hours(1),
    Duration::hours(3),
    Duration::hours(6),
];

/// How long a mail is tried.
pub const TRIED_FOR: Duration = Duration::days(1);

/// How long what became of a mail is kept.
pub const KEPT_FOR: Duration = Duration::days(30);

text_enum! {
    /// What became of a mail.
    pub enum MailOutcome("mail outcome") {
        /// It is tried again.
        Waiting => "waiting",
        /// The mail server took it.
        Sent => "sent",
        /// It was given up.
        Failed => "failed",
    }
}

/// A mail that waits to be sent.
#[derive(Clone, PartialEq, Eq)]
pub struct DueMail {
    pub id: i64,
    pub kind: String,
    pub account: Option<AccountId>,
    pub to: String,
    /// What it says, as trvd writes it.
    pub content: String,
}

/// What became of a mail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MailRow {
    pub id: i64,
    pub kind: String,
    pub account: Option<AccountId>,
    pub created_at: OffsetDateTime,
    pub tries: u32,
    pub done_at: Option<OffsetDateTime>,
    pub outcome: MailOutcome,
    /// Why the last try failed; empty when none did.
    pub why: String,
}

/// Mail operations; obtained from [`Store::mails`].
pub struct Mails<'s> {
    store: &'s mut Store,
}

impl Store {
    /// The mails.
    pub fn mails(&mut self) -> Mails<'_> {
        Mails { store: self }
    }
}

impl Mails<'_> {
    /// Has a mail about `account` sent to `to`, from `now` on.
    pub fn queue(
        &mut self,
        kind: &str,
        account: Option<AccountId>,
        to: &str,
        content: &str,
        now: OffsetDateTime,
    ) -> Result<()> {
        self.store.conn.execute(
            "INSERT INTO mails (kind, account_id, recipient, content, created_at, next_at, outcome)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, 'waiting')",
            params![kind, account, to, content, Ts(now)],
        )?;
        Ok(())
    }

    /// Writes down a mail that was sent at once, or why it was not.
    pub fn note(
        &mut self,
        kind: &str,
        account: Option<AccountId>,
        failed: Option<&str>,
        now: OffsetDateTime,
    ) -> Result<()> {
        let outcome = match failed {
            None => MailOutcome::Sent,
            Some(_) => MailOutcome::Failed,
        };
        self.store.conn.execute(
            "INSERT INTO mails (kind, account_id, created_at, tries, done_at, outcome, why)
             VALUES (?1, ?2, ?3, 1, ?3, ?4, ?5)",
            params![kind, account, Ts(now), outcome, failed.unwrap_or_default()],
        )?;
        Ok(())
    }

    /// The mail that has waited longest for its try at `now`.
    pub fn due(&self, now: OffsetDateTime) -> Result<Option<DueMail>> {
        let sql = "SELECT id, kind, account_id, recipient, content FROM mails
                   WHERE outcome = 'waiting' AND next_at <= ?1 ORDER BY next_at, id LIMIT 1";
        let read = |row: &rusqlite::Row<'_>| {
            Ok(DueMail {
                id: row.get(0)?,
                kind: row.get(1)?,
                account: row.get(2)?,
                to: row.get(3)?,
                content: row.get(4)?,
            })
        };
        let conn = &self.store.conn;
        Ok(conn.query_row(sql, [Ts(now)], read).optional()?)
    }

    /// Mail `id` went out at `now`.
    pub fn sent(&mut self, id: i64, now: OffsetDateTime) -> Result<()> {
        self.end(id, MailOutcome::Sent, "", now)
    }

    /// Mail `id` will not be sent.
    pub fn give_up(&mut self, id: i64, why: &str, now: OffsetDateTime) -> Result<()> {
        self.end(id, MailOutcome::Failed, why, now)
    }

    fn end(&mut self, id: i64, outcome: MailOutcome, why: &str, now: OffsetDateTime) -> Result<()> {
        self.store.conn.execute(
            "UPDATE mails SET recipient = NULL, content = NULL, next_at = NULL, tries = tries + 1,
                 done_at = ?2, outcome = ?3, why = ?4
             WHERE id = ?1 AND outcome = 'waiting'",
            params![id, Ts(now), outcome, why],
        )?;
        Ok(())
    }

    /// The try of mail `id` at `now` failed: it waits for the next, or is given up a day after it
    /// was queued. Returns whether it waits.
    pub fn failed(&mut self, id: i64, why: &str, now: OffsetDateTime) -> Result<bool> {
        let sql = "SELECT created_at, tries FROM mails WHERE id = ?1 AND outcome = 'waiting'";
        let read = |row: &rusqlite::Row<'_>| Ok((row.get::<_, Ts>(0)?.0, row.get::<_, u32>(1)?));
        let found = self.store.conn.query_row(sql, [id], read).optional()?;
        let Some((created, tries)) = found else {
            return Ok(false);
        };
        let last = created.saturating_add(TRIED_FOR);
        if now >= last {
            self.give_up(id, why, now)?;
            return Ok(false);
        }
        let tries = usize::try_from(tries).unwrap_or(usize::MAX);
        let pause = PAUSES[tries.min(PAUSES.len() - 1)];
        let next = now.saturating_add(pause).min(last);
        self.store.conn.execute(
            "UPDATE mails SET next_at = ?2, tries = tries + 1, why = ?3 WHERE id = ?1",
            params![id, Ts(next), why],
        )?;
        Ok(true)
    }

    /// Drops what became of mails longer than [`KEPT_FOR`] before `now`. Returns how many.
    pub fn prune(&mut self, now: OffsetDateTime) -> Result<usize> {
        let sql = "DELETE FROM mails WHERE done_at < ?1";
        let before = Ts(now.saturating_sub(KEPT_FOR));
        Ok(self.store.conn.execute(sql, [before])?)
    }

    /// The newest `limit` mails, newest first.
    pub fn recent(&self, limit: u32) -> Result<Vec<MailRow>> {
        let mut read = self.store.conn.prepare(
            "SELECT id, kind, account_id, created_at, tries, done_at, outcome, why FROM mails
             ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = read.query_map([limit], |row| {
            Ok(MailRow {
                id: row.get(0)?,
                kind: row.get(1)?,
                account: row.get(2)?,
                created_at: row.get::<_, Ts>(3)?.0,
                tries: row.get(4)?,
                done_at: row.get::<_, Option<Ts>>(5)?.map(|at| at.0),
                outcome: row.get(6)?,
                why: row.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Actor;

    fn emptied(store: &Store) -> bool {
        let sql = "SELECT count(*) FROM mails WHERE recipient NOT NULL OR content NOT NULL";
        let left: i64 = store.conn.query_row(sql, [], |row| row.get(0)).unwrap();
        left == 0
    }

    #[test]
    fn a_mail_is_tried_for_a_day_then_forgotten() {
        let mut store = Store::open_in_memory().unwrap();
        let start = crate::ts::now();
        let mut mails = store.mails();
        mails
            .queue("test", None, "a@example.org", "hello", start)
            .unwrap();
        let mut now = start;
        let mut waits = Vec::new();
        loop {
            let due = mails.due(now).unwrap().unwrap();
            assert_eq!(
                (due.to.as_str(), due.content.as_str()),
                ("a@example.org", "hello")
            );
            if !mails.failed(due.id, "no answer", now).unwrap() {
                break;
            }
            let before = now;
            while mails.due(now).unwrap().is_none() {
                now += Duration::minutes(1);
            }
            waits.push((now - before).whole_minutes());
        }
        assert_eq!(waits, [1, 5, 15, 60, 180, 360, 360, 360, 99]);
        assert_eq!(now - start, TRIED_FOR);
        let row = &mails.recent(9).unwrap()[0];
        assert_eq!((row.outcome, row.tries), (MailOutcome::Failed, 10));
        assert_eq!((row.why.as_str(), row.done_at), ("no answer", Some(now)));
        assert!(mails.due(now + TRIED_FOR).unwrap().is_none());
        assert_eq!(mails.prune(now + KEPT_FOR).unwrap(), 0);
        assert!(emptied(&store));
        let later = now + KEPT_FOR + Duration::SECOND;
        assert_eq!(store.mails().prune(later).unwrap(), 1);
    }

    #[test]
    fn a_sent_mail_keeps_no_address_and_an_erased_account_no_mail() {
        let mut store = Store::open_in_memory().unwrap();
        let admin = Actor::Admin { uid: 1000, pid: 1 };
        let account = store.accounts().allow(admin, "123456789", None).unwrap().id;
        let now = crate::ts::now();
        let mut mails = store.mails();
        for _ in 0..2 {
            mails
                .queue("test", Some(account), "a@example.org", "hello", now)
                .unwrap();
        }
        mails
            .note("code", Some(account), Some("refused"), now)
            .unwrap();
        let due = mails.due(now).unwrap().unwrap();
        mails.sent(due.id, now).unwrap();
        assert!(!mails.failed(due.id, "late", now).unwrap());
        store.erase_account(admin, account).unwrap();
        assert!(emptied(&store), "the one that waited went too");
        let left = store.mails().recent(9).unwrap();
        let left: Vec<_> = left.iter().map(|row| (row.outcome, row.account)).collect();
        assert_eq!(
            left,
            [(MailOutcome::Failed, None), (MailOutcome::Sent, None)]
        );
    }
}
