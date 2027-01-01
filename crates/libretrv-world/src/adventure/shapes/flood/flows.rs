//! The Igneous Islands' land, the Lava Flows (`flood_dragon_01`): shelves of sand round a plateau
//! of craters behind a cliff, steep hills on it, and one band of caves at a fixed height, opened
//! where the ground falls into it.

use std::sync::Arc;

use libretrv_content::kiwi::Cell;
use serde::Deserialize;

use super::super::toolbox::lattice::Lattice;
use super::super::toolbox::noise::{Node, Sampler, Simplex, simplex_sampler};
use super::super::toolbox::quantiles::Quantiles;
use super::super::toolbox::soil;
use super::super::toolbox::worley;
use super::super::{Band, BandKind, Build, ComposeAt, Layers, SettleAt, Settled, Shape, ShapeRow};
use super::Pieces;
use super::highlands::{Caps, CapsRow};
use super::ocean::FloorMaps;
use super::undead::{BAND, offset};
use crate::adventure::solid;
use crate::worldgen::{mix, smoothstep};

/// A column's bit whose cave has no roof left: its top is the cave's floor.
const OPEN: u32 = 2;

/// The salts of the noises' offsets and the craters' points.
const COAST: u64 = 0xF1_0D41;
const CRATERS: u64 = 0xF1_0D42;
const WANDER: u64 = 0xF1_0D43;
const HILLS: u64 = 0xF1_0D44;

/// The row's `params` block.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    coast: CoastRow,
    craters: CraterRow,
    hills: HillRow,
    floor: FloorMaps,
    caves: CaveRow,
    caps: CapsRow,
    #[serde(rename = "src")]
    _src: String,
}

/// The coast's field: `octaves` of the simplex at `wave`, each `divisor` weaker than the last. Its
/// `shore` gives the heights of its quantiles up to the cliff, `cliff` the quantiles where the
/// ground leaves the shore's height and where it stands at the plateau's.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct CoastRow {
    wave: f32,
    octaves: i32,
    divisor: f32,
    shore: Vec<(f64, f64)>,
    cliff: [f64; 2],
    #[serde(rename = "src")]
    _src: String,
}

/// The plateau: rings about one point a `cell` (x and z, in blocks), the distances to the nearest
/// of them mapped onto `heights` by their quantiles. `wander` moves whole craters up and down: a
/// noise's scale and its share of a cell's side.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct CraterRow {
    cell: [i32; 2],
    wander: (f32, f64),
    heights: Vec<(f64, f64)>,
    #[serde(rename = "src")]
    _src: String,
}

/// The steep hills: on the last `share` of a noise's quantiles the plateau rises to `most`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct HillRow {
    wave: f32,
    share: f64,
    most: f64,
    #[serde(rename = "src")]
    _src: String,
}

/// The caves. Their two octaves of the simplex at `scale` know no seed. `half` holds the values
/// from which a cave reaches 1, 2, ... cells either way of its middle, which lies at `middle[0]`
/// and a cell higher for each `middle[1]` of the first octave's size. `cell` is the floor's, and
/// `least` the cells over the roof's lowest under which it's gone.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct CaveRow {
    scale: f32,
    half: Vec<f32>,
    middle: (f32, f32),
    cell: (u16, u32),
    least: i32,
    #[serde(rename = "src")]
    _src: String,
}

/// The caves of a ground ([`CaveRow`]).
#[derive(Debug)]
struct Caves {
    size: Sampler,
    first: Sampler,
    row: CaveRow,
}

/// A column's cave: its floor's cell and its roof's lowest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cave {
    floor: i32,
    roof: i32,
}

impl Caves {
    fn new(row: CaveRow) -> Result<Self, String> {
        let rising = row.half.windows(2).all(|w| w[0] < w[1]);
        if row.half.is_empty() || !rising || row.middle.1 <= 0.0 {
            return Err("caves: half's values rising, a middle's step over 0".to_owned());
        }
        Ok(Self {
            size: simplex_sampler(2, row.scale, -1.0, 1.0),
            first: simplex_sampler(1, row.scale, -1.0, 1.0),
            row,
        })
    }

    /// The cave at the block column `(x, z)`, whatever its ground's height.
    fn at(&self, x: i32, z: i32) -> Option<Cave> {
        // Block coordinates of a world are well within an f32's whole numbers.
        let (fx, fz) = (x as f32, z as f32);
        let size = self.size.eval2(fx, fz);
        // A few cells: the conversion is exact.
        let half = self.row.half.partition_point(|&from| from <= size) as i32;
        if half == 0 {
            return None;
        }
        let (base, step) = self.row.middle;
        let middle = (base + (self.first.eval2(fx, fz).abs() / step).floor()) as i32;
        Some(Cave {
            floor: middle - half,
            roof: middle + half,
        })
    }

    /// Whether the cave lies open under a ground topped `top`: the ground reaches into it, or no
    /// more than `least` cells would lie over it.
    fn opens(&self, cave: Cave, top: i32) -> bool {
        top > cave.floor && top - cave.roof < self.row.least
    }

    /// The bands of `cave` under a ground over it: its air and its floor's cell.
    fn bands(&self, cave: Cave) -> Option<[Band; 2]> {
        let band = |low: i32, high: i32, kind: BandKind| {
            Some(Band {
                low: u8::try_from(low).ok()?,
                high: u8::try_from(high).ok()?,
                kind,
            })
        };
        let (kind, value) = self.row.cell;
        Some([
            band(cave.floor + 1, cave.roof - 1, BandKind::Air)?,
            band(cave.floor, cave.floor, BandKind::Solid(solid(kind, value)))?,
        ])
    }
}

/// The plateau's craters ([`CraterRow`]).
#[derive(Debug)]
struct Craters {
    lattice: Lattice,
    /// How much a block of z counts against one of x.
    stretch: f64,
    wander: (Sampler, f64),
    map: Quantiles,
}

impl Craters {
    fn new(row: CraterRow, seed: u64) -> Result<Self, String> {
        let [x, z] = row.cell;
        if x < 1 || z < 1 {
            return Err("craters.cell: both sides 1 or more".to_owned());
        }
        let (wave, share) = row.wander;
        let mut craters = Self {
            lattice: Lattice {
                cell: x,
                jitter: 1.0,
                salt: mix(seed ^ CRATERS),
            },
            stretch: f64::from(x) / f64::from(z),
            wander: (
                simplex_sampler(1, wave, -1.0, 1.0).offset(offset(seed, WANDER)),
                share * f64::from(x),
            ),
            map: Quantiles::of(|_, _| 0.0, vec![(0.0, 0.0), (1.0, 0.0)])?,
        };
        craters.map = Quantiles::of(|x, z| craters.away(x, z), row.heights)?;
        Ok(craters)
    }

    /// How far `(x, z)` lies from the nearest crater's middle, the wander added.
    fn away(&self, x: f32, z: f32) -> f32 {
        let near = worley::cells(&self.lattice, f64::from(x), f64::from(z) * self.stretch);
        let (noise, by) = &self.wander;
        // A cell or two: well within an f32.
        (near.f1 + by * f64::from(noise.eval2(x, z))) as f32
    }

    fn height(&self, x: f32, z: f32) -> f64 {
        self.map.height(self.away(x, z))
    }
}

/// The Lava Flows.
#[derive(Debug)]
struct Flows {
    row: &'static ShapeRow,
    pieces: Pieces,
    coast: Sampler,
    /// The coast's quantiles themselves, and the shore's heights over them.
    rank: Quantiles,
    shore: Quantiles,
    cliff: [f64; 2],
    craters: Craters,
    hills: (Sampler, Quantiles, f64, f64),
    floor: Quantiles,
    caves: Caves,
    caps: Caps,
}

/// The shape of its row (`shape: flows`).
pub(super) fn build(build: &Build) -> Result<Arc<dyn Shape>, String> {
    Ok(Arc::new(Flows::new(build)?))
}

impl Flows {
    fn new(build: &Build) -> Result<Self, String> {
        let pieces = Pieces::of(build)?;
        let params: Params = build.row.params()?;
        let seed = build.seeds.key;
        let whole = || vec![(0.0, 0.0), (1.0, 1.0)];
        let CoastRow {
            wave,
            octaves,
            divisor,
            shore,
            cliff,
            ..
        } = params.coast;
        if !(0.0 < cliff[0] && cliff[0] < cliff[1] && cliff[1] <= 1.0) {
            return Err("coast.cliff: two quantiles rising".to_owned());
        }
        let coast = Sampler::new(Node::Simplex(Simplex {
            divisor,
            ..Simplex::octaves(octaves)
        }))
        .scale(wave)
        .out(-1.0, 1.0)
        .offset(offset(seed, COAST));
        let hills = simplex_sampler(1, params.hills.wave, -1.0, 1.0).offset(offset(seed, HILLS));
        let hill_rank = Quantiles::new(&hills, whole())?;
        let floor = pieces.floor.map(params.floor.open, params.floor.capped)?;
        Ok(Self {
            row: build.row,
            rank: Quantiles::new(&coast, whole())?,
            shore: Quantiles::new(&coast, shore)?,
            coast,
            cliff,
            craters: Craters::new(params.craters, seed)?,
            hills: (
                hills,
                hill_rank,
                1.0 - params.hills.share,
                params.hills.most,
            ),
            floor,
            caves: Caves::new(params.caves)?,
            caps: Caps::new(params.caps, &pieces, build)?,
            pieces,
        })
    }

    /// The plateau's height at `(x, z)`: its craters', the hills over them.
    fn plateau(&self, x: f32, z: f32) -> f64 {
        let ground = self.craters.height(x, z);
        let (noise, rank, from, most) = &self.hills;
        let hill = (rank.height(noise.eval2(x, z)) - from) / (1.0 - from);
        ground + hill.max(0.0) * (most - ground).max(0.0)
    }
}

impl Shape for Flows {
    /// On the world's relief, which has the coast, the plateau's craters and hills alone.
    fn field(&self, x: i32, z: i32, _: f64) -> f64 {
        // Block coordinates of a world are well within an f32's whole numbers.
        let (fx, fz) = (x as f32, z as f32);
        if self.row.land.is_some() {
            return self.plateau(fx, fz);
        }
        let coast = self.coast.eval2(fx, fz);
        let floor = self.pieces.floor.height(&self.floor, x, z);
        let shore = self.shore.height(coast).max(floor);
        let [foot, top] = self.cliff;
        let up = smoothstep((self.rank.height(coast) - foot) / (top - foot));
        if up <= 0.0 {
            return shore;
        }
        (shore + up * (self.plateau(fx, fz) - shore)).max(floor)
    }

    /// The blended height, a wet border band column noted, a column whose cave has lost its roof
    /// down to its floor; the sea over it.
    fn settle(&self, at: &SettleAt<'_>) -> Settled {
        let mut settled = Settled::plain(at.blended);
        let (x, z, top) = (at.x, at.z, settled.height);
        // Within the column's heights: the conversion is exact.
        let own = self.field(x, z, 0.0).round() as i32;
        if !at.on_relief() && (self.pieces.band).holds(&at.ctx, x, z, top, own) {
            settled.extra = BAND;
        } else if at.plateau >= 1.0
            && let Some(cave) = self.caves.at(x, z)
            && self.caves.opens(cave, top)
        {
            settled.height = cave.floor;
            settled.extra = OPEN;
        }
        settled.liquid = self.pieces.sea.over(settled.height);
        settled
    }

    fn compose(&self, at: &mut ComposeAt<'_, '_>) -> Layers {
        let (x, z, top) = (at.x, at.z, at.height);
        let natural = top == at.natural.height;
        let cap = self.caps.at(x, z, top);
        let depth = soil::depth(self.row.soil, x, z).unwrap_or(1);
        let bare = natural && at.natural.extra & BAND != 0;
        let closed = natural && !at.cleared && at.natural.extra & OPEN == 0;
        let bands = (self.caves.at(x, z))
            .filter(|&cave| closed && top - cave.roof >= self.caves.row.least)
            .and_then(|cave| self.caves.bands(cave));
        let mut layers = (self.caps).layers(at, cap, depth, bare, bands.map(|[air, _]| air));
        if let Some([_, floor]) = bands {
            layers.push_band(floor);
        }
        layers
    }

    fn reach(&self) -> f64 {
        self.row.reach()
    }

    /// The shore's height at the cliff's foot.
    fn base(&self) -> f64 {
        self.shore.height(self.shore.value_at(self.cliff[0]))
    }

    fn version(&self) -> u32 {
        super::VERSION
    }

    /// The sea is the shape's own ([`super::super::toolbox::sea::Sea`]).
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
