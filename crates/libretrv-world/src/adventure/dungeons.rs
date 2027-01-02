//! Places dungeons in an adventure world's ground: where they go and how the ground makes room for
//! them. All the rules are our own choices.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use libretrv_content::dungeon::Kit;
use libretrv_content::kiwi::Cell;

use super::shapes::toolbox::detmath;
use super::shapes::{GroundCtx, Level, Levels, Pad, Place};
use super::sky::land;
use super::{AdventureGround, Natural, PLATEAU_RADIUS, PLATEAU_RAMP, Recent};
use crate::columns::{AIR_CELL, COLUMN_EDGE, FNV_START, column_origin, fnv};
use crate::data::{self, Data, DungeonRow};
use crate::dungeon_runs::PortalPlan;
use crate::dungeons::foot::Footing;
use crate::dungeons::{DungeonCells, KitClass, Kits, Layout, PlacedDungeon, assemble};
use crate::five_star::{FiveStarData, FiveStarRow};
use crate::ground_pool::share_out;
use crate::worldgen::{mix, smoothstep};
use crate::worlds::{Biome, Realm, ZoneRole};
use crate::zones::Hex;

/// The seeds an assembly takes before the hex holds no dungeon.
pub const ASSEMBLY_TRIES: u64 = 3;

/// How far around a dungeon's pieces, in blocks, the ground holds only its own cells, with no cave,
/// ore, plant or decoration.
pub const CLEAR_MARGIN: i32 = 3;

/// The side of a large dungeon's square, in blocks. The square is world-aligned (128 i to 128 i +
/// 127 along x and z), and a hex's large dungeon stays inside it. Its root's plug is over the
/// square's middle, 128 i + 64. The client's dungeon box is 128 * 256 * 128, with the plug at (64,
/// 100, 64) (`FUN_140528540`, `FUN_140529ee0`).
pub const LARGE_SQUARE: i32 = 128;

/// The side of a lair's or an outpost's square, in blocks: a quarter of a large dungeon's, which
/// takes the place of four. The official ones stand on the ring through the four squares' middles,
/// 32 blocks from the middle of the large square along x or z: 89 % of the 11,400 lairs recorded in
/// Geode Topside and of the 10,000 in the ordinary lands of one level, by their boss spots, which
/// most of their kits have in line with their plug. So a lair's plug is up to `LAIR_SLIDE` from its
/// square's middle toward one of the two next squares of its four. A hex has the squares whose
/// middles it holds, and each is drawn for itself (a hex's count has a binomial's spread).
pub const LAIR_SQUARE: i32 = 64;

/// How far a lair slides from its square's middle at most, in blocks (seen: any distance alike).
const LAIR_SLIDE: u64 = 32;

/// How far around its middle, in blocks along x and z, a lair's square lies in its hex, or holds
/// none. Chosen here: the official ones thin out from some 32 to none at 0, and this holds as many.
const SQUARE_HELD: i32 = 20;

/// The places, each with a layout of its own, a lair tries in its square before it holds none.
const SQUARE_TRIES: u64 = 16;

/// The farthest a large dungeon square's middle lies from its hex's site, in blocks (the official
/// ones lay 16 to 83 blocks from it). A large dungeon then reaches no map column whose hex lies
/// past the two rings around its own that [`AdventureGround::dungeons_by_column`] reads.
const SQUARE_REACH: f64 = 128.0;

/// How far outside a dungeon's footprints the ground its floor lies at is read, in blocks
/// (`AdventureGround::ground_around`). It's within the official ring of 1 to 4. An official
/// dungeon's root floor often lies within 1 block of that ring's median natural ground.
pub const FLOOR_RING: [i32; 2] = [2, 4];

/// The blocks between the points read along each side of that ring (few enough samples).
pub(crate) const FLOOR_STEP: i32 = 4;

/// The share of a two-level zone's lair sites that are on its upper level. Its zones list two lair
/// layers, `lair_giantlands_topside` and `_underside`. In the official Sundered Uplands about half
/// the lairs and recipe lairs set f6 and sit above y 100, the rest below. Most outposts do the
/// same.
pub const UPPER_LAIRS: f64 = 0.5;

/// The least share of the points around a dungeon's footprints ([`FLOOR_RING`]) that must have an
/// upper level for its floor to lie on that level. This is in a two-level zone where the ground's
/// shape places floors on it (its shape's `pad_level`). It means a plate under most of its ring.
pub const UPPER_SHARE: f64 = 0.75;

/// The fewest blocks over which the ground around a dungeon's footprints eases back from its floor
/// to the natural ground ([`PlacedDungeon::ramp`]). A lair's 16-block `site_spread` then rises
/// about 3 blocks a column at most, where the ground inside the ramp is as the ring reads it.
pub const FLOOR_RAMP: i32 = 8;

/// The most blocks of that ramp (a large dungeon's largest step, 78 blocks, then rises
/// about 5 blocks a column, read as for [`FLOOR_RAMP`]).
pub const FLOOR_RAMP_MOST: i32 = 24;

/// How far around what a dungeon stands on, on the adventure worlds' one relief, the ground rises
/// and falls no steeper than three blocks in four, in blocks.
const CLEAR_AROUND: i32 = 14;

/// The most blocks of a ramp on the adventure worlds' one relief ([`super::shapes::land`]), and how
/// long it is for each block of the ground's largest step: the ground then comes to a dungeon as a
/// slope a player walks, about a block up a block, and no wall stands at its side.
pub const RELIEF_RAMP_MOST: i32 = 46;
const RELIEF_RAMP_LEAST: i32 = 18;
const RELIEF_RAMP: f64 = 1.5;

/// The most the ground may rise and fall under a lair on that relief at the first
/// [`EVEN_TRIES`] quarters of its site's points: it stands on even ground where its hex has any,
/// and else where the tuning's `site_spread` allows.
const EVEN_SPREAD: i32 = 7;
const EVEN_TRIES: u64 = 3;

/// How near a dungeon's footprints a river or a lake of that relief may come, in blocks: the ground
/// eases back to its own there and would fill the bed.
const OFF_RIVER: i32 = 10;
/// The largest step from a large dungeon's floor to the ground around it, on that relief: more
/// would cut a pit into a slope or set it on a dam.
const LARGE_STEP: i32 = 18;

/// How many times the tuning's `site_tries` a lair site on that relief tries.
const RELIEF_TRIES: u64 = 3;

/// How far around a dungeon's pieces the dungeons a map column keeps reach ([`AdventureGround::dungeons_covering`]'s
/// margin at most), in blocks.
pub const NEAR_MARGIN: i32 = 64;

/// The version of how a ground places its dungeons and makes room for them: a change bumps it,
/// since stored edits sit on the ground it makes. A ground with dungeons names it in its profile
/// ([`AdventureGround::profile`]).
pub const PLACING_VERSION: u32 = 38;

/// The hexes the map's dungeon list covers from the world's load: this many rings around the
/// spawn's hex. The dungeons past them join it as players come near
/// ([`AdventureGround::dungeons_near`]).
pub const MAP_RINGS: u32 = 6;

/// How near a player a dungeon's map record comes onto the map, in blocks across the ground.
pub const MAP_REACH: f32 = 256.0;

/// The most map columns whose nearby dungeons a ground keeps before it starts anew.
const MEMO: usize = 4_096;

/// The classes a hex's draw places: its large or five-star dungeon's and its lair sites'.
const DRAWN: [KitClass; 4] = [
    KitClass::Large,
    KitClass::FiveStar,
    KitClass::Lair,
    KitClass::Recipe,
];

/// Corners 0, 2 and 4 of a hexagon of size 1 about its centre, pointy along z as the grid's hexes
/// are ([`Hex::centre`]): `(0, 1)` and `(+/-sqrt(3)/2, -1/2)`.
const CORNERS: [[f64; 2]; 3] = [
    [0.0, 1.0],
    [0.866_025_403_784_438_6, -0.5],
    [-0.866_025_403_784_438_6, -0.5],
];

/// The dungeons near a map column.
type Nearby = Arc<Vec<Arc<PlacedDungeon>>>;

/// Whether `hex` is one the official worlds stand a large or five-star dungeon in: both its
/// coordinates are odd. Of 841 such hexes seen whole, 836 held exactly one, and no other hex did.
#[must_use]
pub fn odd(hex: Hex) -> bool {
    hex.q.rem_euclid(2) == 1 && hex.r.rem_euclid(2) == 1
}

/// Why a lair site's point held no lair ([`AdventureGround::refusals_of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Refusal {
    /// The lair, [`CLEAR_MARGIN`] around it included, leaves the hex's cell, or with its ramp
    /// ([`FLOOR_RAMP`]) reaches the spawn's plateau.
    Cell,
    /// Its footprint comes within `gap` blocks of another dungeon's of the hex or a large
    /// dungeon's near (in the air, `air_gap` of another lair's of the hex), or its boss spot within
    /// `large_gap` blocks of a large dungeon's plug.
    Gap,
    /// The natural ground under it and around it ([`FLOOR_RING`]) rises and falls by more than
    /// `site_spread` blocks.
    Spread,
    /// The point, or the median ground around the lair, lies on the shore or in the sea, or the
    /// lair reaches past the world's height.
    Sea,
    /// A lair in the air has natural ground over its pieces (none of the Radiant Ruins'
    /// air currents over a lair's source ran into an island).
    Covered,
    /// A lair site of a two-level zone drawn on its upper level, and too little of the ring around
    /// the point has one ([`UPPER_SHARE`]).
    Level,
    /// The lair drawn gave way to one a neighbouring hex drew within the tuning's `gap` of it, of
    /// a higher rank. It counts the lairs, not their points.
    Outranked,
}

/// A hex's dungeons, in the order they were placed, and how many of its lair sites' points each
/// test refused.
#[derive(Default)]
struct HexDungeons {
    dungeons: Arc<[Arc<PlacedDungeon>]>,
    refused: BTreeMap<Refusal, usize>,
}

/// A hex's dungeons as its own draw places them, before its neighbours' lairs are weighed against
/// its lairs. They are its large dungeon and its lairs, each with its rank, in the order they
/// were placed. With them goes how many of its lair sites' points each test refused.
#[derive(Default)]
struct Drawn {
    large: Option<Arc<PlacedDungeon>>,
    lairs: Vec<(u64, Arc<PlacedDungeon>)>,
    /// Whether its lairs are in the air (the row's `air`): no neighbour's lair weighs on them.
    air: bool,
    refused: BTreeMap<Refusal, usize>,
}

/// How deep a large dungeon on an upper level may reach under its floor, in blocks.
const PLATE_DEEP: i32 = 40;

/// How far a lair on an upper level keeps from the ramps up to it, in blocks.
const OFF_RAMP: i32 = 12;

/// The even ground a large dungeon's square or a start gets on the worlds' one relief, before
/// anything stands there: the land comes to it over [`SITE_OVER`] blocks and keeps a part of its
/// own shape.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct EvenSite {
    low: [i32; 2],
    side: i32,
    level: f64,
}

/// The side of a start's even ground, in blocks: its shrine stands free in the middle of it.
const START_SQUARE: i32 = 64;
/// How far from its middle and how far apart the points lie whose median is a start's level.
const START_ABOUT: i32 = 72;
const START_STEP: i32 = 24;
/// How far from its hex's site a start other than the arrival's may stand, and the steps between
/// the places it chooses from.
const START_MOVES: i32 = 96;
/// How far over the sea its ground lies at least.
const START_OVER_SEA: i32 = 5;

/// How far around its square its land eases to it, in blocks, and the share of the land's own shape
/// that is left in the square.
const SITE_OVER: f64 = 84.0;
const SITE_LEFT: f64 = 0.14;

impl EvenSite {
    /// How high its ground lies.
    pub(super) fn level(&self) -> f64 {
        self.level
    }

    /// How far `at` lies from the square, 0 in it.
    fn away(&self, at: [f64; 2]) -> f64 {
        let gap = |axis: usize| {
            let (low, high) = (
                f64::from(self.low[axis]),
                f64::from(self.low[axis] + self.side),
            );
            (low - at[axis]).max(at[axis] - high).max(0.0)
        };
        gap(0).hypot(gap(1))
    }

    /// `height` at `at` with the site's ground in it.
    pub(super) fn laid(&self, height: f64, at: [f64; 2]) -> f64 {
        let own = crate::worldgen::smoothstep(self.away(at) / SITE_OVER);
        let own = SITE_LEFT + (1.0 - SITE_LEFT) * own;
        self.level + own * (height - self.level)
    }
}

/// The dungeons of a ground, and what it has worked out of them so far.
pub(super) struct DungeonPlan {
    kits: Kits,
    /// The kits of each biome's draw by class ([`DRAWN`]).
    drawn: BTreeMap<(Biome, KitClass), Vec<Arc<Kit>>>,
    /// The kits an admin placed, by hex.
    placed: BTreeMap<Hex, String>,
    rows: BTreeMap<Biome, DungeonRow>,
    /// Where a hex's lairs may go, and the most cells of its placed dungeons it keeps.
    tuning: data::Dungeons,
    hexes: Mutex<HashMap<Hex, Arc<HexDungeons>>>,
    /// Each hex's own draw worked out so far ([`Drawn`]).
    draws: Mutex<HashMap<Hex, Once<Drawn>>>,
    /// Each hex's large dungeon as its draw places it, worked out so far
    /// ([`AdventureGround::large_sited`]).
    larges: Mutex<HashMap<Hex, Option<Arc<PlacedDungeon>>>>,
    /// Each hex's placed large dungeon, as worked out so far ([`AdventureGround::large_of`]).
    kept: Mutex<HashMap<Hex, Option<Arc<PlacedDungeon>>>>,
    /// Each hex's square worked out so far ([`AdventureGround::large_square`]).
    squares: Mutex<HashMap<Hex, Option<[i32; 2]>>>,
    near: Recent<(i32, i32), Nearby>,
    cells: Mutex<CellsMemo>,
    /// The portals of each placed dungeon worked out so far, or being worked out, by its origin.
    portals: Mutex<HashMap<[i32; 3], Once<PortalPlan>>>,
    /// The one-piece kits read so far from a kit's pieces, keyed by the kit and the end of the
    /// piece's name (`gem::AdventureGround::piece_kit`).
    pieces: Mutex<HashMap<(String, String), PieceKit>>,
    /// A gem world's placement, which its digest takes ([`gem::GemRules`]).
    gem: Option<&'static gem::GemRules>,
}

/// What the first thread to ask works out and the others wait for.
type Once<T> = Arc<OnceLock<Arc<T>>>;

/// A kit's piece read as a kit of its own, `None` where it does not read as one.
type PieceKit = Option<Arc<Kit>>;

impl Default for DungeonPlan {
    fn default() -> Self {
        Self::new(Kits::none(), Data::builtin())
    }
}

impl DungeonPlan {
    fn new(kits: Kits, data: &Data) -> Self {
        let rows = Biome::ALL.map(|biome| (biome, data.dungeon_row(biome).clone()));
        Self::with(kits, rows.into(), data.tuning().dungeons)
    }

    fn with(kits: Kits, rows: BTreeMap<Biome, DungeonRow>, tuning: data::Dungeons) -> Self {
        let drawn = Biome::ALL
            .into_iter()
            .flat_map(|biome| DRAWN.map(|class| (biome, class)))
            .map(|(biome, class)| {
                let kits = kits.in_draw(biome, class).cloned().collect::<Vec<_>>();
                ((biome, class), kits)
            })
            .filter(|(_, kits)| !kits.is_empty())
            .collect();
        Self {
            kits,
            drawn,
            placed: BTreeMap::new(),
            rows,
            tuning,
            hexes: Mutex::default(),
            draws: Mutex::default(),
            larges: Mutex::default(),
            kept: Mutex::default(),
            squares: Mutex::default(),
            near: Recent::new(MEMO),
            cells: Mutex::default(),
            portals: Mutex::default(),
            pieces: Mutex::default(),
            gem: None,
        }
    }

    /// Whether no dungeon can be placed: no kit is in a draw and an admin placed none.
    pub(super) fn is_empty(&self) -> bool {
        self.drawn.is_empty() && self.placed.is_empty()
    }

    /// The kits of `biome`'s draw of `class`.
    fn drawn(&self, biome: Biome, class: KitClass) -> &[Arc<Kit>] {
        self.drawn.get(&(biome, class)).map_or(&[], Vec::as_slice)
    }

    /// A digest of [`PLACING_VERSION`], the kits ([`Kits::digest`]), the biomes' rows and the
    /// tuning that places them.
    pub(super) fn digest(&self) -> u64 {
        let mut digest = FNV_START;
        fnv(&mut digest, &PLACING_VERSION.to_le_bytes());
        fnv(&mut digest, &self.kits.digest().to_le_bytes());
        for (biome, row) in &self.rows {
            fnv(&mut digest, biome.name().as_bytes());
            let recipe = row.recipe.unwrap_or(-1.0);
            let squares = row.squares.unwrap_or(-1.0);
            let shares = [&recipe, &row.large, &row.density, &squares];
            for value in row.lairs.iter().chain(shares) {
                fnv(&mut digest, &value.to_le_bytes());
            }
            fnv(&mut digest, &[row.from_tier.get(), u8::from(row.mobs)]);
            fnv(&mut digest, &[u8::from(row.large_anywhere)]);
            for height in row.air.iter().flatten() {
                fnv(&mut digest, &height.to_le_bytes());
            }
            for (level, folders) in [(1, &row.upper), (0, &row.lower)] {
                for folder in folders {
                    fnv(&mut digest, folder.as_bytes());
                    fnv(&mut digest, &[level]);
                }
            }
            for outpost in &row.outposts {
                fnv(&mut digest, outpost.name().as_bytes());
                fnv(&mut digest, &[u8::from(outpost.upper)]);
                fnv(&mut digest, &outpost.per_hex.to_le_bytes());
                fnv(&mut digest, &outpost.share.to_le_bytes());
                for list in &outpost.lists {
                    fnv(&mut digest, list.as_bytes());
                }
                if let Some(levels) = outpost.levels {
                    fnv(&mut digest, &levels);
                }
                if let Some(floor) = outpost.floor {
                    fnv(&mut digest, &floor.to_le_bytes());
                }
            }
        }
        if let Some(gem) = self.gem {
            fnv(&mut digest, format!("{gem:?}").as_bytes());
        }
        fnv(&mut digest, FiveStarData::builtin().placing().as_bytes());
        let t = &self.tuning;
        for blocks in [t.gap, t.air_gap, t.large_gap, t.site_spread] {
            fnv(&mut digest, &blocks.to_le_bytes());
        }
        let tries = [t.site_tries, t.air_tries].map(u64::from);
        for count in tries.into_iter().chain([t.recipe_most as u64]) {
            fnv(&mut digest, &count.to_le_bytes());
        }
        digest
    }
}

/// The cells of a ground's placed dungeons by origin. Past its budget those go that nobody asked for
/// since the last look, [`CELLS_KEPT`] ago or longer. One in use stays whatever the budget says: a
/// walk or a sight asks for it cell by cell, and would read all of it anew for each.
#[derive(Default)]
struct CellsMemo {
    /// Each dungeon's cells and whether anybody asked for them since the last look.
    entries: HashMap<[i32; 3], (Arc<DungeonCells>, bool)>,
    /// The dungeons being read: the threads that make their columns ask for them at once.
    reading: HashMap<[i32; 3], Once<DungeonCells>>,
    /// The rows they keep ([`DungeonCells::kept`]).
    rows: usize,
    looked: Option<Instant>,
}

/// How long a dungeon's cells stay at the least after somebody asked for them.
const CELLS_KEPT: Duration = Duration::from_secs(10);

impl CellsMemo {
    fn get(&mut self, origin: [i32; 3]) -> Option<Arc<DungeonCells>> {
        let (cells, asked) = self.entries.get_mut(&origin)?;
        *asked = true;
        Some(Arc::clone(cells))
    }

    /// Keeps `cells` for `origin`, read at `now`, and gives back those it lets go of: to free them
    /// takes tens of milliseconds, which nobody should wait for at the lock.
    #[must_use]
    fn put(
        &mut self,
        origin: [i32; 3],
        cells: &Arc<DungeonCells>,
        budget: usize,
        now: Instant,
    ) -> Vec<Arc<DungeonCells>> {
        let mut gone = Vec::new();
        self.rows += cells.kept();
        if let Some((old, _)) = self.entries.insert(origin, (Arc::clone(cells), true)) {
            self.rows -= old.kept();
        }
        let looked = *self.looked.get_or_insert(now);
        if self.rows <= budget || now.saturating_duration_since(looked) < CELLS_KEPT {
            return gone;
        }
        self.looked = Some(now);
        let rows = &mut self.rows;
        self.entries.retain(|_, (cells, asked)| {
            let stays = std::mem::take(asked) || *rows <= budget;
            if !stays {
                *rows -= cells.kept();
                gone.push(Arc::clone(cells));
            }
            stays
        });
        gone
    }
}

/// The top 53 bits of `word` as a fraction, exact in an f64.
fn unit(word: u64) -> f64 {
    (word >> 11) as f64 / (1u64 << 53) as f64
}

/// The index the fraction `u` falls on among `weights` laid end to end.
fn weighted(weights: &[f64], u: f64) -> usize {
    let mut left = u * weights.iter().sum::<f64>();
    for (index, &weight) in weights.iter().enumerate() {
        if left < weight {
            return index;
        }
        left -= weight;
    }
    weights
        .iter()
        .rposition(|&weight| weight > 0.0)
        .unwrap_or(0)
}

/// A kit of `kits`, some of `all`, drawn as a design first, among those not `used`, by the draw
/// `design`, then as one of that design's variations by the draw `variation`.
fn drawn_kit<'a>(
    all: &Kits,
    kits: &[&'a Arc<Kit>],
    used: &BTreeSet<&str>,
    design: u64,
    variation: u64,
) -> Option<&'a Arc<Kit>> {
    let designs: BTreeSet<&str> = kits
        .iter()
        .map(|kit| all.design_of(kit))
        .filter(|design| !used.contains(design))
        .collect();
    // At most a few hundred kits: the conversions are exact.
    let pick = (design % designs.len().max(1) as u64) as usize;
    let design = *designs.iter().nth(pick)?;
    let variations: Vec<&&Arc<Kit>> = kits
        .iter()
        .filter(|kit| all.design_of(kit) == design)
        .collect();
    Some(variations[(variation % variations.len() as u64) as usize])
}

/// The height of a block column of natural height `natural` beside dungeons, each given as its
/// reach, ramp and floor ([`PlacedDungeon::reach`], [`PlacedDungeon::ramp`],
/// [`PlacedDungeon::floor`]): the floor of the first whose footprint holds it, else a blend.
pub(super) fn eased(natural: i32, near: impl IntoIterator<Item = (i32, i32, i32)>) -> (i32, f64) {
    let (mut sum, mut weight, mut pull) = (0.0, 0.0, 0.0_f64);
    for (reach, ramp, floor) in near {
        if reach <= 0 {
            return (floor, 1.0);
        }
        if reach > ramp {
            continue;
        }
        let s = smoothstep(f64::from(reach) / f64::from(ramp + 1));
        let w = (1.0 - s) / f64::from(reach);
        sum += w * (f64::from(floor) + f64::from(natural - floor) * s);
        weight += w;
        pull = pull.max(1.0 - s);
    }
    if weight <= 0.0 {
        return (natural, 0.0);
    }
    // Between the lowest and the highest height given: the conversion is exact.
    ((sum / weight).round() as i32, pull)
}

/// The height of `levels` on the upper level (`upper`), where it has one, else on its ground.
fn on_level(levels: Levels, upper: bool) -> Option<i32> {
    if upper {
        levels.upper
    } else {
        Some(levels.base)
    }
}

/// Whether every footprint of `a` stays `gap` blocks clear of every footprint of `b` along x or z.
fn apart(a: &PlacedDungeon, b: &PlacedDungeon, gap: i32) -> bool {
    !a.footprints()
        .iter()
        .any(|(low, high)| b.meets(*low, *high, gap))
}

/// Whether `gap` blocks or more lie between every footprint of `a` and every footprint of `b`,
/// along the straight line between their nearest cells. The test is `dx^2 + dz^2 >= gap^2`, `dx`
/// and `dz` the blocks between the two boxes along x and z (0 where they overlap along it).
pub(super) fn far_apart(a: &PlacedDungeon, b: &PlacedDungeon, gap: i32) -> bool {
    let between =
        |(al, ah): &([i32; 2], [i32; 2]), (bl, bh): &([i32; 2], [i32; 2]), axis: usize| {
            i64::from(
                (bl[axis] - ah[axis] - 1)
                    .max(al[axis] - bh[axis] - 1)
                    .max(0),
            )
        };
    let clear = |p: &([i32; 2], [i32; 2]), q: &([i32; 2], [i32; 2])| {
        between(p, q, 0).pow(2) + between(p, q, 1).pow(2) >= i64::from(gap).pow(2)
    };
    clear(&a.extent(), &b.extent())
        || (a.footprints().iter()).all(|p| b.footprints().iter().all(|q| clear(p, q)))
}

/// The lair sites of a hex of `row` by the draw `draw`: the row's `density` draws by its weights,
/// the first as a row of density 1 draws it, one more at the density's fraction.
fn site_count(row: &DungeonRow, draw: impl Fn(u64) -> u64) -> u64 {
    let whole = row.density.floor();
    // From 0 to 10 (the row's bound): the conversion is exact.
    let draws = whole as u64 + u64::from(unit(draw(0xDE45)) < row.density - whole);
    (0..draws)
        .map(|k| weighted(&row.lairs, unit(draw(0x517E ^ (k << 32)))) as u64)
        .sum()
}

impl AdventureGround {
    /// The ground with dungeons of `kits` standing on it.
    #[must_use]
    pub fn with_dungeons(mut self, kits: Kits) -> Self {
        let mut plan = DungeonPlan::new(kits, Data::builtin());
        plan.gem = self.gem_rules();
        self.dungeons = Arc::new(plan);
        self.forget();
        self
    }

    /// The ground with its biomes' rows and its dungeons' tuning as `change` leaves them.
    #[cfg(test)]
    pub(super) fn with_placing(
        self,
        change: impl FnOnce(&mut BTreeMap<Biome, DungeonRow>, &mut data::Dungeons),
    ) -> Self {
        self.planned(|plan| change(&mut plan.rows, &mut plan.tuning))
    }

    /// The ground with the kits an admin placed, by hex, in place of those it
    /// placed before.
    #[must_use]
    pub fn with_placed(self, placed: impl IntoIterator<Item = (Hex, String)>) -> Self {
        self.planned(|plan| plan.placed = placed.into_iter().collect())
    }

    /// The ground with its dungeons planned anew as `change` leaves its plan.
    fn planned(mut self, change: impl FnOnce(&mut DungeonPlan)) -> Self {
        let old = &self.dungeons;
        let mut plan = DungeonPlan::with(old.kits.clone(), old.rows.clone(), old.tuning);
        plan.placed = old.placed.clone();
        plan.gem = old.gem;
        change(&mut plan);
        self.dungeons = Arc::new(plan);
        self.forget();
        self
    }

    /// The kits an admin placed, by hex.
    #[must_use]
    pub fn placed_kits(&self) -> &BTreeMap<Hex, String> {
        &self.dungeons.placed
    }

    /// The kits its dungeons are made of.
    #[must_use]
    pub fn kits(&self) -> &Kits {
        &self.dungeons.kits
    }

    /// The dungeons standing in `hex`, in the order they were placed: an admin's
    /// placed kit alone, else its large dungeon first and its lairs after it.
    #[must_use]
    pub fn dungeons_of(&self, hex: Hex) -> Arc<[Arc<PlacedDungeon>]> {
        Arc::clone(&self.hex_dungeons(hex).dungeons)
    }

    /// How many points of `hex`'s lair sites each test refused (the private test's
    /// counts).
    #[must_use]
    pub fn refusals_of(&self, hex: Hex) -> BTreeMap<Refusal, usize> {
        self.hex_dungeons(hex).refused.clone()
    }

    /// Works out the dungeons of all its zones' hexes, shared out among threads: a hex's draw reads
    /// the ground and its neighbours' draws alone, and is kept for whoever asks next. Nothing for
    /// no `lots` to keep off them: a hex's are then worked out when it is first read.
    pub(super) fn draw_dungeons(&self, lots: usize) {
        if lots == 0 || self.dungeons.is_empty() {
            return;
        }
        let hexes: Vec<Hex> = self.zones.keys().copied().collect();
        share_out(&hexes, |&hex| drop(self.drawn_of(hex)));
        share_out(&hexes, |&hex| drop(self.hex_dungeons(hex)));
    }

    fn hex_dungeons(&self, hex: Hex) -> Arc<HexDungeons> {
        if self.dungeons.is_empty() {
            return Arc::default();
        }
        if let Some(found) = self
            .dungeons
            .hexes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&hex)
        {
            return Arc::clone(found);
        }
        let drawn = self.drawn_of(hex);
        let mut refused = drawn.refused.clone();
        let mut dungeons: Vec<Arc<PlacedDungeon>> = drawn.large.iter().cloned().collect();
        for (rank, lair) in &drawn.lairs {
            if !drawn.air && self.outranked(hex, *rank, lair) {
                *refused.entry(Refusal::Outranked).or_default() += 1;
            } else {
                dungeons.push(Arc::clone(lair));
            }
        }
        let found = Arc::new(HexDungeons {
            dungeons: dungeons.into(),
            refused,
        });
        self.dungeons
            .hexes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(hex, Arc::clone(&found));
        found
    }

    /// `hex`'s own draw ([`Drawn`]), worked out once a ground.
    fn drawn_of(&self, hex: Hex) -> Arc<Drawn> {
        let slot = {
            let mut draws = (self.dungeons.draws.lock()).unwrap_or_else(PoisonError::into_inner);
            Arc::clone(draws.entry(hex).or_default())
        };
        // Whoever else asks for it now waits for it: no draw reads another.
        Arc::clone(slot.get_or_init(|| Arc::new(self.place_dungeons(hex))))
    }

    /// Whether `lair`, drawn in `hex` at `rank`, gives way to a lair that a nearby hex drew within
    /// the tuning's `gap` of it at a higher rank, with the hexes' order breaking a tie.
    fn outranked(&self, hex: Hex, rank: u64, lair: &PlacedDungeon) -> bool {
        let gap = self.dungeons.tuning.gap;
        let [sx, sz] = self.layout.site(hex).map(f64::from);
        let ([x0, z0], [x1, z1]) = lair.extent();
        // The corners of the footprint's box, its last cells' far edges included.
        let corners = [[x0, z0], [x0, z1 + 1], [x1 + 1, z0], [x1 + 1, z1 + 1]];
        hex.within_two().into_iter().skip(1).any(|other| {
            let [ox, oz] = self.layout.site(other).map(f64::from);
            let ([ux, uz], [mx, mz]) = ([ox - sx, oz - sz], [(sx + ox) / 2.0, (sz + oz) / 2.0]);
            // How far its farthest corner reaches past the bisector toward the other site, in
            // blocks: under 0 short of it.
            let past = corners
                .map(|[x, z]| (f64::from(x) - mx) * ux + (f64::from(z) - mz) * uz)
                .into_iter()
                .fold(f64::NEG_INFINITY, f64::max)
                / ux.hypot(uz);
            if past < -f64::from(gap + 1) {
                return false;
            }
            let theirs = self.drawn_of(other);
            let above = |their_rank: u64| (their_rank, other) > (rank, hex);
            !theirs.air
                && (theirs.lairs.iter())
                    .any(|(their_rank, their)| above(*their_rank) && !far_apart(lair, their, gap))
        })
    }

    /// The dungeons `hex`'s own draw places ([`Drawn`]).
    fn place_dungeons(&self, hex: Hex) -> Drawn {
        if let Some(rules) = self.gem_rules() {
            return self.gem_dungeons(hex, rules);
        }
        let mut drawn = Drawn::default();
        let Some(zone) = self.zone_of(hex) else {
            return drawn;
        };
        let zone = &self.recipe.zones[zone];
        let (biome, plan) = (zone.biome, &*self.dungeons);
        let air = plan.rows[&biome].air;
        // The Sky Realm's land dungeons keep off its arrival's neighbours.
        let start = if air.is_some() { 0 } else { 1 };
        let sky = self.recipe.realm == Realm::Sky;
        // An official starting zone but the Peaceful Hills' holds lairs, and nothing else drawn.
        let starting = zone.role == ZoneRole::Start
            && zone.official.is_some()
            && !sky
            && biome != Biome::Peaceful;
        let holds = zone.role == ZoneRole::Biome || starting;
        if !holds || (sky && hex.distance(Hex::ORIGIN) <= start) {
            return drawn;
        }
        let draw = |salt: u64| {
            mix(self.seed ^ mix(0xD0_6E00 ^ salt ^ mix(hex.q as u64 ^ mix(hex.r as u64))))
        };
        if let Some(air) = air {
            let lairs = self.air_lairs(hex, biome, &air, draw, &mut drawn.refused);
            drawn.lairs = lairs.into_iter().map(|lair| (0, Arc::new(lair))).collect();
            drawn.air = true;
            return drawn;
        }
        if !starting {
            drawn.large = self.large_of(hex);
        }
        if plan.placed.contains_key(&hex) {
            return drawn;
        }
        let row = &plan.rows[&biome];
        let ranked = !starting && self.world.tier >= row.from_tier;
        let mut placed: Vec<Arc<PlacedDungeon>> = drawn.large.iter().cloned().collect();
        let recipes = plan.drawn(biome, KitClass::Recipe);
        let (mut used, mut recipe_lairs) = (BTreeSet::new(), 0);
        let two_levels = zone.two_levels();
        // Its outposts first, each on its level, so that its lairs keep off them.
        let list = zone
            .official
            .map_or("", |official| official.dungeon_list.as_str());
        let outposts = if starting { &[][..] } else { &row.outposts };
        let outposts: Vec<Option<&Arc<Kit>>> = (outposts.iter())
            .map(|outpost| {
                (plan.kits.named(&outpost.name()))
                    .filter(|_| outpost.stands_in(list, self.world.tier))
            })
            .collect();
        // What each free square holds, in a land that has its lairs by them. The recorded ones of two
        // levels don't.
        let squares = row.squares.filter(|_| !two_levels).map(|share| {
            let mut held = vec![Vec::new(); outposts.len() + 1];
            for at in self.free_squares(hex) {
                let shares = row.outposts.iter().map(|outpost| outpost.share);
                let shares = shares.zip(&outposts);
                let shares = shares.map(|(share, kit)| kit.map_or(0.0, |_| share));
                let mut left = unit(draw(mix(0x5A0A) ^ at.0));
                let taken = std::iter::once(share).chain(shares).position(|share| {
                    left -= share;
                    left < 0.0
                });
                if let Some(taken) = taken {
                    held[taken].push(at);
                }
            }
            held
        });
        let square = |at: &(u64, [i32; 2])| (at.0, Some(at.1));
        for (n, (outpost, kit)) in row.outposts.iter().zip(&outposts).enumerate() {
            let Some(kit) = kit else {
                continue;
            };
            let draw = |salt: u64| draw(mix(0x0B_9057 ^ n as u64) ^ salt);
            // A few at most: the conversion is exact.
            let whole = outpost.per_hex.floor() as u64;
            let count = whole + u64::from(unit(draw(0)) < outpost.per_hex.fract());
            let sites: Vec<(u64, Option<[i32; 2]>)> = match &squares {
                Some(held) => held[n + 1].iter().map(square).collect(),
                None => (0..count).map(|k| (k, None)).collect(),
            };
            let upper = two_levels && outpost.upper;
            for (k, at) in sites {
                let draw = |salt: u64| draw(mix(0x5172 ^ k) ^ salt);
                let site = self.lair_site(hex, kit, draw, (at, upper), &placed, &mut drawn.refused);
                if let Some(site) = site.map(Arc::new) {
                    drawn.lairs.push((draw(0x4A4E), Arc::clone(&site)));
                    placed.push(site);
                }
            }
        }
        // A few at most: the conversion is exact.
        let recipe_most = (plan.tuning.recipe_most as f64 * row.density).ceil() as usize;
        let sites: Vec<(u64, Option<[i32; 2]>)> = match &squares {
            Some(held) => held[0].iter().map(square).collect(),
            None => (0..site_count(row, draw))
                .map(|site| (site, None))
                .collect(),
        };
        for (site, at) in sites {
            let draw = |salt: u64| draw(mix(0x517E ^ site) ^ salt);
            let upper = two_levels && unit(draw(0x1E7E)) < UPPER_LAIRS;
            // A recipe lair at the row's share while a recipe design is left, else a lair.
            let recipe_ok = ranked && recipe_lairs < recipe_most;
            let on_level = |kit: &&Arc<Kit>| {
                !two_levels || row.level_of(&kit.name).is_none_or(|level| level == upper)
            };
            let recipes = recipes.iter().filter(on_level);
            let recipe_left =
                || (recipes.clone()).any(|kit| !used.contains(plan.kits.design_of(kit)));
            let lairs = (plan.drawn(biome, KitClass::Lair).iter()).filter(on_level);
            let kits: Vec<&Arc<Kit>> = match row.recipe {
                Some(share) if recipe_ok && recipe_left() && unit(draw(0)) < share => {
                    recipes.collect()
                }
                None if recipe_ok => lairs.chain(recipes).collect(),
                _ => lairs.collect(),
            };
            let Some(kit) = drawn_kit(&plan.kits, &kits, &used, draw(1), draw(2)) else {
                continue;
            };
            used.insert(plan.kits.design_of(kit));
            let lair = self.lair_site(hex, kit, draw, (at, upper), &placed, &mut drawn.refused);
            if let Some(lair) = lair.map(Arc::new) {
                recipe_lairs += usize::from(lair.class == KitClass::Recipe);
                drawn.lairs.push((draw(0x4A4E), Arc::clone(&lair)));
                placed.push(lair);
            }
        }
        drawn
    }

    /// Returns the lairs in the air of `hex`, of `biome`, whose row's record heights are `air`, by
    /// the draw `draw`, counting in `refused` the points each test refused. An admin's kit placed
    /// in the hex is its only lair.
    fn air_lairs(
        &self,
        hex: Hex,
        biome: Biome,
        air: &[f64; 11],
        draw: impl Fn(u64) -> u64,
        refused: &mut BTreeMap<Refusal, usize>,
    ) -> Vec<PlacedDungeon> {
        let plan = &*self.dungeons;
        let named: Vec<Arc<Kit>>;
        let (lairs, count) = match plan.placed.get(&hex) {
            Some(name) => {
                let list = plan.kits.list().iter();
                named = list.filter(|kit| kit.name == *name).cloned().collect();
                (&named[..], 1)
            }
            None => {
                let count = site_count(&plan.rows[&biome], &draw);
                (plan.drawn(biome, KitClass::Lair), count)
            }
        };
        let kits: Vec<&Arc<Kit>> = lairs.iter().collect();
        let (mut used, mut placed) = (BTreeSet::new(), Vec::new());
        for site in 0..count {
            let draw = |salt: u64| draw(mix(0x517E ^ site) ^ salt);
            let Some(kit) = drawn_kit(&plan.kits, &kits, &used, draw(1), draw(2)) else {
                continue;
            };
            used.insert(plan.kits.design_of(kit));
            let Some(layout) = (0..ASSEMBLY_TRIES).find_map(|n| assemble(kit, draw(3 + n))) else {
                continue;
            };
            let tries = u64::from(plan.tuning.air_tries);
            let lair = (0..tries).find_map(|n| {
                let point = self.point_in(hex, [0, 1, 2].map(|k| draw(0x100 + 3 * n + k)));
                // Within the world's height: the conversion is exact.
                let y = land::percentile(air, unit(draw(0x200 + n))).round() as i32;
                match self.air_lair_at(hex, kit, &layout, point, y, &placed) {
                    Ok(lair) => Some(lair),
                    Err(refusal) => {
                        *refused.entry(refusal).or_default() += 1;
                        None
                    }
                }
            });
            placed.extend(lair);
        }
        placed
    }

    /// `layout` of `kit` as a lair of `hex` in the air, its root's plug at `point`, its record at
    /// the height `y`, beside `others`, the hex's lairs so far, if the point holds it (module
    /// docs).
    fn air_lair_at(
        &self,
        hex: Hex,
        kit: &Arc<Kit>,
        layout: &Layout,
        [x, z]: [i32; 2],
        y: i32,
        others: &[PlacedDungeon],
    ) -> Result<PlacedDungeon, Refusal> {
        let lair = PlacedDungeon::new(Arc::clone(kit), layout.clone(), [x, 0, z])
            .with_class(self.dungeons.kits.class_of(kit));
        let record = lair.record_spot()[1];
        let lair = lair.at_height(y - record);
        self.fits(hex, &lair)?;
        let gap = self.dungeons.tuning.air_gap;
        if !others.iter().all(|other| apart(&lair, other, gap)) || !self.clear_of_larges(hex, &lair)
        {
            return Err(Refusal::Gap);
        }
        // Open sky over it: no natural ground over its highest cell, read every few blocks.
        let ((_, high), sky) = (lair.bounds(), self.sky.as_ref());
        let along = |low: i32, high: i32| (low..high).step_by(4).chain([high]);
        let covered = lair.footprints().iter().any(|&(low, top)| {
            along(low[0], top[0]).any(|x| {
                along(low[1], top[1]).any(|z| {
                    let ground = sky.and_then(|sky| sky.land().natural_top(x, z));
                    ground.is_some_and(|(y, _)| y > high[1])
                })
            })
        });
        if covered {
            return Err(Refusal::Covered);
        }
        Ok(lair)
    }

    /// Returns the large dungeon placed in `hex`, worked out once per ground.
    pub(super) fn large_of(&self, hex: Hex) -> Option<Arc<PlacedDungeon>> {
        let memo = || (self.dungeons.kept.lock()).unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = memo().get(&hex) {
            return found.clone();
        }
        let found = if self.gem_rules().is_some() {
            self.gem_large(hex).map(Arc::new)
        } else {
            self.large_sited(hex)
                .filter(|large| {
                    self.dungeons.placed.contains_key(&hex) || !self.gives_way(hex, large)
                })
                .and_then(|large| self.grounded(PlacedDungeon::clone(&large)))
                .map(Arc::new)
        };
        memo().insert(hex, found.clone());
        found
    }

    /// Whether `large`, sited in `hex`, gives way to a large dungeon sited within the tuning's
    /// `larges_gap` of it by a hex within two rings, of a higher rank ([`AdventureGround::large_of`]).
    fn gives_way(&self, hex: Hex, large: &PlacedDungeon) -> bool {
        let gap = self.dungeons.tuning.larges_gap;
        let ([x0, z0], [x1, z1]) = large.extent();
        let rank = self.large_rank(hex);
        hex.within_two().into_iter().skip(1).any(|other| {
            let Some(low) = self.large_square(other) else {
                return false;
            };
            let high = low.map(|v| v + LARGE_SQUARE - 1);
            let near = x1 + gap >= low[0]
                && x0 - gap <= high[0]
                && z1 + gap >= low[1]
                && z0 - gap <= high[1];
            near && self.large_rank(other) > rank
                && (self.large_sited(other)).is_some_and(|their| !far_apart(large, &their, gap))
        })
    }

    /// The rank of `hex`'s large dungeon among those near ([`AdventureGround::large_of`]): an
    /// admin's kit first, and with it one that stands on a ground of its own
    /// ([`OutpostRow::floor`]).
    fn large_rank(&self, hex: Hex) -> (bool, u64, Hex) {
        let draw =
            mix(self.seed ^ mix(0xD0_6E00 ^ 0x1A46E ^ mix(hex.q as u64 ^ mix(hex.r as u64))));
        let biome = self.zone_of(hex).map(|zone| self.recipe.zones[zone].biome);
        let row = biome.map(|biome| &self.dungeons.rows[&biome]);
        let own = row.is_some_and(|row| row.outposts.iter().any(|row| row.floor.is_some()));
        (own || self.dungeons.placed.contains_key(&hex), draw, hex)
    }

    /// Returns the large dungeon that `hex`'s own draw sites in its square, before its ground is
    /// read but for a five-star one's, worked out once per ground. That is an admin's kit placed in
    /// it. Otherwise it is its biome's draw at its row's chance, in a hex that may hold one
    /// ([`odd`]), from the row's first tier on.
    fn large_sited(&self, hex: Hex) -> Option<Arc<PlacedDungeon>> {
        let memo = || (self.dungeons.larges.lock()).unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = memo().get(&hex) {
            return found.clone();
        }
        let found = self.place_large(hex).map(Arc::new);
        memo().insert(hex, found.clone());
        found
    }

    /// [`AdventureGround::large_sited`], worked out.
    fn place_large(&self, hex: Hex) -> Option<PlacedDungeon> {
        let zone = &self.recipe.zones[self.zone_of(hex)?];
        let (biome, plan) = (zone.biome, &*self.dungeons);
        let row = &plan.rows[&biome];
        let sky = self.recipe.realm == Realm::Sky;
        if zone.role != ZoneRole::Biome
            || row.air.is_some()
            || (sky && hex.distance(Hex::ORIGIN) <= 1)
        {
            return None;
        }
        let draw = |salt: u64| self.large_draw(hex, salt);
        if let Some(name) = plan.placed.get(&hex) {
            let named: Vec<Arc<Kit>>;
            let kits = match name.as_str() {
                "lair" => plan.drawn(biome, KitClass::Lair),
                "recipe" => plan.drawn(biome, KitClass::Recipe),
                "dungeon" => plan.drawn(biome, KitClass::Large),
                name => {
                    let list = plan.kits.list().iter();
                    named = list.filter(|kit| kit.name == name).cloned().collect();
                    &named[..]
                }
            };
            return self.at_site(hex, kits, draw);
        }
        let ranked = self.world.tier >= row.from_tier;
        let holds = row.large_anywhere || odd(hex);
        if !ranked || !holds || unit(draw(1)) >= row.large {
            return None;
        }
        let five_star = FiveStarData::builtin();
        if let Some(five_star) = five_star.at(biome, self.world.tier, unit(draw(0x5F00))) {
            let kits = plan.drawn(biome, KitClass::FiveStar).iter();
            let (weights, mut kits): (Vec<f64>, Vec<&Arc<Kit>>) = kits
                .filter_map(|kit| Some((five_star.kits.get(&kit.name)?.weight, kit)))
                .unzip();
            // The drawn one, else another that stands on the site's ground, else a large dungeon.
            let first = weighted(&weights, unit(draw(2)));
            if let Some(head) = kits.get_mut(..=first) {
                head.rotate_right(1);
            }
            let kits = kits.into_iter().map(std::slice::from_ref);
            let mut sited = kits.filter_map(|kit| self.at_site(hex, kit, draw));
            if let Some(stands) = sited.find(|sited| self.grounded(sited.clone()).is_some()) {
                return Some(stands);
            }
        }
        // One an `outposts` row names stands at the row's levels alone (the leviathans' arenas).
        let at_level = |kit: &&Arc<Kit>| {
            let row = row.outposts.iter().find(|row| row.name() == kit.name);
            row.is_none_or(|row| row.stands_in(zone.dungeon_list, self.world.tier))
        };
        let kits: Vec<Arc<Kit>> = (plan.drawn(biome, KitClass::Large).iter())
            .filter(at_level)
            .cloned()
            .collect();
        let first = self.at_site(hex, &kits, draw)?;
        if row.level_of(&first.kit.name).is_none() || self.grounded(first.clone()).is_some() {
            return Some(first);
        }
        // Another where its own level does not reach under it.
        let others = kits.iter().filter(|kit| kit.name != first.kit.name);
        let mut sited = others.filter_map(|kit| self.at_site(hex, std::slice::from_ref(kit), draw));
        sited.find(|sited| self.grounded(sited.clone()).is_some())
    }

    /// The draws of `hex`'s large dungeon.
    fn large_draw(&self, hex: Hex, salt: u64) -> u64 {
        mix(self.seed ^ mix(0xD0_6E00 ^ salt ^ mix(hex.q as u64 ^ mix(hex.r as u64))))
    }

    /// Whether `hex` draws a large dungeon, which one aside: read by the ground itself, so no
    /// ground is read here (a five-star dungeon is chosen by the ground it would stand on).
    fn draws_large(&self, hex: Hex) -> bool {
        let Some(zone) = self.zone_of(hex).map(|zone| &self.recipe.zones[zone]) else {
            return false;
        };
        let plan = &*self.dungeons;
        let row = &plan.rows[&zone.biome];
        let sky = self.recipe.realm == Realm::Sky;
        if zone.role != ZoneRole::Biome
            || row.air.is_some()
            || (sky && hex.distance(Hex::ORIGIN) <= 1)
        {
            return false;
        }
        plan.placed.contains_key(&hex)
            || self.world.tier >= row.from_tier
                && (row.large_anywhere || odd(hex))
                && unit(self.large_draw(hex, 1)) < row.large
    }

    /// The square of `hex`'s large dungeon ([`AdventureGround::large_square`]) where it draws one,
    /// before any ground is read.
    pub(super) fn large_square_held(&self, hex: Hex) -> Option<[i32; 2]> {
        if self.dungeons.is_empty() || self.gem_rules().is_some() {
            return None;
        }
        self.draws_large(hex).then(|| self.large_square(hex))?
    }

    /// Returns the lowest corner of the world-aligned square of [`LARGE_SQUARE`] blocks that
    /// `hex`'s large dungeon is placed in.
    pub(super) fn large_square(&self, hex: Hex) -> Option<[i32; 2]> {
        let memo = || (self.dungeons.squares.lock()).unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = memo().get(&hex) {
            return *found;
        }
        let found = self.square_of(hex);
        memo().insert(hex, found);
        found
    }

    /// [`AdventureGround::large_square`], worked out.
    fn square_of(&self, hex: Hex) -> Option<[i32; 2]> {
        if self.gem_rules().is_some() {
            let centre = self
                .gem_large_column(hex)
                .or_else(|| self.gem_dragon_column(hex));
            return centre.map(|centre| centre.map(|v| v - LARGE_SQUARE / 2));
        }
        let [sx, sz] = self.layout.site(hex).map(f64::from);
        let side = f64::from(LARGE_SQUARE);
        // Within a few hundred blocks of a site of the layout: the conversions are exact.
        let (i0, j0) = ((sx / side).floor() as i32, (sz / side).floor() as i32);
        let mut near: Vec<(f64, [i32; 2])> = (i0 - 2..=i0 + 2)
            .flat_map(|i| (j0 - 2..=j0 + 2).map(move |j| [i * LARGE_SQUARE, j * LARGE_SQUARE]))
            .map(|low| {
                let [mx, mz] = low.map(|v| f64::from(v + LARGE_SQUARE / 2) + 0.5);
                ((mx - sx).hypot(mz - sz), low)
            })
            .filter(|&(distance, _)| distance <= SQUARE_REACH)
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        // The middle's block centre, an exact f32.
        let held = |low: [i32; 2]| {
            let [mx, mz] = low.map(|v| (v + LARGE_SQUARE / 2) as f32 + 0.5);
            self.layout.cell_at(mx, mz) == hex
        };
        let mut squares = near.into_iter().filter(|&(_, low)| held(low));
        // A few hundred blocks: the conversions are exact.
        if !self.on_the_relief(sx as i32, sz as i32) {
            return squares.next().map(|(_, low)| low);
        }
        // On the one relief the evenest square, without a river in it where there is one.
        let cost = |(distance, low): (f64, [i32; 2])| {
            let high = low.map(|v| v + LARGE_SQUARE - 1);
            let wet = if self.river_in(low, high, OFF_RIVER) {
                1_000.0
            } else {
                0.0
            };
            (self.rise_in(low, high) + wet + 0.05 * distance, low)
        };
        squares
            .map(cost)
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, low)| low)
    }

    /// Whether a river, a lake or a volcano of the world's one relief comes within `off` blocks of
    /// the box from `low` to `high`.
    pub(super) fn river_in(&self, low: [i32; 2], high: [i32; 2], off: i32) -> bool {
        const STEP: i32 = 6;
        let along = |axis: usize| {
            let (from, to) = (low[axis] - off, high[axis] + off);
            (from..to).step_by(STEP as usize).chain([to])
        };
        // Past the river's valley its map tells nothing: far from all water one read is enough.
        let middle = [0, 1].map(|axis| f64::from(low[axis] + high[axis]) / 2.0);
        let half = (0..2).map(|axis| f64::from(high[axis] - low[axis]) / 2.0 + f64::from(off));
        let corner = half.fold(0.0, f64::hypot);
        let corners = [0, 1, 2, 3, 4].map(|n| match n {
            4 => middle,
            n => [[low[0], high[0]][n % 2], [low[1], high[1]][n / 2]].map(f64::from),
        });
        let on_volcano = |[x, z]: [f64; 2]| {
            let volcano = self.atlas().volcano(x, z);
            volcano.is_some_and(|(far, volcano)| far < 0.9 * volcano.radius)
        };
        if off >= OFF_RIVER && corners.into_iter().any(on_volcano) {
            return true;
        }
        if corner + 12.0 < super::shapes::atlas::RIVER_REACH
            && self.atlas().water(middle[0], middle[1]).is_none()
        {
            return false;
        }
        // Half the diagonal between the points read, so that none slips through.
        let near = f64::from(STEP) / std::f64::consts::SQRT_2;
        along(0).any(|x| {
            along(1).any(|z| {
                let at = [f64::from(x) + 0.5, f64::from(z) + 0.5];
                self.relief.river(self.atlas(), 0.0, false, at).1 < near
            })
        })
    }

    /// `height` at the block column `(x, z)` of the one relief with its river's bed and banks in
    /// it.
    fn river_through(&self, [x, z]: [i32; 2], height: i32) -> i32 {
        let at = [f64::from(x) + 0.5, f64::from(z) + 0.5];
        let lift = self.lift();
        let (cut, away) = self
            .relief
            .river(self.atlas(), f64::from(height) - lift, true, at);
        let cut = cut + lift;
        let zone = self.ground_at(x, z);
        let frozen =
            |zone: usize| matches!(self.shapes[zone].place, Place::Land(land) if land.frozen);
        if away <= 0.0 && zone.is_some_and(frozen) {
            return self.sea_level();
        }
        // The banks at the foot of a floor steepen; past them the floor stands as it does.
        if away < f64::from(OFF_RIVER) - 2.0 {
            // Within the column: the conversion is exact.
            (cut.round() as i32).min(height)
        } else {
            height
        }
    }

    /// The squares of the large dungeons and the starts near the map column of the block column
    /// `(x, z)`, whose ground lies even for them ([`EvenSite`]), the starts last: they lie as they
    /// are.
    pub(super) fn even_sites_near(&self, [x, z]: [i32; 2]) -> Option<Arc<Vec<EvenSite>>> {
        use super::shapes::land::{SITES, SITES_NEAR, STARTS};
        if self.gem_rules().is_some() {
            return None;
        }
        let larges = !self.dungeons.is_empty();
        let origin = column_origin(x, z);
        let ctx = || GroundCtx::new(self, None);
        ctx().stamp(
            SITES_NEAR,
            origin.map(|v| v.div_euclid(COLUMN_EDGE)),
            || {
                let half = COLUMN_EDGE / 2;
                let home = self.layout.column_hex(origin[0] + half, origin[1] + half);
                let about = |hex: &Hex| {
                    let hex = *hex;
                    ctx().stamp(SITES, [hex.q, hex.r], || {
                        larges.then(|| self.large_site(hex)).flatten()
                    })
                };
                let start =
                    |hex: &Hex| ctx().stamp(STARTS, [hex.q, hex.r], || self.start_site(*hex));
                let hexes = home.within_two();
                let found = (hexes.iter().filter_map(about)).chain(hexes.iter().filter_map(start));
                let middle = origin.map(|v| f64::from(v + half));
                let near: Vec<EvenSite> = found
                    .map(|site| *site)
                    .filter(|site| site.away(middle) < SITE_OVER + f64::from(COLUMN_EDGE))
                    .collect();
                (!near.is_empty()).then_some(near)
            },
        )
    }

    /// The even ground of `hex`'s large dungeon, if it has one on dry land of the one relief.
    fn large_site(&self, hex: Hex) -> Option<EvenSite> {
        let low = self.large_square_held(hex)?;
        let high = low.map(|v| v + LARGE_SQUARE - 1);
        if self.river_in(low, high, OFF_RIVER) {
            return None;
        }
        let mut heights = Vec::with_capacity(25);
        for (i, k) in (0..5).flat_map(|i| (0..5).map(move |k| (i, k))) {
            let [x, z] = [
                low[0] + i * (LARGE_SQUARE - 1) / 4,
                low[1] + k * (LARGE_SQUARE - 1) / 4,
            ];
            heights.push(self.dry_relief(x, z)?);
        }
        heights.sort_by(f64::total_cmp);
        Some(EvenSite {
            low,
            side: LARGE_SQUARE,
            level: heights[heights.len() / 2],
        })
    }

    /// The even ground about the start of `hex`, if it is one on dry land of the one relief: as
    /// high as the land about it lies.
    pub(super) fn start_site(&self, hex: Hex) -> Option<EvenSite> {
        let middle = self.start_place(hex)?;
        let along = || (-START_ABOUT..=START_ABOUT).step_by(START_STEP as usize);
        let mut heights: Vec<f64> = along()
            .flat_map(|dx| along().map(move |dz| [middle[0] + dx, middle[1] + dz]))
            .filter_map(|[x, z]| self.dry_ground(x, z, true))
            .collect();
        heights.sort_by(f64::total_cmp);
        let level = heights.get(heights.len() / 2)?.round();
        // The tutorial's village stands at its official height: there the land comes to it.
        let level = match self.recipe.realm {
            Realm::Tutorial => self.shape_of(self.ground_at(middle[0], middle[1])).base(),
            _ => level,
        };
        Some(EvenSite {
            low: middle.map(|v| v - START_SQUARE / 2),
            side: START_SQUARE,
            level: level.max(f64::from(self.sea_level() + 3)),
        })
    }

    /// Where the start of `hex` stands on the one relief, `None` for any other hex: the arrival's
    /// in its column, any other near its site where the land lies evenest, off rivers and the
    /// shore.
    pub(super) fn start_place(&self, hex: Hex) -> Option<[i32; 2]> {
        let zone = &self.recipe.zones[self.zone_of(hex)?];
        // Players arrive on a two-level land's plates, which lie even.
        let aside = zone.two_levels() || self.gem_rules().is_some() || self.starts_afloat(hex);
        if zone.role != ZoneRole::Start || aside {
            return None;
        }
        if hex == self.spawn_hex {
            let [x, z] = self.spawn_column();
            return self.on_the_relief(x, z).then_some([x, z]);
        }
        // Within the world: the conversions are exact.
        let site = self.layout.site(hex).map(|v| v.floor() as i32);
        let half = START_SQUARE / 2;
        let along = || (-START_MOVES..=START_MOVES).step_by(START_STEP as usize);
        let held = |[x, z]: [i32; 2]| {
            let mut corners =
                [[-half, -half], [-half, half], [half, -half], [half, half]].into_iter();
            corners.all(|[dx, dz]| {
                let at = [x + dx, z + dz].map(|v| v as f32 + 0.5);
                self.layout.cell_at(at[0], at[1]) == hex
            })
        };
        let boxed = |[x, z]: [i32; 2]| ([x - half, z - half], [x + half, z + half]);
        let mut places: Vec<(f64, [i32; 2])> = along()
            .flat_map(|dx| along().map(move |dz| [dx, dz]))
            .map(|[dx, dz]| {
                (
                    f64::from(dx).hypot(f64::from(dz)),
                    [site[0] + dx, site[1] + dz],
                )
            })
            .filter(|&(_, at)| held(at))
            .map(|(far, at)| (self.rise_in(boxed(at).0, boxed(at).1) + 0.05 * far, at))
            .collect();
        places.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        // The evenest on the map that is high and dry on the ground too: no shore and no valley's
        // floor.
        let least = f64::from(self.sea_level() + START_OVER_SEA);
        let dry = |&[x, z]: &[i32; 2]| {
            let (low, high) = boxed([x, z]);
            let steps = [-half, 0, half];
            let mut points = steps.iter().flat_map(|dx| steps.map(|dz| [x + dx, z + dz]));
            points.all(|[x, z]| {
                self.dry_ground(x, z, true)
                    .is_some_and(|height| height >= least)
            }) && !self.river_in(low, high, OFF_RIVER)
        };
        places.into_iter().map(|(_, at)| at).find(dry)
    }

    /// How far the world's one relief rises and falls in the box from `low` to `high`, in blocks.
    fn rise_in(&self, low: [i32; 2], high: [i32; 2]) -> f64 {
        let along = |axis: usize| {
            (0..5)
                .map(move |k| f64::from(low[axis]) + f64::from(k * (high[axis] - low[axis])) / 4.0)
        };
        let heights = along(0).flat_map(|x| along(1).map(move |z| self.atlas().height(x, z)));
        let (least, most) = heights.fold((f64::MAX, f64::MIN), |(least, most), height| {
            (least.min(height), most.max(height))
        });
        most - least
    }

    /// Returns a kit of `kits` as `hex`'s large dungeon in its square
    /// ([`AdventureGround::large_square`]), with its root's plug over the square's middle: the
    /// first of the hex's layouts that stays inside the square, and that has a place for each of a
    /// five-star run's quests.
    fn at_site(
        &self,
        hex: Hex,
        kits: &[Arc<Kit>],
        draw: impl Fn(u64) -> u64,
    ) -> Option<PlacedDungeon> {
        // The variation's draw comes after the assembly's seeds.
        let kits: Vec<&Arc<Kit>> = kits.iter().collect();
        let (all, unused) = (&self.dungeons.kits, BTreeSet::new());
        let kit = drawn_kit(all, &kits, &unused, draw(2), draw(3 + ASSEMBLY_TRIES))?;
        let low = self.large_square(hex)?;
        let [x, z] = low.map(|v| v + LARGE_SQUARE / 2);
        let class = self.dungeons.kits.class_of(kit);
        let inside = |placed: &PlacedDungeon| {
            let (from, to) = placed.extent();
            (0..2).all(|a| from[a] >= low[a] && to[a] < low[a] + LARGE_SQUARE)
                && FiveStarRow::of(placed).is_none_or(|(_, row)| row.fits(placed))
        };
        let placed = (0..ASSEMBLY_TRIES)
            .filter_map(|n| assemble(kit, draw(3 + n)))
            .map(|layout| PlacedDungeon::new(Arc::clone(kit), layout, [x, 0, z]).with_class(class))
            .find(inside)?;
        let foot = self.foot_of(&placed.kit, &placed.layout, [x, z], false);
        Some(placed.with_foot(foot))
    }

    /// Where `kit`'s `layout` stands on the ground, for a dungeon near the block column `(x, z)` on
    /// the world's one relief ([`Footing`]); none elsewhere.
    fn foot_of(
        &self,
        kit: &Kit,
        layout: &Layout,
        [x, z]: [i32; 2],
        hangs: bool,
    ) -> Option<Footing> {
        if !self.on_the_relief(x, z) {
            return None;
        }
        let zone = self.zone_at(x, z);
        let island = zone.is_some_and(|zone| self.recipe.zones[zone].biome == Biome::Isles);
        let kits = &self.dungeons.kits;
        Footing::new(&kits.feet, kits.source(), (kit, layout), [island, hangs])
    }

    /// Where `kit`'s `layout` stands on an island of the sky, or with `hangs` what of it lies under
    /// the island ([`Footing`]).
    pub(super) fn sky_foot(&self, kit: &Kit, layout: &Layout, hangs: bool) -> Option<Footing> {
        let kits = &self.dungeons.kits;
        Footing::new(&kits.feet, kits.source(), (kit, layout), [false, hangs])
    }

    /// Whether the ground under what hangs of `placed` would have to be dug away deeper than
    /// [`LARGE_STEP`]: it would hang in a pit.
    fn in_a_pit(&self, placed: &PlacedDungeon) -> bool {
        let ([x0, z0], [x1, z1]) = placed.extent();
        (x0..=x1).step_by(8).any(|x| {
            (z0..=z1).step_by(8).any(|z| {
                let roof = placed.roof(x, z);
                roof.is_some_and(|roof| self.natural_at(x, z).height - roof > LARGE_STEP)
            })
        })
    }

    /// `placed`, a large dungeon sited in its square ([`AdventureGround::at_site`]), on its ground.
    /// Its root's plug sits one cell above the median natural ground around its footprints, where
    /// that is dry. Or it sits on the sea where its ring lies under it ([`PlacedDungeon::on_sea`]).
    /// The Uplands' five-star dungeons hang at their row's height over any ground (seen: 49 of 49).
    /// Every five-star dungeon's map record is in the middle of its box. It stays in the square's bounds ([`AdventureGround::in_square`]).
    fn grounded(&self, placed: PlacedDungeon) -> Option<PlacedDungeon> {
        let five_star = placed.class == KitClass::FiveStar;
        let hangs = FiveStarRow::of(&placed).and_then(|(_, row)| row.plug_y);
        let placed = if let Some(plug_y) = hangs {
            placed.at_height(plug_y)
        } else if self.on_the_sea(&placed) {
            placed.on_sea(self.sea_level())
        } else {
            let [x, _, z] = placed.origin;
            let (placed, around) = self.on_ground(placed)?;
            if !placed.upper() && self.wet(x, z) {
                return None;
            }
            if !placed.upper() && self.on_the_relief(x, z) {
                let ends = around.first().into_iter().chain(around.last());
                let steep = ends.map(|end| (end - placed.floor()).abs()).max();
                let (low, high) = placed.extent();
                let wet = self.river_in(low, high, OFF_RIVER);
                if wet || steep.is_some_and(|step| step > LARGE_STEP) || self.in_a_pit(&placed) {
                    return None;
                }
            }
            placed
        };
        let placed = if five_star {
            placed.with_box_record()
        } else {
            placed
        };
        self.in_square(&placed).ok()?;
        (!self.in_peaceful(&placed)).then_some(placed)
    }

    /// Whether `placed`, a large dungeon of the hex beside, reaches into the Peaceful Hills, which
    /// hold none.
    fn in_peaceful(&self, placed: &PlacedDungeon) -> bool {
        let ([x0, z0], [x1, z1]) = placed.extent();
        let peaceful = |x: i32, z: i32| {
            let zone = self.zone_at(x, z);
            zone.is_some_and(|zone| self.recipe.zones[zone].biome == Biome::Peaceful)
        };
        let across = |low: i32, high: i32| [low, low + (high - low) / 2, high];
        across(x0, x1)
            .into_iter()
            .any(|x| across(z0, z1).into_iter().any(|z| peaceful(x, z)))
    }

    /// Whether `placed` is on the sea: half or more of the points around its footprints
    /// ([`FLOOR_RING`]) lie under it, so that the median of their tops (the sea's where it covers
    /// the ground) is the sea's.
    pub(super) fn on_the_sea(&self, placed: &PlacedDungeon) -> bool {
        let points = self.ring_of(placed);
        let wet = points
            .iter()
            .filter(|&&[x, z]| self.under_sea(x, z))
            .count();
        !points.is_empty() && 2 * wet >= points.len()
    }

    /// Whether the natural ground of the block column `(x, z)` lies under the sea: the water a
    /// flooding zone holds up to the ground's sea level ([`AdventureGround::sea_level`],
    /// `AdventureGround::water_of`), not a lake's or a shape's liquid.
    pub(crate) fn under_sea(&self, x: i32, z: i32) -> bool {
        let natural = self.natural_at(x, z);
        let level = self.sea_level();
        natural.height < level
            && match natural.wet.liquid {
                None => self.water_of(natural.zone, natural.wet) == level,
                Some(liquid) => self.sea.is_some() && liquid == (level, self.sea_kind()),
            }
    }

    /// Places `placed` on the ground ([`AdventureGround::placed_on`]): on the upper level in a
    /// two-level zone where [`UPPER_SHARE`] of the ring around it has one that its shape places
    /// floors on, otherwise on the lower ground; a kit of one level alone on that level or nowhere
    /// ([`DungeonRow::level_of`]).
    pub(super) fn on_ground(&self, placed: PlacedDungeon) -> Option<(PlacedDungeon, Vec<i32>)> {
        let around = self.levels_around(&placed);
        let [x, _, z] = placed.origin;
        let zone = self.zone_at(x, z).map(|zone| &self.recipe.zones[zone]);
        let zone = zone.filter(|zone| zone.two_levels());
        let level =
            zone.and_then(|zone| self.dungeons.rows[&zone.biome].level_of(&placed.kit.name));
        let stands_upper = zone.is_some() && self.stands_upper(&placed, &around);
        if level == Some(true) && !stands_upper {
            return None;
        }
        // Rooms as deep as the plates are high would reach the ground under them.
        let deep = -placed.layout.bounds(&placed.kit).0[1];
        let through = deep > PLATE_DEEP && self.on_the_relief(x, z);
        let upper = level.unwrap_or(stands_upper && !through);
        self.placed_on(placed, upper, around)
    }

    /// `placed` on the upper level (`upper`) or its lower ground. `around` is the natural levels
    /// around its footprints ([`AdventureGround::levels_around`]), with that level's heights
    /// there, sorted. Its root's plug sits one cell above their median, or above its own
    /// row's [`OutpostRow::floor`]. Its ramp ([`FLOOR_RAMP`]) is half the largest step from its floor to them.
    fn placed_on(
        &self,
        placed: PlacedDungeon,
        upper: bool,
        around: Vec<Levels>,
    ) -> Option<(PlacedDungeon, Vec<i32>)> {
        let mut heights: Vec<i32> = (around.into_iter())
            .filter_map(|levels| on_level(levels, upper))
            .collect();
        heights.sort_unstable();
        let [x, _, z] = placed.origin;
        let zone = self.zone_at(x, z).map(|zone| self.recipe.zones[zone].biome);
        let row = zone.map(|biome| &self.dungeons.rows[&biome]);
        let own = row.and_then(|row| {
            let mut rows = row.outposts.iter().filter(|row| row.floor.is_some());
            rows.find(|row| row.name() == placed.kit.name)?.floor
        });
        let floor = own.or_else(|| heights.get(heights.len() / 2).copied())?;
        // Legacy ground under the sea's level is shore; a redone shape's dry ground there is land
        // (the Uplands' floor lies under it on a third of its columns, dry in captures).
        let legacy = self.legacy_of(self.natural_at(x, z).zone).is_some();
        let liquid = self.liquid_top(x, z).map(|(top, _)| top);
        let least = liquid.max(legacy.then_some(self.sea_level()));
        if least.is_some_and(|least| floor <= least + 1) {
            return None;
        }
        // Sorted: the largest step is to the lowest or the highest.
        let step = (floor - heights.first()?).max(heights.last()? - floor);
        let ramp = if self.on_the_relief(x, z) && !upper {
            // A few hundred blocks at most: the conversion is exact.
            let ramp = (f64::from(step) * RELIEF_RAMP).ceil() as i32;
            ramp.clamp(RELIEF_RAMP_LEAST, RELIEF_RAMP_MOST)
        } else {
            (step / 2).clamp(FLOOR_RAMP, FLOOR_RAMP_MOST)
        };
        let placed = placed.with_floor(floor).with_ramp(ramp);
        let placed = if upper {
            let [x, _, z] = placed.origin;
            let root = self.foot_of(&placed.kit, &placed.layout, [x, z], true);
            placed.on_upper().with_foot(None).with_root(root)
        } else {
            placed
        };
        Some((placed, heights))
    }

    /// `placed` on dry land of the one relief, in a world whose dungeons stand on their squares'
    /// tops elsewhere: the ground makes room for it as in an adventure world. None where it is too
    /// steep.
    pub(super) fn seated(&self, placed: PlacedDungeon) -> Option<PlacedDungeon> {
        let [x, _, z] = placed.origin;
        let foot = self.foot_of(&placed.kit, &placed.layout, [x, z], false);
        let placed = placed.with_foot(foot);
        let around = self.levels_around(&placed);
        let (placed, around) = self.placed_on(placed, false, around)?;
        let ends = around.first().into_iter().chain(around.last());
        let steep = ends.map(|end| (end - placed.floor()).abs()).max();
        (steep.is_none_or(|step| step <= LARGE_STEP) && !self.in_a_pit(&placed)).then_some(placed)
    }

    /// Whether the block column `(x, z)`'s zone stands on the world's one relief
    /// ([`super::shapes::land`]).
    pub(super) fn on_the_relief(&self, x: i32, z: i32) -> bool {
        self.ground_at(x, z)
            .is_some_and(|zone| matches!(self.shapes[zone].place, Place::Land(_)))
    }

    /// Whether `placed`, with `around` the levels of the ring around its footprints, sits on its
    /// ground's upper level. It does when [`UPPER_SHARE`] of the ring has one, and its shape
    /// places a floor at their median on it ([`super::shapes::Shape::pad_level`]). A canopy's
    /// shape places none.
    fn stands_upper(&self, placed: &PlacedDungeon, around: &[Levels]) -> bool {
        let mut uppers: Vec<i32> = around.iter().filter_map(|levels| levels.upper).collect();
        // A few dozen points: the conversions are exact.
        if uppers.is_empty() || (uppers.len() as f64) < UPPER_SHARE * around.len() as f64 {
            return false;
        }
        uppers.sort_unstable();
        let [x, _, z] = placed.origin;
        let natural = self.natural_at(x, z);
        let shape = self.shape_of(natural.zone);
        shape.pad_level(&natural, uppers[uppers.len() / 2]) == Level::Upper
    }

    /// Whether `placed`, a large dungeon in its square ([`AdventureGround::large_square`]), stays
    /// within the world's height, with its ramp clear of the spawn's plateau, and off the spawn
    /// shrines with [`CLEAR_MARGIN`].
    fn in_square(&self, placed: &PlacedDungeon) -> Result<(), Refusal> {
        self.in_height(placed)?;
        let (low, high) = placed.extent();
        if self.meets_shrine(low, high) {
            return Err(Refusal::Cell);
        }
        self.off_plateau(placed)
    }

    /// Whether `placed` stays within the world's height.
    fn in_height(&self, placed: &PlacedDungeon) -> Result<(), Refusal> {
        let (low, high) = placed.layout.bounds(&placed.kit);
        let lowest = FiveStarRow::of(placed).and_then(|(_, row)| row.lowest_y);
        if placed.origin[1] + low[1] < lowest.unwrap_or(4) || placed.origin[1] + high[1] > 255 {
            return Err(Refusal::Sea);
        }
        Ok(())
    }

    /// Whether `placed`, a dungeon of `hex`, stays within the world's height, inside the hex's
    /// cell with [`CLEAR_MARGIN`] around it, and with its ramp clear of the spawn's plateau.
    pub(super) fn fits(&self, hex: Hex, placed: &PlacedDungeon) -> Result<(), Refusal> {
        self.in_height(placed)?;
        if !self.in_cell(hex, placed) {
            return Err(Refusal::Cell);
        }
        self.off_plateau(placed)
    }

    /// Whether `placed`, including [`CLEAR_MARGIN`] around it, lies inside `hex`'s cell, as a
    /// decoration lies inside its cell, so that each stays in its zone. A cell of the layout is
    /// convex, so it is enough that its box's corners do.
    fn in_cell(&self, hex: Hex, placed: &PlacedDungeon) -> bool {
        let ([x0, z0], [x1, z1]) = placed.extent();
        let m = CLEAR_MARGIN;
        [
            (x0 - m, z0 - m),
            (x0 - m, z1 + m),
            (x1 + m, z0 - m),
            (x1 + m, z1 + m),
        ]
        .into_iter()
        .all(|(cx, cz)| self.layout.cell_at(cx as f32 + 0.5, cz as f32 + 0.5) == hex)
    }

    /// Whether `placed`'s ramp stays clear of the spawn's plateau and the plateau's ramp.
    fn off_plateau(&self, placed: &PlacedDungeon) -> Result<(), Refusal> {
        let ([x0, z0], [x1, z1]) = placed.extent();
        let (px, pz) = (self.spawn[0], self.spawn[1]);
        let m = placed.ramp().max(CLEAR_MARGIN);
        let dx = (f64::from(x0 - m) - px)
            .max(px - f64::from(x1 + m))
            .max(0.0);
        let dz = (f64::from(z0 - m) - pz)
            .max(pz - f64::from(z1 + m))
            .max(0.0);
        let clear = PLATEAU_RADIUS + PLATEAU_RAMP;
        if dx * dx + dz * dz <= clear * clear {
            return Err(Refusal::Cell);
        }
        Ok(())
    }

    /// The squares of [`LAIR_SQUARE`] blocks whose middle `hex` holds ([`SQUARE_HELD`]) and no large
    /// dungeon's square near covers, each its key and its middle, in the order of the keys.
    fn free_squares(&self, hex: Hex) -> Vec<(u64, [i32; 2])> {
        // Within a few hundred blocks of a site of the layout: the conversions are exact.
        let site = self.layout.site(hex).map(f64::from);
        let [i0, j0] = site.map(|v| (v / f64::from(LAIR_SQUARE)).floor() as i32);
        // A cell of the layout reaches at most its size and its site's jitter from the site.
        let [wx, wz] = self.layout.hex_size().map(f64::from);
        let reach = (2.0 * wx.max(wz) / f64::from(LAIR_SQUARE)).ceil() as i32;
        let around = (-reach..=reach).flat_map(|i| (-reach..=reach).map(move |j| [i0 + i, j0 + j]));
        let held = |[x, z]: [i32; 2]| {
            let d = SQUARE_HELD;
            let mut corners = [[-d, -d], [-d, d], [d, -d], [d, d]].into_iter();
            corners.all(|[a, b]| {
                let at = [x + a, z + b].map(|v| v as f32 + 0.5);
                self.layout.cell_at(at[0], at[1]) == hex
            })
        };
        let mut squares: Vec<[i32; 2]> = around
            .map(|square| square.map(|v| v * LAIR_SQUARE + LAIR_SQUARE / 2))
            .filter(|&middle| held(middle))
            .collect();
        for other in hex.within_two() {
            let Some(low) = self.large_square(other) else {
                continue;
            };
            let under = |middle: &[i32; 2]| {
                (0..2).all(|axis| (low[axis]..low[axis] + LARGE_SQUARE).contains(&middle[axis]))
            };
            if squares.iter().any(under) && self.large_of(other).is_some() {
                squares.retain(|middle| !under(middle));
            }
        }
        let key = |[x, z]: [i32; 2]| mix(self.seed ^ mix(x as u64 ^ mix(z as u64)));
        let mut squares: Vec<_> = (squares.into_iter()).map(|at| (key(at), at)).collect();
        squares.sort_unstable();
        squares
    }

    /// `kit` as a lair site of `hex` beside `others`, the hex's dungeons so far, on its upper
    /// level where `upper`: on the ring through the middle `at` of its square ([`LAIR_SQUARE`]), or
    /// without one assembled once by `draw`'s seeds and tried at the site's points. Each point
    /// refused is counted in `refused`, a square's last alone.
    fn lair_site(
        &self,
        hex: Hex,
        kit: &Arc<Kit>,
        draw: impl Fn(u64) -> u64,
        (at, upper): (Option<[i32; 2]>, bool),
        others: &[Arc<PlacedDungeon>],
        refused: &mut BTreeMap<Refusal, usize>,
    ) -> Option<PlacedDungeon> {
        if let Some(at) = at {
            // On the relief where the ground lies evenest in its square, and nowhere on a slope a
            // floor would cut a step into.
            let spreads = [EVEN_SPREAD, self.dungeons.tuning.site_spread, LARGE_STEP];
            let relief = !upper && self.on_the_relief(at[0], at[1]);
            let spreads = if relief { &spreads[..] } else { &[i32::MAX] };
            let mut last = None;
            let tries = spreads
                .iter()
                .flat_map(|&most| (0..SQUARE_TRIES).map(move |n| (most, n)));
            let lair = tries.into_iter().find_map(|(most, n)| {
                let layout = assemble(kit, draw(3 + n))?;
                let slide = draw(0x100 + n);
                let axis = (slide & 1) as usize;
                // At most the slide: the conversion is exact.
                let by = ((slide >> 1) % (LAIR_SLIDE + 1)) as i32;
                let mut point = at;
                let first = at[axis].rem_euclid(LARGE_SQUARE) < LAIR_SQUARE;
                point[axis] += if first { by } else { -by };
                let lair = PlacedDungeon::new(Arc::clone(kit), layout, [point[0], 0, point[1]]);
                let lair = self.lair_at(hex, lair, others, upper, most);
                lair.map_err(|refusal| last = Some(refusal)).ok()
            });
            if let Some(refusal) = last.filter(|_| lair.is_none()) {
                *refused.entry(refusal).or_default() += 1;
            }
            return lair;
        }
        let layout = (0..ASSEMBLY_TRIES).find_map(|n| assemble(kit, draw(3 + n)))?;
        let [sx, sz] = self.layout.site(hex).map(|v| v as i32);
        let even = self.on_the_relief(sx, sz) && !upper;
        // Hills leave less even ground than the plains the tuning's count was found on.
        let more = if even { RELIEF_TRIES } else { 1 };
        let tries = more * u64::from(self.dungeons.tuning.site_tries);
        (0..tries).find_map(|n| {
            let point = self.point_in(hex, [0, 1, 2].map(|k| draw(0x100 + 3 * n + k)));
            let spread = if even && 4 * n < EVEN_TRIES * tries {
                EVEN_SPREAD
            } else {
                self.dungeons.tuning.site_spread
            };
            let lair = PlacedDungeon::new(Arc::clone(kit), layout.clone(), [point[0], 0, point[1]]);
            match self.lair_at(hex, lair, others, upper, spread) {
                Ok(lair) => Some(lair),
                Err(refusal) => {
                    *refused.entry(refusal).or_default() += 1;
                    None
                }
            }
        })
    }

    /// `lair` as one of `hex` where it stands. Its plug sits one cell above the median
    /// natural ground around its footprints, on the upper level where `upper`, else on the lower
    /// ground. It goes beside `others`, the hex's dungeons so far, and the large dungeons near, if
    /// the point holds it and its ground rises and falls by `most` blocks at most. In a square off
    /// the relief that is any ground, as a large dungeon's (seen: as many on the Cerise Sandsea's
    /// hills as on the Wastelands' plain).
    fn lair_at(
        &self,
        hex: Hex,
        lair: PlacedDungeon,
        others: &[Arc<PlacedDungeon>],
        upper: bool,
        most: i32,
    ) -> Result<PlacedDungeon, Refusal> {
        let class = self.dungeons.kits.class_of(&lair.kit);
        let lair = lair.with_class(class);
        let [x, _, z] = lair.origin;
        // What its floor leaves as it is first, the cheapest first: the hex's gaps, its cell, the
        // large dungeons' gaps, the water; the ground's reads cost more.
        let tuning = &self.dungeons.tuning;
        if !others
            .iter()
            .all(|other| far_apart(&lair, other, tuning.gap))
        {
            return Err(Refusal::Gap);
        }
        if !self.in_cell(hex, &lair) {
            return Err(Refusal::Cell);
        }
        if !(self.shrines().iter()).all(|s| far_apart(&lair, &s.dungeon, tuning.gap)) {
            return Err(Refusal::Gap);
        }
        if !self.clear_of_larges(hex, &lair) {
            return Err(Refusal::Gap);
        }
        let (low, high) = lair.extent();
        if !upper && self.on_the_relief(x, z) && self.river_in(low, high, OFF_RIVER) {
            return Err(Refusal::Sea);
        }
        // Water under an upper level's lair is no matter.
        if !upper && self.wet(x, z) {
            return Err(Refusal::Sea);
        }
        // The rock around its rooms would close a ramp up to the plate.
        if upper && self.on_the_relief(x, z) {
            let (low, high) = (low.map(|v| v - OFF_RAMP), high.map(|v| v + OFF_RAMP));
            let zone = self.ground_at(x, z);
            if (self.shape_of(zone)).reserved(&GroundCtx::new(self, zone), low, high) {
                return Err(Refusal::Gap);
            }
        }
        // A 3 * 3 grid over its footprint's box, and the ring around it, on its level (a lair drawn
        // on the upper level is placed there or nowhere). The grid alone, read first, may already
        // rise and fall too far.
        let ([x0, z0], [x1, z1]) = lair.extent();
        let grid = |low: i32, high: i32| [low, low + (high - low) / 2, high];
        let mut heights: Vec<i32> = (grid(x0, x1).into_iter())
            .flat_map(|x| grid(z0, z1).map(move |z| (x, z)))
            .filter_map(|(x, z)| on_level(self.levels_planned(x, z), upper))
            .collect();
        let spread = |heights: &[i32]| {
            let (low, high) = (heights.iter().min(), heights.iter().max());
            low.zip(high).is_some_and(|(low, high)| high - low > most)
        };
        if spread(&heights) {
            return Err(Refusal::Spread);
        }
        // Where it stands on that ground takes the longest to work out: for a site that held so
        // far.
        let lair = if upper {
            lair
        } else {
            let foot = self.foot_of(&lair.kit, &lair.layout, [x, z], false);
            lair.with_foot(foot)
        };
        let around = self.levels_around(&lair);
        if upper && !self.stands_upper(&lair, &around) {
            return Err(Refusal::Level);
        }
        let (lair, around) = self.placed_on(lair, upper, around).ok_or(Refusal::Sea)?;
        // Its floor would move a pond's shore.
        let (low, high) = lair.extent();
        let ramp = lair.ramp();
        let wide = (low.map(|v| v - ramp), high.map(|v| v + ramp));
        let by_pond = |pond: Arc<super::shapes::land::Pond>| pond.meets(wide.0, wide.1, 0.0);
        if self.on_the_relief(x, z) && self.ponds_near(wide.0, wide.1).any(by_pond) {
            return Err(Refusal::Sea);
        }
        self.in_height(&lair)?;
        self.off_plateau(&lair)?;
        heights.extend(around);
        if spread(&heights) {
            return Err(Refusal::Spread);
        }
        Ok(lair)
    }

    /// Whether `lair`, a lair of `hex`, keeps clear of the large dungeons near, its hex's and its
    /// neighbours' ([`AdventureGround::large_of`]): its boss spot `large_gap` from each one's plug,
    /// its footprints `gap` from each one's ([`far_apart`]).
    fn clear_of_larges(&self, hex: Hex, lair: &PlacedDungeon) -> bool {
        let tuning = &self.dungeons.tuning;
        let (gap, large_gap) = (tuning.gap, tuning.large_gap);
        let [bx, _, bz] = lair.record_spot();
        let ([x0, z0], [x1, z1]) = lair.extent();
        // A square's middle lies within SQUARE_REACH of its hex's site, and its corners half its
        // diagonal farther. So a boss spot farther than that plus the gaps, the lair's box
        // included, from a site meets nothing of that hex's.
        let half_diagonal = f64::from(LARGE_SQUARE) / std::f64::consts::SQRT_2;
        let lair_reach = large_gap.max(gap + (x1 - x0) + (z1 - z0));
        let reach = SQUARE_REACH + half_diagonal + f64::from(lair_reach);
        hex.within_two().into_iter().all(|other| {
            let [sx, sz] = self.layout.site(other).map(f64::from);
            if (f64::from(bx) - sx).hypot(f64::from(bz) - sz) > reach {
                return true;
            }
            let Some(low) = self.large_square(other) else {
                return true;
            };
            let [mx, mz] = low.map(|v| v + LARGE_SQUARE / 2);
            let (dx, dz) = (i64::from(bx - mx), i64::from(bz - mz));
            let near_plug = dx * dx + dz * dz < i64::from(large_gap).pow(2);
            let high = low.map(|v| v + LARGE_SQUARE - 1);
            let meets_square = x1 + gap >= low[0]
                && x0 - gap <= high[0]
                && z1 + gap >= low[1]
                && z0 - gap <= high[1];
            if !near_plug && !meets_square {
                return true;
            }
            self.large_of(other)
                .is_none_or(|large| !near_plug && far_apart(lair, &large, gap))
        })
    }

    /// Returns the natural heights, sorted, around `placed`'s footprints on the level it sits on
    /// ([`PlacedDungeon::upper`]; points with none are left out):
    /// [`AdventureGround::levels_around`].
    #[cfg(test)]
    pub(super) fn ground_around(&self, placed: &PlacedDungeon) -> Vec<i32> {
        let mut heights: Vec<i32> = (self.levels_around(placed).into_iter())
            .filter_map(|levels| on_level(levels, placed.upper()))
            .collect();
        heights.sort_unstable();
        heights
    }

    /// The natural levels ([`AdventureGround::levels_planned`]) at the points around `placed`'s
    /// footprints ([`AdventureGround::ring_of`]).
    pub(super) fn levels_around(&self, placed: &PlacedDungeon) -> Vec<Levels> {
        (self.ring_of(placed).into_iter())
            .map(|[x, z]| self.levels_planned(x, z))
            .collect()
    }

    /// The points around `placed`'s footprints: [`FLOOR_RING`] blocks outside each footprint's
    /// sides, every [`FLOOR_STEP`] blocks along them and at their corners, but for points inside
    /// or beside a footprint.
    fn ring_of(&self, placed: &PlacedDungeon) -> Vec<[i32; 2]> {
        self.rings_of(placed, &FLOOR_RING)
    }

    /// [`AdventureGround::ring_of`]'s points on the rings `rings` blocks outside the footprints.
    fn rings_of(&self, placed: &PlacedDungeon, rings: &[i32]) -> Vec<[i32; 2]> {
        if let Some(foot) = placed.foot() {
            let [x, _, z] = placed.origin;
            let ring = rings.iter().flat_map(|&out| foot.ring(out, FLOOR_STEP));
            return ring.map(|[dx, dz]| [x + dx, z + dz]).collect();
        }
        let along = |low: i32, high: i32| {
            let steps = (0..).map(move |n| low + n * FLOOR_STEP);
            steps.take_while(move |&at| at < high).chain([high])
        };
        let mut points = BTreeSet::new();
        for &(low, high) in placed.footprints() {
            for &out in rings {
                let ([x0, z0], [x1, z1]) =
                    ([low[0] - out, low[1] - out], [high[0] + out, high[1] + out]);
                points.extend(along(x0, x1).flat_map(|x| [[x, z0], [x, z1]]));
                points.extend(along(z0, z1).flat_map(|z| [[x0, z], [x1, z]]));
            }
        }
        points
            .into_iter()
            .filter(|&[x, z]| !placed.covers(x, z, 1))
            .collect()
    }

    /// A point drawn evenly, by the three draws `words`, in the hexagon of the grid's hex size
    /// about `hex`'s site: one of its three rhombi from the site, then a point in that.
    fn point_in(&self, hex: Hex, words: [u64; 3]) -> [i32; 2] {
        let [sx, sz] = self.layout.site(hex);
        let [wx, wz] = self.layout.hex_size();
        let k = (words[0] % 3) as usize;
        let (p, q) = (CORNERS[k], CORNERS[(k + 1) % 3]);
        let (a, b) = (unit(words[1]), unit(words[2]));
        let x = f64::from(sx) + (a * p[0] + b * q[0]) * f64::from(wx);
        let z = f64::from(sz) + (a * p[1] + b * q[1]) * f64::from(wz);
        // Within a few hundred blocks of a site of the layout: the conversions are exact.
        [x.floor() as i32, z.floor() as i32]
    }

    /// The dungeons whose pieces, [`NEAR_MARGIN`] around them included, may reach the map column
    /// at `origin`.
    pub(super) fn dungeons_by_column(&self, origin: [i32; 2]) -> Arc<Vec<Arc<PlacedDungeon>>> {
        if self.dungeons.is_empty() {
            return Arc::default();
        }
        let key = (origin[0], origin[1]);
        if let Some(found) = self.dungeons.near.get(&key) {
            return found;
        }
        let half = COLUMN_EDGE / 2;
        let home = Hex::at(
            (origin[0] + half) as f32,
            (origin[1] + half) as f32,
            self.layout.hex_size(),
        );
        let (low, high) = (
            origin,
            [origin[0] + COLUMN_EDGE - 1, origin[1] + COLUMN_EDGE - 1],
        );
        let found: Vec<Arc<PlacedDungeon>> = (home.within_two().into_iter())
            .flat_map(|hex| self.dungeons_of(hex).to_vec())
            .filter(|dungeon| {
                let ([x0, z0], [x1, z1]) = dungeon.extent();
                let m = NEAR_MARGIN;
                x1 + m >= low[0] && x0 - m <= high[0] && z1 + m >= low[1] && z0 - m <= high[1]
            })
            .collect();
        let found = Arc::new(found);
        self.dungeons.near.put(key, Arc::clone(&found));
        found
    }

    /// The dungeons whose pieces, `margin` blocks around them included (at most [`NEAR_MARGIN`]),
    /// cover the block column `(x, z)`.
    #[must_use]
    pub fn dungeons_covering(&self, x: i32, z: i32, margin: i32) -> Vec<Arc<PlacedDungeon>> {
        self.dungeons_by_column(column_origin(x, z))
            .iter()
            .filter(|dungeon| dungeon.covers(x, z, margin))
            .cloned()
            .collect()
    }

    /// Returns the floor at `(x, z)`, with `natural` the column's own ground.
    pub(super) fn padded(&self, x: i32, z: i32, natural: &Natural) -> Pad {
        if let Some(lot) = self.lot_of(x, z) {
            return Pad::none(lot.floor - 1);
        }
        let bare = self.dungeons.is_empty() && !self.has_shrines();
        if bare && self.plots_empty() {
            return Pad::none(natural.height);
        }
        let shape = self.shape_of(natural.zone);
        let keep = shape.keep_out();
        let height = if keep > 0 && self.meets_footprint([x, z], [x, z], keep) {
            shape.plan_height(natural)
        } else {
            natural.height
        };
        if bare {
            return Pad::none(height);
        }
        let near = if self.dungeons.is_empty() {
            Vec::new()
        } else {
            self.dungeons_covering(x, z, RELIEF_RAMP_MOST)
        };
        // The floors on `level`.
        let on = |level: Level| {
            let shrines = (self.shrine_floors(x, z))
                .filter(move |&(_, _, _, on)| on == level)
                .map(|(reach, ramp, floor, _)| (reach, ramp, floor));
            let dungeons = (near.iter())
                .filter(move |dungeon| dungeon.upper() == (level == Level::Upper))
                .filter(|dungeon| !dungeon.afloat() && !dungeon.in_air())
                .map(|dungeon| (dungeon.reach(x, z), dungeon.ramp(), dungeon.floor()));
            shrines.chain(dungeons)
        };
        let (base, pull) = eased(height, on(Level::Base));
        let roofs = near
            .iter()
            .filter(|dungeon| !dungeon.afloat() && !dungeon.upper() && !dungeon.in_air());
        // What stands or gapes in the land near it slopes to its floor: no wall and no pit there.
        let base =
            (roofs.clone().filter(|dungeon| dungeon.has_foot())).fold(base, |base, dungeon| {
                let reach = dungeon.reach(x, z);
                if reach == 0 || reach > CLEAR_AROUND {
                    return base;
                }
                let most = 1 + reach * 3 / 4;
                base.clamp(dungeon.floor() - most, dungeon.floor() + most)
            });
        let base = roofs
            .clone()
            .filter_map(|dungeon| dungeon.roof(x, z))
            .fold(base, i32::min);
        // An open pit at a dungeon's side has a flank of the land's, not a cut as straight as its
        // box.
        let base = roofs
            .clone()
            .filter_map(|dungeon| self.pit_flank(dungeon, x, z))
            .fold(base, i32::min);
        let base = roofs
            .filter_map(|dungeon| dungeon.cover(x, z))
            .fold(base, i32::max);
        let base = self
            .islet_about(&near, [x, z], natural)
            .map_or(base, |islet| base.max(islet));
        // A river keeps its bed through a dungeon's ramp.
        let base = if base != natural.height && self.on_the_relief(x, z) {
            self.river_through([x, z], base)
        } else {
            base
        };
        // The rock a dungeon on the upper level reaches into with its rooms.
        let root = (near.iter().filter(|dungeon| dungeon.upper()))
            .filter_map(|dungeon| self.ragged_root(dungeon, x, z))
            .min();
        let upper = || on(Level::Upper).filter(|&(reach, ramp, _)| reach <= ramp);
        if let Some((_, _, floor)) = upper().next() {
            let from = shape.upper(natural).unwrap_or(floor);
            let (y, ease) = eased(from, upper());
            return Pad {
                level: Level::Upper,
                y,
                ease,
                floor: base,
                root,
            };
        }
        if let Some((y, root)) = shape.upper(natural).zip(root) {
            return Pad {
                level: Level::Upper,
                y,
                ease: 0.0,
                floor: base,
                root: Some(root),
            };
        }
        Pad {
            level: Level::Base,
            y: base,
            ease: pull,
            floor: base,
            root: None,
        }
    }

    /// The highest the ground may stand in the block column `(x, z)` beside an open pit of
    /// `dungeon`'s ([`PlacedDungeon::pit`]): a flank from the pit's floor up, here steep and there
    /// gentle, with lumps on it, its foot round at the box's corners.
    pub(super) fn pit_flank(&self, dungeon: &PlacedDungeon, x: i32, z: i32) -> Option<i32> {
        use super::shapes::toolbox::relief::Swell;
        let reach = dungeon.reach(x, z);
        if reach > RELIEF_RAMP_MOST {
            return None;
        }
        let low = dungeon.pit(x, z)?;
        let at = [f64::from(x), f64::from(z)];
        let noise = |salt: u64, wave: f64| {
            Swell { wave, octaves: 2 }.at(mix(self.seed ^ 0x0009_0078 ^ salt), at[0], at[1])
        };
        // Its distance as the crow flies, where the reach is a square's.
        let (from, to) = dungeon.extent();
        let gap = |at: i32, low: i32, high: i32| f64::from((low - at).max(at - high).max(0));
        let out = f64::from(reach).max(gap(x, from[0], to[0]).hypot(gap(z, from[1], to[1])));
        let steep = 1.0 + 0.6 * noise(1, 31.0);
        let lumps = 2.5 * (1.0 + noise(2, 11.0));
        // A few hundred blocks at most: the conversion is exact.
        Some(low - reach + (steep * out + lumps).round() as i32)
    }

    /// The ground of the islet that a dungeon of `near` which stands in the isles' sea has about
    /// it, in the block column `(x, z)`: sand a few blocks out from its walls, then shallows down
    /// to the sea's floor, so that it stands on something. None elsewhere, by a ship, or over and
    /// beside one that stands on the sea's floor (the sea dragon's lair).
    fn islet_about(
        &self,
        near: &[Arc<PlacedDungeon>],
        [x, z]: [i32; 2],
        natural: &Natural,
    ) -> Option<i32> {
        use super::shapes::toolbox::relief::Swell;
        // The dragon lair's isles are the same ones' (data/biomes.yaml).
        let isled =
            |path: &str| super::ISLED.contains(&path) || path.ends_with("/flood_dragonlair");
        let level = self.sea_level();
        if natural.height >= level
            || !natural
                .zone
                .and_then(|zone| self.ground_path(zone))
                .is_some_and(isled)
        {
            return None;
        }
        // One on the sea has its floor at the sea's top.
        let sunken = |dungeon: &PlacedDungeon| dungeon.floor() < level;
        let stands = |dungeon: &&Arc<PlacedDungeon>| {
            dungeon.afloat() && dungeon.class != KitClass::Ship && !sunken(dungeon)
        };
        let over = |dungeon: &Arc<PlacedDungeon>| {
            dungeon.afloat() && sunken(dungeon) && dungeon.reach(x, z) <= CLEAR_AROUND
        };
        if near.iter().any(over) {
            return None;
        }
        // How far out of a rounded plot about each, whatever its box: no islet is square.
        let round = |dungeon: &Arc<PlacedDungeon>| {
            let (low, high) = dungeon.extent();
            let off = [x, z].map(f64::from);
            let off = [0, 1].map(|axis| off[axis] - f64::from(low[axis] + high[axis]) / 2.0);
            let half = [0, 1].map(|axis| 1.18 * f64::from(high[axis] - low[axis] + 1) / 2.0 + 6.0);
            let side = |axis: usize| detmath::pow((off[axis].abs() / half[axis]).max(1e-3), 2.5);
            // Along the line to its middle.
            let share = detmath::pow(side(0) + side(1), 0.4);
            off[0].hypot(off[1]) * (1.0 - 1.0 / share)
        };
        let out = near
            .iter()
            .filter(stands)
            .map(round)
            .min_by(f64::total_cmp)?;
        let inside = near
            .iter()
            .filter(stands)
            .any(|dungeon| dungeon.reach(x, z) == 0);
        let at = [f64::from(x), f64::from(z)];
        let uneven = |salt: u64, wave: f64| {
            Swell { wave, octaves: 2 }.at(mix(self.seed ^ 0x0009_0077 ^ salt), at[0], at[1])
        };
        let out = out - 9.0 * uneven(1, 37.0) - 3.0 * uneven(3, 11.0);
        // Just over the water by its walls, a beach, then down the faster the farther out.
        let rise = if out <= 0.0 {
            1.6 + 0.8 * uneven(2, 14.0)
        } else {
            1.0 - 0.34 * out - 0.012 * out * out
        };
        // Within a few dozen blocks of the sea's level: the conversion is exact.
        let islet = level + rise.round().max(-60.0) as i32;
        Some(if inside { islet.min(level) } else { islet })
    }

    /// How far down the rock around the rooms of `dungeon`, on a plate, hangs in the block column
    /// `(x, z)` ([`PlacedDungeon::root`]): its outline wanders, and lumps and spikes hang from it,
    /// all of it outward and down, so that it bares no room.
    pub(super) fn ragged_root(&self, dungeon: &PlacedDungeon, x: i32, z: i32) -> Option<i32> {
        use super::shapes::toolbox::relief::Swell;
        /// The side of the squares that may hold a spike, in blocks.
        const SPIKES: i32 = 9;
        dungeon.hangs()?;
        let at = [f64::from(x), f64::from(z)];
        let noise = |salt: u64, wave: f64| {
            Swell { wave, octaves: 2 }.at(mix(self.seed ^ 0x0009_0075 ^ salt), at[0], at[1])
        };
        // A few blocks: the conversions are exact.
        let aside = [1, 2].map(|salt| (11.0 * noise(salt, 27.0)).round() as i32);
        let root = (dungeon.root(x, z).into_iter())
            .chain(dungeon.root(x + aside[0], z + aside[1]))
            .min()?;
        let deep = f64::from(dungeon.floor() - root);
        // Nothing at its rim, more the deeper it hangs.
        let grown = (deep / 14.0).min(1.0);
        let lumps =
            0.5 * deep.min(30.0) * (noise(3, 21.0) + 0.1).max(0.0) + 6.0 * noise(4, 8.0).max(0.0);
        let (ci, ck) = (x.div_euclid(SPIKES), z.div_euclid(SPIKES));
        let spikes = (-1..=1)
            .flat_map(|i| (-1..=1).map(move |k| (ci + i, ck + k)))
            .map(|(i, k)| {
                let cell = mix(self.seed ^ 0x0009_0076 ^ mix(i as u64 ^ mix(k as u64)));
                let draw = |n: u64| unit(mix(cell ^ n));
                let middle = [i, k]
                    .map(|v| f64::from(v * SPIKES))
                    .map(|v| v + 1.0 + 7.0 * draw(v.to_bits()));
                let far = (at[0] - middle[0]).hypot(at[1] - middle[1]) / (1.8 + 2.6 * draw(2));
                let long = if draw(3) < 0.55 {
                    4.0 + 13.0 * draw(4)
                } else {
                    0.0
                };
                long * (1.0 - far).max(0.0)
            });
        let spike = spikes.fold(0.0, f64::max);
        Some(root - (grown * (lumps + spike)).round() as i32)
    }

    /// Whether the box of block columns from `low` to `high` comes within `margin` of a dungeon's
    /// or a spawn shrine's footprint, or of a lot's column; `margin` at most [`NEAR_MARGIN`] less
    /// half the box.
    pub(super) fn meets_footprint(&self, low: [i32; 2], high: [i32; 2], margin: i32) -> bool {
        let wide = (
            [low[0] - margin, low[1] - margin],
            [high[0] + margin, high[1] + margin],
        );
        let mut lots = (column_origin(wide.0[0], 0)[0]..=wide.1[0]).step_by(COLUMN_EDGE as usize);
        let in_lot = lots.any(|x| {
            (column_origin(0, wide.0[1])[1]..=wide.1[1])
                .step_by(COLUMN_EDGE as usize)
                .any(|z| self.lot_of(x, z).is_some())
        });
        if in_lot
            || self
                .shrines()
                .iter()
                .any(|s| s.dungeon.meets(low, high, margin))
        {
            return true;
        }
        if self.dungeons.is_empty() {
            return false;
        }
        let centre = [low[0] / 2 + high[0] / 2, low[1] / 2 + high[1] / 2];
        self.dungeons_by_column(column_origin(centre[0], centre[1]))
            .iter()
            .any(|dungeon| dungeon.meets(low, high, margin))
    }

    /// Whether nothing grows at `(x, z)`: in a lot, or [`AdventureGround::near_dungeon`].
    pub(super) fn cleared(&self, x: i32, z: i32) -> bool {
        self.lot_of(x, z).is_some() || self.near_dungeon(x, z)
    }

    /// Whether `(x, z)` lies within [`CLEAR_MARGIN`] of a dungeon's pieces or a spawn shrine's.
    pub(super) fn near_dungeon(&self, x: i32, z: i32) -> bool {
        self.meets_dungeon([x, z], [x, z])
    }

    /// Whether the box of block columns from `low` to `high`, both inclusive, comes within
    /// [`CLEAR_MARGIN`] of a dungeon's pieces or a spawn shrine's. The box is a few blocks across,
    /// as a decoration's reach is: the dungeons near its centre's map column cover it.
    pub(super) fn meets_dungeon(&self, low: [i32; 2], high: [i32; 2]) -> bool {
        self.meets_shrine(low, high) || self.meets_kit(low, high, |_| true)
    }

    /// Whether the box of block columns from `low` to `high`, both inclusive, comes within
    /// [`CLEAR_MARGIN`] of the pieces of a dungeon `which` takes ([`AdventureGround::meets_dungeon`]).
    pub(super) fn meets_kit(
        &self,
        low: [i32; 2],
        high: [i32; 2],
        which: impl Fn(&PlacedDungeon) -> bool,
    ) -> bool {
        if self.dungeons.is_empty() {
            return false;
        }
        let half = |axis: usize| (high[axis] - low[axis] + 1) / 2;
        debug_assert!(half(0).max(half(1)) + CLEAR_MARGIN <= NEAR_MARGIN);
        let centre = [low[0] + half(0), low[1] + half(1)];
        self.dungeons_by_column(column_origin(centre[0], centre[1]))
            .iter()
            .any(|dungeon| {
                which(dungeon)
                    && dungeon.meets(low, high, CLEAR_MARGIN)
                    && (!dungeon.has_foot() || Self::stands_in(dungeon, low, high))
            })
    }

    /// Whether `dungeon` touches the ground within [`CLEAR_MARGIN`] of the box from `low` to
    /// `high`, or hangs too low over it for what would grow there.
    fn stands_in(dungeon: &PlacedDungeon, low: [i32; 2], high: [i32; 2]) -> bool {
        // A single column holds grass, a wider box a tree.
        let room = if low == high { 5 } else { 45 };
        (low[0]..=high[0]).any(|x| {
            (low[1]..=high[1]).any(|z| {
                dungeon.reach(x, z) <= CLEAR_MARGIN
                    || dungeon
                        .roof(x, z)
                        .is_some_and(|roof| roof - dungeon.floor() < room)
            })
        })
    }

    /// Lets go of the placed dungeons' cells kept ([`AdventureGround::shed`]).
    pub(super) fn shed_dungeon_cells(&self) {
        let memo = &mut *self
            .dungeons
            .cells
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *memo = CellsMemo::default();
    }

    /// A placed dungeon's portals ([`PortalPlan::of`] with its cells), worked out once a ground: a
    /// big dungeon's walks take a world's thread tens of milliseconds.
    pub fn dungeon_portals(&self, dungeon: &PlacedDungeon) -> Arc<PortalPlan> {
        let mut memo = (self.dungeons.portals.lock()).unwrap_or_else(PoisonError::into_inner);
        let once = Arc::clone(memo.entry(dungeon.origin).or_default());
        drop(memo);
        let plan = || {
            let began = Instant::now();
            let plan = PortalPlan::of(dungeon, &self.dungeon_cells(dungeon));
            let ms = began.elapsed().as_secs_f64() * 1000.0;
            tracing::debug!(kit = %dungeon.kit.name, ms, "a dungeon's portals planned");
            Arc::new(plan)
        };
        Arc::clone(once.get_or_init(plan))
    }

    /// The dungeons in the map column at `origin` whose portals nobody has asked for yet, each
    /// given once: a ground thread plans them before a player comes near
    /// ([`AdventureGround::dungeon_portals`]).
    pub(crate) fn dungeons_to_plan(&self, origin: [i32; 2]) -> Vec<Arc<PlacedDungeon>> {
        let near = self.dungeons_by_column(origin);
        let top = origin.map(|v| v + COLUMN_EDGE - 1);
        let within = near.iter().filter(|dungeon| dungeon.meets(origin, top, 0));
        let mut memo = (self.dungeons.portals.lock()).unwrap_or_else(PoisonError::into_inner);
        let new = within.filter(|dungeon| match memo.entry(dungeon.origin) {
            Entry::Occupied(_) => false,
            Entry::Vacant(entry) => {
                entry.insert(Once::default());
                true
            }
        });
        new.cloned().collect()
    }

    /// A placed dungeon's cells, kept within the ground's budget of cells (its memo of cells).
    pub fn dungeon_cells(&self, dungeon: &PlacedDungeon) -> Arc<DungeonCells> {
        let key = dungeon.origin;
        let memo = || (self.dungeons.cells.lock()).unwrap_or_else(PoisonError::into_inner);
        let once = {
            let mut memo = memo();
            if let Some(found) = memo.get(key) {
                return found;
            }
            Arc::clone(memo.reading.entry(key).or_default())
        };
        let cells = Arc::clone(once.get_or_init(|| Arc::new(self.read_cells(dungeon))));
        let mut memo = memo();
        if memo.reading.remove(&key).is_some() {
            let budget = self.dungeons.tuning.cells_budget;
            let gone = memo.put(key, &cells, budget, Instant::now());
            drop(memo);
            if !gone.is_empty() {
                // Not on the thread that asked, which may be a world's.
                std::thread::spawn(move || drop(gone));
            }
        }
        cells
    }

    /// The cells of a placed dungeon read from its pieces; none where they do not read.
    fn read_cells(&self, dungeon: &PlacedDungeon) -> DungeonCells {
        let pads = self.shrines.outposts.as_ref();
        dungeon
            .cells(self.dungeons.kits.source().as_ref(), true)
            .or_else(|error| match pads {
                Some(pads) if pads.named(&dungeon.kit.name).is_some() => {
                    dungeon.cells(pads.source().as_ref(), true)
                }
                _ => Err(error),
            })
            .unwrap_or_else(|error| {
                tracing::warn!(kit = %dungeon.kit.name, %error, "a dungeon's pieces did not read; it stands bare");
                DungeonCells::default()
            })
            .within_yard(dungeon)
    }

    /// The objects a placed dungeon's pieces place ([`PlacedDungeon::objects`]), read as its cells
    /// are ([`AdventureGround::dungeon_cells`]): from the kits' pieces, else a pad's (a trader
    /// ship's lone blueprint, an outpost).
    pub fn dungeon_objects(
        &self,
        dungeon: &PlacedDungeon,
    ) -> Result<Vec<crate::ObjectSpec>, crate::WorldError> {
        let pads = self.shrines.outposts.as_ref();
        (dungeon.objects(self.dungeons.kits.source().as_ref())).or_else(|error| match pads {
            Some(pads) if pads.named(&dungeon.kit.name).is_some() => {
                dungeon.objects(pads.source().as_ref())
            }
            _ => Err(error),
        })
    }

    /// The dungeons' cell at `(x, y, z)`: `Some` where a spawn shrine or a dungeon holds a block
    /// or a carve's air.
    pub(super) fn dungeon_cell(&self, x: i32, y: i32, z: i32) -> Option<Cell> {
        if let Some(cell) = self.shrine_cell(x, y, z) {
            return Some(cell.unwrap_or(AIR_CELL));
        }
        if self.dungeons.is_empty() {
            return None;
        }
        self.dungeons_covering(x, z, 0).iter().find_map(|dungeon| {
            self.dungeon_cells(dungeon)
                .at(x, y, z)
                .map(|cell| cell.unwrap_or(AIR_CELL))
        })
    }

    /// Returns the dungeons past the [`MAP_RINGS`] of the spawn's hex whose map records
    /// ([`PlacedDungeon::record_spot`]) lie within [`MAP_REACH`] of the column `(x, z)`, with their
    /// hexes: those that a player there brings onto the map.
    #[must_use]
    pub fn dungeons_near(&self, x: i32, z: i32) -> Vec<(Hex, Arc<PlacedDungeon>)> {
        let home = Hex::at(x as f32 + 0.5, z as f32 + 0.5, self.layout.hex_size());
        // A gem world's entry lists only the records in its first reveal; the rest come so.
        let gem = self.gem_rules().is_some();
        let far = |hex: &Hex| gem || hex.distance(self.spawn_hex) > MAP_RINGS as i32;
        let near = |dungeon: &&Arc<PlacedDungeon>| {
            let [rx, _, rz] = dungeon.record_spot();
            let mapped = !dungeon.class.unmapped();
            mapped
                && ((rx - x) as f32).hypot((rz - z) as f32) <= MAP_REACH
                && !(gem && self.in_entry(rx, rz))
        };
        (home.within_two().into_iter().filter(far))
            .flat_map(|hex| {
                let found = self.dungeons_of(hex);
                let found = found.iter().filter(near);
                found
                    .map(|dungeon| (hex, Arc::clone(dungeon)))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Returns the dungeons placed in the hexes within [`MAP_RINGS`] of the spawn's, in ring order
    /// and in each hex's order: the world map's list from the world's load (trvd's
    /// `worldmapdungeon`).
    #[must_use]
    pub fn mapped_dungeons(&self) -> Vec<(Hex, Arc<PlacedDungeon>)> {
        let gem = self.gem_rules().is_some();
        let listed = |dungeon: &&Arc<PlacedDungeon>| {
            let [rx, _, rz] = dungeon.record_spot();
            !dungeon.class.unmapped() && (!gem || self.in_entry(rx, rz))
        };
        let hexes: Vec<Hex> = (0..=MAP_RINGS)
            .flat_map(|ring| self.spawn_hex.ring(ring))
            .collect();
        if !self.dungeons.is_empty() {
            share_out(&hexes, |&hex| drop(self.hex_dungeons(hex)));
        }
        (hexes.into_iter())
            .flat_map(|hex| {
                let found = self.dungeons_of(hex);
                (found.iter().filter(listed))
                    .map(|dungeon| (hex, Arc::clone(dungeon)))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Whether the column `(x, z)` lies in the cells the entry reveals around the spawn.
    fn in_entry(&self, x: i32, z: i32) -> bool {
        let [sx, sz] = self.spawn_column().map(|v| v as f32 + 0.5);
        crate::explored::in_entry_disc([sx, 0.0, sz], x, z)
    }
}

#[path = "dungeons_gem.rs"]
pub mod gem;

#[cfg(test)]
#[path = "dungeons_tests.rs"]
mod tests;
