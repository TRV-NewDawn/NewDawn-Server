//! The people who administer the server: the name their proxy signs them in under, the name the
//! audit log shows and their role ([`Store::admins`]). Also the actions that wait until a second
//! one of them agrees, while that is on.

use rusqlite::{Connection, OptionalExtension, params};
use time::{Duration, OffsetDateTime};

use crate::audit::{self, Actor, AuditRecord};
use crate::error::{Result, StoreError};
use crate::ts::{self, Ts};
use crate::{SiteSetting, Store};

/// The longest sign-in name of an admin.
pub const ADMIN_LOGIN_MAX: usize = 64;

/// The longest shown name of an admin.
pub const ADMIN_NAME_MAX: usize = 40;

/// How long an action waits for a second admin.
pub const APPROVAL_LASTS: Duration = Duration::hours(24);

/// How many must be able to agree while a second admin is asked for: the one who asks and another.
const AGREEING_LEAST: usize = 2;

text_enum! {
    /// What an admin may do.
    pub enum AdminRole("admin role") {
        /// Everything; the only one who manages the admins and downloads backups.
        Owner => "owner",
        /// Everything but what is an owner's.
        Admin => "admin",
        /// Moderation.
        Moderator => "moderator",
        /// Events, and the talk around them.
        EventHost => "event_host",
        /// Looking, without changing anything.
        ReadOnly => "read_only",
    }
}

impl AdminRole {
    /// Whether they can agree to another admin's action, or ask for one.
    pub fn agrees(self) -> bool {
        matches!(self, Self::Owner | Self::Admin)
    }
}

/// An admin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminRow {
    /// Row id.
    pub id: i64,
    /// The name the proxy signs them in under, in lower case.
    pub login: String,
    /// The name the audit log and the panel show.
    pub name: String,
    /// What they may do.
    pub role: AdminRole,
    /// When they were added.
    pub added_at: OffsetDateTime,
}

/// An action that waits for a second admin, or one that was decided on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalRow {
    /// Row id.
    pub id: i64,
    /// Who asked: their id.
    pub asked_by: i64,
    /// And their name.
    pub asked_name: String,
    /// The method.
    pub method: String,
    /// Its parameters, as JSON.
    pub params: String,
    /// When they asked.
    pub asked_at: OffsetDateTime,
    /// When it lapses.
    pub ends_at: OffsetDateTime,
}

const ADMIN_COLUMNS: &str = "id, login, name, role, added_at";

fn admin_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AdminRow> {
    Ok(AdminRow {
        id: row.get(0)?,
        login: row.get(1)?,
        name: row.get(2)?,
        role: row.get(3)?,
        added_at: row.get::<_, Ts>(4)?.0,
    })
}

fn approval_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ApprovalRow> {
    Ok(ApprovalRow {
        id: row.get(0)?,
        asked_by: row.get(1)?,
        asked_name: row.get(2)?,
        method: row.get(3)?,
        params: row.get(4)?,
        asked_at: row.get::<_, Ts>(5)?.0,
        ends_at: row.get::<_, Ts>(6)?.0,
    })
}

fn active(conn: &Connection) -> Result<Vec<AdminRow>> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {ADMIN_COLUMNS} FROM admins WHERE removed_at IS NULL ORDER BY id"
    ))?;
    let rows = statement.query_map([], admin_from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn by_id(conn: &Connection, id: i64) -> Result<AdminRow> {
    let found = active(conn)?.into_iter().find(|admin| admin.id == id);
    found.ok_or(StoreError::AdminNotFound(id))
}

fn second_asked(conn: &Connection) -> Result<bool> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM site_settings WHERE name = ?1",
            [SiteSetting::SecondAdmin.name()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value.is_some())
}

/// What must hold after every change: an owner, and enough who can agree while that is asked for.
fn check_left(conn: &Connection) -> Result<()> {
    let left = active(conn)?;
    if !left.iter().any(|admin| admin.role == AdminRole::Owner) {
        return Err(StoreError::AdminRefused("there must always be an owner"));
    }
    let agreeing = left.iter().filter(|admin| admin.role.agrees()).count();
    if agreeing < AGREEING_LEAST && second_asked(conn)? {
        return Err(StoreError::AdminRefused(
            "a second admin has to agree to some actions, which takes two owners or admins; turn that off first",
        ));
    }
    Ok(())
}

fn checked<'t>(what: &str, text: &'t str, max: usize) -> Result<&'t str> {
    let text = text.trim();
    let long = text.chars().count() > max;
    if text.is_empty() || long || text.chars().any(char::is_control) {
        return Err(StoreError::InvalidInput(format!(
            "{what} must be 1 to {max} characters, with no control characters"
        )));
    }
    Ok(text)
}

/// The operations on the admins.
pub struct Admins<'s> {
    pub(crate) store: &'s mut Store,
}

impl Admins<'_> {
    /// Every admin, the first added first.
    pub fn list(&self) -> Result<Vec<AdminRow>> {
        active(&self.store.conn)
    }

    /// The admin the proxy signs in as `login`, whatever its case.
    pub fn signed_in_as(&self, login: &str) -> Result<Option<AdminRow>> {
        let login = login.trim().to_lowercase();
        let found = active(&self.store.conn)?.into_iter();
        Ok(found.into_iter().find(|admin| admin.login == login))
    }

    /// The admin `id`.
    pub fn get(&self, id: i64) -> Result<AdminRow> {
        by_id(&self.store.conn, id)
    }

    /// Adds an admin; the first has to be an owner.
    pub fn add(
        &mut self,
        actor: Actor,
        login: &str,
        name: &str,
        role: AdminRole,
    ) -> Result<AdminRow> {
        let login = checked("a sign-in name", login, ADMIN_LOGIN_MAX)?.to_lowercase();
        let name = checked("a name", name, ADMIN_NAME_MAX)?;
        let tx = self.store.conn.transaction()?;
        let others = active(&tx)?;
        if others.iter().any(|admin| admin.login == login) {
            return Err(StoreError::AdminRefused(
                "an admin has that sign-in name already",
            ));
        }
        if others.is_empty() && role != AdminRole::Owner {
            return Err(StoreError::AdminRefused("the first admin must be an owner"));
        }
        free_name(&others, name)?;
        tx.execute(
            "INSERT INTO admins (login, name, role, added_at) VALUES (?1, ?2, ?3, ?4)",
            params![login, name, role, Ts(ts::now())],
        )?;
        let id = tx.last_insert_rowid();
        let note = format!("{name}, {role}");
        audit::note(&tx, actor, "admins.add", &format!("admin:{id}"), &note)?;
        let row = by_id(&tx, id)?;
        tx.commit()?;
        Ok(row)
    }

    /// Gives admin `id` another name, another role or both.
    pub fn set(
        &mut self,
        actor: Actor,
        id: i64,
        name: Option<&str>,
        role: Option<AdminRole>,
    ) -> Result<AdminRow> {
        let tx = self.store.conn.transaction()?;
        let before = by_id(&tx, id)?;
        let name = match name {
            Some(name) => checked("a name", name, ADMIN_NAME_MAX)?,
            None => &before.name,
        };
        let role = role.unwrap_or(before.role);
        let mut others = active(&tx)?;
        others.retain(|admin| admin.id != id);
        free_name(&others, name)?;
        tx.execute(
            "UPDATE admins SET name = ?2, role = ?3 WHERE id = ?1",
            params![id, name, role],
        )?;
        check_left(&tx)?;
        let note = format!("{}, {} to {name}, {role}", before.name, before.role);
        audit::note(&tx, actor, "admins.set", &format!("admin:{id}"), &note)?;
        let row = by_id(&tx, id)?;
        tx.commit()?;
        Ok(row)
    }

    /// Removes admin `id`; what they asked for and nobody agreed to yet goes with them.
    pub fn remove(&mut self, actor: Actor, id: i64) -> Result<AdminRow> {
        let tx = self.store.conn.transaction()?;
        let row = by_id(&tx, id)?;
        let now = Ts(ts::now());
        tx.execute(
            "UPDATE admins SET removed_at = ?2 WHERE id = ?1",
            params![id, now],
        )?;
        check_left(&tx)?;
        tx.execute(
            "UPDATE admin_approvals SET decided_at = ?2, agreed = 0
             WHERE asked_by = ?1 AND decided_at IS NULL",
            params![id, now],
        )?;
        let note = format!("{}, {}", row.name, row.role);
        audit::note(&tx, actor, "admins.remove", &format!("admin:{id}"), &note)?;
        tx.commit()?;
        Ok(row)
    }

    /// Whether the gravest actions wait for a second admin.
    pub fn second_asked(&self) -> Result<bool> {
        second_asked(&self.store.conn)
    }

    /// Switches that; it takes two who can agree.
    pub fn ask_second(&mut self, actor: Actor, on: bool) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        let name = SiteSetting::SecondAdmin.name();
        if on {
            let agreeing = active(&tx)?.iter().filter(|a| a.role.agrees()).count();
            if agreeing < AGREEING_LEAST {
                return Err(StoreError::AdminRefused(
                    "it takes two owners or admins, one to ask and one to agree",
                ));
            }
            tx.execute(
                "INSERT OR REPLACE INTO site_settings (name, value, set_at) VALUES (?1, '1', ?2)",
                params![name, Ts(ts::now())],
            )?;
        } else {
            tx.execute("DELETE FROM site_settings WHERE name = ?1", [name])?;
        }
        let said = if on { "on" } else { "off" };
        audit::note(&tx, actor, "admins.second", "server", said)?;
        tx.commit()?;
        Ok(())
    }

    /// Keeps `method` with its `params` until a second admin decides on it. Asked for twice, it
    /// waits once.
    pub fn ask(
        &mut self,
        actor: Actor,
        asker: i64,
        method: &str,
        params: &str,
    ) -> Result<ApprovalRow> {
        let now = ts::now();
        let tx = self.store.conn.transaction()?;
        let same = open(&tx, now)?.into_iter().find(|waiting| {
            waiting.asked_by == asker && waiting.method == method && waiting.params == params
        });
        if let Some(waiting) = same {
            return Ok(waiting);
        }
        tx.execute(
            "INSERT INTO admin_approvals (asked_by, method, params, asked_at, ends_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![asker, method, params, Ts(now), Ts(now + APPROVAL_LASTS)],
        )?;
        let id = tx.last_insert_rowid();
        decided(&tx, actor, "approvals.ask", id, method)?;
        let row = waiting(&tx, id, now)?;
        tx.commit()?;
        Ok(row)
    }

    /// The actions that wait at `now`, the newest first.
    pub fn waiting(&self, now: OffsetDateTime) -> Result<Vec<ApprovalRow>> {
        open(&self.store.conn, now)
    }

    /// `decider` agrees to `id`, which is then theirs to run: once, and never the one who asked.
    pub fn agree(&mut self, actor: Actor, decider: i64, id: i64) -> Result<ApprovalRow> {
        let now = ts::now();
        let tx = self.store.conn.transaction()?;
        let row = waiting(&tx, id, now)?;
        if row.asked_by == decider {
            return Err(StoreError::AdminRefused(
                "you asked for this yourself; another admin has to agree",
            ));
        }
        decide(&tx, id, Some(decider), true, now)?;
        decided(&tx, actor, "approvals.agree", id, &row.method)?;
        tx.commit()?;
        Ok(row)
    }

    /// Calls off `id`: another admin says no, or the one who asked takes it back.
    pub fn refuse(&mut self, actor: Actor, decider: Option<i64>, id: i64) -> Result<ApprovalRow> {
        let now = ts::now();
        let tx = self.store.conn.transaction()?;
        let row = waiting(&tx, id, now)?;
        decide(&tx, id, decider, false, now)?;
        decided(&tx, actor, "approvals.refuse", id, &row.method)?;
        tx.commit()?;
        Ok(row)
    }

    /// Lets `id` wait again: it was agreed to, and trvd refused to run it.
    pub fn wait_again(&mut self, id: i64) -> Result<()> {
        self.store.conn.execute(
            "UPDATE admin_approvals SET decided_at = NULL, decided_by = NULL, agreed = NULL
             WHERE id = ?1 AND agreed = 1",
            [id],
        )?;
        Ok(())
    }
}

fn free_name(others: &[AdminRow], name: &str) -> Result<()> {
    let name = name.to_lowercase();
    if others.iter().any(|admin| admin.name.to_lowercase() == name) {
        return Err(StoreError::AdminRefused("another admin has that name"));
    }
    Ok(())
}

fn open(conn: &Connection, now: OffsetDateTime) -> Result<Vec<ApprovalRow>> {
    let mut statement = conn.prepare_cached(
        "SELECT p.id, p.asked_by, a.name, p.method, p.params, p.asked_at, p.ends_at
         FROM admin_approvals p JOIN admins a ON a.id = p.asked_by
         WHERE p.decided_at IS NULL AND p.ends_at > ?1 ORDER BY p.id DESC",
    )?;
    let rows = statement.query_map([Ts(now)], approval_from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn waiting(conn: &Connection, id: i64, now: OffsetDateTime) -> Result<ApprovalRow> {
    let found = open(conn, now)?.into_iter().find(|row| row.id == id);
    found.ok_or(StoreError::ApprovalNotFound(id))
}

fn decide(
    conn: &Connection,
    id: i64,
    by: Option<i64>,
    agreed: bool,
    now: OffsetDateTime,
) -> Result<()> {
    conn.execute(
        "UPDATE admin_approvals SET decided_at = ?2, decided_by = ?3, agreed = ?4 WHERE id = ?1",
        params![id, Ts(now), by, agreed],
    )?;
    Ok(())
}

fn decided(conn: &Connection, actor: Actor, action: &str, id: i64, method: &str) -> Result<()> {
    let target = format!("approval:{id}");
    let record = AuditRecord {
        action,
        target: Some(&target),
        note: Some(method),
        ..AuditRecord::default()
    };
    audit::append(conn, actor, &record)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: Actor = Actor::Admin { uid: 0, pid: 1 };

    fn person(row: &AdminRow) -> Actor {
        Actor::Person {
            id: row.id,
            uid: 0,
            pid: 1,
        }
    }

    fn refused<T: std::fmt::Debug>(result: Result<T>) -> &'static str {
        match result.unwrap_err() {
            StoreError::AdminRefused(why) => why,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn there_is_always_an_owner() {
        let mut store = Store::open_in_memory().unwrap();
        let mut admins = store.admins();
        let first = admins.add(ROOT, "rick", "Rick", AdminRole::Admin);
        assert_eq!(refused(first), "the first admin must be an owner");
        let rick = (admins.add(ROOT, " Rick@Example.org ", "Rick", AdminRole::Owner)).unwrap();
        assert_eq!(rick.login, "rick@example.org");
        let found = admins.signed_in_as("RICK@example.org").unwrap();
        assert_eq!(found.as_ref(), Some(&rick));
        assert_eq!(admins.signed_in_as("rick").unwrap(), None);

        let twice = admins.add(ROOT, "rick@example.org", "Other", AdminRole::Admin);
        assert_eq!(refused(twice), "an admin has that sign-in name already");
        let same = admins.add(ROOT, "morty", "RICK", AdminRole::Admin);
        assert_eq!(refused(same), "another admin has that name");

        let owner = "there must always be an owner";
        assert_eq!(refused(admins.remove(ROOT, rick.id)), owner);
        let lower = admins.set(ROOT, rick.id, None, Some(AdminRole::Admin));
        assert_eq!(refused(lower), owner);
        let morty = (admins.add(ROOT, "morty", "Morty", AdminRole::Owner)).unwrap();
        admins.remove(ROOT, rick.id).unwrap();
        assert_eq!(admins.list().unwrap(), [morty]);
        assert!(matches!(
            admins.get(rick.id),
            Err(StoreError::AdminNotFound(_))
        ));
        // A name given up can be given again, to a new row.
        let again = (admins.add(ROOT, "rick@example.org", "Rick", AdminRole::Admin)).unwrap();
        assert_ne!(again.id, rick.id);
    }

    #[test]
    fn audit_names_the_person() {
        let mut store = Store::open_in_memory().unwrap();
        let rick = (store.admins())
            .add(ROOT, "rick", "Rick", AdminRole::Owner)
            .unwrap();
        (store.admins())
            .add(person(&rick), "morty", "Morty", AdminRole::ReadOnly)
            .unwrap();
        let rows = store.audit().tail(9, Some("admins.")).unwrap();
        assert_eq!(rows[0].admin, None);
        assert_eq!(rows[1].admin.as_deref(), Some("Rick"));
        assert_eq!(rows[1].actor, person(&rick));
        assert_eq!(rows[1].note.as_deref(), Some("Morty, read_only"));
    }

    #[test]
    fn a_second_admin_agrees_once() {
        let mut store = Store::open_in_memory().unwrap();
        let mut admins = store.admins();
        let rick = (admins.add(ROOT, "rick", "Rick", AdminRole::Owner)).unwrap();
        let few = "it takes two owners or admins, one to ask and one to agree";
        assert_eq!(refused(admins.ask_second(ROOT, true)), few);
        let morty = (admins.add(ROOT, "morty", "Morty", AdminRole::Moderator)).unwrap();
        assert_eq!(refused(admins.ask_second(ROOT, true)), few);
        (admins.set(ROOT, morty.id, None, Some(AdminRole::Admin))).unwrap();
        admins.ask_second(ROOT, true).unwrap();
        assert!(admins.second_asked().unwrap());
        assert!(refused(admins.remove(ROOT, morty.id)).contains("turn that off first"));

        let ask = |admins: &mut Admins<'_>| {
            admins.ask(person(&rick), rick.id, "account.delete", "{\"account\":3}")
        };
        let asked = ask(&mut admins).unwrap();
        assert_eq!(asked.asked_name, "Rick");
        assert_eq!(ask(&mut admins).unwrap(), asked, "it waits once");
        let own = admins.agree(person(&rick), rick.id, asked.id);
        assert!(refused(own).starts_with("you asked for this yourself"));
        let late = admins.waiting(ts::now() + APPROVAL_LASTS).unwrap();
        assert!(late.is_empty(), "it lapses");
        let agreed = admins.agree(person(&morty), morty.id, asked.id).unwrap();
        assert_eq!(agreed, asked);
        let twice = admins.agree(person(&morty), morty.id, asked.id);
        assert!(matches!(twice, Err(StoreError::ApprovalNotFound(_))));

        admins.wait_again(asked.id).unwrap();
        admins
            .refuse(person(&rick), Some(rick.id), asked.id)
            .unwrap();
        assert!(admins.waiting(ts::now()).unwrap().is_empty());
        admins.wait_again(asked.id).unwrap();
        assert!(
            admins.waiting(ts::now()).unwrap().is_empty(),
            "refused is refused"
        );

        // What a removed admin asked for goes with them.
        let asked = admins.ask(person(&morty), morty.id, "world.regen", "{}");
        admins.ask_second(ROOT, false).unwrap();
        admins.remove(ROOT, morty.id).unwrap();
        let gone = admins.agree(person(&rick), rick.id, asked.unwrap().id);
        assert!(matches!(gone, Err(StoreError::ApprovalNotFound(_))));
    }
}
