//! The Medieval Highlands' cave band: a single void whose floor is flat at y 72 to 75. Its roof
//! stays some 10 blocks under the surface, and whole regions lack it.

use serde::Deserialize;

use super::octaves;
use crate::adventure::shapes::{Band, BandKind, ComposeAt, Layers};
use crate::worldgen::{mix, smoothstep, value_noise};

/// The salts of its noises.
const REGION: u64 = 0x41_6000_0002;
const FOOTPRINT: u64 = 0x41_6000_0003;
const JITTER: u64 = 0x41_6000_0004;
const FLOOR: u64 = 0x41_6000_0005;

/// The height of the ground the captures' band was measured under, its middling tops'.
const TYPICAL: f64 = 108.0;

/// The cave band: a void from an absolute floor to a roof under the surface,
/// where regions hold caves and a fine noise carves their chambers.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Caves {
    /// The regions: a noise eased in from `level` over `rise`, its octaves' sum over their
    /// weights'.
    region: Noise,
    /// The chambers: carved `e` 0 to 1 over `edge` where the noise passes `cut` times how far the
    /// column lies outside a region.
    footprint: Footprint,
    /// The first air: `round(y + rise * (1 - e)^2 + jitter[0] * v(jitter[1]))`, a chamber's rim
    /// higher than its middle.
    floor: Floor,
    roof: Roof,
    /// No cave within `clear[0]` blocks of the spawn, easing in over `clear[1]` more (as
    /// the legacy caves keep off the plateau).
    clear: [f64; 2],
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Noise {
    octaves: Vec<[f64; 2]>,
    level: f64,
    rise: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Footprint {
    octaves: Vec<[f64; 2]>,
    cut: f64,
    edge: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Floor {
    y: f64,
    rise: f64,
    jitter: [f64; 2],
}

/// The last air: `min(h - cover, y + min(most, lift * max(0, h - from)))`, lowered by
/// `round(pinch * (1 - e))` toward a chamber's rim, moved by `round(jitter[0] * v(jitter[1]))`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Roof {
    y: f64,
    from: f64,
    lift: f64,
    most: f64,
    pinch: f64,
    cover: f64,
    jitter: [f64; 2],
}

/// `octaves` of `seed`'s value noise over the sum of their weights: -1 to 1.
fn normalised(seed: u64, list: &[[f64; 2]], x: f64, z: f64) -> f64 {
    let total: f64 = list.iter().map(|[weight, _]| weight).sum();
    octaves(seed, list, x, z) / total
}

impl Caves {
    /// The cave band's first and last air under the block column `(x, z)`, its surface at
    /// `height` and `away` blocks from the spawn, where it has one.
    fn void(&self, seed: u64, x: i32, z: i32, height: i32, away: f64) -> Option<(i32, i32)> {
        let roof = &self.roof;
        // The roof at its highest and the floor at its lowest: no air under lower ground.
        if f64::from(height) - roof.cover + roof.jitter[0] < self.floor.y + 1.0 {
            return None;
        }
        let clear = smoothstep((away - self.clear[0]) / self.clear[1]);
        if clear <= 0.0 {
            return None;
        }
        let (fx, fz) = (f64::from(x), f64::from(z));
        let region = normalised(mix(seed ^ REGION), &self.region.octaves, fx, fz);
        let active = clear * smoothstep((region - self.region.level) / self.region.rise);
        let foot = &self.footprint;
        let chamber = normalised(mix(seed ^ FOOTPRINT), &foot.octaves, fx, fz);
        let e = ((chamber - foot.cut * (1.0 - active)) / foot.edge).clamp(0.0, 1.0);
        if e <= 0.0 {
            return None;
        }
        let rim = 1.0 - e;
        let noise = |salt: u64, wave: f64| value_noise(mix(seed ^ salt), 0, fx, fz, wave);
        let floor = &self.floor;
        let low =
            floor.y + floor.rise * rim * rim + floor.jitter[0] * noise(FLOOR, floor.jitter[1]);
        let lift = (roof.lift * (f64::from(height) - roof.from).max(0.0)).min(roof.most);
        let high = (f64::from(height) - roof.cover).min(roof.y + lift).round()
            - (roof.pinch * rim).round()
            + (roof.jitter[0] * noise(JITTER, roof.jitter[1])).round();
        // Within the column's height: the conversions are exact.
        let (low, high) = (low.round() as i32, high as i32);
        (high > low).then_some((low, high))
    }

    /// Opens the band of `seed` in `layers`, the column `at`'s, none where floors clear the ground.
    pub(super) fn open(&self, seed: u64, at: &ComposeAt<'_, '_>, layers: &mut Layers) {
        if at.cleared {
            return;
        }
        let (x, z) = (at.x, at.z);
        let [sx, sz] = at.ctx().spawn();
        let (dx, dz) = (f64::from(x) + 0.5 - sx, f64::from(z) + 0.5 - sz);
        let sunk = at.ctx().sunk(x, z, TYPICAL);
        if let Some((low, high)) =
            self.void(seed, x, z, at.height - sunk, (dx * dx + dz * dz).sqrt())
            && let (Ok(low), Ok(high)) = (u8::try_from(low + sunk), u8::try_from(high + sunk))
        {
            layers.push_band(Band {
                low,
                high,
                kind: BandKind::Air,
            });
        }
    }
}
