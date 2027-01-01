//! Where a dungeon stands on the ground, hangs over it and lies under it. A kit's pieces are boxes,
//! and many a large one lies on a slab as wide as its box with a hall, a statue or a stair in its
//! middle. Only what stands is set into the ground: the bare slab around it is left out, and the
//! ground keeps its own shape there, lower than what hangs over it and high enough to cover the
//! rooms under it.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use libretrv_content::dungeon::Kit;

use super::{Layout, PieceSource};

/// The heights over the plug in which a cell breaks the ground: the floor lies one under the plug.
const BREAKS: std::ops::Range<i32> = 0..3;
/// The heights in which a block belongs to something that stands there, more than a slab or a kerb.
const STANDS: std::ops::RangeInclusive<i32> = 2..=6;
/// The height a mound, a hedge or a fence beside a dungeon stays under: what stands higher
/// somewhere is a part of the dungeon, the rest goes with the slab.
const LOW: i32 = 7;
/// How deep under the plug a moat's surface may lie.
const MOAT: i32 = -8;
/// The height from the plug of a column's lowest bit ([`Foot::of`]): no kit goes deeper than 80.
const BASE: i32 = -88;
/// How deep a hollow open to the sky is a part of a dungeon, in blocks.
const PIT: i32 = 3;
/// What the floor of a pit at a dungeon's side is told from, and the least such a pit is deep, in
/// blocks under the dungeon's floor.
const DEEP: i32 = 60;
const SIDE_PIT: i32 = 4;
/// The rock under the rooms of a dungeon that stands on a plate, in blocks.
const ROOT: i32 = 4;
/// How far from what stands the slab and the air a kit has there still belong to it, a way in or a
/// yard: past that the land takes their place.
const YARD: u8 = 5;
/// How far around a room its walls and its ceiling reach, in blocks.
const WALLS: i32 = 3;
/// How far around a spot or an object of the kit the slab stays, in blocks.
const SPOT: u8 = 2;
/// The blocks of air between the ground and what hangs over it, at least.
const AIR: i32 = 2;
/// Gaps in what touches the ground up to twice this many blocks wide belong to it.
const CLOSES: u8 = 4;
/// How far around the dungeon's box its reach is told, in blocks.
const AROUND: i32 = 48;
/// Farther than told, and nothing overhead.
const FAR: u8 = u8::MAX;

/// A layout's touch on the ground, from its root's plug.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Foot {
    low: [i32; 2],
    side: [i32; 2],
    /// The blocks around its box that it tells of ([`AROUND`]), left out of `open`.
    margin: i32,
    /// The blocks from each column to the nearest that touches the ground, the larger of the gaps
    /// along x and z.
    reach: Vec<u8>,
    /// How high over the floor the ground may rise under what hangs there, more the farther beside
    /// it.
    roof: Vec<u8>,
    /// How deep under the floor the ground may lie over what is buried there, more the farther
    /// beside it.
    cover: Vec<u8>,
    /// How high over [`DEEP`] under the floor an open pit at its side has its own, more the farther
    /// beside it.
    pit: Vec<u8>,
    /// Half how deep under the floor rock hangs around all that lies there, less by one a block
    /// beside it, from `FAR` down.
    root: Vec<u8>,
    /// In the columns the land takes: the highest cell kept under the ground, a room's ceiling's,
    /// and the lowest kept over it, both from the plug; for its box's columns alone.
    open: Vec<[u8; 2]>,
}

/// In place of a column's kept heights ([`Foot::open`]) where the kit's own cells all stay.
const WHOLE: [u8; 2] = [u8::MAX, 0];
/// The highest cell kept under the ground is told from this far under the plug, 0 for none; the
/// lowest kept over it from the plug, `FAR` for none.
const UNDER: i32 = 200;

/// A kit by its folder and name, its pieces as a layout has them, which, turned how, where, and
/// whether it is an island of its own and whether it hangs in a plate.
type LaidOut = (String, String, Vec<(usize, u8, [i32; 3])>, [bool; 2]);

/// The feet worked out lately, in two generations of [`FEET`] at most, as the kits' every world
/// asks for them: a foot takes some hundred thousand bytes, and a world tries thousands of layouts.
#[derive(Debug, Default)]
pub(crate) struct Feet(Mutex<[HashMap<LaidOut, Option<Arc<Foot>>>; 2]>);

/// The feet a generation of [`Feet`] holds.
const FEET: usize = 100;

impl Feet {
    /// [`Foot::of`], kept: for a dungeon that `hangs` in a plate its root alone, for any other all
    /// but that.
    pub(crate) fn of(
        &self,
        kit: &Kit,
        layout: &Layout,
        source: &dyn PieceSource,
        [island, hangs]: [bool; 2],
    ) -> Option<Arc<Foot>> {
        let held = || self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let pieces = layout
            .placed
            .iter()
            .map(|p| (p.piece, p.turns, p.offset))
            .collect();
        let key = (
            kit.folder.clone(),
            kit.name.clone(),
            pieces,
            [island, hangs],
        );
        let found = {
            let mut kept = held();
            let found = kept[0].get(&key).cloned();
            // One still asked for stays when the older ones go.
            found.or_else(|| {
                let found = kept[1].remove(&key)?;
                kept[0].insert(key.clone(), found.clone());
                Some(found)
            })
        };
        if let Some(found) = found {
            return found;
        }
        let foot = Foot::of(kit, layout, source, island).map(|foot| Arc::new(foot.lean(hangs)));
        let mut kept = held();
        if kept[0].len() >= FEET {
            kept[1] = std::mem::take(&mut kept[0]);
        }
        kept[0].insert(key, foot.clone());
        foot
    }
}

/// The foot a placed dungeon has: its world does not hold it, as it has hundreds and reads those
/// near its players alone, but finds it among the kits' [`Feet`] and works it out again where it
/// has gone.
pub(crate) enum Footing {
    /// One made for it.
    #[cfg(test)]
    Held(Arc<Foot>),
    Kept {
        feet: Arc<Feet>,
        source: Arc<dyn PieceSource>,
        /// Whether it is an island of its own and whether it hangs in a plate ([`Feet::of`]).
        what: [bool; 2],
        /// As it was last read.
        last: Mutex<Weak<Foot>>,
    },
}

impl Footing {
    /// The foot of `kit`'s `layout` among `feet`, its pieces read from `source`; none where it has
    /// none.
    pub(crate) fn new(
        feet: &Arc<Feet>,
        source: &Arc<dyn PieceSource>,
        (kit, layout): (&Kit, &Layout),
        what: [bool; 2],
    ) -> Option<Self> {
        let foot = feet.of(kit, layout, source.as_ref(), what)?;
        Some(Self::Kept {
            feet: Arc::clone(feet),
            source: Arc::clone(source),
            what,
            last: Mutex::new(Arc::downgrade(&foot)),
        })
    }

    /// The foot, of the `kit`'s `layout` it was made for.
    pub(crate) fn get(&self, kit: &Kit, layout: &Layout) -> Option<Arc<Foot>> {
        match self {
            #[cfg(test)]
            Self::Held(foot) => Some(Arc::clone(foot)),
            Self::Kept {
                feet,
                source,
                what,
                last,
            } => {
                let known = last
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .upgrade();
                known.or_else(|| {
                    let foot = feet.of(kit, layout, source.as_ref(), *what)?;
                    *last.lock().unwrap_or_else(PoisonError::into_inner) = Arc::downgrade(&foot);
                    Some(foot)
                })
            }
        }
    }
}

impl Clone for Footing {
    fn clone(&self) -> Self {
        match self {
            #[cfg(test)]
            Self::Held(foot) => Self::Held(Arc::clone(foot)),
            Self::Kept {
                feet,
                source,
                what,
                last,
            } => Self::Kept {
                feet: Arc::clone(feet),
                source: Arc::clone(source),
                what: *what,
                last: Mutex::new(last.lock().unwrap_or_else(PoisonError::into_inner).clone()),
            },
        }
    }
}

impl std::fmt::Debug for Footing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Footing")
    }
}

/// The highest bit of a room in a column's `air` under the ground, `cut` what of it a kit cuts
/// itself. The gap a slab leaves over a room's ceiling is no room: only the span between them makes
/// it air.
fn highest_room(air: u128, cut: u128) -> Option<i32> {
    // Under 128: the conversions are exact.
    let top = 127_u32.checked_sub(air.leading_zeros())?;
    let under = !air & ((1 << top) - 1);
    let low = 128 - under.leading_zeros();
    let rest = air & ((1 << low) - 1);
    let gap = cut & air & !((1 << low) - 1) == 0;
    Some(if gap && rest != 0 {
        127 - rest.leading_zeros() as i32
    } else {
        top as i32
    })
}

impl Foot {
    /// What of it is asked for where it `hangs` in a plate or stands on the ground, and no list of
    /// columns that tells of none: each dungeon of a world keeps its own.
    fn lean(mut self, hangs: bool) -> Self {
        if hangs {
            (self.reach, self.roof, self.cover, self.open) = Default::default();
            self.pit = Vec::new();
        } else {
            self.root = Vec::new();
        }
        for told in [
            &mut self.reach,
            &mut self.roof,
            &mut self.cover,
            &mut self.pit,
            &mut self.root,
        ] {
            if told.iter().all(|&v| v == FAR) {
                *told = Vec::new();
            }
            told.shrink_to_fit();
        }
        if self.open.iter().all(|&kept| kept == WHOLE) {
            self.open = Vec::new();
        }
        self
    }

    /// The foot of `kit`'s `layout`, which keeps its bare slab where `island`, the land it stands
    /// on in the sea; `None` where a piece cannot be read or none breaks the ground.
    pub(crate) fn of(
        kit: &Kit,
        layout: &Layout,
        source: &dyn PieceSource,
        island: bool,
    ) -> Option<Self> {
        let (from, to) = layout.bounds(kit);
        let low = [from[0] - AROUND, from[2] - AROUND];
        let side = [
            to[0] - from[0] + 1 + 2 * AROUND,
            to[2] - from[2] + 1 + 2 * AROUND,
        ];
        // Some hundred blocks a side: the conversions are exact.
        let len = side[0] as usize * side[1] as usize;
        let spot_at = |[x, _, z]: [i32; 3]| {
            let (i, k) = (x - low[0], z - low[1]);
            let inside = (0..side[0]).contains(&i) && (0..side[1]).contains(&k);
            inside.then(|| (i * side[1] + k) as usize)
        };
        let (mut stands, mut breaks, mut spots) =
            (vec![false; len], vec![false; len], vec![false; len]);
        let (mut over, mut rooms) = (vec![i32::MAX; len], vec![i32::MIN; len]);
        // Each column's blocks and liquids from `BASE` up, a bit each, as the last piece that
        // writes a cell leaves it, and the lowest and the highest cell written: all between is air.
        let (mut deep, mut high) = (vec![0; len], vec![i32::MIN; len]);
        let (mut solid, mut liquid, mut cut) =
            (vec![0u128; len], vec![0u128; len], vec![0u128; len]);
        for placed in &layout.placed {
            let cells = source.cells(&kit.pieces[placed.piece].shape).ok()?;
            for &pos in &cells.carves {
                let pos = placed.at(pos);
                let Some(at) = spot_at(pos) else { continue };
                deep[at] = deep[at].min(pos[1]);
                if (BASE..BASE + 128).contains(&pos[1]) {
                    let bit = 1 << (pos[1] - BASE);
                    solid[at] &= !bit;
                    liquid[at] &= !bit;
                    cut[at] |= bit;
                }
                high[at] = high[at].max(pos[1]);
                breaks[at] |= BREAKS.contains(&pos[1]);
            }
            for cell in &cells.cells {
                let pos = placed.at(cell.pos);
                let Some(at) = spot_at(pos) else { continue };
                deep[at] = deep[at].min(pos[1]);
                if (BASE..BASE + 128).contains(&pos[1]) {
                    let bit = 1 << (pos[1] - BASE);
                    let wet = crate::block_kinds::liquid(cell.kind);
                    let (held, other) = if wet {
                        (&mut liquid, &mut solid)
                    } else {
                        (&mut solid, &mut liquid)
                    };
                    held[at] |= bit;
                    other[at] &= !bit;
                    cut[at] &= !bit;
                } else if pos[1] > 0 {
                    over[at] = over[at].min(pos[1]);
                }
                breaks[at] |= BREAKS.contains(&pos[1]);
                high[at] = high[at].max(pos[1]);
            }
            for object in &cells.objects {
                let pos = placed.at(object.pos);
                if let Some(at) = spot_at(pos).filter(|_| (-1..=4).contains(&pos[1])) {
                    spots[at] = true;
                }
            }
        }
        let standing = (1u128 << (STANDS.end() + 1 - BASE)) - (1 << (STANDS.start() - BASE));
        for at in 0..len {
            let held = solid[at] | liquid[at];
            stands[at] = held & standing != 0;
            if deep[at] <= high[at].min(-2) {
                let span = |y: i32| 1u128 << (y - BASE).clamp(0, 126);
                let air = ((span(high[at].min(-2)) << 1) - span(deep[at])) & !held;
                rooms[at] = highest_room(air, cut[at]).map_or(i32::MIN, |bit| BASE + bit);
            }
            let hangs = held >> (BREAKS.end - BASE);
            if hangs != 0 {
                // Under 128: the conversion is exact.
                over[at] = BREAKS.end + hangs.trailing_zeros() as i32;
            }
        }
        for (number, pos) in layout.tags(kit) {
            let (Some(spot), Some(at)) = (super::Spot::of(number), spot_at(pos)) else {
                continue;
            };
            spots[at] |= (-1..=4).contains(&pos[1]);
            // No ground stands before its way in.
            if spot == super::Spot::Exit && (0..=40).contains(&pos[1]) {
                over[at] = over[at].min(pos[1] + AIR);
            }
        }
        let mut foot = Self {
            low,
            side,
            margin: AROUND,
            reach: Vec::new(),
            roof: Vec::new(),
            cover: Vec::new(),
            pit: Vec::new(),
            root: Vec::new(),
            open: Vec::new(),
        };
        let ends = |on: &[bool]| on.iter().map(|&on| if on { 0 } else { FAR }).collect();
        // Within a byte: the conversion is exact.
        let hangs = |&y: &i32| {
            if y < -2 {
                FAR - ((ROOT - y) / 2).clamp(0, 100) as u8
            } else {
                FAR
            }
        };
        foot.root = foot.spread(deep.iter().map(hangs).collect());
        foot.leave_low(&mut stands, &mut over, &spots, &solid);
        // A moat, a lake, or a pit `PIT` deep, open to the sky or with a leaf on it, is as much of
        // it as a wall.
        let ground = (1u128 << (BREAKS.end - BASE)) - 1;
        let (mut floors, mut pits) = (vec![0; len], vec![i32::MIN; len]);
        for (at, on) in stands.iter_mut().enumerate() {
            let liquid = liquid[at] & ground;
            let moat = liquid >> (MOAT - BASE) != 0;
            let solid = solid[at] & ground & !(liquid << 1);
            let pit = deep[at] <= -PIT && high[at] >= -1 && solid >> (-PIT - BASE) == 0;
            *on |= pit || moat && liquid.leading_zeros() < solid.leading_zeros();
            let held = (solid | liquid) & ground;
            if high[at] >= -1 && deep[at] <= -SIDE_PIT {
                // Its highest block there, or the one under its lowest air. Under 128: exact.
                let top = match held {
                    0 => deep[at] - 1,
                    held => BASE + 127 - held.leading_zeros() as i32,
                };
                floors[at] = top + 1;
            }
            if pit {
                // Its walls stand around it.
                pits[at] = rooms[at].max(-2);
                rooms[at] = i32::MIN;
            }
        }
        // A kit of slabs alone stands on them.
        let core = if stands.contains(&true) {
            stands
        } else {
            breaks.clone()
        };
        if !core.contains(&true) {
            return None;
        }
        let core = foot.whole(core);
        let (near, by_spot) = (foot.spread(ends(&core)), foot.spread(ends(&spots)));
        let touches: Vec<bool> = (0..len)
            .map(|at| core[at] || breaks[at] && (island || near[at] <= YARD) || by_spot[at] <= SPOT)
            .collect();
        // A pit that gapes at its side: the land comes down to it there. Columns of which the kit
        // holds only what lies deeper are the land's too.
        let lands = |at: usize| !touches[at] || high[at] < -1;
        let gapes = |at: usize| {
            let side = || (foot.beside(at).into_iter().flatten()).any(lands);
            if touches[at] && floors[at] <= -SIDE_PIT && side() {
                (DEEP + floors[at]).clamp(0, DEEP) as u8
            } else {
                FAR
            }
        };
        foot.pit = foot.spread((0..len).map(gapes).collect());
        for at in (0..len).filter(|&at| !lands(at)) {
            foot.pit[at] = FAR;
        }
        // Each room's ceiling, over its walls too, and a pit's walls but where the land comes down
        // to it.
        let (highest, walls) = (foot.widened(&rooms), foot.widened(&pits));
        let flank = |at: usize| i32::from(foot.pit[at]) < DEEP;
        let ceiling = |at: usize| {
            let wall = if flank(at) { i32::MIN } else { walls[at] };
            let highest = highest[at].max(wall);
            (highest > i32::MIN).then(|| (highest + 2).min(-1))
        };
        let ceilings: Vec<Option<i32>> = (0..len)
            .map(|at| if touches[at] { None } else { ceiling(at) })
            .collect();
        // Within the world's height: the conversions are exact.
        let kept = |at: usize| {
            let under = ceilings[at].map_or(0, |y| (y + UNDER).clamp(1, 254));
            [under as u8, over[at].clamp(0, i32::from(FAR)) as u8]
        };
        let inner = (AROUND..side[0] - AROUND)
            .flat_map(|i| (AROUND..side[1] - AROUND).map(move |k| (i, k)));
        foot.open = (inner.map(|(i, k)| (i * side[1] + k) as usize))
            .map(|at| if touches[at] { WHOLE } else { kept(at) })
            .collect();
        foot.reach = foot.spread(ends(&touches));
        let above = |(&y, &on): (&i32, &bool)| {
            if on || y == i32::MAX {
                FAR
            } else {
                (y - AIR).clamp(0, 200) as u8
            }
        };
        foot.roof = foot.spread(over.iter().zip(&touches).map(above).collect());
        let below = |y: &Option<i32>| y.map_or(FAR, |y| (-y - 1).clamp(0, 200) as u8);
        foot.cover = foot.spread(ceilings.iter().map(below).collect());
        Some(foot)
    }

    /// Takes from `stands` each part that stands apart, is low and holds no spot, where a higher
    /// one is left, and lifts `over` past it; `solid` holds each column's blocks from [`BASE`] up.
    fn leave_low(&self, stands: &mut [bool], over: &mut [i32], spots: &[bool], solid: &[u128]) {
        let wide = self.side[1];
        let mut seen = vec![false; stands.len()];
        let (mut low, mut high) = (Vec::new(), false);
        for first in 0..stands.len() {
            if !stands[first] || seen[first] {
                continue;
            }
            seen[first] = true;
            let (mut part, mut next, mut kept) = (vec![first], 0, false);
            while next < part.len() {
                let at = part[next];
                next += 1;
                kept |= spots[at] || solid[at] >> (LOW - 1 - BASE) & 3 == 3;
                // Some hundred blocks a side: the conversions are exact.
                let (i, k) = (at as i32 / wide, at as i32 % wide);
                for (ni, nk) in
                    (i - 1..=i + 1).flat_map(|ni| (k - 1..=k + 1).map(move |nk| (ni, nk)))
                {
                    let inside = (0..self.side[0]).contains(&ni) && (0..wide).contains(&nk);
                    let beside = (ni * wide + nk).max(0) as usize;
                    if inside && stands[beside] && !seen[beside] {
                        seen[beside] = true;
                        part.push(beside);
                    }
                }
            }
            if kept {
                high = true;
            } else {
                low.extend(part);
            }
        }
        if high {
            for at in low {
                stands[at] = false;
                let left = solid[at] >> (LOW - BASE);
                // Under 128: the conversion is exact.
                over[at] = if left == 0 {
                    i32::MAX
                } else {
                    LOW + left.trailing_zeros() as i32
                };
            }
        }
    }

    /// `touches` with its small gaps and its courts closed.
    fn whole(&self, touches: Vec<bool>) -> Vec<bool> {
        let near = self.spread(touches.iter().map(|&on| if on { 0 } else { FAR }).collect());
        let away = self.spread(
            near.iter()
                .map(|&far| if far > CLOSES { 0 } else { FAR })
                .collect(),
        );
        let mut whole: Vec<bool> = touches
            .iter()
            .zip(&away)
            .map(|(&on, &far)| on || far > CLOSES)
            .collect();
        // From the box's corner around: what is not come to lies in a court.
        let mut open = vec![false; whole.len()];
        let mut queue = VecDeque::from([0usize]);
        open[0] = true;
        while let Some(at) = queue.pop_front() {
            for next in self.beside(at).into_iter().flatten() {
                if !open[next] && !whole[next] {
                    open[next] = true;
                    queue.push_back(next);
                }
            }
        }
        whole
            .iter_mut()
            .zip(open)
            .for_each(|(on, open)| *on = !open);
        whole
    }

    /// The columns along x and z beside `at`.
    fn beside(&self, at: usize) -> [Option<usize>; 4] {
        let wide = self.side[1] as usize;
        let (i, k) = (at / wide, at % wide);
        [
            (i > 0).then(|| at - wide),
            (i + 1 < self.side[0] as usize).then(|| at + wide),
            (k > 0).then(|| at - 1),
            (k + 1 < wide).then(|| at + 1),
        ]
    }

    /// The highest of `rooms` within [`WALLS`] blocks of each column along x and z.
    fn widened(&self, rooms: &[i32]) -> Vec<i32> {
        let (wide, walls) = (self.side[1] as usize, WALLS as usize);
        let mut along = vec![i32::MIN; rooms.len()];
        for (row, own) in along.chunks_mut(wide).zip(rooms.chunks(wide)) {
            for (k, highest) in row.iter_mut().enumerate() {
                let near = &own[k.saturating_sub(walls)..(k + walls + 1).min(wide)];
                *highest = near.iter().copied().fold(i32::MIN, i32::max);
            }
        }
        let long = self.side[0] as usize;
        let mut highest = vec![i32::MIN; rooms.len()];
        for (i, row) in highest.chunks_mut(wide).enumerate() {
            for near in i.saturating_sub(walls)..(i + walls + 1).min(long) {
                for (own, &other) in row.iter_mut().zip(&along[near * wide..(near + 1) * wide]) {
                    *own = (*own).max(other);
                }
            }
        }
        highest
    }

    /// Each column's least value of `from` anywhere, more by one a block, diagonals as one.
    fn spread(&self, from: Vec<u8>) -> Vec<u8> {
        let (long, wide) = (self.side[0] as usize, self.side[1] as usize);
        let mut found = from;
        // A row takes what the one before it holds beside each column, then each column what the
        // one before it holds: down the rows and along them, then back.
        let beside = |row: &mut [u8], near: &[u8]| {
            let last = wide - 1;
            for (at, k) in [(0, 1.min(last)), (last, last.saturating_sub(1))] {
                row[at] = row[at].min(near[at].min(near[k]).saturating_add(1));
            }
            for (own, near) in row[1..].iter_mut().zip(near.windows(3)) {
                *own = (*own).min(near[0].min(near[1]).min(near[2]).saturating_add(1));
            }
        };
        for i in 0..long {
            let (before, rest) = found.split_at_mut(i * wide);
            let row = &mut rest[..wide];
            if i > 0 {
                beside(row, &before[(i - 1) * wide..]);
            }
            let mut least = FAR;
            for own in row {
                least = (*own).min(least.saturating_add(1));
                *own = least;
            }
        }
        for i in (0..long).rev() {
            let (rest, after) = found.split_at_mut((i + 1) * wide);
            let row = &mut rest[i * wide..];
            if i + 1 < long {
                beside(row, &after[..wide]);
            }
            let mut least = FAR;
            for own in row.iter_mut().rev() {
                least = (*own).min(least.saturating_add(1));
                *own = least;
            }
        }
        found
    }

    fn at(&self, x: i32, z: i32) -> Option<usize> {
        let (i, k) = (x - self.low[0], z - self.low[1]);
        let inside = (0..self.side[0]).contains(&i) && (0..self.side[1]).contains(&k);
        inside.then(|| (i * self.side[1] + k) as usize)
    }

    /// The blocks from the column `(x, z)`, from the plug, to the nearest that touches the ground;
    /// `None` far from all.
    pub(crate) fn reach(&self, x: i32, z: i32) -> Option<i32> {
        self.at(x, z)
            .and_then(|at| self.reach.get(at).copied())
            .filter(|&far| far < FAR)
            .map(i32::from)
    }

    /// How high over the floor the ground may stand there; `None` where nothing hangs near.
    pub(crate) fn roof(&self, x: i32, z: i32) -> Option<i32> {
        self.at(x, z)
            .and_then(|at| self.roof.get(at).copied())
            .filter(|&high| high < FAR)
            .map(i32::from)
    }

    /// How deep under the floor the ground may lie there; `None` where nothing is buried near.
    pub(crate) fn cover(&self, x: i32, z: i32) -> Option<i32> {
        self.at(x, z)
            .and_then(|at| self.cover.get(at).copied())
            .filter(|&deep| deep < FAR)
            .map(i32::from)
    }

    /// How high from the floor the nearest open pit at its side has its own, more by one a block
    /// beside it; `None` where none gapes.
    pub(crate) fn pit(&self, x: i32, z: i32) -> Option<i32> {
        self.at(x, z)
            .and_then(|at| self.pit.get(at).copied())
            .filter(|&high| high < FAR)
            .map(|high| i32::from(high) - DEEP)
    }

    /// How deep under the floor rock hangs there around what lies under it; `None` away from it.
    pub(crate) fn root(&self, x: i32, z: i32) -> Option<i32> {
        let left = self
            .at(x, z)
            .and_then(|at| Some(FAR - self.root.get(at)?))
            .filter(|&left| left > 0)?;
        Some(2 * i32::from(left))
    }

    /// Where the land takes the kit's place: the kit's cells there from the plug up to the first
    /// height and from the second on are kept, the others left out.
    pub(crate) fn open(&self, x: i32, z: i32) -> Option<[i32; 2]> {
        let (i, k) = (x - self.low[0] - self.margin, z - self.low[1] - self.margin);
        let [long, wide] = self.side.map(|side| side - 2 * self.margin);
        let inside = (0..long).contains(&i) && (0..wide).contains(&k);
        // Some thousand columns: the conversion is exact.
        let kept = inside
            .then(|| self.open.get((i * wide + k) as usize).copied())
            .flatten()
            .filter(|&kept| kept != WHOLE)?;
        let [under, over] = kept;
        Some([
            if under == 0 {
                -1_000
            } else {
                i32::from(under) - UNDER
            },
            if over == FAR { 1_000 } else { i32::from(over) },
        ])
    }

    /// The columns `out` blocks from what touches the ground, about every `step`th.
    pub(crate) fn ring(&self, out: i32, step: i32) -> Vec<[i32; 2]> {
        let on = |at: &usize| i32::from(self.reach[*at]) == out;
        (0..self.reach.len())
            .filter(on)
            .map(|at| {
                let wide = self.side[1] as usize;
                [
                    self.low[0] + (at / wide) as i32,
                    self.low[1] + (at % wide) as i32,
                ]
            })
            .filter(|[x, z]| (x + z).rem_euclid(step) == 0)
            .collect()
    }
}
