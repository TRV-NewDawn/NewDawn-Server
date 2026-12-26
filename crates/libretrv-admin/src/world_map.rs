//! The live map of one world and the public links to it: `world.map`, `world.map_links`, `world.map_link` and
//! `world.map_end`.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Timestamp;
use crate::types::{AccountId, InvalidValue, WorldId, WorldRef};

/// Most hours a link to a map works.
pub const MAP_HOURS_MAX: u32 = 168;

/// Parameters of `world.map`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldMapParams {
    /// The world.
    pub world: WorldRef,
    /// Leaves the ground out, for who has it already.
    #[serde(default)]
    pub places_only: bool,
}

/// Parameters of `world.map_link`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MapLinkParams {
    /// The world.
    pub world: WorldRef,
    /// The hours it works, [`MAP_HOURS_MAX`] at most.
    pub hours: u32,
}

impl MapLinkParams {
    /// The rules the types cannot express.
    pub(crate) fn check(&self) -> Result<(), InvalidValue> {
        if (1..=MAP_HOURS_MAX).contains(&self.hours) {
            Ok(())
        } else {
            Err(InvalidValue::new("a link works for 1 to 168 hours"))
        }
    }
}

/// Parameters of `world.map_end`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MapEndParams {
    /// The link, as `world.map_links` numbers it.
    pub id: u64,
}

/// A biome on a map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapBiome {
    /// Its key in the game's data.
    pub key: String,
    /// What it is called, when that is known.
    pub name: Option<String>,
}

/// The biomes of the ground around where players arrive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapGround {
    /// The least x and z it covers.
    pub from: [i32; 2],
    /// The blocks a cell is wide and long.
    pub cell: u32,
    /// The cells in a row and in a column.
    pub across: u32,
    /// The biomes there are.
    pub biomes: Vec<MapBiome>,
    /// The rows by z, each its runs along x: the biome's place in `biomes` and how many cells.
    pub rows: Vec<Vec<[u32; 2]>>,
}

/// A dungeon on a map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapDungeon {
    /// The kit it is made of.
    pub kit: String,
    /// `lair`, `recipe`, `crowd`, `outpost` or `dungeon`.
    pub kind: String,
    /// The biome's key.
    pub biome: String,
    /// Its x and z.
    pub at: [i32; 2],
    /// Whether players cleared it since the world was loaded.
    pub cleared: bool,
}

/// A player on a map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapPlayer {
    /// The account.
    pub account: AccountId,
    /// Its name in game.
    pub name: Option<String>,
    /// The block it is on.
    pub at: [i32; 3],
    /// Whether those with a public link see it.
    pub public: bool,
}

/// Result of `world.map`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldMap {
    /// The world.
    pub world: WorldId,
    /// Its name.
    pub name: String,
    /// Another number once the ground is another.
    pub ground_id: u64,
    /// The ground; left out when it was not asked for or the server knows no biomes of the world.
    pub ground: Option<MapGround>,
    /// Whether the server knows the world's biomes and dungeons.
    pub mapped: bool,
    /// The x and z players arrive at.
    pub spawn: [i32; 2],
    /// The dungeons known now.
    pub dungeons: Vec<MapDungeon>,
    /// Everyone in the world, by account.
    pub players: Vec<MapPlayer>,
}

/// A public link to a map.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapLink {
    /// Its number.
    pub id: u64,
    /// The world.
    pub world: WorldId,
    /// The world's name.
    pub world_name: String,
    /// Its address, which lets anyone see the map.
    pub url: String,
    /// Who made it.
    pub by: String,
    /// When it was made.
    pub made: Option<Timestamp>,
    /// When it ends.
    pub ends: Option<Timestamp>,
}

impl fmt::Debug for MapLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut shown = f.debug_struct("MapLink");
        shown.field("id", &self.id).field("world", &self.world);
        shown.finish_non_exhaustive()
    }
}

/// Result of `world.map_links`, `world.map_link` and `world.map_end`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapLinks {
    /// The links that work now, the last made first.
    pub links: Vec<MapLink>,
}
