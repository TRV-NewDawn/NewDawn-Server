//! Cornerstone lots in an adventure world's ground: the map columns
//! its plots stand on ([`crate::PlotSpec`]), each a pit filled with the cornerstone base.

use std::cell::Cell as Flag;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use libretrv_content::kiwi::Cell;
use serde::Deserialize;

use super::dungeons::CLEAR_MARGIN;
use super::shapes::GroundCtx;
use super::underground::unit;
use super::{AdventureGround, PLATEAU_RADIUS, PLATEAU_RAMP, PointMap, solid};
use crate::columns::{COLUMN_EDGE, FNV_START, column_origin, fnv};
use crate::cornerstone::PlotSpec;
use crate::data::Data;
use crate::ground_pool::share_out;
use crate::worldgen::mix;
use crate::worlds::{Realm, ZoneRole};

/// The cells of the cornerstone base under a lot's floor (51-cell stacks in every lot
/// of the captures).
pub const LOT_DEPTH: i32 = 51;

/// The version of where lots lie and stand, in their digest and so in the terrain's profile id:
/// stored edits sit on them (2: floors sink on slopes).
const LOTS_VERSION: u32 = 2;

/// The cornerstone base, kind 6 value 0 (all but 50 of the captures' 1.6 million).
pub const LOT_BASE: Cell = solid(6, 0);

/// Where a lot's ground is read, along each axis of its column: its quarters and middle.
const SAMPLES: [i32; 3] = [4, 8, 11];

/// How far out of a lot's edge the ground outside is read, in blocks.
const OUTSIDE: i32 = 2;

/// How far a lot's floor may stand over the ground just outside its lowest side, in blocks: the
/// captures' bound on the floor less the median ground outside, held on every side.
const RISE: i32 = 2;

/// How far a sunk lot's floor may lie under the median ground just outside it, in blocks
/// (the deepest of the capture's 582 lots).
const SUNK: i32 = 31;

/// The facings in the order a tie of the ground outside goes, the most common first (captured:
/// 40, 25, 18 and 8 of the captures' 91 adventure plots).
const FACINGS: [u8; 4] = [1, 3, 0, 2];

/// The version of where a gem world's lots lie and stand, in their digest ([`LotRules`]).
const GEM_LOTS_VERSION: u32 = 1;

/// How far out of a gem world's lot its ring and sides are read, in blocks (the 1 to 2
/// block ring).
const GEM_RING: i32 = 2;

/// The neighbours a gem world's lot keeps clear of: none touches another, corners too.
const GEM_NEIGHBOURS: i32 = 8;

/// Where a gem world's cornerstone lots lie (its file's `placement.lots`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LotRules {
    /// The shares of a zone's map columns each of its f9 layers makes lots of, by the layer's
    /// path.
    pub layers: BTreeMap<String, LotShares>,
    /// The least and the most top of a lot's base.
    pub top: [i32; 2],
    /// How far inside its hex's straight cell a lot's centre lies at least.
    pub inset: f64,
    /// How far from a Large's square's centre a lot's centre lies at least, the larger of x and z.
    pub large_clear: i32,
    /// How far from a dungeon's map record a lot's centre lies at least.
    pub record_clear: f64,
    #[serde(rename = "src")]
    _src: String,
}

/// The shares of the low map columns a lot layer makes lots of.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LotShares {
    /// Of those whose ring holds no sea.
    #[serde(default)]
    pub dry: f64,
    /// Of those whose ring holds some.
    #[serde(default)]
    pub wet: f64,
    #[serde(rename = "src")]
    _src: String,
}

/// The version of where an island world's lots lie and stand, in their digest ([`IslandLots`]).
const ISLAND_LOTS_VERSION: u32 = 1;

/// Where an island world's cornerstone lots lie (its file's `placement.island_lots`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IslandLots {
    /// Each cornerstone layer's rows, by the layer's path.
    pub layers: BTreeMap<String, IslandLayer>,
    #[serde(rename = "src")]
    _src: String,
}

/// A cornerstone layer's rows, by the biome of the ground they lie on.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IslandLayer {
    /// On a zone's own ground.
    #[serde(default)]
    pub rows: BTreeMap<String, IslandRow>,
    /// On an alternate ground.
    #[serde(default)]
    pub alt: BTreeMap<String, IslandRow>,
}

/// How an island ground's lots lie and stand.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IslandRow {
    /// The chance a map column is a lot, a point of the lattice on a lattice.
    pub share: f64,
    /// Whether its lots lie on the lattice.
    #[serde(default)]
    pub lattice: bool,
    /// How far around a lot its ground holds land at least, in blocks.
    #[serde(default)]
    pub margin: i32,
    /// How far around a lot its tops are read, in blocks.
    pub ring: i32,
    /// The share of those tops under its base's top before the offset (0.5 their median).
    pub stat: f64,
    /// The offsets of its base's top from the stat, each with its weight.
    pub offsets: BTreeMap<i32, f64>,
    /// The least share of its ring on land.
    #[serde(default)]
    pub ring_land: f64,
    /// Whether its lots lie on the low ground under a pond plate.
    #[serde(default)]
    pub through_plates: bool,
    #[serde(rename = "src")]
    _src: String,
}

/// A lot: its plot's floor and facing ([`PlotSpec`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Lot {
    pub(super) floor: i32,
    pub(super) facing: u8,
}

/// Which map columns of a ground may hold a lot: for most of them one draw tells that they do not.
#[derive(Debug, Default)]
enum Sites {
    /// None.
    #[default]
    None,
    /// Those of an air world, all found.
    Found(PointMap<(i32, i32), Lot>),
    /// A land world's: per zone the threshold its draws lie under, and the highest of them.
    Land(Vec<f64>, f64),
    /// A gem world's: its rules, per zone the thresholds of a dry ring and of a wet one, and the
    /// highest.
    Gem(&'static LotRules, Vec<[f64; 2]>, f64),
    /// An island world's: its rules, and the highest threshold off its lattices.
    Island(&'static IslandLots, f64),
}

/// The lots of a ground, and the digest of their version and the shares drawn with. Whether a map
/// column holds one is found out when it is first asked for, and kept: a world has thousands.
#[derive(Debug, Default)]
pub(super) struct Lots {
    sites: Sites,
    /// The lots found out on their ground so far; a gem world's, before their neighbours are read.
    tried: Mutex<PointMap<(i32, i32), Option<Lot>>>,
    found: Mutex<PointMap<(i32, i32), Option<Lot>>>,
    digest: Option<u64>,
}

thread_local! {
    /// Whether the thread finds out a lot: the ground it reads then is one without lots.
    static FINDING: Flag<bool> = const { Flag::new(false) };
}

impl Lots {
    /// The digest of their version and the shares, `None` for a ground without lots drawn.
    pub(super) fn digest(&self) -> Option<u64> {
        self.digest
    }
}

impl AdventureGround {
    /// The ground with its cornerstone lots, by `data`'s shares. It reads the
    /// dungeons, so it comes after [`AdventureGround::with_dungeons`] and
    /// [`AdventureGround::with_placed`].
    #[must_use]
    pub fn with_lots(mut self, data: &Data) -> Self {
        if let Some(rules) = self
            .gem_rules()
            .and_then(|rules| rules.island_lots.as_ref())
        {
            return self.with_island_lots(rules);
        }
        if let Some(rules) = self.gem_rules().and_then(|rules| rules.lots.as_ref()) {
            return self.with_gem_lots(rules);
        }
        let shares: Vec<f64> = self
            .recipe
            .zones
            .iter()
            .map(|zone| match zone.role {
                // An adventure2 world's own starts have their biome's (the Everdark's and Geode
                // Topside's none, seen).
                ZoneRole::Start if zone.biome.is_adventure2() => data.lots(zone.biome),
                ZoneRole::Start if self.recipe.realm != Realm::Sky => data.starting_lots(),
                _ => data.lots(zone.biome),
            })
            .collect();
        let mut digest = FNV_START;
        fnv(&mut digest, &LOTS_VERSION.to_le_bytes());
        for share in &shares {
            fnv(&mut digest, &share.to_bits().to_le_bytes());
        }
        let thresholds: Vec<f64> = shares.iter().map(|&share| threshold(share)).collect();
        let most = thresholds.iter().fold(0.0, |a: f64, &b| a.max(b));
        let sky = self.sky.clone();
        self.lots = Arc::new(Lots {
            sites: Sites::Land(thresholds, most),
            digest: Some(digest),
            ..Lots::default()
        });
        // The Sky Realm's ground holds its lots' floors, so that they are all found at once. Its
        // zones run on without end: its lots lie within its reach of the spawn.
        if let Some(sky) = sky {
            let reach = self
                .sky_slabs()
                .map(|slab| slab.lot_reach)
                .max()
                .unwrap_or(0) as f32;
            let spawn = self.spawn.map(|v| v as f32);
            let origins = self.lot_sites((spawn.map(|v| v - reach), spawn.map(|v| v + reach)));
            self.draw_dungeons(origins.len());
            let lots = share_out(&origins, |&origin| Some((origin, self.lot_at(origin)?)));
            let lots: Vec<([i32; 2], Lot)> = lots.into_iter().flatten().collect();
            let floors = lots.iter().map(|&(at, lot)| (at, lot.floor)).collect();
            self.sky = Some(Arc::new(
                super::sky::SkyGround::clone(&sky).with_lots(floors),
            ));
            self.lots = Arc::new(Lots {
                sites: Sites::Found(
                    lots.into_iter()
                        .map(|([x, z], lot)| ((x, z), lot))
                        .collect(),
                ),
                digest: Some(digest),
                ..Lots::default()
            });
        }
        self.forget();
        self
    }

    /// The ground with a gem world's lots by `rules`.
    fn with_gem_lots(mut self, rules: &'static LotRules) -> Self {
        let shares: Vec<[f64; 2]> = (self.recipe.zones.iter())
            .map(|zone| {
                (zone.layers.iter())
                    .filter_map(|layer| rules.layers.get(*layer))
                    .fold([0.0, 0.0], |[dry, wet], row| [dry + row.dry, wet + row.wet])
            })
            .collect();
        let mut digest = FNV_START;
        fnv(&mut digest, &GEM_LOTS_VERSION.to_le_bytes());
        fnv(&mut digest, format!("{rules:?}").as_bytes());
        let thresholds: Vec<[f64; 2]> = (shares.iter())
            .map(|pair| pair.map(|share| kept_threshold(share, GEM_NEIGHBOURS)))
            .collect();
        let most = thresholds.iter().flatten().fold(0.0, |a: f64, &b| a.max(b));
        self.lots = Arc::new(Lots {
            sites: Sites::Gem(rules, thresholds, most),
            digest: Some(digest),
            ..Lots::default()
        });
        self.forget();
        self
    }

    /// The ground with an island world's lots by `rules`.
    fn with_island_lots(mut self, rules: &'static IslandLots) -> Self {
        let mut digest = FNV_START;
        fnv(&mut digest, &ISLAND_LOTS_VERSION.to_le_bytes());
        fnv(&mut digest, format!("{rules:?}").as_bytes());
        // The highest draw a map column off the lattices may be a lot under: no other's row is read.
        let rows = rules
            .layers
            .values()
            .flat_map(|layer| layer.rows.values().chain(layer.alt.values()));
        let most = rows
            .filter(|row| !row.lattice)
            .fold(0.0, |most: f64, row| most.max(threshold(row.share)));
        self.lots = Arc::new(Lots {
            sites: Sites::Island(rules, most),
            digest: Some(digest),
            ..Lots::default()
        });
        self.forget();
        self
    }

    /// The draw of an island world's map column at `origin` where it lies under its row's share,
    /// and that row, its middle's ground's in its zone's layer ([`IslandRow`]).
    fn island_site(&self, [x, z]: [i32; 2]) -> Option<(f64, &'static IslandRow)> {
        let Sites::Island(rules, most) = self.lots.sites else {
            return None;
        };
        let (e, middle) = (COLUMN_EDGE, COLUMN_EDGE / 2);
        let draw = unit(mix(
            self.seed ^ mix(0x10_7502 ^ mix((x as u64) ^ mix(z as u64)))
        ));
        let (i, j) = (x.div_euclid(e), z.div_euclid(e));
        let on = j.rem_euclid(2) == 0 && (i + j.div_euclid(2)).rem_euclid(2) == 0;
        if draw >= most && !on {
            return None;
        }
        let land = self.sky.as_ref()?.land();
        let ground = land.ground_at(x + middle, z + middle)?;
        let zone = self.hosts[ground];
        let biome = land.biome_at(x + middle, z + middle)?;
        let layers = self.recipe.zones[zone].layers.iter();
        let row = (layers.filter_map(|layer| rules.layers.get(*layer))).find_map(|layer| {
            let rows = if ground == zone {
                &layer.rows
            } else {
                &layer.alt
            };
            rows.get(biome.name())
        })?;
        let under = if row.lattice {
            on && draw < row.share
        } else {
            draw < threshold(row.share)
        };
        under.then_some((draw, row))
    }

    /// The lot of the map column at `origin` in an island world by `row`.
    fn island_lot_at(
        &self,
        sky: &super::sky::SkyGround,
        [x, z]: [i32; 2],
        row: &IslandRow,
    ) -> Option<Lot> {
        let land = sky.land();
        let (last, middle) = (COLUMN_EDGE - 1, COLUMN_EDGE / 2);
        let own = land.ground_at(x + middle, z + middle);
        // The ground's top at a block column of its own ground, liquids aside. Where the row lays
        // through plates, it is the low ground's under a plate (the plate's lowest cell over the
        // first gap down). None over the void, on another ground (a lot stands in its own, and
        // reads no other's) or on a plate otherwise.
        let ground = |x: i32, z: i32| -> Option<i32> {
            if land.ground_at(x, z) != own {
                return None;
            }
            let column = land.column(x, z);
            let solid = column
                .iter()
                .filter(|(_, cell)| !crate::block_kinds::liquid(cell.kind));
            let solid: Vec<i32> = solid.map(|&(y, _)| y).collect();
            if !land.plated(x, z) {
                return solid.last().copied();
            }
            let gap = solid.windows(2).rev().find(|pair| pair[1] > pair[0] + 1);
            gap.filter(|_| row.through_plates).map(|pair| pair[0])
        };
        let inside = SAMPLES
            .iter()
            .flat_map(|&i| SAMPLES.map(|j| [x + i, z + j]));
        if !inside.into_iter().all(|[x, z]| ground(x, z).is_some()) {
            return None;
        }
        // The square `out` blocks outside it: each side's points every 4 blocks from the side's
        // first column to its last, its corners apart.
        let square = |out: i32| {
            let along = (0..COLUMN_EDGE).step_by(4).chain([last]);
            along.flat_map(move |i| {
                [
                    [x + i, z - out],
                    [x - out, z + i],
                    [x + i, z + last + out],
                    [x + last + out, z + i],
                ]
            })
        };
        if !self.lot_site_clear([x, z]) {
            return None;
        }
        // The ring `margin` out on land, read at its corners and its sides' middles (a
        // block column near an outline is the dearest to read).
        let (m0, m1, m) = (-row.margin, last + row.margin, middle);
        let mut margin = [
            [m0, m0],
            [m0, m1],
            [m1, m0],
            [m1, m1],
            [m0, m],
            [m1, m],
            [m, m0],
            [m, m1],
        ]
        .into_iter()
        .map(|[dx, dz]| [x + dx, z + dz]);
        if row.margin > 0 && !margin.all(|[x, z]| ground(x, z).is_some()) {
            return None;
        }
        // The ring `ring` wide (at 1 and 2, then every other block out), its points' tops by side.
        let outs = [1, 2].into_iter().chain((4..=row.ring).step_by(2));
        let mut by_side: [Vec<i32>; 4] = Default::default();
        let (mut tops, mut read) = (Vec::new(), 0);
        for out in outs.filter(|&out| out <= row.ring.max(2)) {
            for (k, [px, pz]) in square(out).enumerate() {
                let top = ground(px, pz);
                by_side[k % 4].push(top.unwrap_or(-1));
                if out <= row.ring {
                    read += 1;
                    tops.extend(top);
                }
            }
        }
        // A ring of a few dozen points: the conversions are exact.
        if tops.is_empty() || (tops.len() as f64) < row.ring_land * f64::from(read) {
            return None;
        }
        tops.sort_unstable();
        let stat = tops[((tops.len() - 1) as f64 * row.stat).round() as usize];
        let total: f64 = row.offsets.values().sum();
        let mut left = total
            * unit(mix(
                self.seed ^ mix(0x10_7503 ^ mix((x as u64) ^ mix(z as u64)))
            ));
        let offset = (row.offsets.iter()).find_map(|(&offset, &weight)| {
            left -= weight;
            (left < 0.0).then_some(offset)
        });
        let top = stat + offset.unwrap_or(0);
        // Each side's median just outside it (by facing: low z, low x, high z, high x), the void
        // lowest, in `FACINGS`' order.
        let sides = FACINGS.map(|facing| {
            let side = &mut by_side[usize::from(facing)];
            side.sort_unstable();
            side[side.len() / 2]
        });
        let (side, _) = sides.iter().enumerate().min_by_key(|&(_, &y)| y)?;
        let floor = top + 1;
        (LOT_DEPTH..256).contains(&floor).then_some(Lot {
            floor,
            facing: FACINGS[side],
        })
    }

    /// The block columns of the cells of a zone that `lots` holds, two hexes wide around their
    /// sites: its lowest corner and its highest.
    fn lot_area(&self, lots: impl Fn(usize) -> bool) -> ([f32; 2], [f32; 2]) {
        let size = self.layout.hex_size().map(|edge| 2.0 * edge);
        let (mut low, mut high) = ([f32::MAX; 2], [f32::MIN; 2]);
        for (&hex, &ground) in &self.zones {
            if ground.is_some_and(|ground| lots(self.hosts[ground])) {
                let site = self.layout.site(hex);
                for axis in 0..2 {
                    low[axis] = low[axis].min(site[axis] - size[axis]);
                    high[axis] = high[axis].max(site[axis] + size[axis]);
                }
            }
        }
        (low, high)
    }

    /// The plots of its lots, by their columns' origins: finds out every lot of the world.
    #[must_use]
    pub fn plots(&self) -> Vec<PlotSpec> {
        let mut origins: Vec<[i32; 2]> = match &self.lots.sites {
            Sites::None => Vec::new(),
            Sites::Found(lots) => lots.keys().map(|&(x, z)| [x, z]).collect(),
            Sites::Land(thresholds, _) => {
                self.lot_sites(self.lot_area(|zone| thresholds[zone] > 0.0))
            }
            Sites::Gem(_, thresholds, _) => self
                .lot_sites(self.lot_area(|zone| thresholds[zone].iter().any(|&share| share > 0.0))),
            Sites::Island(rules, _) => {
                let listed = |zone: usize| {
                    let mut layers = self.recipe.zones[zone].layers.iter();
                    layers.any(|layer| rules.layers.contains_key(*layer))
                };
                self.lot_sites(self.lot_area(listed))
            }
        };
        origins.sort_unstable();
        let plots = share_out(&origins, |&origin| self.plot_at(origin));
        plots.into_iter().flatten().collect()
    }

    /// The map columns from `low` to `high` that may hold a lot, as their draws have it.
    fn lot_sites(&self, (low, high): ([f32; 2], [f32; 2])) -> Vec<[i32; 2]> {
        // Within the zones' few rings: the conversions are exact after the floor.
        let [low, high] = [low, high].map(|at| at.map(|v| column_origin(v.floor() as i32, 0)[0]));
        let rows: Vec<i32> = (low[0]..=high[0]).step_by(COLUMN_EDGE as usize).collect();
        let found = share_out(&rows, |&x| {
            let along = (low[1]..=high[1]).step_by(COLUMN_EDGE as usize);
            along
                .map(|z| [x, z])
                .filter(|&at| self.lot_site(at))
                .collect::<Vec<_>>()
        });
        found.into_iter().flatten().collect()
    }

    /// Whether the map column at `origin` may hold a lot: its draw lies under its zone's threshold,
    /// and in a land world under those of the columns beside it.
    fn lot_site(&self, [x, z]: [i32; 2]) -> bool {
        match &self.lots.sites {
            Sites::None => false,
            Sites::Found(lots) => lots.contains_key(&(x, z)),
            Sites::Land(thresholds, most) => {
                let Some(draw) = self.lot_draw([x, z], thresholds, *most) else {
                    return false;
                };
                let e = COLUMN_EDGE;
                let beside = [[x - e, z], [x + e, z], [x, z - e], [x, z + e]];
                let over = |at: [i32; 2]| {
                    self.lot_draw(at, thresholds, *most)
                        .is_none_or(|other| other > draw)
                };
                beside.into_iter().all(over)
            }
            Sites::Gem(..) => self.gem_site([x, z]).is_some(),
            Sites::Island(..) => {
                let Some((draw, row)) = self.island_site([x, z]) else {
                    return false;
                };
                let e = COLUMN_EDGE;
                let beside = [[x - e, z], [x + e, z], [x, z - e], [x, z + e]];
                let over =
                    |at: [i32; 2]| self.island_site(at).is_none_or(|(other, _)| other > draw);
                row.lattice || beside.into_iter().all(over)
            }
        }
    }

    /// The draw of a gem world's map column at `origin` where it lies under one of its zone's
    /// thresholds, with those.
    fn gem_site(&self, [x, z]: [i32; 2]) -> Option<([f64; 2], f64)> {
        let Sites::Gem(_, thresholds, most) = &self.lots.sites else {
            return None;
        };
        let draw = unit(mix(
            self.seed ^ mix(0x10_7501 ^ mix((x as u64) ^ mix(z as u64)))
        ));
        if draw >= *most {
            return None;
        }
        let middle = COLUMN_EDGE / 2;
        let own = thresholds[self.zone_at(x + middle, z + middle)?];
        (draw < own[0].max(own[1])).then_some((own, draw))
    }

    /// The plot of the lot of the map column at `origin`, if it holds one.
    #[must_use]
    pub fn plot_at(&self, origin: [i32; 2]) -> Option<PlotSpec> {
        let lot = self.lot_of(origin[0], origin[1])?;
        Some(PlotSpec {
            origin,
            floor: lot.floor,
            facing: lot.facing,
        })
    }

    /// Whether it has no lot.
    #[must_use]
    pub fn plots_empty(&self) -> bool {
        match &self.lots.sites {
            Sites::None => true,
            Sites::Found(lots) => lots.is_empty(),
            Sites::Land(_, most) | Sites::Gem(_, _, most) => *most <= 0.0,
            Sites::Island(rules, _) => rules.layers.is_empty(),
        }
    }

    /// The lot whose column holds the block column `(x, z)`.
    pub(super) fn lot_of(&self, x: i32, z: i32) -> Option<Lot> {
        let [x, z] = column_origin(x, z);
        let draws = match &self.lots.sites {
            Sites::None => return None,
            Sites::Found(lots) => return lots.get(&(x, z)).copied(),
            // Most columns end here.
            Sites::Land(_, most) => {
                unit(mix(
                    self.seed ^ mix(0x10_7500 ^ mix((x as u64) ^ mix(z as u64)))
                )) < *most
            }
            Sites::Gem(_, _, most) => {
                unit(mix(
                    self.seed ^ mix(0x10_7501 ^ mix((x as u64) ^ mix(z as u64)))
                )) < *most
            }
            Sites::Island(..) => true,
        };
        if !draws || FINDING.get() {
            return None;
        }
        let kept = |lots: &Mutex<PointMap<(i32, i32), Option<Lot>>>| {
            (lots.lock().unwrap_or_else(PoisonError::into_inner))
                .get(&(x, z))
                .copied()
        };
        if let Some(found) = kept(&self.lots.found) {
            return found;
        }
        FINDING.set(true);
        let lot = if let Some((_, draw)) = self.gem_site([x, z]) {
            self.gem_lot_tried([x, z]).filter(|_| {
                let e = COLUMN_EDGE;
                let beside = [-e, 0, e]
                    .into_iter()
                    .flat_map(|dx| [-e, 0, e].map(|dz| [x + dx, z + dz]));
                // Of two beside each other the one of the lower draw stays.
                beside.filter(|&at| at != [x, z]).all(|at| {
                    let lower = self.gem_site(at).is_some_and(|(_, other)| other <= draw);
                    !lower || self.gem_lot_tried(at).is_none()
                })
            })
        } else if self.lot_site([x, z]) {
            match (self.island_site([x, z]), self.sky.as_ref()) {
                (Some((_, row)), Some(sky)) => self.island_lot_at(sky, [x, z], row),
                _ => self.lot_at([x, z]),
            }
        } else {
            None
        };
        FINDING.set(false);
        let mut found = self
            .lots
            .found
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        found.insert((x, z), lot);
        lot
    }

    /// The lot of a gem world's map column at `origin` where its ground takes one, its neighbours'
    /// not read.
    fn gem_lot_tried(&self, [x, z]: [i32; 2]) -> Option<Lot> {
        let (Some((thresholds, draw)), Sites::Gem(rules, ..)) =
            (self.gem_site([x, z]), &self.lots.sites)
        else {
            return None;
        };
        let tried = || {
            self.lots
                .tried
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        if let Some(&known) = tried().get(&(x, z)) {
            return known;
        }
        let lot = self.gem_lot_at([x, z], rules, thresholds, draw);
        tried().insert((x, z), lot);
        lot
    }

    /// The cornerstone base, where the block column `(x, z)` holds a lot's at `y`.
    pub(super) fn lot_cell(&self, x: i32, y: i32, z: i32) -> Option<Cell> {
        let lot = self.lot_of(x, z)?;
        (lot.floor - LOT_DEPTH..lot.floor)
            .contains(&y)
            .then_some(LOT_BASE)
    }

    /// The draw of the map column at `origin` when it is under its zone's threshold.
    /// `most` is the highest of `thresholds`: past it no zone is looked up.
    fn lot_draw(&self, [x, z]: [i32; 2], thresholds: &[f64], most: f64) -> Option<f64> {
        let middle = COLUMN_EDGE / 2;
        let draw = unit(mix(
            self.seed ^ mix(0x10_7500 ^ mix((x as u64) ^ mix(z as u64)))
        ));
        if draw >= most {
            return None;
        }
        let threshold = thresholds[self.zone_at(x + middle, z + middle)?];
        (draw < threshold).then_some(draw)
    }

    /// The Sky Realm's slab rows of its zones' biomes.
    fn sky_slabs(&self) -> impl Iterator<Item = &'static super::sky::land::Slab> + '_ {
        self.recipe
            .zones
            .iter()
            .filter_map(|zone| zone.biome.row().sky.as_ref()?.slab.as_ref())
    }

    /// The ground's height a lot reads at the block column `(x, z)`: the land's before the
    /// dungeons' floors, the Sky Realm's natural ground's (-1 over the void).
    fn lot_ground(&self, x: i32, z: i32) -> i32 {
        match &self.sky {
            Some(sky) => sky.land_top(x, z),
            None => self.unpadded_height(x, z),
        }
    }

    /// Whether the map column at `origin` lies off the spawn's plateau, every dungeon's and spawn
    /// shrine's ramp and what its zone's shape keeps clear.
    fn lot_site_clear(&self, [x, z]: [i32; 2]) -> bool {
        let (edge, far) = (f64::from(COLUMN_EDGE), PLATEAU_RADIUS + PLATEAU_RAMP);
        let gap =
            |spawn: f64, low: i32| (f64::from(low) - spawn).max(spawn - f64::from(low) - edge);
        let (dx, dz) = (
            gap(self.spawn[0], x).max(0.0),
            gap(self.spawn[1], z).max(0.0),
        );
        if dx * dx + dz * dz <= far * far {
            return false;
        }
        let last = COLUMN_EDGE - 1;
        if self.on_the_relief(x, z) && self.river_in([x, z], [x + last, z + last], 6) {
            return false;
        }
        // Off each dungeon's ramp, where the ground eases back to its floor.
        let near = self.dungeons_by_column([x, z]);
        let shrines = self.shrines().iter().map(|shrine| &shrine.dungeon);
        let near_dungeon = near.iter().chain(shrines).any(|dungeon| {
            let m = dungeon.ramp().max(CLEAR_MARGIN);
            let ([x0, z0], [x1, z1]) = dungeon.extent();
            x0 - m <= x + last && x1 + m >= x && z0 - m <= z + last && z1 + m >= z
        });
        if near_dungeon {
            return false;
        }
        // Off what its zone's shape keeps clear (a ramp's disc).
        let middle = COLUMN_EDGE / 2;
        let ground = self.ground_at(x + middle, z + middle);
        let ctx = GroundCtx::new(self, ground);
        !(self.shape_of(ground)).reserved(&ctx, [x, z], [x + last, z + last])
    }

    /// The lot of the map column at `origin` in a gem world by `rules`, where `draw` lies under its
    /// zone's `thresholds` of a dry ring and a wet one, as its ring is.
    fn gem_lot_at(
        &self,
        [x, z]: [i32; 2],
        rules: &LotRules,
        [dry, wet]: [f64; 2],
        draw: f64,
    ) -> Option<Lot> {
        let (last, middle) = (COLUMN_EDGE - 1, COLUMN_EDGE / 2);
        let [cx, cz] = [x + middle, z + middle];
        let [px, pz] = [cx, cz].map(|v| v as f32);
        let hex = self.layout.cell_at(px, pz);
        if self.layout.border_distance(hex, px, pz) < rules.inset {
            return None;
        }
        let larges = hex.within_two().into_iter();
        let mut larges = larges.filter_map(|hex| self.gem_large_column(hex));
        if larges.any(|[lx, lz]| (cx - lx).abs().max((cz - lz).abs()) < rules.large_clear) {
            return None;
        }
        // Its ring: none all sea, its threshold by whether it holds any.
        let span = -GEM_RING..=last + GEM_RING;
        let inside = |v: i32, low: i32| (low..=low + last).contains(&v);
        let ring = span
            .clone()
            .flat_map(|dx| span.clone().map(move |dz| [x + dx, z + dz]));
        let ring = ring.filter(|&[rx, rz]| !inside(rx, x) || !inside(rz, z));
        let (mut sea, mut all) = (0, 0);
        for [rx, rz] in ring {
            all += 1;
            if self.under_sea(rx, rz) {
                sea += 1;
                if draw >= wet {
                    return None;
                }
            }
        }
        if sea == all || (sea == 0 && draw >= dry) {
            return None;
        }
        let near = self.dungeons_by_column([x, z]);
        let close = near.iter().filter(|d| !d.class.unmapped()).any(|d| {
            let [rx, _, rz] = d.record_spot();
            f64::from(rx - cx).hypot(f64::from(rz - cz)) < rules.record_clear
        });
        if close || !self.lot_site_clear([x, z]) {
            return None;
        }
        let median = |mut tops: Vec<i32>| {
            tops.sort_unstable();
            tops[tops.len() / 2]
        };
        // Each side's block columns 1 to 2 outside it, in `FACINGS`' order.
        let sides = FACINGS.map(|facing| {
            let tops = (1..=GEM_RING).flat_map(|out| {
                (0..COLUMN_EDGE).map(move |i| match facing {
                    0 => [x + i, z - out],
                    1 => [x - out, z + i],
                    2 => [x + i, z + last + out],
                    _ => [x + last + out, z + i],
                })
            });
            median(tops.map(|[x, z]| self.sea_top(x, z)).collect())
        });
        let (side, &lowest) = sides.iter().enumerate().min_by_key(|&(_, &y)| y)?;
        (lowest <= rules.top[1]).then(|| Lot {
            floor: lowest.clamp(rules.top[0], rules.top[1]) + 1,
            facing: FACINGS[side],
        })
    }

    /// The lot of the map column at `origin`, drawn as one: none on the spawn's plateau, near a
    /// dungeon or a spawn shrine, or on the shore or in the sea, nor over the void.
    fn lot_at(&self, [x, z]: [i32; 2]) -> Option<Lot> {
        if !self.lot_site_clear([x, z]) {
            return None;
        }
        let (last, middle) = (COLUMN_EDGE - 1, COLUMN_EDGE / 2);
        let median = |mut heights: Vec<i32>| {
            heights.sort_unstable();
            heights[heights.len() / 2]
        };
        let ground: Vec<i32> = SAMPLES
            .iter()
            .flat_map(|&i| SAMPLES.map(|j| self.lot_ground(x + i, z + j)))
            .collect();
        if ground.iter().any(|&y| y < 0) {
            return None;
        }
        let sink = self
            .zone_at(x + middle, z + middle)
            .and_then(|zone| {
                self.recipe.zones[zone]
                    .biome
                    .row()
                    .sky
                    .as_ref()?
                    .slab
                    .as_ref()
            })
            .map_or(0, |slab| slab.lot_sink);
        let (out, end) = (-OUTSIDE, last + OUTSIDE);
        let outside = FACINGS.map(|facing| {
            SAMPLES.map(|i| match facing {
                0 => self.lot_ground(x + i, z + out),
                1 => self.lot_ground(x + out, z + i),
                2 => self.lot_ground(x + i, z + end),
                _ => self.lot_ground(x + end, z + i),
            })
        });
        let sides = outside.map(|side| median(side.to_vec()));
        let (side, _) = sides.iter().enumerate().min_by_key(|&(_, &y)| y)?;
        // Sunk to the lowest side's ground but for the void's, unless deeper than the official's.
        let mut floor = median(ground) - sink;
        if let Some(&low) = sides.iter().filter(|&&y| y >= 0).min() {
            floor = floor.min(low + RISE);
        }
        if median(outside.concat()) - floor > SUNK {
            return None;
        }
        let sea = self.sea_level();
        let liquid = (self.liquid_top(x + middle, z + middle)).map_or(sea, |(top, _)| top);
        if floor <= sea.max(liquid) + 2 {
            return None;
        }
        Some(Lot {
            floor,
            facing: FACINGS[side],
        })
    }
}

/// The draw under which a map column of a zone of `share` is a candidate. It is the `t` at which
/// the columns whose draw lies under `t` and under each of their four neighbours' that does are
/// `share` of all. Those are `(1 - (1 - t)^5) / 5` of them (bisection, exact on every machine). 1
/// past a fifth, 0 for none.
pub(crate) fn threshold(share: f64) -> f64 {
    kept_threshold(share, 4)
}

/// [`threshold`] for a candidate kept where its draw lies under each of its `neighbours`' that is
/// one: `(1 - (1 - t)^(n + 1)) / (n + 1)` of all are kept.
pub(crate) fn kept_threshold(share: f64, neighbours: i32) -> f64 {
    let kept = |t: f64| {
        let rest = 1.0 - t;
        let mut power = rest;
        for _ in 0..neighbours {
            power *= rest;
        }
        (1.0 - power) / f64::from(neighbours + 1)
    };
    if share <= 0.0 {
        return 0.0;
    }
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..64 {
        let middle = (low + high) / 2.0;
        if kept(middle) < share {
            low = middle;
        } else {
            high = middle;
        }
    }
    high
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adventure::tests::ground;

    /// The Drowned World's lots on the c4 seed: each base's top is its lowest side's median top
    /// clamped to 100..104. Its plot is on that side's middle 0.1 inside at the top + 1, a tie
    /// going low-x, high-x, low-z, high-z. The isles' are only on dry rings. None touches another,
    /// and they are only in the zones listing a lot layer.
    #[test]
    fn drowned_lots_clamp_tops() {
        let key = crate::worlds::WorldKey::of("drowned").unwrap();
        let level = crate::worlds::ZoneLevel::new(12).unwrap();
        let world = crate::worlds::TierWorld::adventure2(key, level, 2_058_216_969);
        let g = AdventureGround::new(world, crate::adventure::tests::template()).unwrap();
        let g = g.with_lots(Data::builtin());
        let rules = (key.file().placement.as_ref())
            .and_then(|placement| placement.lots.as_ref())
            .unwrap();
        let plots = g.plots();
        let lots: std::collections::BTreeSet<[i32; 2]> = plots.iter().map(|p| p.origin).collect();
        let median = |mut tops: Vec<i32>| {
            tops.sort_unstable();
            tops[tops.len() / 2]
        };
        let (mut isles, mut wet, mut tops) = (0, 0, [0; 2]);
        for plot in &plots {
            let [x, z] = plot.origin;
            let side = |at: &dyn Fn(i32, i32) -> [i32; 2]| {
                let columns = (1..=2).flat_map(|out| (0..16).map(move |i| at(out, i)));
                median(columns.map(|[x, z]| g.sea_top(x, z)).collect())
            };
            // Low-x, high-x, low-z and high-z, each with its facing and its plot's spot.
            let sides = [
                (side(&|out, i| [x - out, z + i]), 1, [0.1, 8.0]),
                (side(&|out, i| [x + 15 + out, z + i]), 3, [15.9, 8.0]),
                (side(&|out, i| [x + i, z - out]), 0, [8.0, 0.1]),
                (side(&|out, i| [x + i, z + 15 + out]), 2, [8.0, 15.9]),
            ];
            let lowest = sides.iter().map(|&(y, _, _)| y).min().unwrap();
            let &(_, facing, [ex, ez]) = sides.iter().find(|side| side.0 == lowest).unwrap();
            assert!(lowest <= rules.top[1], "{plot:?}");
            let top = lowest.clamp(rules.top[0], rules.top[1]);
            assert_eq!((plot.floor, plot.facing), (top + 1, facing), "{sides:?}");
            assert_eq!(
                plot.stand(),
                [x as f32 + ex, (top + 1) as f32, z as f32 + ez]
            );
            assert_eq!(g.lot_cell(x, top - 50, z), Some(LOT_BASE));
            assert_eq!(g.lot_cell(x, top + 1, z), None);
            tops[usize::from(top > 100)] += 1;
            let zone = &g.recipe().zones[g.zone_at(x + 8, z + 8).unwrap()];
            assert!(
                zone.layers
                    .iter()
                    .any(|layer| rules.layers.contains_key(*layer))
            );
            let ring = (-2..18).flat_map(|dx| (-2..18).map(move |dz| [x + dx, z + dz]));
            let ring =
                ring.filter(|&[a, b]| !(x..x + 16).contains(&a) || !(z..z + 16).contains(&b));
            let sea = ring.filter(|&[a, b]| g.under_sea(a, b)).count();
            wet += usize::from(sea > 0);
            if zone.biome.name() == "flood_isletreasure" {
                isles += 1;
                assert_eq!(sea, 0, "{plot:?}");
            }
            let around = [-16, 0, 16].map(|dx| [-16, 0, 16].map(|dz| [x + dx, z + dz]));
            let touching = around
                .as_flattened()
                .iter()
                .filter(|n| lots.contains(*n))
                .count();
            assert_eq!(touching, 1, "{plot:?}");
        }
        assert!(
            isles > 0 && wet > 0,
            "{} lots: {isles} isle, {wet} wet",
            plots.len()
        );
        assert!(tops[0] > 0 && tops[1] > 0, "{tops:?}");
    }

    /// A Novice world's lots in its dells, on its highlands' slopes and by its spires' cliffs. The
    /// base never stands out of the ground just outside its lowest side. On a slope the floor
    /// sinks instead, never deeper than the official's. So no grey towers stand out of dells, as
    /// were seen with the real client.
    #[test]
    fn lot_sinks_into_slope() {
        let bare = ground(0, 31);
        let g = ground(0, 31).with_lots(Data::builtin());
        let median = |mut heights: Vec<i32>| {
            heights.sort_unstable();
            heights[heights.len() / 2]
        };
        let mut sunk = 0;
        for plot in g.plots() {
            let [x, z] = plot.origin;
            let (out, end) = (-OUTSIDE, COLUMN_EDGE - 1 + OUTSIDE);
            let read = |[dx, dz]: [i32; 2]| bare.height(x + dx, z + dz);
            let outside = [0, 1, 2, 3]
                .map(|side| SAMPLES.map(|i| read([[i, out], [out, i], [i, end], [end, i]][side])));
            let lowest = outside.iter().map(|side| median(side.to_vec())).min();
            assert!(
                plot.floor <= lowest.unwrap() + RISE,
                "{plot:?} over {outside:?}"
            );
            let around = median(outside.concat());
            assert!(plot.floor >= around - SUNK, "{plot:?} under {outside:?}");
            let inside = SAMPLES.iter().flat_map(|&i| SAMPLES.map(|j| read([i, j])));
            sunk += usize::from(plot.floor < median(inside.collect()));
        }
        assert!(sunk > 0, "no lot on a slope");
    }
}
