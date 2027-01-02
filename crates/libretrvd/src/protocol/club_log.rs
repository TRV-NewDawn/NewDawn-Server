//! New Dawn's own whole club log: a club's record carries the newest entries alone.

use std::fmt::Write as _;

use libretrv_codec::{RawField, RawMessage};
use libretrv_store::AccountId;
use libretrv_world::clubs::{Club, ClubId};

/// `{0: 1, 1: the club, 2: 1 for the developers' marks}`: a member looks at its club's log.
pub const CLUB_LOG_REQUEST: u32 = 0x0FA1_FF10;

/// `{0: the club, 1: the parts after this one, 2: a line per entry, 3: the numbers of what
/// developers did}`, the newest first. A line is the entry's number, type, FILETIME, actor, target,
/// count, detail, both accounts' names (empty for none) and text, with tabs between them. The
/// numbers have spaces between them, and only who asked for them gets them: older clients take a
/// field they don't know for damage.
pub const CLUB_LOG: u32 = 0x0FA1_FF11;

/// The entries of a part.
const PART: usize = 400;

/// The club whose log `message`, a [`CLUB_LOG_REQUEST`], asks for, if it is of the version this
/// server speaks, and whether it asks for the developers' marks.
#[must_use]
pub fn club_log_request(message: &RawMessage) -> Option<(ClubId, bool)> {
    let int = |number| message.field(number)?.value.as_int();
    if int(0) != Some(1) {
        return None;
    }
    let club = i64::try_from(int(1)?).ok().map(ClubId)?;
    Some((club, int(2) == Some(1)))
}

/// `club`'s whole log, in parts, with what developers did marked if `marks`.
#[must_use]
pub fn club_log(club: &Club, marks: bool) -> Vec<RawMessage> {
    let plain = |text: &str| text.replace(char::is_control, " ");
    let name = |account: i64| {
        if account == 0 {
            return String::new();
        }
        let id = AccountId(account);
        let member = club.members.get(&id).map(|member| &member.name);
        let name = member.or_else(|| club.log.names.get(&id));
        plain(&super::account_name(
            name.and_then(|name| name.as_deref()),
            account,
        ))
    };
    let entries: Vec<_> = club.log.entries.iter().rev().collect();
    let parts = entries.chunks(PART);
    let count = parts.len();
    parts
        .enumerate()
        .map(|(at, part)| {
            let mut lines = String::new();
            for (number, entry) in part {
                let _ = writeln!(
                    lines,
                    "{number}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    entry.kind,
                    super::clubs::filetime(entry.at_ms),
                    entry.actor,
                    entry.target,
                    entry.count,
                    entry.detail,
                    name(entry.actor),
                    name(entry.target),
                    plain(&entry.text),
                );
            }
            let left = i64::try_from(count - 1 - at).unwrap_or(0);
            let mut fields = vec![
                RawField::int(0, club.id.0),
                RawField::int(1, left),
                RawField::text(2, &lines),
            ];
            if marks {
                let devs = part.iter().filter(|(_, entry)| entry.dev);
                let devs: Vec<_> = devs.map(|(number, _)| number.to_string()).collect();
                fields.push(RawField::text(3, &devs.join(" ")));
            }
            RawMessage {
                type_id: CLUB_LOG,
                fields,
            }
        })
        .collect()
}
