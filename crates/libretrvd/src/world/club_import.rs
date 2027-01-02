//! A recorded club world in a folder, read for `club.import`: `columns.jsonl` (`trv-map-columns/1`; any name that ends
//! so), `world.json` and `objects.json`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use libretrv_codec::RawValue;
use libretrv_content::kiwi::{self, Cell};
use libretrv_store::{
    AccountId, GroundColumn, ImportedGround, NewObject, OBJECT_TILTS, TerraformRow,
};
use libretrv_world::terraform::OBJECTIVE_PREFIX;
use libretrv_world::zones::Hex;
use libretrv_world::{COLUMN_EDGE, ColumnData, WorldContent, column_origin};
use serde::Deserialize;

use crate::world::columns::CapturedColumns;

/// Largest `world.json` and `objects.json` read.
const MAX_FILE: u64 = 64 << 20;

/// Objects that only the game's own servers gave a use: a heart of a cornerstone or of the world, and the points and
/// heroes of a Rally, which the club's own Rally stands up again.
const LEFT_OUT: [&str; 3] = [
    "placeable/homeworldheart_interactive",
    "placeable/block/fixture/adventure_npc_slot_",
    "npc/fixtures/adventure_",
];

/// A recorded world, ready for the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedWorld {
    pub ground: ImportedGround,
    pub columns: Vec<GroundColumn>,
    pub terraforms: Vec<TerraformRow>,
    pub objects: Vec<NewObject>,
    /// The objects left out, by prefab and why.
    pub left_out: BTreeMap<String, u32>,
}

#[derive(Deserialize)]
struct WorldFile {
    seed: u32,
    spawn: [i32; 3],
    kind: u32,
    hex_size: [f32; 2],
    noise_scale: [f32; 2],
    jitter: f32,
    zones: Vec<ZoneLine>,
}

#[derive(Deserialize)]
struct ZoneLine {
    name: String,
    place: [i32; 2],
    placement: u32,
    terraform_objective: Option<String>,
}

#[derive(Deserialize)]
struct ObjectLine {
    prefab: String,
    cell: [i32; 3],
    yaw: f32,
}

/// Reads the world in `dir` for a club whose objects go to `owner`.
pub fn read(dir: &Path, owner: AccountId, content: &WorldContent) -> Result<RecordedWorld, String> {
    let world: WorldFile = json(&dir.join("world.json"))?;
    let template = libretrv_world::club_world::ClubTemplate::of(content.data.clubs(), 2, false)
        .map_err(|error| error.to_string())?;
    let layout = template.layout();
    let same = world.kind == 11
        && world.hex_size == layout.hex_size
        && world.noise_scale == layout.noise_scale
        && world.jitter == layout.jitter_factor;
    if !same {
        return Err("world.json is of no club world laid out as ours are".to_owned());
    }
    let terraforms = terraforms(&world.zones)?;
    let file = columns_file(dir)?;
    let recorded = CapturedColumns::load(&file).map_err(|error| error.to_string())?;
    let left = recorded.summary().overrides_left_out;
    if left > 0 {
        return Err(format!("{left} block change(s) in the columns do not read"));
    }
    let lines: Vec<ObjectLine> = json(&dir.join("objects.json"))?;
    let held: HashMap<[i32; 2], &ColumnData> = (recorded.parts())
        .map(|(data, _)| (data.origin(), &**data))
        .collect();
    let cell = |[x, y, z]: [i32; 3]| {
        let origin = column_origin(x, z);
        // Column-local: 0 to 15.
        let (dx, dz) = ((x - origin[0]) as usize, (z - origin[1]) as usize);
        held.get(&origin)?.cell(dx, usize::try_from(y).ok()?, dz)
    };
    let (objects, cleared, left_out) = objects(&lines, owner, content, cell);
    let ready = recorded.released(&cleared)?;
    let columns = encode(&ready)?;
    let [x, _, z] = world.spawn;
    if !columns.iter().any(|c| c.origin == column_origin(x, z)) {
        return Err("the recording does not hold the place players arrive in".to_owned());
    }
    Ok(RecordedWorld {
        ground: ImportedGround {
            seed: world.seed,
            spawn: world.spawn,
        },
        columns,
        terraforms,
        objects,
        left_out,
    })
}

fn json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let bad = |error: &dyn std::fmt::Display| format!("{name}: {error}");
    let size = std::fs::metadata(path).map_err(|e| bad(&e))?.len();
    if size > MAX_FILE {
        return Err(bad(&"too large"));
    }
    let text = std::fs::read(path).map_err(|e| bad(&e))?;
    serde_json::from_slice(&text).map_err(|e| bad(&e))
}

fn columns_file(dir: &Path) -> Result<PathBuf, String> {
    let entries = std::fs::read_dir(dir).map_err(|error| error.to_string())?;
    let mut found = (entries.filter_map(Result::ok))
        .map(|entry| entry.path())
        .filter(|path| path.to_string_lossy().ends_with("columns.jsonl"));
    match (found.next(), found.next()) {
        (Some(file), None) => Ok(file),
        (None, _) => Err("the folder has no columns.jsonl".to_owned()),
        _ => Err("the folder has more than one columns.jsonl".to_owned()),
    }
}

/// The zones fixed on a hex, as the store keeps a terraform. The land is the columns'; where they end, today's.
fn terraforms(zones: &[ZoneLine]) -> Result<Vec<TerraformRow>, String> {
    let mut hexes = HashSet::new();
    let fixed = zones.iter().filter(|zone| zone.placement == 1);
    fixed
        .map(|zone| {
            let [q, r] = zone.place;
            let key = (zone.terraform_objective.as_ref())
                .ok_or_else(|| format!("the zone {:?} names no terraform", zone.name))?;
            let objective = format!("{OBJECTIVE_PREFIX}{key}#2");
            if libretrv_world::terraform::zone(&objective, Hex::new(q, r)).is_none() {
                return Err(format!("no terraform is called {key:?}"));
            }
            if !hexes.insert((q, r)) {
                return Err(format!("two zones on the hex ({q}, {r})"));
            }
            Ok(TerraformRow {
                q,
                r,
                objective,
                imported: true,
            })
        })
        .collect()
}

/// The objects to place, the cells their place in the map is to be freed of, and those left out. An object that an item
/// places gets that item, so that a member can take it up; its cell is then the object's own.
fn objects(
    lines: &[ObjectLine],
    owner: AccountId,
    content: &WorldContent,
    cell: impl Fn([i32; 3]) -> Option<Cell>,
) -> (Vec<NewObject>, BTreeSet<[i32; 3]>, BTreeMap<String, u32>) {
    let (mut placed, mut cleared, mut left_out) = (Vec::new(), BTreeSet::new(), BTreeMap::new());
    let mut taken = HashSet::new();
    for line in lines {
        let leave = LEFT_OUT.iter().any(|path| line.prefab.starts_with(path));
        let item = content.objects.placing(&line.prefab);
        if leave || item.is_some() {
            cleared.insert(line.cell);
        }
        if leave || !taken.insert(line.cell) {
            *left_out.entry(line.prefab.clone()).or_default() += 1;
            continue;
        }
        // An object's quarter turns go the other way round than its yaw.
        let rotation = ((360.0 - line.yaw) / 90.0).round().rem_euclid(4.0) as u8;
        // How it hangs is in its cell alone.
        let tilt = (0..OBJECT_TILTS).find(|&tilt| {
            let anchor = content.objects.anchor(&line.prefab, rotation, tilt);
            anchor.zip(cell(line.cell)).is_some_and(|(own, held)| {
                let held = libretrv_world::open_cell(held);
                (own.kind, own.data) == (held.kind, held.data)
            })
        });
        placed.push(NewObject {
            path: item.map_or_else(|| line.prefab.clone(), |item| item.spawn.clone()),
            pos: line.cell,
            rotation,
            tilt: tilt.unwrap_or(0),
            owner: Some(owner),
            item: item.map(|item| item.item.clone()),
            made_in: None,
        });
    }
    (placed, cleared, left_out)
}

fn encode(columns: &[ColumnData]) -> Result<Vec<GroundColumn>, String> {
    let threads = crate::world::columns::worker_threads();
    let part = columns.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let parts: Vec<_> = (columns.chunks(part))
            .map(|part| {
                let one = |column: &ColumnData| {
                    let data = column
                        .encode(true, &[])
                        .map_err(|error| error.to_string())?;
                    Ok(GroundColumn {
                        origin: column.origin(),
                        data,
                    })
                };
                scope.spawn(move || part.iter().map(one).collect::<Result<Vec<_>, String>>())
            })
            .collect();
        let mut all = Vec::with_capacity(columns.len());
        for part in parts {
            all.extend(part.join().map_err(|_| "a thread panicked".to_owned())??);
        }
        Ok(all)
    })
}

impl CapturedColumns {
    /// The columns without an owner, their block entities of field 3 among their records, and the cells `cleared` air.
    fn released(&self, cleared: &BTreeSet<[i32; 3]>) -> Result<Vec<ColumnData>, String> {
        let mut by_column: BTreeMap<[i32; 2], Vec<[usize; 3]>> = BTreeMap::new();
        for &[x, y, z] in cleared {
            let origin = column_origin(x, z);
            let Ok(y) = usize::try_from(y) else { continue };
            // Column-local: 0 to 15.
            let local = [(x - origin[0]) as usize, y, (z - origin[1]) as usize];
            by_column.entry(origin).or_default().push(local);
        }
        (self.parts())
            .map(|(data, entities)| {
                let mut column = ColumnData::clone(data);
                for (k, chunk) in entities.iter().flat_map(|list| list.iter()).enumerate() {
                    let given = chunk.unknown_4.as_deref().unwrap_or_default();
                    if given.is_empty() {
                        continue;
                    }
                    let mut records = column.records(k).unwrap_or_default();
                    for entity in given {
                        let entity = (entity.as_struct())
                            .ok_or_else(|| "a block entity of field 3 does not read".to_owned())?;
                        let value = |n: u32| entity.field(n).map(|field| &field.value);
                        let index = value(0).and_then(RawValue::as_int).unwrap_or(0);
                        let index = i32::try_from(index).map_err(|error| error.to_string())?;
                        let edge = COLUMN_EDGE;
                        let pos = [index % edge, index / (edge * edge), index / edge % edge];
                        records.block_entities.retain(|r| r.pos != pos);
                        let body = value(1).and_then(RawValue::as_bytes);
                        if let Some(body) = body.filter(|body| !body.is_empty()) {
                            records.block_entities.push(kiwi::BlockEntityRecord {
                                pos,
                                body: body.to_vec(),
                            });
                        }
                    }
                    (records.block_entities).sort_by_key(|r| [r.pos[1], r.pos[2], r.pos[0]]);
                    (column.set_records(k, &records)).map_err(|error| error.to_string())?;
                }
                let mut cells = by_column.remove(&column.origin()).unwrap_or_default();
                // A cell that field 3 made air keeps the block entity it had before.
                for k in 0..kiwi::COLUMN_CHUNKS {
                    let records = column.records(k).unwrap_or_default().block_entities;
                    let at = (records.iter()).map(|r| r.pos.map(|i| i as usize));
                    let at = at.map(|[x, y, z]| [x, k * kiwi::CHUNK_EDGE + y, z]);
                    cells.extend(at.filter(|&[x, y, z]| {
                        (column.cell(x, y, z)).is_none_or(|cell| cell.kind == 0)
                    }));
                }
                if !cells.is_empty() {
                    (column.clear_cells(&cells)).map_err(|error| error.to_string())?;
                }
                column.release();
                Ok(column)
            })
            .collect()
    }
}
