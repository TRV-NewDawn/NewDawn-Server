//! The recorded ground of a club's world (`libretrv_store::Worlds::import_ground`), laid over the one its template makes.

use std::collections::HashSet;
use std::num::NonZero;
use std::sync::Arc;

use libretrv_store::{GroundColumn, TerraformRow};

use crate::columns::{COLUMN_EDGE, ColumnData, ColumnSet, ColumnTerrain};
use crate::error::WorldError;
use crate::zones::Hex;

/// Columns as they are sent, by origin.
pub type Blobs = Vec<([i32; 2], Arc<[u8]>)>;

/// The hexes of `rows` terraformed since the world's ground came in: the recording does not hold their land.
#[must_use]
pub fn remade(rows: &[TerraformRow]) -> HashSet<Hex> {
    let since = rows.iter().filter(|row| !row.imported);
    since.map(|row| Hex::new(row.q, row.r)).collect()
}

/// Lays the recorded `columns` over the adventure ground of `set`, but for the block columns in the hexes `remade`,
/// which stay as the ground makes them. Returns those laid whole as they are sent, for [`ColumnTerrain::keep_sent`].
pub fn lay(
    set: &mut ColumnSet,
    columns: &[GroundColumn],
    remade: &HashSet<Hex>,
) -> Result<Blobs, WorldError> {
    let ground = set.adventure_ground().cloned().ok_or_else(|| {
        WorldError::InvalidConfig("a recorded ground goes over a made one".to_owned())
    })?;
    let one = |column: &GroundColumn| -> Result<Option<(ColumnData, bool)>, WorldError> {
        let [x, z] = column.origin;
        // Column-local: the conversions are exact.
        let anew = |dx: usize, dz: usize| {
            let (x, z) = ((x + dx as i32) as f32 + 0.5, (z + dz as i32) as f32 + 0.5);
            remade.contains(&ground.layout().warped_cell_at(x, z))
        };
        let edge = COLUMN_EDGE as usize;
        let count = if remade.is_empty() {
            0
        } else {
            (0..edge * edge)
                .filter(|i| anew(i % edge, i / edge))
                .count()
        };
        if count == edge * edge {
            return Ok(None);
        }
        let mut data = ColumnData::laid(column.origin, &column.data)?;
        if count > 0 {
            data.take_cells(&ground.column(column.origin)?, anew)?;
        }
        Ok(Some((data, count == 0)))
    };
    let threads = std::thread::available_parallelism()
        .map_or(1, NonZero::get)
        .min(8);
    let part = columns.len().div_ceil(threads).max(1);
    let made = std::thread::scope(|scope| {
        let parts: Vec<_> = (columns.chunks(part))
            .map(|part| scope.spawn(|| part.iter().map(one).collect::<Result<Vec<_>, _>>()))
            .collect();
        let joined = parts.into_iter().map(|part| {
            part.join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        });
        joined.collect::<Result<Vec<_>, WorldError>>()
    })?;
    let mut blobs = Vec::new();
    for (column, made) in columns.iter().zip(made.into_iter().flatten()) {
        let Some((data, whole)) = made else { continue };
        if whole {
            blobs.push((column.origin, Arc::from(column.data.as_slice())));
        }
        set.lay(Arc::new(data));
    }
    Ok(blobs)
}

impl ColumnTerrain {
    /// Has the set's own columns without edits go out as `blobs`, which hold them already opened.
    pub fn keep_sent(&self, blobs: Blobs) {
        for (origin, blob) in blobs {
            self.keep_blob(origin, &blob);
        }
    }
}
