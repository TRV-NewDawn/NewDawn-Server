use std::collections::BTreeSet;

use super::*;

#[test]
fn zone_levels_follow_the_exe_tables() {
    let levels: Vec<ZoneLevel> = ZoneLevel::all().collect();
    assert_eq!(levels.len(), 16);
    assert_eq!(levels[0], ZoneLevel::NOVICE);
    assert_eq!(levels[15], ZoneLevel::MAX);
    assert_eq!(ZoneLevel::new(15), Some(ZoneLevel::MAX));
    assert_eq!(ZoneLevel::new(16), None);
    // Research/.
    let ranks: Vec<i64> = levels.iter().map(|level| level.power_rank()).collect();
    assert_eq!(
        ranks,
        [
            0, 60, 100, 160, 250, 400, 550, 700, 900, 1_200, 2_500, 5_000, 10_000, 15_000, 30_000,
            42_500
        ]
    );
    assert!(ranks.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(ZoneLevel::NOVICE.name_key(), "$ZoneLevel_Novice");
    assert_eq!(ZoneLevel::new(4).unwrap().name_key(), "$ZoneLevel_Uber_1");
    assert_eq!(ZoneLevel::MAX.name_key(), "$ZoneLevel_Uber_12");
    assert_eq!(ZoneLevel::NOVICE.recommended_levels(), "1-3");
    assert_eq!(ZoneLevel::new(13).unwrap().recommended_levels(), "29-30");
    assert_eq!(ZoneLevel::MAX.recommended_levels(), "30+");
    // The client clamps a level before it looks one up.
    assert_eq!(ZoneLevel::clamped(-1), ZoneLevel::NOVICE);
    assert_eq!(ZoneLevel::clamped(99), ZoneLevel::MAX);
    assert_eq!(ZoneLevel::clamped(7).get(), 7);
    let names: Vec<String> = levels.iter().map(|level| level.world_name()).collect();
    assert_eq!(
        &names[..5],
        ["novice", "adept", "elite", "master", "uber-1"]
    );
    assert_eq!(names[15], "uber-12");
    assert_eq!(names.iter().collect::<BTreeSet<_>>().len(), 16);
    assert_eq!(ZoneLevel::new(3).unwrap().to_string(), "tier 3");
}

#[test]
fn level_admits_required_rank() {
    // The atlas's comparison is Min: the level's power rank or more passes.
    for level in ZoneLevel::all() {
        let (needs, light) = (level.power_rank(), level.light_minimum() as f32);
        assert!(level.admits(needs, light).is_ok(), "{level}");
        assert!(level.admits(needs + 1, light).is_ok(), "{level}");
        assert!(level.admits(needs - 1, light).is_err(), "{level}");
    }
    assert!(ZoneLevel::NOVICE.admits(0, 0.0).is_ok());
    assert!(ZoneLevel::new(1).unwrap().admits(59, 0.0).is_err());
    assert!(ZoneLevel::MAX.admits(42_500, 10_000.0).is_ok());
    assert!(ZoneLevel::MAX.admits(42_499, 10_000.0).is_err());
    // The Light is compared unrounded, as the atlas does: 9,999.5 rounds to 10,000 but is short.
    assert!(ZoneLevel::MAX.admits(42_500, 9_999.5).is_err());
}

#[test]
fn builtin_recipes_make_worlds() {
    for tier in ZoneLevel::all() {
        for version in 1..=RECIPE_VERSION {
            let recipe = Recipe::of(tier, version).unwrap();
            assert_eq!(recipe.validate(), Ok(()), "{tier} version {version}");
            assert!(recipe.zones.iter().all(|zone| zone.level == tier));
        }
        let recipe = Recipe::newest(tier);
        assert_eq!(Recipe::of(tier, RECIPE_VERSION), Ok(recipe.clone()));
        assert_eq!((recipe.version, recipe.tier), (RECIPE_VERSION, tier));
        // The official world's grid and list: the sea ring at 30, players on ring 8.
        let data = official::AdventureWorlds::builtin();
        let official = Recipe::of(tier, 5).unwrap();
        assert_eq!(official.zones.len(), data.zones(tier).count(), "{tier}");
        assert_eq!(official.noise_scale, [300.0; 2]);
        assert_eq!(
            official.zones[0].rule,
            ZoneRule::new(Placement::Ring, 30, 30)
        );
        // The newest keeps its cells and the land of its list, in wider patches, twice as far and
        // without its rings but the sea's; a sea of the Lost Isles is added where its starts would
        // stand alone.
        for recipe in [&official, &recipe] {
            assert_eq!((recipe.hex_size, recipe.jitter_factor), ([115.0; 2], 0.85));
            assert!(recipe.ring_random);
            assert_eq!(recipe.layout().cell_seeds, CellSeeds::Integer);
        }
        assert!(recipe.noise_scale[0] >= 1_000.0, "{tier}");
        assert_eq!(recipe.zones[0].rule, ZoneRule::new(Placement::Ring, 60, 60));
        let lands = |recipe: &Recipe| -> BTreeSet<String> {
            let zones = recipe
                .zones
                .iter()
                .filter(|zone| zone.role != ZoneRole::Edge);
            zones.map(|zone| zone.biome_path()).collect()
        };
        let (old, mut new) = (lands(&official), lands(&recipe));
        if !old.contains("biome/pirate01") {
            new.remove("biome/pirate01");
        }
        assert_eq!(old, new, "{tier}");
        let rings = (recipe.zones.iter()).filter(|zone| zone.rule.placement == Placement::Ring);
        assert!(rings.clone().all(|zone| zone.role == ZoneRole::Edge));
    }
    assert_eq!(
        Recipe::of(ZoneLevel::NOVICE, RECIPE_VERSION + 1),
        Err(RecipeError::UnknownVersion {
            tier: ZoneLevel::NOVICE,
            version: RECIPE_VERSION + 1
        })
    );
}

#[test]
fn world_keeps_version_recipe() {
    // Version 1: every biome of weight 2, no two-level biome.
    for tier in ZoneLevel::all() {
        let old = Recipe::of(tier, 1).unwrap();
        assert_eq!(old.version, 1);
        let biomes: Vec<&ZoneRecipe> = old
            .zones
            .iter()
            .filter(|zone| zone.role == ZoneRole::Biome)
            .collect();
        assert!(biomes.iter().all(|zone| zone.rule.a == BIOME_WEIGHT));
        assert!(biomes.iter().all(|zone| !zone.biome.row().two_levels));
        assert_eq!(biomes.len(), biomes_of_version_1(tier).len());
        // Version 2 makes the same zones but for the weights and, from Uber 9, the two-level
        // biome last.
        let new = Recipe::of(tier, 2).unwrap();
        let added = usize::from(tier.get() >= 12);
        assert_eq!(new.zones.len(), old.zones.len() + added, "{tier}");
        for (a, b) in old.zones.iter().zip(&new.zones) {
            assert_eq!(
                (a.role, a.biome, a.rule.placement, a.rule.b),
                (b.role, b.biome, b.rule.placement, b.rule.b)
            );
        }
        let weights: Vec<i32> = new
            .zones
            .iter()
            .filter(|zone| zone.role == ZoneRole::Biome)
            .map(|zone| zone.rule.a)
            .collect();
        let last = weights.len() - 1;
        assert_eq!(
            (weights[0], weights[last]),
            (BIOME_WEIGHT - 1, BIOME_WEIGHT + 1)
        );
        assert!(weights[1..last].iter().all(|&w| w == BIOME_WEIGHT));
        // Version 3 makes version 2's biomes but the radiant ruins, in their order.
        let third = Recipe::of(tier, 3).unwrap();
        let biomes = |recipe: &Recipe| -> Vec<Biome> {
            recipe
                .zones
                .iter()
                .filter(|zone| zone.role == ZoneRole::Biome)
                .map(|zone| zone.biome)
                .collect()
        };
        let mut kept = biomes(&new);
        kept.retain(|&biome| biome != Biome::Radiant);
        assert_eq!(biomes(&third), kept, "{tier}");
        // Their players arrive at the origin, in a starting zone of trvd's own.
        assert_eq!(
            (third.spawn(7), third.spawn_hex(7)),
            ([0.0, 0.0], Hex::ORIGIN)
        );
        let start = &third.zones[1];
        assert_eq!((start.role, start.name), (ZoneRole::Start, START_OBJECTIVE));
        assert_eq!(
            (start.tags.as_slice(), start.key()),
            (&START_TAGS[..], "adventure/start".to_owned())
        );
    }
}

#[test]
fn a_zone_shows_its_official_template() {
    let recipe = Recipe::newest(ZoneLevel::new(2).unwrap());
    let edge = &recipe.zones[0];
    assert_eq!((edge.role, edge.biome), (ZoneRole::Edge, Biome::Sea));
    assert_eq!(edge.name, "$Objective_SeaofRegret");
    assert_eq!(edge.key(), "adventure/seaofregret");
    assert_eq!(edge.biome_path(), "biome/endoftheworld");
    assert_eq!(edge.look().lighting, "prefabs/zonelighting/forest");
    assert!(!edge.on_map());
    // Elite's starting zones: the Cursed Vale's, with its outpost.
    let start = recipe
        .zones
        .iter()
        .find(|zone| zone.role == ZoneRole::Start)
        .unwrap();
    assert_eq!(start.key(), "adventure/undead_cursedvale_startingzone");
    assert_eq!(
        (start.biome, start.outpost()),
        (Biome::Undead, Some("death"))
    );
    assert_eq!(start.tags, ["undead", official::STARTING_TAG]);
    let tundra = recipe
        .zones
        .iter()
        .find(|zone| zone.biome == Biome::Tundra)
        .unwrap();
    assert_eq!(tundra.name, "$Objective_Permafrost");
    let look = tundra.look();
    assert_eq!(look.weather.as_deref(), Some("prefabs/zonefx/snow"));
    assert_eq!(
        (look.sprite, look.music.as_str()),
        (24, "Set_State_mus_biome_03")
    );
    assert_eq!(tundra.official.unwrap().loot, ["LootTable_Biome_Tundra"]);
    assert!(
        tundra
            .layers
            .iter()
            .all(|layer| layer.starts_with("biome/gen/"))
    );
    // Every adventure biome its own name and colour; every land biome its own biome sprite (the
    // exe's 18 to 35), the sea the field's default.
    let adventure: Vec<Biome> = (Biome::ALL.into_iter())
        .filter(|b| !b.is_sky() && !b.is_adventure2())
        .collect();
    let names: BTreeSet<&str> = adventure
        .iter()
        .map(|biome| biome.row().look.objective.as_str())
        .collect();
    let colours: BTreeSet<u32> = (Biome::ALL.iter())
        .filter(|biome| !biome.is_adventure2())
        .map(|biome| biome.row().look.colour)
        .collect();
    let land = &adventure[1..];
    let sprites: BTreeSet<i32> = land.iter().map(|biome| biome.row().look.sprite).collect();
    assert_eq!(
        (names.len(), colours.len(), sprites.len()),
        (
            adventure.len(),
            (Biome::ALL.iter()).filter(|b| !b.is_adventure2()).count(),
            land.len()
        )
    );
    for sky in Biome::SKY {
        let (look, radiant) = (&sky.row().look, &Biome::Radiant.row().look);
        assert_eq!(
            (&look.objective, look.sprite),
            (&radiant.objective, radiant.sprite)
        );
    }
    assert!(sprites.iter().all(|sprite| (18..=35).contains(sprite)));
    assert_eq!(Biome::Sea.row().look.sprite, 4);
    assert!(!names.contains(START_OBJECTIVE));
}

#[test]
fn live_event_swaps_layers() {
    let recipe = Recipe::newest(ZoneLevel::new(8).unwrap());
    let live = ["turkeytopia", "wild_mana_dragon", "zq_none"].map(str::to_owned);
    let lively = recipe.clone().with_events(&live);
    let path = |name: &str| format!("biome/gen/{name}");
    let has = |zone: &ZoneRecipe, name: &str| zone.layers.contains(&path(name).as_str());
    let field = |recipe: &Recipe| -> Vec<ZoneRecipe> {
        let key = "adventure/dragon_volcanicfields";
        recipe
            .zones
            .iter()
            .filter(|z| z.official.unwrap().key == key)
            .cloned()
            .collect()
    };
    for (base, event) in field(&recipe).iter().zip(&field(&lively)) {
        assert_eq!(base.key(), "adventure/dragon_volcanicfields");
        assert!(has(base, "dragon_spawns") && has(base, "fishingpools_lava"));
        assert!(has(base, "mana_dragon_inactive") && !has(base, "mana_active"));
        // The event's key, its spawns and no lava pools; the mana in.
        assert_eq!(event.key(), "adventure/dragon_volcanicfields_turkeytopia");
        assert!(has(event, "dragon_turkeytopia_spawns") && !has(event, "dragon_spawns"));
        assert!(!has(event, "fishingpools_lava") && has(event, "mana_active"));
        assert_eq!(event.layers.len(), base.layers.len() - 1);
    }
    // The starting zones keep their spawns.
    let start = lively
        .zones
        .iter()
        .find(|zone| zone.role == ZoneRole::Start)
        .unwrap();
    assert!(has(start, "dragon_spawns") && start.key_suffix.is_empty());
    assert_eq!(recipe.clone().with_events(&[]), recipe);
}

#[test]
fn snowfest_brings_snow() {
    let path = |name: &str| format!("biome/gen/{name}");
    let has = |zone: &ZoneRecipe, name: &str| zone.layers.contains(&path(name).as_str());
    let of = |tier: u8, key: &str| {
        let recipe = Recipe::newest(ZoneLevel::new(tier).unwrap());
        let recipe = recipe.with_events(&["snowfest".to_owned()]);
        let zone = |z: &&ZoneRecipe| z.official.unwrap().key == format!("adventure/{key}");
        recipe.zones.iter().find(zone).unwrap().clone()
    };
    const VADERS: &str = "event_december_2024_snowvader_spawns";
    const MELTED: &str = "harvesting_dec2024_melted_snowvaders";
    let snowy = of(8, "highlands_deepforest");
    assert_eq!(snowy.key(), "adventure/highlands_deepforest_dec2024");
    assert_eq!(snowy.weather(), "prefabs/zonefx/snow");
    let list = path("dungeonlist_highlands_snowfest_master");
    assert_eq!(snowy.dungeon_list, list);
    assert!(snowy.stands().is_some());
    assert!(has(&snowy, VADERS) && has(&snowy, "lair_highlands_holiday_master"));
    assert!(!has(&snowy, "highlands_ugc_props"));
    let tundra = of(8, "tundra_icyhills");
    assert_eq!(tundra.key(), "adventure/tundra_icyhills");
    assert!(has(&tundra, VADERS));
    let hot = of(8, "dragon_volcanicfields");
    assert!(has(&hot, MELTED) && !has(&hot, VADERS));
    // Uber 12's lands keep their own weather.
    let deep = Recipe::newest(ZoneLevel::MAX).with_events(&["snowfest".to_owned()]);
    assert!(deep.zones.iter().all(|zone| !has(zone, VADERS)));
    assert!(deep.zones.iter().all(|zone| zone.event_weather.is_none()));
}

/// Seeds of every kind: small, with the top bit, all ones.
const SEEDS: [u32; 6] = [0, 1, 77, 0x8000_0000, 0xdead_beef, u32::MAX];

#[test]
fn zone_takes_path_row() {
    // Every path row names a path of the official zones, or a land that a club's terraformer makes, with
    // its family's biome.
    let clubs = ["parkinglot", "isletreasure"];
    let paths: BTreeSet<String> = (ZoneLevel::all().flat_map(|level| Recipe::newest(level).zones))
        .filter_map(|zone| Some(zone.official?.path.rsplit('/').next()?.to_owned()))
        .collect();
    for (key, biome, _) in BiomeGen::paths() {
        assert!(paths.contains(key) || clubs.contains(&key), "{key}");
        assert_eq!(Biome::of_official_path(key), Some(biome), "{key}");
    }
    // Uber 4's swamp keeps the dinosaurs' row, its Primal Preserve takes its own, dirt for its
    // floor; each seeds its noises by its own name.
    let recipe = Recipe::newest(ZoneLevel::new(7).unwrap());
    let zone = |key: &str| recipe.zones.iter().find(|zone| zone.key() == key).unwrap();
    let (swamp, forest) = (
        zone("adventure/dinosaur_swamplands"),
        zone("adventure/dinosaur_forest"),
    );
    assert_eq!((swamp.biome, forest.biome), (Biome::Dino, Biome::Dino));
    assert!(std::ptr::eq(swamp.row(), Biome::Dino.row()));
    assert_eq!(forest.row().ground.surface.kind, 1);
    assert_eq!(
        (swamp.row_name(), forest.row_name()),
        ("dino", "dinosaur_forest_01")
    );
    // A path row takes what it leaves out from its family's: the forest's look and its stone.
    assert_eq!(forest.row().look, Biome::Dino.row().look);
    assert_eq!(forest.row().ground.stone, Biome::Dino.row().ground.stone);
}

/// The official layout, which version 5 keeps: every world's arrival on the eighth ring.
#[test]
fn players_arrive_on_ring_8() {
    let mut drawn = BTreeSet::new();
    for tier in ZoneLevel::all() {
        let recipe = Recipe::of(tier, 5).unwrap();
        for seed in SEEDS.into_iter().chain(1000..1010) {
            let hex = recipe.spawn_hex(seed);
            assert_eq!(hex.distance(Hex::ORIGIN), 8, "{tier} seed {seed:#x}");
            drawn.insert((hex.q, hex.r));
            // The spawn lies in its hex's cell, a starting zone's.
            let [x, z] = recipe.spawn(seed);
            let layout = ZoneLayout::new(&recipe.layout(), seed);
            assert_eq!(layout.cell_at(x, z), hex);
            let zone = &recipe.zones[layout.zone_at(x, z).unwrap()];
            assert_eq!(
                (zone.role, zone.rule.placement),
                (ZoneRole::Start, Placement::Fixed)
            );
        }
    }
    // The draw reaches each of the six.
    assert_eq!(drawn.len(), 6);
}

/// The official layout, which version 5 keeps: rings about the middle that every world shares.
#[test]
fn sea_and_featured_biome_ring() {
    // Novice's highlands, Uber 3's Neon City, Uber 9's mixed eight.
    for (tier, featured) in [
        (0, Some(Biome::Highlands)),
        (6, Some(Biome::NeonCity)),
        (12, None),
    ] {
        let tier = ZoneLevel::new(tier).unwrap();
        let recipe = Recipe::of(tier, 5).unwrap();
        for seed in SEEDS {
            let layout = ZoneLayout::new(&recipe.layout(), seed);
            let (mut ringed, mut featured_hexes) = (0, 0);
            for d in 0..33 {
                let hexes = if d == 0 {
                    vec![Hex::ORIGIN]
                } else {
                    Hex::ORIGIN.ring(d)
                };
                for hex in hexes {
                    let zone = &recipe.zones[layout.zone_of(hex).unwrap()];
                    assert_eq!(zone.role == ZoneRole::Edge, d >= 30, "{tier} {hex:?}");
                    let fixed = zone.rule.placement == Placement::Fixed;
                    assert_eq!(zone.role == ZoneRole::Start, fixed, "{tier} {hex:?}");
                    if (7..=9).contains(&d) && !fixed {
                        ringed += 1;
                        featured_hexes += usize::from(Some(zone.biome) == featured);
                    }
                }
            }
            // 83 to 100 % of rings 7 to 9 are the featured biome's (the port gives
            // Novice 84 to 100 %, Uber 3 68 to 89 % over 46 seeds).
            if featured.is_some() {
                assert!(featured_hexes * 3 >= ringed * 2, "{tier} seed {seed:#x}");
            }
        }
    }
}

#[test]
fn refuses_empty_recipe() {
    let base = Recipe::newest(ZoneLevel::new(1).unwrap());
    let with = |change: &dyn Fn(&mut Recipe)| {
        let mut recipe = base.clone();
        change(&mut recipe);
        recipe.validate()
    };
    assert_eq!(with(&|r| r.hex_size[0] = 0.0), Err(RecipeError::Grid));
    assert_eq!(
        with(&|r| r.jitter_factor = f32::NAN),
        Err(RecipeError::Grid)
    );
    // The edge: none, two, not one ring, inside the starting hexes.
    assert_eq!(
        with(&|r| {
            r.zones.remove(0);
        }),
        Err(RecipeError::Edge)
    );
    assert_eq!(
        with(&|r| {
            let edge = r.zones[0].clone();
            r.zones.push(edge);
        }),
        Err(RecipeError::Edge)
    );
    assert_eq!(with(&|r| r.zones[0].rule.b += 1), Err(RecipeError::Edge));
    assert_eq!(
        with(&|r| r.zones[0].rule = ZoneRule::new(Placement::Ring, 8, 8)),
        Err(RecipeError::Edge)
    );
    // The starting hexes: none on the arrival ring where the official layout has one, two on one
    // hex, one not fixed.
    let off_ring = |r: &mut Recipe| (r.version, r.arrival_ring) = (5, Some(5));
    assert_eq!(with(&off_ring), Err(RecipeError::Start));
    let start = base
        .zones
        .iter()
        .position(|zone| zone.role == ZoneRole::Start)
        .unwrap();
    assert_eq!(
        with(&|r| r.zones[start + 1].rule = r.zones[start].rule),
        Err(RecipeError::Fixed { zone: start + 1 })
    );
    assert_eq!(
        with(&|r| r.zones[start].rule.placement = Placement::Weighted),
        Err(RecipeError::Weight { zone: start })
    );
    let weighted = (base.zones.iter())
        .position(|zone| zone.rule.placement == Placement::Weighted)
        .unwrap();
    assert_eq!(
        with(&|r| r.zones[weighted].rule.a = 0),
        Err(RecipeError::Weight { zone: weighted })
    );
    assert_eq!(
        with(&|r| {
            for zone in &mut r.zones {
                if zone.rule.placement == Placement::Weighted {
                    zone.rule.b += 3;
                }
            }
        }),
        Err(RecipeError::Gap { distance: 0 })
    );
    assert_eq!(
        with(&|r| r.zones[weighted].name = "$Zq_name"),
        Err(RecipeError::Asset { zone: weighted })
    );
    assert_eq!(
        with(&|r| r.zones[weighted].level = ZoneLevel::MAX),
        Err(RecipeError::Asset { zone: weighted })
    );
    assert_eq!(
        with(&|r| r.zones[weighted].rule.placement = Placement::Scattered),
        Err(RecipeError::Placement { zone: weighted })
    );
    // trvd's own recipes keep their starting region.
    let mut old = Recipe::of(ZoneLevel::new(1).unwrap(), 3).unwrap();
    old.zones[3].rule.a = 5;
    assert_eq!(old.validate(), Err(RecipeError::Start));
}

#[test]
fn tier_world_is_store_row() {
    use libretrv_store::{Actor, NewWorld, Store, WorldKind};
    let mut store = Store::open_in_memory().unwrap();
    let mut row = |name: &str, kind, seed: Option<i64>, tier: Option<u8>| {
        store
            .worlds()
            .create(
                Actor::server(),
                &NewWorld {
                    seed,
                    tier,
                    recipe: tier.map(|_| RECIPE_VERSION),
                    ..NewWorld::new(name, kind)
                },
            )
            .unwrap()
    };
    let top = row(
        "zq-a",
        WorldKind::Adventure,
        Some(i64::from(u32::MAX)),
        Some(15),
    );
    let made = top.created_at.unix_timestamp();
    assert_eq!(
        TierWorld::of_row(&top),
        Some(TierWorld::new(ZoneLevel::MAX, u32::MAX).made_at(made))
    );
    // A world without a tier, or with a seed no u32 holds, is none.
    for refused in [
        row("zq-b", WorldKind::Hub, Some(1), None),
        row("zq-c", WorldKind::Adventure, Some(1), None),
        row("zq-d", WorldKind::Adventure, Some(-1), Some(1)),
        row("zq-e", WorldKind::Adventure, Some(1 << 32), Some(2)),
        row("zq-f", WorldKind::Adventure, None, Some(3)),
    ] {
        assert_eq!(TierWorld::of_row(&refused), None, "{refused:?}");
    }
    let world = TierWorld::new(ZoneLevel::new(5).unwrap(), 9);
    assert_eq!(world.recipe, RECIPE_VERSION);
    // The newest recipe with its map mended: the zones as they are, its starts moved, then the
    // hexes that take another biome, each a zone on its own hex.
    let (made, newest) = (world.recipe().unwrap(), Recipe::newest(world.tier));
    let (listed, mended) = made.zones.split_at(newest.zones.len());
    for (zone, new) in listed.iter().zip(&newest.zones) {
        assert_eq!((zone.key(), zone.role), (new.key(), new.role));
        assert!(zone.rule == new.rule || zone.role == ZoneRole::Start);
    }
    assert!(!mended.is_empty());
    for zone in mended {
        assert_eq!(
            (zone.rule.placement, zone.role),
            (Placement::Fixed, ZoneRole::Biome)
        );
    }
}

/// Uber 12's land is the turn's three biomes, a new trio every three hours. The recorded turns: 0
/// to 4 and 12 to 18, Geode Topside's lands among them.
#[test]
fn uber_12_biomes_take_turns() {
    const HOUR: i64 = 3_600;
    let rotation = &official::AdventureWorlds::builtin().rotation;
    let trio = |at: i64| -> Vec<String> {
        let world = TierWorld::new(ZoneLevel::MAX, 7).made_at(at);
        let recipe = world.recipe().unwrap();
        recipe.validate().unwrap();
        let land = (recipe.zones.iter()).filter(|zone| zone.rule.placement == Placement::Weighted);
        let mut lands: Vec<String> = land
            .map(|zone| zone.key().replace("adventure/", ""))
            .collect();
        // A sea of the Lost Isles where the turn has none.
        let sea = lands.split_off(lands.len().min(3));
        assert!(sea.is_empty() || sea == ["isletreasure"], "{sea:?}");
        lands
    };
    for (turn, seen) in [
        (
            0,
            [
                "highlands_deepforest",
                "undead_cursedvale",
                "candy_cocoacraters",
            ],
        ),
        (
            2,
            ["tundra_deadofwinter", "fae_bewitchingwood", "isletreasure"],
        ),
        (3, ["giantlands", "dinosaur_forest", "candy_cupcakecanyon"]),
        (
            12,
            [
                "highlands_deepforest",
                "geode_vug/hollow_dunes",
                "isletreasure",
            ],
        ),
        (
            13,
            [
                "frontier_alkaliflats",
                "fae_bewitchingwood",
                "dragon_blazingemberlands",
            ],
        ),
        (16, ["highlands_fireflyparty", "spires01", "isletreasure"]),
        (
            17,
            [
                "frontier_desertofsecrets",
                "undead_vikingburialgrounds",
                "candy_cupcakecanyon",
            ],
        ),
    ] {
        let from = rotation.from + turn * 3 * HOUR;
        assert_eq!(trio(from), seen, "turn {turn}");
        assert_eq!(trio(from + 3 * HOUR - 1), seen, "turn {turn}");
    }
    // Before the first turn too, and the other tiers' worlds alike at any time.
    assert_eq!(trio(rotation.from - 1).len(), 3);
    let elite = TierWorld::new(ZoneLevel::new(2).unwrap(), 7);
    assert_eq!(elite.made_at(rotation.from + 4 * HOUR), elite);
    // A world of the recipe before keeps the list it was made with.
    let old = TierWorld {
        recipe: 4,
        ..TierWorld::new(ZoneLevel::MAX, 7)
    };
    assert_eq!(old.made_at(rotation.from + 4 * HOUR), old);
    assert_eq!(old.recipe().unwrap().zones.len(), 74);
}

#[test]
fn tiers_get_own_seeds() {
    for base in [0, 1, u64::MAX] {
        let seeds: BTreeSet<u32> = ZoneLevel::all()
            .map(|tier| TierWorld::seed_for(base, tier))
            .collect();
        assert_eq!(seeds.len(), 16, "{base}");
    }
    assert_eq!(
        TierWorld::seed_for(42, ZoneLevel::NOVICE),
        TierWorld::seed_for(42, ZoneLevel::NOVICE)
    );
    assert_ne!(
        TierWorld::seed_for(42, ZoneLevel::NOVICE),
        TierWorld::seed_for(43, ZoneLevel::NOVICE)
    );
}

/// Who joins an adventure world arrives on any of its starts: those who come together on one,
/// others later on another, and each comes back from a death to its own.
#[test]
fn players_arrive_on_any_start() {
    use crate::adventure::AdventureGround;
    use crate::test_rig::{account, flat_hub, palette, registry};
    use crate::{
        BlockCatalog, ClassCatalog, ColumnSet, ColumnTerrain, PlayerSeed, ShellTemplate,
        WorldContent, WorldFactory, WorldSpec, events::SessionId,
    };
    use libretrv_store::Store;
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let blocks = BlockCatalog::from_palette(&palette()).unwrap();
    let classes = ClassCatalog::from_classes(&[crate::test_rig::class("knight")]).unwrap();
    let content = Arc::new(WorldContent::new(blocks, classes));
    let flat = flat_hub(&content.blocks);
    let blocks = content.blocks.clone();
    let factory = move |spec: &WorldSpec<'_>| {
        let mut setup = flat.setup(spec)?;
        if let Some(world) = spec.tier {
            let ground = AdventureGround::new(world, ShellTemplate::blank())?;
            let ground = ground.with_shrines(&crate::adventure::tests::made_up_pads());
            let spawn = ground.spawn_column();
            let entry = [crate::column_origin(spawn[0], spawn[1])];
            let set = ColumnSet::adventure(ground, entry)?;
            setup.generator = Box::new(ColumnTerrain::from_set(set, &blocks, spawn)?);
        }
        Ok(setup)
    };
    let mut registry = registry(content, factory);
    let mut store = Store::open_in_memory().unwrap();
    let level = ZoneLevel::new(0).unwrap();
    let world = registry.tier_world(&mut store, level, 0, 4_242).unwrap();
    let t0 = Instant::now();
    registry.tick(t0);
    let mut stood: HashMap<[i32; 2], usize> = HashMap::new();
    for n in 1..=40u64 {
        // Two a slot: they arrive together.
        registry.tick(t0 + Duration::from_secs(n * 15 + 1));
        let mut pair = Vec::new();
        for session in [SessionId(2 * n), SessionId(2 * n + 1)] {
            let seed = PlayerSeed::new(account(&mut store, session.0));
            registry.join(&mut store, world, session, seed).unwrap();
            let instance = registry.instance(world).unwrap();
            let at = instance.sim.players[&session].position;
            assert_eq!(
                instance.arrival_of(session),
                Some(at),
                "it comes back there"
            );
            pair.push([at.x.floor() as i32, at.z.floor() as i32]);
        }
        assert_eq!(pair[0], pair[1], "friends arrive together");
        *stood.entry(pair[0]).or_default() += 1;
    }
    assert!(stood.len() >= 5, "{stood:?}");
    assert!(stood.values().all(|&times| times <= 16), "{stood:?}");
}
