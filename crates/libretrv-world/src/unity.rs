//! The Unity shrines: lone shrines in quiet lands with no mob, which reward players who come to
//! them together. Their quest is the install's `quest_crowd3`, whose line is "Gather {0} Trovians
//! at this location." (`$Quest_CrowdDescription`); its Tiny Quest (`tq_crowd3`) says how: "Arrange
//! for 3 allies to stay still in one spot for a few seconds." No capture holds one, so how long,
//! how still and how near are chosen here.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::dungeons::{KitClass, PlacedDungeon};
use crate::events::{Outgoing, SessionId, WorldEvent};
use crate::instance::Instance;

/// How many players it takes (the kit's name, the quest's and its Tiny Quest's).
pub const PLAYERS: usize = 3;

/// The quest's name in the install.
pub const QUEST: &str = "quest_crowd3";

/// How long all of them stand still.
const STANDS: Duration = Duration::from_secs(5);

/// How far a player may shift and still stand still, in blocks: what a breath or a turn moves it.
const STILL: f32 = 0.75;

/// How far around the shrine's own box they may stand, and how far under and over its floor, in
/// blocks.
const AROUND: i32 = 1;
const HEIGHTS: std::ops::RangeInclusive<f32> = -2.0..=10.0;

/// An awake shrine's gathering.
#[derive(Debug, Clone, Default)]
pub(crate) struct Gathering {
    /// The players on it, where each came to stand and when.
    here: BTreeMap<SessionId, ([f32; 3], Instant)>,
    /// The players who were told of it, and how many were on it then.
    told: BTreeMap<SessionId, usize>,
    /// Whether enough of them stood long enough.
    pub(crate) won: bool,
}

impl Gathering {
    /// The gathering of `dungeon`, if it is a Unity shrine.
    pub(crate) fn of(dungeon: &PlacedDungeon) -> Option<Self> {
        (dungeon.class == KitClass::Crowd).then(Self::default)
    }

    /// The players `on` it now, each where it is.
    fn stand(&mut self, on: &BTreeMap<SessionId, [f32; 3]>, now: Instant) {
        self.here.retain(|session, _| on.contains_key(session));
        for (&session, &at) in on {
            let held = self.here.entry(session).or_insert((at, now));
            let moved = (0..3).any(|axis| (held.0[axis] - at[axis]).abs() > STILL);
            if moved {
                *held = (at, now);
            }
        }
        let stands = |since: Instant| now.saturating_duration_since(since) >= STANDS;
        let still = self
            .here
            .values()
            .filter(|&&(_, since)| stands(since))
            .count();
        self.won |= still >= PLAYERS;
    }

    /// Who is to be told how many are on it: each of them when that changes.
    fn tells(&mut self) -> Vec<SessionId> {
        let count = self.here.len();
        let (here, told) = (&self.here, &mut self.told);
        told.retain(|session, _| here.contains_key(session));
        let new = here
            .keys()
            .filter(|session| told.insert(**session, count) != Some(count));
        new.copied().collect()
    }
}

/// Where the reward of the shrine `dungeon` stands: on its quest's spot, else in its middle on its
/// floor.
pub(crate) fn reward_at(dungeon: &PlacedDungeon) -> [f32; 3] {
    let at = crate::dungeon_runs::boss_of(dungeon).unwrap_or_else(|| {
        let ([x0, z0], [x1, z1]) = dungeon.extent();
        [(x0 + x1) / 2, dungeon.floor() + 1, (z0 + z1) / 2]
    });
    crate::dungeon_runs::stand(at)
}

impl Instance {
    /// The gathering on the awake shrine at `origin`, if it is one not cleared.
    pub(crate) fn tick_unity(&mut self, origin: [i32; 3], now: Instant) -> Vec<Outgoing> {
        if self.runs.cleared.contains(&origin) {
            return Vec::new();
        }
        let Some(run) = self.runs.runs.get_mut(&origin) else {
            return Vec::new();
        };
        let (Some(gathering), floor) = (run.gathering.as_mut(), run.dungeon.floor() as f32) else {
            return Vec::new();
        };
        let on = |at: [f32; 3]| {
            let [x, z] = [at[0], at[2]].map(|v| v.floor() as i32);
            run.dungeon.covers(x, z, AROUND) && HEIGHTS.contains(&(at[1] - floor))
        };
        let players = self
            .sim
            .players
            .iter()
            .filter(|(_, player)| player.died_at.is_none());
        let here = players.map(|(&session, player)| (session, player.position.to_array()));
        let here: BTreeMap<SessionId, [f32; 3]> = here.filter(|&(_, at)| on(at)).collect();
        gathering.stand(&here, now);
        let count = here.len();
        (gathering.tells().into_iter())
            .map(|session| {
                Outgoing::new(
                    session,
                    WorldEvent::Gathering {
                        here: count,
                        needed: PLAYERS,
                    },
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_who_stand_still_win() {
        let start = Instant::now();
        let after = |ms: u64| start + Duration::from_millis(ms);
        let at = |xs: &[f32]| -> BTreeMap<SessionId, [f32; 3]> {
            (xs.iter().enumerate())
                .map(|(n, &x)| (SessionId(n as u64), [x, 0.0, 0.0]))
                .collect()
        };
        let mut two = Gathering::default();
        two.stand(&at(&[0.0, 4.0]), after(0));
        two.stand(&at(&[0.0, 4.0]), after(60_000));
        assert!(!two.won, "two are too few");
        let mut three = Gathering::default();
        three.stand(&at(&[0.0, 4.0, 8.0]), after(0));
        // One walks: its time starts anew.
        three.stand(&at(&[0.0, 4.0, 11.0]), after(4_000));
        three.stand(&at(&[0.0, 4.0, 11.0]), after(5_500));
        assert!(!three.won, "one of them walked");
        three.stand(&at(&[0.2, 4.0, 11.0]), after(9_100));
        assert!(three.won);
    }

    #[test]
    fn each_is_told_when_the_count_changes() {
        let now = Instant::now();
        let one: BTreeMap<_, _> = [(SessionId(1), [0.0; 3])].into();
        let both: BTreeMap<_, _> = [(SessionId(1), [0.0; 3]), (SessionId(2), [1.0; 3])].into();
        let mut gathering = Gathering::default();
        gathering.stand(&one, now);
        assert_eq!(gathering.tells(), [SessionId(1)]);
        gathering.stand(&one, now);
        assert!(gathering.tells().is_empty());
        gathering.stand(&both, now);
        assert_eq!(gathering.tells(), [SessionId(1), SessionId(2)]);
    }
}
