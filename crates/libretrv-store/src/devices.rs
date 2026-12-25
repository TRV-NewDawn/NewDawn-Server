//! Sign-ins of an app on a device without a browser (RFC 8628): the app shows a short code, the player types it on the
//! website and the app asks until it is allowed. Both codes are known here by their SHA-256 alone.

use rusqlite::{Connection, OptionalExtension, params};
use time::{Duration, OffsetDateTime};

use crate::error::Result;
use crate::ids::AccountId;
use crate::oauth::{
    App, NewTokens, OAuth, REMEMBERED, agree, app_by_id, issue, may_log_in, note_allowed, words,
};
use crate::ts::Ts;

/// How long a player has to type the code.
pub const DEVICE_LIFE: Duration = Duration::minutes(10);

/// How far apart an app's questions are at first, in seconds, and what each too early one adds.
pub const DEVICE_EVERY: i64 = 5;

/// Most codes of one app that wait at once.
pub const DEVICES_MAX: i64 = 1000;

/// How much too early a question may come, for the clocks and the way.
const SLACK: Duration = Duration::SECOND;

/// What an app learns when it asks whether its player answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Polled {
    /// The new tokens work, for these scopes.
    Done(AccountId, Vec<String>),
    /// Not yet.
    Pending,
    /// It asked too early.
    Slower,
    /// The player refused.
    Denied,
    /// The code is too old.
    Expired,
    /// It is not one that works.
    Refused,
}

struct Row {
    device: [u8; 32],
    app: i64,
    scopes: Vec<String>,
    expires_at: OffsetDateTime,
    every: i64,
    asked_at: Option<OffsetDateTime>,
    refused: bool,
    grant: Option<(i64, Vec<String>)>,
}

fn row(conn: &Connection, which: &str, hash: &[u8; 32]) -> Result<Option<Row>> {
    let sql = format!(
        "SELECT device_hash, app_id, scopes, expires_at, every, asked_at, refused, grant_id, granted
         FROM oauth_devices WHERE {which} = ?1"
    );
    let row = conn.query_row(&sql, [hash], |row| {
        let grant: Option<i64> = row.get(7)?;
        let granted: Option<String> = row.get(8)?;
        Ok(Row {
            device: row.get(0)?,
            app: row.get(1)?,
            scopes: words(&row.get::<_, String>(2)?),
            expires_at: row.get::<_, Ts>(3)?.0,
            every: row.get(4)?,
            asked_at: row.get::<_, Option<Ts>>(5)?.map(|ts| ts.0),
            refused: row.get(6)?,
            grant: grant.zip(granted.as_deref().map(words)),
        })
    });
    Ok(row.optional()?)
}

/// The sign-in that waits for its player under the code `user`, with its app and the scopes that the app still has.
fn waiting(conn: &Connection, user: &[u8; 32], now: OffsetDateTime) -> Result<Option<(App, Row)>> {
    let row = row(conn, "user_hash", user)?;
    let row = row.filter(|row| row.expires_at > now && !row.refused && row.grant.is_none());
    let Some(mut row) = row else { return Ok(None) };
    let app = app_by_id(conn, row.app)?;
    row.scopes.retain(|scope| app.scopes.contains(scope));
    let asks = app.disabled_at.is_none() && !row.scopes.is_empty();
    Ok(asks.then_some((app, row)))
}

impl OAuth<'_> {
    /// Has app `app` wait for a player to allow it `scopes`, by the digests of its own code `device` and of the
    /// player's `user`. `false` when too many wait already or the player's code is one that is in use.
    pub fn start_device(
        &mut self,
        app: i64,
        (device, user): (&[u8; 32], &[u8; 32]),
        scopes: &[String],
        now: OffsetDateTime,
    ) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        tx.execute(
            "DELETE FROM oauth_devices WHERE expires_at <= ?1",
            [Ts(now - REMEMBERED)],
        )?;
        let sql = "SELECT count(*) FROM oauth_devices WHERE app_id = ?1 AND expires_at > ?2";
        let wait: i64 = tx.query_row(sql, params![app, Ts(now)], |row| row.get(0))?;
        if wait >= DEVICES_MAX {
            return Ok(false);
        }
        let made = tx.execute(
            "INSERT INTO oauth_devices (device_hash, user_hash, app_id, scopes, expires_at, every)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT (user_hash) DO NOTHING",
            params![
                device,
                user,
                app,
                scopes.join(" "),
                Ts(now + DEVICE_LIFE),
                DEVICE_EVERY
            ],
        )?;
        tx.commit()?;
        Ok(made > 0)
    }

    /// The app and the scopes that wait for a player under the code of digest `user`.
    pub fn device_ask(
        &self,
        user: &[u8; 32],
        now: OffsetDateTime,
    ) -> Result<Option<(App, Vec<String>)>> {
        let found = waiting(&self.store.conn, user, now)?;
        Ok(found.map(|(app, row)| (app, row.scopes)))
    }

    /// Keeps that `account` allows what waits under the code of digest `user` the `scopes`, or refuses it without
    /// any; whether it still waited. Audited as [`OAuth::allow`] is.
    pub fn answer_device(
        &mut self,
        account: AccountId,
        user: &[u8; 32],
        scopes: &[String],
        now: OffsetDateTime,
    ) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        let Some((app, row)) = waiting(&tx, user, now)? else {
            return Ok(false);
        };
        if scopes.is_empty() {
            let sql = "UPDATE oauth_devices SET refused = 1 WHERE device_hash = ?1";
            tx.execute(sql, [row.device])?;
        } else {
            if !scopes.iter().all(|scope| row.scopes.contains(scope)) {
                return Ok(false);
            }
            let grant = agree(&tx, &app, account, (&row.scopes, scopes), now)?;
            tx.execute(
                "UPDATE oauth_devices SET grant_id = ?2, granted = ?3 WHERE device_hash = ?1",
                params![row.device, grant, scopes.join(" ")],
            )?;
            note_allowed(&tx, &app, account, scopes, " on another device")?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// App `app` asks at `now` whether its player answered the code of digest `device`; once allowed, `new` works
    /// and the code no more.
    pub fn poll_device(
        &mut self,
        app: i64,
        device: &[u8; 32],
        new: &NewTokens,
        now: OffsetDateTime,
    ) -> Result<Polled> {
        let tx = self.store.conn.transaction()?;
        let Some(row) = row(&tx, "device_hash", device)?.filter(|row| row.app == app) else {
            return Ok(Polled::Refused);
        };
        if row.expires_at <= now {
            return Ok(Polled::Expired);
        }
        let every = Duration::seconds(row.every);
        let early = (row.asked_at).is_some_and(|asked| now - asked < every - SLACK);
        tx.execute(
            "UPDATE oauth_devices SET asked_at = ?2, every = every + ?3 WHERE device_hash = ?1",
            params![device, Ts(now), if early { DEVICE_EVERY } else { 0 }],
        )?;
        let polled = if early {
            Polled::Slower
        } else if row.refused {
            Polled::Denied
        } else if let Some((grant, mut scopes)) = row.grant {
            // What the player or an admin took back since is not in the consent any more.
            let sql = "SELECT account_id, scopes FROM oauth_grants WHERE id = ?1";
            let (account, held): (AccountId, String) =
                tx.query_row(sql, [grant], |row| Ok((row.get(0)?, row.get(1)?)))?;
            let held = words(&held);
            scopes.retain(|scope| held.contains(scope));
            if scopes.is_empty() || !may_log_in(&tx, account)? {
                Polled::Refused
            } else {
                issue(&tx, (grant, device), (&scopes, &scopes), new, now)?;
                Polled::Done(account, scopes)
            }
        } else {
            Polled::Pending
        };
        if matches!(polled, Polled::Denied | Polled::Refused | Polled::Done(..)) {
            tx.execute("DELETE FROM oauth_devices WHERE device_hash = ?1", [device])?;
        }
        tx.commit()?;
        Ok(polled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use crate::audit::Actor;
    use crate::auth::{Admission, SignUp};
    use crate::oauth::NewApp;

    fn scopes(names: &[&str]) -> Vec<String> {
        names.iter().map(|&name| name.to_owned()).collect()
    }

    const NEW: NewTokens = NewTokens {
        access: [1; 32],
        refresh: [101; 32],
    };

    fn store() -> (Store, AccountId, i64) {
        let mut store = Store::open_in_memory().unwrap();
        let sign_up = SignUp {
            player_name: None,
            login_name: "zq_player",
            password_hash: "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaGhhc2hoYXNoaGFzaA",
            code: None,
            admission: Admission {
                open: true,
                invites: true,
                approval: false,
            },
            email: None,
        };
        let made = store.auth().sign_up(Actor::server(), &sign_up).unwrap();
        let player = made.account();
        let app = NewApp {
            client_id: "zq",
            name: "Zq",
            about: "Zq",
            homepage: None,
            secret: None,
            redirects: &scopes(&["https://app.example.org/back"]),
            scopes: &scopes(&["profile", "stats"]),
        };
        let app = store.oauth().add_app(Actor::server(), &app).unwrap().id;
        (store, player, app)
    }

    /// Starts the sign-in of number `n`: its device code is `n`, its player's code `n` + 100.
    fn start(store: &mut Store, app: i64, n: u8, now: OffsetDateTime) {
        let asked = scopes(&["profile", "stats"]);
        let codes = (&[n; 32], &[n + 100; 32]);
        assert!(store.oauth().start_device(app, codes, &asked, now).unwrap());
    }

    #[test]
    fn a_player_allows_a_device_once() {
        let (mut store, player, app) = store();
        let now = crate::ts::now();
        let at = |seconds| now + Duration::seconds(seconds);
        start(&mut store, app, 1, now);
        let mut oauth = store.oauth();
        let same = oauth.start_device(app, (&[9; 32], &[101; 32]), &scopes(&["stats"]), now);
        assert!(!same.unwrap(), "two sign-ins never share a code");
        let poll = |oauth: &mut OAuth<'_>, app, seconds| {
            oauth.poll_device(app, &[1; 32], &NEW, at(seconds)).unwrap()
        };
        assert_eq!(poll(&mut oauth, app + 1, 0), Polled::Refused);
        assert_eq!(poll(&mut oauth, app, 0), Polled::Pending);
        assert_eq!(poll(&mut oauth, app, 5), Polled::Pending);
        assert_eq!(poll(&mut oauth, app, 7), Polled::Slower);
        assert_eq!(poll(&mut oauth, app, 13), Polled::Slower, "now 10 apart");
        assert_eq!(poll(&mut oauth, app, 28), Polled::Pending, "now 15 apart");

        let (asks, asked) = oauth.device_ask(&[101; 32], at(28)).unwrap().unwrap();
        assert_eq!((asks.id, asked), (app, scopes(&["profile", "stats"])));
        assert!(oauth.device_ask(&[1; 32], at(28)).unwrap().is_none());
        let more = scopes(&["profile", "clubs"]);
        assert!(!(oauth.answer_device(player, &[101; 32], &more, at(29))).unwrap());
        let one = scopes(&["profile"]);
        assert!(
            oauth
                .answer_device(player, &[101; 32], &one, at(30))
                .unwrap()
        );
        assert!(
            !oauth
                .answer_device(player, &[101; 32], &one, at(30))
                .unwrap()
        );
        assert!(oauth.device_ask(&[101; 32], at(30)).unwrap().is_none());
        let done = Polled::Done(player, one.clone());
        assert_eq!(poll(&mut oauth, app, 43), done);
        assert_eq!(poll(&mut oauth, app, 63), Polled::Refused, "once");
        let bearer = oauth.bearer(&[1; 32], at(63)).unwrap().unwrap();
        assert_eq!((bearer.account, bearer.scopes), (player, one));
    }

    #[test]
    fn a_device_ends_with_a_refusal_its_time_or_its_consent() {
        let (mut store, player, app) = store();
        let now = crate::ts::now();
        let one = scopes(&["profile"]);
        let poll = |store: &mut Store, n: u8, now| {
            store.oauth().poll_device(app, &[n; 32], &NEW, now).unwrap()
        };
        let allow = |store: &mut Store, n: u8| {
            let mut oauth = store.oauth();
            oauth
                .answer_device(player, &[n + 100; 32], &one, now)
                .unwrap()
        };

        start(&mut store, app, 1, now);
        assert!((store.oauth().answer_device(player, &[101; 32], &[], now)).unwrap());
        assert_eq!(poll(&mut store, 1, now), Polled::Denied);
        assert_eq!(poll(&mut store, 1, now), Polled::Refused);

        start(&mut store, app, 2, now);
        assert_eq!(poll(&mut store, 2, now + DEVICE_LIFE), Polled::Expired);
        let late = store.oauth().device_ask(&[102; 32], now + DEVICE_LIFE);
        assert!(late.unwrap().is_none());

        start(&mut store, app, 3, now);
        assert!(allow(&mut store, 3));
        assert!(store.oauth().withdraw(player, app).unwrap());
        assert_eq!(poll(&mut store, 3, now), Polled::Refused);

        start(&mut store, app, 4, now);
        assert!(allow(&mut store, 4));
        store.accounts().deny(Actor::server(), player).unwrap();
        assert_eq!(poll(&mut store, 4, now), Polled::Refused);

        start(&mut store, app, 5, now);
        store
            .oauth()
            .switch_app(Actor::server(), app, false)
            .unwrap();
        assert!(
            (store.oauth().device_ask(&[105; 32], now))
                .unwrap()
                .is_none()
        );
        assert_eq!(poll(&mut store, 5, now), Polled::Refused);
    }
}
