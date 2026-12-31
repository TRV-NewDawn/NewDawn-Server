//! New Dawn's own damage meter: a client that shows it asks, and is told of its player's fights.

use std::fmt::Write as _;

use libretrv_codec::{RawField, RawMessage};
use libretrv_world::DamageBoard;

/// `{0: 1}`: the meter is open.
pub const DAMAGE_REQUEST: u32 = 0x0FA1_FF0E;

/// `{0: the kind of the fight, 1: its milliseconds, 2: a line per player, 3: the group's best second,
/// 4: the target's entity id, or 0}`. A line is the damage, the name, the class or -1, the damage of the last
/// second, that of the best second and that of each of the last 60 seconds, with tabs between them.
pub const DAMAGE_REPORT: u32 = 0x0FA1_FF0F;

/// Whether `message`, a [`DAMAGE_REQUEST`], is of the version this server speaks.
#[must_use]
pub fn damage_request(message: &RawMessage) -> bool {
    message.field(0).and_then(|field| field.value.as_int()) == Some(1)
}

/// `board` as told, each class by its client number, `class`.
#[must_use]
pub fn damage_report(
    board: &DamageBoard,
    class: impl Fn(libretrv_world::ClassId) -> Option<i64>,
) -> RawMessage {
    let mut lines = String::new();
    for row in &board.rows {
        let name: String = (row.name.chars().filter(|c| !c.is_control()))
            .take(32)
            .collect();
        let class = row.class.and_then(&class).unwrap_or(-1);
        let past: Vec<String> = row.seconds.iter().map(u64::to_string).collect();
        let (total, live, peak, past) = (row.total, row.live, row.peak, past.join(","));
        let _ = writeln!(lines, "{total}\t{name}\t{class}\t{live}\t{peak}\t{past}");
    }
    RawMessage {
        type_id: DAMAGE_REPORT,
        fields: vec![
            RawField::int(0, board.kind as i64),
            RawField::int(
                1,
                i64::try_from(board.elapsed_ms)
                    .unwrap_or(i64::MAX)
                    .min(i32::MAX.into()),
            ),
            RawField::text(2, &lines),
            RawField::text(3, &board.peak.to_string()),
            RawField::text(4, &board.target.to_string()),
        ],
    }
}
