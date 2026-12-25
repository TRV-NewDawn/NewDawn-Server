//! Webhooks: the addresses of other programs that are told of events, and how far each is.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::json;
use time::{Duration, OffsetDateTime};

use crate::Store;
use crate::audit::{self, Actor};
use crate::error::{Result, StoreError};
use crate::events::EventKind;
use crate::ts::{self, Ts};

/// Most webhooks.
pub const WEBHOOKS_MAX: i64 = 10;
/// How long one fails before it is switched off.
pub const FAILS_FOR: Duration = Duration::days(1);
/// The waits after a failure; the last one repeats.
const WAITS: [Duration; 6] = [
    Duration::seconds(30),
    Duration::minutes(2),
    Duration::minutes(10),
    Duration::minutes(30),
    Duration::hours(1),
    Duration::hours(3),
];

text_enum! {
    /// How a webhook is told.
    pub enum HookFormat("webhook format") {
        /// The event as JSON.
        Json => "json",
        /// A message as Discord takes it.
        Discord => "discord",
    }
}

/// What an admin sets of a webhook.
#[derive(Clone, PartialEq, Eq)]
pub struct NewHook {
    pub name: String,
    /// The address and its host; without it the one before stays.
    pub to: Option<(String, String)>,
    pub format: HookFormat,
    pub kinds: Vec<EventKind>,
}

/// A webhook.
#[derive(Clone, PartialEq, Eq)]
pub struct Hook {
    pub id: i64,
    pub name: String,
    pub url: String,
    pub host: String,
    pub format: HookFormat,
    pub kinds: Vec<EventKind>,
    pub signing_key: String,
    pub created_by: String,
    pub cursor: i64,
    pub on: bool,
    pub tries: u32,
    pub failing_since: Option<OffsetDateTime>,
    pub next_at: Option<OffsetDateTime>,
    pub why: String,
    pub sent_at: Option<OffsetDateTime>,
}

/// The webhooks; obtained from [`Store::webhooks`].
pub struct Webhooks<'s> {
    pub(crate) store: &'s mut Store,
}

const HOOKS: &str =
    "SELECT id, name, url, host, format, kinds, signing_key, created_by, cursor, is_on, tries,
     failing_since, next_at, why, sent_at FROM webhooks";

/// Forgets what went wrong.
const WELL: &str = "tries = 0, failing_since = NULL, next_at = NULL, why = ''";

const NEWEST: &str = "coalesce((SELECT seq FROM sqlite_sequence WHERE name = 'events'), 0)";

const GONE: StoreError = StoreError::AdminRefused("there is no such webhook");

fn from_row(row: &Row<'_>) -> rusqlite::Result<Hook> {
    let kinds: Vec<String> = serde_json::from_str(&row.get::<_, String>(5)?).unwrap_or_default();
    let at = |index| Ok::<_, rusqlite::Error>(row.get::<_, Option<Ts>>(index)?.map(|at| at.0));
    Ok(Hook {
        id: row.get(0)?,
        name: row.get(1)?,
        url: row.get(2)?,
        host: row.get(3)?,
        format: row.get(4)?,
        kinds: kinds.iter().filter_map(|kind| kind.parse().ok()).collect(),
        signing_key: row.get(6)?,
        created_by: row.get(7)?,
        cursor: row.get(8)?,
        on: row.get(9)?,
        tries: row.get(10)?,
        failing_since: at(11)?,
        next_at: at(12)?,
        why: row.get(13)?,
        sent_at: at(14)?,
    })
}

fn noted(conn: &Connection, actor: Actor, action: &str, id: i64) -> Result<()> {
    let sql = "SELECT name, host FROM webhooks WHERE id = ?1";
    let read = |row: &Row<'_>| {
        let (name, host): (String, String) = (row.get(0)?, row.get(1)?);
        Ok(format!("{name}, at {host}"))
    };
    let note = conn.query_row(sql, [id], read).optional()?.ok_or(GONE)?;
    audit::note(conn, actor, action, &format!("webhook:{id}"), &note)?;
    Ok(())
}

impl Webhooks<'_> {
    /// Every webhook.
    pub fn list(&self) -> Result<Vec<Hook>> {
        let sql = format!("{HOOKS} ORDER BY id");
        let mut read = self.store.conn.prepare_cached(&sql)?;
        let hooks = read.query_map([], from_row)?;
        Ok(hooks.collect::<rusqlite::Result<_>>()?)
    }

    /// Webhook `id`.
    pub fn get(&self, id: i64) -> Result<Hook> {
        let sql = format!("{HOOKS} WHERE id = ?1");
        let hook = self.store.conn.query_row(&sql, [id], from_row);
        hook.optional()?.ok_or(GONE)
    }

    /// Adds a webhook of `by` with the key `signing_key`, told of what happens from now on.
    pub fn add(
        &mut self,
        actor: Actor,
        by: &str,
        hook: &NewHook,
        signing_key: &str,
    ) -> Result<i64> {
        let Some((url, host)) = &hook.to else {
            return Err(StoreError::InvalidInput(
                "a webhook needs an address".into(),
            ));
        };
        let tx = self.store.conn.transaction()?;
        let held: i64 = tx.query_row("SELECT count(*) FROM webhooks", [], |row| row.get(0))?;
        if held >= WEBHOOKS_MAX {
            return Err(StoreError::AdminRefused(
                "there are 10 webhooks, the most there may be",
            ));
        }
        let kinds: Vec<_> = hook.kinds.iter().map(|kind| kind.as_str()).collect();
        tx.execute(
            &format!(
                "INSERT INTO webhooks (name, url, host, format, kinds, signing_key, created_at, created_by, cursor)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, {NEWEST})"
            ),
            params![
                hook.name,
                url,
                host,
                hook.format,
                json!(kinds).to_string(),
                signing_key,
                Ts(ts::now()),
                by
            ],
        )?;
        let id = tx.last_insert_rowid();
        noted(&tx, actor, "webhook.add", id)?;
        tx.commit()?;
        Ok(id)
    }

    /// Changes webhook `id`, which gets another chance when it failed.
    pub fn edit(&mut self, actor: Actor, id: i64, hook: &NewHook) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        let kinds: Vec<_> = hook.kinds.iter().map(|kind| kind.as_str()).collect();
        let (url, host) = hook.to.clone().unzip();
        tx.execute(
            &format!(
                "UPDATE webhooks SET name = ?2, url = coalesce(?3, url), host = coalesce(?4, host), format = ?5,
                     kinds = ?6, {WELL} WHERE id = ?1"
            ),
            params![
                id,
                hook.name,
                url,
                host,
                hook.format,
                json!(kinds).to_string()
            ],
        )?;
        noted(&tx, actor, "webhook.edit", id)?;
        tx.commit()?;
        Ok(())
    }

    /// Gives webhook `id` another key.
    pub fn set_key(&mut self, actor: Actor, id: i64, signing_key: &str) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        let sql = "UPDATE webhooks SET signing_key = ?2 WHERE id = ?1";
        tx.execute(sql, params![id, signing_key])?;
        noted(&tx, actor, "webhook.secret", id)?;
        tx.commit()?;
        Ok(())
    }

    /// Switches webhook `id`; on, it is told of what happens from now on.
    pub fn switch(&mut self, actor: Actor, id: i64, on: bool) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        if on {
            let sql = format!(
                "UPDATE webhooks SET is_on = 1, cursor = {NEWEST}, {WELL} WHERE id = ?1 AND is_on = 0"
            );
            tx.execute(&sql, [id])?;
        } else {
            tx.execute("UPDATE webhooks SET is_on = 0 WHERE id = ?1", [id])?;
        }
        let action = if on { "webhook.on" } else { "webhook.off" };
        noted(&tx, actor, action, id)?;
        tx.commit()?;
        Ok(())
    }

    /// Forgets webhook `id`.
    pub fn delete(&mut self, actor: Actor, id: i64) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        noted(&tx, actor, "webhook.delete", id)?;
        tx.execute("DELETE FROM webhooks WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(())
    }

    /// Those that are on and do not wait at `now`.
    pub fn due(&self, now: OffsetDateTime) -> Result<Vec<Hook>> {
        let sql = format!("{HOOKS} WHERE is_on = 1 AND (next_at IS NULL OR next_at <= ?1)");
        let mut read = self.store.conn.prepare_cached(&sql)?;
        let hooks = read.query_map([Ts(now)], from_row)?;
        Ok(hooks.collect::<rusqlite::Result<_>>()?)
    }

    /// Passes over all that happened until now, for every webhook, and what failed before.
    pub fn skip(&mut self) -> Result<()> {
        let sql = format!("UPDATE webhooks SET cursor = {NEWEST}, {WELL} WHERE is_on = 1");
        self.store.conn.execute(&sql, [])?;
        Ok(())
    }

    /// Webhook `id` is done with the events up to `cursor`; `sent` when it was told of the last one.
    pub fn moved(&mut self, id: i64, cursor: i64, sent: Option<OffsetDateTime>) -> Result<()> {
        let sql = match sent {
            Some(_) => format!(
                "UPDATE webhooks SET cursor = max(cursor, ?2), sent_at = ?3, {WELL} WHERE id = ?1"
            ),
            None => "UPDATE webhooks SET cursor = max(cursor, ?2) WHERE id = ?1 AND ?3 IS NULL"
                .to_owned(),
        };
        self.store
            .conn
            .execute(&sql, params![id, cursor, sent.map(Ts)])?;
        Ok(())
    }

    /// Telling webhook `id` failed: it is tried again later, not before `wait`, or switched off when it failed for
    /// [`FAILS_FOR`] or its address is `gone`. Returns whether it is still on.
    pub fn failed(
        &mut self,
        id: i64,
        why: &str,
        (wait, gone): (Option<Duration>, bool),
        now: OffsetDateTime,
    ) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        let sql = "SELECT tries, failing_since FROM webhooks WHERE id = ?1 AND is_on = 1";
        let read = |row: &Row<'_>| Ok((row.get::<_, u32>(0)?, row.get::<_, Option<Ts>>(1)?));
        let Some((tries, since)) = tx.query_row(sql, [id], read).optional()? else {
            return Ok(false);
        };
        let since = since.map_or(now, |since| since.0);
        let on = !gone && now - since < FAILS_FOR;
        let index = usize::try_from(tries).unwrap_or(usize::MAX);
        let pause = WAITS[index.min(WAITS.len() - 1)].max(wait.unwrap_or_default());
        tx.execute(
            "UPDATE webhooks SET tries = tries + 1, failing_since = ?2, next_at = ?3, why = ?4, is_on = ?5
             WHERE id = ?1",
            params![id, Ts(since), Ts(now.saturating_add(pause)), why, on],
        )?;
        if !on {
            noted(&tx, Actor::server(), "webhook.gave_up", id)?;
        }
        tx.commit()?;
        Ok(on)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hook(name: &str) -> NewHook {
        NewHook {
            name: name.to_owned(),
            to: Some((
                "https://hooks.example.org/zq-token".to_owned(),
                "hooks.example.org".to_owned(),
            )),
            format: HookFormat::Json,
            kinds: vec![EventKind::RareDrop, EventKind::ServerUp],
        }
    }

    fn happen(store: &mut Store) {
        let mut events = store.events();
        events
            .record(EventKind::ServerUp, None, &json!({}))
            .unwrap();
    }

    #[test]
    fn it_starts_from_now_and_never_goes_back() {
        let mut store = Store::open_in_memory().unwrap();
        let actor = Actor::Admin { uid: 7, pid: 1 };
        happen(&mut store);
        let id = store
            .webhooks()
            .add(actor, "Zq", &hook("Zq"), "key")
            .unwrap();
        assert_eq!(store.webhooks().get(id).unwrap().cursor, 1);
        happen(&mut store);
        store.webhooks().switch(actor, id, false).unwrap();
        assert!(store.webhooks().due(ts::now()).unwrap().is_empty());
        happen(&mut store);
        store.webhooks().switch(actor, id, true).unwrap();
        assert_eq!(store.webhooks().get(id).unwrap().cursor, 3);
        store.webhooks().moved(id, 2, None).unwrap();
        assert_eq!(store.webhooks().get(id).unwrap().cursor, 3);
        happen(&mut store);
        store.webhooks().skip().unwrap();
        assert_eq!(store.webhooks().get(id).unwrap().cursor, 4);

        let kept = NewHook {
            to: None,
            kinds: vec![EventKind::ContestWon],
            ..hook("New")
        };
        store.webhooks().edit(actor, id, &kept).unwrap();
        let held = store.webhooks().get(id).unwrap();
        assert!(held.url.ends_with("zq-token") && held.kinds == [EventKind::ContestWon]);
        let noted: i64 = store
            .conn
            .query_row(
                "SELECT count(*) FROM audit_log WHERE note LIKE '%zq-token%' OR target LIKE '%zq-token%'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(noted, 0, "the address is a secret");
        store.webhooks().delete(actor, id).unwrap();
        assert!(store.webhooks().edit(actor, id, &kept).is_err());
        assert!(store.webhooks().switch(actor, id, true).is_err());
        for _ in 0..WEBHOOKS_MAX {
            store
                .webhooks()
                .add(actor, "Zq", &hook("Zq"), "key")
                .unwrap();
        }
        assert!(
            store
                .webhooks()
                .add(actor, "Zq", &hook("Zq"), "key")
                .is_err()
        );
    }

    #[test]
    fn it_waits_longer_each_time_and_is_switched_off() {
        let mut store = Store::open_in_memory().unwrap();
        let actor = Actor::Admin { uid: 7, pid: 1 };
        let id = store
            .webhooks()
            .add(actor, "Zq", &hook("Zq"), "key")
            .unwrap();
        let start = ts::now();
        let mut now = start;
        let mut waits = Vec::new();
        loop {
            let on = store.webhooks().failed(id, "zq", (None, false), now);
            if !on.unwrap() {
                break;
            }
            assert!(store.webhooks().due(now).unwrap().is_empty());
            let next = store.webhooks().get(id).unwrap().next_at.unwrap();
            waits.push(next - now);
            now = next;
        }
        assert!(waits.is_sorted() && waits.len() > 6 && now - start >= FAILS_FOR);
        let off = store.webhooks().get(id).unwrap();
        assert!(!off.on && off.why == "zq");
        store.webhooks().switch(actor, id, true).unwrap();
        let hour = Some(Duration::hours(1));
        assert!(
            store
                .webhooks()
                .failed(id, "zq", (hour, false), now)
                .unwrap()
        );
        let held = store.webhooks().get(id).unwrap();
        assert!(held.next_at.unwrap() - now >= Duration::minutes(59));
        store.webhooks().moved(id, 9, Some(now)).unwrap();
        let held = store.webhooks().get(id).unwrap();
        assert_eq!(
            (held.tries, held.next_at, held.failing_since),
            (0, None, None)
        );
        assert!(
            !store
                .webhooks()
                .failed(id, "zq", (None, true), now)
                .unwrap()
        );
    }
}
