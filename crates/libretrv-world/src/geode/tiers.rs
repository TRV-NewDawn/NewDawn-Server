//! The tier of each place of a cave: by room slot, 64 blocks a side, and past the rooms by
//! the tier planes of the path ahead there (the airlocks' faces: the tier changes past the face).

use std::collections::BTreeMap;

use super::ground::walk;
use crate::delves::ground::templates::Face;
use crate::instance::Instance;

/// A room slot's edge, in blocks (the kits' 64^3 frame).
pub const SLOT_EDGE: i32 = 64;

/// The tier of each room slot of a cave.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CaveTiers {
    /// Each room slot's tier, by slot (block position / [`SLOT_EDGE`], floored).
    slots: BTreeMap<[i32; 3], u8>,
    /// The entrance's slot.
    entrance: [i32; 3],
    /// How many slots ahead of the entrance each tier from 2 begins, by the path's heading.
    planes: Vec<(Face, Vec<i32>)>,
}

impl CaveTiers {
    /// Tiers set by slot, for a test.
    #[must_use]
    pub fn fixed(slots: BTreeMap<[i32; 3], u8>) -> Self {
        Self {
            slots,
            ..Self::default()
        }
    }

    /// The rooms' tiers `slots`, the entrance's slot and how far ahead of it each tier from 2
    /// begins by heading, `planes`.
    #[must_use]
    pub fn new(
        slots: BTreeMap<[i32; 3], u8>,
        entrance: [i32; 3],
        planes: Vec<(Face, Vec<i32>)>,
    ) -> Self {
        Self {
            slots,
            entrance,
            planes,
        }
    }

    /// The tier at `p`: its room's, else by the tier planes, else 1.
    #[must_use]
    pub fn tier_of(&self, p: [f32; 3]) -> u8 {
        let slot = p.map(|v| (v.floor() as i32).div_euclid(SLOT_EDGE));
        self.slot_tier(slot)
    }

    /// The tier of slot `slot`.
    #[must_use]
    pub fn slot_tier(&self, slot: [i32; 3]) -> u8 {
        self.slots.get(&slot).copied().unwrap_or_else(|| {
            let past = (self.planes.iter())
                .map(|(heading, planes)| {
                    let [ahead, _] = walk::ahead_and_beside(self.entrance, slot, *heading);
                    (
                        ahead,
                        planes.iter().filter(|&&plane| plane <= ahead).count(),
                    )
                })
                .max_by_key(|&(ahead, _)| ahead)
                .map_or(0, |(_, past)| past);
            u8::try_from(past + 1).unwrap_or(u8::MAX)
        })
    }

    /// The rooms' tiers by slot.
    #[must_use]
    pub fn slots(&self) -> &BTreeMap<[i32; 3], u8> {
        &self.slots
    }
}

/// The tier at `p` of `instance`'s cave; `None` outside a cave's world.
#[must_use]
pub fn tier_at(instance: &Instance, p: [f32; 3]) -> Option<u8> {
    instance.geode.as_ref().map(|cave| cave.tiers.tier_of(p))
}
