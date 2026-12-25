//! The apps that may ask players for their data over trvd's HTTP API, what each player allowed them, and the codes
//! and tokens that came of it. Codes, tokens and app secrets are known here by their SHA-256 alone
//! ([`crate::auth::digest`]).

use rusqlite::{Connection, OptionalExtension, params};
use time::{Duration, OffsetDateTime};

use crate::Store;
use crate::audit::{self, Actor};
use crate::error::{Result, StoreError};
use crate::events::{self, EventKind};
use crate::ids::AccountId;
use crate::moderation::check_text;
use crate::ts::{self, Ts};

/// How long a code waits for its app.
pub const CODE_LIFE: Duration = Duration::seconds(60);

/// How long an access token reads.
pub const ACCESS_LIFE: Duration = Duration::minutes(15);

/// How long a refresh token waits for its use, which gives a new one.
pub const REFRESH_LIFE: Duration = Duration::days(30);

/// How long what ended is remembered, so that its second use is known for one.
pub(crate) const REMEMBERED: Duration = Duration::days(1);

/// How far apart a grant's `used_at` is written.
const USED_STEP: Duration = Duration::hours(1);

/// Longest name of an app, in characters.
pub const APP_NAME_MAX: usize = 50;

/// Longest text of an app about itself, in characters.
pub const APP_ABOUT_MAX: usize = 300;

/// Longest redirect address and homepage, in characters.
pub const APP_ADDRESS_MAX: usize = 500;

/// Most redirect addresses of an app.
pub const APP_REDIRECTS_MAX: usize = 10;

/// How long an app's secret may work beside the one that took its place.
pub const OLD_SECRET_LIFE_MAX: Duration = Duration::days(7);

/// Most requests a minute that an app's own limit allows.
pub const APP_PER_MINUTE_MAX: u32 = 6000;

/// An app to register.
#[derive(Debug)]
pub struct NewApp<'a> {
    /// Its public id.
    pub client_id: &'a str,
    /// Its name.
    pub name: &'a str,
    /// What it is for.
    pub about: &'a str,
    /// Its page.
    pub homepage: Option<&'a str>,
    /// The digest of its secret; `None` for an app that cannot keep one.
    pub secret: Option<[u8; 32]>,
    /// The addresses a player may be sent back to.
    pub redirects: &'a [String],
    /// The scopes it may ask for.
    pub scopes: &'a [String],
}

/// What to change of an app; the rest stays.
#[derive(Debug, Default)]
pub struct AppEdit<'a> {
    /// Its name.
    pub name: Option<&'a str>,
    /// What it is for.
    pub about: Option<&'a str>,
    /// Its page, or none any more.
    pub homepage: Option<Option<&'a str>>,
    /// The addresses a player may be sent back to.
    pub redirects: Option<&'a [String]>,
    /// The scopes it may ask for.
    pub scopes: Option<&'a [String]>,
}

/// A registered app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    /// Its number.
    pub id: i64,
    /// Its public id.
    pub client_id: String,
    /// Its name.
    pub name: String,
    /// What it is for.
    pub about: String,
    /// Its page.
    pub homepage: Option<String>,
    /// The digest of its secret.
    pub secret: Option<[u8; 32]>,
    /// The digest of the secret before it, and until when that works too.
    pub old_secret: Option<([u8; 32], OffsetDateTime)>,
    /// The addresses a player may be sent back to.
    pub redirects: Vec<String>,
    /// The scopes it may ask for.
    pub scopes: Vec<String>,
    /// When it was registered.
    pub created_at: OffsetDateTime,
    /// Since when it is switched off.
    pub disabled_at: Option<OffsetDateTime>,
    /// Players who allow it now.
    pub players: u32,
    /// Its own limit of requests a minute for one player.
    pub per_minute: Option<u32>,
    /// The player it was made for.
    pub owner: Option<AccountId>,
    /// Whether the admins vouch for its maker.
    pub verified: bool,
}

/// What a player allowed an app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    /// The app's number.
    pub app: i64,
    /// The app's name.
    pub name: String,
    /// The app's page.
    pub homepage: Option<String>,
    /// All it was allowed.
    pub scopes: Vec<String>,
    /// When it last was.
    pub granted_at: OffsetDateTime,
    /// When it last read something, to the hour.
    pub used_at: Option<OffsetDateTime>,
}

/// What a consent to `openid` hands on to its `id_token`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SignIn {
    /// The app's own word for this sign-in.
    pub nonce: Option<String>,
    /// When the player signed in on the website.
    pub at: Option<OffsetDateTime>,
}

/// A player's consent, with the code that tells the app.
#[derive(Debug)]
pub struct Consent<'a> {
    /// The app's number.
    pub app: i64,
    /// Who allows it.
    pub account: AccountId,
    /// What the app asked for: those not in `scopes` it may no longer see.
    pub asked: &'a [String],
    /// What it is allowed.
    pub scopes: &'a [String],
    /// The code's digest.
    pub code: [u8; 32],
    /// The redirect address the code goes to.
    pub redirect: &'a str,
    /// The SHA-256 of the app's `code_verifier`.
    pub challenge: [u8; 32],
    /// For the `id_token`.
    pub sign_in: &'a SignIn,
}

/// The digests of a new pair of tokens.
#[derive(Clone, Copy, Debug)]
pub struct NewTokens {
    /// The access token's.
    pub access: [u8; 32],
    /// The refresh token's.
    pub refresh: [u8; 32],
}

/// What came of a code or a refresh token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Exchange {
    /// The new tokens work, for these scopes.
    Done(AccountId, Vec<String>),
    /// It is not one that works.
    Refused,
    /// It was used before, so every token of the same consent ended.
    Reused(AccountId),
    /// It does not hold the scopes asked for.
    Scope,
}

/// Whom an access token reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bearer {
    /// The app's number.
    pub app: i64,
    /// The player.
    pub account: AccountId,
    /// What it may read.
    pub scopes: Vec<String>,
    /// The app's own limit ([`App::per_minute`]).
    pub per_minute: Option<u32>,
}

/// Apps, consents and tokens; obtained from [`Store::oauth`].
pub struct OAuth<'s> {
    pub(crate) store: &'s mut Store,
}

struct TokenRow {
    app: i64,
    account: AccountId,
    grant: i64,
    family: [u8; 32],
    scopes: Vec<String>,
    expires_at: OffsetDateTime,
    spent: bool,
    redirect: Option<String>,
    challenge: Option<[u8; 32]>,
}

pub(crate) fn words(text: &str) -> Vec<String> {
    text.split(' ')
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(crate) fn list(text: &str) -> rusqlite::Result<Vec<String>> {
    serde_json::from_str(text).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
    })
}

const APP_COLUMNS: &str =
    "a.id, a.client_id, a.name, a.about, a.homepage, a.secret_hash, a.redirects, a.scopes,
     a.created_at, a.disabled_at, (SELECT count(*) FROM oauth_grants g WHERE g.app_id = a.id),
     a.per_minute, a.old_secret_hash, a.old_secret_until, a.owner_id, a.verified";

fn app_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<App> {
    let old: Option<[u8; 32]> = row.get(12)?;
    let until = row.get::<_, Option<Ts>>(13)?.map(|ts| ts.0);
    Ok(App {
        id: row.get(0)?,
        client_id: row.get(1)?,
        name: row.get(2)?,
        about: row.get(3)?,
        homepage: row.get(4)?,
        secret: row.get(5)?,
        old_secret: old.zip(until),
        redirects: list(&row.get::<_, String>(6)?)?,
        scopes: list(&row.get::<_, String>(7)?)?,
        created_at: row.get::<_, Ts>(8)?.0,
        disabled_at: row.get::<_, Option<Ts>>(9)?.map(|ts| ts.0),
        players: row.get(10)?,
        per_minute: row.get(11)?,
        owner: row.get(14)?,
        verified: row.get(15)?,
    })
}

pub(crate) fn app_by_id(conn: &Connection, id: i64) -> Result<App> {
    let sql = format!("SELECT {APP_COLUMNS} FROM oauth_apps a WHERE a.id = ?1");
    conn.query_row(&sql, [id], app_from_row)
        .optional()?
        .ok_or_else(|| StoreError::InvalidInput(format!("no app has id {id}")))
}

fn token(conn: &Connection, kind: &str, hash: &[u8; 32]) -> Result<Option<TokenRow>> {
    let row = conn
        .query_row(
            "SELECT g.app_id, g.account_id, g.id, t.family, t.scopes, t.expires_at, t.spent_at IS NOT NULL,
                 t.redirect, t.challenge
             FROM oauth_tokens t JOIN oauth_grants g ON g.id = t.grant_id WHERE t.hash = ?1 AND t.kind = ?2",
            params![hash, kind],
            |row| {
                Ok(TokenRow {
                    app: row.get(0)?,
                    account: row.get(1)?,
                    grant: row.get(2)?,
                    family: row.get(3)?,
                    scopes: words(&row.get::<_, String>(4)?),
                    expires_at: row.get::<_, Ts>(5)?.0,
                    spent: row.get(6)?,
                    redirect: row.get(7)?,
                    challenge: row.get(8)?,
                })
            },
        )
        .optional()?;
    Ok(row)
}

pub(crate) fn may_log_in(conn: &Connection, account: AccountId) -> Result<bool> {
    let login = crate::auth::login_of(conn, account)?;
    if !login.is_some_and(|login| login.allowed && !login.is_provisional()) {
        return Ok(false);
    }
    Ok(!conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sanctions WHERE account_id = ?1 AND kind = 'ban'
             AND lifted_at IS NULL AND (ends_at IS NULL OR ends_at > ?2))",
        params![account, Ts(ts::now())],
        |row| row.get::<_, bool>(0),
    )?)
}

/// Leaves the tokens of consent `grant` only the scopes in `kept`; one without any ends.
fn narrow_tokens(conn: &Connection, grant: i64, kept: &[String]) -> Result<()> {
    let mut read = conn.prepare("SELECT hash, scopes FROM oauth_tokens WHERE grant_id = ?1")?;
    let tokens = read
        .query_map([grant], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<([u8; 32], String)>>>()?;
    for (hash, held) in tokens {
        let mut scopes = words(&held);
        scopes.retain(|scope| kept.contains(scope));
        if scopes.is_empty() {
            conn.execute("DELETE FROM oauth_tokens WHERE hash = ?1", [hash])?;
        } else {
            let sql = "UPDATE oauth_tokens SET scopes = ?2 WHERE hash = ?1";
            conn.execute(sql, params![hash, scopes.join(" ")])?;
        }
    }
    Ok(())
}

fn end_family(conn: &Connection, family: &[u8; 32]) -> Result<()> {
    conn.execute("DELETE FROM oauth_tokens WHERE family = ?1", [family])?;
    Ok(())
}

pub(crate) fn forget_old(conn: &Connection, now: OffsetDateTime) -> Result<()> {
    conn.execute(
        "DELETE FROM oauth_tokens WHERE expires_at <= ?1",
        [Ts(now - REMEMBERED)],
    )?;
    Ok(())
}

/// Marks the token `hash` used and stores the pair that follows it, the access token for `scopes`.
fn follow(
    conn: &Connection,
    hash: &[u8; 32],
    row: &TokenRow,
    scopes: &[String],
    new: &NewTokens,
    now: OffsetDateTime,
) -> Result<()> {
    conn.execute(
        "UPDATE oauth_tokens SET spent_at = ?2 WHERE hash = ?1",
        params![hash, Ts(now)],
    )?;
    issue(
        conn,
        (row.grant, &row.family),
        (scopes, &row.scopes),
        new,
        now,
    )
}

/// Stores the pair `new` of consent `grant` in `family`: the access token for the first of `scopes`, the refresh
/// token for the second.
pub(crate) fn issue(
    conn: &Connection,
    (grant, family): (i64, &[u8; 32]),
    (access, refresh): (&[String], &[String]),
    new: &NewTokens,
    now: OffsetDateTime,
) -> Result<()> {
    forget_old(conn, now)?;
    for (hash, kind, scopes, life) in [
        (new.access, "access", access, ACCESS_LIFE),
        (new.refresh, "refresh", refresh, REFRESH_LIFE),
    ] {
        conn.execute(
            "INSERT INTO oauth_tokens (hash, kind, grant_id, family, scopes, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![hash, kind, grant, family, scopes.join(" "), Ts(now + life)],
        )?;
    }
    conn.execute(
        "UPDATE oauth_grants SET used_at = ?2 WHERE id = ?1",
        params![grant, Ts(now)],
    )?;
    Ok(())
}

/// Takes back all `account` allowed; its tokens go with it.
pub(crate) fn withdraw_all(conn: &Connection, account: AccountId) -> Result<usize> {
    Ok(conn.execute("DELETE FROM oauth_grants WHERE account_id = ?1", [account])?)
}

pub(crate) fn check_app(app: &NewApp<'_>) -> Result<()> {
    check_text("an app's name", app.name, APP_NAME_MAX)?;
    check_text("what an app is for", app.about, APP_ABOUT_MAX)?;
    for address in app.redirects.iter().map(String::as_str).chain(app.homepage) {
        check_text("an app's address", address, APP_ADDRESS_MAX)?;
    }
    if app.redirects.is_empty() || app.redirects.len() > APP_REDIRECTS_MAX {
        return Err(StoreError::InvalidInput(format!(
            "an app has 1 to {APP_REDIRECTS_MAX} redirect addresses"
        )));
    }
    if app.scopes.is_empty() {
        return Err(StoreError::InvalidInput(
            "an app asks for at least one scope".into(),
        ));
    }
    Ok(())
}

/// Registers `app` for `owner`, audited as `api.app_add`, in the caller's transaction.
pub(crate) fn insert_app(
    conn: &Connection,
    actor: Actor,
    app: &NewApp<'_>,
    owner: Option<AccountId>,
) -> Result<App> {
    check_app(app)?;
    conn.execute(
        "INSERT INTO oauth_apps (client_id, name, about, homepage, secret_hash, redirects, scopes, created_at, owner_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            app.client_id,
            app.name,
            app.about,
            app.homepage,
            app.secret,
            json(app.redirects)?,
            json(app.scopes)?,
            Ts(ts::now()),
            owner
        ],
    )?;
    let made = app_by_id(conn, conn.last_insert_rowid())?;
    let note = format!("{}: {}", made.name, made.scopes.join(" "));
    audit::note(conn, actor, "api.app_add", &target(made.id), &note)?;
    Ok(made)
}

fn no_more() -> StoreError {
    StoreError::InvalidInput("the app may not ask for this any more".into())
}

/// Keeps that `account` allows `app` the second of the scopes `asked` and `scopes`, and of the first no more; the
/// consent's number. An admin may have changed the app while the player read the page.
pub(crate) fn agree(
    conn: &Connection,
    app: &App,
    account: AccountId,
    (asked, scopes): (&[String], &[String]),
    now: OffsetDateTime,
) -> Result<i64> {
    if app.disabled_at.is_some() || !scopes.iter().all(|scope| app.scopes.contains(scope)) {
        return Err(no_more());
    }
    let before: Option<String> = conn
        .query_row(
            "SELECT scopes FROM oauth_grants WHERE app_id = ?1 AND account_id = ?2",
            params![app.id, account],
            |row| row.get(0),
        )
        .optional()?;
    let mut all = words(&before.unwrap_or_default());
    let refused = |scope: &String| asked.contains(scope) && !scopes.contains(scope);
    let narrower = all.iter().any(refused);
    all.retain(|scope| !refused(scope));
    for scope in scopes {
        if !all.contains(scope) {
            all.push(scope.clone());
        }
    }
    let grant: i64 = conn.query_row(
        "INSERT INTO oauth_grants (app_id, account_id, scopes, granted_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (app_id, account_id) DO UPDATE SET scopes = ?3, granted_at = ?4 RETURNING id",
        params![app.id, account, all.join(" "), Ts(now)],
        |row| row.get(0),
    )?;
    if narrower {
        narrow_tokens(conn, grant, &all)?;
    }
    Ok(grant)
}

/// Audits that `account` allowed `app` `scopes`, `how` when not on the app's own way.
pub(crate) fn note_allowed(
    conn: &Connection,
    app: &App,
    account: AccountId,
    scopes: &[String],
    how: &str,
) -> Result<()> {
    let note = format!("app {} {}{how}: {}", app.id, app.name, scopes.join(" "));
    audit::note(
        conn,
        Actor::server(),
        "api.allow",
        &account.audit_target(),
        &note,
    )?;
    let details = serde_json::json!({ "app": app.id, "name": app.name });
    events::record(conn, EventKind::AppAllowed, Some(account), &details)
}

/// Takes from app `app` and from what players allowed it the scopes not in `kept`; a consent without any ends.
fn narrow_app(conn: &Connection, app: i64, kept: &[String]) -> Result<()> {
    let mut read = conn.prepare("SELECT id, scopes FROM oauth_grants WHERE app_id = ?1")?;
    let grants = read
        .query_map([app], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(i64, String)>>>()?;
    for (grant, held) in grants {
        let mut scopes = words(&held);
        let before = scopes.len();
        scopes.retain(|scope| kept.contains(scope));
        if scopes.len() == before {
            continue;
        }
        if scopes.is_empty() {
            conn.execute("DELETE FROM oauth_grants WHERE id = ?1", [grant])?;
            continue;
        }
        let sql = "UPDATE oauth_grants SET scopes = ?2 WHERE id = ?1";
        conn.execute(sql, params![grant, scopes.join(" ")])?;
        narrow_tokens(conn, grant, &scopes)?;
    }
    Ok(())
}

pub(crate) fn json(list: &[String]) -> Result<String> {
    serde_json::to_string(list).map_err(|error| StoreError::Corrupt(error.to_string()))
}

impl OAuth<'_> {
    /// Every app, the newest first.
    pub fn apps(&self) -> Result<Vec<App>> {
        let sql = format!("SELECT {APP_COLUMNS} FROM oauth_apps a ORDER BY a.id DESC");
        let mut statement = self.store.conn.prepare(&sql)?;
        let apps = statement.query_map([], app_from_row)?;
        Ok(apps.collect::<rusqlite::Result<_>>()?)
    }

    /// The app of public id `client_id`, switched off or not.
    pub fn app(&self, client_id: &str) -> Result<Option<App>> {
        let sql = format!("SELECT {APP_COLUMNS} FROM oauth_apps a WHERE a.client_id = ?1");
        let conn = &self.store.conn;
        Ok(conn.query_row(&sql, [client_id], app_from_row).optional()?)
    }

    /// The app of number `id`.
    pub fn app_of_id(&self, id: i64) -> Result<App> {
        app_by_id(&self.store.conn, id)
    }

    /// Registers `app`, audited as `api.app_add`.
    pub fn add_app(&mut self, actor: Actor, app: &NewApp<'_>) -> Result<App> {
        let tx = self.store.conn.transaction()?;
        let made = insert_app(&tx, actor, app, None)?;
        tx.commit()?;
        Ok(made)
    }

    /// Marks app `id` as one whose maker the admins vouch for, or not, audited as `api.app_verify`.
    pub fn verify_app(&mut self, actor: Actor, id: i64, verified: bool) -> Result<App> {
        let tx = self.store.conn.transaction()?;
        app_by_id(&tx, id)?;
        tx.execute(
            "UPDATE oauth_apps SET verified = ?2 WHERE id = ?1",
            params![id, verified],
        )?;
        let note = if verified { "verified" } else { "not verified" };
        audit::note(&tx, actor, "api.app_verify", &target(id), note)?;
        let app = app_by_id(&tx, id)?;
        tx.commit()?;
        Ok(app)
    }

    /// Switches app `id` on or off, audited as `api.app_switch`. Off, its codes and tokens end.
    pub fn switch_app(&mut self, actor: Actor, id: i64, on: bool) -> Result<App> {
        let tx = self.store.conn.transaction()?;
        if app_by_id(&tx, id)?.disabled_at.is_none() != on {
            let since = (!on).then(|| Ts(ts::now()));
            tx.execute(
                "UPDATE oauth_apps SET disabled_at = ?2 WHERE id = ?1",
                params![id, since],
            )?;
            if !on {
                end_tokens_of_app(&tx, id)?;
            }
            let note = if on { "on" } else { "off" };
            audit::note(&tx, actor, "api.app_switch", &target(id), note)?;
        }
        let app = app_by_id(&tx, id)?;
        tx.commit()?;
        Ok(app)
    }

    /// Gives app `id` a limit of `per_minute` requests a minute for one player, or the one that all have, audited as
    /// `api.app_limit`.
    pub fn limit_app(&mut self, actor: Actor, id: i64, per_minute: Option<u32>) -> Result<App> {
        if per_minute.is_some_and(|limit| !(1..=APP_PER_MINUTE_MAX).contains(&limit)) {
            return Err(StoreError::InvalidInput(format!(
                "an app's limit is 1 to {APP_PER_MINUTE_MAX} requests a minute"
            )));
        }
        let tx = self.store.conn.transaction()?;
        app_by_id(&tx, id)?;
        tx.execute(
            "UPDATE oauth_apps SET per_minute = ?2 WHERE id = ?1",
            params![id, per_minute],
        )?;
        let note = per_minute.map_or_else(
            || "the usual limit".to_owned(),
            |limit| format!("{limit} a minute"),
        );
        audit::note(&tx, actor, "api.app_limit", &target(id), &note)?;
        let app = app_by_id(&tx, id)?;
        tx.commit()?;
        Ok(app)
    }

    /// Changes `edit` of app `id`, audited as `api.app_edit`. A scope it loses ends in every consent and token,
    /// and a code on its way to an address it loses ends.
    pub fn edit_app(&mut self, actor: Actor, id: i64, edit: &AppEdit<'_>) -> Result<App> {
        let tx = self.store.conn.transaction()?;
        let before = app_by_id(&tx, id)?;
        let after = NewApp {
            client_id: &before.client_id,
            name: edit.name.unwrap_or(&before.name),
            about: edit.about.unwrap_or(&before.about),
            homepage: edit.homepage.unwrap_or(before.homepage.as_deref()),
            secret: before.secret,
            redirects: edit.redirects.unwrap_or(&before.redirects),
            scopes: edit.scopes.unwrap_or(&before.scopes),
        };
        check_app(&after)?;
        let redirects = json(after.redirects)?;
        tx.execute(
            "UPDATE oauth_apps SET name = ?2, about = ?3, homepage = ?4, redirects = ?5, scopes = ?6
             WHERE id = ?1",
            params![
                id,
                after.name,
                after.about,
                after.homepage,
                redirects,
                json(after.scopes)?
            ],
        )?;
        narrow_app(&tx, id, after.scopes)?;
        tx.execute(
            "DELETE FROM oauth_tokens WHERE kind = 'code' AND spent_at IS NULL
                 AND grant_id IN (SELECT id FROM oauth_grants WHERE app_id = ?1)
                 AND redirect NOT IN (SELECT value FROM json_each(?2))",
            params![id, redirects],
        )?;
        let changed = [
            ("name", before.name != after.name),
            ("about", before.about != after.about),
            ("homepage", before.homepage.as_deref() != after.homepage),
            ("redirects", before.redirects != after.redirects),
            ("scopes", before.scopes != after.scopes),
        ];
        let changed = changed.iter().filter(|(_, changed)| *changed);
        let changed: Vec<&str> = changed.map(|(what, _)| *what).collect();
        let mut note = format!("{}: {}", after.name, changed.join(" "));
        if changed.contains(&"scopes") {
            note = format!("{note}; may ask for {}", after.scopes.join(" "));
        }
        audit::note(&tx, actor, "api.app_edit", &target(id), &note)?;
        let app = app_by_id(&tx, id)?;
        tx.commit()?;
        Ok(app)
    }

    /// Gives app `id` another secret, audited as `api.app_secret`. The one before works for `keep` more, at most
    /// [`OLD_SECRET_LIFE_MAX`], and the tokens stay; without `keep` both end now.
    pub fn renew_secret(
        &mut self,
        actor: Actor,
        id: i64,
        secret: [u8; 32],
        keep: Duration,
    ) -> Result<App> {
        if keep.is_negative() || keep > OLD_SECRET_LIFE_MAX {
            return Err(StoreError::InvalidInput(format!(
                "the old secret works for {} days at most",
                OLD_SECRET_LIFE_MAX.whole_days()
            )));
        }
        let tx = self.store.conn.transaction()?;
        let Some(before) = app_by_id(&tx, id)?.secret else {
            return Err(StoreError::InvalidInput(format!("app {id} has no secret")));
        };
        let old = keep
            .is_positive()
            .then(|| (before, Ts(ts::now() + keep)))
            .unzip();
        tx.execute(
            "UPDATE oauth_apps SET secret_hash = ?2, old_secret_hash = ?3, old_secret_until = ?4
             WHERE id = ?1",
            params![id, secret, old.0, old.1],
        )?;
        let note = if keep.is_positive() {
            format!("a new secret; the old one works {} h", keep.whole_hours())
        } else {
            end_tokens_of_app(&tx, id)?;
            "a new secret".to_owned()
        };
        audit::note(&tx, actor, "api.app_secret", &target(id), &note)?;
        let app = app_by_id(&tx, id)?;
        tx.commit()?;
        Ok(app)
    }

    /// Removes app `id` with every consent and token, audited as `api.app_remove`.
    pub fn remove_app(&mut self, actor: Actor, id: i64) -> Result<App> {
        let tx = self.store.conn.transaction()?;
        let app = app_by_id(&tx, id)?;
        tx.execute("DELETE FROM oauth_apps WHERE id = ?1", [id])?;
        audit::note(&tx, actor, "api.app_remove", &target(id), &app.name)?;
        tx.commit()?;
        Ok(app)
    }

    /// Keeps a player's `consent` at `now`, audited as `api.allow`.
    pub fn allow(&mut self, consent: &Consent<'_>, now: OffsetDateTime) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        forget_old(&tx, now)?;
        let app = app_by_id(&tx, consent.app)?;
        if !app.redirects.iter().any(|known| known == consent.redirect) {
            return Err(no_more());
        }
        let grant = agree(
            &tx,
            &app,
            consent.account,
            (consent.asked, consent.scopes),
            now,
        )?;
        tx.execute(
            "INSERT INTO oauth_tokens (hash, kind, grant_id, family, scopes, expires_at, redirect, challenge, nonce, signed_in_at)
             VALUES (?1, 'code', ?2, ?1, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                consent.code,
                grant,
                consent.scopes.join(" "),
                Ts(now + CODE_LIFE),
                consent.redirect,
                consent.challenge,
                consent.sign_in.nonce,
                consent.sign_in.at.map(Ts)
            ],
        )?;
        note_allowed(&tx, &app, consent.account, consent.scopes, "")?;
        tx.commit()?;
        Ok(())
    }

    /// What `account` allows now, the newest first.
    pub fn grants_of(&self, account: AccountId) -> Result<Vec<Grant>> {
        let mut statement = self.store.conn.prepare(
            "SELECT a.id, a.name, a.homepage, g.scopes, g.granted_at, g.used_at
             FROM oauth_grants g JOIN oauth_apps a ON a.id = g.app_id
             WHERE g.account_id = ?1 ORDER BY g.granted_at DESC",
        )?;
        let grants = statement.query_map([account], |row| {
            Ok(Grant {
                app: row.get(0)?,
                name: row.get(1)?,
                homepage: row.get(2)?,
                scopes: words(&row.get::<_, String>(3)?),
                granted_at: row.get::<_, Ts>(4)?.0,
                used_at: row.get::<_, Option<Ts>>(5)?.map(|ts| ts.0),
            })
        })?;
        Ok(grants.collect::<rusqlite::Result<_>>()?)
    }

    /// Takes back what `account` allowed app `app`, audited as `api.withdraw`; whether it had.
    pub fn withdraw(&mut self, account: AccountId, app: i64) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        let ended = tx.execute(
            "DELETE FROM oauth_grants WHERE account_id = ?1 AND app_id = ?2",
            params![account, app],
        )?;
        if ended > 0 {
            let note = format!("app {app}");
            let target = account.audit_target();
            audit::note(&tx, Actor::server(), "api.withdraw", &target, &note)?;
            let details = serde_json::json!({ "app": app, "name": app_by_id(&tx, app)?.name });
            events::record(&tx, EventKind::AppWithdrawn, Some(account), &details)?;
        }
        tx.commit()?;
        Ok(ended > 0)
    }

    /// Exchanges the code of digest `code` for `new`, at `now`: once, by its app, for the redirect address and the
    /// challenge it was made with. A try with others spends it too.
    pub fn redeem(
        &mut self,
        app: i64,
        code: &[u8; 32],
        (redirect, challenge): (&str, &[u8; 32]),
        new: &NewTokens,
        now: OffsetDateTime,
    ) -> Result<Exchange> {
        let tx = self.store.conn.transaction()?;
        let Some(row) = token(&tx, "code", code)?.filter(|row| row.app == app) else {
            return Ok(Exchange::Refused);
        };
        let done = if row.spent {
            end_family(&tx, &row.family)?;
            Exchange::Reused(row.account)
        } else if row.expires_at <= now
            || row.redirect.as_deref() != Some(redirect)
            || row.challenge.as_ref() != Some(challenge)
            || !may_log_in(&tx, row.account)?
        {
            end_family(&tx, &row.family)?;
            Exchange::Refused
        } else {
            follow(&tx, code, &row, &row.scopes, new, now)?;
            Exchange::Done(row.account, row.scopes)
        };
        tx.commit()?;
        Ok(done)
    }

    /// What the code of digest `code` hands on ([`Consent::sign_in`]), also once it is redeemed.
    pub fn sign_in_of(&self, code: &[u8; 32]) -> Result<SignIn> {
        let sql = "SELECT nonce, signed_in_at FROM oauth_tokens WHERE hash = ?1 AND kind = 'code'";
        let read = |row: &rusqlite::Row<'_>| {
            Ok(SignIn {
                nonce: row.get(0)?,
                at: row.get::<_, Option<Ts>>(1)?.map(|ts| ts.0),
            })
        };
        let found = self.store.conn.query_row(sql, [code], read).optional()?;
        Ok(found.unwrap_or_default())
    }

    /// Exchanges the refresh token of digest `refresh` for `new`, at `now`: once, by its app. The access token is
    /// for `scopes`, all it holds when empty.
    pub fn refresh(
        &mut self,
        app: i64,
        refresh: &[u8; 32],
        scopes: &[String],
        new: &NewTokens,
        now: OffsetDateTime,
    ) -> Result<Exchange> {
        let tx = self.store.conn.transaction()?;
        let Some(row) = token(&tx, "refresh", refresh)?.filter(|row| row.app == app) else {
            return Ok(Exchange::Refused);
        };
        let done = if row.spent {
            end_family(&tx, &row.family)?;
            Exchange::Reused(row.account)
        } else if row.expires_at <= now || !may_log_in(&tx, row.account)? {
            Exchange::Refused
        } else if !scopes.iter().all(|scope| row.scopes.contains(scope)) {
            Exchange::Scope
        } else {
            let scopes = if scopes.is_empty() {
                row.scopes.clone()
            } else {
                scopes.to_vec()
            };
            follow(&tx, refresh, &row, &scopes, new, now)?;
            Exchange::Done(row.account, scopes)
        };
        tx.commit()?;
        Ok(done)
    }

    /// Whom the access token of digest `access` reads at `now`, while its app is on and the account may log in.
    pub fn bearer(&mut self, access: &[u8; 32], now: OffsetDateTime) -> Result<Option<Bearer>> {
        let conn = &self.store.conn;
        let Some(row) = token(conn, "access", access)?.filter(|row| row.expires_at > now) else {
            return Ok(None);
        };
        let app = app_by_id(conn, row.app)?;
        if app.disabled_at.is_some() || !may_log_in(conn, row.account)? {
            return Ok(None);
        }
        conn.execute(
            "UPDATE oauth_grants SET used_at = ?2 WHERE id = ?1 AND (used_at IS NULL OR used_at < ?3)",
            params![row.grant, Ts(now), Ts(now - USED_STEP)],
        )?;
        Ok(Some(Bearer {
            app: row.app,
            account: row.account,
            scopes: row.scopes,
            per_minute: app.per_minute,
        }))
    }

    /// Ends the access or refresh token of digest `hash` of app `app`; a refresh token ends with all that came of
    /// the same consent.
    pub fn revoke(&mut self, app: i64, hash: &[u8; 32]) -> Result<()> {
        let conn = &self.store.conn;
        if let Some(row) = token(conn, "refresh", hash)?.filter(|row| row.app == app) {
            return end_family(conn, &row.family);
        }
        if token(conn, "access", hash)?.is_some_and(|row| row.app == app) {
            conn.execute("DELETE FROM oauth_tokens WHERE hash = ?1", [hash])?;
        }
        Ok(())
    }
}

fn target(app: i64) -> String {
    format!("app:{app}")
}

fn end_tokens_of_app(conn: &Connection, app: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM oauth_tokens WHERE grant_id IN (SELECT id FROM oauth_grants WHERE app_id = ?1)",
        [app],
    )?;
    conn.execute("DELETE FROM oauth_devices WHERE app_id = ?1", [app])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{Admission, SignUp, SignedUp};

    const HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaGhhc2hoYXNoaGFzaA";
    const BACK: &str = "https://app.example.org/back";
    const CHALLENGE: [u8; 32] = [7; 32];

    fn admin() -> Actor {
        Actor::Admin { uid: 1000, pid: 1 }
    }

    fn scopes(names: &[&str]) -> Vec<String> {
        names.iter().map(|&name| name.to_owned()).collect()
    }

    fn pair(number: u8) -> NewTokens {
        NewTokens {
            access: [number; 32],
            refresh: [number + 100; 32],
        }
    }

    fn store() -> (Store, AccountId, i64) {
        let mut store = Store::open_in_memory().unwrap();
        let player = store
            .auth()
            .sign_up(
                Actor::server(),
                &SignUp {
                    player_name: None,
                    login_name: "zq_player",
                    password_hash: HASH,
                    code: None,
                    admission: Admission {
                        open: true,
                        invites: true,
                        approval: false,
                    },
                    email: None,
                },
            )
            .unwrap();
        let SignedUp::Created {
            account: player, ..
        } = player
        else {
            panic!("not a new account");
        };
        let app = store.oauth().add_app(admin(), &new_app("one")).unwrap().id;
        (store, player, app)
    }

    fn new_app(client_id: &str) -> NewApp<'_> {
        static BACKS: std::sync::LazyLock<Vec<String>> =
            std::sync::LazyLock::new(|| vec![BACK.into()]);
        static ASKS: std::sync::LazyLock<Vec<String>> =
            std::sync::LazyLock::new(|| vec!["profile".into(), "inventory".into()]);
        NewApp {
            client_id,
            name: "Zq app",
            about: "Shows things.",
            homepage: None,
            secret: Some([1; 32]),
            redirects: &BACKS,
            scopes: &ASKS,
        }
    }

    fn allow(store: &mut Store, account: AccountId, app: i64, code: u8, now: OffsetDateTime) {
        let consent = Consent {
            app,
            account,
            asked: &scopes(&["profile", "inventory"]),
            scopes: &scopes(&["profile", "inventory"]),
            code: [code + 200; 32],
            redirect: BACK,
            challenge: CHALLENGE,
            sign_in: &SignIn::default(),
        };
        store.oauth().allow(&consent, now).unwrap();
    }

    #[test]
    fn a_scope_no_longer_ticked_ends_and_a_ban_ends_all() {
        let (mut store, player, app) = store();
        let now = ts::now();
        allow(&mut store, player, app, 1, now);
        let good = (BACK, &CHALLENGE);
        (store.oauth().redeem(app, &[201; 32], good, &pair(1), now)).unwrap();
        let consent = Consent {
            app,
            account: player,
            asked: &scopes(&["inventory"]),
            scopes: &[],
            code: [9; 32],
            redirect: BACK,
            challenge: CHALLENGE,
            sign_in: &SignIn::default(),
        };
        store.oauth().allow(&consent, now).unwrap();
        let held = |store: &mut Store| {
            let bearer = store.oauth().bearer(&[1; 32], now).unwrap();
            bearer.map(|bearer| bearer.scopes)
        };
        assert_eq!(held(&mut store), Some(scopes(&["profile"])));
        let grants = store.oauth().grants_of(player).unwrap();
        assert_eq!(grants[0].scopes, scopes(&["profile"]));

        let score = |store: &mut Store| {
            let of = crate::metrics::Ranked::Metric(1);
            store.metrics().ranking(of).unwrap().len()
        };
        let sql = "INSERT INTO player_metrics (account_id, metric, value) VALUES (?1, 1, 5)";
        store.conn.execute(sql, [player]).unwrap();
        assert_eq!(score(&mut store), 1);
        let ban = crate::NewSanction {
            kind: crate::SanctionKind::Ban,
            channel: None,
            reason: "zq",
            ends_at: None,
            told: None,
        };
        (store.moderation().sanction(admin(), player, &ban)).unwrap();
        assert_eq!((held(&mut store), score(&mut store)), (None, 0));
    }

    #[test]
    fn a_code_works_once_for_its_own_app_address_and_verifier() {
        let (mut store, player, app) = store();
        let other = store.oauth().add_app(admin(), &new_app("two")).unwrap().id;
        let now = ts::now();
        let good = (BACK, &CHALLENGE);

        allow(&mut store, player, app, 1, now);
        let mut oauth = store.oauth();
        assert_eq!(
            oauth
                .redeem(other, &[201; 32], good, &pair(1), now)
                .unwrap(),
            Exchange::Refused,
            "another app's try leaves the code"
        );
        let all = scopes(&["profile", "inventory"]);
        assert_eq!(
            oauth.redeem(app, &[201; 32], good, &pair(1), now).unwrap(),
            Exchange::Done(player, all.clone())
        );
        let bearer = oauth.bearer(&[1; 32], now).unwrap().unwrap();
        assert_eq!(
            (bearer.account, bearer.app, bearer.scopes),
            (player, app, all)
        );
        assert_eq!(oauth.bearer(&[1; 32], now + ACCESS_LIFE).unwrap(), None);
        assert_eq!(
            oauth.bearer(&[101; 32], now).unwrap(),
            None,
            "a refresh token reads nothing"
        );
        assert_eq!(
            oauth.redeem(app, &[201; 32], good, &pair(2), now).unwrap(),
            Exchange::Reused(player)
        );
        assert_eq!(oauth.bearer(&[1; 32], now).unwrap(), None);

        for (code, back, challenge, at) in [
            (2, "https://app.example.org/other", CHALLENGE, now),
            (3, BACK, [8; 32], now),
            (4, BACK, CHALLENGE, now + CODE_LIFE),
        ] {
            allow(&mut store, player, app, code, now);
            let mut oauth = store.oauth();
            for wanted in [(back, &challenge), good] {
                assert_eq!(
                    oauth
                        .redeem(app, &[code + 200; 32], wanted, &pair(code), at)
                        .unwrap(),
                    Exchange::Refused
                );
            }
        }
    }

    #[test]
    fn a_refresh_token_turns_and_its_second_use_ends_them_all() {
        let (mut store, player, app) = store();
        let now = ts::now();
        allow(&mut store, player, app, 1, now);
        let mut oauth = store.oauth();
        oauth
            .redeem(app, &[201; 32], (BACK, &CHALLENGE), &pair(1), now)
            .unwrap();
        let some = scopes(&["inventory"]);
        assert_eq!(
            oauth
                .refresh(app, &[101; 32], &scopes(&["mail"]), &pair(2), now)
                .unwrap(),
            Exchange::Scope
        );
        assert_eq!(
            oauth
                .refresh(app, &[101; 32], &some, &pair(2), now)
                .unwrap(),
            Exchange::Done(player, some.clone())
        );
        assert_eq!(oauth.bearer(&[2; 32], now).unwrap().unwrap().scopes, some);
        // The narrower access token leaves the refresh token its scopes.
        let later = now + REFRESH_LIFE - Duration::SECOND;
        assert_eq!(
            oauth
                .refresh(app, &[102; 32], &[], &pair(3), later)
                .unwrap(),
            Exchange::Done(player, scopes(&["profile", "inventory"]))
        );
        assert_eq!(
            oauth.refresh(app, &[101; 32], &[], &pair(4), now).unwrap(),
            Exchange::Reused(player)
        );
        assert_eq!(oauth.bearer(&[3; 32], later).unwrap(), None);
        assert_eq!(
            oauth
                .refresh(app, &[103; 32], &[], &pair(5), later)
                .unwrap(),
            Exchange::Refused
        );
    }

    /// Runs `end` on a player with live tokens and expects them dead.
    fn ends(end: impl FnOnce(&mut Store, AccountId, i64)) {
        let (mut store, player, app) = store();
        let now = ts::now();
        allow(&mut store, player, app, 1, now);
        let mut oauth = store.oauth();
        oauth
            .redeem(app, &[201; 32], (BACK, &CHALLENGE), &pair(1), now)
            .unwrap();
        assert!(oauth.bearer(&[1; 32], now).unwrap().is_some());
        end(&mut store, player, app);
        let mut oauth = store.oauth();
        assert_eq!(oauth.bearer(&[1; 32], now).unwrap(), None);
        assert_eq!(
            oauth.refresh(app, &[101; 32], &[], &pair(2), now).unwrap(),
            Exchange::Refused
        );
    }

    #[test]
    fn tokens_end_with_what_they_came_from() {
        ends(|store, player, app| assert!(store.oauth().withdraw(player, app).unwrap()));
        ends(|store, _, app| {
            store.oauth().switch_app(admin(), app, false).unwrap();
            store.oauth().switch_app(admin(), app, true).unwrap();
        });
        ends(|store, _, app| {
            drop(
                store
                    .oauth()
                    .renew_secret(admin(), app, [9; 32], Duration::ZERO)
                    .unwrap(),
            )
        });
        ends(|store, _, app| drop(store.oauth().remove_app(admin(), app).unwrap()));
        ends(|store, _, app| store.oauth().revoke(app, &[101; 32]).unwrap());
        ends(|store, player, _| {
            store.auth().set_password(admin(), player, HASH).unwrap();
            assert!(store.oauth().grants_of(player).unwrap().is_empty());
        });
        ends(|store, player, _| _ = store.auth().sign_out_everywhere(player).unwrap());
        ends(|store, player, _| _ = store.erase_account(admin(), player).unwrap());
        ends(|store, player, _| drop(store.accounts().deny(admin(), player).unwrap()));
    }

    #[test]
    fn another_app_cannot_revoke_and_an_access_token_ends_alone() {
        let (mut store, player, app) = store();
        let now = ts::now();
        allow(&mut store, player, app, 1, now);
        let mut oauth = store.oauth();
        oauth
            .redeem(app, &[201; 32], (BACK, &CHALLENGE), &pair(1), now)
            .unwrap();
        oauth.revoke(app + 1, &[1; 32]).unwrap();
        oauth.revoke(app + 1, &[101; 32]).unwrap();
        assert!(oauth.bearer(&[1; 32], now).unwrap().is_some());
        oauth.revoke(app, &[1; 32]).unwrap();
        assert_eq!(oauth.bearer(&[1; 32], now).unwrap(), None);
        assert!(matches!(
            oauth.refresh(app, &[101; 32], &[], &pair(2), now).unwrap(),
            Exchange::Done(..)
        ));
    }

    #[test]
    fn an_old_secret_works_until_its_end() {
        let (mut store, player, app) = store();
        let now = ts::now();
        allow(&mut store, player, app, 1, now);
        let mut oauth = store.oauth();
        (oauth.redeem(app, &[201; 32], (BACK, &CHALLENGE), &pair(1), now)).unwrap();
        let too_long = OLD_SECRET_LIFE_MAX + Duration::SECOND;
        assert!(oauth.renew_secret(admin(), app, [2; 32], too_long).is_err());
        let week = OLD_SECRET_LIFE_MAX;
        let made = oauth.renew_secret(admin(), app, [2; 32], week).unwrap();
        let (old, until) = made.old_secret.unwrap();
        assert_eq!((made.secret, old), (Some([2; 32]), [1; 32]));
        assert!((until - now - week).abs() < Duration::MINUTE);
        assert!(oauth.bearer(&[1; 32], now).unwrap().is_some());
        let made = (oauth.renew_secret(admin(), app, [3; 32], Duration::HOUR)).unwrap();
        assert_eq!(made.old_secret.unwrap().0, [2; 32], "the first is gone");
        let made = (oauth.renew_secret(admin(), app, [4; 32], Duration::ZERO)).unwrap();
        assert_eq!((made.secret, made.old_secret), (Some([4; 32]), None));
        assert_eq!(oauth.bearer(&[1; 32], now).unwrap(), None);
    }

    #[test]
    fn an_edit_ends_what_the_app_loses() {
        let (mut store, player, app) = store();
        let now = ts::now();
        allow(&mut store, player, app, 1, now);
        let mut oauth = store.oauth();
        (oauth.redeem(app, &[201; 32], (BACK, &CHALLENGE), &pair(1), now)).unwrap();
        allow(&mut store, player, app, 2, now);
        let mut oauth = store.oauth();
        let named = AppEdit {
            name: Some("Zq other"),
            homepage: Some(Some("https://app.example.org")),
            ..AppEdit::default()
        };
        let edited = oauth.edit_app(admin(), app, &named).unwrap();
        assert_eq!(edited.name, "Zq other");
        assert_eq!(edited.about, "Shows things.");
        assert_eq!(edited.homepage.as_deref(), Some("https://app.example.org"));
        let held = |oauth: &mut OAuth<'_>| {
            let bearer = oauth.bearer(&[1; 32], now).unwrap();
            bearer.map(|bearer| bearer.scopes)
        };
        assert_eq!(held(&mut oauth).unwrap().len(), 2);

        let other = ["https://app.example.org/other".to_owned()];
        let moved = AppEdit {
            redirects: Some(&other),
            ..AppEdit::default()
        };
        oauth.edit_app(admin(), app, &moved).unwrap();
        let code = oauth.redeem(app, &[202; 32], (BACK, &CHALLENGE), &pair(2), now);
        assert_eq!(code.unwrap(), Exchange::Refused);

        for (kept, reads) in [("profile", Some(scopes(&["profile"]))), ("stats", None)] {
            let kept = scopes(&[kept]);
            let fewer = AppEdit {
                scopes: Some(&kept),
                ..AppEdit::default()
            };
            oauth.edit_app(admin(), app, &fewer).unwrap();
            assert_eq!(held(&mut oauth), reads);
        }
        assert!(oauth.grants_of(player).unwrap().is_empty());
        let consent = Consent {
            app,
            account: player,
            asked: &scopes(&["profile"]),
            scopes: &scopes(&["profile"]),
            code: [9; 32],
            redirect: &other[0],
            challenge: CHALLENGE,
            sign_in: &SignIn::default(),
        };
        assert!(oauth.allow(&consent, now).is_err(), "a page read before");
        let none = AppEdit {
            scopes: Some(&[]),
            ..AppEdit::default()
        };
        assert!(oauth.edit_app(admin(), app, &none).is_err());
    }

    #[test]
    fn an_app_has_a_limit_of_its_own() {
        let (mut store, player, app) = store();
        let now = ts::now();
        allow(&mut store, player, app, 1, now);
        let mut oauth = store.oauth();
        (oauth.redeem(app, &[201; 32], (BACK, &CHALLENGE), &pair(1), now)).unwrap();
        for limit in [Some(6000), Some(1), None] {
            let limited = oauth.limit_app(admin(), app, limit).unwrap();
            assert_eq!(limited.per_minute, limit);
            let bearer = oauth.bearer(&[1; 32], now).unwrap().unwrap();
            assert_eq!(bearer.per_minute, limit);
        }
        assert!(oauth.limit_app(admin(), app, Some(0)).is_err());
        assert!(oauth.limit_app(admin(), app, Some(6001)).is_err());
        assert!(oauth.limit_app(admin(), app + 1, None).is_err());
    }

    #[test]
    fn apps_and_consents_are_listed() {
        let (mut store, player, app) = store();
        let now = ts::now();
        allow(&mut store, player, app, 1, now);
        let oauth = store.oauth();
        let found = oauth.app("one").unwrap().unwrap();
        assert_eq!((found.id, found.players), (app, 1));
        assert_eq!(found.redirects, [BACK]);
        assert_eq!(oauth.apps().unwrap(), [found]);
        let grants = oauth.grants_of(player).unwrap();
        assert_eq!(grants.len(), 1);
        assert_eq!(grants[0].scopes, ["profile", "inventory"]);
        assert_eq!(oauth.app("none").unwrap(), None);
        let empty = NewApp {
            redirects: &[],
            ..new_app("three")
        };
        assert!(store.oauth().add_app(admin(), &empty).is_err());
    }

    #[test]
    fn a_code_hands_on_its_nonce_and_a_refresh_token_none() {
        let (mut store, player, app) = store();
        let now = ts::now();
        let sign_in = SignIn {
            nonce: Some("n &1".into()),
            at: Some(now - Duration::hours(1)),
        };
        let all = scopes(&["profile"]);
        let consent = Consent {
            app,
            account: player,
            asked: &all,
            scopes: &all,
            code: [201; 32],
            redirect: BACK,
            challenge: CHALLENGE,
            sign_in: &sign_in,
        };
        let mut oauth = store.oauth();
        oauth.allow(&consent, now).unwrap();
        let good = (BACK, &CHALLENGE);
        (oauth.redeem(app, &[201; 32], good, &pair(1), now)).unwrap();
        assert_eq!(oauth.sign_in_of(&[201; 32]).unwrap(), sign_in);
        assert_eq!(oauth.sign_in_of(&[101; 32]).unwrap(), SignIn::default());
    }
}
