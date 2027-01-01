//! The Medieval Highlands' ground (biome/highlands02): the world's relief as it is
//! ([`crate::adventure::shapes::land`]), its steepest flanks bare stone, over the cave band
//! ([`Caves`]).

use serde::Deserialize;

use super::Ground;
use super::caves::Caves;
use crate::adventure::shapes::{Build, ComposeAt, Layers, Shape, ShapeRow};

/// A row's `params` block (data/shapes/highlands.yaml).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    /// The rise a block from which the ground is bare stone.
    stone_from: f64,
    caves: Caves,
}

/// The Medieval Highlands' shape.
#[derive(Debug)]
pub(super) struct Ranges {
    row: &'static ShapeRow,
    ground: Ground,
    params: Params,
    level: f64,
    seed: u64,
}

impl Ranges {
    pub(super) fn new(build: &Build) -> Result<Self, String> {
        let land = build
            .row
            .land
            .ok_or("ranges stand on the relief: no land block")?;
        Ok(Self {
            row: build.row,
            ground: Ground::of(build)?,
            params: build.row.params()?,
            level: land.level,
            // Every zone of the path shares its caves: two of them meet without a seam.
            seed: build.seeds.key,
        })
    }

    /// Whether the column `at` stands on a flank too steep for soil: the rise between its
    /// neighbours on both sides.
    fn steep(&self, at: &mut ComposeAt<'_, '_>) -> bool {
        let (x, z) = (at.x, at.z);
        let along_x = f64::from(at.height_at(x + 1, z) - at.height_at(x - 1, z)) / 2.0;
        let along_z = f64::from(at.height_at(x, z + 1) - at.height_at(x, z - 1)) / 2.0;
        let from = self.params.stone_from;
        along_x * along_x + along_z * along_z > from * from
    }
}

impl Shape for Ranges {
    fn field(&self, _: i32, _: i32, _: f64) -> f64 {
        self.level
    }

    /// Grass, the tree's dirt and stone, stone alone where it is steep; the cave band under it.
    fn compose(&self, at: &mut ComposeAt<'_, '_>) -> Layers {
        let mut layers = self.ground.layers(at);
        if !at.cleared && at.height > at.water && self.steep(at) {
            layers = Layers::plain(self.ground.stone, self.ground.stone, 1, self.ground.stone);
            layers.plantless = true;
        }
        self.params.caves.open(self.seed, at, &mut layers);
        layers
    }

    fn reach(&self) -> f64 {
        self.row.reach()
    }

    fn base(&self) -> f64 {
        self.level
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
