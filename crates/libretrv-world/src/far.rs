//! Far land: an outline of the map columns past a player's draw distance, for clients that ask for it. Of each 2 by 2
//! blocks it holds the block most of them show from above, how high it is and what lies under it, some 250 bytes a map
//! column in place of kilobytes; the first clients asked for less ([`Detail::Coarse`]). The ground threads make it behind the columns of the
//! streams ([`Need::Far`](crate::ground_pool::Need)), and ahead of anyone's asking around a world's spawn.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, OnceLock};

use libretrv_content::kiwi::{self, Cell};

use crate::block_kinds::{collides, liquid};
use crate::columns::{COLUMN_EDGE, ColumnData, ColumnTerrain};
use crate::stream::stream_offsets;

/// How far a client may ask to see, in blocks.
pub const FAR_RANGE: std::ops::RangeInclusive<u32> = 192..=2048;

/// How far a client sees that takes one detail for all of it.
const UNLEVELLED: u32 = 1024;

/// The fixed levels of [`Show::Levels`]: out to how many blocks each goes, the nearest first.
const LEVELS: [(u32, Detail); 3] = [
    (512, Detail::Fine),
    (1024, Detail::Wide),
    (2048, Detail::Widest),
];

/// The outlines made and sent at once.
pub const FAR_BATCH: usize = 320;

/// How far a player goes before the nearest outlines are looked for anew, in blocks.
const RECENTRE: u32 = 64;

/// The most outlines a world keeps; past it they are made again when asked for. A whole adventure world would have
/// some 690,000, most of them of some 50 bytes.
const KEPT: usize = 1_000_000;

const EDGE: usize = kiwi::CHUNK_EDGE;
/// How finely an outline shows its column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Detail {
    /// The highest block of each 4 by 4: version 1 of the request.
    Coarse,
    /// The runs of blocks of each 2 by 2: version 2, and the nearest level of version 3.
    #[default]
    Fine,
    /// The runs of each 4 by 4.
    Wide,
    /// The runs of each 8 by 8.
    Widest,
}

impl Detail {
    /// How many blocks a sample is wide.
    pub fn edge(self) -> usize {
        match self {
            Self::Fine => 2,
            Self::Coarse | Self::Wide => 4,
            Self::Widest => 8,
        }
    }
}

/// What detail a client takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Show {
    /// One for all it sees.
    One(Detail),
    /// That of the fixed levels: version 3. A column comes again when the player comes into a finer one.
    Levels,
}

impl Default for Show {
    fn default() -> Self {
        Self::One(Detail::default())
    }
}

impl Show {
    /// The detail of a column at `offset` columns from the player.
    pub(crate) fn at(self, offset: [i32; 2]) -> Detail {
        let Self::One(detail) = self else {
            let away = offset.iter().map(|&v| i64::from(v).pow(2)).sum::<i64>();
            let within = |&&(blocks, _): &&(u32, Detail)| {
                let reach = i64::from(blocks) / i64::from(COLUMN_EDGE);
                away <= reach * reach
            };
            let level = LEVELS.iter().find(within);
            return level.map_or(Detail::Widest, |&(_, detail)| detail);
        };
        detail
    }
}

/// The most runs of a sample, and how much open air parts two.
const RUNS: usize = 3;
const GAP: usize = 2;

/// The blocks that stop a player without filling their cell: signs, objects, rails, traps, gates.
const PARTIAL: [u16; 20] = [
    4, 7, 57, 58, 60, 61, 77, 78, 89, 93, 109, 120, 121, 122, 152, 153, 155, 157, 175, 177,
];

fn fills(kind: u16) -> bool {
    liquid(kind) || (collides(kind) && !PARTIAL.contains(&kind))
}

/// The leaves of trees, which hang over open ground.
const LEAVES: u16 = 30;

const COLUMN_CELLS: usize = kiwi::COLUMN_HEIGHT * EDGE * EDGE;
const LAYER: usize = EDGE * EDGE;

/// Blocks on top of each other: the highest, its kind and data, and the lowest, 0 for all the way down.
type Run = (u8, (u16, u32), u8);

/// Which cells of a column are air outside, a cell being `None` where nothing fills it: under the sky, right under
/// leaves, or next to such air in the column. Light would tell it better but needs the columns around.
fn outside(cells: &[Option<(u16, u32)>]) -> Vec<bool> {
    let mut out = vec![false; COLUMN_CELLS];
    let mut next = Vec::new();
    for at in (0..COLUMN_CELLS).rev().filter(|&at| cells[at].is_none()) {
        let above = at + LAYER;
        let leaves = |cell: &Option<(u16, u32)>| cell.is_some_and(|(kind, _)| kind == LEAVES);
        if above >= COLUMN_CELLS || out[above] || cells.get(above).is_some_and(leaves) {
            out[at] = true;
            next.push(at);
        }
    }
    while let Some(at) = next.pop() {
        let (x, z) = (at % EDGE, at / EDGE % EDGE);
        let beside = [
            (x > 0).then(|| at - 1),
            (x + 1 < EDGE).then(|| at + 1),
            (z > 0).then(|| at - EDGE),
            (z + 1 < EDGE).then(|| at + EDGE),
            at.checked_sub(LAYER),
            Some(at + LAYER).filter(|&up| up < COLUMN_CELLS),
        ];
        for at in beside.into_iter().flatten() {
            if cells[at].is_none() && !out[at] {
                out[at] = true;
                next.push(at);
            }
        }
    }
    out
}

/// The runs at `place` of a layer, from the top; an empty one ends them where nothing is below.
fn runs(cells: &[Option<(u16, u32)>], outside: &[bool], place: usize) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let mut lowest = None;
    let mut gap = 0;
    for y in (0..kiwi::COLUMN_HEIGHT).rev() {
        let at = y * LAYER + place;
        // Heights are below 256: the conversions are exact.
        if let Some(block) = cells[at] {
            if lowest.is_none() || gap >= GAP {
                if let (Some(low), Some(above)) = (lowest, runs.last_mut()) {
                    above.2 = low;
                }
                runs.push((y as u8, block, 0));
                if runs.len() == RUNS {
                    return runs;
                }
            }
            (lowest, gap) = (Some(y as u8), 0);
        } else if outside[at] {
            gap += 1;
        }
    }
    if let (Some(low), Some(last)) = (lowest, runs.last_mut())
        && gap >= GAP
    {
        last.2 = low;
        runs.push((0, (0, 0), 0));
    }
    runs
}

/// The outline of the column at `origin`, `column` (flat ground's is one for all) with the cells `edits` (sorted by
/// index) over it. All little-endian: i32 x and z; u8 twice, the means of the two tint fields of the chunk with the
/// surface, 255 for 1; u8 red, green and blue, that chunk's colour; u8 n and n times u16 kind and u32 data; then 64
/// samples, z before x, each up to three runs of blocks from the top: u8 height, u8 the place among the n, u8 the
/// height of the lowest block, 0 when the run goes on down and is the last. Nothing at all is 0, 0, 0, also below a
/// run. [`Detail::Wide`] has 16 such samples and [`Detail::Widest`] 4. [`Detail::Coarse`] has 16 samples, each u8 the mean height and u8 the place. A column without any block ends
/// after n = 0.
pub(crate) fn outline(
    origin: [i32; 2],
    column: &ColumnData,
    edits: &[(u32, Cell)],
    detail: Detail,
) -> Vec<u8> {
    let fine = detail != Detail::Coarse;
    let edge = detail.edge();
    let along = EDGE / edge;
    let shown = |cell: Cell| fills(cell.kind).then_some((cell.kind, cell.data));
    let mut cells = column.map_chunks(0..kiwi::COLUMN_HEIGHT / EDGE, shown);
    for &(at, cell) in edits {
        if let Some(there) = cells.get_mut(at as usize) {
            *there = shown(cell);
        }
    }
    let outside = if fine {
        outside(&cells)
    } else {
        vec![false; COLUMN_CELLS]
    };
    let mut kinds: Vec<(u16, u32)> = Vec::new();
    let mut samples = Vec::with_capacity(64 * 4);
    let mut heights = Vec::new();
    for i in 0..along * along {
        let (x, z) = (i % along * edge, i / along * edge);
        let places = (0..edge * edge).map(|k| (z + k / edge) * EDGE + x + k % edge);
        let tops: Vec<Vec<Run>> = (places.map(|place| runs(&cells, &outside, place)))
            .filter(|runs| !runs.is_empty())
            .collect();
        let alike = |a: &Vec<Run>| tops.iter().filter(|b| a[0].1 == b[0].1).count();
        // The first of those alike.
        let Some(most) = tops.iter().rev().max_by_key(|runs| alike(runs)) else {
            samples.extend(vec![0; if fine { 3 } else { 2 }]);
            continue;
        };
        let mut same: Vec<&Vec<Run>> = tops.iter().filter(|runs| runs[0].1 == most[0].1).collect();
        same.sort_by_key(|runs| runs[0].0);
        let middle = same[same.len() / 2];
        let sum: usize = same.iter().map(|runs| usize::from(runs[0].0)).sum();
        let mean = (sum + same.len() / 2) / same.len();
        heights.push(if fine { usize::from(middle[0].0) } else { mean });
        for &(height, block, low) in middle {
            if (height, block, low) == (0, (0, 0), 0) {
                samples.extend([0; 3]);
                continue;
            }
            let place = kinds.iter().position(|kind| *kind == block);
            let place = place.unwrap_or_else(|| {
                kinds.push(block);
                kinds.len() - 1
            });
            // There are 192 kinds at most.
            if fine {
                samples.extend([height, place as u8, low]);
            } else {
                samples.extend([mean as u8, place as u8]);
            }
        }
    }
    let surface = heights.iter().sum::<usize>() / heights.len().max(1) / EDGE;
    let floats = column.chunk_floats(surface).unwrap_or_default();
    let tint = |field: &[f32]| (field.iter().sum::<f32>() / 8.0 * 255.0).round() as u8;
    let [red, green, blue, _] = column.chunk_colour(surface).to_be_bytes();

    let mut out = Vec::with_capacity(14 + kinds.len() * 6 + samples.len());
    let [x, z] = origin;
    out.extend(x.to_le_bytes());
    out.extend(z.to_le_bytes());
    out.extend([tint(&floats[..8]), tint(&floats[8..]), red, green, blue]);
    out.push(kinds.len() as u8);
    for (kind, data) in &kinds {
        out.extend(kind.to_le_bytes());
        out.extend(data.to_le_bytes());
    }
    if !kinds.is_empty() {
        out.extend(samples);
    }
    out
}

/// The column at an origin in some detail.
pub(crate) type Shown = ([i32; 2], Detail);

/// The outlines a terrain keeps, each with a hash of the edits in it; an empty one could not be made.
#[derive(Default)]
pub(crate) struct Outlines {
    pub(crate) made: HashMap<Shown, (u64, Arc<[u8]>)>,
    pub(crate) making: HashSet<Shown>,
}

impl Outlines {
    pub(crate) fn keep(&mut self, origin: Shown, edits: u64, outline: Arc<[u8]>) {
        self.making.remove(&origin);
        if self.made.len() >= KEPT {
            self.made.clear();
        }
        self.made.insert(origin, (edits, outline));
    }
}

pub(crate) fn hash_of(edits: &[(u32, Cell)]) -> u64 {
    let mut hasher = DefaultHasher::new();
    edits.hash(&mut hasher);
    hasher.finish()
}

/// The columns out to the end of [`FAR_RANGE`], nearest first.
pub(crate) fn offsets() -> &'static [[i32; 2]] {
    static OFFSETS: OnceLock<Vec<[i32; 2]>> = OnceLock::new();
    OFFSETS.get_or_init(|| stream_offsets(*FAR_RANGE.end()))
}

/// Columns to outline, each with the cells built in it.
pub(crate) type Built = Vec<(Shown, Vec<(u32, Cell)>)>;

/// What a player was sent of the far land of the world it is in.
#[derive(Debug, Default)]
pub struct FarView {
    blocks: u32,
    show: Show,
    centre: Option<[i32; 2]>,
    /// The place in [`offsets`] the next batch is looked for from.
    next: usize,
    /// How many blocks wide the samples are that each column was sent in.
    sent: HashMap<[i32; 2], u8>,
    /// All in one detail.
    batch: Vec<[i32; 2]>,
    detail: Detail,
}

impl FarView {
    /// The client sees `blocks` far from now on as `show` says, within [`FAR_RANGE`]; 0 ends it.
    pub fn see(&mut self, blocks: u32, show: Show) {
        let most = match show {
            Show::One(_) => UNLEVELLED,
            Show::Levels => *FAR_RANGE.end(),
        };
        let blocks = match blocks {
            0 => 0,
            far => far.clamp(*FAR_RANGE.start(), most),
        };
        if blocks == 0 {
            // The client forgets it all.
            *self = Self::default();
            return;
        }
        if show != self.show {
            *self = Self {
                show,
                ..Self::default()
            };
        }
        if blocks != self.blocks {
            self.blocks = blocks;
            self.centre = None;
        }
    }

    /// Whether the client asked for far land.
    pub fn is_asked(&self) -> bool {
        self.blocks > 0
    }

    /// How many blocks a sample of the outlines due last is wide, for a client that takes levels.
    pub fn levels(&self) -> Option<usize> {
        (self.show == Show::Levels).then(|| self.detail.edge())
    }

    /// The outlines due, all in one detail, to a player who stands in the column at `here`, once the ground threads made all of a batch.
    /// `wanted` gives the column at an offset from `here`, `None` for one that is not to go; `edits` its built cells.
    pub(crate) fn due(
        &mut self,
        terrain: &ColumnTerrain,
        here: [i32; 2],
        wanted: impl Fn([i32; 2], [i32; 2]) -> Option<[i32; 2]>,
        edits: impl Fn([i32; 2]) -> Vec<(u32, Cell)>,
    ) -> Vec<Arc<[u8]>> {
        if self.blocks == 0 {
            return Vec::new();
        }
        let moved = |centre: [i32; 2]| (0..2).any(|i| centre[i].abs_diff(here[i]) >= RECENTRE);
        if self.centre.is_none_or(moved) {
            (self.centre, self.next) = (Some(here), 0);
        }
        if self.batch.is_empty() {
            let centre = self.centre.unwrap_or(here);
            let reach = i64::from(self.blocks) / i64::from(COLUMN_EDGE);
            while self.batch.len() < FAR_BATCH
                && let Some(&offset) = offsets().get(self.next)
                && offset.iter().map(|&v| i64::from(v).pow(2)).sum::<i64>() <= reach * reach
            {
                let detail = self.show.at(offset);
                if detail != self.detail {
                    if !self.batch.is_empty() {
                        break;
                    }
                    self.detail = detail;
                }
                self.next += 1;
                if let Some(origin) = wanted(centre, offset)
                    && (self.sent.get(&origin))
                        .is_none_or(|&edge| usize::from(edge) > detail.edge())
                {
                    self.batch.push(origin);
                }
            }
            for &origin in &self.batch {
                terrain.make_outline((origin, self.detail), edits(origin));
            }
        }
        if self.batch.is_empty() || terrain.makes_outline(&self.batch, self.detail) {
            return Vec::new();
        }
        let batch = std::mem::take(&mut self.batch);
        let made: Vec<_> = (batch.iter())
            .filter_map(|&origin| terrain.outline((origin, self.detail)))
            .filter(|outline| !outline.is_empty())
            .collect();
        let edge = self.detail.edge() as u8;
        self.sent
            .extend(batch.into_iter().map(|origin| (origin, edge)));
        made
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worldgen::tests::{captured, layered};

    fn cell(kind: u16, data: u32) -> Cell {
        Cell {
            kind,
            data,
            light: 0,
        }
    }

    fn at(x: u32, y: u32, z: u32) -> u32 {
        (y * 16 + z) * 16 + x
    }

    type Runs = Vec<[u8; 3]>;

    /// The kinds of an outline, and the runs of its samples.
    fn parts(outline: &[u8]) -> (Vec<(u16, u32)>, Vec<Runs>) {
        let end = 14 + 6 * usize::from(outline[13]);
        let kinds = outline[14..end].chunks(6).map(|of| {
            (
                u16::from_le_bytes([of[0], of[1]]),
                u32::from_le_bytes([of[2], of[3], of[4], of[5]]),
            )
        });
        let mut samples = vec![Vec::new()];
        for run in outline[end..].chunks(3) {
            samples.last_mut().unwrap().push([run[0], run[1], run[2]]);
            if run[2] == 0 {
                samples.push(Vec::new());
            }
        }
        assert_eq!(
            samples.pop(),
            Some(Vec::new()),
            "the last run ends a sample"
        );
        (kinds.collect(), samples)
    }

    const GRASS: (u16, u32) = (2, 0x0300_0005);

    #[test]
    fn an_outline_shows_the_top_blocks() {
        let column = captured([-32, 48], None, false, |x, y, z| match (x, y, z) {
            // Water, one deep, over the last row of samples.
            (_, 40, 14..) => cell(19, 0),
            (_, 41.., 14..) => cell(0, 0),
            // A plant over a sample.
            (4..6, 41, 0..2) => cell(8, 1),
            _ => layered(40)(x, y, z),
        });
        // Another block two high on half a sample and one more place, and one high on a quarter.
        let mut edits: Vec<(u32, Cell)> = [(8, 0), (9, 0), (8, 1)]
            .into_iter()
            .flat_map(|(x, z)| (41..43).map(move |y| (at(x, y, z), cell(3, 7))))
            .chain([(at(12, 41, 0), cell(3, 7))])
            .collect();
        edits.sort_unstable_by_key(|&(index, _)| index);
        let bytes = outline([-32, 48], &column, &edits, Detail::Fine);
        assert_eq!(bytes[..4], (-32i32).to_le_bytes());
        assert_eq!(bytes[4..8], 48i32.to_le_bytes());
        let (kinds, samples) = parts(&bytes);
        assert_eq!(kinds, [GRASS, (3, 7), (19, 0)]);
        assert_eq!(samples.len(), 64);
        assert_eq!(samples[4], [[42, 1, 0]]);
        let grass = (0..56).filter(|&i| i != 4);
        assert!(grass.clone().all(|i| samples[i] == [[40, 0, 0]]));
        assert!(samples[56..].iter().all(|runs| *runs == [[40, 2, 0]]));
        assert_eq!(bytes.len(), 14 + 3 * 6 + 64 * 3);
    }

    #[test]
    fn a_coarse_outline_shows_the_highest_blocks() {
        let column = captured([0, 0], None, false, |x, y, z| match (x, y, z) {
            // Water over the last row of samples, a crown over a sample, a plant over another.
            (_, 40, 12..) => cell(19, 0),
            (_, 41.., 12..) => cell(0, 0),
            (0..4, 70, 0..4) => cell(30, 9),
            (4..8, 41, 0..4) => cell(8, 1),
            _ => layered(40)(x, y, z),
        });
        // Nine places of a sample, five of them two high and four one.
        let mut edits: Vec<(u32, Cell)> = (0..9)
            .flat_map(|i| (41..43 - i / 5).map(move |y| (at(8 + i % 4, y, i / 4), cell(3, 7))))
            .collect();
        edits.sort_unstable_by_key(|&(index, _)| index);
        let bytes = outline([0, 0], &column, &edits, Detail::Coarse);
        let end = 14 + 4 * 6;
        assert_eq!((bytes[13], bytes.len()), (4, end + 32));
        let samples: Vec<_> = bytes[end..].chunks(2).collect();
        assert_eq!(samples[..4], [[70, 0], [40, 1], [42, 2], [40, 1]]);
        assert!(samples[4..12].iter().all(|of| *of == [40, 1]));
        assert!(samples[12..].iter().all(|of| *of == [40, 3]));
    }

    #[test]
    fn air_outside_parts_the_runs() {
        let ground = |x: usize, y: usize, z: usize| match (x, y, z) {
            // A crown over the whole column, two thick, and its trunk.
            (_, 60..62, _) => cell(30, 9),
            (0..2, 39..60, 0..2) => cell(3, 1),
            // A cave without a mouth, and a gap one high.
            (4..6, 20..30, 4..6) => cell(0, 0),
            (8..10, 39, 0..2) => cell(0, 0),
            (8..10, 40, 0..2) => cell(3, 2),
            // A bridge.
            (_, 50, 8..10) => cell(3, 3),
            _ => layered(38)(x, y, z),
        };
        let bytes = outline(
            [0, 0],
            &captured([0, 0], None, false, ground),
            &[],
            Detail::Fine,
        );
        let (kinds, samples) = parts(&bytes);
        let place = |kind| kinds.iter().position(|of| *of == kind).unwrap() as u8;
        let (leaves, grass) = (place((30, 9)), place(GRASS));
        assert_eq!(samples[0], [[61, leaves, 0]], "the trunk goes down");
        assert_eq!(samples[1], [[61, leaves, 60], [38, grass, 0]]);
        assert_eq!(samples[2 * 8 + 2], samples[1], "the cave does not show");
        assert_eq!(samples[4], [[61, leaves, 60], [40, place((3, 2)), 0]]);
        let bridge = [[61, leaves, 60], [50, place((3, 3)), 50], [38, grass, 0]];
        assert_eq!(samples[4 * 8], bridge);
    }

    #[test]
    fn nothing_is_under_an_island() {
        let island = |x: usize, y: usize, _: usize| match (x, y) {
            (0..2, 90..95) => cell(3, 1),
            _ => cell(0, 0),
        };
        let bytes = outline(
            [0, 0],
            &captured([0, 0], None, false, island),
            &[],
            Detail::Fine,
        );
        let (kinds, samples) = parts(&bytes);
        assert_eq!(kinds, [(3, 1)]);
        assert_eq!(samples[0], [[94, 0, 90], [0, 0, 0]]);
        assert_eq!(samples[1], [[0, 0, 0]]);
    }

    #[test]
    fn a_column_without_ground_has_no_samples() {
        let column = captured([0, 0], None, false, |_, _, _| cell(0, 0));
        assert_eq!(outline([0, 0], &column, &[], Detail::Fine).len(), 14);
    }

    #[test]
    fn wider_outlines_have_fewer_samples() {
        let column = captured([0, 0], None, false, |x, y, z| match (x, y, z) {
            (0..5, 41..44, 0..8) => cell(3, 7),
            _ => layered(40)(x, y, z),
        });
        for (detail, count) in [(Detail::Fine, 64), (Detail::Wide, 16), (Detail::Widest, 4)] {
            let bytes = outline([0, 0], &column, &[], detail);
            let (kinds, samples) = parts(&bytes);
            assert_eq!((kinds.len(), samples.len()), (2, count), "{detail:?}");
            assert_eq!(samples[0][0][0], 43, "{detail:?}");
            assert_eq!(samples[count - 1][0][0], 40, "{detail:?}");
            assert_eq!(bytes.len(), 14 + 2 * 6 + count * 3);
        }
    }

    #[test]
    fn levels_lie_at_fixed_distances() {
        let at = |blocks: i32| Show::Levels.at([0, blocks / 16]);
        assert_eq!([at(0), at(512)], [Detail::Fine; 2]);
        assert_eq!([at(528), at(1024)], [Detail::Wide; 2]);
        assert_eq!([at(1040), at(2048)], [Detail::Widest; 2]);
        assert_eq!(Show::One(Detail::Coarse).at([99, 0]), Detail::Coarse);
    }

    #[test]
    fn a_view_keeps_within_its_range() {
        let fine = Show::One(Detail::Fine);
        let mut view = FarView::default();
        assert!(!view.is_asked());
        view.see(5000, fine);
        assert_eq!(view.blocks, 1024);
        view.see(1, fine);
        assert_eq!(view.blocks, 192);
        view.sent.insert([16, 0], 2);
        view.see(512, fine);
        assert_eq!(view.sent.len(), 1, "another distance goes on");
        view.see(5000, Show::Levels);
        assert!(view.is_asked() && view.sent.is_empty(), "another detail");
        assert_eq!(view.blocks, 2048);
        view.sent.insert([16, 0], 2);
        view.see(0, Show::Levels);
        assert!(!view.is_asked());
        assert!(view.sent.is_empty(), "the client forgets it all");
    }
}
