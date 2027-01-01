//! The Hollow Dunes: ridged dunes on a shell over a cavern. The cavern's floor is a plain that
//! rises into hills, and its ceiling keeps `gap` over them: where that is higher than the dunes
//! the shell is gone, and the hill lies open to the sky between ragged edges. Toward another
//! land the floor and the ceiling close on each other. Nothing is born in the cavern (seen: 95 of
//! 100 spawn points on the shell, the rest on open hills), so it is no level of its own.

use libretrv_content::kiwi::Cell;
use serde::Deserialize;

use super::{BandKind, Field, Mapped, PoolRow, Pools, band};
use crate::adventure::shapes::toolbox::lattice::Lattice;
use crate::adventure::shapes::toolbox::noise::{Sampler, simplex_sampler};
use crate::adventure::shapes::toolbox::quantiles::Quantiles;
use crate::adventure::shapes::toolbox::worley;
use crate::adventure::shapes::{Build, ComposeAt, Layers, SettleAt, Settled, Shape, ShapeRow};
use crate::worldgen::{mix, smoothstep};

const FLOOR: u64 = 0x7067_0011;
const ROUGH: u64 = 0x7067_0012;
const RIDGES: u64 = 0x7067_0013;
const CONES: u64 = 0x7067_0014;

/// The cavern in a column's `extra`: its floor's `y` in bits 0 to 7, its ceiling's lowest in bits
/// 8 to 15, and that a shell lies over it.
const CAVERN: u32 = 1 << 17;
/// A pool lies at the pools' `y`, and whether the column is in its middle.
const POOL: u32 = 1 << 18;
const MIDDLE: u32 = 1 << 19;

/// The row's `hollow` block.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rules {
    ridges: Ridges,
    floor: Field,
    ceiling: Ceiling,
    cones: Cones,
    /// The value of the earth under a shell.
    under: u32,
    /// How far from another land the cavern closes, in blocks, and the `y` it closes on.
    close: f64,
    closes_at: f64,
}

/// The dunes' ridges stand between the cells of a jittered grid: what they add to the plain, by
/// the quantiles of the distance to the nearest cell's middle.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ridges {
    cell: i32,
    jitter: f64,
    rise: Vec<(f64, f64)>,
}

/// The ceiling: `y`, or `gap` over the floor where that is higher, roughened by up to `rough`.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ceiling {
    y: f64,
    gap: f64,
    rough: f64,
    wave: f32,
}

/// Cones on the floor, and hanging from the ceiling over them, one at most in each square.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cones {
    cell: i32,
    chance: f64,
    /// Their height and their foot's radius, least and most.
    tall: [f64; 2],
    foot: [f64; 2],
}

/// The Hollow Dunes' ground.
#[derive(Debug)]
pub(super) struct Hollow {
    row: &'static ShapeRow,
    plain: Mapped,
    lattice: Lattice,
    rise: Quantiles,
    floor: Mapped,
    ceiling: Ceiling,
    rough: Sampler,
    cones: Cones,
    cone_lattice: Lattice,
    close: f64,
    closes_at: f64,
    pools: Pools,
    pool: PoolRow,
    earth: Cell,
    under: Cell,
}

impl Hollow {
    pub(super) fn new(
        build: &Build,
        rules: Rules,
        plain: Mapped,
        pools: Pools,
        pool: PoolRow,
    ) -> Result<Self, String> {
        let seed = build.seeds.key;
        let lattice = Lattice {
            cell: rules.ridges.cell,
            jitter: rules.ridges.jitter,
            salt: mix(seed ^ RIDGES),
        };
        let nearest = |a: f32, b: f32| worley::cells(&lattice, a.into(), b.into()).f1 as f32;
        let rise = Quantiles::of(nearest, rules.ridges.rise)?;
        let earth = build.biome.ground.surface;
        Ok(Self {
            row: build.row,
            plain,
            lattice,
            rise,
            floor: rules.floor.over(seed, FLOOR)?,
            ceiling: rules.ceiling,
            rough: simplex_sampler(1, rules.ceiling.wave, -1.0, 1.0)
                .offset(super::offset(seed, ROUGH)),
            cones: rules.cones,
            cone_lattice: Lattice {
                cell: rules.cones.cell,
                jitter: 1.0,
                salt: mix(seed ^ CONES),
            },
            close: rules.close,
            closes_at: rules.closes_at,
            pools,
            pool,
            earth,
            under: Cell {
                data: rules.under,
                ..earth
            },
        })
    }

    /// How tall the cone over the block column `(x, z)` stands there, 0 for none.
    fn cone(&self, x: i32, z: i32) -> f64 {
        let cones = &self.cones;
        // A few blocks: the conversion is exact.
        let reach = cones.foot[1].ceil() as i32;
        let between = |[low, high]: [f64; 2], draw: f64| low + (high - low) * draw;
        (self.cone_lattice.cells_near(x, z, reach))
            .filter(|&at| self.cone_lattice.draw(at, 2) < cones.chance)
            .map(|at| {
                let [px, pz] = self.cone_lattice.point(at);
                let (dx, dz) = (f64::from(x) + 0.5 - px, f64::from(z) + 0.5 - pz);
                let foot = between(cones.foot, self.cone_lattice.draw(at, 3));
                let tall = between(cones.tall, self.cone_lattice.draw(at, 4));
                tall * (1.0 - (dx * dx + dz * dz).sqrt() / foot).max(0.0)
            })
            .fold(0.0, f64::max)
    }

    /// The cavern's floor and its ceiling's lowest `y` at `(x, z)`, its cones aside, `open` 1
    /// inside the land and 0 where it closes.
    fn cavern(&self, x: i32, z: i32, open: f64) -> (f64, f64) {
        // Block coordinates of a world are well within an f32's whole numbers.
        let rough = self.ceiling.rough * f64::from(self.rough.eval2(x as f32, z as f32));
        let floor = self.floor.at(x, z);
        let ceiling = self.ceiling.y.max(floor + self.ceiling.gap) + rough;
        let closed = |y: f64| self.closes_at + (y - self.closes_at) * open;
        (closed(floor), closed(ceiling))
    }

    /// The cavern's floor and ceiling a column's `extra` holds, where a shell lies over it.
    fn cavern_in(extra: u32) -> Option<(i32, i32)> {
        // Eight bits each: the conversions are exact.
        (extra & CAVERN != 0).then_some(((extra & 0xFF) as i32, ((extra >> 8) & 0xFF) as i32))
    }
}

impl Shape for Hollow {
    /// The dunes: the plain and its ridges.
    fn field(&self, x: i32, z: i32, _: f64) -> f64 {
        let cells = worley::cells(&self.lattice, f64::from(x), f64::from(z));
        self.plain.at(x, z) + self.rise.height(cells.f1 as f32)
    }

    fn settle(&self, at: &SettleAt<'_>) -> Settled {
        let mut settled = Settled::plain(at.blended);
        let mut open = at.plateau * smoothstep(at.border() / self.close);
        if at.on_relief() {
            // Where the relief brings the dunes down to a neighbour or the sea no cavern is left
            // to lie open.
            open *=
                smoothstep((at.blended - self.closes_at) / (self.ceiling.y + 2.0 - self.closes_at));
        }
        let (floor, ceiling) = self.cavern(at.x, at.z, open);
        // Within the column's height: the conversions are exact.
        let round = |v: f64| v.round() as i32;
        let pool = self.pools.at(at.x, at.z);
        if let Some(middle) = pool {
            settled.extra |= POOL | if middle { MIDDLE } else { 0 };
        }
        if ceiling - floor < 3.0 {
            return settled;
        }
        if round(ceiling) > settled.height {
            settled.height = round(floor);
            return settled;
        }
        // Where two cones meet they stand as a pillar.
        let cone = self.cone(at.x, at.z);
        let (mut floor, ceiling) = (round(floor + cone), round(ceiling - cone));
        if ceiling - floor < 2 {
            return settled;
        }
        if let Some(middle) = pool
            && floor <= self.pool.y + self.pool.air[usize::from(middle)]
        {
            floor = self.pool.y;
        }
        if let (Ok(floor), Ok(ceiling)) = (u8::try_from(floor), u8::try_from(ceiling)) {
            settled.extra |= CAVERN | u32::from(floor) | u32::from(ceiling) << 8;
        }
        settled
    }

    fn compose(&self, at: &mut ComposeAt<'_, '_>) -> Layers {
        let mut layers = Layers::plain(self.earth, self.earth, 1, self.earth);
        let extra = at.natural.extra;
        let cavern = Self::cavern_in(extra);
        if let Some((floor, ceiling)) = cavern {
            layers.soil_depth = (at.height - ceiling + 1).max(1);
            layers.stone = self.under;
            band(&mut layers, floor + 1, ceiling - 1, BandKind::Air);
        }
        if extra & POOL != 0 {
            match cavern {
                Some((floor, _)) if floor == self.pool.y => {
                    let glow = BandKind::Solid(self.pools.glow);
                    band(&mut layers, floor, floor, glow);
                }
                _ => (self.pools).cut(&mut layers, self.pool, extra & MIDDLE != 0),
            }
        }
        layers
    }

    fn reach(&self) -> f64 {
        self.row.reach()
    }

    fn base(&self) -> f64 {
        self.plain.middle()
    }

    /// The shell's edges stand over the open hills.
    #[cfg(test)]
    fn stepped(&self) -> bool {
        true
    }

    /// A shell one block thick stays.
    fn min_roof(&self) -> i32 {
        1
    }

    /// Seen: lairs hang over the cavern.
    fn undermined(&self) -> bool {
        true
    }

    fn version(&self) -> u32 {
        super::version()
    }

    fn floods(&self) -> bool {
        false
    }

    fn shore(&self) -> Option<Cell> {
        None
    }

    fn tunnels(&self) -> f64 {
        self.row.tunnels()
    }
}
