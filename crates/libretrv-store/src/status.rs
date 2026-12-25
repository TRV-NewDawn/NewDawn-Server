//! Whether the server's parts work, now and on the days before, as anyone may read it: never why one does not.

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, params};

use crate::Store;
use crate::error::Result;

/// How many days are kept.
pub const STATUS_DAYS: i64 = 90;

const DAY_MS: i64 = 86_400_000;

text_enum! {
    /// A part of the server that players notice.
    pub enum StatusPart("part of the server") {
        Game => "game",
        SignIn => "sign_in",
        Downloads => "downloads",
        Mail => "mail",
    }
}

text_enum! {
    /// How a part was at the last look.
    pub enum StatusState("state") {
        Up => "up",
        Down => "down",
        /// It could not be checked.
        Unknown => "unknown",
    }
}

/// A part and its days, the oldest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartStatus {
    pub part: StatusPart,
    pub state: StatusState,
    /// Since when it is so, Unix ms.
    pub since: i64,
    pub checked_at: i64,
    pub days: Vec<StatusDay>,
}

/// The looks at a part on one day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatusDay {
    /// Unix days, UTC.
    pub day: i64,
    pub looks: i64,
    /// The looks that found it down.
    pub down: i64,
}

/// The parts' states; obtained from [`Store::status`].
pub struct Status<'s> {
    pub(crate) store: &'s mut Store,
}

fn count(conn: &Connection, part: StatusPart, day: i64, looks: i64, down: i64) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO status_days (part, day, looks, down) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (part, day) DO UPDATE SET
             looks = looks + excluded.looks, down = down + excluded.down",
    )?
    .execute(params![part, day, looks, down])?;
    Ok(())
}

impl Status<'_> {
    /// Keeps that `part` was found `state` at `now`; `None` for one this server does not have.
    pub fn look(&mut self, part: StatusPart, state: Option<StatusState>, now: i64) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        let Some(state) = state else {
            tx.execute("DELETE FROM status_now WHERE part = ?1", [part])?;
            tx.commit()?;
            return Ok(());
        };
        tx.execute(
            "INSERT INTO status_now (part, state, since, checked_at) VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT (part) DO UPDATE SET
                 since = iif(state = excluded.state, since, excluded.since),
                 state = excluded.state, checked_at = excluded.checked_at",
            params![part, state, now],
        )?;
        let day = now.div_euclid(DAY_MS);
        match state {
            StatusState::Up => count(&tx, part, day, 1, 0)?,
            StatusState::Down => count(&tx, part, day, 1, 1)?,
            StatusState::Unknown => {}
        }
        tx.execute(
            "DELETE FROM status_days WHERE day <= ?1",
            [day - STATUS_DAYS],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Forgets how the parts are now, for a time in which nobody looks; their days stay.
    pub fn forget(&mut self) -> Result<()> {
        self.store.conn.execute("DELETE FROM status_now", [])?;
        Ok(())
    }

    /// Counts the looks at `part` that nobody took from its last one until `now`, one each `every` ms, as ones that
    /// found it down: the server that takes them did not run.
    pub fn missed(&mut self, part: StatusPart, every: i64, now: i64) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        let sql = "SELECT checked_at FROM status_now WHERE part = ?1";
        let last: Option<i64> = tx.query_row(sql, [part], |row| row.get(0)).optional()?;
        let Some(last) = last else { return Ok(()) };
        let last = last.max(now - STATUS_DAYS * DAY_MS);
        let missed = (1..).map(|n| last + n * every);
        let mut days: BTreeMap<i64, i64> = BTreeMap::new();
        for at in missed.take_while(|at| at + every / 2 < now) {
            *days.entry(at.div_euclid(DAY_MS)).or_default() += 1;
        }
        if days.is_empty() {
            return Ok(());
        }
        for (day, looks) in days {
            count(&tx, part, day, looks, looks)?;
        }
        tx.execute(
            "UPDATE status_now SET since = ?2 WHERE part = ?1",
            params![part, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Every part this server has.
    pub fn parts(&self) -> Result<Vec<PartStatus>> {
        let mut found = Vec::new();
        for &part in StatusPart::ALL {
            let sql = "SELECT state, since, checked_at FROM status_now WHERE part = ?1";
            let mut statement = self.store.conn.prepare_cached(sql)?;
            let now =
                statement.query_row([part], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)));
            let Some((state, since, checked_at)) = now.optional()? else {
                continue;
            };
            let sql = "SELECT day, looks, down FROM status_days WHERE part = ?1 ORDER BY day";
            let mut statement = self.store.conn.prepare_cached(sql)?;
            let days = statement.query_map([part], |row| {
                Ok(StatusDay {
                    day: row.get(0)?,
                    looks: row.get(1)?,
                    down: row.get(2)?,
                })
            })?;
            found.push(PartStatus {
                part,
                state,
                since,
                checked_at,
                days: days.collect::<rusqlite::Result<_>>()?,
            });
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: i64 = 60_000;

    #[test]
    fn looks_are_counted_by_day() {
        let mut store = Store::open_in_memory().unwrap();
        let mut status = store.status();
        let start = 200 * DAY_MS;
        let mail = StatusPart::Mail;
        for (at, state) in [
            (0, StatusState::Up),
            (5, StatusState::Up),
            (10, StatusState::Down),
            (15, StatusState::Down),
            (20, StatusState::Unknown),
        ] {
            status.look(mail, Some(state), start + at * MINUTE).unwrap();
        }
        let day = StatusDay {
            day: 200,
            looks: 4,
            down: 2,
        };
        let parts = status.parts().unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(
            (parts[0].part, parts[0].days.as_slice()),
            (mail, &[day][..])
        );
        assert_eq!(parts[0].since, start + 20 * MINUTE);
        status.look(mail, None, start).unwrap();
        assert!(status.parts().unwrap().is_empty());
    }

    #[test]
    fn time_without_a_server_is_down() {
        let mut store = Store::open_in_memory().unwrap();
        let mut status = store.status();
        let (game, every) = (StatusPart::Game, 5 * MINUTE);
        let end = 201 * DAY_MS;
        status.missed(game, every, end).unwrap();
        assert!(status.parts().unwrap().is_empty());
        status
            .look(game, Some(StatusState::Up), end - 11 * MINUTE)
            .unwrap();
        status.missed(game, every, end - 5 * MINUTE).unwrap();
        assert_eq!(status.parts().unwrap()[0].days[0].down, 0);
        status.missed(game, every, end + 10 * MINUTE).unwrap();
        let part = status.parts().unwrap().remove(0);
        let days: Vec<_> = part.days.iter().map(|day| (day.looks, day.down)).collect();
        assert_eq!(days, [(3, 2), (1, 1)]);
        assert_eq!(part.since, end + 10 * MINUTE);
        status.forget().unwrap();
        assert!(status.parts().unwrap().is_empty());
        let on_again = end + 60 * MINUTE;
        status.missed(game, every, on_again).unwrap();
        status.look(game, Some(StatusState::Up), on_again).unwrap();
        assert_eq!(
            status.parts().unwrap()[0].days[1].down,
            1,
            "off is not down"
        );
        let much_later = end + 400 * DAY_MS;
        status.missed(game, every, much_later).unwrap();
        status
            .look(game, Some(StatusState::Up), much_later)
            .unwrap();
        assert!(status.parts().unwrap()[0].days.len() <= 90);
    }
}
