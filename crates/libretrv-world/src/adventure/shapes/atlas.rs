//! The map of a whole world's land, made once: ranges rise in long belts, each biome taking the
//! share of them its row says, and running water wears them down into ridges and valleys. The lands
//! that have rivers ([`Rivers`]) raise them: one starts as a brook at the foot of the hills, widens
//! as others join it and ends in the sea. Candy, lava, cities and deserts bar its way: the water
//! goes around them. The land is then worn once more about the rivers, so that each lies in a
//! valley of its own. Everything follows from the seed and the zones: whoever has both can draw the
//! same map.

use std::sync::{Arc, Condvar, Mutex, PoisonError};

use super::land::{Land, Rivers};
use super::toolbox::detmath;
use super::toolbox::relief::{Swell, sloped};
use crate::ground_pool::share_out;
use crate::worldgen::{mix, smoothstep};

/// The side of the map's cells, in blocks. The ground between them is smooth, the biomes' forms on
/// it ([`super::land::Forms`]).
pub(crate) const CELL: f64 = 32.0;
/// The side the numbers of its wear were found on.
const FOUND_ON: f64 = 24.0;

/// How far apart the middles of two cells are that meet at a corner, in cells.
const SLANT: f64 = std::f64::consts::SQRT_2;

/// The salts of its noises.
const BEND_X: u64 = 0xA7_1A50_0001;
const BEND_Z: u64 = 0xA7_1A50_0002;
const BELTS: u64 = 0xA7_1A50_0003;
const MASSIFS: u64 = 0xA7_1A50_0004;
const HILLS: u64 = 0xA7_1A50_0005;
const FINE: u64 = 0xA7_1A50_0006;
const ROCK: u64 = 0xA7_1A50_0007;
const START: u64 = 0xA7_1A50_0008;
const DRAWS: u64 = 0xA7_1A50_0009;
const FLANKS: u64 = 0xA7_1A50_000A;
const PEAKS: u64 = 0xA7_1A50_000B;

/// How far the biomes' shares pass into each other, in blocks.
const SHARES_OVER: f64 = 70.0;
/// How far along it a coast is rounded, in blocks.
const COAST_OVER: f64 = 40.0;
/// How far around a range its country counts, in blocks.
const COUNTRY_OVER: f64 = 150.0;

/// The land that has to drain through a cell for a river to run there, in square blocks.
const RIVER_FROM: f64 = 90_000.0;
/// How high over the sea a river's water may start: above it a stream is no more than a gully.
const RIVER_BELOW: f64 = 44.0;
/// How long a river that joins a larger one is at least, in blocks.
const JOINS_FROM: f64 = 420.0;

/// How much higher than it is each land counts where the water looks for its way: one that no river
/// comes into ([`Rivers::None`]), the cells beside it, and one that rivers go around, in its middle
/// and within [`BORDER_WIDE`] blocks of its border. So the water goes around them where it can.
const BARRED: f64 = 1_000.0;
const BESIDE_BARRED: f64 = 60.0;
const MIDDLE: f64 = 400.0;
const BORDER: f64 = 12.0;
const BORDER_WIDE: f64 = 72.0;

/// The steps the land is worn in, after how many the water looks for its way anew, and how long
/// each is: first on cells twice as wide, then on the map's own, and once more about its rivers.
const WIDE_STEPS: (usize, usize, f64) = (22, 5, 1.0);
const OWN_STEPS: (usize, usize, f64) = (4, 4, 1.5);
const LAST_STEPS: (usize, usize, f64) = (7, 7, 1.9);

/// How steep a flank may be by the sea and far from it, in blocks a block.
const COAST_STEEP: f64 = 0.24;
const INLAND_STEEP: f64 = 0.72;
/// How many cells a river runs on into the sea at most, past the beach and the capes before its
/// mouth, and how far out it ends, in blocks from the round coast.
const MOUTH: usize = 5;
const MOUTH_OUT: f32 = -58.0;

/// How far a volcano's middle lies from its land's border at least, and from the next one.
const VOLCANO_ROOM: f64 = 200.0;
const VOLCANOES_APART: f64 = 2_600.0;

/// The least radius of a lake and the largest.
const LEAST_LAKE: f64 = 12.0;
const LARGEST_LAKE: f64 = 62.0;
/// The blocks of land for each lake tried elsewhere, squared.
const LAKE_LAND: f64 = 960.0;

/// The side of the squares the rivers are looked up by, in blocks, and how far from its water a
/// river shapes the ground.
const SQUARE: f64 = 64.0;
pub(crate) const RIVER_REACH: f64 = 60.0;

/// What lies at a cell's middle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Spot {
    Sea,
    Land(Land),
}

/// A short straight piece of a river: its ends and half its breadth at each.
#[derive(Debug, Clone, Copy)]
struct Piece {
    from: [f64; 2],
    to: [f64; 2],
    half: [f64; 2],
}

/// A lake: its middle and radius.
#[derive(Debug, Clone, Copy)]
struct Lake {
    middle: [f64; 2],
    radius: f64,
    shape: u64,
}

/// What lies in or by each square of [`SQUARE`] blocks a side, found at once: all of it once, and
/// for each square, row by row, where in `held` the numbers of its own begin.
#[derive(Debug)]
struct Squares<T> {
    low: [i32; 2],
    side: [i32; 2],
    from: Vec<u32>,
    held: Vec<u32>,
    all: Vec<T>,
}

impl<T> Squares<T> {
    /// `all`, each in every square of the box `reach` gives for it, its lowest and highest corner.
    fn new(all: Vec<T>, reach: impl Fn(&T) -> [[f64; 2]; 2]) -> Self {
        let square = |v: f64| (v / SQUARE).floor() as i32;
        let boxes: Vec<[[i32; 2]; 2]> = all
            .iter()
            .map(|one| reach(one).map(|corner| corner.map(square)))
            .collect();
        let end = |axis: usize| {
            let (low, high) = (
                boxes.iter().map(|b| b[0][axis]).min(),
                boxes.iter().map(|b| b[1][axis]).max(),
            );
            (
                low.unwrap_or(0),
                high.map_or(-1, |high| high) - low.unwrap_or(0) + 1,
            )
        };
        let ((i0, long), (k0, wide)) = (end(0), end(1));
        let squares = |[low, high]: [[i32; 2]; 2]| {
            (low[0]..=high[0]).flat_map(move |i| {
                (low[1]..=high[1]).map(move |k| ((i - i0) * wide + k - k0) as usize)
            })
        };
        // How many each square has, then where they begin, then each in its place.
        let mut from = vec![0u32; (long * wide) as usize + 1];
        for at in boxes.iter().copied().flat_map(squares) {
            from[at + 1] += 1;
        }
        for at in 1..from.len() {
            from[at] += from[at - 1];
        }
        let mut next = from.clone();
        let mut held = vec![0; from.last().map_or(0, |&count| count as usize)];
        for (number, &corners) in boxes.iter().enumerate() {
            for at in squares(corners) {
                // Some hundred thousand pieces at most: the conversion is exact.
                held[next[at] as usize] = number as u32;
                next[at] += 1;
            }
        }
        Self {
            low: [i0, k0],
            side: [long, wide],
            from,
            held,
            all,
        }
    }

    /// Those of the square `(x, z)` lies in.
    fn at(&self, x: f64, z: f64) -> impl Iterator<Item = &T> {
        let (i, k) = (
            (x / SQUARE).floor() as i32 - self.low[0],
            (z / SQUARE).floor() as i32 - self.low[1],
        );
        let inside = (0..self.side[0]).contains(&i) && (0..self.side[1]).contains(&k);
        let held = if inside {
            let at = (i * self.side[1] + k) as usize;
            &self.held[self.from[at] as usize..self.from[at + 1] as usize]
        } else {
            &[]
        };
        held.iter().map(|&number| &self.all[number as usize])
    }
}

/// Every lake by the squares it shapes.
fn by_square(lakes: Vec<Lake>) -> Squares<Lake> {
    Squares::new(lakes, |lake| {
        [-lake.reach(), lake.reach()].map(|out| lake.middle.map(|v| v + out))
    })
}

/// The rivers' pieces by the squares they shape.
fn pieces_by_square(pieces: Vec<Piece>) -> Squares<Piece> {
    let reach = RIVER_REACH + 14.0;
    Squares::new(pieces, |piece| {
        let ends = |axis: usize| {
            (
                piece.from[axis].min(piece.to[axis]) - reach,
                piece.from[axis].max(piece.to[axis]) + reach,
            )
        };
        let ((x0, x1), (z0, z1)) = (ends(0), ends(1));
        [[x0, z0], [x1, z1]]
    })
}

/// The map.
#[derive(Debug)]
pub(crate) struct Atlas {
    side: usize,
    /// The first cell's middle, along x and z.
    low: f64,
    /// Each cell's height over the sea, row by row of z.
    heights: Vec<f32>,
    /// How far each cell lies inside the land's round outline, in blocks, negative in the sea.
    shores: Vec<f32>,
    /// How much of a fjord land's rise each has, 0 to 1; empty where no land has one.
    walls: Vec<f32>,
    pieces: Squares<Piece>,
    lakes: Squares<Lake>,
    volcanoes: Vec<Volcano>,
}

/// A volcano: a cone with a crater, lava standing in it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Volcano {
    pub(crate) middle: [f64; 2],
    /// How far its foot reaches.
    pub(crate) radius: f64,
    /// Its rim's height over its foot.
    pub(crate) high: f64,
    pub(crate) shape: u64,
}

/// A grid of cells while the map is made.
struct Grid {
    side: usize,
    low: f64,
    /// The side of its cells, in blocks.
    cell: f64,
}

impl Grid {
    fn at(&self, cell: usize) -> [f64; 2] {
        let spot = |v: usize| self.low + v as f64 * self.cell;
        [spot(cell % self.side), spot(cell / self.side)]
    }

    fn len(&self) -> usize {
        self.side * self.side
    }

    /// What `of` gives for each cell, the rows shared out among the machine's threads.
    fn each<T: Send>(&self, of: impl Fn(usize) -> T + Sync) -> Vec<T> {
        let rows: Vec<usize> = (0..self.side).collect();
        let row = |&row: &usize| {
            (row * self.side..(row + 1) * self.side)
                .map(&of)
                .collect::<Vec<T>>()
        };
        share_out(&rows, row).into_iter().flatten().collect()
    }

    /// What lies at each cell, `spot` read where the cells around do not all hold the same: first
    /// at every fourth along x and z, then between them.
    fn spotted(&self, spot: impl Fn(usize) -> Spot + Sync) -> Vec<Spot> {
        const WIDE: usize = 4;
        let n = self.side;
        let mut spots: Vec<Option<Spot>> = vec![None; self.len()];
        let mut wide = WIDE;
        while wide >= 1 {
            let rows: Vec<usize> = (0..n).step_by(wide).collect();
            let found = share_out(&rows, |&z| {
                let mut row = Vec::new();
                for x in (0..n).step_by(wide).filter(|&x| spots[z * n + x].is_none()) {
                    // The cells known around it, of the last step.
                    let (x0, z0) = (x - x % (2 * wide), z - z % (2 * wide));
                    let corners = [
                        (x0, z0),
                        (x0 + 2 * wide, z0),
                        (x0, z0 + 2 * wide),
                        (x0 + 2 * wide, z0 + 2 * wide),
                    ];
                    let mut known = corners.iter().map(|&(x, z)| {
                        if x < n && z < n {
                            spots[z * n + x]
                        } else {
                            None
                        }
                    });
                    let first = known.next().flatten();
                    let same = wide < WIDE && first.is_some() && known.all(|other| other == first);
                    row.push((z * n + x, if same { first } else { Some(spot(z * n + x)) }));
                }
                row
            });
            for (cell, found) in found.into_iter().flatten() {
                spots[cell] = found;
            }
            wide /= 2;
        }
        spots
            .into_iter()
            .map(|spot| spot.unwrap_or(Spot::Sea))
            .collect()
    }

    fn on_edge(&self, cell: usize) -> bool {
        let (x, z) = (cell % self.side, cell / self.side);
        x == 0 || z == 0 || x + 1 == self.side || z + 1 == self.side
    }

    /// The eight cells around `cell`, off the edge, each with its distance in cells.
    fn around(&self, cell: usize) -> [(usize, f64); 8] {
        let n = self.side;
        [
            (cell + 1, 1.0),
            (cell - 1, 1.0),
            (cell + n, 1.0),
            (cell - n, 1.0),
            (cell + n + 1, SLANT),
            (cell + n - 1, SLANT),
            (cell - n + 1, SLANT),
            (cell - n - 1, SLANT),
        ]
    }

    /// `values` averaged thrice over `reach` blocks each way: close to a bell.
    fn blurred(&self, mut values: Vec<f64>, reach: f64) -> Vec<f64> {
        let n = self.side;
        let r = (reach / self.cell).round().max(1.0) as usize;
        let wide = (2 * r + 1) as f64;
        let (mut line, mut sums) = (vec![0.0; n], vec![0.0; n]);
        let mut before = vec![0.0; values.len()];
        let held = |k: isize| k.clamp(0, n as isize - 1) as usize;
        let r = r as isize;
        for _ in 0..3 {
            for row in values.chunks_mut(n) {
                line.copy_from_slice(row);
                let mut sum: f64 = (-r..=r).map(|k| line[held(k)]).sum();
                for (k, value) in row.iter_mut().enumerate() {
                    *value = sum / wide;
                    sum += line[held(k as isize + r + 1)] - line[held(k as isize - r)];
                }
            }
            // Down the columns, all of a row at once.
            before.copy_from_slice(&values);
            let row = |k: isize| &before[held(k) * n..(held(k) + 1) * n];
            sums.fill(0.0);
            for k in -r..=r {
                sums.iter_mut().zip(row(k)).for_each(|(sum, v)| *sum += v);
            }
            for (k, own) in values.chunks_mut(n).enumerate() {
                let (next, last) = (row(k as isize + r + 1), row(k as isize - r));
                for (((value, sum), next), last) in
                    own.iter_mut().zip(&mut sums).zip(next).zip(last)
                {
                    *value = *sum / wide;
                    *sum += next - last;
                }
            }
        }
        values
    }

    /// The blocks from each cell to the nearest of `from`, by steps to the eight cells around.
    fn away(&self, from: impl Fn(usize) -> bool) -> Vec<f64> {
        let n = self.side;
        let mut away: Vec<f64> = (0..self.len())
            .map(|cell| if from(cell) { 0.0 } else { f64::INFINITY })
            .collect();
        let (one, slant) = (self.cell, SLANT * self.cell);
        let inner = |cell: usize| !self.on_edge(cell);
        for cell in (0..self.len()).filter(|&cell| inner(cell)) {
            let near = (away[cell - 1].min(away[cell - n]) + one)
                .min(away[cell - n - 1].min(away[cell - n + 1]) + slant);
            away[cell] = away[cell].min(near);
        }
        for cell in (0..self.len()).rev().filter(|&cell| inner(cell)) {
            let near = (away[cell + 1].min(away[cell + n]) + one)
                .min(away[cell + n + 1].min(away[cell + n - 1]) + slant);
            away[cell] = away[cell].min(near);
        }
        away
    }

    /// The way down from every cell over `heights`, over the lowest pass where it lies in a hollow,
    /// to a `pinned` cell or the edge; and the cells from the lowest up, each after the one it
    /// drains to, but for the pinned ones no other lies beside.
    fn drained(&self, heights: &[f64], pinned: &[bool], seed: u64) -> (Vec<u32>, Vec<u32>) {
        /// The steps of height the water rises in, a block.
        const STEPS: f64 = 768.0;
        const NONE: u32 = u32::MAX;
        let len = self.len();
        let most = heights.iter().copied().fold(0.0, f64::max);
        // A few thousand blocks at most: the conversions are exact enough.
        let key = |height: f64| (height.clamp(0.0, most + 8.0) * STEPS) as usize;
        // Each step's cells as a chain: its first, its last, and each cell's next.
        let mut ends = vec![[NONE; 2]; key(most + 8.0) + 1];
        let mut next = vec![NONE; len];
        let push = |ends: &mut [[u32; 2]], next: &mut [u32], step: usize, cell: u32| {
            let [first, last] = &mut ends[step];
            if *first == NONE {
                *first = cell;
            } else {
                next[*last as usize] = cell;
            }
            *last = cell;
        };
        let mut down: Vec<u32> = (0..len as u32).collect();
        let (mut filled, mut seen) = (heights.to_vec(), pinned.to_vec());
        // When each cell was come to; a pinned one before all.
        let mut come = vec![0u32; len];
        let mut order = Vec::with_capacity(len);
        for cell in 0..len {
            let edge = self.on_edge(cell);
            let starts = if pinned[cell] {
                !edge && self.around(cell).iter().any(|&(beside, _)| !pinned[beside])
            } else {
                edge
            };
            if starts {
                seen[cell] = true;
                push(&mut ends, &mut next, key(heights[cell]), cell as u32);
            }
        }
        let mut step = 0;
        while step < ends.len() {
            let cell = ends[step][0];
            if cell == NONE {
                step += 1;
                continue;
            }
            ends[step][0] = next[cell as usize];
            next[cell as usize] = NONE;
            order.push(cell);
            let cell = cell as usize;
            if !pinned[cell] {
                come[cell] = order.len() as u32;
            }
            if self.on_edge(cell) {
                continue;
            }
            for (beside, _) in self.around(cell) {
                if seen[beside] {
                    continue;
                }
                seen[beside] = true;
                down[beside] = cell as u32;
                // Uneven steps, so that no stream runs straight over a filled hollow.
                let rise =
                    1e-3 + 6e-3 * (mix(seed ^ beside as u64) >> 40) as f64 / (1u64 << 24) as f64;
                filled[beside] = heights[beside].max(filled[cell] + rise);
                push(
                    &mut ends,
                    &mut next,
                    key(filled[beside]).max(step),
                    beside as u32,
                );
            }
        }
        for &cell in &order {
            let cell = cell as usize;
            if pinned[cell] || self.on_edge(cell) {
                continue;
            }
            let mut steepest = 0.0;
            for (beside, far) in self.around(cell) {
                let slope = (filled[cell] - filled[beside]) / far;
                if slope > steepest && come[beside] < come[cell] {
                    steepest = slope;
                    down[cell] = beside as u32;
                }
            }
        }
        (down, order)
    }
}

/// How many cells drain through each.
fn gathered(down: &[u32], order: &[u32]) -> Vec<f64> {
    let mut gathered = vec![1.0; down.len()];
    for &cell in order.iter().rev() {
        let to = down[cell as usize];
        if to != cell {
            gathered[to as usize] += gathered[cell as usize];
        }
    }
    gathered
}

/// What wears the land.
struct Wear<'a> {
    grid: &'a Grid,
    /// The rise of each cell a step.
    rise: Vec<f64>,
    /// How easily its rock gives way.
    soft: Vec<f64>,
    seed: u64,
}

impl Wear<'_> {
    /// Wears `heights` in `steps` steps, `pinned` cells staying: running water by the land it
    /// drains and the slope, solved from the sea up, then the soil's creep. The water looks for its
    /// way anew every `anew` steps, each as long as `pace` of the first wear's.
    fn run(
        &self,
        heights: &mut Vec<f64>,
        pinned: &[bool],
        (steps, anew, pace): (usize, usize, f64),
    ) {
        let n = self.grid.side;
        // The drained land is told in cells of the map.
        let cells = (self.grid.cell / FOUND_ON).powi(2);
        // The creep of the soil goes by the squares of the cells' sides.
        let creep = 0.07 * (FOUND_ON / CELL).powi(2);
        // The power of the drained land, by its cells.
        let force: Vec<f64> = (0..4_096)
            .map(|a| detmath::pow(f64::from(a).max(1.0), 0.42))
            .collect();
        let power = |a: f64| match force.get(a as usize) {
            Some(&power) => power,
            None => detmath::pow(a, 0.42),
        };
        let mut ways = None;
        for step in 0..steps {
            if step % anew == 0 {
                let (down, order) = self.grid.drained(heights, pinned, self.seed);
                let pull: Vec<f64> = gathered(&down, &order)
                    .into_iter()
                    .map(|a| power(a * cells))
                    .collect();
                ways = Some((down, order, pull));
            }
            let Some((down, order, pull)) = &ways else {
                return;
            };
            for &cell in order {
                let cell = cell as usize;
                let to = down[cell] as usize;
                if pinned[cell] || to == cell {
                    continue;
                }
                let straight = cell % n == to % n || cell / n == to / n;
                let far = if straight {
                    self.grid.cell
                } else {
                    self.grid.cell * SLANT
                };
                // The sketch's strength, found on cells of 16 blocks.
                let worn = pace * self.soft[cell] * pull[cell] / far * 25.0;
                heights[cell] =
                    (heights[cell] + pace * self.rise[cell] + worn * heights[to]) / (1.0 + worn);
            }
            let before = heights.clone();
            for cell in 0..self.grid.len() {
                if pinned[cell] || self.grid.on_edge(cell) {
                    continue;
                }
                let around =
                    before[cell - 1] + before[cell + 1] + before[cell - n] + before[cell + n];
                heights[cell] += creep * (around / 4.0 - before[cell]);
            }
        }
    }
}

/// The maps of the last worlds made, by what each follows from ([`kept`]).
type Kept = Vec<(u64, Arc<Atlas>)>;

/// How many of them are kept: some 12 MB each.
const KEPT: usize = 6;

/// How many are made at once: each takes some 150 MB while it is, and a server makes all its worlds
/// together when it starts.
const AT_ONCE: usize = 3;

/// One of the [`AT_ONCE`] turns to make a map, given back when it goes.
struct Turn;

static TAKEN: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

impl Turn {
    /// A turn, waiting for one while all are taken.
    fn take() -> Self {
        let taken = TAKEN.0.lock().unwrap_or_else(PoisonError::into_inner);
        let free = TAKEN.1.wait_while(taken, |taken| *taken >= AT_ONCE);
        *free.unwrap_or_else(PoisonError::into_inner) += 1;
        Self
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        *TAKEN.0.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        TAKEN.1.notify_one();
    }
}

/// The map `key` stands for, `made` where it is none of the last ones: a world that stopped while
/// nobody was in it comes back at once.
pub(crate) fn kept(key: u64, made: impl FnOnce() -> Atlas) -> Arc<Atlas> {
    static LAST: Mutex<Kept> = Mutex::new(Vec::new());
    let last = || LAST.lock().unwrap_or_else(PoisonError::into_inner);
    let known = {
        let mut last = last();
        let at = last.iter().position(|(known, _)| *known == key);
        at.map(|at| {
            let found = last.remove(at);
            last.push(found.clone());
            found.1
        })
    };
    known.unwrap_or_else(|| {
        let turn = Turn::take();
        let made = Arc::new(made());
        drop(turn);
        let mut last = last();
        if last.len() >= KEPT {
            last.remove(0);
        }
        last.push((key, Arc::clone(&made)));
        made
    })
}

impl Atlas {
    /// The map of the square `reach` blocks each way from the world's middle, `spot` telling what
    /// lies at a point.
    pub(crate) fn new(seed: u64, reach: f64, spot: impl Fn(f64, f64) -> Spot + Sync) -> Self {
        let half = (reach / CELL).ceil().max(4.0);
        // A few hundred: the conversion is exact.
        let grid = Grid {
            side: 2 * half as usize + 1,
            low: -half * CELL,
            cell: CELL,
        };
        let len = grid.len();
        let spots = grid.spotted(|cell| {
            let [x, z] = grid.at(cell);
            spot(x, z)
        });
        let sea: Vec<bool> = spots.iter().map(|s| matches!(s, Spot::Sea)).collect();
        let salted = |salt: u64| mix(seed ^ salt);
        let noise = |salt: u64, wave: f64, octaves: u32| {
            let (seed, swell) = (salted(salt), Swell { wave, octaves });
            move |x: f64, z: f64| swell.at(seed, x, z)
        };
        // What is averaged over the land around: of each, a cell's own value and how far around.
        // The first two are how much land there is.
        let own = |of: fn(&Land) -> f64| {
            move |spot: &Spot| {
                if let Spot::Land(land) = spot {
                    of(land)
                } else {
                    0.0
                }
            }
        };
        // How mountainous the country around is: a range stands in the middle of it, and comes down
        // toward lands that have none, so that none of those lies in a hole beside it. The sea
        // takes nothing off: a range may stand on a coast.
        let country = |spot: &Spot| match spot {
            Spot::Land(land) => land.mountains * (1.0 - land.even),
            Spot::Sea => 0.45,
        };
        type Own<'a> = Box<dyn Fn(&Spot) -> f64 + Sync + 'a>;
        let averaged: [(Own<'_>, f64); 9] = [
            (Box::new(own(|_| 1.0)), SHARES_OVER),
            (Box::new(own(|_| 1.0)), 110.0),
            (Box::new(own(|l| l.rise)), SHARES_OVER),
            (Box::new(own(|l| l.hills)), SHARES_OVER),
            (Box::new(own(|l| l.mountains)), SHARES_OVER),
            (Box::new(own(|l| l.even)), SHARES_OVER),
            (Box::new(country), COUNTRY_OVER),
            (Box::new(own(|_| 1.0)), COAST_OVER),
            (
                Box::new(own(|l| if l.raised > 0.0 { 1.0 } else { 0.0 })),
                76.0,
            ),
        ];
        let averaged = share_out(&averaged, |(own, reach)| {
            grid.blurred(spots.iter().map(own).collect(), *reach)
        });
        let [
            near,
            inland,
            rises,
            hills,
            mountains,
            even,
            country,
            shores,
            fjords,
        ] = <[Vec<f64>; 9]>::try_from(averaged)
            .unwrap_or_else(|_| unreachable!("nine are averaged"));
        let share = |of: &[f64], cell: usize| of[cell] / near[cell].max(1e-3);
        let bend = [noise(BEND_X, 900.0, 3), noise(BEND_Z, 900.0, 3)];
        let (massifs, swells) = (noise(MASSIFS, 700.0, 3), noise(HILLS, 380.0, 3));
        let peaks = noise(PEAKS, 340.0, 2);
        let (fine, rock) = (noise(FINE, 95.0, 2), noise(ROCK, 430.0, 3));
        let start = noise(START, 260.0, 4);
        // Each cell's rise a step, how easily its rock gives way, and the height it starts from.
        let ground: Vec<[f64; 3]> = grid.each(|cell| {
            let [x, z] = grid.at(cell);
            if sea[cell] {
                return [0.0, 0.05, 0.0];
            }
            let (wx, wz) = (x + 260.0 * bend[0](x, z), z + 260.0 * bend[1](x, z));
            let line = sloped(salted(BELTS), wx, wz, 1_350.0).0.abs();
            let belt = smoothstep(((1.0 - 2.1 * line).max(0.0) - 0.12) / 0.6);
            let massif = 0.12 + 0.88 * smoothstep((massifs(wx, wz) + 0.12) / 0.5);
            let inner = smoothstep((country[cell] - 0.08) / 0.42);
            // Peaks with saddles between them, and no table a whole biome wide.
            let massif = massif * (0.40 + 0.80 * smoothstep((peaks(x, z) + 0.28) / 0.6));
            let level = 1.0 - 0.9 * share(&even, cell);
            let range = share(&mountains, cell) * belt * massif * level * inner;
            let level = 1.0 - 0.8 * share(&even, cell);
            let hill = share(&hills, cell) * smoothstep(0.5 + 0.85 * swells(wx, wz)) * level;
            let whole = 0.0125 * share(&rises, cell) + 1.1 * hill + 6.4 * range;
            let coast = smoothstep((inland[cell] - 0.40) / 0.42);
            let rise = coast * (1.0 + 0.4 * fine(x, z)) * whole;
            [
                rise,
                0.05 * (1.0 + 0.8 * rock(x, z)),
                4.0 + 3.0 * start(x, z),
            ]
        });
        let seed = salted(DRAWS);
        // The ranges and the large valleys on cells twice as wide, a quarter as many; then the
        // small ones on the map's own.
        let wide = Grid {
            side: grid.side.div_ceil(2),
            low: grid.low,
            cell: 2.0 * CELL,
        };
        let held = |cell: usize| 2 * (cell / wide.side) * grid.side + 2 * (cell % wide.side);
        let wear = |k: usize, at: &dyn Fn(usize) -> usize, len: usize| {
            (0..len).map(|cell| ground[at(cell)][k]).collect()
        };
        let worn = Wear {
            grid: &wide,
            rise: wear(0, &held, wide.len()),
            soft: wear(1, &held, wide.len()),
            seed,
        };
        let mut rough: Vec<f64> = wear(2, &held, wide.len());
        let pinned: Vec<bool> = (0..wide.len()).map(|cell| sea[held(cell)]).collect();
        worn.run(&mut rough, &pinned, WIDE_STEPS);
        let wear = Wear {
            grid: &grid,
            rise: wear(0, &|cell| cell, len),
            soft: wear(1, &|cell| cell, len),
            seed,
        };
        let mut heights: Vec<f64> = grid.each(|cell| {
            if sea[cell] {
                return 0.0;
            }
            let (x, z) = (cell % grid.side, cell / grid.side);
            let last = wide.side - 1;
            let corner = |dx: usize, dz: usize| {
                rough[(z / 2 + dz).min(last) * wide.side + (x / 2 + dx).min(last)]
            };
            let (tx, tz) = ((x % 2) as f64 / 2.0, (z % 2) as f64 / 2.0);
            let along = |dz: usize| corner(0, dz) + tx * (corner(1, dz) - corner(0, dz));
            (along(0) + tz * (along(1) - along(0))).max(0.5)
        });
        wear.run(&mut heights, &sea, OWN_STEPS);
        let Streams { river, down, long } = streams(&grid, &spots, &heights, &sea, wear.seed);
        let lakes = by_square(lakes(&grid, &spots, &heights, &inland, wear.seed));
        let mut pinned = sea.clone();
        for cell in 0..len {
            let [x, z] = grid.at(cell);
            let in_lake = lakes
                .at(x, z)
                .any(|lake| lake.away(x, z).is_some_and(|away| away < 0.0));
            if river[cell] || in_lake {
                pinned[cell] = true;
                heights[cell] = 0.0;
            }
        }
        wear.run(&mut heights, &pinned, LAST_STEPS);
        gentled(&grid, &sea, &mut heights, noise(FLANKS, 300.0, 2));
        // A fjord land's inside stands up from its borders and coasts over some 150 blocks.
        let most = spots
            .iter()
            .map(own(|land| land.raised))
            .fold(0.0, f64::max);
        let walls: Vec<f32> = if most > 0.0 {
            fjords
                .iter()
                .map(|w| smoothstep((w - 0.55) / 0.4) as f32)
                .collect()
        } else {
            Vec::new()
        };
        for (height, wall) in heights.iter_mut().zip(&walls) {
            *height += most * f64::from(*wall);
        }
        // How many blocks a straight coast's blur takes to fall by 1.
        let falls = 1.233 * (2.0 * (COAST_OVER / CELL).round() + 1.0) * CELL;
        let shores: Vec<f32> = shores.iter().map(|w| (falls * (w - 0.5)) as f32).collect();
        let volcanoes = volcanoes(&grid, &spots, wear.seed);
        Self {
            pieces: pieces_by_square(pieces(&grid, &down, &river, &long, &shores, wear.seed)),
            // Heights of a few hundred blocks: what an f32 loses of them is no matter.
            heights: heights.iter().map(|&height| height as f32).collect(),
            side: grid.side,
            low: grid.low,
            lakes,
            shores,
            walls,
            volcanoes,
        }
    }

    /// How far `(x, z)` lies inside the land's round outline, in blocks, negative in the sea.
    pub(crate) fn shore(&self, x: f64, z: f64) -> f64 {
        self.smooth(&self.shores, x, z)
    }

    /// How much of a fjord's walls stands at `(x, z)`, 0 to 1.
    pub(crate) fn raised(&self, x: f64, z: f64) -> f64 {
        if self.walls.is_empty() {
            0.0
        } else {
            self.smooth(&self.walls, x, z)
        }
    }

    /// The volcano whose foot reaches `(x, z)`, and how far up its middle lies: the blocks to it,
    /// more where its flank draws in and fewer where it bulges.
    pub(crate) fn volcano(&self, x: f64, z: f64) -> Option<(f64, &Volcano)> {
        self.volcanoes.iter().find_map(|volcano| {
            let (dx, dz) = (x - volcano.middle[0], z - volcano.middle[1]);
            let far = dx.hypot(dz);
            if far > 1.35 * volcano.radius {
                return None;
            }
            let uneven = Swell {
                wave: 0.8 * volcano.radius,
                octaves: 3,
            };
            let grown = smoothstep((far / volcano.radius - 0.12) / 0.4);
            let far = far * (1.0 + 0.34 * grown * uneven.at(volcano.shape ^ 7, dx, dz));
            (far < volcano.radius).then_some((far, volcano))
        })
    }

    /// The land's height over the sea at `(x, z)`, smooth between the cells.
    pub(crate) fn height(&self, x: f64, z: f64) -> f64 {
        self.smooth(&self.heights, x, z)
    }

    /// The cells' `values` at `(x, z)`, smooth between them.
    fn smooth(&self, values: &[f32], x: f64, z: f64) -> f64 {
        let last = self.side as i64 - 1;
        let axis = |v: f64| {
            let at = (v - self.low) / CELL;
            let cell = at.floor();
            let t = at - cell;
            let u = 1.0 - t;
            // The cubic B-spline's shares of the four cells around.
            let shares = [
                u * u * u / 6.0,
                (3.0 * t * t * t - 6.0 * t * t + 4.0) / 6.0,
                (3.0 * u * u * u - 6.0 * u * u + 4.0) / 6.0,
                t * t * t / 6.0,
            ];
            // Within a few thousand cells: the conversion is exact.
            (cell as i64, shares)
        };
        let ((cx, along_x), (cz, along_z)) = (axis(x), axis(z));
        let spot = |v: i64| v.clamp(0, last) as usize;
        (0..4)
            .map(|k| {
                let row = spot(cz - 1 + k as i64) * self.side;
                let mixed: f64 = (0..4)
                    .map(|i| along_x[i] * f64::from(values[row + spot(cx - 1 + i as i64)]))
                    .sum();
                along_z[k] * mixed
            })
            .sum()
    }

    /// How far `(x, z)` lies from the nearest river's or lake's water, in blocks (negative in it),
    /// and half its breadth; none past [`RIVER_REACH`].
    pub(crate) fn water(&self, x: f64, z: f64) -> Option<(f64, f64)> {
        let rivers = self.pieces.at(x, z).map(|piece| {
            let [dx, dz] = [0, 1].map(|axis| piece.to[axis] - piece.from[axis]);
            let long = dx * dx + dz * dz;
            let along = (x - piece.from[0]) * dx + (z - piece.from[1]) * dz;
            let t = if long > 0.0 {
                (along / long).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (ex, ez) = (piece.from[0] + t * dx - x, piece.from[1] + t * dz - z);
            let half = piece.half[0] + t * (piece.half[1] - piece.half[0]);
            ((ex * ex + ez * ez).sqrt() - half, half)
        });
        let lakes = (self.lakes.at(x, z)).filter_map(|lake| Some((lake.away(x, z)?, lake.radius)));
        rivers
            .chain(lakes)
            .filter(|&(away, _)| away < RIVER_REACH)
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }
}

impl Volcano {
    /// How far of its radius its crater's rim lies.
    const RIM: f64 = 0.19;

    /// The height over its foot `far` blocks from its middle, toward `(dx, dz)`, and how high its
    /// lava stands there, if in its crater.
    pub(crate) fn at(&self, far: f64, [dx, dz]: [f64; 2]) -> (f64, Option<f64>) {
        let rim = Self::RIM * self.radius;
        let lava = self.high - 9.0;
        if far < rim {
            // A bowl, its walls steep.
            let t = far / rim;
            let bowl = self.high - 17.0 + 17.0 * smoothstep((t - 0.62) / 0.38);
            return (bowl, Some(lava));
        }
        let out = (far - rim) / (self.radius - rim);
        // Steep under the rim and long at its foot, gullies down its flanks.
        let cone = (1.0 - out) * (1.0 - out) * (0.62 + 0.38 * (1.0 - out));
        let gullies = Swell {
            wave: 34.0,
            octaves: 2,
        };
        let around = 60.0 / far.max(1.0);
        let gully = gullies.at(self.shape, dx * around * 2.4, dz * around * 2.4);
        let depth = 11.0 * smoothstep(out / 0.2) * (1.0 - out);
        (self.high * cone + depth * gully, None)
    }

    /// Whether a stream of its lava runs down there.
    pub(crate) fn streams(&self, far: f64, [dx, dz]: [f64; 2]) -> bool {
        let out = far / self.radius;
        if !(Self::RIM..0.86).contains(&out) {
            return false;
        }
        let bends = Swell {
            wave: 42.0,
            octaves: 2,
        };
        let bent = 9.0 * bends.at(self.shape ^ 1, dx, dz);
        (0..4).any(|n| {
            let turned = mix(self.shape ^ (n + 2));
            if turned % 4 == 0 {
                return false;
            }
            let (cos, sin) = detmath::turn((turned >> 40) as f64 / (1u64 << 24) as f64);
            let side = if turned % 2 == 0 { 1.0 } else { -1.0 };
            let (along, across) = (side * (dx * cos + dz * sin), dz * cos - dx * sin);
            along > 0.0 && (across + bent * smoothstep(out / 0.4)).abs() < 2.6 - 1.4 * out
        })
    }
}

impl Lake {
    /// How far from its middle it is told of, in blocks.
    fn reach(&self) -> f64 {
        1.6 * self.radius + 2.0 * RIVER_REACH
    }

    /// How far `(x, z)` lies from its shore, negative in it; none far from it.
    fn away(&self, x: f64, z: f64) -> Option<f64> {
        let (dx, dz) = (x - self.middle[0], z - self.middle[1]);
        let far = (dx * dx + dz * dz).sqrt();
        if far > self.reach() {
            return None;
        }
        let wobble = Swell {
            wave: 1.2 * self.radius,
            octaves: 3,
        };
        Some(far * (1.0 + 0.5 * wobble.at(self.shape, x, z)) - self.radius)
    }
}

/// The volcanoes: in the middle of the larger lands that may have one, most of them.
fn volcanoes(grid: &Grid, spots: &[Spot], seed: u64) -> Vec<Volcano> {
    let holds = |cell: usize| matches!(spots[cell], Spot::Land(land) if land.volcano);
    let inside = grid.away(|cell| !holds(cell));
    let mut found: Vec<Volcano> = Vec::new();
    let mut cells: Vec<usize> = (0..spots.len())
        .filter(|&cell| inside[cell].is_finite() && inside[cell] >= VOLCANO_ROOM)
        .collect();
    cells.sort_by(|&a, &b| inside[b].total_cmp(&inside[a]).then(a.cmp(&b)));
    for cell in cells {
        let middle = grid.at(cell);
        let apart =
            |other: &Volcano| (other.middle[0] - middle[0]).hypot(other.middle[1] - middle[1]);
        if found.iter().any(|other| apart(other) < VOLCANOES_APART) {
            continue;
        }
        let radius = (0.46 * inside[cell]).min(118.0);
        let shape = mix(seed ^ mix(cell as u64 ^ 0x70_1CA0));
        found.push(Volcano {
            middle,
            radius,
            high: 14.0 + 0.34 * radius,
            shape,
        });
    }
    // Not every land has one that wakes, but in a world all of fire.
    let of_fire = spots
        .iter()
        .all(|spot| !matches!(spot, Spot::Land(land) if !land.volcano));
    found.retain(|volcano| of_fire || volcano.shape % 5 < 2);
    found
}

/// Brings `heights` down until no flank is steeper than it may be: a coast is low and rises slowly
/// inland, a river's valley opens wide, and farther in the ranges may stand steeper, as `rough` has
/// it from place to place.
fn gentled(grid: &Grid, sea: &[bool], heights: &mut [f64], rough: impl Fn(f64, f64) -> f64 + Sync) {
    // Each cell's way to the sea, in blocks.
    let inland = grid.away(|cell| sea[cell]);
    // The steepest each may be, in blocks a block.
    let steep: Vec<f64> = grid.each(|cell| {
        if sea[cell] {
            return COAST_STEEP * grid.cell;
        }
        let [x, z] = grid.at(cell);
        let most =
            COAST_STEEP + (INLAND_STEEP - COAST_STEEP) * smoothstep((inland[cell] - 50.0) / 300.0);
        most * (1.0 + 0.45 * rough(x, z)) * grid.cell
    });
    // Over the map and back until none is lowered.
    let inner: Vec<usize> = (0..sea.len())
        .filter(|&cell| !sea[cell] && !grid.on_edge(cell))
        .collect();
    loop {
        let mut lowered = false;
        let mut lower = |cell: usize| {
            let least = grid
                .around(cell)
                .iter()
                .map(|&(beside, far)| heights[beside] + steep[cell] * far)
                .fold(f64::INFINITY, f64::min);
            if heights[cell] > least + 1e-6 {
                heights[cell] = least;
                lowered = true;
            }
        };
        inner.iter().for_each(|&cell| lower(cell));
        inner.iter().rev().for_each(|&cell| lower(cell));
        if !lowered {
            break;
        }
    }
}

/// Whether the cell at `spot` is of a land no river comes into.
fn barred(spot: &Spot) -> bool {
    matches!(spot, Spot::Land(land) if land.rivers == Rivers::None)
}

/// Whether a cell beside `cell` is of a land no river comes into.
fn beside_barred(grid: &Grid, spots: &[Spot], cell: usize) -> bool {
    !grid.on_edge(cell)
        && grid
            .around(cell)
            .iter()
            .any(|&(next, _)| barred(&spots[next]))
}

/// The rivers' cells.
struct Streams {
    river: Vec<bool>,
    /// The cell each runs on to.
    down: Vec<u32>,
    /// How much river lies above each, in blocks, all that joined it counted.
    long: Vec<f64>,
}

/// The rivers: where enough land drains together, from the foot of the hills down to the sea. The
/// water keeps out of the lands that bar it, and what has no way around them is no river.
fn streams(grid: &Grid, spots: &[Spot], heights: &[f64], sea: &[bool], seed: u64) -> Streams {
    let len = spots.len();
    // Whether another land lies within reach of a border.
    let wide = (BORDER_WIDE / CELL).round() as i64;
    let level = |spot: &Spot| match spot {
        Spot::Land(land) => land.level.to_bits(),
        Spot::Sea => 0,
    };
    let by_border = |cell: usize| {
        let n = grid.side as i64;
        let (x, z) = ((cell % grid.side) as i64, (cell / grid.side) as i64);
        let own = level(&spots[cell]);
        [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (1, -1),
            (-1, 1),
            (-1, -1),
        ]
        .iter()
        .any(|&(dx, dz)| {
            (1..=wide).any(|k| {
                let (a, b) = (x + k * dx, z + k * dz);
                let inside = a >= 0 && b >= 0 && a < n && b < n;
                inside && level(&spots[(b * n + a) as usize]) != own
            })
        })
    };
    let bars: Vec<f64> = (0..len)
        .map(|cell| match spots[cell] {
            Spot::Sea => 0.0,
            Spot::Land(land) => match land.rivers {
                Rivers::None => BARRED,
                _ if beside_barred(grid, spots, cell) => BESIDE_BARRED,
                Rivers::Own => 0.0,
                Rivers::Around if by_border(cell) => BORDER,
                Rivers::Around => MIDDLE,
            },
        })
        .collect();
    let barred: Vec<f64> = heights
        .iter()
        .zip(&bars)
        .map(|(height, bar)| height + bar)
        .collect();
    let (down, order) = grid.drained(&barred, sea, seed);
    let drains = gathered(&down, &order);
    let least = RIVER_FROM / (CELL * CELL);
    let to = |cell: usize| down[cell] as usize;
    // From the sea up: each runs on in a river or the sea.
    let mut river = vec![false; len];
    for &cell in &order {
        let cell = cell as usize;
        river[cell] = !sea[cell]
            && bars[cell] < MIDDLE
            && drains[cell] > least
            && heights[cell] < RIVER_BELOW
            && to(cell) != cell
            && (sea[to(cell)] || river[to(cell)]);
    }
    // How long each is above a cell, and the larger of those that meet in one: a short one that
    // joins it is none.
    let (mut above, mut larger) = (vec![0.0f64; len], vec![usize::MAX; len]);
    for &cell in order.iter().rev() {
        let cell = cell as usize;
        if river[cell] {
            let next = to(cell);
            above[next] = above[next].max(above[cell] + CELL);
            if larger[next] == usize::MAX || drains[cell] > drains[larger[next]] {
                larger[next] = cell;
            }
        }
    }
    for &cell in &order {
        let cell = cell as usize;
        let next = to(cell);
        if river[cell] && !sea[next] {
            river[cell] = river[next] && (larger[next] == cell || above[cell] >= JOINS_FROM);
        }
    }
    // What of them lies above each cell.
    let mut long = vec![0.0; len];
    for &cell in order.iter().rev() {
        let cell = cell as usize;
        if river[cell] {
            long[cell] += CELL;
            long[to(cell)] += long[cell];
        }
    }
    Streams { river, down, long }
}

/// The lakes: here and there on low ground.
fn lakes(grid: &Grid, spots: &[Spot], heights: &[f64], inland: &[f64], seed: u64) -> Vec<Lake> {
    let draw = |n: u64| (mix(seed ^ mix(n)) >> 11) as f64 / (1u64 << 53) as f64;
    // Smaller beside a land no river comes into, so that its shore stays out of it: `room` is what
    // is left for its radius.
    let room = |cell: usize| {
        let [x, z] = grid.at(cell);
        let n = grid.side as i64;
        let (cx, cz) = ((cell % grid.side) as i64, (cell / grid.side) as i64);
        // As far as the largest may reach.
        let far = (1.4 * LARGEST_LAKE / CELL) as i64 + 2;
        (-far..=far)
            .flat_map(|dz| (-far..=far).map(move |dx| (cx + dx, cz + dz)))
            .filter(|&(a, b)| (0..n).contains(&a) && (0..n).contains(&b))
            .map(|(a, b)| (b * n + a) as usize)
            .filter(|&other| barred(&spots[other]))
            .map(|other| {
                let [a, b] = grid.at(other);
                ((a - x).hypot(b - z) - CELL) / 1.4
            })
            .fold(f64::INFINITY, f64::min)
    };
    let lake = |cell: usize, radius: f64| {
        let radius = radius.min(room(cell));
        (radius >= LEAST_LAKE).then(|| Lake {
            middle: grid.at(cell),
            radius,
            shape: mix(seed ^ mix(cell as u64 ^ 0x1A_4E50)),
        })
    };
    let mut lakes = Vec::new();
    let tries = (spots.len() as f64 * CELL * CELL / (LAKE_LAND * LAKE_LAND)) as u64;
    for n in 0..tries {
        let n = u64::MAX / 2 + 3 * n;
        let cell = (draw(n) * spots.len() as f64) as usize;
        let Spot::Land(land) = spots[cell] else {
            continue;
        };
        if land.wet >= 0.5 && inland[cell] > 0.92 && heights[cell] < 14.0 {
            lakes.extend(lake(
                cell,
                16.0 + (LARGEST_LAKE - 16.0) * draw(n + 1) * draw(n + 1),
            ));
        }
    }
    lakes
}

/// The rivers' pieces: each cell's middle moved a little, and a bend
/// through it from the middle of the step before to that of the step after.
fn pieces(
    grid: &Grid,
    down: &[u32],
    river: &[bool],
    long: &[f64],
    shores: &[f32],
    seed: u64,
) -> Vec<Piece> {
    const PARTS: usize = 5;
    let mut pieces = Vec::new();
    let point = |cell: usize| {
        let shift = |k: u64| {
            let u = (mix(seed ^ mix(cell as u64 * 2 + k)) >> 11) as f64 / (1u64 << 53) as f64;
            0.7 * CELL * (u - 0.5)
        };
        let [x, z] = grid.at(cell);
        [x + shift(0), z + shift(1)]
    };
    // A brook at its spring, some 9 blocks wide after 1,000, 20 after 5,000.
    let half = |cell: usize| 1.2 + (long[cell].sqrt() / 9.0).min(9.0);
    let between = |a: [f64; 2], b: [f64; 2], t: f64| [0, 1].map(|k| a[k] + t * (b[k] - a[k]));
    for cell in (0..river.len()).filter(|&cell| river[cell]) {
        let next = down[cell] as usize;
        let (a, b) = (point(cell), point(next));
        let first = between(a, b, 0.5);
        let end = if river[next] {
            between(b, point(down[next] as usize), 0.5)
        } else {
            b
        };
        // Its mouth opens wide.
        let (wide, wider) = (
            half(cell),
            if river[next] {
                half(next)
            } else {
                1.4 * half(cell) + 5.0
            },
        );
        // A quadratic bend's point `t` of the way.
        let at = |t: f64| between(between(first, b, t), between(b, end, t), t);
        for part in 0..PARTS {
            let [t, u] = [part, part + 1].map(|k| k as f64 / PARTS as f64);
            let piece = Piece {
                from: at(t),
                to: at(u),
                half: [t, u].map(|t| wide + t * (wider - wide)),
            };
            pieces.push(piece);
        }
        if !river[next] {
            // The last one runs on toward the deep, through the beach and any cape.
            let wide = half(cell);
            let (mut at, mut from) = (next, b);
            for step in 1..=MOUTH {
                if grid.on_edge(at) || shores[at] < MOUTH_OUT {
                    break;
                }
                let around = grid.around(at).into_iter().map(|(cell, _)| cell);
                let Some(out) =
                    around.min_by(|&a, &b| shores[a].total_cmp(&shores[b]).then(a.cmp(&b)))
                else {
                    break;
                };
                let to = point(out);
                let opens = |step: usize| 1.4 * wide + 5.0 + step as f64;
                pieces.push(Piece {
                    from,
                    to,
                    half: [opens(step - 1), opens(step)],
                });
                (at, from) = (out, to);
            }
        }
    }
    pieces
}
