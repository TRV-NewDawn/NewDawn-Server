//! Far land: an outline of the map columns past a player's draw distance, for clients that ask for it. Of each 4 by 4
//! blocks it holds the block most of them show from above and its height, some 50 bytes a map column in place of
//! kilobytes. The ground threads make it when they have nothing else to do ([`Need::Idle`](crate::ground_pool::Need)).

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, OnceLock};

use libretrv_content::kiwi::{self, Cell};

use crate::block_kinds::{collides, liquid};
use crate::columns::{COLUMN_EDGE, ColumnData, ColumnTerrain};
use crate::stream::stream_offsets;

/// How far a client may ask to see, in blocks.
pub const FAR_RANGE: std::ops::RangeInclusive<u32> = 192..=1024;

/// The outlines made and sent at once.
pub const FAR_BATCH: usize = 32;

/// How far a player goes before the nearest outlines are looked for anew, in blocks.
const RECENTRE: u32 = 64;

/// The most outlines a world keeps; past it they are made again when asked for. Some 10 MB.
const KEPT: usize = 65_536;

const EDGE: usize = kiwi::CHUNK_EDGE;
/// The edge of a sample, and how many there are along a column.
const SAMPLE: usize = 4;

/// The blocks that stop a player without filling their cell: signs, objects, rails, traps, gates.
const PARTIAL: [u16; 20] = [
    4, 7, 57, 58, 60, 61, 77, 78, 89, 93, 109, 120, 121, 122, 152, 153, 155, 157, 175, 177,
];

fn fills(kind: u16) -> bool {
    liquid(kind) || (collides(kind) && !PARTIAL.contains(&kind))
}

/// The outline of the column at `origin`, `column` (flat ground's is one for all) with the cells `edits` (sorted by index) over it. All little-endian: i32 x and z; u8 twice,
/// the means of the two tint fields of the chunk with the surface, 255 for 1; u8 red, green and blue, that chunk's colour; u8 n and
/// n times u16 kind and u32 data; then 16 samples, z before x, of u8 height and u8 the place among the n. A sample
/// without ground is 0 and 0; a column without any ends after n = 0.
pub(crate) fn outline(origin: [i32; 2], column: &ColumnData, edits: &[(u32, Cell)]) -> Vec<u8> {
    let chunks = (0..kiwi::COLUMN_HEIGHT / EDGE).rev();
    let edited = |x: usize, y: usize, z: usize| {
        // Below 65,536.
        let index = ((y * EDGE + z) * EDGE + x) as u32;
        let at = edits.binary_search_by_key(&index, |&(at, _)| at).ok()?;
        edits.get(at).map(|&(_, cell)| cell)
    };
    let mut tops = [[None; EDGE]; EDGE];
    for k in chunks {
        let held = column.has_cells(k);
        if !held
            && !edits
                .iter()
                .any(|&(at, _)| at as usize / kiwi::CHUNK_CELLS == k)
        {
            continue;
        }
        for (z, row) in tops.iter_mut().enumerate() {
            for (x, top) in row.iter_mut().enumerate().filter(|(_, top)| top.is_none()) {
                *top = (k * EDGE..(k + 1) * EDGE).rev().find_map(|y| {
                    let cell = edited(x, y, z).or_else(|| column.cell(x, y, z))?;
                    fills(cell.kind).then_some((cell.kind, cell.data, y))
                });
            }
        }
    }
    let mut kinds: Vec<(u16, u32)> = Vec::new();
    let mut samples = [[0u8; 2]; 16];
    let mut heights = Vec::new();
    for (i, sample) in samples.iter_mut().enumerate() {
        let (sx, sz) = (i % SAMPLE * SAMPLE, i / SAMPLE * SAMPLE);
        let shown: Vec<(u16, u32, usize)> = (tops[sz..sz + SAMPLE].iter())
            .flat_map(|row| &row[sx..sx + SAMPLE])
            .filter_map(|top| *top)
            .collect();
        let same = |a: &(u16, u32, usize), b: &(u16, u32, usize)| (a.0, a.1) == (b.0, b.1);
        let count = |of: &(u16, u32, usize)| shown.iter().filter(|top| same(top, of)).count();
        // The first of those alike.
        let Some(&most) = shown.iter().rev().max_by_key(|top| count(top)) else {
            continue;
        };
        let of: Vec<usize> = (shown.iter().filter(|top| same(top, &most)))
            .map(|top| top.2)
            .collect();
        let height = (of.iter().sum::<usize>() + of.len() / 2) / of.len();
        let block = (most.0, most.1);
        let place = kinds.iter().position(|kind| *kind == block);
        let place = place.unwrap_or_else(|| {
            kinds.push(block);
            kinds.len() - 1
        });
        heights.push(height);
        // A height is below 256 and there are 16 kinds at most: the conversions are exact.
        *sample = [height as u8, place as u8];
    }
    let surface = heights.iter().sum::<usize>() / heights.len().max(1) / EDGE;
    let floats = column.chunk_floats(surface).unwrap_or_default();
    let tint = |field: &[f32]| (field.iter().sum::<f32>() / 8.0 * 255.0).round() as u8;
    let [red, green, blue, _] = column.chunk_colour(surface).to_be_bytes();

    let mut out = Vec::with_capacity(14 + kinds.len() * 6 + 32);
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
        out.extend(samples.as_flattened());
    }
    out
}

/// The outlines a terrain keeps, each with a hash of the edits in it; an empty one could not be made.
#[derive(Default)]
pub(crate) struct Outlines {
    pub(crate) made: HashMap<[i32; 2], (u64, Arc<[u8]>)>,
    pub(crate) making: HashSet<[i32; 2]>,
}

impl Outlines {
    pub(crate) fn keep(&mut self, origin: [i32; 2], edits: u64, outline: Arc<[u8]>) {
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
fn offsets() -> &'static [[i32; 2]] {
    static OFFSETS: OnceLock<Vec<[i32; 2]>> = OnceLock::new();
    OFFSETS.get_or_init(|| stream_offsets(*FAR_RANGE.end()))
}

/// What a player was sent of the far land of the world it is in.
#[derive(Debug, Default)]
pub struct FarView {
    blocks: u32,
    centre: Option<[i32; 2]>,
    /// The place in [`offsets`] the next batch is looked for from.
    next: usize,
    sent: HashSet<[i32; 2]>,
    batch: Vec<[i32; 2]>,
}

impl FarView {
    /// The client sees `blocks` far from now on, within [`FAR_RANGE`]; 0 ends it.
    pub fn see(&mut self, blocks: u32) {
        let blocks = match blocks {
            0 => 0,
            far => far.clamp(*FAR_RANGE.start(), *FAR_RANGE.end()),
        };
        if blocks == 0 {
            // The client forgets it all.
            *self = Self::default();
        } else if blocks != self.blocks {
            self.blocks = blocks;
            self.centre = None;
        }
    }

    /// Whether the client asked for far land.
    pub fn is_asked(&self) -> bool {
        self.blocks > 0
    }

    /// The outlines due to a player who stands in the column at `here`, once the ground threads made all of a batch.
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
                self.next += 1;
                if let Some(origin) = wanted(centre, offset)
                    && !self.sent.contains(&origin)
                {
                    self.batch.push(origin);
                }
            }
            for &origin in &self.batch {
                terrain.make_outline(origin, edits(origin));
            }
        }
        if self.batch.is_empty() || terrain.makes_outline(&self.batch) {
            return Vec::new();
        }
        let batch = std::mem::take(&mut self.batch);
        let made: Vec<_> = (batch.iter())
            .filter_map(|&origin| terrain.outline(origin))
            .filter(|outline| !outline.is_empty())
            .collect();
        self.sent.extend(batch);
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

    /// The kinds and samples of an outline.
    fn parts(outline: &[u8]) -> (Vec<(u16, u32)>, Vec<[u8; 2]>) {
        let end = 14 + 6 * usize::from(outline[13]);
        let kinds = outline[14..end].chunks(6).map(|of| {
            (
                u16::from_le_bytes([of[0], of[1]]),
                u32::from_le_bytes([of[2], of[3], of[4], of[5]]),
            )
        });
        let samples = outline[end..].chunks(2).map(|of| [of[0], of[1]]);
        (kinds.collect(), samples.collect())
    }

    #[test]
    fn an_outline_shows_the_top_blocks() {
        const GRASS: (u16, u32) = (2, 0x0300_0005);
        let column = captured([-32, 48], None, false, |x, y, z| match (x, y, z) {
            // Water, one deep, over the last row of samples.
            (_, 40, 12..) => cell(19, 0),
            (_, 41.., 12..) => cell(0, 0),
            // A tree's crown over a whole sample, a plant over another.
            (0..4, 70, 0..4) => cell(30, 9),
            (4..8, 41, 0..4) => cell(8, 1),
            _ => layered(40)(x, y, z),
        });
        // A hill two high built on half a sample and one more place, and another block on a quarter.
        let mut edits: Vec<(u32, Cell)> = (0..9)
            .flat_map(|i| (41..43).map(move |y| (at(8 + i % 4, y, i / 4), cell(3, 7))))
            .chain((0..4).map(|i| (at(12 + i, 41, 0), cell(3, 7))))
            .collect();
        edits.sort_unstable_by_key(|&(index, _)| index);
        let bytes = outline([-32, 48], &column, &edits);
        assert_eq!(bytes[..4], (-32i32).to_le_bytes());
        assert_eq!(bytes[4..8], 48i32.to_le_bytes());
        let (kinds, samples) = parts(&bytes);
        assert_eq!(kinds, [(30, 9), GRASS, (3, 7), (19, 0)]);
        assert_eq!(samples[..4], [[70, 0], [40, 1], [42, 2], [40, 1]]);
        assert_eq!(samples[4..12], [[40, 1]; 8]);
        assert_eq!(samples[12..], [[40, 3]; 4]);
        assert_eq!(bytes.len(), 14 + 4 * 6 + 32);
    }

    #[test]
    fn a_column_without_ground_has_no_samples() {
        let column = captured([0, 0], None, false, |_, _, _| cell(0, 0));
        assert_eq!(outline([0, 0], &column, &[]).len(), 14);
    }

    #[test]
    fn a_view_keeps_within_its_range() {
        let mut view = FarView::default();
        assert!(!view.is_asked());
        view.see(5000);
        assert_eq!(view.blocks, 1024);
        view.see(1);
        assert_eq!(view.blocks, 192);
        view.sent.insert([16, 0]);
        view.see(512);
        assert_eq!(view.sent.len(), 1, "another distance goes on");
        view.see(0);
        assert!(!view.is_asked());
        assert!(view.sent.is_empty(), "the client forgets it all");
    }
}
