//! The adventure worlds' one relief. Every land zone of a world stands on the same map of ranges,
//! valleys and rivers ([`super::atlas`]). A zone's row says how much of them it takes and what its
//! ground looks like from near, its forms: worn flanks, crags, downs, dunes, mounds, terraces
//! ([`Forms`]). Those numbers pass into the neighbours' over a hundred blocks ([`Node`]), so that a
//! range runs on through a border and no two grounds need joining. What a biome alone has (its
//! plots, mesas, channels, set levels) stands on top, coming in from its border ([`Own`]).

use serde::Deserialize;

use super::atlas::Atlas;
use super::toolbox::detmath;
use super::toolbox::relief::{Curve, Eroded, Swell, sloped};
use crate::worldgen::{mix, smoothstep};

/// Its version, which every shape's profile takes with the rows' digest.
pub(crate) const VERSION: u32 = 3;

/// How far a zone's numbers reach into its neighbours, in blocks, and how many times they fall by
/// `e` over it.
pub(crate) const REACH: f64 = 100.0;
const FALL: f64 = 5.0;

/// How far from its border a biome's own forms begin, and the blocks they come in over.
const OWN_FROM: f64 = 10.0;
const OWN_OVER: f64 = 45.0;

/// The height of the land where it meets the sea: a block over the water.
const SHORE: f64 = 61.0;

/// How far from the land the sea has its own floor, in blocks.
const SEA_OVER: f64 = 28.0;

/// How far from the sea the land has its own height, in blocks.
const LAND_OVER: f64 = 84.0;

/// How far from the sea the ground stands over its water, in blocks: the water needs a shore to end
/// at, and none of it lies over the land. Farther in the ground may lie lower, dry.
const DRY_TO: f64 = 20.0;

/// The blocks between two nodes, along x and z.
pub(crate) const STEP: i32 = 8;

/// The nodes of a map column: 3 * 3, its corners and between them.
pub(crate) const NODES: usize = 9;

/// The height over the sea the ranges are pressed together from, and by how much at most: the
/// highest crest stays under the world's height.
const PRESSED_FROM: f64 = 74.0;
const PRESSED_TO: f64 = 48.0;

/// The heights over the sea a land counts as hills from and as mountains: its forms take their
/// second numbers between them ([`Forms`]).
const MOUNTAIN_FROM: f64 = 28.0;
const MOUNTAIN_OVER: f64 = 60.0;

/// The salts of the relief's noises.
const WORN: u64 = 0x4C_4E44_0005;
const COAST: u64 = 0x4C_4E44_0006;
pub(crate) const PONDS: u64 = 0x4C_4E44_000B;
pub(crate) const SITES: u64 = 0x4C_4E44_0061;
pub(crate) const SITES_NEAR: u64 = 0x4C_4E44_0062;
pub(crate) const STARTS: u64 = 0x4C_4E44_0063;
const BANKS: u64 = 0x4C_4E44_000C;
const SNOW: u64 = 0x4C_4E44_000D;
const CRAGS: u64 = 0x4C_4E44_000E;
const DOWNS: u64 = 0x4C_4E44_000F;
const MOUNDS: u64 = 0x4C_4E44_0010;
const DUNES: u64 = 0x4C_4E44_0011;
const TOWERS: u64 = 0x4C_4E44_0021;
const RIFTS: u64 = 0x4C_4E44_0031;
const ISLES: u64 = 0x4C_4E44_0041;
const CAPES: u64 = 0x4C_4E44_0051;
const TERRACES: u64 = 0x4C_4E44_0012;
const RIVER_X: u64 = 0x4C_4E44_0013;
const RIVER_Z: u64 = 0x4C_4E44_0014;

/// A river's bed under the water's top at its middle, in blocks.
const RIVER_DEPTH: f64 = 5.0;
/// How far from its water a biome's own forms stay, in blocks.
const RIVER_CLEAR: f64 = 10.0;

/// The ponds: at most one in each square of [`POND_CELL`] blocks, `POND_CHANCE` of them drawn, on
/// even ground alone.
pub(crate) const POND_CELL: i32 = 210;
const POND_CHANCE: f64 = 0.22;
const POND_RADIUS: [f64; 2] = [11.0, 30.0];
/// How far outside its shore the ground is made to hold it, as a share of its radius.
const POND_RIM: f64 = 1.45;

/// The height mountains are white from, in blocks, and how far it wanders.
const SNOW_LINE: f64 = 169.0;
const SNOW_WANDERS: f64 = 7.0;

/// A biome path's place in the relief (a shape row's `land` block).
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Land {
    /// The height of its own field's middling ground, a spawn's plateau's where it has no field.
    pub(crate) level: f64,
    /// How far its lowland rises over the sea, in some blocks.
    pub(crate) rise: f64,
    /// Its share of the world's hills and of its ranges, 0 to 1.
    pub(crate) hills: f64,
    pub(crate) mountains: f64,
    /// How even it is kept, 0 for not to 1: a plain is part of what it is.
    #[serde(default)]
    pub(crate) even: f64,
    /// Its ground's forms.
    #[serde(default)]
    pub(crate) forms: Forms,
    /// How strongly its numbers hold against its neighbours' (1 when left out). Over 1 the ground
    /// comes to its level nearer its border, the hills beside it running down to it: a swamp, a
    /// lava plain, a city.
    #[serde(default = "one")]
    pub(crate) pull: f64,
    /// How much rain the land has, 0 for none to 1: its ponds and lakes.
    #[serde(default)]
    pub(crate) wet: f64,
    /// Its rivers.
    #[serde(default)]
    pub(crate) rivers: Rivers,
    /// Whether its low ground is under water of its own at the sea's level: a river then runs into
    /// it, and builds no bank there.
    #[serde(default)]
    pub(crate) pools: bool,
    /// Whether its rivers and lakes are frozen over.
    #[serde(default)]
    pub(crate) frozen: bool,
    /// Whether its coast is a sand beach: none where fire, ice, candy or steel meets the sea.
    #[serde(default = "sandy")]
    pub(crate) beach: bool,
    /// What its coast is made of where that is no beach, kind and material value; its ground's own
    /// surface when left out.
    #[serde(default)]
    pub(crate) coast: Option<(u16, u32)>,
    /// How much higher its inner land stands than its rivers' beds would have it, in blocks: they
    /// run in fjords.
    #[serde(default)]
    pub(crate) raised: f64,
    /// The share of its height over the sea it keeps.
    #[serde(default = "one")]
    pub(crate) tall: f64,
    /// Whether a volcano may stand in it.
    #[serde(default)]
    pub(crate) volcano: bool,
    /// Whether its mountains are white: neither a frozen land's nor a hot one's.
    #[serde(default)]
    pub(crate) snow: bool,
    /// Its own field over it.
    #[serde(default)]
    pub(crate) own: Own,
}

/// What a biome's ground looks like from near, each number the height of a form in blocks. Where
/// there are two, the first is the lowland's and the second is added in the mountains.
#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(crate) struct Forms {
    /// Flanks worn by water, some 80 blocks across.
    pub(crate) worn: [f64; 2],
    /// Sharp crests, some 60 blocks apart: ice, broken rock.
    pub(crate) crags: [f64; 2],
    /// Broad smooth downs.
    pub(crate) downs: f64,
    /// Round knolls that rise at once: burial mounds, the fae's hillocks.
    pub(crate) mounds: f64,
    /// Dunes, a long side to the wind and a steep one off it.
    pub(crate) dunes: f64,
    /// Steps of 6 blocks, 0 for none to 1: soft terraces.
    pub(crate) terraces: f64,
    /// High shelves over deep valleys: a fjord's.
    pub(crate) shelves: f64,
    /// Massifs that stand up from a low plain, needles on them: the Ancient Heights'.
    pub(crate) towers: f64,
    /// Narrow rifts in the ice, this deep.
    pub(crate) rifts: f64,
}

/// How many numbers of a land pass into its neighbours'.
pub(crate) const MIXED: usize = 15;

fn sandy() -> bool {
    true
}

fn one() -> f64 {
    1.0
}

/// What a land has to do with rivers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Rivers {
    /// They rise in it and cross it.
    Own,
    /// One on its way to the sea goes around it, along its borders.
    #[default]
    Around,
    /// None comes in: candy, lava, a city, a desert, ground lower than the sea's level.
    None,
}

impl Land {
    /// Low land of no biome's, what the sea's zone has where a cape runs into it.
    pub(crate) const CAPE: Self = Self {
        level: 64.0,
        rise: 4.0,
        hills: 0.0,
        mountains: 0.0,
        even: 1.0,
        forms: Forms {
            worn: [0.0; 2],
            crags: [0.0; 2],
            downs: 0.0,
            mounds: 0.0,
            dunes: 0.0,
            terraces: 0.0,
            shelves: 0.0,
            towers: 0.0,
            rifts: 0.0,
        },
        pull: 1.0,
        wet: 0.0,
        rivers: Rivers::Around,
        pools: false,
        frozen: false,
        beach: true,
        coast: None,
        raised: 0.0,
        tall: 1.0,
        volcano: false,
        snow: false,
        own: Own::None,
    };

    /// Its numbers as they are mixed: its forms' nine, its rain and its level.
    pub(crate) fn mixed(&self) -> [f64; MIXED] {
        let f = &self.forms;
        [
            f.worn[0],
            f.worn[1],
            f.crags[0],
            f.crags[1],
            f.downs,
            f.mounds,
            f.dunes,
            f.terraces,
            f.shelves,
            self.wet,
            self.level,
            f.towers,
            f.rifts,
            self.tall,
            f64::from(u8::from(self.frozen)),
        ]
    }

    /// Where its own forms begin and the blocks they come in over ([`OWN_FROM`], [`OWN_OVER`]):
    /// nearer its border the more it pulls, as the ground there lies nearer its level.
    fn own_reach(&self) -> (f64, f64) {
        let nearer = self.pull.sqrt();
        (OWN_FROM / nearer, OWN_OVER / nearer)
    }

    /// How far inside the ground its own forms are made for a column `border` blocks from another
    /// path's lies, 0 outside it. A form with heights of its own (a lake's top, a cave's mouth)
    /// fades in from there, not from the border, where the ground stands at the neighbours' height.
    pub(crate) fn forms_from(&self, border: f64) -> f64 {
        if border >= REACH {
            return f64::INFINITY;
        }
        let (from, over) = self.own_reach();
        (border - (from + 0.6 * over)).max(0.0)
    }
}

/// What a biome's own field adds to the relief.
#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Own {
    /// Nothing: the relief is its ground.
    #[default]
    None,
    /// This share of how far its field lies from its level.
    Share(f64),
    /// Its field takes the relief's place away from its borders: a ground of set heights (flat
    /// levels by the water, terraces, plots).
    Held,
}

/// What the relief is at a point, as far as it changes slowly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Node {
    /// The lands' numbers there, mixed ([`Land::mixed`]).
    mixed: [f64; MIXED],
    /// The blocks to the nearest ground of another path, up to [`REACH`].
    pub(crate) border: f64,
    /// In a land zone the blocks to the sea, in a sea's to the land, up to [`REACH`].
    pub(crate) coast: f64,
    /// How steep the coast rises, 0 a beach to 1 a cliff.
    cliff: f64,
}

impl Node {
    /// The node with the coast `coast` blocks away.
    pub(crate) fn at_coast(self, coast: f64) -> Self {
        Self { coast, ..self }
    }

    /// How much rain falls there ([`Land::wet`]).
    pub(crate) fn wet(&self) -> f64 {
        self.mixed[9]
    }

    /// Whether the land there, or nearest to there, is a frozen one.
    pub(crate) fn frozen(&self) -> bool {
        self.mixed[14] > 0.5
    }

    /// The node between four, each axis' share in `t`.
    pub(crate) fn between(nodes: [&Self; 4], [tx, tz]: [f64; 2]) -> Self {
        let shares = [
            (1.0 - tx) * (1.0 - tz),
            (1.0 - tx) * tz,
            tx * (1.0 - tz),
            tx * tz,
        ];
        let mix = |of: &dyn Fn(&Self) -> f64| -> f64 {
            nodes
                .iter()
                .zip(shares)
                .map(|(node, share)| share * of(node))
                .sum()
        };
        Self {
            mixed: std::array::from_fn(|k| mix(&|n| n.mixed[k])),
            border: mix(&|n| n.border),
            coast: mix(&|n| n.coast),
            cliff: mix(&|n| n.cliff),
        }
    }
}

/// How much a zone `distance` blocks away weighs in the mix, a column's own weighing 1.
pub(crate) fn weight(distance: f64) -> f64 {
    let end = detmath::exp(-FALL);
    ((detmath::exp(-FALL * distance / REACH) - end) / (1.0 - end)).max(0.0)
}

/// The relief of a world.
#[derive(Debug, Clone)]
pub(crate) struct Relief {
    seed: u64,
    /// How far up its height the land is, by how far inland it lies over [`LAND_OVER`].
    beach: Curve,
    cliff: Curve,
}

const FLANKS: Eroded = Eroded {
    wave: 82.0,
    octaves: 5,
    wear: 0.3,
};
const COASTS: Swell = Swell {
    wave: 260.0,
    octaves: 2,
};

impl Relief {
    pub(crate) fn new(seed: u64) -> Self {
        let curve = |points: &[[f64; 2]]| {
            Curve::try_from(points.to_vec()).unwrap_or_else(|error| panic!("the relief: {error}"))
        };
        Self {
            seed,
            beach: curve(&[
                [0.06, 0.0],
                [0.2, 0.05],
                [0.45, 0.4],
                [0.8, 0.92],
                [1.0, 1.0],
            ]),
            cliff: curve(&[
                [0.06, 0.0],
                [0.12, 0.08],
                [0.3, 0.7],
                [0.6, 0.96],
                [0.9, 1.0],
            ]),
        }
    }

    fn noise(&self, salt: u64, wave: f64, octaves: u32, [x, z]: [f64; 2]) -> f64 {
        Swell { wave, octaves }.at(mix(self.seed ^ salt), x, z)
    }

    /// The node at `(x, z)`, its lands' numbers `mixed` and its distances to another path's ground
    /// and to the coast given.
    pub(crate) fn node(
        &self,
        x: f64,
        z: f64,
        mixed: [f64; MIXED],
        border: f64,
        coast: f64,
    ) -> Node {
        Node {
            mixed,
            border,
            coast,
            cliff: smoothstep((COASTS.at(mix(self.seed ^ COAST), x, z) - 0.12) / 0.25),
        }
    }

    /// The ground of `forms` (a node's mixed numbers) on land `high` over the sea.
    fn formed(&self, forms: &[f64; MIXED], high: f64, at: [f64; 2]) -> f64 {
        let [
            worn,
            worn_up,
            crags,
            crags_up,
            downs,
            mounds,
            dunes,
            terraces,
            shelves,
            ..,
        ] = *forms;
        let up = smoothstep((high - MOUNTAIN_FROM) / MOUNTAIN_OVER);
        let mut height = high;
        // Too low a form is not drawn: most lands have three or four.
        let shown = |form: f64| form > 0.15;
        let worn = worn + worn_up * up;
        if shown(worn) {
            height += worn * FLANKS.at(mix(self.seed ^ WORN), at[0], at[1]);
        }
        let crags = crags + crags_up * up;
        if shown(crags) {
            let (line, _) = sloped(mix(self.seed ^ CRAGS), at[0], at[1], 62.0);
            height += crags * (0.7 - 2.0 * (line * line + 0.002).sqrt());
        }
        if shown(downs) {
            height += downs * self.noise(DOWNS, 110.0, 2, at);
        }
        if shown(mounds) {
            height += mounds * self.knolls(at);
        }
        if shown(dunes) {
            height += dunes * self.dunes(at);
        }
        let towers = forms[11];
        if shown(towers) {
            height += towers * self.towers(at);
        }
        let rifts = forms[12];
        if shown(rifts) {
            height -= rifts * self.rifts(at);
        }
        if shown(shelves) {
            let shelf = smoothstep((high - 14.0) / 16.0) * (1.0 - smoothstep((high - 38.0) / 34.0));
            height += shelves * shelf;
        }
        if terraces > 0.02 {
            const STEP: f64 = 6.0;
            // The steps' edges wander up and down, so that they are no contour lines.
            let from = height + 2.5 * self.noise(TERRACES, 70.0, 2, at);
            let step = from / STEP;
            let into = step - step.floor();
            let stepped = STEP * (step.floor() + smoothstep((into - 0.5) * 3.0 + 0.5));
            height += terraces * (stepped - from);
        }
        height
    }

    /// Round knolls that rise at once from the ground between them, 0 to 1.
    fn knolls(&self, at: [f64; 2]) -> f64 {
        smoothstep((self.noise(MOUNDS, 50.0, 2, at) - 0.2) / 0.22)
    }

    /// Massifs with steep sides and uneven tops, 0 between them and up to 1 on the needles that
    /// stand on them.
    fn towers(&self, at: [f64; 2]) -> f64 {
        let massif = smoothstep((self.noise(TOWERS, 210.0, 3, at) - 0.10) / 0.14);
        if massif <= 0.0 {
            return 0.0;
        }
        let needle = smoothstep((self.noise(TOWERS ^ 1, 52.0, 2, at) - 0.05) / 0.16);
        let uneven = 0.85 + 0.3 * self.noise(TOWERS ^ 2, 90.0, 2, at);
        massif * uneven * (0.55 + 0.45 * needle)
    }

    /// Rifts a few blocks wide that wind through the ice, in fields of their own: 1 in one, else 0.
    fn rifts(&self, at: [f64; 2]) -> f64 {
        let field = smoothstep((self.noise(RIFTS, 330.0, 2, at) - 0.02) / 0.12);
        if field <= 0.0 {
            return 0.0;
        }
        let bent = [0, 1].map(|k| at[k] + 12.0 * self.noise(RIFTS ^ (k as u64 + 1), 46.0, 2, at));
        let (line, [dx, dz]) = sloped(mix(self.seed ^ RIFTS ^ 3), bent[0], bent[1], 128.0);
        // The blocks to the noise's zero line, to the first order.
        let away = line.abs() / dx.hypot(dz).max(1e-4);
        field * smoothstep((4.6 - away) / 2.2)
    }

    /// The sea's islands at `at`, `open` blocks from the nearest coast: their height, or what they
    /// leave of the sea's floor `floor`. Cays of bare sand, hilly islands, a few large ones with a
    /// peak, and rings of land around a lagoon.
    pub(crate) fn isles(&self, at: [f64; 2], open: f64, floor: f64) -> f64 {
        const CELL: f64 = 330.0;
        let mut highest = floor;
        let (ci, ck) = ((at[0] / CELL).floor(), (at[1] / CELL).floor());
        for (i, k) in (-1..=1).flat_map(|i| (-1..=1).map(move |k| (i, k))) {
            // Whole numbers of a few hundred: the conversions are exact.
            let (i, k) = (ci as i64 + i, ck as i64 + k);
            let cell = mix(self.seed ^ ISLES ^ mix(i as u64 ^ mix(k as u64)));
            let draw = |n: u64| (mix(cell ^ n) >> 11) as f64 / (1u64 << 53) as f64;
            let middle = [
                (i as f64 + 0.08 + 0.84 * draw(4)) * CELL,
                (k as f64 + 0.08 + 0.84 * draw(5)) * CELL,
            ];
            // They lie in groups, with open sea between.
            let group = smoothstep((self.noise(ISLES ^ 1, 1_050.0, 2, middle) + 0.16) / 0.34);
            if draw(0) > 0.12 + 0.82 * group {
                continue;
            }
            let kind = draw(1);
            // The radius, how high its hills stand and whether a lagoon lies in it.
            let (radius, hills, ring) = match kind {
                kind if kind < 0.30 => (22.0 + 26.0 * draw(2), 0.0, false),
                kind if kind < 0.74 => (58.0 + 44.0 * draw(2), 10.0 + 16.0 * draw(3), false),
                kind if kind < 0.93 => (105.0 + 45.0 * draw(2), 30.0 + 24.0 * draw(3), false),
                _ => (72.0 + 40.0 * draw(2), 2.0, true),
            };
            let (dx, dz) = (at[0] - middle[0], at[1] - middle[1]);
            // Longer one way than the other, and turned.
            let (cos, sin) = detmath::turn(draw(6));
            let long = 1.0 + 0.6 * draw(7);
            let (u, v) = ((dx * cos + dz * sin) / long, dz * cos - dx * sin);
            let far = u.hypot(v);
            if far > 1.7 * radius + 40.0 {
                continue;
            }
            let shape =
                |wave: f64, n: u64| Swell { wave, octaves: 2 }.at(mix(cell ^ n), at[0], at[1]);
            // Bays and capes: the radius swells and shrinks.
            let edge =
                radius * (1.0 + 0.42 * shape(1.1 * radius, 8) + 0.16 * shape(0.4 * radius, 9));
            let mut inside = edge - far;
            if ring {
                // The land is a band with gaps, the lagoon within it.
                let band = 0.17 * radius * (1.1 + 1.6 * shape(0.9 * radius, 10));
                inside = band - (far - 0.74 * edge).abs();
            }
            // None grows onto the coast.
            let inside = inside - 1.8 * (98.0 - open).max(0.0);
            let height = if inside <= 0.0 {
                SHORE - 0.8 + 0.42 * inside
            } else {
                let up = smoothstep((inside - 7.0) / (0.62 * radius));
                let uneven = 0.75 + 0.5 * shape(46.0, 11);
                SHORE - 0.8 + (0.16 * inside).min(2.4) + hills * up * uneven
            };
            highest = highest.max(height);
        }
        highest
    }

    /// A desert's sand, 0 to about 2.2: long ridges along a wind that turns slowly, up over most of
    /// their width and down their lee, and smaller ones between and on them.
    fn dunes(&self, at: [f64; 2]) -> f64 {
        let ridge = |wave: f64, bends: f64, salt: u64| {
            let bent = bends * self.noise(DUNES ^ salt, 2.8 * wave, 2, at);
            let along = (0.8 * at[0] + 0.6 * at[1] + bent) / wave;
            let t = along - along.floor();
            smoothstep(if t < 0.72 { t / 0.72 } else { (1.0 - t) / 0.28 })
        };
        let high =
            |salt: u64| (0.65 + 0.7 * self.noise(DUNES ^ salt, 190.0, 2, at)).clamp(0.0, 1.2);
        0.6 * high(1) * ridge(46.0, 26.0, 0) + 1.4 * high(2) * ridge(128.0, 90.0, 3)
    }

    /// The land's height at `(x, z)` on `map`, `node` what the nodes give there; `land` its zone's
    /// row and `field` its own field, read where it shows.
    pub(crate) fn land(
        &self,
        map: &Atlas,
        node: &Node,
        at: [f64; 2],
        land: &Land,
        field: impl FnOnce() -> f64,
    ) -> f64 {
        let mut high = map.height(at[0], at[1]).max(0.0);
        if high > PRESSED_FROM {
            let over = (high - PRESSED_FROM) / PRESSED_TO;
            high = PRESSED_FROM + PRESSED_TO * (1.0 - detmath::exp(-over));
        }
        // A land may be lower than its ranges would have it, the more the higher they stand.
        let tall = node.mixed[13];
        high *= 1.0 - (1.0 - tall) * smoothstep(high / 45.0);
        // Dry ground stands over the sea's level; what lies lower is a biome's own.
        let mut height = (SHORE - 0.5 + self.formed(&node.mixed, high, at)).max(SHORE);
        let (from, over) = land.own_reach();
        let inside = smoothstep((node.border - from) / over);
        if inside > 0.0 {
            match land.own {
                Own::None => {}
                Own::Share(share) => height += inside * share * (field() - land.level),
                Own::Held => {
                    let own = field();
                    // Knolls on its dry ground, off what lies low under its pools.
                    let dry = smoothstep((own - land.level + 1.5) / 2.0);
                    let knolls = if land.forms.mounds > 0.15 && dry > 0.0 {
                        land.forms.mounds * dry * self.knolls(at)
                    } else {
                        0.0
                    };
                    height += inside * (own + knolls - height);
                }
            }
        }
        if node.coast >= REACH {
            return height;
        }
        // Ground by the water stands over it; farther in it may lie lower.
        let least = SHORE - 40.0 * smoothstep((node.coast - DRY_TO) / 40.0);
        let inland = node.coast / LAND_OVER;
        let (beach, cliff) = (self.beach.at(inland), self.cliff.at(inland));
        SHORE + (beach + 0.6 * (cliff - beach) * node.cliff) * (height.max(least) - SHORE)
    }

    /// `height` at `(x, z)` with the valley of `map`'s nearest river or lake cut into it, and how
    /// far its water lies; `pools` as the land's row says ([`Land::pools`]).
    pub(crate) fn river(&self, map: &Atlas, height: f64, pools: bool, at: [f64; 2]) -> (f64, f64) {
        // How much of a fjord's walls stand there.
        let walls = map.raised(at[0], at[1]);
        // The banks bend a little more than the river's line.
        let bent = [RIVER_X, RIVER_Z].map(|salt| 9.0 * self.noise(salt, 64.0, 2, at));
        let Some((away, half)) = map.water(at[0] + bent[0], at[1] + bent[1]) else {
            return (height, f64::INFINITY);
        };
        // A fjord's water is broad.
        let (away, half) = (away - 7.0 * walls, half + 7.0 * walls);
        if away <= 0.0 {
            // A brook is shallow, a wide river deep.
            let depth = RIVER_DEPTH.min(1.0 + 0.7 * half) - 1.0;
            let bed = SHORE - 1.6 - depth * smoothstep(-1.6 * away / half.min(12.0));
            return (bed.min(height), away);
        }
        // A low bank, a gentle floor, then flanks that steepen: here wide, there a gorge.
        let open = 0.5 + 0.5 * self.noise(BANKS, 240.0, 1, at).clamp(-1.0, 1.0);
        let flank = 0.24 + 0.24 * (1.0 - open);
        let bank = SHORE + 0.4 + (away - 2.0).max(0.0) * flank + 0.006 * away * away;
        // Low ground beside it rises to a levee, so that the water stays in its bed.
        let height = if pools {
            height
        } else {
            height.max(SHORE - (away - 6.0).max(0.0) * 0.6)
        };
        // The valley ends where the map's own begins.
        let (from, over) = (
            14.0 - 5.0 * walls,
            super::atlas::RIVER_REACH - 16.0 - 20.0 * walls,
        );
        let eased = smoothstep((away - from) / over);
        let cut = bank + (height - bank).max(0.0) * eased;
        (cut.min(height), away)
    }

    /// The pond drawn in the square `cell`, before its ground is read: its middle and radius.
    pub(crate) fn pond_drawn(&self, cell: [i32; 2]) -> Option<([f64; 2], f64)> {
        // The two's complement bits of the coordinates.
        let word = |k: u64| {
            let at = mix(cell[0] as u64 ^ mix(cell[1] as u64 ^ mix(k)));
            (mix(self.seed ^ PONDS ^ at) >> 11) as f64 / (1u64 << 53) as f64
        };
        if word(0) >= POND_CHANCE {
            return None;
        }
        let spread = |u: f64| 0.2 + 0.6 * u;
        let side = f64::from(POND_CELL);
        let middle =
            [0, 1].map(|axis| (f64::from(cell[axis]) + spread(word(1 + axis as u64))) * side);
        let radius = POND_RADIUS[0] + (POND_RADIUS[1] - POND_RADIUS[0]) * word(3) * word(3);
        Some((middle, radius))
    }

    /// An uneven edge for rock over soil, about -1 to 1.
    pub(crate) fn ragged(&self, at: [f64; 2]) -> f64 {
        self.noise(SNOW ^ 1, 38.0, 2, at)
    }

    /// Whether snow lies at `(x, z)` on ground `height` high.
    pub(crate) fn snowy(&self, x: f64, z: f64, height: i32) -> bool {
        let height = f64::from(height);
        height > SNOW_LINE - 1.3 * SNOW_WANDERS
            && height > SNOW_LINE + SNOW_WANDERS * self.noise(SNOW, 90.0, 2, [x, z])
    }

    /// How far out from a frozen land's coast its sea is ice at `at`, in blocks: an uneven edge,
    /// with bays and tongues.
    pub(crate) fn ice_out(&self, at: [f64; 2]) -> f64 {
        30.0 + 20.0 * self.noise(CAPES ^ 2, 84.0, 2, at) + 7.0 * self.noise(CAPES ^ 3, 21.0, 2, at)
    }

    /// How far `at` lies inside the land, in blocks, negative in the sea: by its zone `coast`
    /// blocks, but near the shore by the map's rounder outline, with bays and capes.
    pub(crate) fn inland(&self, map: &Atlas, coast: f64, at: [f64; 2]) -> f64 {
        if coast.abs() >= 75.0 {
            return coast;
        }
        let round = map.shore(at[0], at[1])
            + 17.0 * self.noise(CAPES, 130.0, 2, at)
            + 4.0 * self.noise(CAPES ^ 1, 34.0, 1, at);
        let own = smoothstep((coast.abs() - 35.0) / 40.0);
        round + own * (coast - round)
    }

    /// The sea's floor at `node`, `field` its zone's own there: under the water a few blocks out,
    /// so that no flat of sand lies before the beach.
    pub(crate) fn sea(node: &Node, field: f64) -> f64 {
        let out = ((node.coast - 1.0) / SEA_OVER).clamp(0.0, 1.0);
        SHORE + (0.6 * out + 0.4 * smoothstep(out)) * (field - SHORE)
    }
}

/// A pond on the ground: its middle, its radius and its water's top.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Pond {
    pub(crate) middle: [f64; 2],
    pub(crate) radius: f64,
    pub(crate) top: i32,
    shape: u64,
}

impl Pond {
    /// The points its ground is read at: its middle and around its rim.
    pub(crate) fn points(middle: [f64; 2], radius: f64) -> [[f64; 2]; 17] {
        std::array::from_fn(|k| {
            if k == 0 {
                return middle;
            }
            // Two rings of eight, at its shore and at its rim's end.
            let (cos, sin) = detmath::turn((k % 8) as f64 / 8.0);
            let side = if k % 2 == 0 { 1.0 } else { -1.0 };
            let out = radius * if k <= 8 { 1.0 } else { POND_RIM };
            [middle[0] + side * cos * out, middle[1] + side * sin * out]
        })
    }

    /// The pond of `middle` and `radius` on ground of `heights` at its [`Pond::points`], where that
    /// is even enough.
    pub(crate) fn on(middle: [f64; 2], radius: f64, heights: &[f64], seed: u64) -> Option<Self> {
        let low = heights.iter().copied().fold(f64::INFINITY, f64::min);
        let high = heights.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        (high - low <= 6.0 && low >= SHORE + 4.0).then(|| Self {
            middle,
            radius,
            // Within the world's height: the conversion is exact.
            top: low.floor() as i32 - 1,
            shape: mix(seed ^ PONDS ^ middle[0].to_bits() ^ middle[1].to_bits().rotate_left(17)),
        })
    }

    /// How far out of its middle `(x, z)` lies, 1 on its shore.
    fn out(&self, [x, z]: [f64; 2]) -> f64 {
        let (dx, dz) = (x - self.middle[0], z - self.middle[1]);
        let far = (dx * dx + dz * dz).sqrt() / self.radius;
        if far > 2.0 * POND_RIM {
            return far;
        }
        let wobble = Swell {
            wave: self.radius * 1.3,
            octaves: 2,
        };
        far * (1.0 + 0.3 * wobble.at(self.shape, x, z))
    }

    /// `height` at `at` with the pond in it, and whether its water lies there; none out of its
    /// reach.
    pub(crate) fn lay(&self, height: f64, at: [f64; 2]) -> Option<(f64, bool)> {
        let out = self.out(at);
        if out >= POND_RIM {
            return None;
        }
        let top = f64::from(self.top);
        if out < 1.0 {
            let depth = 1.0 + (1.0 + self.radius / 7.0) * smoothstep(1.7 * (1.0 - out));
            return Some((height.min(top - depth), true));
        }
        // The shore holds the water, a block over it, and eases into the ground.
        let eased = smoothstep((out - 1.12) / (POND_RIM - 1.12));
        let shore = top + 1.0;
        Some(((shore + eased * (height - shore)).max(shore), false))
    }

    /// Whether it or its rim comes within `margin` blocks of the box from `low` to `high`.
    pub(crate) fn meets(&self, low: [i32; 2], high: [i32; 2], margin: f64) -> bool {
        let reach = self.radius * POND_RIM * 1.3 + margin;
        (0..2).all(|axis| {
            self.middle[axis] + reach >= f64::from(low[axis])
                && self.middle[axis] - reach <= f64::from(high[axis])
        })
    }
}

/// How far inside the ground of its own forms a column `away` blocks from a river's water lies.
pub(crate) fn off_river(away: f64) -> f64 {
    (away - RIVER_CLEAR).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_fall_from_one_to_none() {
        assert!((weight(0.0) - 1.0).abs() < 1e-12);
        assert_eq!(weight(REACH), 0.0);
        assert!((1..100).all(|d| weight(f64::from(d)) < weight(f64::from(d - 1))));
    }

    #[test]
    fn a_world_has_ranges_and_rivers_that_reach_the_sea() {
        use crate::adventure::shapes::atlas::Spot;
        let land = Land {
            level: 100.0,
            rise: 16.0,
            hills: 1.0,
            mountains: 1.0,
            even: 0.0,
            forms: Forms::default(),
            pull: 1.0,
            wet: 1.0,
            rivers: Rivers::Own,
            pools: false,
            frozen: false,
            coast: None,
            beach: true,
            raised: 0.0,
            tall: 1.0,
            volcano: false,
            snow: true,
            own: Own::None,
        };
        let island = |x: f64, z: f64| {
            if x.hypot(z) < 2_400.0 {
                Spot::Land(land)
            } else {
                Spot::Sea
            }
        };
        let map = Atlas::new(7, 3_000.0, island);
        let relief = Relief::new(7);
        let inside = |v: i32| f64::from(v * 40 - 2_000);
        let (mut high, mut wet, mut mouths) = (0.0f64, 0, 0);
        for (i, k) in (0..100).flat_map(|i| (0..100).map(move |k| (i, k))) {
            high = high.max(map.height(inside(i), inside(k)));
            wet += usize::from(
                map.water(inside(i), inside(k))
                    .is_some_and(|(away, _)| away < 0.0),
            );
        }
        assert!(high > 90.0, "{high}");
        assert!(wet > 20, "{wet}");
        // Along the shore the rivers' mouths, as wide as a river is there.
        for n in 0..4_000 {
            let (cos, sin) = detmath::turn(f64::from(n) / 2_000.0);
            let side = if n < 2_000 { 2_390.0 } else { -2_390.0 };
            mouths += usize::from(
                map.water(side * cos, side * sin)
                    .is_some_and(|(away, _)| away < 0.0),
            );
        }
        assert!(mouths > 3, "{mouths}");
        // The shore: land and sea meet a block over the water, whatever stands behind.
        let node = relief.node(0.0, 0.0, land.mixed(), 0.0, 0.0);
        assert_eq!(relief.land(&map, &node, [0.0, 0.0], &land, || 20.0), SHORE);
        assert_eq!(Relief::sea(&node, 20.0), SHORE);
    }
}
