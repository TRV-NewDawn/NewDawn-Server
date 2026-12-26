//! What happened on the server, as one stream by id: sign-ups, changes to an account's security, moderation, rare
//! drops and the server's own state. The audit log says who did what for the admins; this says what happened, for
//! those who follow it.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime};

use crate::Store;
use crate::error::Result;
use crate::ids::AccountId;
use crate::ts::{self, Ts};

/// Most events of one read.
pub const PAGE_MAX: u32 = 200;

text_enum! {
    /// What happened.
    pub enum EventKind("event kind") {
        SignUp => "sign_up",
        /// A sign-up that an admin has to let in.
        SignUpWaiting => "sign_up_waiting",
        /// A sign-in from a device not seen before.
        NewDevice => "new_device",
        /// One device, or all of them, signed out on the account page.
        SignedOut => "signed_out",
        /// The player said a sign-in was not its own.
        Disowned => "disowned",
        PasswordChanged => "password_changed",
        EmailChanged => "email_changed",
        TwoFactorChanged => "two_factor_changed",
        /// `now` is `added`, `removed` or `ended` (all of them), `name` the passkey's.
        PasskeyChanged => "passkey_changed",
        AppAllowed => "app_allowed",
        AppWithdrawn => "app_withdrawn",
        Banned => "banned",
        Muted => "muted",
        TradeBlocked => "trade_blocked",
        /// An account an admin denied, or a network when it has no account.
        Denied => "denied",
        /// A player reported by another.
        PlayerReport => "player_report",
        CheatSignal => "cheat_signal",
        /// A banned player wrote about its ban.
        Appeal => "appeal",
        /// A player asked for an app of its own.
        AppRequest => "app_request",
        RareDrop => "rare_drop",
        ContestWon => "contest_won",
        BackupFailed => "backup_failed",
        ServerUp => "server_up",
        ServerDown => "server_down",
    }
}

impl EventKind {
    /// Whether anyone may read it, once [`crate::visibility`] lets its player be named.
    #[must_use]
    pub const fn is_public(self) -> bool {
        matches!(
            self,
            Self::RareDrop | Self::ContestWon | Self::ServerUp | Self::ServerDown
        )
    }

    /// Whether its player reads it in its own security history.
    #[must_use]
    pub const fn is_own(self) -> bool {
        matches!(
            self,
            Self::SignUp
                | Self::SignUpWaiting
                | Self::NewDevice
                | Self::SignedOut
                | Self::Disowned
                | Self::PasswordChanged
                | Self::EmailChanged
                | Self::TwoFactorChanged
                | Self::PasskeyChanged
                | Self::AppAllowed
                | Self::AppWithdrawn
                | Self::Banned
                | Self::Muted
                | Self::TradeBlocked
        )
    }

    /// Whether the staff's feed may have it: not what a player does with its own account.
    #[must_use]
    pub const fn is_for_staff(self) -> bool {
        !matches!(
            self,
            Self::SignedOut
                | Self::PasswordChanged
                | Self::EmailChanged
                | Self::TwoFactorChanged
                | Self::PasskeyChanged
                | Self::AppAllowed
                | Self::AppWithdrawn
        )
    }

    /// How long it is kept.
    #[must_use]
    pub const fn kept_for(self) -> Duration {
        match self {
            Self::RareDrop | Self::ServerUp | Self::ServerDown | Self::BackupFailed => {
                Duration::days(30)
            }
            Self::ContestWon
            | Self::PlayerReport
            | Self::CheatSignal
            | Self::Appeal
            | Self::AppRequest => Duration::days(90),
            _ => Duration::days(365),
        }
    }
}

/// Something that happened.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// Higher than that of every event before it, never given twice.
    pub id: i64,
    pub kind: EventKind,
    pub at: OffsetDateTime,
    /// Whom it happened to.
    pub account: Option<AccountId>,
    /// An object, whose fields are the kind's.
    pub details: Value,
}

/// The events after a cursor.
#[derive(Clone, Debug, PartialEq)]
pub struct EventPage {
    pub events: Vec<Event>,
    /// The cursor to read on from: past what was left out too.
    pub next: i64,
    /// The id of the last event there ever was; a cursor past it is of another database.
    pub newest: i64,
}

/// Records an event now, in the caller's transaction; none of the load test's players
/// ([`Store::bench_accounts`]).
pub(crate) fn record(
    conn: &Connection,
    kind: EventKind,
    account: Option<AccountId>,
    details: &Value,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO events (kind, at, account_id, details) SELECT ?1, ?2, ?3, ?4
         WHERE NOT EXISTS (SELECT 1 FROM accounts
             WHERE id = ?3 AND glyph_account_id LIKE 'bench:%')",
    )?
    .execute(params![kind, Ts(ts::now()), account, details.to_string()])?;
    Ok(())
}

/// Records a sign-up, one that waits for an admin unless `approved`.
pub(crate) fn signed_up(conn: &Connection, account: AccountId, approved: bool) -> Result<()> {
    let kind = if approved {
        EventKind::SignUp
    } else {
        EventKind::SignUpWaiting
    };
    record(conn, kind, Some(account), &json!({}))
}

/// How a password was changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PasswordHow {
    Page,
    Link,
    Code,
    /// Nobody knows it: a sign-in was disowned.
    Disowned,
}

impl PasswordHow {
    /// What the audit log says of it.
    pub(crate) const fn audited(self) -> &'static str {
        match self {
            Self::Page => "changed by its player on the account page",
            Self::Link => "reset by its player with a mailed link",
            Self::Code => "set with a setup code",
            Self::Disowned => "ended by its player with the link of a new device's mail",
        }
    }
}

/// Records that `account`'s password was changed. A way back in ends its passkeys, as whoever had the account may
/// have added one.
pub(crate) fn password_changed(
    conn: &Connection,
    account: AccountId,
    how: PasswordHow,
) -> Result<()> {
    if !matches!(how, PasswordHow::Page) {
        crate::passkeys::end_passkeys(conn, account)?;
    }
    let how = match how {
        PasswordHow::Page => "page",
        PasswordHow::Link => "link",
        PasswordHow::Code => "code",
        PasswordHow::Disowned => return Ok(()),
    };
    record(
        conn,
        EventKind::PasswordChanged,
        Some(account),
        &json!({ "how": how }),
    )
}

/// What [`event_from_row`] reads.
pub(crate) const EVENT_COLUMNS: &str = "id, kind, at, account_id, details";

pub(crate) fn event_from_row(row: &Row<'_>) -> rusqlite::Result<Event> {
    let details = serde_json::from_str(&row.get::<_, String>(4)?);
    Ok(Event {
        id: row.get(0)?,
        kind: row.get(1)?,
        at: row.get::<_, Ts>(2)?.0,
        account: row.get(3)?,
        details: details.map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, error.into())
        })?,
    })
}

/// `kinds` as the SQL reads them.
fn listed(kinds: impl IntoIterator<Item = EventKind>) -> String {
    let kinds: Vec<&str> = kinds.into_iter().map(EventKind::as_str).collect();
    json!(kinds).to_string()
}

/// The events; obtained from [`Store::events`].
pub struct Events<'s> {
    pub(crate) store: &'s mut Store,
}

impl Events<'_> {
    /// Records that `kind` happened now, to `account` if to one.
    pub fn record(
        &mut self,
        kind: EventKind,
        account: Option<AccountId>,
        details: &Value,
    ) -> Result<()> {
        record(&self.store.conn, kind, account, details)
    }

    /// The events of `kinds` past `cursor`, the oldest first, `limit` ([`PAGE_MAX`] at most) of them.
    pub fn after(&self, cursor: i64, kinds: &[EventKind], limit: u32) -> Result<EventPage> {
        let conn = &self.store.conn;
        let newest: i64 = conn.query_row(
            "SELECT coalesce((SELECT seq FROM sqlite_sequence WHERE name = 'events'), 0)",
            [],
            |row| row.get(0),
        )?;
        let limit = limit.clamp(1, PAGE_MAX);
        let mut read = conn.prepare_cached(
            "SELECT id, kind, at, account_id, details FROM events
             WHERE id > ?1 AND kind IN (SELECT value FROM json_each(?2)) ORDER BY id LIMIT ?3",
        )?;
        let kinds = listed(kinds.iter().copied());
        let events = read
            .query_map(params![cursor, kinds, limit], event_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let full = events.len() == limit as usize;
        let next = match events.last() {
            Some(last) if full => last.id,
            Some(last) => newest.max(last.id),
            None => newest,
        };
        Ok(EventPage {
            events,
            next,
            newest,
        })
    }

    /// [`Events::after`] for others to read: without the public events of a player that keeps its profile or its
    /// places to itself or may not be shown.
    pub fn shown_after(
        &mut self,
        cursor: i64,
        kinds: &[EventKind],
        limit: u32,
    ) -> Result<EventPage> {
        let mut page = self.after(cursor, kinds, limit)?;
        let accounts: Vec<AccountId> = page.events.iter().filter_map(|e| e.account).collect();
        let seen = self.store.visibility().of_all(&accounts)?;
        let open = |account| {
            let seen = seen.get(&account);
            seen.is_some_and(|seen| seen.shows.profile && !seen.shows.off_boards)
        };
        page.events
            .retain(|event| !event.kind.is_public() || event.account.is_none_or(open));
        Ok(page)
    }

    /// The last `limit` events of `account`'s own security history, the newest first.
    pub fn of(&self, account: AccountId, limit: u32) -> Result<Vec<Event>> {
        let own = EventKind::ALL.iter().copied().filter(|kind| kind.is_own());
        let mut read = self.store.conn.prepare_cached(
            "SELECT id, kind, at, account_id, details FROM events
             WHERE account_id = ?1 AND kind IN (SELECT value FROM json_each(?2))
             ORDER BY id DESC LIMIT ?3",
        )?;
        let events = read.query_map(params![account, listed(own), limit], event_from_row)?;
        Ok(events.collect::<rusqlite::Result<_>>()?)
    }

    /// The rare drops of `account` since `since`, the newest first, `limit` at most.
    pub fn rare_drops(
        &self,
        account: AccountId,
        since: OffsetDateTime,
        limit: u32,
    ) -> Result<Vec<Event>> {
        let mut read = self.store.conn.prepare_cached(
            "SELECT id, kind, at, account_id, details FROM events
             WHERE kind = ?1 AND at >= ?2 AND account_id = ?3
             ORDER BY id DESC LIMIT ?4",
        )?;
        let kind = EventKind::RareDrop;
        let events = read.query_map(params![kind, Ts(since), account, limit], event_from_row)?;
        Ok(events.collect::<rusqlite::Result<_>>()?)
    }

    /// The last event that happened until `at`; 0 without one.
    pub fn last_until(&self, at: OffsetDateTime) -> Result<i64> {
        let sql = "SELECT id FROM events WHERE at <= ?1 ORDER BY id DESC LIMIT 1";
        let last = self.store.conn.query_row(sql, [Ts(at)], |row| row.get(0));
        Ok(last.optional()?.unwrap_or(0))
    }

    /// The kind of the last event of `kinds`.
    pub fn last_of(&self, kinds: &[EventKind]) -> Result<Option<EventKind>> {
        let mut read = self.store.conn.prepare_cached(
            "SELECT kind FROM events WHERE kind IN (SELECT value FROM json_each(?1))
             ORDER BY id DESC LIMIT 1",
        )?;
        let mut kinds = read.query_map([listed(kinds.iter().copied())], |row| row.get(0))?;
        Ok(kinds.next().transpose()?)
    }

    /// Drops the events kept long enough at `now` ([`EventKind::kept_for`]); returns how many.
    pub fn prune(&mut self, now: OffsetDateTime) -> Result<usize> {
        let tx = self.store.conn.transaction()?;
        let mut dropped = 0;
        for &kind in EventKind::ALL {
            let before = Ts(now.saturating_sub(kind.kept_for()));
            let sql = "DELETE FROM events WHERE kind = ?1 AND at < ?2";
            dropped += tx.execute(sql, params![kind, before])?;
        }
        tx.commit()?;
        Ok(dropped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Shows;
    use crate::audit::Actor;
    use crate::auth::{Admission, SignUp};
    use crate::moderation::{NewSanction, SanctionKind};

    const HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaGhhc2hoYXNoaGFzaA";
    const OPEN: Admission = Admission {
        open: true,
        invites: true,
        approval: false,
    };

    fn sign_up(store: &mut Store, name: &str, approval: bool) -> AccountId {
        let sign_up = SignUp {
            player_name: Some(name),
            login_name: name,
            password_hash: HASH,
            code: None,
            email: None,
            admission: Admission { approval, ..OPEN },
        };
        let made = store.auth().sign_up(Actor::server(), &sign_up).unwrap();
        made.account()
    }

    fn kinds(events: &[Event]) -> Vec<EventKind> {
        events.iter().map(|event| event.kind).collect()
    }

    fn sanction(kind: SanctionKind) -> NewSanction<'static> {
        NewSanction {
            kind,
            channel: None,
            reason: "zq reason",
            ends_at: None,
            told: None,
        }
    }

    #[test]
    fn what_happens_to_an_account_is_recorded() {
        let mut store = Store::open_in_memory().unwrap();
        let admin = Actor::Admin { uid: 1000, pid: 1 };
        let one = sign_up(&mut store, "ZqOne", false);
        let two = sign_up(&mut store, "ZqTwo", true);
        let mut auth = store.auth();
        auth.set_password(admin, one, HASH).unwrap();
        auth.set_email(admin, one, "zq@example.org").unwrap();
        auth.set_two_factor(admin, one, None, &[]).unwrap();
        auth.end_two_factor(admin, one).unwrap();
        auth.sign_out_everywhere(one).unwrap();
        store.moderation().report(admin, one, two).unwrap();
        for kind in [SanctionKind::Mute, SanctionKind::Trade, SanctionKind::Ban] {
            (store.moderation().sanction(admin, one, &sanction(kind))).unwrap();
        }
        store.accounts().deny(admin, two).unwrap();
        store.accounts().deny(admin, two).unwrap();

        let all = store.events().after(0, EventKind::ALL, 99).unwrap();
        use EventKind::*;
        assert_eq!(
            kinds(&all.events),
            [
                SignUp,
                SignUpWaiting,
                PasswordChanged,
                EmailChanged,
                TwoFactorChanged,
                TwoFactorChanged,
                SignedOut,
                PlayerReport,
                Muted,
                TradeBlocked,
                Banned,
                Denied
            ]
        );
        assert_eq!(all.events[7].account, Some(two), "whom the report names");
        let text = format!("{:?}", all.events);
        for private in ["zq@", "example.org", "zq reason", "ZqOne", "argon2"] {
            assert!(!text.contains(private), "{private}");
        }
        let own = store.events().of(two, 99).unwrap();
        assert_eq!(kinds(&own), [SignUpWaiting], "no report, no denial");
        let own = store.events().of(one, 2).unwrap();
        assert_eq!(kinds(&own), [Banned, TradeBlocked], "the newest first");

        store.erase_account(admin, one).unwrap();
        let left = store.events().after(0, EventKind::ALL, 99).unwrap();
        assert!(left.events.iter().all(|event| event.account == Some(two)));
    }

    #[test]
    fn a_cursor_passes_what_was_left_out() {
        let mut store = Store::open_in_memory().unwrap();
        let empty = store.events().after(0, EventKind::ALL, 9).unwrap();
        assert_eq!((empty.next, empty.newest), (0, 0));
        for kind in [
            EventKind::ServerUp,
            EventKind::BackupFailed,
            EventKind::ServerDown,
            EventKind::BackupFailed,
        ] {
            store.events().record(kind, None, &json!({})).unwrap();
        }
        let two = [EventKind::ServerUp, EventKind::ServerDown];
        let first = store.events().after(0, &two, 1).unwrap();
        assert_eq!((first.events[0].id, first.next, first.newest), (1, 1, 4));
        let rest = store.events().after(first.next, &two, 9).unwrap();
        assert_eq!(kinds(&rest.events), [EventKind::ServerDown]);
        assert_eq!(rest.next, 4);
        let last = store.events().last_of(&two).unwrap();
        assert_eq!(last, Some(EventKind::ServerDown));
    }

    #[test]
    fn only_a_player_who_shows_itself_is_named_in_public() {
        let mut store = Store::open_in_memory().unwrap();
        let show = |profile, off_boards| Shows {
            profile,
            off_boards,
            ..Shows::default()
        };
        let players = [
            ("ZqOpen", show(true, false)),
            ("ZqPrivate", show(false, false)),
            ("ZqOff", show(true, true)),
            ("ZqBanned", show(true, false)),
            ("ZqLeaving", show(true, false)),
            ("ZqErased", show(true, false)),
        ];
        let accounts = players.map(|(name, shows)| {
            let account = sign_up(&mut store, name, false);
            store.visibility().choose(account, shows).unwrap();
            let details = json!({ "item": "zq" });
            let mut events = store.events();
            events
                .record(EventKind::RareDrop, Some(account), &details)
                .unwrap();
            events
                .record(EventKind::CheatSignal, Some(account), &json!({}))
                .unwrap();
            account
        });
        let admin = Actor::Admin { uid: 1000, pid: 1 };
        let ban = sanction(SanctionKind::Ban);
        store
            .moderation()
            .sanction(admin, accounts[3], &ban)
            .unwrap();
        store.ask_erasure(accounts[4], ts::now()).unwrap();
        store.erase_account(admin, accounts[5]).unwrap();
        (store.events())
            .record(EventKind::ServerUp, None, &json!({}))
            .unwrap();
        let public = [EventKind::RareDrop, EventKind::ServerUp];
        let seen = store.events().shown_after(0, &public, 99).unwrap();
        assert_eq!(kinds(&seen.events), public);
        assert_eq!(seen.events[0].account, Some(accounts[0]));
        assert_eq!(seen.next, seen.newest);
    }

    #[test]
    fn a_load_test_is_no_event() {
        let mut store = Store::open_in_memory().unwrap();
        let account = store.bench_accounts(1).unwrap()[0];
        for kind in [EventKind::RareDrop, EventKind::CheatSignal] {
            let mut events = store.events();
            events.record(kind, Some(account), &json!({})).unwrap();
        }
        let all = store.events().after(0, EventKind::ALL, 9).unwrap();
        assert_eq!(all.events, []);
    }

    #[test]
    fn events_are_kept_as_long_as_their_kind() {
        let mut store = Store::open_in_memory().unwrap();
        let one = sign_up(&mut store, "ZqOne", false);
        let mut events = store.events();
        events
            .record(EventKind::ServerUp, None, &json!({}))
            .unwrap();
        let later = |days| ts::now() + Duration::days(days);
        assert_eq!(events.prune(later(29)).unwrap(), 0);
        assert_eq!(events.prune(later(31)).unwrap(), 1);
        assert_eq!(kinds(&events.of(one, 9).unwrap()), [EventKind::SignUp]);
        assert_eq!(events.prune(later(366)).unwrap(), 1);
        let left = events.after(0, EventKind::ALL, 9).unwrap();
        assert_eq!((left.events.len(), left.newest), (0, 2));
    }
}
