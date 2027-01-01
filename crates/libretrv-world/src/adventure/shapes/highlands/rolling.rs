//! The highlands of trvd's own recipes and the clubs' worlds, fitted to the Medieval Highlands'
//! recorded ground: broad swells and basins over a regional
//! swell, skewed up (a soft floor near 90, a long tail to 150). No ridge, terrace or cliff.
//! Under it lies the cave band ([`Caves`]).

use serde::Deserialize;

use super::caves::Caves;
use super::{Ground, octaves};
use crate::adventure::shapes::{Build, ComposeAt, Layers, Shape, ShapeRow};
use crate::worldgen::mix;

/// The salt of its noise.
const SURFACE: u64 = 0x41_6000_0001;

/// A row's `params` block (data/shapes/highlands.yaml).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    surface: Surface,
    caves: Caves,
}

/// The surface: `base + f` where the sum of octaves `f` is up, `base + low_side * f` where it is
/// down.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Surface {
    base: f64,
    low_side: f64,
    /// `[weight, wavelength]` of each octave of value noise.
    octaves: Vec<[f64; 2]>,
}

/// The Medieval Highlands' shape.
#[derive(Debug)]
pub(super) struct Rolling {
    row: &'static ShapeRow,
    ground: Ground,
    surface: Surface,
    caves: Caves,
    seed: u64,
}

impl Rolling {
    pub(super) fn new(build: &Build) -> Result<Self, String> {
        let params: Params = build.row.params()?;
        Ok(Self {
            row: build.row,
            ground: Ground::of(build)?,
            surface: params.surface,
            caves: params.caves,
            // Every zone of the path shares its ground: two of them meet without a seam.
            seed: build.seeds.key,
        })
    }
}

impl Shape for Rolling {
    fn field(&self, x: i32, z: i32, _: f64) -> f64 {
        let s = &self.surface;
        let f = octaves(
            mix(self.seed ^ SURFACE),
            &s.octaves,
            f64::from(x),
            f64::from(z),
        );
        s.base + if f >= 0.0 { f } else { s.low_side * f }
    }

    /// Grass, the tree's dirt and stone; the cave band's void under it, none where floors clear
    /// the ground.
    fn compose(&self, at: &mut ComposeAt<'_, '_>) -> Layers {
        let mut layers = self.ground.layers(at);
        self.caves.open(self.seed, at, &mut layers);
        layers
    }

    fn reach(&self) -> f64 {
        self.row.reach()
    }

    fn base(&self) -> f64 {
        self.surface.base
    }

    fn version(&self) -> u32 {
        super::VERSION
    }

    fn floods(&self) -> bool {
        false
    }

    fn shore(&self) -> Option<libretrv_content::kiwi::Cell> {
        None
    }

    fn tunnels(&self) -> f64 {
        self.row.tunnels()
    }
}
