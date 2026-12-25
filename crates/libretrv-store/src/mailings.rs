//! News by mail: who agreed to it, and the mailings that go out to them one mail at a time.

use rusqlite::{Connection, OptionalExtension, params};
use time::{Duration, OffsetDateTime};

use crate::Store;
use crate::audit::{self, Actor};
use crate::error::{Result, StoreError};
use crate::ids::AccountId;
use crate::ts::Ts;

/// Most news mails in 24 hours.
pub const NEWS_PER_DAY: u32 = 500;
/// How often a mail of a mailing is tried.
pub const NEWS_TRIES: u32 = 3;
/// How long a finished mailing is kept.
const KEPT_FOR: Duration = Duration::days(90);
/// The kind of a mail that an admin writes to one player.
pub const ADMIN_MAIL: &str = "admin";
/// Most mails that admins write to one player in 24 hours.
pub const ADMIN_MAILS_PER_PLAYER: u32 = 5;
/// Most mails that admins write to single players in an hour.
pub const ADMIN_MAILS_PER_HOUR: u32 = 30;

/// A mailing and how far it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mailing {
    pub id: i64,
    pub title: String,
    pub text: String,
    pub created_at: OffsetDateTime,
    pub created_by: String,
    pub stopped: bool,
    pub waiting: u32,
    pub sent: u32,
    pub failed: u32,
    /// Those who took their agreement back before their turn, or whose turn never came.
    pub left: u32,
}

/// The next mail of a mailing.
#[derive(Clone, PartialEq, Eq)]
pub struct DueNews {
    pub mailing: i64,
    pub account: AccountId,
    pub to: String,
    pub title: String,
    pub text: String,
    pub stop_key: String,
}

/// The mailings; obtained from [`Store::mailings`].
pub struct Mailings<'s> {
    pub(crate) store: &'s mut Store,
}

/// The accounts that get news: they agreed, proved an address, and stay.
const RECEIVERS: &str = "FROM news_agreements n JOIN accounts a ON a.id = n.account_id
     JOIN account_emails e ON e.account_id = a.id
     WHERE n.agreed_at IS NOT NULL AND a.allowed = 1
       AND NOT EXISTS (SELECT 1 FROM account_deletions d WHERE d.account_id = a.id)
       AND NOT EXISTS (SELECT 1 FROM account_logins l WHERE l.account_id = a.id
           AND (l.approved = 0 OR l.provisional_until IS NOT NULL))";

fn receivers(conn: &Connection) -> Result<u32> {
    let sql = format!("SELECT count(*) {RECEIVERS}");
    Ok(conn.query_row(&sql, [], |row| row.get(0))?)
}

impl Mailings<'_> {
    /// Whether `account` agreed to news by mail.
    pub fn agreed(&self, account: AccountId) -> Result<bool> {
        let sql = "SELECT agreed_at IS NOT NULL FROM news_agreements WHERE account_id = ?1";
        let conn = &self.store.conn;
        let agreed = conn
            .query_row(sql, [account], |row| row.get(0))
            .optional()?;
        Ok(agreed.unwrap_or(false))
    }

    /// Keeps whether `account` agrees; `stop_key` ends it if it has no key yet.
    pub fn agree(
        &mut self,
        account: AccountId,
        agrees: bool,
        stop_key: &str,
        now: OffsetDateTime,
    ) -> Result<()> {
        if agrees {
            self.store.conn.execute(
                "INSERT INTO news_agreements (account_id, agreed_at, stop_key) VALUES (?1, ?2, ?3)
                 ON CONFLICT (account_id) DO UPDATE SET agreed_at = coalesce(agreed_at, ?2)",
                params![account, Ts(now), stop_key],
            )?;
        } else {
            let sql = "UPDATE news_agreements SET agreed_at = NULL WHERE account_id = ?1";
            self.store.conn.execute(sql, [account])?;
        }
        Ok(())
    }

    /// Whether a mail had `stop_key`.
    pub fn knows(&self, stop_key: &str) -> Result<bool> {
        let sql = "SELECT 1 FROM news_agreements WHERE stop_key = ?1";
        Ok(self.store.conn.prepare_cached(sql)?.exists([stop_key])?)
    }

    /// Takes back the agreement that `stop_key` is of; whether there is such a key.
    pub fn stop_by_key(&mut self, stop_key: &str) -> Result<bool> {
        let sql = "UPDATE news_agreements SET agreed_at = NULL WHERE stop_key = ?1";
        Ok(self.store.conn.execute(sql, [stop_key])? > 0)
    }

    /// How many get a mailing now.
    pub fn receivers(&self) -> Result<u32> {
        receivers(&self.store.conn)
    }

    /// Starts a mailing by `by` to the `expected` players who agreed; refused when they are another number by now, or
    /// while one goes out.
    pub fn start(
        &mut self,
        actor: Actor,
        by: &str,
        (title, text): (&str, &str),
        expected: u32,
        now: OffsetDateTime,
    ) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        let refuse = |why| Err(StoreError::AdminRefused(why));
        let going = "SELECT 1 FROM mailing_receivers WHERE outcome = 'waiting' LIMIT 1";
        if tx.prepare(going)?.exists([])? {
            return refuse("another mailing still goes out; wait for it or stop it");
        }
        match receivers(&tx)? {
            0 => return refuse("nobody agreed to news by mail"),
            count if count != expected => {
                return refuse("the number of receivers changed; look at the preview again");
            }
            _ => {}
        }
        tx.execute(
            "INSERT INTO mailings (title, text, created_at, created_by) VALUES (?1, ?2, ?3, ?4)",
            params![title, text, Ts(now), by],
        )?;
        let id = tx.last_insert_rowid();
        let sql = format!(
            "INSERT INTO mailing_receivers (mailing_id, account_id) SELECT ?1, a.id {RECEIVERS}"
        );
        tx.execute(&sql, [id])?;
        let note = format!("{title}: to {expected}");
        audit::note(&tx, actor, "mail.send", &format!("mailing:{id}"), &note)?;
        tx.commit()?;
        Ok(())
    }

    /// The next mail to send; `None` when none waits or [`NEWS_PER_DAY`] went out in the last 24 hours. Who took
    /// their agreement back since the start is passed over.
    pub fn next(&mut self, now: OffsetDateTime) -> Result<Option<DueNews>> {
        let tx = self.store.conn.transaction()?;
        let sql = "SELECT count(*) FROM mailing_receivers WHERE outcome = 'sent' AND done_at > ?1";
        let day = Ts(now.saturating_sub(Duration::days(1)));
        let sent: u32 = tx.query_row(sql, [day], |row| row.get(0))?;
        if sent >= NEWS_PER_DAY {
            return Ok(None);
        }
        tx.execute(
            &format!(
                "UPDATE mailing_receivers SET outcome = 'left', done_at = ?1
                 WHERE outcome = 'waiting' AND account_id NOT IN (SELECT a.id {RECEIVERS})"
            ),
            [Ts(now)],
        )?;
        let due = tx
            .query_row(
                "SELECT r.mailing_id, r.account_id, e.email, m.title, m.text, n.stop_key
                 FROM mailing_receivers r JOIN mailings m ON m.id = r.mailing_id
                 JOIN account_emails e ON e.account_id = r.account_id
                 JOIN news_agreements n ON n.account_id = r.account_id
                 WHERE r.outcome = 'waiting' ORDER BY r.mailing_id, r.tries, r.account_id LIMIT 1",
                [],
                |row| {
                    Ok(DueNews {
                        mailing: row.get(0)?,
                        account: row.get(1)?,
                        to: row.get(2)?,
                        title: row.get(3)?,
                        text: row.get(4)?,
                        stop_key: row.get(5)?,
                    })
                },
            )
            .optional()?;
        tx.commit()?;
        Ok(due)
    }

    /// Writes down that `account`'s mail of `mailing` went out, or that a try failed.
    pub fn tried(
        &mut self,
        mailing: i64,
        account: AccountId,
        sent: bool,
        now: OffsetDateTime,
    ) -> Result<()> {
        self.store.conn.execute(
            "UPDATE mailing_receivers SET tries = tries + 1,
                 outcome = CASE WHEN ?3 THEN 'sent' WHEN tries + 1 >= ?5 THEN 'failed' ELSE outcome END,
                 done_at = CASE WHEN ?3 OR tries + 1 >= ?5 THEN ?4 END
             WHERE mailing_id = ?1 AND account_id = ?2 AND (outcome = 'waiting' OR ?3)",
            params![mailing, account, sent, Ts(now), NEWS_TRIES],
        )?;
        Ok(())
    }

    /// Stops mailing `id`; what went out stays sent.
    pub fn stop(&mut self, actor: Actor, id: i64, now: OffsetDateTime) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        let waiting = tx.execute(
            "UPDATE mailing_receivers SET outcome = 'left', done_at = ?2 WHERE mailing_id = ?1 AND outcome = 'waiting'",
            params![id, Ts(now)],
        )?;
        if waiting == 0 {
            return Err(StoreError::AdminRefused("no such mailing goes out"));
        }
        let sql = "UPDATE mailings SET stopped_at = ?2 WHERE id = ?1";
        tx.execute(sql, params![id, Ts(now)])?;
        let note = format!("{waiting} not mailed");
        audit::note(&tx, actor, "mail.stop", &format!("mailing:{id}"), &note)?;
        tx.commit()?;
        Ok(())
    }

    /// The mailings kept, the newest first.
    pub fn list(&self) -> Result<Vec<Mailing>> {
        let sql = "SELECT m.id, m.title, m.text, m.created_at, m.created_by, m.stopped_at IS NOT NULL,
                 count(*) FILTER (WHERE r.outcome = 'waiting'), count(*) FILTER (WHERE r.outcome = 'sent'),
                 count(*) FILTER (WHERE r.outcome = 'failed'), count(*) FILTER (WHERE r.outcome = 'left')
             FROM mailings m LEFT JOIN mailing_receivers r ON r.mailing_id = m.id
             GROUP BY m.id ORDER BY m.id DESC";
        let mut read = self.store.conn.prepare_cached(sql)?;
        let rows = read.query_map([], |row| {
            Ok(Mailing {
                id: row.get(0)?,
                title: row.get(1)?,
                text: row.get(2)?,
                created_at: row.get::<_, Ts>(3)?.0,
                created_by: row.get(4)?,
                stopped: row.get(5)?,
                waiting: row.get(6)?,
                sent: row.get(7)?,
                failed: row.get(8)?,
                left: row.get(9)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Drops the mailings that began long enough before `now` and are over.
    pub fn prune(&mut self, now: OffsetDateTime) -> Result<usize> {
        let sql = "DELETE FROM mailings WHERE created_at < ?1 AND NOT EXISTS
             (SELECT 1 FROM mailing_receivers r WHERE r.mailing_id = mailings.id AND r.outcome = 'waiting')";
        let before = Ts(now.saturating_sub(KEPT_FOR));
        Ok(self.store.conn.execute(sql, [before])?)
    }

    /// Queues a mail that an admin writes to `account` alone, at the address it proved.
    pub fn write_to(
        &mut self,
        actor: Actor,
        account: AccountId,
        title: &str,
        content: &str,
        now: OffsetDateTime,
    ) -> Result<()> {
        let to = self.store.auth().email(account)?;
        let to = to.ok_or(StoreError::AdminRefused(
            "this player has no confirmed email address",
        ))?;
        let tx = self.store.conn.transaction()?;
        let (lately, theirs): (u32, u32) = tx.query_row(
            "SELECT count(*) FILTER (WHERE created_at > ?2), count(*) FILTER (WHERE account_id = ?4) FROM mails
             WHERE kind = ?1 AND created_at > ?3",
            params![
                ADMIN_MAIL,
                Ts(now.saturating_sub(Duration::hours(1))),
                Ts(now.saturating_sub(Duration::days(1))),
                account
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if theirs >= ADMIN_MAILS_PER_PLAYER {
            return Err(StoreError::AdminRefused(
                "this player was written to often enough today",
            ));
        }
        if lately >= ADMIN_MAILS_PER_HOUR {
            return Err(StoreError::AdminRefused(
                "too many players were written to in the last hour; wait a while",
            ));
        }
        tx.execute(
            "INSERT INTO mails (kind, account_id, recipient, content, created_at, next_at, outcome)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, 'waiting')",
            params![ADMIN_MAIL, account, to, content, Ts(now)],
        )?;
        audit::note(&tx, actor, "mail.write", &account.audit_target(), title)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ts;

    /// A player with a login and a proven address.
    fn player(store: &mut Store, name: &str) -> AccountId {
        let id = store
            .accounts()
            .allow(Actor::server(), name, None)
            .unwrap()
            .id;
        let now = Ts(ts::now());
        let sql = "INSERT INTO account_logins (account_id, login_name, password_hash, created_at, changed_at)
                   VALUES (?1, ?2, '$argon2id$zq', ?3, ?3)";
        store.conn.execute(sql, params![id, name, now]).unwrap();
        let sql = "INSERT INTO account_emails (account_id, email, proven_at) VALUES (?1, ?2, ?3)";
        let address = format!("{name}@example.org");
        store.conn.execute(sql, params![id, address, now]).unwrap();
        id
    }

    #[test]
    fn only_who_agrees_until_its_turn_is_mailed() {
        let mut store = Store::open_in_memory().unwrap();
        let actor = Actor::Admin { uid: 7, pid: 1 };
        let ids: Vec<_> = ["801", "802", "803", "804"]
            .map(|name| player(&mut store, name))
            .into();
        let now = ts::now();
        let mut mailings = store.mailings();
        let refused = mailings.start(actor, "Zq", ("Hi", "Hello"), 0, now);
        assert!(refused.is_err(), "nobody agreed by default");
        for (id, key) in ids.iter().zip(["ka", "kb", "kc"]) {
            mailings.agree(*id, true, key, now).unwrap();
        }
        assert!(mailings.agreed(ids[0]).unwrap() && !mailings.agreed(ids[3]).unwrap());
        assert!(
            mailings
                .start(actor, "Zq", ("Hi", "Hello"), 2, now)
                .is_err()
        );
        mailings
            .start(actor, "Zq", ("Hi", "Hello"), 3, now)
            .unwrap();
        assert!(
            mailings
                .start(actor, "Zq", ("Hi", "Hello"), 3, now)
                .is_err(),
            "one at a time"
        );

        let first = mailings.next(now).unwrap().unwrap();
        assert_eq!(
            (first.to.as_str(), first.stop_key.as_str()),
            ("801@example.org", "ka")
        );
        mailings
            .tried(first.mailing, first.account, true, now)
            .unwrap();
        assert!(mailings.stop_by_key("kb").unwrap());
        assert!(!mailings.stop_by_key("zz").unwrap());
        // The key stays, so that the link of an old mail works after they agreed again.
        mailings.agree(ids[0], false, "x", now).unwrap();
        mailings.agree(ids[0], true, "y", now).unwrap();
        assert!(mailings.knows("ka").unwrap() && !mailings.knows("y").unwrap());

        for _ in 0..NEWS_TRIES {
            let due = mailings.next(now).unwrap().unwrap();
            assert_eq!(due.account, ids[2]);
            mailings
                .tried(due.mailing, due.account, false, now)
                .unwrap();
        }
        assert!(mailings.next(now).unwrap().is_none());
        let list = mailings.list().unwrap();
        let done = &list[0];
        assert_eq!(
            (done.waiting, done.sent, done.failed, done.left),
            (0, 1, 1, 1)
        );
        assert_eq!(mailings.prune(now + KEPT_FOR).unwrap(), 0);
        let later = now + KEPT_FOR + Duration::SECOND;
        assert_eq!(mailings.prune(later).unwrap(), 1);
    }

    #[test]
    fn a_day_has_its_most_and_a_stop_ends_it() {
        let mut store = Store::open_in_memory().unwrap();
        let actor = Actor::Admin { uid: 7, pid: 1 };
        let now = ts::now();
        let (one, two) = (player(&mut store, "811"), player(&mut store, "812"));
        let mut mailings = store.mailings();
        mailings.agree(one, true, "ka", now).unwrap();
        mailings.agree(two, true, "kb", now).unwrap();
        mailings
            .start(actor, "Zq", ("Hi", "Hello"), 2, now)
            .unwrap();
        let due = mailings.next(now).unwrap().unwrap();
        mailings.tried(due.mailing, due.account, true, now).unwrap();
        mailings
            .store
            .conn
            .execute_batch(&format!(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {NEWS_PER_DAY})
                 INSERT INTO mailings (title, text, created_at, created_by)
                     SELECT 'zq', 'zq', '2026-01-01T00:00:00.000000Z', 'zq' FROM n;
                 INSERT INTO mailing_receivers (mailing_id, account_id, outcome, done_at)
                     SELECT id, {}, 'sent', (SELECT max(done_at) FROM mailing_receivers) FROM mailings WHERE title = 'zq'",
                one.0
            ))
            .unwrap();
        assert!(mailings.next(now).unwrap().is_none());
        let tomorrow = now + Duration::days(1) + Duration::SECOND;
        assert!(mailings.next(tomorrow).unwrap().is_some());
        mailings.stop(actor, due.mailing, now).unwrap();
        assert!(mailings.next(tomorrow).unwrap().is_none());
        assert!(mailings.stop(actor, due.mailing, now).is_err());
    }

    #[test]
    fn one_player_is_written_to_a_few_times_a_day() {
        let mut store = Store::open_in_memory().unwrap();
        let actor = Actor::Admin { uid: 7, pid: 1 };
        let now = ts::now();
        let one = player(&mut store, "821");
        let bare = store.accounts().allow(actor, "822", None).unwrap().id;
        let mut mailings = store.mailings();
        assert!(mailings.write_to(actor, bare, "Hi", "{}", now).is_err());
        for _ in 0..ADMIN_MAILS_PER_PLAYER {
            mailings.write_to(actor, one, "Hi", "{}", now).unwrap();
        }
        assert!(mailings.write_to(actor, one, "Hi", "{}", now).is_err());
        let tomorrow = now + Duration::days(1) + Duration::SECOND;
        mailings.write_to(actor, one, "Hi", "{}", tomorrow).unwrap();

        store.mailings().agree(one, true, "zqkey", now).unwrap();
        let theirs = store.export_for_player(one).unwrap().to_string();
        assert!(theirs.contains("agreed_at") && !theirs.contains("zqkey"));
        store.erase_account(actor, one).unwrap();
        assert!(!store.mailings().knows("zqkey").unwrap());
    }
}
