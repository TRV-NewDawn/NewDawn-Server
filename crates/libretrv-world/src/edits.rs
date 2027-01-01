//! An instance's block edits: held in memory, written to libretrv-store in batches.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};

use libretrv_store::{AccountId, Store, WorldId};
use tracing::{debug, info, warn};

use crate::block::{Block, BlockCatalog};
use crate::error::WorldError;
use crate::geom::{BlockPos, ChunkPos, STORAGE_CELL, local_of_index};
use crate::guard::{BlockPermit, EditTarget};
use crate::provisional;
use crate::voxels;

/// When unsaved edits are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlushPolicy {
    /// Longest time an edit stays unsaved, give or take one timer period.
    pub delay: Duration,
    /// Number of unsaved cells that triggers a write at the next timer tick.
    pub max_dirty_cells: usize,
}

impl Default for FlushPolicy {
    fn default() -> Self {
        Self {
            delay: provisional::FLUSH_DELAY,
            max_dirty_cells: provisional::FLUSH_MAX_DIRTY_CELLS,
        }
    }
}

/// What loading found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LoadStats {
    pub(crate) rows: usize,
    pub(crate) edits: usize,
    pub(crate) unresolved: usize,
    pub(crate) regridded: usize,
}

#[derive(Debug, Default)]
pub(crate) struct EditLayer {
    cells: HashMap<ChunkPos, BTreeMap<u32, Block>>,
    /// The map cell's whole data word of edited blocks whose cell carries one other than their
    /// material's (a block's rotation, a pressed block's value), stored with them
    /// ([`voxels::encode_with_words`]).
    words: HashMap<ChunkPos, BTreeMap<u32, u32>>,
    dirty: BTreeSet<ChunkPos>,
    /// The players who edited the unsaved cells.
    editors: BTreeMap<ChunkPos, BTreeSet<AccountId>>,
    /// When `flush_due` first saw unsaved cells.
    dirty_seen: Option<Instant>,
    len: usize,
}

impl EditLayer {
    /// Reads every persisted edit of `world`, oldest row first.
    pub(crate) fn load(
        store: &mut Store,
        world: WorldId,
        blocks: &BlockCatalog,
    ) -> Result<(Self, LoadStats), WorldError> {
        let mut rows = store.chunk_edits().load_all(world)?;
        rows.sort_by_key(|row| (row.updated_at, row.rev));
        let mut layer = Self::default();
        let mut stats = LoadStats {
            rows: rows.len(),
            ..LoadStats::default()
        };
        for row in rows {
            let cell = [row.cx, row.cy, row.cz];
            let corrupt = |source| WorldError::CorruptChunkEdits {
                world,
                cell,
                source,
            };
            let content = voxels::decode(&row.edit_blob, blocks).map_err(corrupt)?;
            stats.unresolved += content.unresolved;
            let regrid = content.dims != STORAGE_CELL.size();
            let origin =
                [0, 1, 2].map(|axis| i64::from(cell[axis]) * i64::from(content.dims[axis]));
            for (index, block) in content.voxels {
                let pos = local_of_index(index, content.dims).and_then(|local| {
                    BlockPos::from_i64(
                        origin[0] + i64::from(local[0]),
                        origin[1] + i64::from(local[1]),
                        origin[2] + i64::from(local[2]),
                    )
                });
                let Some(pos) = pos else {
                    return Err(WorldError::EditCellOutOfRange { world, cell });
                };
                let target = layer.insert(pos, block);
                if regrid {
                    layer.dirty.insert(target);
                    stats.regridded += 1;
                }
            }
            for (index, word) in content.words {
                let pos = local_of_index(index, content.dims).and_then(|local| {
                    BlockPos::from_i64(
                        origin[0] + i64::from(local[0]),
                        origin[1] + i64::from(local[1]),
                        origin[2] + i64::from(local[2]),
                    )
                });
                if let Some(pos) = pos {
                    layer.put_word(pos, word);
                }
            }
        }
        stats.edits = layer.len;
        if stats.unresolved > 0 {
            warn!(
                world = %world,
                unresolved = stats.unresolved,
                "stored edits name blocks missing from the current palette; those positions show the generated terrain"
            );
        }
        if stats.regridded > 0 {
            info!(world = %world, edits = stats.regridded, "stored edits use another cell size; they are rewritten at the next flush");
        }
        Ok((layer, stats))
    }

    /// Leaves out of memory every edit where `aside` holds, by whole storage cells; the store keeps
    /// them. Returns how many.
    pub(crate) fn set_aside(&mut self, aside: impl Fn(BlockPos) -> bool) -> usize {
        let hidden = |cell: &ChunkPos| STORAGE_CELL.position(*cell, 0).is_some_and(&aside);
        let gone: Vec<ChunkPos> = self.cells.keys().copied().filter(hidden).collect();
        let mut left_out = 0;
        for cell in gone {
            left_out += self.cells.remove(&cell).map_or(0, |edits| edits.len());
            self.words.remove(&cell);
            self.dirty.remove(&cell);
        }
        self.len -= left_out;
        left_out
    }

    /// Records `block` at `pos`, the word of the block it replaces gone; returns its storage
    /// cell.
    fn insert(&mut self, pos: BlockPos, block: Block) -> ChunkPos {
        let (cell, index) = STORAGE_CELL.locate(pos);
        let previous = self.cells.entry(cell).or_default().insert(index, block);
        if previous.is_none() {
            self.len += 1;
        }
        self.take_word(cell, index);
        cell
    }

    /// Keeps `word` as the data word of the solid edit at `pos`, as loading does.
    fn put_word(&mut self, pos: BlockPos, word: u32) {
        let (cell, index) = STORAGE_CELL.locate(pos);
        self.words.entry(cell).or_default().insert(index, word);
    }

    fn take_word(&mut self, cell: ChunkPos, index: u32) {
        if let Some(words) = self.words.get_mut(&cell) {
            words.remove(&index);
            if words.is_empty() {
                self.words.remove(&cell);
            }
        }
    }

    /// The data word the edit at `pos` carries, if it carries its own.
    pub(crate) fn word(&self, pos: BlockPos) -> Option<u32> {
        let (cell, index) = STORAGE_CELL.locate(pos);
        self.words.get(&cell)?.get(&index).copied()
    }

    /// Sets the data word of the solid edit at `pos` to `word`, or back to its material's with
    /// `None`, and marks its cell unsaved. Returns false (and changes nothing) where no solid
    /// edit stands.
    pub(crate) fn set_word(&mut self, pos: BlockPos, word: Option<u32>) -> bool {
        if self.get(pos).is_none_or(Block::is_air) {
            return false;
        }
        let (cell, index) = STORAGE_CELL.locate(pos);
        match word {
            Some(word) => self.put_word(pos, word),
            None => self.take_word(cell, index),
        }
        self.dirty.insert(cell);
        true
    }

    /// The edited block at `pos`, if any.
    pub(crate) fn get(&self, pos: BlockPos) -> Option<Block> {
        let (cell, index) = STORAGE_CELL.locate(pos);
        self.cells.get(&cell)?.get(&index).copied()
    }

    /// Whether an edit may stand in the map column at `origin`: whether a storage cell over it
    /// holds some.
    pub(crate) fn near_column(&self, [x, z]: [i32; 2]) -> bool {
        let layers = (0..crate::COLUMN_HEIGHT).step_by(STORAGE_CELL.size()[1] as usize);
        let mut cells = layers.map(|y| STORAGE_CELL.chunk_of(BlockPos::new(x, y, z)));
        !self.cells.is_empty() && cells.any(|cell| self.cells.contains_key(&cell))
    }

    /// Records an authorised world edit. Returns false (and changes nothing) for a permit aimed at
    /// a cornerstone.
    pub(crate) fn apply(&mut self, permit: &BlockPermit, block: Block) -> bool {
        if permit.target() != EditTarget::World {
            return false;
        }
        let cell = self.insert(permit.pos(), block);
        self.dirty.insert(cell);
        true
    }

    /// Leaves air at `pos`, in place of the edit that stands there.
    pub(crate) fn hollow(&mut self, pos: BlockPos) {
        let cell = self.insert(pos, Block::Air);
        self.dirty.insert(cell);
    }

    /// Takes the edit at `pos` away, so the generated terrain shows there again, and marks its
    /// cell unsaved: the next flush writes the cell without it. No permit is needed, as for an
    /// admin reset (module `guard`). Returns whether there was an edit.
    pub(crate) fn remove(&mut self, pos: BlockPos) -> bool {
        let (cell, index) = STORAGE_CELL.locate(pos);
        let Some(edits) = self.cells.get_mut(&cell) else {
            return false;
        };
        if edits.remove(&index).is_none() {
            return false;
        }
        self.len -= 1;
        self.take_word(cell, index);
        self.dirty.insert(cell);
        true
    }

    /// Every edited position inside the map column at `origin` (its minimum corner): x and z
    /// within [`crate::COLUMN_EDGE`] blocks of it, y from 0 to the column's top.
    pub(crate) fn positions_in_column(&self, origin: [i32; 2]) -> Vec<BlockPos> {
        let [sx, sy, sz] = STORAGE_CELL.size().map(i64::from);
        let edge = i64::from(crate::COLUMN_EDGE);
        let (ox, oz) = (i64::from(origin[0]), i64::from(origin[1]));
        let cells = |low: i64, size: i64| low.div_euclid(size)..=(low + edge - 1).div_euclid(size);
        let layers = 0..=(i64::from(crate::COLUMN_HEIGHT) - 1).div_euclid(sy);
        let mut positions = Vec::new();
        for cx in cells(ox, sx) {
            for cz in cells(oz, sz) {
                for cy in layers.clone() {
                    let (Ok(x), Ok(y), Ok(z)) =
                        (i32::try_from(cx), i32::try_from(cy), i32::try_from(cz))
                    else {
                        continue;
                    };
                    let cell = ChunkPos { x, y, z };
                    let Some(edits) = self.cells.get(&cell) else {
                        continue;
                    };
                    positions.extend(
                        edits
                            .keys()
                            .filter_map(|&index| STORAGE_CELL.position(cell, index))
                            .filter(|pos| {
                                let [x, y, z] = pos.to_i64();
                                (0..edge).contains(&(x - ox))
                                    && (0..edge).contains(&(z - oz))
                                    && (0..i64::from(crate::COLUMN_HEIGHT)).contains(&y)
                            }),
                    );
                }
            }
        }
        positions
    }

    /// Every edited position, sorted.
    pub(crate) fn positions(&self) -> Vec<BlockPos> {
        let mut positions = Vec::with_capacity(self.len);
        for (&cell, edits) in &self.cells {
            positions.extend(
                edits
                    .keys()
                    .filter_map(|&index| STORAGE_CELL.position(cell, index)),
            );
        }
        positions.sort_unstable();
        positions
    }

    /// Drops every edit, saved or not (after the store discarded them).
    pub(crate) fn clear(&mut self) {
        self.cells.clear();
        self.words.clear();
        self.dirty.clear();
        self.editors.clear();
        self.dirty_seen = None;
        self.len = 0;
    }

    /// Number of edited positions.
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// Number of cells with unsaved edits.
    pub(crate) fn dirty_cells(&self) -> usize {
        self.dirty.len()
    }

    /// Notes that `account` made an edit at `pos`: its items are written with the cell's.
    pub(crate) fn note_editor(&mut self, pos: BlockPos, account: AccountId) {
        let (cell, _) = STORAGE_CELL.locate(pos);
        if self.dirty.contains(&cell) {
            self.editors.entry(cell).or_default().insert(account);
        }
    }

    /// The unsaved cells players edited, each with who did.
    pub(crate) fn editors(&self) -> &BTreeMap<ChunkPos, BTreeSet<AccountId>> {
        &self.editors
    }

    /// Forgets who made the unsaved edits: their world is gone from the store.
    pub(crate) fn forget_editors(&mut self) {
        self.editors.clear();
    }

    /// The unsaved `cell` as the store keeps it; `None` with nothing of it unsaved.
    pub(crate) fn unsaved_blob(
        &self,
        cell: ChunkPos,
        blocks: &BlockCatalog,
    ) -> Result<Option<Vec<u8>>, WorldError> {
        if !self.dirty.contains(&cell) {
            return Ok(None);
        }
        let (empty, no_words) = (BTreeMap::new(), BTreeMap::new());
        let edits = self.cells.get(&cell).unwrap_or(&empty);
        let words = self.words.get(&cell).unwrap_or(&no_words);
        let blob = voxels::encode_with_words(STORAGE_CELL.size(), edits, words, blocks);
        blob.map(Some).map_err(WorldError::Encode)
    }

    /// Records that the store holds `cell` as it is.
    pub(crate) fn mark_written(&mut self, cell: ChunkPos) {
        self.dirty.remove(&cell);
        self.editors.remove(&cell);
        if self.dirty.is_empty() {
            self.dirty_seen = None;
        }
    }

    /// Writes every unsaved cell but `waiting`, in one transaction. Returns the number written; on
    /// error none is, and every one stays unsaved.
    pub(crate) fn flush(
        &mut self,
        store: &mut Store,
        world: WorldId,
        blocks: &BlockCatalog,
        waiting: &BTreeSet<ChunkPos>,
    ) -> Result<usize, WorldError> {
        let mut blobs = Vec::new();
        for &cell in &self.dirty {
            if !waiting.contains(&cell)
                && let Some(blob) = self.unsaved_blob(cell, blocks)?
            {
                blobs.push((cell, blob));
            }
        }
        let rows = blobs
            .iter()
            .map(|(c, blob)| (c.x, c.y, c.z, blob.as_slice()));
        store.chunk_edits().upsert_all(world, rows)?;
        for (cell, _) in &blobs {
            self.mark_written(*cell);
        }
        if !blobs.is_empty() {
            debug!(world = %world, cells = blobs.len(), "block edits written");
        }
        Ok(blobs.len())
    }

    /// Whether the policy says that it is time to write the unsaved cells (see the module notes).
    pub(crate) fn is_due(&mut self, policy: &FlushPolicy, now: Instant) -> bool {
        if self.dirty.is_empty() {
            self.dirty_seen = None;
            return false;
        }
        let seen = *self.dirty_seen.get_or_insert(now);
        self.dirty.len() >= policy.max_dirty_cells
            || now.saturating_duration_since(seen) >= policy.delay
    }
}
