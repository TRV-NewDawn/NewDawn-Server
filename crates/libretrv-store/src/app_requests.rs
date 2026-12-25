//! Players who ask for an app of the HTTP API ([`crate::oauth`]), what the admins answer, and the apps that came of it.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::json;
use time::{Duration, OffsetDateTime};

use crate::Store;
use crate::audit::Actor;
use crate::error::{Result, StoreError};
use crate::events::{self, EventKind};
use crate::ids::AccountId;
use crate::moderation::check_text;
use crate::oauth::{self, App, NewApp};
use crate::ts::{self, Ts};

/// Most requests of a player in [`REQUESTS_IN`].
pub const REQUESTS_MAX: u32 = 3;
const REQUESTS_IN: Duration = Duration::days(1);

/// Longest answer to a request, in characters.
pub const REQUEST_REPLY_MAX: usize = 300;

/// What came of a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestState {
    Open,
    Approved,
    Refused,
}

/// A player's request for an app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppRequest {
    pub id: i64,
    pub account: AccountId,
    pub name: String,
    pub about: String,
    pub homepage: Option<String>,
    pub redirects: Vec<String>,
    pub scopes: Vec<String>,
    /// Whether it cannot keep a secret.
    pub public: bool,
    pub created_at: OffsetDateTime,
    pub state: RequestState,
    /// What the admins wrote to the player.
    pub reply: Option<String>,
    pub answered_at: Option<OffsetDateTime>,
    /// Who answered, for the admins alone.
    pub answered_by: Option<String>,
    /// The app it became, while there is one.
    pub app: Option<i64>,
}

/// What came of asking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// Its id.
    Filed(i64),
    /// One waits for an answer.
    Waiting,
    /// [`REQUESTS_MAX`] were asked already.
    TooMany,
    /// The account may not log in.
    KeptOut,
}

/// The requests; obtained from [`Store::app_requests`].
pub struct AppRequests<'s> {
    pub(crate) store: &'s mut Store,
}

const COLUMNS: &str =
    "id, account_id, name, about, homepage, redirects, scopes, public, created_at, state, reply,
     answered_at, answered_by, app_id";

fn from_row(row: &Row<'_>) -> rusqlite::Result<AppRequest> {
    Ok(AppRequest {
        id: row.get(0)?,
        account: row.get(1)?,
        name: row.get(2)?,
        about: row.get(3)?,
        homepage: row.get(4)?,
        redirects: oauth::list(&row.get::<_, String>(5)?)?,
        scopes: oauth::list(&row.get::<_, String>(6)?)?,
        public: row.get(7)?,
        created_at: row.get::<_, Ts>(8)?.0,
        state: match row.get::<_, String>(9)?.as_str() {
            "approved" => RequestState::Approved,
            "refused" => RequestState::Refused,
            _ => RequestState::Open,
        },
        reply: row.get(10)?,
        answered_at: row.get::<_, Option<Ts>>(11)?.map(|ts| ts.0),
        answered_by: row.get(12)?,
        app: row.get(13)?,
    })
}

fn request(conn: &Connection, id: i64) -> Result<AppRequest> {
    let sql = format!("SELECT {COLUMNS} FROM app_requests WHERE id = ?1");
    let row = conn.query_row(&sql, [id], from_row).optional()?;
    row.ok_or(StoreError::AppRequestNotFound(id))
}

impl AppRequests<'_> {
    /// Files `account`'s request for `app` at `now`; of `app`, `client_id` and `secret` are passed over, but for
    /// whether there is a secret.
    pub fn ask(
        &mut self,
        account: AccountId,
        app: &NewApp<'_>,
        now: OffsetDateTime,
    ) -> Result<Asked> {
        oauth::check_app(app)?;
        let tx = self.store.conn.transaction()?;
        if !oauth::may_log_in(&tx, account)? {
            return Ok(Asked::KeptOut);
        }
        let (open, lately): (bool, u32) = tx.query_row(
            "SELECT coalesce(max(state = 'open'), 0), count(*) FILTER (WHERE created_at > ?2) FROM app_requests
             WHERE account_id = ?1",
            params![account, Ts(now - REQUESTS_IN)],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if open {
            return Ok(Asked::Waiting);
        }
        if lately >= REQUESTS_MAX {
            return Ok(Asked::TooMany);
        }
        tx.execute(
            "INSERT INTO app_requests (account_id, name, about, homepage, redirects, scopes, public, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                account,
                app.name,
                app.about,
                app.homepage,
                oauth::json(app.redirects)?,
                oauth::json(app.scopes)?,
                app.secret.is_none(),
                Ts(now)
            ],
        )?;
        let id = tx.last_insert_rowid();
        events::record(
            &tx,
            EventKind::AppRequest,
            Some(account),
            &json!({ "request": id }),
        )?;
        tx.commit()?;
        Ok(Asked::Filed(id))
    }

    /// The requests without an answer, or `all` of them, the oldest first.
    pub fn list(&mut self, all: bool) -> Result<Vec<AppRequest>> {
        let mut read = self.store.conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM app_requests WHERE ?1 OR state = 'open' ORDER BY id"
        ))?;
        let rows = read.query_map([all], from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// `account`'s last request.
    pub fn last_of(&mut self, account: AccountId) -> Result<Option<AppRequest>> {
        let sql = format!(
            "SELECT {COLUMNS} FROM app_requests WHERE account_id = ?1 ORDER BY id DESC LIMIT 1"
        );
        let conn = &self.store.conn;
        Ok(conn.query_row(&sql, [account], from_row).optional()?)
    }

    /// Answers request `id` as `by` with `reply` for its player, audited as `api.request_answer`. With `client_id` it
    /// becomes an app of the player; `secret` is the digest it gets unless it is public.
    pub fn answer(
        &mut self,
        actor: Actor,
        by: &str,
        id: i64,
        reply: Option<&str>,
        approve: Option<(&str, [u8; 32])>,
    ) -> Result<AppRequest> {
        if let Some(reply) = reply {
            check_text("a reply", reply, REQUEST_REPLY_MAX)?;
        }
        let tx = self.store.conn.transaction()?;
        let asked = request(&tx, id)?;
        if asked.state != RequestState::Open {
            return Err(StoreError::AppRequestAnswered(id));
        }
        let app = match approve {
            Some((client_id, secret)) => {
                let app = NewApp {
                    client_id,
                    name: &asked.name,
                    about: &asked.about,
                    homepage: asked.homepage.as_deref(),
                    secret: (!asked.public).then_some(secret),
                    redirects: &asked.redirects,
                    scopes: &asked.scopes,
                };
                Some(oauth::insert_app(&tx, actor, &app, Some(asked.account))?.id)
            }
            None => None,
        };
        let state = if app.is_some() { "approved" } else { "refused" };
        tx.execute(
            "UPDATE app_requests SET state = ?2, reply = ?3, answered_at = ?4, answered_by = ?5, app_id = ?6
             WHERE id = ?1",
            params![id, state, reply, Ts(ts::now()), by, app],
        )?;
        let note = format!("request {id} {state}: {}", asked.name);
        let target = asked.account.audit_target();
        crate::audit::note(&tx, actor, "api.request_answer", &target, &note)?;
        let answered = request(&tx, id)?;
        tx.commit()?;
        Ok(answered)
    }

    /// The apps of `account`, the newest first.
    pub fn apps_of(&mut self, account: AccountId) -> Result<Vec<App>> {
        let mut apps = self.store.oauth().apps()?;
        apps.retain(|app| app.owner == Some(account));
        Ok(apps)
    }

    /// Gives app `id` of `account` the secret of digest `secret`, which ends the one before and its tokens; `None` when
    /// it is not an app of `account` with a secret.
    pub fn renew_own_secret(
        &mut self,
        account: AccountId,
        id: i64,
        secret: [u8; 32],
    ) -> Result<Option<App>> {
        let mut apps = self.apps_of(account)?.into_iter();
        if !apps.any(|app| app.id == id && app.secret.is_some()) {
            return Ok(None);
        }
        let mut oauth = self.store.oauth();
        let app = oauth.renew_secret(Actor::server(), id, secret, Duration::ZERO)?;
        Ok(Some(app))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_becomes_its_players_app() {
        let mut store = Store::open_in_memory().unwrap();
        let actor = Actor::server();
        let mut login = |name: &str| {
            let id = store.accounts().allow(actor, name, None).unwrap().id;
            let sql = "INSERT INTO account_logins (account_id, login_name, password_hash, created_at, changed_at)
                       VALUES (?1, ?2, '$argon2id$zq', ?3, ?3)";
            let made = params![id, format!("zq{name}"), Ts(ts::now())];
            store.conn.execute(sql, made).unwrap();
            id
        };
        let (maker, other) = (login("701"), login("702"));
        let redirects = ["https://app.example.org/back".to_owned()];
        let scopes = ["profile".to_owned()];
        let wanted = NewApp {
            client_id: "",
            name: "Zq",
            about: "Shows zq.",
            homepage: None,
            secret: Some([0; 32]),
            redirects: &redirects,
            scopes: &scopes,
        };
        let now = ts::now();
        let mut requests = store.app_requests();
        let Asked::Filed(filed) = requests.ask(maker, &wanted, now).unwrap() else {
            panic!("not filed");
        };
        assert_eq!(requests.ask(maker, &wanted, now).unwrap(), Asked::Waiting);
        let answered = requests
            .answer(actor, "admin Zq", filed, None, Some(("trv-zq", [1; 32])))
            .unwrap();
        assert_eq!(answered.state, RequestState::Approved);
        assert!(matches!(
            requests.answer(actor, "admin Zq", filed, None, None),
            Err(StoreError::AppRequestAnswered(_))
        ));
        let app = requests.apps_of(maker).unwrap().remove(0);
        assert_eq!(answered.app, Some(app.id));
        assert!(!app.verified && app.secret == Some([1; 32]));
        assert!(requests.apps_of(other).unwrap().is_empty());
        let stolen = requests.renew_own_secret(other, app.id, [2; 32]);
        assert_eq!(stolen.unwrap(), None);
        let renewed = requests.renew_own_secret(maker, app.id, [3; 32]);
        assert_eq!(renewed.unwrap().unwrap().secret, Some([3; 32]));

        for _ in 1..REQUESTS_MAX {
            let Asked::Filed(filed) = requests.ask(maker, &wanted, now).unwrap() else {
                panic!("not filed");
            };
            let refused = requests.answer(actor, "admin Zq", filed, Some("No."), None);
            assert_eq!(refused.unwrap().app, None);
        }
        assert_eq!(requests.ask(maker, &wanted, now).unwrap(), Asked::TooMany);

        let theirs = store.export_for_player(maker).unwrap().to_string();
        assert!(theirs.contains("Shows zq.") && !theirs.contains("admin Zq"));
        assert!(
            !store
                .export_account(maker)
                .unwrap()
                .to_string()
                .contains("secret_hash")
        );
        store.erase_account(actor, maker).unwrap();
        assert_eq!(store.oauth().app_of_id(app.id).unwrap().owner, None);
        assert!(store.app_requests().list(true).unwrap().is_empty());
    }
}
