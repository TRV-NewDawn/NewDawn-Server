//! Appeals: what a banned player writes about its ban, once for each, and what the admins reply.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::json;
use time::OffsetDateTime;

use crate::Store;
use crate::audit::{self, Actor};
use crate::error::{Result, StoreError};
use crate::events::{self, EventKind};
use crate::ids::AccountId;
use crate::moderation::{self, SanctionKind, SanctionRow};
use crate::ts::{self, Ts};

/// The longest appeal and the longest reply, in characters.
pub const APPEAL_MAX: usize = 1000;

/// An appeal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppealRow {
    pub id: i64,
    pub account: AccountId,
    /// The ban it is about.
    pub sanction: i64,
    pub text: String,
    pub created_at: OffsetDateTime,
    /// `None` until an admin answered.
    pub answer: Option<Answer>,
}

/// What an admin replied to an appeal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub text: String,
    pub at: OffsetDateTime,
    /// Who, for the admins alone.
    pub by: Option<String>,
    /// Whether it lifted the ban.
    pub lifted: bool,
}

pub(crate) const APPEAL_COLUMNS: &str =
    "id, account_id, sanction_id, text, created_at, reply, answered_at, answered_by, lifted";

pub(crate) fn appeal_from_row(row: &Row<'_>) -> rusqlite::Result<AppealRow> {
    let answer = match (row.get(5)?, row.get::<_, Option<Ts>>(6)?) {
        (Some(text), Some(at)) => Some(Answer {
            text,
            at: at.0,
            by: row.get(7)?,
            lifted: row.get(8)?,
        }),
        _ => None,
    };
    Ok(AppealRow {
        id: row.get(0)?,
        account: row.get(1)?,
        sanction: row.get(2)?,
        text: row.get(3)?,
        created_at: row.get::<_, Ts>(4)?.0,
        answer,
    })
}

fn appeal(conn: &Connection, id: i64) -> Result<AppealRow> {
    let sql = format!("SELECT {APPEAL_COLUMNS} FROM appeals WHERE id = ?1");
    let row = conn.query_row(&sql, [id], appeal_from_row).optional()?;
    row.ok_or(StoreError::AppealNotFound(id))
}

/// `text` with its lines ended by `\n` and nothing blank around it.
fn tidy(what: &str, text: &str) -> Result<String> {
    let text = text.replace("\r\n", "\n");
    let text = text.trim();
    let odd = |c: char| c.is_control() && c != '\n';
    if text.is_empty() || text.chars().count() > APPEAL_MAX || text.chars().any(odd) {
        return Err(StoreError::InvalidInput(format!(
            "{what} must be 1 to {APPEAL_MAX} characters, not blank, without control characters"
        )));
    }
    Ok(text.to_owned())
}

/// The appeals; obtained from [`Store::appeals`].
pub struct Appeals<'s> {
    pub(crate) store: &'s mut Store,
}

impl Appeals<'_> {
    /// Files `account`'s appeal against its ban `sanction`, in force at `now`; `None` when it has none such or
    /// appealed one that still holds.
    pub fn file(
        &mut self,
        account: AccountId,
        sanction: i64,
        text: &str,
        now: OffsetDateTime,
    ) -> Result<Option<AppealRow>> {
        let text = tidy("an appeal", text)?;
        let tx = self.store.conn.transaction()?;
        let filed = tx.execute(
            "INSERT INTO appeals (account_id, sanction_id, text, created_at)
             SELECT account_id, id, ?4, ?3 FROM sanctions
             WHERE id = ?1 AND account_id = ?2 AND kind = 'ban' AND lifted_at IS NULL
               AND (ends_at IS NULL OR ends_at > ?3)
               AND NOT EXISTS (
                   SELECT 1 FROM appeals JOIN sanctions AS held ON held.id = appeals.sanction_id
                   WHERE appeals.account_id = ?2 AND held.lifted_at IS NULL
                     AND (held.ends_at IS NULL OR held.ends_at > ?3))
             ON CONFLICT (sanction_id) DO NOTHING",
            params![sanction, account, Ts(now), text],
        )?;
        if filed == 0 {
            return Ok(None);
        }
        let id = tx.last_insert_rowid();
        let details = json!({ "appeal": id });
        events::record(&tx, EventKind::Appeal, Some(account), &details)?;
        let row = appeal(&tx, id)?;
        tx.commit()?;
        Ok(Some(row))
    }

    /// The appeals without an answer, or `all` of them, the oldest first, each with its ban.
    pub fn list(&mut self, all: bool) -> Result<Vec<(AppealRow, SanctionRow)>> {
        let mut read = self.store.conn.prepare_cached(&format!(
            "SELECT {APPEAL_COLUMNS} FROM appeals WHERE ?1 OR reply IS NULL ORDER BY id"
        ))?;
        let rows = read.query_map([all], appeal_from_row)?;
        rows.map(|row| {
            let row = row?;
            let ban = moderation::sanction_of(&self.store.conn, row.sanction)?;
            Ok((row, ban))
        })
        .collect()
    }

    /// Those of `account`, the last first.
    pub fn of(&mut self, account: AccountId) -> Result<Vec<AppealRow>> {
        let mut read = self.store.conn.prepare_cached(&format!(
            "SELECT {APPEAL_COLUMNS} FROM appeals WHERE account_id = ?1 ORDER BY id DESC"
        ))?;
        let rows = read.query_map([account], appeal_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Answers appeal `id` with `reply` as `by`, and with `lift` lifts every ban its player still has; audited as
    /// `appeals.answer`, without the reply.
    pub fn answer(
        &mut self,
        actor: Actor,
        by: &str,
        id: i64,
        reply: &str,
        lift: bool,
    ) -> Result<(AppealRow, SanctionRow)> {
        let reply = tidy("a reply", reply)?;
        let now = ts::now();
        let tx = self.store.conn.transaction()?;
        let row = appeal(&tx, id)?;
        if row.answer.is_some() {
            return Err(StoreError::AppealAnswered(id));
        }
        let bans = match lift {
            true => moderation::in_force_of(&tx, row.account, SanctionKind::Ban, now)?,
            false => Vec::new(),
        };
        for ban in &bans {
            moderation::lift_row(&tx, actor, ban, now)?;
        }
        let lifted = !bans.is_empty();
        tx.execute(
            "UPDATE appeals SET reply = ?2, answered_at = ?3, answered_by = ?4, lifted = ?5 WHERE id = ?1",
            params![id, reply, Ts(now), by, lifted],
        )?;
        let how = if lifted { "ban lifted" } else { "ban kept" };
        let note = format!("appeal {id}: {how}");
        let target = row.account.audit_target();
        audit::note(&tx, actor, "appeals.answer", &target, &note)?;
        let answered = (
            appeal(&tx, id)?,
            moderation::sanction_of(&tx, row.sanction)?,
        );
        tx.commit()?;
        Ok(answered)
    }
}

impl SanctionRow {
    /// Whether its player may appeal it: a ban in force at `now`.
    #[must_use]
    pub fn may_be_appealed(&self, now: OffsetDateTime) -> bool {
        self.kind == SanctionKind::Ban && self.in_force(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewSanction;

    fn banned(store: &mut Store, id: &str, kind: SanctionKind) -> (AccountId, i64) {
        let actor = Actor::server();
        let account = store.accounts().allow(actor, id, None).unwrap().id;
        let new = NewSanction {
            kind,
            channel: None,
            reason: "zq internal",
            ends_at: None,
            told: None,
        };
        let row = store.moderation().sanction(actor, account, &new).unwrap();
        (account, row.id)
    }

    #[test]
    fn a_ban_is_appealed_once_by_its_player_and_the_answer_can_lift_it() {
        let mut store = Store::open_in_memory().unwrap();
        let (player, ban) = banned(&mut store, "zq1", SanctionKind::Ban);
        let (other, _) = banned(&mut store, "zq2", SanctionKind::Ban);
        let (muted, mute) = banned(&mut store, "zq3", SanctionKind::Mute);
        let now = ts::now();
        let mut appeals = store.appeals();
        assert_eq!(appeals.file(other, ban, "zq", now).unwrap(), None);
        assert_eq!(appeals.file(muted, mute, "zq", now).unwrap(), None);
        assert!(appeals.file(player, ban, " \r\n ", now).is_err());
        assert!(
            appeals
                .file(player, ban, &"z".repeat(APPEAL_MAX + 1), now)
                .is_err()
        );
        let filed = appeals
            .file(player, ban, "zq\r\nqz ", now)
            .unwrap()
            .unwrap();
        assert_eq!(filed.text, "zq\nqz");
        assert_eq!(appeals.file(player, ban, "zq", now).unwrap(), None);
        assert_eq!(appeals.list(false).unwrap().len(), 1);

        let actor = Actor::server();
        let (row, ban) = appeals
            .answer(actor, "admin Zq", filed.id, "zq reply", true)
            .unwrap();
        let answer = row.answer.unwrap();
        assert!(answer.lifted && ban.lifted_at.is_some());
        assert_eq!(
            (&*answer.text, answer.by.as_deref()),
            ("zq reply", Some("admin Zq"))
        );
        assert!(matches!(
            appeals.answer(actor, "admin Zq", filed.id, "zq", false),
            Err(StoreError::AppealAnswered(_))
        ));
        assert!(appeals.list(false).unwrap().is_empty());
        assert_eq!(appeals.of(player).unwrap().len(), 1);

        let theirs = store.export_for_player(player).unwrap().to_string();
        assert!(theirs.contains("zq reply"));
        assert!(!theirs.contains("admin Zq") && !theirs.contains("internal"));
        store.erase_account(actor, player).unwrap();
        assert!(store.appeals().of(player).unwrap().is_empty());
    }

    #[test]
    fn an_answer_after_the_ban_lifts_nothing() {
        let mut store = Store::open_in_memory().unwrap();
        let (player, ban) = banned(&mut store, "zq1", SanctionKind::Ban);
        let filed = store
            .appeals()
            .file(player, ban, "zq", ts::now())
            .unwrap()
            .unwrap();
        let actor = Actor::server();
        store
            .moderation()
            .lift(actor, player, SanctionKind::Ban)
            .unwrap();
        let (row, _) = store
            .appeals()
            .answer(actor, "uid 1", filed.id, "zq", true)
            .unwrap();
        assert!(!row.answer.unwrap().lifted);
    }
}
