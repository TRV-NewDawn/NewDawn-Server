//! Fits the Cursed Skylands' land to the kits that stand on it (before pipeline stage 4): it comes
//! to a kit's floor as a slope and no cut or step is left around its box, and ragged rock hangs
//! where a kit reaches under its island or out over the void, as under the Sundered Uplands'
//! plates.

use std::sync::Arc;

use libretrv_content::kiwi::Cell;

use super::SkyGround;
use crate::adventure::AdventureGround;
use crate::adventure::dungeons::eased;
use crate::adventure::shapes::toolbox::relief::Swell;
use crate::dungeons::PlacedDungeon;
use crate::worldgen::mix;

/// The fewest and the most blocks over which the land comes to a kit's floor, and how many for each
/// block of the largest step around it.
const RAMP: [i32; 2] = [8, 22];
const RAMP_A_STEP: f64 = 1.6;

/// The farthest over or under a kit's floor the top of an island lies that it stands on: another
/// keeps its own shape.
const SAME_ISLAND: i32 = 22;

/// How deep the land's soil goes under its top cell where it is made anew, in blocks.
const SOIL: i32 = 3;

/// The ramp of a kit whose floor lies at most `step` blocks over or under the land around it.
pub(in crate::adventure) fn ramp_of(step: i32) -> i32 {
    let [least, most] = RAMP;
    // A few dozen blocks: the conversion is exact.
    ((f64::from(step) * RAMP_A_STEP).ceil() as i32).clamp(least, most)
}

/// The run of cells of `column`, rising, whose top lies nearest the height `floor` and within
/// [`SAME_ISLAND`] of it: its lowest height and its highest.
fn island_at(column: &[(i32, Cell)], floor: i32) -> Option<[i32; 2]> {
    let mut runs: Vec<[i32; 2]> = Vec::new();
    for &(y, _) in column {
        match runs.last_mut() {
            Some([_, high]) if *high + 1 == y => *high = y,
            _ => runs.push([y, y]),
        }
    }
    runs.into_iter()
        .filter(|[_, high]| (high - floor).abs() <= SAME_ISLAND)
        .min_by_key(|[_, high]| ((high - floor).abs(), -high))
}

impl AdventureGround {
    /// The kits on the Skylands' land whose ramps may reach the block column `(x, z)`; none on a
    /// lot or a spawn pad, which shape their own ground.
    fn kits_about(&self, x: i32, z: i32) -> Vec<Arc<PlacedDungeon>> {
        if self.dungeons.is_empty() {
            return Vec::new();
        }
        let mut kits = self.dungeons_covering(x, z, RAMP[1]);
        kits.retain(|kit| !kit.in_air());
        if kits.is_empty() || self.lot_of(x, z).is_some() || self.shrine_floor(x, z).is_some() {
            return Vec::new();
        }
        kits
    }

    /// The natural cells and ore of the Skylands' block column `(x, z)`, rising, as the kits around
    /// it leave them.
    pub(in crate::adventure) fn fitted(&self, sky: &SkyGround, x: i32, z: i32) -> Vec<(i32, Cell)> {
        let natural = sky.natural(x, z);
        let kits = self.kits_about(x, z);
        let Some(nearest) = (kits.iter()).min_by_key(|kit| (kit.reach(x, z), kit.origin)) else {
            return natural;
        };
        let (reach, floor) = (nearest.reach(x, z), nearest.floor());
        let land = sky.land();
        let Some(ground) = land.ground_at(x, z) else {
            return natural;
        };
        let cells = land.cells(ground);
        let bare = land.column(x, z);
        let island = island_at(&bare, floor);
        let at = [f64::from(x), f64::from(z)];
        let noise = |salt: u64, wave: f64| {
            Swell { wave, octaves: 2 }.at(mix(land.seed() ^ 0x0F17_0000 ^ salt), at[0], at[1])
        };
        // The rock around the rooms under it, as a plate of the Uplands has.
        let root = (kits.iter())
            .filter_map(|kit| self.ragged_root(kit, x, z))
            .min();
        // A rim of a few blocks around it, here wide and there none. A few blocks each: the
        // conversions are exact.
        let rim = (3.0 + 4.5 * noise(1, 13.0)).round().clamp(0.0, 7.0) as i32;
        let by_it = reach <= rim;
        if island.is_none() && !by_it && root.is_none() {
            return natural;
        }
        let eases = kits
            .iter()
            .map(|kit| (kit.reach(x, z), kit.ramp(), kit.floor()));
        let mut top = match island {
            Some([_, high]) => eased(high, eases).0,
            // Out over the void the rim sinks away from the floor.
            None => floor - reach.clamp(0, 8) / 2,
        };
        for kit in kits.iter().filter(|kit| kit.has_foot()) {
            if let Some(roof) = kit.roof(x, z) {
                top = top.min(roof);
            }
            if let Some(flank) = self.pit_flank(kit, x, z) {
                top = top.min(flank);
            }
            if let Some(cover) = kit.cover(x, z) {
                top = top.max(cover);
            }
        }
        // Lumps under it, less towards the rim's edge.
        let lumps = 3.0 + 4.0 * (1.0 + noise(2, 9.0)) + 5.0 * noise(3, 5.0).max(0.0);
        let share = 1.0 - f64::from(reach.clamp(0, rim + 1)) / f64::from(rim + 1);
        let crust = by_it.then(|| top - (1.0 + lumps * share).round() as i32);
        let low = island.map(|[low, _]| low);
        let Some(bottom) = [low, crust, root].into_iter().flatten().min() else {
            return natural;
        };
        let bottom = bottom.clamp(1, top.max(1));
        if island == Some([bottom, top]) {
            return natural;
        }
        let old = island.map_or(i32::MIN, |[_, high]| high);
        let surface = (bare.iter().find(|(y, _)| *y == old)).map_or(cells.grass, |&(_, cell)| cell);
        // What the land keeps: the other islands' cells, and its own rock.
        let kept = |y: i32| {
            natural
                .iter()
                .find(|(own, _)| *own == y)
                .map(|&(_, cell)| cell)
        };
        let span = bottom..=top;
        // Ore stands on a top a few blocks high, and goes with it.
        let gone = |y: i32| island.is_some_and(|[low, high]| (low..=high + 8).contains(&y));
        let mut made: Vec<(i32, Cell)> = (natural.iter())
            .filter(|(y, _)| !span.contains(y) && !gone(*y))
            .copied()
            .collect();
        made.extend(span.map(|y| {
            let cell = if y == top {
                surface
            } else if y >= top - SOIL {
                cells.dirt
            } else {
                // No grass under the ground.
                kept(y)
                    .filter(|&cell| cell != cells.grass && cell != cells.dirt)
                    .unwrap_or(cells.stone)
            };
            (y, cell)
        }));
        made.sort_unstable_by_key(|(y, _)| *y);
        made
    }

    /// The top of the Skylands' natural ground in the block column `(x, z)` as the kits around it
    /// leave it, and whether it is its biome's grass or dirt.
    pub(crate) fn fitted_top(&self, sky: &SkyGround, x: i32, z: i32) -> Option<(i32, bool)> {
        let land = sky.land();
        if !self.islands() || self.kits_about(x, z).is_empty() {
            return land.natural_top(x, z);
        }
        let cells = land.cells(land.ground_at(x, z)?);
        // Ore stands over it.
        let &(y, top) = (self.fitted(sky, x, z).iter()).rev().find(|(_, cell)| {
            *cell == cells.grass || *cell == cells.dirt || *cell == cells.stone
        })?;
        Some((y, top != cells.stone))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adventure::solid;

    /// The island a kit stands on is the one whose top is nearest its floor; one far over or under
    /// it is none of its.
    #[test]
    fn a_kit_shapes_its_own_island() {
        let column: Vec<(i32, Cell)> = (60..=70)
            .chain(100..=110)
            .map(|y| (y, solid(3, 0)))
            .collect();
        assert_eq!(island_at(&column, 104), Some([100, 110]));
        assert_eq!(island_at(&column, 75), Some([60, 70]));
        assert_eq!(island_at(&column, 150), None);
        assert_eq!(island_at(&[], 75), None);
    }

    #[test]
    fn steeper_land_gets_a_longer_ramp() {
        assert_eq!([0, 5, 8, 40].map(ramp_of), [8, 8, 13, 22]);
    }
}
