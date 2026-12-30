//! Geode Topside's shapes (data/adventure2/topside.yaml `ground`): earth from the bedrock to the
//! top, flat in the starts and the leviathans' vale, smooth dunes in the Cerise Sandsea, a low
//! plain cut by glowing pools in the Weathered Wastelands. The Hollow Dunes are a shell of ridged
//! dunes over a cavern whose floor rises into hills ([`hollow`]).

use std::sync::Arc;

use libretrv_content::kiwi::Cell;
use serde::Deserialize;

use super::toolbox::noise::{Sampler, simplex_sampler};
use super::toolbox::quantiles::Quantiles;
use super::{Band, BandKind, Build, ComposeAt, Layers, SettleAt, Settled, Shape, ShapeRow};
use crate::columns::{FNV_START, SOLID_LIGHT, fnv};
use crate::worldgen::mix;

mod hollow;

/// Its version in the profile id: a change of this module's code bumps it. The data's own
/// digest joins it ([`version`]).
const VERSION: u32 = 1;

/// The salts of the noises' offsets.
const DUNES: u64 = 0x7067_0001;
const PLAIN: u64 = 0x7067_0002;
const POOLS: u64 = 0x7067_0003;

/// A pool column's bit in its `Natural`'s `extra`.
const POOL: u32 = 1 << 16;

/// The samples a noise's distance distribution is read from: a grid of this many a side.
const SAMPLES: i32 = 96;

/// The file's `shared` block.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Shared {
    plain: Field,
    pools: PoolField,
    #[serde(rename = "src")]
    _src: String,
}

/// A one-octave noise of `wave` blocks and the heights its quantiles stand at.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Field {
    wave: f32,
    heights: Vec<(f64, f64)>,
}

impl Field {
    fn sampler(&self, seed: u64, salt: u64) -> Sampler {
        simplex_sampler(1, self.wave, 0.0, 1.0).offset(offset(seed, salt))
    }

    fn over(self, seed: u64, salt: u64) -> Result<Mapped, String> {
        let noise = self.sampler(seed, salt);
        let quantiles = Quantiles::new(&noise, self.heights)?;
        Ok(Mapped { noise, quantiles })
    }
}

/// A [`Field`] of a world.
#[derive(Debug, Clone)]
struct Mapped {
    noise: Sampler,
    quantiles: Quantiles,
}

impl Mapped {
    fn at(&self, x: i32, z: i32) -> f64 {
        // Block coordinates of a world are well within an f32's whole numbers.
        self.quantiles.height(self.noise.eval2(x as f32, z as f32))
    }

    /// Its height at the middle of the distribution.
    fn middle(&self) -> f64 {
        self.quantiles.height(self.quantiles.value_at(0.5))
    }
}

/// The pools: a band about the middle of one noise, `share` of the columns.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct PoolField {
    wave: f32,
    share: f64,
    cell: (u16, u32),
}

/// A row's `pool`: the `y` of its glow, and how much air is cut over it.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct PoolRow {
    y: i32,
    /// At its edge and in its middle.
    air: [i32; 2],
}

/// The pools of a world: one noise for every land, so that they run on across a border.
#[derive(Debug, Clone)]
struct Pools {
    noise: Sampler,
    /// How far from the noise's middle a pool reaches, and its middle.
    half: f32,
    inner: f32,
    glow: Cell,
}

impl Pools {
    fn new(field: &PoolField, seed: u64) -> Self {
        let noise = simplex_sampler(1, field.wave, 0.0, 1.0).offset(offset(seed, POOLS));
        let mut distances = Vec::new();
        for i in 0..SAMPLES {
            for j in 0..SAMPLES {
                // Within an f32's whole numbers: the conversions are exact.
                distances.push((noise.eval2(i as f32 * 37.0, j as f32 * 37.0) - 0.5).abs());
            }
        }
        distances.sort_by(f32::total_cmp);
        let at = |share: f64| {
            // 0 to the last: the conversion is exact after the clamp.
            let at = (share.clamp(0.0, 1.0) * (distances.len() - 1) as f64).round() as usize;
            distances[at]
        };
        let (kind, data) = field.cell;
        Self {
            half: at(field.share),
            inner: at(field.share * 0.55),
            noise,
            glow: Cell {
                kind,
                data,
                light: SOLID_LIGHT,
            },
        }
    }

    /// Whether the block column `(x, z)` lies in a pool, and whether in its middle.
    fn at(&self, x: i32, z: i32) -> Option<bool> {
        // Block coordinates of a world are well within an f32's whole numbers.
        let distance = (self.noise.eval2(x as f32, z as f32) - 0.5).abs();
        (distance < self.half).then_some(distance < self.inner)
    }

    /// The bands of a pool of `row` under ground, `middle` where it is highest: its glow and the
    /// air cut over it.
    fn cut(&self, layers: &mut Layers, row: PoolRow, middle: bool) {
        band(
            layers,
            row.y + 1,
            row.y + row.air[usize::from(middle)],
            BandKind::Air,
        );
        band(layers, row.y, row.y, BandKind::Solid(self.glow));
    }
}

/// `low..=high` of `kind` in `layers`' next free slot; nothing for an empty one.
fn band(layers: &mut Layers, low: i32, high: i32, kind: BandKind) {
    if let (Ok(low), Ok(high)) = (u8::try_from(low), u8::try_from(high))
        && low <= high
    {
        layers.push_band(Band { low, high, kind });
    }
}

/// A row's `params` block, its shape's own part under its name.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    #[serde(default)]
    flat: Option<f64>,
    #[serde(default)]
    dunes: Option<Field>,
    #[serde(default)]
    pool: Option<PoolRow>,
    #[serde(default)]
    hollow: Option<hollow::Rules>,
    #[serde(rename = "src")]
    _src: String,
}

/// The shape its row `build.row` names.
pub(super) fn build(build: &Build) -> Result<Arc<dyn Shape>, String> {
    let shared: Shared = serde_norway::from_value(
        (build.shared.cloned()).ok_or("the topside ground has no shared block")?,
    )
    .map_err(|error| format!("shared: {error}"))?;
    let params: Params = build.row.params()?;
    let missing = |what: &str| format!("{}: no {what} in its params", build.key);
    let family = build.seeds.family;
    let pools = Pools::new(&shared.pools, family);
    let pool = || params.pool.ok_or_else(|| missing("pool"));
    let earth = build.biome.ground.surface;
    let form = match build.row.shape.as_str() {
        "flat" => Form::Flat(params.flat.ok_or_else(|| missing("flat"))?),
        "dunes" => {
            let field = params.dunes.clone().ok_or_else(|| missing("dunes"))?;
            Form::Dunes(field.over(build.seeds.key, DUNES)?)
        }
        "plain" => Form::Plain {
            field: shared.plain.over(family, PLAIN)?,
            pools,
            pool: pool()?,
        },
        "hollow" => {
            let rules = params.hollow.clone().ok_or_else(|| missing("hollow"))?;
            return Ok(Arc::new(hollow::Hollow::new(
                build,
                rules,
                shared.plain.over(family, PLAIN)?,
                pools,
                pool()?,
            )?));
        }
        other => return Err(format!("{}: no topside shape named {other}", build.key)),
    };
    Ok(Arc::new(Vug {
        form,
        row: build.row,
        earth,
    }))
}

/// The version of a topside shape: the module's and the data's, so that a change to
/// data/adventure2/topside.yaml makes Geode Topside's ground anew and no other world's.
fn version() -> u32 {
    let mut digest = FNV_START;
    fnv(
        &mut digest,
        crate::worlds::adventure2::TOPSIDE_YAML.as_bytes(),
    );
    // The digest's low bits, mixed with the code's version.
    VERSION ^ (digest as u32)
}

/// A noise's offset of a world: whole blocks within 32,768 either way.
fn offset(seed: u64, salt: u64) -> [f32; 2] {
    let word = mix(seed ^ salt);
    // 16 bits each: the conversions are exact.
    let along = |bits: u64| (bits & 0xFFFF) as f32 - 32_768.0;
    [along(word), along(word >> 16)]
}

#[derive(Debug)]
enum Form {
    Flat(f64),
    Dunes(Mapped),
    /// Low ground cut down to its pools; where it stands higher than their air they lie under it.
    Plain {
        field: Mapped,
        pools: Pools,
        pool: PoolRow,
    },
}

/// Every ground of Geode Topside but the Hollow Dunes.
#[derive(Debug)]
struct Vug {
    form: Form,
    row: &'static ShapeRow,
    earth: Cell,
}

impl Shape for Vug {
    fn field(&self, x: i32, z: i32, _: f64) -> f64 {
        match &self.form {
            Form::Flat(y) => *y,
            Form::Dunes(field) | Form::Plain { field, .. } => field.at(x, z),
        }
    }

    fn settle(&self, at: &SettleAt<'_>) -> Settled {
        let mut settled = Settled::plain(at.blended);
        if let Form::Plain { pools, pool, .. } = &self.form
            && at.plateau >= 1.0
            && settled.height >= pool.y
            && let Some(middle) = pools.at(at.x, at.z)
        {
            settled.extra = POOL | u32::from(middle);
            if settled.height <= pool.y + pool.air[usize::from(middle)] {
                settled.height = pool.y;
            }
        }
        settled
    }

    fn compose(&self, at: &mut ComposeAt<'_, '_>) -> Layers {
        let mut layers = Layers::plain(self.earth, self.earth, 1, self.earth);
        if let Form::Plain { pools, pool, .. } = &self.form
            && at.natural.extra & POOL != 0
            && !at.cleared
        {
            if at.height == pool.y {
                layers.top = Some(pools.glow);
            } else if at.height > pool.y {
                pools.cut(&mut layers, *pool, at.natural.extra & 1 != 0);
            }
        }
        layers
    }

    fn reach(&self) -> f64 {
        self.row.reach()
    }

    fn base(&self) -> f64 {
        match &self.form {
            Form::Flat(y) => *y,
            Form::Dunes(field) | Form::Plain { field, .. } => field.middle(),
        }
    }

    /// The pools' banks stand as walls.
    #[cfg(test)]
    fn stepped(&self) -> bool {
        true
    }

    fn min_roof(&self) -> i32 {
        1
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
