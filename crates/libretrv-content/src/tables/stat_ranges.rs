//! The PvP and minigame stat ranges, `prefabs/pvp/data/stats/*_statranges.binfab`: what a
//! `SetStatRescaler` mode does to a player's stats (103-457 `FUN_14072f450`, `FUN_14081cb20`,
//! `FUN_14081d3b0`).

use std::collections::BTreeMap;

use serde::Serialize;

use crate::binfab::{self, Value};
use crate::{Error, Install};

/// Each `SetStatRescaler` mode and its file (the names `FUN_14072f450` swaps by mode).
pub const STAT_RANGE_PATHS: [(i64, &str); 4] = [
    (1, "prefabs/pvp/data/stats/pvp_statranges.binfab"),
    (2, "prefabs/pvp/data/stats/minigame_statranges.binfab"),
    (3, "prefabs/pvp/data/stats/pvp_bloodstone_statranges.binfab"),
    (
        4,
        "prefabs/pvp/data/stats/pvp_battleroyale_statranges.binfab",
    ),
];

/// New Dawn's own rules in the coin games (mode 2), in place of the file's 55 and no limit on jumps:
/// each stat and the value everyone has, MovementSpeed and Jump. The client has the same.
pub const COIN_GAME_STATS: [(usize, f32); 2] = [(8, 50.0), (9, 2.0)];

/// One stat's row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct StatRange {
    pub stat: usize,
    pub floor: f32,
    pub cap: f32,
    /// Where its curve starts and its factor, when its curve runs.
    pub curve: Option<(f32, f32)>,
    /// Whether a value below the curve's start rises to it.
    pub raise: bool,
    /// What the soft cap eases toward; at or below the cap, the cap holds.
    pub limit: f32,
}

impl StatRange {
    /// The row that makes any value of `stat` this one.
    #[must_use]
    pub fn always(stat: usize, value: f32) -> Self {
        Self {
            stat,
            floor: value,
            cap: value,
            ..Self::default()
        }
    }

    /// `v` rescaled (`FUN_14081d3b0`).
    #[must_use]
    pub fn rescale(&self, v: f32) -> f32 {
        let mut v = match self.curve {
            Some((start, _)) if v < start => {
                if self.raise {
                    start
                } else {
                    v
                }
            }
            Some((start, factor)) => (v - start).sqrt() * factor + start,
            None => v,
        };
        v = v.max(self.floor);
        if v > self.cap {
            let room = self.limit - self.cap;
            v = if room > 0.0 {
                self.cap + room * (1.0 - (-(v - self.cap) / room).exp())
            } else {
                self.cap
            };
        }
        v
    }
}

/// Every mode's rows, by mode.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct StatRanges {
    /// Each mode's rows, by stat.
    pub modes: BTreeMap<i64, BTreeMap<usize, StatRange>>,
}

impl StatRanges {
    /// The rows of one file.
    #[must_use]
    pub fn parse(data: &[u8]) -> BTreeMap<usize, StatRange> {
        let doc = binfab::parse_sections(data);
        let rows = doc
            .root()
            .and_then(|root| root.items(0))
            .unwrap_or_default();
        let pair = |row: &binfab::Object<'_>, number| -> Option<[f32; 2]> {
            let items = row.items(number)?;
            Some([items.first()?.as_f32()?, items.get(1)?.as_f32()?])
        };
        let flag = |row: &binfab::Object<'_>, number| {
            row.get(number)
                .and_then(Value::as_varint)
                .is_some_and(|v| v != 0)
        };
        let float = |row: &binfab::Object<'_>, number| {
            row.get(number).and_then(Value::as_f32).unwrap_or_default()
        };
        let row = |row: &binfab::Object<'_>| -> Option<StatRange> {
            let stat = usize::try_from(row.get(0)?.as_zigzag()?).ok()?;
            let [floor, cap] = pair(row, 2)?;
            Some(StatRange {
                stat,
                floor,
                cap,
                curve: flag(row, 6).then(|| (float(row, 4), float(row, 5))),
                raise: flag(row, 7),
                limit: float(row, 8),
            })
        };
        let rows = rows.iter().filter_map(Value::as_object).filter_map(row);
        rows.map(|row| (row.stat, row)).collect()
    }

    /// Reads [`STAT_RANGE_PATHS`]; a file the install lacks leaves its mode out.
    pub fn load(install: &Install) -> Result<Self, Error> {
        let mut modes = BTreeMap::new();
        for (mode, path) in STAT_RANGE_PATHS {
            if install.entry(path).is_some() {
                let mut rows = Self::parse(&install.read(path)?);
                if mode == 2 {
                    let own = COIN_GAME_STATS.map(|(stat, value)| StatRange::always(stat, value));
                    rows.extend(own.map(|row| (row.stat, row)));
                }
                modes.insert(mode, rows);
            }
        }
        Ok(Self { modes })
    }

    /// Mode `mode`'s rows; none for 0 or a mode the install lacks.
    #[must_use]
    pub fn mode(&self, mode: i64) -> Option<&BTreeMap<usize, StatRange>> {
        self.modes.get(&mode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installs_pvp_and_minigame_ranges() {
        let Some(root) = std::env::var_os("TRV_INSTALL") else {
            return;
        };
        let ranges = StatRanges::load(&Install::open(root).unwrap()).unwrap();
        assert_eq!(ranges.modes.len(), 4);
        // PvP's MaxHealth: from 15,000 at 5.8, capped at 40,000 easing to 52,000.
        let health = ranges.mode(1).unwrap()[&2];
        assert_eq!(
            (health.floor, health.cap, health.limit),
            (0.0, 40_000.0, 52_000.0)
        );
        assert_eq!(health.curve, Some((15_000.0, 5.8)));
        assert!(health.raise);
        // In the coin games everyone walks at 50 and jumps twice.
        assert_eq!(ranges.mode(2).unwrap()[&8].rescale(130.0), 50.0);
        assert_eq!(ranges.mode(2).unwrap()[&9].rescale(7.0), 2.0);
        assert_eq!(ranges.mode(2).unwrap()[&9].rescale(1.0), 2.0);
        assert_eq!(ranges.mode(0), None);
    }
}
