//! All that is known of one player, by time, out of the tables that each keep a part of it.

use rusqlite::{Row, params};
use time::OffsetDateTime;

use crate::Store;
use crate::appeals::{self, AppealRow};
use crate::audit::{self, AuditEntry};
use crate::auth::{self, TicketRow};
use crate::error::Result;
use crate::events::{self, Event, EventKind};
use crate::ids::AccountId;
use crate::moderation::{self, NoteRow, ReportRow, SanctionRow};
use crate::trades::{self, TradeEntry};
use crate::ts::Ts;

text_enum! {
    /// Where a [`Moment`] is from.
    pub enum MomentKind("timeline kind") {
        /// A ban, mute, trade block or kick.
        Sanction => "sanction",
        Note => "note",
        /// A spam report of the player, or by it.
        Report => "report",
        /// What the audit log says an admin or trvd did to the account.
        Action => "action",
        Trade => "trade",
        /// What it wrote about a ban, and the reply.
        Appeal => "appeal",
        /// A rare drop, a won contest or a signal of cheating.
        Event => "event",
        /// A login ticket, with the address it was made from.
        SignIn => "sign_in",
        /// What the player did with its own account's security.
        Security => "security",
    }
}

impl MomentKind {
    /// Those that show nothing of how the player signs in.
    pub const OPEN: [Self; 7] = [
        Self::Sanction,
        Self::Note,
        Self::Report,
        Self::Action,
        Self::Trade,
        Self::Appeal,
        Self::Event,
    ];
    /// Those that do.
    pub const SIGN_INS: [Self; 2] = [Self::SignIn, Self::Security];
}

/// The audit rows that a moment of another kind tells already.
const TOLD: &str = "'account.ban', 'account.mute', 'account.trade_block', 'session.kick', 'account.note', \
                    'chat.report_spam', 'trade.done', 'appeals.answer'";

/// Something in a player's timeline.
#[derive(Clone, Debug, PartialEq)]
pub enum Moment {
    Sanction(SanctionRow),
    Note(NoteRow),
    Report(ReportRow),
    Action(AuditEntry),
    Trade(TradeEntry),
    Appeal(AppealRow),
    Event(Event),
    SignIn(TicketRow),
}

impl Moment {
    /// When it was.
    #[must_use]
    pub fn at(&self) -> OffsetDateTime {
        match self {
            Self::Sanction(row) => row.created_at,
            Self::Note(row) => row.created_at,
            Self::Report(row) => row.created_at,
            Self::Action(row) => row.ts,
            Self::Trade(row) => row.at,
            Self::Appeal(row) => row.created_at,
            Self::Event(row) => row.at,
            Self::SignIn(row) => row.issued_at,
        }
    }
}

fn own_security(kind: EventKind) -> bool {
    kind.is_own()
        && !matches!(
            kind,
            EventKind::Banned | EventKind::Muted | EventKind::TradeBlocked
        )
}

const fn open_event(kind: EventKind) -> bool {
    matches!(
        kind,
        EventKind::RareDrop | EventKind::ContestWon | EventKind::CheatSignal
    )
}

impl Store {
    /// The last `limit` moments of `account` before `before` of `kinds`, the newest first; and where to read on from,
    /// `None` at the first of them.
    pub fn timeline(
        &mut self,
        account: AccountId,
        kinds: &[MomentKind],
        before: OffsetDateTime,
        limit: usize,
    ) -> Result<(Vec<Moment>, Option<OffsetDateTime>)> {
        let mut found = Vec::new();
        for kind in kinds {
            found.append(&mut self.moments(account, *kind, before, limit.saturating_add(1))?);
        }
        found.sort_by_key(|moment| std::cmp::Reverse(moment.at()));
        let Some(first_out) = found.get(limit).map(Moment::at) else {
            return Ok((found, None));
        };
        // Those of one instant stay on one page.
        let next = if found[0].at() == first_out {
            found.retain(|moment| moment.at() == first_out);
            first_out
        } else {
            found.retain(|moment| moment.at() > first_out);
            first_out + time::Duration::MICROSECOND
        };
        Ok((found, Some(next)))
    }

    fn moments(
        &self,
        account: AccountId,
        kind: MomentKind,
        before: OffsetDateTime,
        limit: usize,
    ) -> Result<Vec<Moment>> {
        let of_account = |columns: &str, table: &str, at: &str| {
            format!(
                "SELECT {columns} FROM {table} WHERE account_id = ?1 AND {at} < ?2 ORDER BY {at} DESC LIMIT ?3"
            )
        };
        let events = |keep: fn(EventKind) -> bool| {
            let kinds: Vec<String> = (EventKind::ALL.iter().filter(|kind| keep(**kind)))
                .map(|kind| format!("'{kind}'"))
                .collect();
            let columns = events::EVENT_COLUMNS;
            let kinds = kinds.join(", ");
            format!(
                "SELECT {columns} FROM events WHERE account_id = ?1 AND at < ?2 AND kind IN ({kinds})
                 ORDER BY at DESC LIMIT ?3"
            )
        };
        let event = |row: &Row<'_>| events::event_from_row(row).map(Moment::Event);
        match kind {
            MomentKind::Sanction => self.read_moments(
                &of_account(moderation::SANCTION_COLUMNS, "sanctions", "created_at"),
                (account, before, limit),
                |row| moderation::sanction_from_row(row).map(Moment::Sanction),
            ),
            MomentKind::Note => self.read_moments(
                &of_account(moderation::NOTE_COLUMNS, "account_notes", "created_at"),
                (account, before, limit),
                |row| moderation::note_from_row(row).map(Moment::Note),
            ),
            MomentKind::Report => self.read_moments(
                &format!(
                    "SELECT {} FROM spam_reports WHERE (reported_id = ?1 OR reporter_id = ?1) AND created_at < ?2
                     ORDER BY created_at DESC LIMIT ?3",
                    moderation::REPORT_COLUMNS
                ),
                (account, before, limit),
                |row| moderation::report_from_row(row).map(Moment::Report),
            ),
            MomentKind::Action => self.read_moments(
                &format!(
                    "SELECT {} WHERE l.target = 'account:' || ?1 AND l.ts < ?2 AND l.action NOT IN ({TOLD})
                     ORDER BY l.ts DESC LIMIT ?3",
                    audit::ENTRIES
                ),
                (account, before, limit),
                |row| audit::entry_from_row(row).map(Moment::Action),
            ),
            MomentKind::Trade => self.read_moments(
                &format!(
                    "SELECT {} FROM trade_log WHERE (account_a = ?1 OR account_b = ?1) AND at < ?2
                     ORDER BY at DESC LIMIT ?3",
                    trades::ENTRY_COLUMNS
                ),
                (account, before, limit),
                |row| trades::entry_from_row(row).map(Moment::Trade),
            ),
            MomentKind::Appeal => self.read_moments(
                &of_account(appeals::APPEAL_COLUMNS, "appeals", "created_at"),
                (account, before, limit),
                |row| appeals::appeal_from_row(row).map(Moment::Appeal),
            ),
            MomentKind::SignIn => self.read_moments(
                &of_account(auth::TICKET_COLUMNS, "auth_tickets", "issued_at"),
                (account, before, limit),
                |row| auth::ticket_from_row(row).map(Moment::SignIn),
            ),
            MomentKind::Event => {
                self.read_moments(&events(open_event), (account, before, limit), event)
            }
            MomentKind::Security => {
                self.read_moments(&events(own_security), (account, before, limit), event)
            }
        }
    }

    fn read_moments(
        &self,
        sql: &str,
        (account, before, limit): (AccountId, OffsetDateTime, usize),
        read: impl FnMut(&Row<'_>) -> rusqlite::Result<Moment>,
    ) -> Result<Vec<Moment>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut statement = self.conn.prepare_cached(sql)?;
        let rows = statement.query_map(params![account, Ts(before), limit], read)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{Actor, NewSanction, SanctionKind};

    #[test]
    fn a_timeline_tells_each_thing_once_page_by_page() {
        let mut store = Store::open_in_memory().unwrap();
        let actor = Actor::server();
        let mut made = |id| store.accounts().allow(actor, id, None).unwrap().id;
        let (player, other) = (made("zq1"), made("zq2"));
        let new = NewSanction {
            kind: SanctionKind::Ban,
            channel: None,
            reason: "zq",
            ends_at: None,
            told: None,
        };
        store.moderation().sanction(actor, player, &new).unwrap();
        store
            .moderation()
            .lift(actor, player, SanctionKind::Ban)
            .unwrap();
        store
            .moderation()
            .note(actor, player, "uid 1", "zq note")
            .unwrap();
        store.moderation().report(actor, other, player).unwrap();
        store.moderation().report(actor, player, other).unwrap();
        let details = json!({});
        for kind in [EventKind::RareDrop, EventKind::NewDevice] {
            store.events().record(kind, Some(player), &details).unwrap();
        }
        let end = OffsetDateTime::now_utc() + time::Duration::MINUTE;
        let what = |moments: &[Moment]| -> Vec<String> {
            let named = moments.iter().map(|moment| match moment {
                Moment::Action(row) => row.action.clone(),
                Moment::Event(event) => event.kind.to_string(),
                Moment::Report(report) if report.reported == player => "reported".to_owned(),
                Moment::Report(_) => "reports".to_owned(),
                Moment::Note(_) => "note".to_owned(),
                Moment::Sanction(_) => "ban".to_owned(),
                Moment::Trade(_) | Moment::Appeal(_) | Moment::SignIn(_) => "other".to_owned(),
            });
            named.collect()
        };
        let (all, next) = store.timeline(player, &MomentKind::OPEN, end, 50).unwrap();
        let expected = [
            "rare_drop",
            "reports",
            "reported",
            "note",
            "account.unban",
            "ban",
            "account.allow",
        ];
        assert_eq!(
            (what(&all), next),
            (expected.map(str::to_owned).to_vec(), None)
        );

        let mut pages = Vec::new();
        let mut before = Some(end);
        while let Some(at) = before {
            let (page, next) = store.timeline(player, &MomentKind::OPEN, at, 2).unwrap();
            assert!(!page.is_empty() && page.len() <= 2);
            pages.extend(page);
            before = next;
        }
        assert_eq!(pages, all);

        let (own, _) = store
            .timeline(player, &MomentKind::SIGN_INS, end, 50)
            .unwrap();
        assert_eq!(what(&own), ["new_device"]);
    }
}
