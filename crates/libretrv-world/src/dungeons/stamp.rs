//! The cells of a placed dungeon: while its pieces write them ([`super::PlacedDungeon::cells`]), and
//! as they are kept.

use std::collections::HashMap;

use libretrv_content::kiwi::Cell;

use super::STAMP_KEEPS;

/// A block or a carve's air of a dungeon with its height, in 8 bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Held {
    data: u32,
    /// Its block's kind, [`CARVED`] or, in a stamp, [`EMPTY`].
    kind: u16,
    y: u8,
    /// Its light's low byte, all of it a cell uses.
    light: u8,
}

/// The kind of a carve's air, which no block has.
const CARVED: u16 = u16::MAX;

/// The kind of a slot nothing was written in.
const EMPTY: u16 = u16::MAX - 1;

impl Held {
    /// `cell` at the height `y`, `None` a carve's air; none past the world's height.
    fn of(y: i32, cell: Option<Cell>) -> Option<Self> {
        let y = u8::try_from(y).ok()?;
        Some(match cell {
            Some(cell) => Self {
                data: cell.data,
                kind: cell.kind,
                y,
                light: cell.light as u8,
            },
            None => Self {
                data: 0,
                kind: CARVED,
                y,
                light: 0,
            },
        })
    }

    /// Nothing at the height `y`.
    fn nothing(y: u8) -> Self {
        Self {
            data: 0,
            kind: EMPTY,
            y,
            light: 0,
        }
    }

    /// Its height.
    fn y(&self) -> i32 {
        i32::from(self.y)
    }

    /// What is there: `None` a carve's air.
    fn cell(&self) -> Option<Cell> {
        let cell = Cell {
            kind: self.kind,
            data: self.data,
            light: u16::from(self.light),
        };
        (self.kind != CARVED).then_some(cell)
    }

    /// Whether the same is there as at `other`, whatever their heights.
    fn alike(&self, other: &Self) -> bool {
        (self.data, self.kind, self.light) == (other.data, other.kind, other.light)
    }
}

/// How high a world is.
const HEIGHT: i32 = 256;

/// A block column of a dungeon's cells, a row for each stretch of alike ones: a wall or a room's
/// air takes the 8 bytes of one cell. A row stands from its height up to the next row's, the last
/// one up to the world's top; a row of [`EMPTY`] says that nothing is there.
#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct CellColumn(Vec<Held>);

impl CellColumn {
    /// The column of the rising `cells`, those past the world's height left out.
    pub(super) fn of(cells: impl IntoIterator<Item = (i32, Option<Cell>)>) -> Self {
        Self::rows(cells.into_iter().filter_map(|(y, cell)| Held::of(y, cell)))
    }

    fn rows(cells: impl IntoIterator<Item = Held>) -> Self {
        let mut rows: Vec<Held> = Vec::new();
        // The height past the last cell put in.
        let mut top = 0;
        for cell in cells {
            if !rows.is_empty() && cell.y() > top {
                rows.push(Held::nothing(top as u8));
            }
            if !rows.last().is_some_and(|row| row.alike(&cell)) {
                rows.push(cell);
            }
            top = cell.y() + 1;
        }
        if !rows.is_empty() && top < HEIGHT {
            rows.push(Held::nothing(top as u8));
        }
        rows.shrink_to_fit();
        Self(rows)
    }

    /// Its cells, rising.
    pub(super) fn cells(
        &self,
    ) -> impl DoubleEndedIterator<Item = (i32, Option<Cell>)> + Clone + '_ {
        let rows = &self.0;
        let held = (0..rows.len()).filter(|&index| rows[index].kind != EMPTY);
        held.flat_map(move |index| {
            let (row, next) = (&rows[index], rows.get(index + 1));
            (row.y()..next.map_or(HEIGHT, Held::y)).map(|y| (y, row.cell()))
        })
    }

    /// The cell at the height `y`, if it holds one there.
    pub(super) fn at(&self, y: i32) -> Option<Option<Cell>> {
        let above = self.0.partition_point(|row| row.y() <= y);
        let row = self.0[..above].last().filter(|_| y < HEIGHT)?;
        (row.kind != EMPTY).then(|| row.cell())
    }

    /// Its lowest and its highest cell's heights.
    pub(super) fn span(&self) -> Option<[i32; 2]> {
        let last = self.0.last()?;
        let top = if last.kind == EMPTY { last.y() } else { HEIGHT };
        Some([self.0.first()?.y(), top - 1])
    }

    /// How many rows it keeps, 8 bytes each.
    pub(super) fn kept(&self) -> usize {
        self.0.len()
    }
}

impl std::fmt::Debug for CellColumn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.cells()).finish()
    }
}

/// What a write did ([`Stamp::write`]).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Wrote {
    /// Past the world's height, or a kind no write takes the place of is there.
    Nothing,
    /// Where nothing was written yet.
    Anew,
    /// Over an earlier write.
    Over,
}

/// A stamp's cells in one run of memory, block column by block column, each with a slot for every
/// height something may be written at: a large dungeon writes a million cells or more.
pub(super) struct Stamp {
    low: [i32; 2],
    /// The box's block columns along z.
    depth: usize,
    /// The box's block columns, by x, then z.
    spans: Vec<Span>,
    slots: Vec<Held>,
}

/// A block column of a [`Stamp`].
#[derive(Clone, Copy)]
struct Span {
    /// Its lowest and its highest write, past the world's height too; the lowest over the highest
    /// for none.
    written: [i32; 2],
    /// The heights it has slots for, within the world's ([`NONE_HELD`] without any).
    held: [i32; 2],
    /// Where its slots begin.
    at: usize,
}

impl Span {
    /// How many slots it has, at most the world's height.
    fn len(&self) -> usize {
        (self.held[1] - self.held[0] + 1) as usize
    }
}

/// A range nothing was put in yet.
const NOTHING: [i32; 2] = [i32::MAX, i32::MIN];

/// The heights of a block column without slots.
const NONE_HELD: [i32; 2] = [0, -1];

fn widen(range: &mut [i32; 2], y: i32) {
    *range = [range[0].min(y), range[1].max(y)];
}

impl Stamp {
    /// A stamp over the block columns from `low` to `high`, both inclusive.
    pub(super) fn new(low: [i32; 2], high: [i32; 2]) -> Self {
        // A dungeon's box: a few hundred block columns a side.
        let side = |axis: usize| usize::try_from(high[axis] - low[axis] + 1).unwrap_or(0);
        let span = Span {
            written: NOTHING,
            held: NOTHING,
            at: 0,
        };
        Self {
            low,
            depth: side(1),
            spans: vec![span; side(0) * side(1)],
            slots: Vec::new(),
        }
    }

    fn span(&self, x: i32, z: i32) -> usize {
        // Inside the box: neither is under 0.
        (x - self.low[0]) as usize * self.depth + (z - self.low[1]) as usize
    }

    /// Makes room for a block or a carve to come at `(x, y, z)`.
    pub(super) fn expect(&mut self, [x, y, z]: [i32; 3]) {
        let at = self.span(x, z);
        widen(&mut self.spans[at].written, y);
    }

    /// Makes room for a spot's air to come at `(x, y, z)`, which stretches no column's span.
    pub(super) fn expect_spot(&mut self, [x, y, z]: [i32; 3]) {
        let at = self.span(x, z);
        widen(&mut self.spans[at].held, y);
    }

    /// Lays the slots out, once everything to come was expected.
    pub(super) fn lay(&mut self) {
        let mut at = 0;
        for span in &mut self.spans {
            let low = span.written[0].min(span.held[0]).max(0);
            let high = span.written[1].max(span.held[1]).min(255);
            span.held = if low > high { NONE_HELD } else { [low, high] };
            span.at = at;
            at += span.len();
        }
        // A slot's height is the write's.
        self.slots = vec![Held::nothing(0); at];
    }

    fn slot(&mut self, [x, y, z]: [i32; 3]) -> Option<&mut Held> {
        let span = self.spans[self.span(x, z)];
        let held = (span.held[0]..=span.held[1]).contains(&y);
        // Within the slots: not under 0.
        held.then(|| &mut self.slots[span.at + (y - span.held[0]) as usize])
    }

    /// Writes `cell` (`None` for a carve's air) over whatever an earlier piece wrote at the
    /// position, except a kind of [`STAMP_KEEPS`].
    pub(super) fn write(&mut self, at: [i32; 3], cell: Option<Cell>) -> Wrote {
        let (Some(slot), Some(held)) = (self.slot(at), Held::of(at[1], cell)) else {
            return Wrote::Nothing;
        };
        if STAMP_KEEPS.contains(&slot.kind) {
            return Wrote::Nothing;
        }
        match std::mem::replace(slot, held).kind {
            EMPTY => Wrote::Anew,
            _ => Wrote::Over,
        }
    }

    /// Air at the position where nothing was written.
    pub(super) fn clear(&mut self, at: [i32; 3]) {
        if let (Some(slot), Some(air)) = (self.slot(at), Held::of(at[1], None)) {
            fill(slot, air);
        }
    }

    /// Air at every height nothing was written at between each block column's lowest write and its
    /// highest, up to `top`.
    pub(super) fn fill(&mut self, top: i32) {
        for span in &self.spans {
            let [low, high] = span.written;
            if low >= high {
                continue;
            }
            // Between two writes, so within the slots once within the world's height.
            let (from, to) = ((low + 1).max(0), high.min(top.saturating_add(1)).min(256));
            for y in from..to {
                if let Some(air) = Held::of(y, None) {
                    fill(&mut self.slots[span.at + (y - span.held[0]) as usize], air);
                }
            }
        }
    }

    /// The block written at the position.
    pub(super) fn block(&mut self, at: [i32; 3]) -> Option<Cell> {
        self.slot(at).filter(|slot| slot.kind != EMPTY)?.cell()
    }

    /// Its block columns, rising: those something was written in.
    pub(super) fn columns(&self) -> HashMap<(i32, i32), CellColumn> {
        let columns = (self.spans.iter().enumerate()).filter_map(|(n, span)| {
            let slots = &self.slots[span.at..span.at + span.len()];
            let column = CellColumn::rows(slots.iter().filter(|s| s.kind != EMPTY).copied());
            column.span()?;
            // Inside the box: the conversions are exact.
            let (x, z) = ((n / self.depth) as i32, (n % self.depth) as i32);
            Some(((self.low[0] + x, self.low[1] + z), column))
        });
        columns.collect()
    }
}

/// `air` in `slot` where nothing was written.
fn fill(slot: &mut Held, air: Held) {
    if slot.kind == EMPTY {
        *slot = air;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(kind: u16) -> Option<Cell> {
        Some(Cell {
            kind,
            ..Cell::default()
        })
    }

    #[test]
    fn stamp_fills_between_writes_alone() {
        let mut stamp = Stamp::new([10, 20], [11, 20]);
        // A carve under the world, a block and an indestructible one; a spot over them and one in
        // a column nothing is written in.
        let writes = [([10, -2, 20], None), ([10, 1, 20], cell(21))];
        let kept = [10, 4, 20];
        for at in writes.iter().map(|&(at, _)| at).chain([kept]) {
            stamp.expect(at);
        }
        stamp.expect_spot([10, 6, 20]);
        stamp.expect_spot([11, 3, 20]);
        stamp.lay();
        assert!(stamp.write(writes[0].0, None) == Wrote::Nothing);
        assert!(stamp.write(writes[1].0, writes[1].1) == Wrote::Anew);
        assert!(stamp.write(writes[1].0, cell(18)) == Wrote::Over);
        assert!(stamp.write(kept, cell(15)) == Wrote::Anew);
        assert!(stamp.write(kept, None) == Wrote::Nothing);
        stamp.fill(2);
        stamp.clear([10, 6, 20]);
        stamp.clear([11, 3, 20]);
        let columns = stamp.columns();
        let column = |x| columns[&(x, 20)].cells().collect::<Vec<_>>();
        let filled = vec![
            (0, None),
            (1, cell(18)),
            (2, None),
            (4, cell(15)),
            (6, None),
        ];
        assert_eq!(column(10), filled);
        assert_eq!(column(11), [(3, None)]);
    }

    /// A column keeps a row a stretch and gives back what was put in: up to the world's top, with a
    /// gap, and read either way.
    #[test]
    fn a_column_keeps_stretches() {
        let wall = (10..20).map(|y| (y, cell(3)));
        let room = (20..60).map(|y| (y, None));
        let roof = (200..256).map(|y| (y, cell(3)));
        let put: Vec<_> = wall.chain(room).chain(roof).collect();
        let column = CellColumn::of(put.iter().copied().chain([(256, cell(3))]));
        // The wall, the room's air, the gap and the roof.
        assert_eq!(column.kept(), 4);
        assert_eq!(column.cells().collect::<Vec<_>>(), put);
        assert!(column.cells().rev().eq(put.iter().rev().copied()));
        assert_eq!(column.span(), Some([10, 255]));
        for y in -3..300 {
            let there = put.iter().find(|(at, _)| *at == y).map(|(_, cell)| *cell);
            assert_eq!(column.at(y), there, "{y}");
        }
        assert_eq!(CellColumn::default().span(), None);
        assert_eq!(CellColumn::default().at(0), None);
    }
}
