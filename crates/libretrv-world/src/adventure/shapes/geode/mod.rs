//! The Geode surface's shapes (data/adventure2/geode_surface.yaml `ground`), fitted to 12.9 million
//! natural block columns of 29 recorded worlds.

use std::sync::Arc;

use libretrv_content::kiwi::Cell;
use serde::Deserialize;

use super::toolbox::noise::{Sampler, simplex_sampler};
use super::toolbox::quantiles::Quantiles;
use super::{Band, BandKind, Build, ComposeAt, Layers, SettleAt, Settled, Shape, ShapeRow};
use crate::columns::{FNV_START, fnv};
use crate::worldgen::{mix, smoothstep};

/// Its version in the profile id, which the data's digest joins ([`version`]).
const VERSION: u32 = 1;

/// The salts of the noises' offsets.
const FIELD: u64 = 0x6E0D_0001;
const CHANNEL: u64 = 0x6E0D_0002;
const RIDGE: u64 = 0x6E0D_0003;
const CREST: u64 = 0x6E0D_0004;
const CAVE: u64 = 0x6E0D_0005;
const FLOOR: u64 = 0x6E0D_0006;
const CEILING: u64 = 0x6E0D_0007;

/// A column's bits in its `Natural`'s `extra`: in a channel; under a crust, whose cave's floor and
/// ceiling follow, a byte each.
const IN_CHANNEL: u32 = 1;
const COVERED: u32 = 2;
const FLOOR_AT: u32 = 8;
const CEILING_AT: u32 = 16;

/// The least height of a cave worth opening, in blocks.
const LEAST_CAVE: i32 = 4;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    wave: f32,
    heights: Vec<(f64, f64)>,
    #[serde(default)]
    channels: Option<ChannelParams>,
    #[serde(default)]
    ridges: Option<RidgeParams>,
    #[serde(default)]
    cave: Option<CaveParams>,
    #[serde(rename = "src")]
    _src: String,
}

/// A network of channels cut to `floor`: the `share` of columns nearest the middle of a noise.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChannelParams {
    wave: f32,
    share: f64,
    floor: i32,
    cell: (u16, u32),
}

/// Sharp ridges along the middle of a noise, over the `share` of columns nearest it, their crest
/// between the two heights of `crest` by a noise of `crest_wave`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RidgeParams {
    wave: f32,
    share: f64,
    crest: [f64; 2],
    crest_wave: f32,
}

/// One cave under the land. By a noise's quantile the land is whole up to `from`, sinks to the
/// cave's floor by `to`, and is covered from `cover` on.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct CaveParams {
    wave: f32,
    from: f64,
    to: f64,
    cover: f64,
    floor_wave: f32,
    floor: Vec<(f64, f64)>,
    ceiling_wave: f32,
    ceiling: Vec<(f64, f64)>,
    channels: ChannelParams,
    stone: (u16, u32),
}

pub(super) fn build(build: &Build) -> Result<Arc<dyn Shape>, String> {
    if build.row.shape != "land" {
        return Err(format!(
            "{}: no geode shape named {}",
            build.key, build.row.shape
        ));
    }
    Ok(Arc::new(Land::new(build)?))
}

/// The module's and the data's, so that a change to the file makes this world's ground anew and no
/// other's.
fn version() -> u32 {
    let mut digest = FNV_START;
    let text = crate::worlds::adventure2::GEODE_SURFACE_YAML;
    fnv(&mut digest, text.as_bytes());
    VERSION ^ (digest as u32)
}

fn noise(wave: f32, seed: u64, salt: u64) -> Sampler {
    let word = mix(seed ^ salt);
    // 16 bits each: the conversions are exact.
    let along = |bits: u64| (bits & 0xFFFF) as f32 - 32_768.0;
    simplex_sampler(1, wave, 0.0, 1.0).offset([along(word), along(word >> 16)])
}

/// Block coordinates of a world are well within an f32's whole numbers.
fn at(noise: &Sampler, x: i32, z: i32) -> f32 {
    noise.eval2(x as f32, z as f32)
}

/// A field from 0 to 1 whose value is the share of columns nearer the middle of a noise.
#[derive(Debug, Clone)]
struct Nearness {
    noise: Sampler,
    ranks: Quantiles,
}

impl Nearness {
    fn new(noise: Sampler) -> Result<Self, String> {
        let away = |x: f32, z: f32| (noise.eval2(x, z) - 0.5).abs();
        let ranks = Quantiles::of(away, vec![(0.0, 0.0), (1.0, 1.0)])?;
        Ok(Self { noise, ranks })
    }

    fn at(&self, x: i32, z: i32) -> f64 {
        self.ranks.height((at(&self.noise, x, z) - 0.5).abs())
    }
}

#[derive(Debug, Clone)]
struct Channels {
    near: Nearness,
    share: f64,
    floor: i32,
    cell: Cell,
}

impl Channels {
    fn new(params: &ChannelParams, seed: u64) -> Result<Self, String> {
        Ok(Self {
            near: Nearness::new(noise(params.wave, seed, CHANNEL))?,
            share: params.share,
            floor: params.floor,
            cell: solid(params.cell),
        })
    }

    fn holds(&self, x: i32, z: i32) -> bool {
        self.near.at(x, z) < self.share
    }
}

#[derive(Debug, Clone)]
struct Ridges {
    near: Nearness,
    share: f64,
    crest: Sampler,
    crests: Quantiles,
}

impl Ridges {
    fn over(&self, x: i32, z: i32) -> f64 {
        let near = 1.0 - self.near.at(x, z) / self.share;
        if near <= 0.0 {
            return 0.0;
        }
        near * self.crests.height(at(&self.crest, x, z))
    }
}

#[derive(Debug, Clone)]
struct Cave {
    region: Sampler,
    regions: Quantiles,
    floor: Sampler,
    floors: Quantiles,
    ceiling: Sampler,
    ceilings: Quantiles,
    channels: Channels,
    from: f64,
    to: f64,
    cover: f64,
    stone: Cell,
}

impl Cave {
    fn new(params: CaveParams, seed: u64) -> Result<Self, String> {
        if !(params.from < params.cover && params.cover < params.to) {
            return Err("cave: from, cover and to rise".to_owned());
        }
        let region = noise(params.wave, seed, CAVE);
        let floor = noise(params.floor_wave, seed, FLOOR);
        let ceiling = noise(params.ceiling_wave, seed, CEILING);
        Ok(Self {
            regions: Quantiles::new(&region, vec![(0.0, 0.0), (1.0, 1.0)])?,
            floors: Quantiles::new(&floor, params.floor)?,
            ceilings: Quantiles::new(&ceiling, params.ceiling)?,
            channels: Channels::new(&params.channels, seed ^ CAVE)?,
            region,
            floor,
            ceiling,
            from: params.from,
            to: params.to,
            cover: params.cover,
            stone: solid(params.stone),
        })
    }

    /// The cave's floor at the block column `(x, z)` whose land stands at `land`, and whether a
    /// crust covers it; `None` where the land is whole.
    fn floor(&self, x: i32, z: i32, land: f64) -> Option<(f64, bool)> {
        let region = self.regions.height(at(&self.region, x, z));
        if region <= self.from {
            return None;
        }
        let down = smoothstep(((region - self.from) / (self.to - self.from)).min(1.0));
        let floor = self.floors.height(at(&self.floor, x, z));
        Some((land + (floor - land) * down, region >= self.cover))
    }
}

/// One of the Geode surface's grounds.
#[derive(Debug)]
struct Land {
    row: &'static ShapeRow,
    field: Sampler,
    quantiles: Quantiles,
    channels: Option<Channels>,
    ridges: Option<Ridges>,
    cave: Option<Cave>,
    surface: Cell,
    soil: Cell,
    stone: Cell,
}

fn solid((kind, data): (u16, u32)) -> Cell {
    Cell {
        kind,
        data,
        light: 0,
    }
}

impl Land {
    fn new(build: &Build) -> Result<Self, String> {
        let params: Params = build.row.params()?;
        let seed = build.seeds.key;
        let field = noise(params.wave, seed, FIELD);
        let ridges = params.ridges.map(|ridges| {
            let crest = noise(ridges.crest_wave, seed, CREST);
            let ends = vec![(0.0, ridges.crest[0]), (1.0, ridges.crest[1])];
            Ok::<_, String>(Ridges {
                near: Nearness::new(noise(ridges.wave, seed, RIDGE))?,
                share: ridges.share,
                crests: Quantiles::new(&crest, ends)?,
                crest,
            })
        });
        let ground = &build.biome.ground;
        Ok(Self {
            row: build.row,
            quantiles: Quantiles::new(&field, params.heights)?,
            field,
            channels: (params.channels.as_ref())
                .map(|channels| Channels::new(channels, seed))
                .transpose()?,
            ridges: ridges.transpose()?,
            cave: params.cave.map(|cave| Cave::new(cave, seed)).transpose()?,
            surface: ground.surface,
            soil: ground.soil,
            stone: ground.stone,
        })
    }
}

impl Shape for Land {
    fn field(&self, x: i32, z: i32, _: f64) -> f64 {
        let over = self.ridges.as_ref().map_or(0.0, |ridges| ridges.over(x, z));
        self.quantiles.height(at(&self.field, x, z)) + over
    }

    fn settle(&self, spot: &SettleAt<'_>) -> Settled {
        let mut settled = Settled::plain(spot.blended);
        if spot.plateau <= 0.0 {
            return settled;
        }
        let (x, z) = (spot.x, spot.z);
        if let Some(channels) = &self.channels
            && channels.holds(x, z)
        {
            settled.height = channels.floor;
            settled.extra = IN_CHANNEL;
        }
        if let Some(cave) = &self.cave
            && let Some((floor, covered)) = cave.floor(x, z, spot.blended)
        {
            // Between 0 and 255: the conversions are exact.
            let mut floor = floor.round() as i32;
            let channel = floor <= cave.channels.floor + 8 && cave.channels.holds(x, z);
            if channel {
                floor = cave.channels.floor;
            }
            let ceiling = cave.ceilings.height(at(&cave.ceiling, x, z)).round() as i32;
            let bits = if channel { IN_CHANNEL } else { 0 };
            if !covered {
                settled.height = floor;
                settled.extra = bits;
            } else if ceiling - floor > LEAST_CAVE && settled.height > ceiling {
                let shape = (floor as u32) << FLOOR_AT | (ceiling as u32) << CEILING_AT;
                settled.extra = COVERED | bits | shape;
            }
        }
        settled
    }

    fn compose(&self, at: &mut ComposeAt<'_, '_>) -> Layers {
        let bits = at.natural.extra;
        let mut layers = Layers::plain(self.surface, self.soil, 1, self.stone);
        let channel = bits & IN_CHANNEL != 0;
        if bits & COVERED == 0 {
            let own = self.cave.as_ref().map(|cave| &cave.channels);
            if channel && let Some(channels) = self.channels.as_ref().or(own) {
                layers.top = Some(channels.cell);
                layers.plantless = true;
            }
            return layers;
        }
        let Some(cave) = &self.cave else {
            return layers;
        };
        let floor = (bits >> FLOOR_AT & 0xFF) as u8;
        let ceiling = (bits >> CEILING_AT & 0xFF) as u8;
        layers.soil_depth = (at.height - i32::from(ceiling) + 1).max(1);
        layers.stone = cave.stone;
        layers.push_band(Band {
            low: floor + 1,
            high: ceiling - 1,
            kind: BandKind::Air,
        });
        if channel {
            layers.push_band(Band {
                low: floor,
                high: floor,
                kind: BandKind::Solid(cave.channels.cell),
            });
        }
        layers
    }

    fn reach(&self) -> f64 {
        self.row.reach()
    }

    fn base(&self) -> f64 {
        self.quantiles.height(self.quantiles.value_at(0.5))
    }

    #[cfg(test)]
    fn stepped(&self) -> bool {
        true
    }

    fn version(&self) -> u32 {
        version()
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
