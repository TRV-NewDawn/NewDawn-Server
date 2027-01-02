# How the adventure worlds are made

From recipe version 6 on, an adventure world is one landscape: every land stands on the same relief, with ranges,
valleys and rivers that run on through the biomes' borders. The client works out the zones by itself from the list it
is sent, so nothing here needs a change of the client. The store's schema and the configuration file's keys are the
same too.

## What changed from version 5

### Adventure worlds, Novice to Uber 12

| | Version 5 | Version 6 |
|---|---|---|
| Size | 30 rings of hexes | 60 rings, about four times the area |
| Bounds | 8,192 blocks each way | 13,312 |
| Layout | the same rings about the middle of every world | none: each land grows by its weight anywhere |
| Lands | many small patches | wide ones, none under 10 hexes |
| Their borders | straight sides of hexes | bent, with bays and tongues; the world's edge is as before |
| Neighbours | any | snow never beside heat, the Cursed Vale never beside the Fae Forest |
| Seed | the one drawn | of 16 drawn from it, the one with the most natural map |
| Starts | the same hexes in every world | anywhere within 16 rings, 6 hexes apart at least |
| Arrival | one start a world | any of them by chance; who joins within 15 seconds arrives together |
| Relief | each biome's own, joined at the border | one for the world, each land taking its share of it |
| Rivers | short channels of some biomes | from the foot of the hills to the sea, around candy, lava, cities and deserts |
| Ponds | none | on wet land; frozen over in the Permafrost |
| Coasts | sand, or a sharp edge | a narrow beach; ice by snow; no sand by the Uplands, lava, candy, the city and the jungle |
| Mountains | none higher than their biome's ground | snow on the highest |
| Volcanoes | none | in Dragonfire, lava in their craters |
| Medieval Highlands | rolling ground | ranges, bare stone where it is steep |
| Frigga's Fjord | columns of hexes, its own channels | a fjord with the world's river in it, no columns |
| Grass and leaves | one tint | each land's own, passing slowly into the next |
| Uber 12 | its three lands side by side | a sea parts them where two of them clash |
| Peaceful Hills | dungeons | a third as many patches, half as large; no dungeons; Unity shrines: three players stand on one for 5 seconds, and it pays as a dungeon |

The `lighthouse`, `rainbow` and `skystones` kits, which stood in the Peaceful Hills, stand in the Medieval Highlands.

### Dungeons

- They look for even ground, off rivers, ponds and volcanoes.
- The ground is flat only where a dungeon's blocks touch it. There is no square slab or pit around it any more.
- The land slopes down to a pit that is open at its side.
- In the Uplands uneven rock hangs around the rooms of those on a plate, and no solid block under the five-star ones.
- Those on the sea stand on a round islet.

### Other worlds

| World | |
|---|---|
| Drowned World | reaches twice as far, with larger, hilly, wooded islands; eight of each dragon lair instead of two; open sea over the sea dragon's; no trader ship on a hill |
| Igneous Islands | reach twice as far, with larger islands, volcanoes and no ring of sand |
| Tutorial | the village stands as high as before, on the new relief |
| Cursed Skylands | no ponds in the air; the small islands lie closer, 8 blocks apart at least; the land slopes to the dungeons, and rock hangs around what reaches under it |
| Sky Realm, Everdark, Geode Topside's own world, hub, Shadow Tower, Delves | the same |
| Clubs' worlds | the same: `club_lands_keep_their_ground` pins every terraformer's ground as it was before |

### How long a world lives

| | Before | Now |
|---|---|---|
| Adventure worlds, Sky Realm, tutorial | 120 minutes | 20 (`world.lifetime`); who is in one may stay |
| Hub | 120 minutes | it stays |
| A world made beside a full Uber 12 | a seed like any | one chosen for the turn's three lands |

A `world.lifetime` set in the live configuration file wins over the new default.

### Time and load

Measured with `trvctl bench` and `trvctl world regen` on an 8-core PC, beside `main` on the same machine. The numbers
are from a state some hours before this one and have not been taken again. CPU is in percent of one core.

| | Before | Now |
|---|---|---|
| A world made, over some 3 s of CPU in both | 0.3 to 0.5 s | 1.4 to 2.1 s |
| 24 riders, Uber 7 | 37 to 38 % | 32 % |
| 24 riders, Uber 11 | 37 to 38 % | 36 to 37 % |
| 24 riders, **Uber 12** | 14 % | **22 to 24 %** |
| **48 riders** | 38 to 41 % | **42 to 48 %** |
| Memory | | some 10 MB more a world |
| Zones in WORLD_DATA | 13 to 74 | some 1,600, 1,757 at most in 668 worlds: a longer message at each join |

- Since these numbers, a world is made in 1.0 to 1.2 s where it took 4.3 to 5.6 on the same (other) PC: its seed is
  chosen faster, and its Good Karma NPCs are looked for once a player comes near (`npcs.rs`), not at its making.
- With a lifetime of 20 minutes the worlds kept ready (`world.keep_ready`) are made anew every 10 minutes instead of
  every hour: with 4 of them some 14 s of CPU in 10 minutes.
- At most three atlases are made at once, each taking some 150 MB while it is. What is kept between worlds is bounded:
  6 atlases of some 12 MB, 8 recipes, 200 dungeon feet.

### An update, and the way back

- This branch brings no migration.
- An adventure world of an older recipe takes no more players after the update: the next one who comes gets a new world.
- **Going back** has not been tried out. The older program does not know recipe version 6, so it refuses the adventure
  worlds this one made until they expire. `trvctl world regen NAME --yes` makes each of them anew at once.

### What was checked

- Tests: 2,220 had passed and none had failed when the full run was stopped. `libretrvd`'s own had not run by then, nor
  had clippy and `cargo doc`.
- Three tests of `libretrvd` that failed in a run of their own were mended after it: a digest, and two that looked for
  water and a wild plant where the old worlds had them.
- 879 drawn worlds of every level: no land under 10 hexes, no border between lands that clash.
- Not tried: many real players at once, and a client for long past 8,192 blocks from the middle.

An admin's `trvctl world create` and `regen` take a seed as it is, whatever map it makes.

## The steps

1. **The list** (`worlds.rs`, `Recipe::official`): the level's zones from `data/adventure_worlds.yaml` without the rings
   in the middle.
2. **The seed** (`worlds/climate.rs`, `best_seed`): some 45 ms, where it took 180, for the same seeds.
3. **Mending** (`worlds/climate.rs`, `settle`): the starts are placed, borders are bent, small patches join a neighbour,
   and lands whose climates clash are parted. Each hex that changes is one more zone in the list, fixed on it, 2,200 at
   most.
4. **The atlas** (`adventure/shapes/atlas.rs`): a map of the whole world on cells of 32 blocks. Ranges rise, water wears
   them down, and rivers find their way to the sea. It is made when a height is first read; the last 6 are kept.
5. **The relief** (`adventure/shapes/land.rs`): a column's height from the atlas and its land's own forms. The numbers
   of two lands pass into each other over 100 blocks.
6. **Dungeons** (`adventure/dungeons.rs`, `dungeons/foot.rs`).
7. **Lots** (`adventure/lots.rs`): found as the map columns go to a player, no longer all at the start.

## A land's row

`data/shapes/<family>.yaml` has a `land` line for each path. Its keys are described in `shapes/land.rs` (`Land`,
`Forms`). The ones that matter most:

| Key | What it does |
|---|---|
| `rise`, `hills`, `mountains` | how high the lowland lies, and the land's share of the hills and ranges |
| `even`, `pull` | how flat it is kept, and how strongly it holds its height against its neighbours |
| `forms` | what the ground looks like from near: `worn`, `crags`, `downs`, `mounds`, `dunes`, `terraces`, `shelves`, `towers`, `rifts` |
| `rivers` | `own` (they rise in it), `around` (they go around it), `none` |
| `wet`, `frozen`, `snow`, `beach`, `volcano` | ponds, ice on the water, white tops, a sand beach, volcanoes |
| `own` | how much of the biome's captured ground stands on the relief: a `!share`, or `held` for all of it |

The rest of a row stays as it was captured, since a club's land stands on it. What has to differ on the relief is in the
row's `on_relief` block.

## Changing it

- A change of a row changes the ground's digest by itself. A change of the code needs the family's `VERSION`,
  `land::VERSION` or `PLACING_VERSION` raised.
- The acceptance fixtures (`tests/fixtures/biome_acceptance`) keep each captured number as `official`. Where the relief
  departs from it on purpose, `relief` is the number checked.
