//! Grows the Cursed Skylands' radiant islands: zone 12's `biome/radiant01`. The Sky Realm's own
//! islands stay land.rs's.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use libretrv_content::kiwi::Cell;

use super::super::fractal;
use super::fields::fractal_rank;
use super::isles_undead::Discs;
use super::land::{Cells, Islands, Land, Shape, Spec, percentile};
use crate::worldgen::mix;
use crate::worlds::Biome;

/// `radiant01`'s model in the Skylands (zone 12).
pub(super) fn radiant(spec: Spec<'_>) -> Arc<dyn Shape> {
    let islands = (Biome::RadiantIslands.row().sky.as_ref())
        .and_then(|sky| sky.islands.clone())
        .expect("the Sky Realm's radiant islands");
    let row: RadiantRow = row(spec.ground, "radiant01");
    Arc::new(Radiant {
        own: Sites::new(row.scatter),
        row,
        islands,
        discs: Discs::of(spec.ground),
    })
}

/// The row `key` of the file's `ground.rows`.
pub(super) fn row<T: serde::de::DeserializeOwned>(ground: &serde_norway::Value, key: &str) -> T {
    let value = (ground.get("rows").and_then(|rows| rows.get(key)))
        .unwrap_or_else(|| panic!("skylands.yaml ground.rows.{key}"));
    serde_norway::from_value(value.clone())
        .unwrap_or_else(|e| panic!("skylands.yaml ground.rows.{key}: {e}"))
}

/// Zone 12's numbers on top of the Sky Realm's islands, measured from official worlds unless
/// the file marks them as guesses.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RadiantRow {
    /// Where its islands' centres fall: closer than the Sky Realm's.
    scatter: Scatter,
    /// Their levels at the 0th, 10th, ..., 100th percentile: nearer to each other's than the Sky
    /// Realm's.
    level: [f64; 11],
    /// How far each of the outline's three harmonics bends it at most, a share of its radius: more
    /// than the Sky Realm's.
    lobes: f64,
    /// How far under an island's level its plane lies.
    plane: f64,
    /// The cap's amplitudes and their weights.
    amps: Vec<[f64; 2]>,
    /// s(d): the share of its amplitude the cap reaches at 0, 1, 2 and 3 or more columns in.
    rise: [f64; 4],
    /// m: the cap's slow swell, its least share and its wavelength.
    swell: [f64; 2],
    /// n: the cap's wobble, its amplitude in blocks and its wavelength.
    wobble: [f64; 2],
    /// K(d): the keel's depth at 0, 1, 2 and 3 or more columns in.
    keel: [f64; 4],
    /// The keel's lumps: amplitude in blocks and wavelength; thinner by K(d) on the rim.
    lumps: [f64; 2],
    deepest: i32,
    /// The share of keels all dirt by keel depth 1, 2, ...; none beyond.
    dirt_keel: Vec<f64>,
    /// The share of caps all dirt over a dirt keel, by hill 0, 1, ...; none beyond.
    dirt_cap: Vec<f64>,
    /// The share of caps all dirt with no keel, by hill 0, 1, ...; none beyond.
    dirt_bare: Vec<f64>,
    /// The wavelength of the noise that picks the dirt, so it comes in patches.
    dirt_wave: f64,
    /// Where the numbers come from (the file's note).
    #[serde(rename = "src")]
    _src: String,
}

/// Zone 12's model.
struct Radiant {
    row: RadiantRow,
    /// The Sky Realm's islands' numbers: their sizes and outlines.
    islands: Islands,
    own: Sites<Body>,
    discs: Discs,
}

impl std::fmt::Debug for Radiant {
    // Its numbers only: its memo would make the land's digest wander.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (f.debug_struct("Radiant").field("row", &self.row))
            .field("islands", &self.islands)
            .field("discs", &self.discs)
            .finish()
    }
}

/// One body zone 12 renders: its outline, its plane and its cap's amplitude.
#[derive(Debug, Clone, Copy)]
struct Body {
    outline: Outline,
    plane: i32,
    amp: f64,
    seed: u64,
}

impl Bodied for Body {
    fn radius(&self) -> f64 {
        self.outline.radius()
    }

    fn middle(&self) -> [f64; 2] {
        self.outline.centre()
    }
}

/// The salt of zone 12's own islands.
const RADIANT_SALT: u64 = 0x5241_4449;

impl Radiant {
    /// The island of the candidate `c`, as land.rs draws the Sky Realm's.
    fn body(&self, c: Candidate) -> Body {
        let islands = &self.islands;
        let draw = |salt: u64| unit(mix(c.seed ^ salt));
        let area = percentile(&islands.area, draw(10));
        let level = percentile(&self.row.level, draw(11));
        let harmonics: [[f64; 2]; 3] = std::array::from_fn(|k| {
            let weight = |salt: u64| (2.0 * draw(salt) - 1.0) * self.row.lobes;
            [weight(20 + k as u64), weight(30 + k as u64)]
        });
        // The bent disc's area is π r^2 (1 + half the harmonics' squares): its radius for the area.
        let squares: f64 = (harmonics.iter()).map(|[c, s]| c * c + s * s).sum();
        let radius = (area / std::f64::consts::PI / (1.0 + squares / 2.0)).sqrt();
        let bend: f64 = (harmonics.iter()).map(|[c, s]| c.abs() + s.abs()).sum();
        Body {
            outline: Outline::Bent {
                centre: c.at,
                radius,
                harmonics,
                bend: islands.bend,
                seed: mix(c.seed ^ 0xBE),
                reach: radius * (1.0 + bend) * (1.0 + islands.bend[0]) + 1.0,
            },
            // A y: the conversion is exact.
            plane: (level - self.row.plane).round() as i32,
            amp: self.amp(c.seed),
            seed: c.seed,
        }
    }

    /// The cap's amplitude a body of `seed` draws, by the row's weights.
    fn amp(&self, seed: u64) -> f64 {
        let total: f64 = self.row.amps.iter().map(|[_, w]| w).sum();
        let mut left = unit(mix(seed ^ 0xA3)) * total;
        for &[amp, weight] in &self.row.amps {
            if left < weight {
                return amp;
            }
            left -= weight;
        }
        self.row.amps.last().map_or(0.0, |[amp, _]| *amp)
    }

    /// The run of `body` at the block column (x, z), `d` columns in from its outline, in `cells`.
    fn run(&self, body: &Body, d: i32, cells: &Cells, seed: u64, x: i32, z: i32) -> Run {
        let row = &self.row;
        let noise = |salt: u64, wave: f64| fractal(mix(seed ^ body.seed ^ salt), x, z, wave);
        let rank = |salt: u64, wave: f64| fractal_rank(noise(salt, wave));
        // 0 to 3: the conversion is exact.
        let at = d.clamp(0, 3) as usize;
        let swell = row.swell[0] + (1.0 - row.swell[0]) * rank(1, row.swell[1]);
        let wobble = row.wobble[0] * (2.0 * rank(2, row.wobble[1]) - 1.0);
        // Within the amplitude: the conversions are exact.
        let hill =
            ((body.amp * row.rise[at] * swell + wobble).round() as i32).clamp(0, body.amp as i32);
        let lumps = row.lumps[0] * noise(3, row.lumps[1]) * row.keel[at] / row.keel[3].max(1.0);
        let depth = ((row.keel[at] + lumps).round() as i32).clamp(0, row.deepest);
        let pick = rank(4, row.dirt_wave);
        let share = |table: &[f64], i: i32| {
            usize::try_from(i)
                .ok()
                .and_then(|i| table.get(i))
                .copied()
                .unwrap_or(0.0)
        };
        let keel_share = share(&row.dirt_keel, depth - 1);
        let keel_dirt = depth > 0 && pick < keel_share;
        let cap_dirt = if depth == 0 {
            pick < share(&row.dirt_bare, hill)
        } else {
            // Given a dirt keel the pick is uniform under its share: the cap's own draw.
            keel_dirt && pick / keel_share < share(&row.dirt_cap, hill)
        };
        let keel = if keel_dirt { cells.dirt } else { cells.stone };
        let cap = if cap_dirt { cells.dirt } else { cells.grass };
        let mut out = vec![keel; usize::try_from(depth).unwrap_or(0)];
        out.extend(std::iter::repeat_n(
            cap,
            usize::try_from(hill + 1).unwrap_or(1),
        ));
        Run {
            bottom: body.plane - depth,
            cells: out,
        }
    }
}

impl Shape for Radiant {
    fn column(&self, land: &Land, ground: usize, x: i32, z: i32) -> Vec<(i32, Cell)> {
        let seed = land.seed();
        let cells = land.cells(ground);
        let salt = mix(seed ^ mix(ground as u64 ^ RADIANT_SALT));
        let gap = self.own.gap();
        let make = |c: Candidate| {
            // Whole blocks of a world's width: the conversions are exact.
            let at = c.at.map(|v| v.floor() as i32);
            let ours = |[x, z]: [i32; 2]| land.ground_at(x, z) == Some(ground);
            // It lies whole in its ground, and the world's discs keep their places.
            let body = self.body(c);
            if !body.outline.spots(0.0).all(ours) {
                return None;
            }
            let discs = self.discs.around(land, at[0], at[1], body.radius() + gap);
            (!discs.iter().any(|disc| crowd(&body, disc, gap))).then_some(body)
        };
        let reach = farthest(&self.islands, self.row.lobes) + gap;
        let own = self.own.around(salt, x, z, reach, make);
        // Where two would still meet, the larger holds its ground, and the discs before either.
        let parted = |body: &Body| {
            let key = (body.radius(), body.seed);
            !(own.iter())
                .filter(|other| goes_first((other.radius(), other.seed), key))
                .any(|other| other.outline.near(x, z, gap))
                && !self.discs.near(land, x, z, gap)
        };
        let mut runs: Vec<Run> = (own.iter())
            .filter_map(|body| Some((body, body.outline.inside(x, z)?)))
            .filter(|(body, _)| parted(body))
            .map(|(body, d)| self.run(body, d, &cells, seed, x, z))
            .collect();
        for (site, d) in self.discs.holding(land, x, z) {
            let body = Body {
                outline: site.outline,
                plane: site.plane,
                amp: self.amp(site.seed),
                seed: site.seed,
            };
            runs.push(self.run(&body, d, &cells, seed, x, z));
        }
        stack(runs)
    }
}

/// The farthest an island of `islands`, bent by `lobes`, reaches from its centre (land.rs's bound).
fn farthest(islands: &Islands, lobes: f64) -> f64 {
    let radius = (islands.area[10] / std::f64::consts::PI).sqrt();
    radius * (1.0 + 6.0 * lobes) * (1.0 + islands.bend[0]) + 1.0
}

/// A draw of `seed` in 0 to 1: the top 53 bits, which an f64 holds exactly.
pub(super) fn unit(seed: u64) -> f64 {
    (seed >> 11) as f64 / (1u64 << 53) as f64
}

/// A direction drawn from `seed`, a unit vector: a point of the unit disc drawn until one falls
/// in it, scaled out (no trigonometry, so the same on every machine).
pub(super) fn direction(seed: u64) -> [f64; 2] {
    for attempt in 0..64 {
        let draw = |salt: u64| 2.0 * unit(mix(seed ^ mix(attempt ^ salt))) - 1.0;
        let (u, v) = (draw(1), draw(2));
        let squared = u * u + v * v;
        if squared > 1e-6 && squared <= 1.0 {
            let length = squared.sqrt();
            return [u / length, v / length];
        }
    }
    [1.0, 0.0]
}

/// The slots a square's candidates are drawn in (land.rs's): each holds one with the
/// chance grid^2/per/SLOTS, so a square holds a binomial count, near a Poisson one.
const SLOTS: u64 = 64;

/// Where a world's sites of one kind fall (land.rs's islands' placement). Candidates lie in
/// squares of `grid` blocks, grid^2/per in each on average. They keep `gap` blocks from each
/// other, by rules that depend on no order ([`Sites::turn`]).
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Scatter {
    /// The squares' edge, in blocks.
    pub(super) grid: i32,
    /// The block columns per candidate.
    pub(super) per: f64,
    /// The least gap between two bodies, in blocks: none runs into another ([`Sites`]).
    pub(super) gap: f64,
}

/// A body that [`Sites`] keeps apart from others.
pub(super) trait Bodied: Copy {
    /// About how far its outline lies from its centre, in blocks.
    fn radius(&self) -> f64;

    /// Its centre.
    fn middle(&self) -> [f64; 2];
}

/// Whether two bodies come nearer to each other than `gap`, as far as their radii say.
pub(super) fn crowd(a: &impl Bodied, b: &impl Bodied, gap: f64) -> bool {
    let ([ax, az], [bx, bz]) = (a.middle(), b.middle());
    let (dx, dz) = (ax - bx, az - bz);
    let least = a.radius() + b.radius() + gap;
    dx * dx + dz * dz < least * least
}

/// How many turns bodies that keep apart are placed in: the large ones first, and the smaller in
/// the room those leave.
const TURNS: u8 = 8;

/// The turn a body of `radius` is placed in, `draw` one of its own draws.
fn turn_of(radius: f64, draw: u64) -> u8 {
    let size = [38.0, 26.0, 17.0]
        .iter()
        .filter(|&&most| radius < most)
        .count() as u8;
    // The sizes of one turn in two: what the first leave open the second may fill.
    size * 2 + (draw & 1) as u8
}

/// How many squares away a body placed in `turn` may still crowd another: two large ones reach
/// farther than a square.
fn crowds(turn: u8) -> i32 {
    if turn < 2 { 2 } else { 1 }
}

/// A body with its priority.
type Spot<T> = (T, u64);

/// A kept candidate site: where it lies and the seed of its draws.
#[derive(Debug, Clone, Copy)]
pub(super) struct Candidate {
    pub(super) at: [f64; 2],
    pub(super) seed: u64,
}

impl Scatter {
    /// The candidates of the square (gx, gz) and their priorities.
    fn candidates(&self, salt: u64, gx: i32, gz: i32) -> Vec<(Candidate, u64)> {
        // The two's complement bits of the square's indices.
        let square = mix(salt ^ mix((gx as u64) ^ mix(gz as u64 ^ 0xC4)));
        let grid = f64::from(self.grid.max(1));
        let chance = grid * grid / self.per.max(1.0) / SLOTS as f64;
        (0..SLOTS)
            .map(|slot| mix(square ^ mix(slot ^ 0xD0)))
            .filter(|&seed| unit(seed) < chance)
            .map(|seed| {
                let at = [
                    f64::from(gx) * grid + unit(mix(seed ^ 1)) * grid,
                    f64::from(gz) * grid + unit(mix(seed ^ 2)) * grid,
                ];
                (Candidate { at, seed }, mix(seed ^ 3))
            })
            .collect()
    }
}

/// The squares kept at most before they start anew (land.rs's).
const MEMO: usize = 4_096;

/// The sites of a square: its salt and indices.
type Square = (u64, i32, i32);

/// A turn of a square, and whether its bodies have given way to each other.
type Turn = (Square, u8, bool);

/// A world's sites of one kind by square, each square's made once and kept.
pub(super) struct Sites<T> {
    scatter: Scatter,
    memo: Mutex<HashMap<Square, Arc<[T]>>>,
    /// By square and turn, the bodies that bodies of the turns before leave room for, and those of
    /// them that stay.
    turns: Mutex<HashMap<Turn, Arc<[Spot<T>]>>>,
    /// By square, all bodies `make` makes, before any gives way.
    made: Mutex<HashMap<Square, Arc<[Spot<T>]>>>,
}

impl<T> std::fmt::Debug for Sites<T> {
    // Its numbers only: its memo would make the land's digest wander.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Sites").field(&self.scatter).finish()
    }
}

impl<T: Bodied> Sites<T> {
    pub(super) fn new(scatter: Scatter) -> Self {
        Self {
            scatter,
            memo: Mutex::default(),
            turns: Mutex::default(),
            made: Mutex::default(),
        }
    }

    /// The gap its bodies keep.
    pub(super) fn gap(&self) -> f64 {
        self.scatter.gap
    }

    /// The sites `make` makes of the kept candidates of `salt` in the squares within `reach` of
    /// the block column (x, z).
    pub(super) fn around(
        &self,
        salt: u64,
        x: i32,
        z: i32,
        reach: f64,
        make: impl Fn(Candidate) -> Option<T>,
    ) -> Vec<T> {
        let grid = self.scatter.grid.max(1);
        // Tens of blocks: the conversion is exact.
        let reach = reach.ceil() as i32;
        let square = |v: i32| v.div_euclid(grid);
        let mut out = Vec::new();
        for gx in square(x - reach)..=square(x + reach) {
            for gz in square(z - reach)..=square(z + reach) {
                out.extend(self.square(salt, gx, gz, &make).iter().copied());
            }
        }
        out
    }

    fn square(
        &self,
        salt: u64,
        gx: i32,
        gz: i32,
        make: &impl Fn(Candidate) -> Option<T>,
    ) -> Arc<[T]> {
        let lock = || self.memo.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = lock().get(&(salt, gx, gz)) {
            return Arc::clone(found);
        }
        let made: Arc<[T]> = (0..TURNS)
            .flat_map(|turn| self.turn((salt, gx, gz), turn, true, make).to_vec())
            .map(|(body, _)| body)
            .collect();
        let mut memo = lock();
        if memo.len() >= MEMO {
            memo.clear();
        }
        memo.insert((salt, gx, gz), Arc::clone(&made));
        made
    }

    /// The bodies `make` makes of the candidates of `square`, with their priorities.
    fn made(&self, square: Square, make: &impl Fn(Candidate) -> Option<T>) -> Arc<[Spot<T>]> {
        let lock = || self.made.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = lock().get(&square) {
            return Arc::clone(found);
        }
        let (salt, gx, gz) = square;
        let found: Arc<[Spot<T>]> = (self.scatter.candidates(salt, gx, gz).into_iter())
            .filter_map(|(c, priority)| Some((make(c)?, priority)))
            .collect();
        let mut memo = lock();
        if memo.len() >= MEMO {
            memo.clear();
        }
        memo.insert(square, Arc::clone(&found));
        found
    }

    /// The bodies of `square` placed in `turn` that no body of an earlier turn crowds, and where
    /// `stays` those of them that none of their own turn with a higher priority crowds: the same
    /// whichever square is asked for first.
    fn turn(
        &self,
        square: Square,
        turn: u8,
        stays: bool,
        make: &impl Fn(Candidate) -> Option<T>,
    ) -> Arc<[Spot<T>]> {
        let lock = || self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = lock().get(&(square, turn, stays)) {
            return Arc::clone(found);
        }
        let ((salt, gx, gz), gap) = (square, self.scatter.gap);
        let near = || {
            let far = crowds(turn);
            (gx - far..=gx + far)
                .flat_map(move |x| (gz - far..=gz + far).map(move |z| (salt, x, z)))
        };
        let found: Arc<[Spot<T>]> = if stays {
            let own = self.turn(square, turn, false, make);
            let around: Vec<Arc<[Spot<T>]>> = (near())
                .filter(|_| !own.is_empty())
                .map(|other| self.turn(other, turn, false, make))
                .collect();
            let first = |(body, priority): &&Spot<T>| {
                !(around.iter().flat_map(|spots| spots.iter()))
                    .any(|(other, theirs)| theirs > priority && crowd(body, other, gap))
            };
            own.iter().filter(first).copied().collect()
        } else {
            let own: Vec<Spot<T>> = (self.made(square, make).iter())
                .filter(|(body, priority)| turn_of(body.radius(), *priority) == turn)
                .copied()
                .collect();
            let before: Vec<Arc<[Spot<T>]>> = (near().filter(|_| !own.is_empty()))
                .flat_map(|other| (0..turn).map(move |earlier| (other, earlier)))
                .map(|(other, earlier)| self.turn(other, earlier, true, make))
                .collect();
            let free = |(body, _): &Spot<T>| {
                !(before.iter().flat_map(|spots| spots.iter()))
                    .any(|(other, _)| crowd(body, other, gap))
            };
            own.into_iter().filter(free).collect()
        };
        let mut memo = lock();
        // Some worlds' worth of squares, each with its turns.
        if memo.len() >= 16 * MEMO * usize::from(TURNS) {
            memo.clear();
        }
        memo.insert((square, turn, stays), Arc::clone(&found));
        found
    }
}

/// Whether the first of two bodies holds its ground where their outlines would meet, by their radii
/// and seeds: the larger.
pub(super) fn goes_first(a: (f64, u64), b: (f64, u64)) -> bool {
    a.0 > b.0 || (a.0 == b.0 && a.1 > b.1)
}

/// A body's outline.
#[derive(Debug, Clone, Copy)]
pub(super) enum Outline {
    /// land.rs's islands' bent disc: a disc of `radius` bent by three harmonics (2, 3 and 4 lobes)
    /// and a noise of `bend` (its share of the radius and its wavelength) of `seed`, reaching
    /// `reach` at most.
    Bent {
        centre: [f64; 2],
        radius: f64,
        harmonics: [[f64; 2]; 3],
        bend: [f64; 2],
        seed: u64,
        reach: f64,
    },
    /// An ellipse of semi-axes `a` along the unit vector `axis` and `b` across.
    Ellipse {
        centre: [f64; 2],
        a: f64,
        b: f64,
        axis: [f64; 2],
    },
}

impl Outline {
    pub(super) fn centre(&self) -> [f64; 2] {
        match self {
            Self::Bent { centre, .. } | Self::Ellipse { centre, .. } => *centre,
        }
    }

    /// About how far it lies from its centre, in blocks: its bays and tongues go a little in and
    /// out from there.
    pub(super) fn radius(&self) -> f64 {
        match *self {
            Self::Bent { radius, .. } => 1.1 * radius,
            Self::Ellipse { a, b, .. } => (a + b) / 2.0,
        }
    }

    /// Block columns in it and `out` blocks around it: its centre, and rings half way out and all
    /// the way.
    pub(super) fn spots(&self, out: f64) -> impl Iterator<Item = [i32; 2]> {
        const WAYS: [[f64; 2]; 16] = [
            [1.0, 0.0],
            [0.924, 0.383],
            [0.707, 0.707],
            [0.383, 0.924],
            [0.0, 1.0],
            [-0.383, 0.924],
            [-0.707, 0.707],
            [-0.924, 0.383],
            [-1.0, 0.0],
            [-0.924, -0.383],
            [-0.707, -0.707],
            [-0.383, -0.924],
            [0.0, -1.0],
            [0.383, -0.924],
            [0.707, -0.707],
            [0.924, -0.383],
        ];
        let ([cx, cz], far) = (self.centre(), self.radius() + out);
        let rings = [0.5, 1.0].into_iter().flat_map(move |share| {
            WAYS.into_iter()
                .map(move |[x, z]| [cx + share * far * x, cz + share * far * z])
        });
        // Whole blocks of a world's width: the conversions are exact.
        (std::iter::once([cx, cz]).chain(rings)).map(|at| at.map(|v| v.floor() as i32))
    }

    /// How whole many columns in from it the block column (x, z) lies, its centre tested, if it
    /// holds it: 0 on its edge.
    pub(super) fn inside(&self, x: i32, z: i32) -> Option<i32> {
        let into = self.into(x, z, 0.0)?;
        // Within a body's radius: the conversion is exact.
        (into > 0.0).then(|| into.floor() as i32)
    }

    /// Whether the block column (x, z) lies in it or within `gap` blocks around it.
    pub(super) fn near(&self, x: i32, z: i32, gap: f64) -> bool {
        self.into(x, z, gap).is_some_and(|into| into > -gap)
    }

    /// How far in from it the block column (x, z) lies along the ray from its centre, less than 0
    /// outside; `None` farther out than `gap` for sure.
    fn into(&self, x: i32, z: i32, gap: f64) -> Option<f64> {
        let [cx, cz] = self.centre();
        let (dx, dz) = (f64::from(x) + 0.5 - cx, f64::from(z) + 0.5 - cz);
        let away = (dx * dx + dz * dz).sqrt();
        Some(match *self {
            Self::Bent {
                radius,
                harmonics,
                bend,
                seed,
                reach,
                ..
            } => {
                if away >= reach + gap {
                    return None;
                }
                // The direction's cosine and sine, then those of 2, 3 and 4 times its angle.
                let (u, v) = if away > 0.0 {
                    (dx / away, dz / away)
                } else {
                    (1.0, 0.0)
                };
                let (mut cos, mut sin) = (u, v);
                let mut lobes = 0.0;
                for [wc, ws] in harmonics {
                    (cos, sin) = (cos * u - sin * v, sin * u + cos * v);
                    lobes += wc * cos + ws * sin;
                }
                let edge = radius
                    * (1.0 + lobes)
                    * (1.0 + bend[0] * fractal(mix(seed ^ 1), x, z, bend[1]));
                edge - away
            }
            Self::Ellipse { a, b, axis, .. } => {
                let along = dx * axis[0] + dz * axis[1];
                let across = dz * axis[0] - dx * axis[1];
                let (u, v) = (along / a, across / b);
                let rho = (u * u + v * v).sqrt();
                // Along the ray from the centre: the edge lies at away / rho.
                if rho > 0.0 {
                    away * (1.0 / rho - 1.0)
                } else {
                    b
                }
            }
        })
    }
}

/// One body's cells in a block column, from `bottom` up.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Run {
    pub(super) bottom: i32,
    pub(super) cells: Vec<Cell>,
}

impl Run {
    /// Its top cell's y.
    pub(super) fn top(&self) -> i32 {
        // A column's height: the conversion is exact.
        self.bottom + self.cells.len() as i32 - 1
    }
}

/// The cells of `runs` in one column, rising: where two meet, the higher top's (land.rs's
/// islands' rule).
pub(super) fn stack(mut runs: Vec<Run>) -> Vec<(i32, Cell)> {
    runs.sort_unstable_by_key(|run| std::cmp::Reverse(run.top()));
    let mut out: Vec<(i32, Cell)> = Vec::new();
    for run in runs {
        let below = out.last().map_or(i32::MAX, |&(y, _)| y);
        let top = run.top();
        for (y, &cell) in (run.bottom..=top).rev().zip(run.cells.iter().rev()) {
            if y < below {
                out.push((y, cell));
            }
        }
    }
    out.reverse();
    out
}
