//! The queue for a match on the wire.

use libretrv_codec::RawMessage;
use libretrv_entity::{Delta, UpdateBuilder, Val};
use tracing::error;

use super::delves::queue::{QUEUE_FLAGS, notice};
use super::entity_update;

/// In the queue.
pub const QUEUED: &str = "$Matchmaker_PvP_Queued";
/// Out of it.
pub const REMOVED: &str = "$Matchmaker_PvP_RemovedFromQueue";

/// The queue flags' match flag.
const PVP_QUEUED: u64 = 0;

/// The own entity `own`'s match flag now `queued`.
#[must_use]
pub fn flag(own: u64, queued: bool) -> Option<RawMessage> {
    let built = Delta::new(QUEUE_FLAGS).and_then(|mut flags| {
        flags.set(PVP_QUEUED, Val::Bool(queued))?;
        let mut run = UpdateBuilder::new();
        run.push_delta(&flags);
        Ok(entity_update(own, &[run.bytes()]))
    });
    built
        .inspect_err(|error| error!(%error, "a match queue's flag could not be built"))
        .ok()
}

/// What the player of `own` is told when it goes in, or out.
#[must_use]
pub fn turned(own: u64, queued: bool) -> Vec<RawMessage> {
    let key = if queued { QUEUED } else { REMOVED };
    flag(own, queued).into_iter().chain([notice(key)]).collect()
}
