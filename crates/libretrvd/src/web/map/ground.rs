//! What is drawn once of a world's ground: its biomes and its dungeons around where players arrive.

use std::sync::{Arc, Weak};

use libretrv_admin::world_map::{MapBiome, MapDungeon, MapGround};
use libretrv_world::AdventureGround;
use libretrv_world::adventure::dungeons::MAP_RINGS;
use libretrv_world::dungeons::{KitClass, PlacedDungeon};
use libretrv_world::worlds::Biome;

/// Cells in a row of the ground.
const ACROSS: u32 = 160;

/// A world's ground, drawn.
pub(crate) struct Drawn {
    of: Weak<AdventureGround>,
    pub(super) ground: Arc<MapGround>,
    /// The dungeons that the game's map has from the start, by where their kits stand.
    pub(super) dungeons: Vec<([i32; 3], MapDungeon)>,
}

/// What a kind of dungeon is called to the admins and on a map.
pub(crate) fn kind(class: KitClass) -> &'static str {
    match class {
        KitClass::Large | KitClass::FiveStar => "dungeon",
        KitClass::Recipe => "recipe",
        KitClass::Crowd => "crowd",
        KitClass::Outpost => "outpost",
        KitClass::Ship => "ship",
        KitClass::Prop => "prop",
        KitClass::Lair | KitClass::Unused => "lair",
    }
}

/// What players call `biome`, when that is known.
fn called(biome: Biome) -> Option<&'static str> {
    Some(match biome {
        Biome::Sea | Biome::ShadowSea => "Sea",
        Biome::Highlands => "Medieval Highlands",
        Biome::Peaceful => "Peaceful Hills",
        Biome::Undead => "Cursed Vale",
        Biome::Fae => "Fae Forest",
        Biome::Frontier => "Desert Frontier",
        Biome::Tundra => "Permafrost",
        Biome::Candy => "Candoria",
        Biome::Dragon => "Dragonfire Peaks",
        Biome::Radiant => "Radiant Ruins",
        Biome::Dino => "Saurian Swamp",
        Biome::Giantlands => "Sundered Uplands",
        Biome::Isles | Biome::FloodIsles => "Treasure Isles",
        Biome::Spires => "Forbidden Spires",
        Biome::NeonCity => "Neon City",
        Biome::FloodOcean => "Open Seas",
        Biome::FloodHighlands => "Leafy Archipelago",
        Biome::FloodUndead => "Haunted Isles",
        Biome::FloodFae => "Magical Atoll",
        Biome::FloodRegret => "Sea of Regret",
        Biome::IslandsHighlands => "High Lands",
        Biome::IslandsUndead => "Fractured Land",
        Biome::IslandsUndeadSmall => "Cursed Islands",
        Biome::Empty => "Abyss",
        Biome::GeodeStart => "Geode Topside",
        Biome::GeodeSandsea => "Cerise Sandsea",
        Biome::GeodeWastelands => "Weathered Wastelands",
        Biome::GeodeDunes => "Hollow Dunes",
        Biome::GeodeEdge => "Cliff of Regret",
        _ => return None,
    })
}

fn biome_at(ground: &AdventureGround, x: i32, z: i32) -> Option<Biome> {
    let zone = ground.zone_at(x, z)?;
    Some(ground.recipe().zones[zone].biome)
}

/// `dungeon` of `ground`, not cleared.
pub(super) fn dungeon(ground: &AdventureGround, dungeon: &PlacedDungeon) -> MapDungeon {
    let [x, _, z] = dungeon.record_spot();
    let biome = biome_at(ground, dungeon.origin[0], dungeon.origin[2]);
    MapDungeon {
        kit: dungeon.kit.name.clone(),
        kind: kind(dungeon.class).to_owned(),
        biome: biome.unwrap_or(Biome::Highlands).name().to_owned(),
        at: [x, z],
        cleared: false,
    }
}

impl Drawn {
    pub(super) fn is_of(&self, ground: &Arc<AdventureGround>) -> bool {
        std::ptr::eq(self.of.as_ptr(), Arc::as_ptr(ground))
    }

    /// Reads the biome of each cell, which takes too long for a world's thread.
    pub(crate) fn of(ground: &Arc<AdventureGround>) -> Self {
        let [wide, long] = ground.layout().hex_size();
        // The far side of the last ring of hexes whose dungeons are known from the start.
        let reach = (MAP_RINGS as f32 + 0.5) * (wide * 3f32.sqrt()).max(long * 1.5);
        let cell = ((2.0 * reach / ACROSS as f32).ceil() as i32).max(1);
        let half = cell * (ACROSS / 2) as i32;
        let from = ground.spawn_column().map(|at| at - half);
        let mut seen: Vec<Option<Biome>> = Vec::new();
        let across = 0..ACROSS as i32;
        let rows = across.clone().map(|row| {
            let mut runs: Vec<[u32; 2]> = Vec::new();
            for column in across.clone() {
                let at = |start: i32, n: i32| start + n * cell + cell / 2;
                let biome = biome_at(ground, at(from[0], column), at(from[1], row));
                let place = seen.iter().position(|known| *known == biome);
                let place = place.unwrap_or_else(|| {
                    seen.push(biome);
                    seen.len() - 1
                }) as u32;
                match runs.last_mut() {
                    Some([last, cells]) if *last == place => *cells += 1,
                    _ => runs.push([place, 1]),
                }
            }
            runs
        });
        let rows = rows.collect();
        let biomes = seen.into_iter().map(|biome| MapBiome {
            key: biome.map_or("none", Biome::name).to_owned(),
            name: biome.and_then(called).map(str::to_owned),
        });
        let dungeons = ground.mapped_dungeons();
        let dungeons = dungeons
            .iter()
            .map(|(_, placed)| (placed.origin, dungeon(ground, placed)));
        Self {
            of: Arc::downgrade(ground),
            ground: Arc::new(MapGround {
                from,
                cell: cell.unsigned_abs(),
                across: ACROSS,
                biomes: biomes.collect(),
                rows,
            }),
            dungeons: dungeons.collect(),
        }
    }
}
