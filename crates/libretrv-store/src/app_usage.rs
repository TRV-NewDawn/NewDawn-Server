//! How much each app asked of the HTTP API, day by day.

use rusqlite::params;
use time::Date;

use crate::error::Result;
use crate::oauth::OAuth;

/// How many days are kept, today among them.
pub const APP_DAYS_KEPT: u16 = 90;

/// What an app asked in some time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AppUse {
    /// All its requests.
    pub requests: i64,
    /// Those answered with an error, but for its limit.
    pub errors: i64,
    /// Those past its limit.
    pub limited: i64,
}

fn first_of(today: Date, days: u16) -> String {
    let before = time::Duration::days(i64::from(days.max(1)) - 1);
    (today - before).to_string()
}

impl OAuth<'_> {
    /// Adds `counts`, each an app's on a day, in one transaction. Those of an app that is gone are dropped.
    pub fn add_use(&mut self, counts: &[(i64, Date, AppUse)]) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        {
            let mut add = tx.prepare_cached(
                "INSERT INTO oauth_app_days (app_id, day, requests, errors, limited)
                 SELECT id, ?2, ?3, ?4, ?5 FROM oauth_apps WHERE id = ?1
                 ON CONFLICT (app_id, day) DO UPDATE SET requests = requests + excluded.requests,
                     errors = errors + excluded.errors, limited = limited + excluded.limited",
            )?;
            for (app, day, used) in counts {
                add.execute(params![
                    app,
                    day.to_string(),
                    used.requests,
                    used.errors,
                    used.limited
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// What app `app` asked on each of the last `days` days until `today`, the last first; a day without a request
    /// is left out.
    pub fn use_of(&self, app: i64, today: Date, days: u16) -> Result<Vec<(String, AppUse)>> {
        let mut read = self.store.conn.prepare_cached(
            "SELECT day, requests, errors, limited FROM oauth_app_days
             WHERE app_id = ?1 AND day >= ?2 ORDER BY day DESC",
        )?;
        let rows = read.query_map(params![app, first_of(today, days)], |row| {
            let used = AppUse {
                requests: row.get(1)?,
                errors: row.get(2)?,
                limited: row.get(3)?,
            };
            Ok((row.get(0)?, used))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Drops the days before the last [`APP_DAYS_KEPT`] until `today`; how many rows went.
    pub fn prune_use(&mut self, today: Date) -> Result<usize> {
        let first = first_of(today, APP_DAYS_KEPT);
        let sql = "DELETE FROM oauth_app_days WHERE day < ?1";
        Ok(self.store.conn.execute(sql, [first])?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use crate::audit::Actor;
    use crate::oauth::NewApp;

    #[test]
    fn days_add_up_and_the_old_ones_go() {
        let mut store = Store::open_in_memory().unwrap();
        let list = ["https://app.example.org/back".to_owned()];
        let app = NewApp {
            client_id: "zq",
            name: "Zq",
            about: "Zq",
            homepage: None,
            secret: None,
            redirects: &list,
            scopes: &["profile".to_owned()],
        };
        let mut oauth = store.oauth();
        let app = oauth.add_app(Actor::server(), &app).unwrap().id;
        let today = Date::from_calendar_date(2026, time::Month::March, 1).unwrap();
        let ago = |days| today - time::Duration::days(days);
        let used = |requests| AppUse {
            requests,
            errors: 1,
            limited: 0,
        };
        let counts = [
            (app, today, used(5)),
            (app + 1, today, used(9)),
            (app, ago(89), used(2)),
            (app, ago(90), used(3)),
        ];
        oauth.add_use(&counts).unwrap();
        oauth.add_use(&counts[..2]).unwrap();
        let mut twice = used(10);
        twice.errors = 2;
        let now = ("2026-03-01".to_owned(), twice);
        let today_only = oauth.use_of(app, today, 1).unwrap();
        assert_eq!(today_only, std::slice::from_ref(&now));
        let first = ("2025-12-02".to_owned(), used(2));
        assert_eq!(oauth.use_of(app, today, 90).unwrap(), [now, first]);
        assert_eq!(oauth.prune_use(today).unwrap(), 1);
        assert_eq!(oauth.use_of(app, today, 999).unwrap().len(), 2);
        oauth.remove_app(Actor::server(), app).unwrap();
        assert!(oauth.use_of(app, today, 90).unwrap().is_empty());
    }
}
