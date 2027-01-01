//! Where the adventure worlds' biomes lie beside each other. The client works a world's layout out
//! by itself from the zone list and the seed (`crate::zones`), so trvd may only choose among what
//! both of them read: the noise's scale, the seed and hexes a zone is fixed on. A world's patches
//! are made larger than the official ones ([`NOISE_SCALE`]); of a few seeds the one with the most
//! natural map is taken ([`best_seed`]); and what is left over, small patches and biomes no
//! climate puts side by side, is mended hex by hex ([`settle`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::{Biome, Recipe, ZoneRole};
use crate::ground_pool::share_out;
use crate::worldgen::mix;
use crate::zones::{Hex, Placement, ZoneLayout, ZoneRule};

/// The scale of the weighted zones' noise, the official worlds' 300: a patch is then some fourteen
/// times as large in a world four times as large.
pub(super) const NOISE_SCALE: [f32; 2] = [1_150.0, 1_150.0];

/// How many times as far from the middle the land reaches as the official worlds' does.
pub(super) const WIDER: i32 = 2;

/// The least hexes a patch of a biome has.
const LEAST: usize = 10;

/// The least hexes a stretch of sea has inside the land: a smaller one is no sea.
const LEAST_SEA: usize = 16;

/// The largest patch that joins the one lying around it: a biome holds no spot of another in its
/// middle.
const MOST_ENCLOSED: usize = 24;

/// The share of its weight the Lost Isles' sea keeps, so that the land hangs together in
/// continents.
pub(super) const SEA_SHARE: f64 = 0.55;

/// The share of its weight the Peaceful Hills keep: the official lists weigh them up to four times
/// as much as any other land. With it a world holds a third as many patches of them.
pub(super) const PEACEFUL_SHARE: f64 = 0.25;

/// The share of its hexes a patch of the Peaceful Hills keeps ([`Map::given_up`]).
const PEACEFUL_SIZE: f64 = 0.5;

/// The most hexes a world is changed in: each is a zone more in what the client is sent.
const MOST_MENDED: usize = 2_200;

/// The most hexes small patches are mended in: the rest is kept for climates that clash.
const MOST_JOINED: usize = 2_100;

/// The most hexes the biomes' borders are bent in ([`Map::bent`]), the nearest to the middle first.
const MOST_BENT: usize = 1_700;

/// How far the borders swing, in blocks, in long bends and in the coves and tongues on them, and
/// how long those are.
const BENDS: [(f64, f64); 2] = [(900.0, 1_000.0), (360.0, 420.0)];

/// The rings in which the borders are bent, less and less from the first of these on.
const BENT_WITHIN: [i32; 2] = [54, 60];

/// How many hexes a start's own land has where none of its biome's lies about it.
const START_PATCH: usize = 26;

/// The farthest ring a start lies on, and the least hexes between two of them.
const STARTS_WITHIN: i32 = 16;
const STARTS_APART: i32 = 6;

/// How many seeds are compared for a world, and how many of the best of them are mended to see at a
/// time, until one has no fault left.
const SEEDS: u64 = 16;
const MENDED_SEEDS: usize = 4;

/// The noise's scale where few biomes share a world and two that clash are among them (Uber 12's
/// three): wide continents have short borders.
const FEW_SCALE: [f32; 2] = [2_400.0, 2_400.0];

/// The most weighted biomes of such a world, and the share of the sea that keeps them apart beside
/// theirs.
const FEW: usize = 5;
const FEW_SEA: f64 = 0.7;

/// What a biome's climate is, as far as its neighbours are concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Climate {
    /// Snow and ice.
    Frozen,
    /// Desert, lava, jungle.
    Hot,
    /// The Cursed Vale's dead land.
    Cursed,
    /// The Fae Forest's enchanted one, the Cursed Vale's opposite.
    Enchanted,
    /// Any other, the seas' and the made-up lands' too: it lies beside either.
    Mild,
}

impl Climate {
    fn of(biome: Biome) -> Self {
        match biome {
            Biome::Tundra => Self::Frozen,
            Biome::Dragon
            | Biome::Frontier
            | Biome::Dino
            | Biome::VugCerise
            | Biome::VugWeathered
            | Biome::VugHollow => Self::Hot,
            Biome::Undead => Self::Cursed,
            Biome::Fae => Self::Enchanted,
            _ => Self::Mild,
        }
    }

    /// Whether the two never lie side by side.
    fn clashes(self, other: Self) -> bool {
        matches!(
            (self, other),
            (Self::Frozen, Self::Hot)
                | (Self::Hot, Self::Frozen)
                | (Self::Cursed, Self::Enchanted)
                | (Self::Enchanted, Self::Cursed)
        )
    }

    /// Whether it is snow's or heat's, which only a land of neither parts.
    fn harsh(self) -> bool {
        matches!(self, Self::Frozen | Self::Hot)
    }
}

/// A hex of a [`Map`], by its place in [`Map::order`].
type Place = usize;

/// The place of a hex beyond a world's edge, and the patch of a hex that has none yet.
const NONE: u32 = u32::MAX;

/// A world's hexes, each with its zone. They are numbered from the middle on, and what is asked of
/// them time and again is a list by that number: a world is mended in a few milliseconds.
struct Map<'a> {
    recipe: &'a Recipe,
    layout: ZoneLayout,
    /// The hexes in a fixed order, so that a world is mended the same way every time.
    order: Vec<Hex>,
    /// The zone of each.
    zones: Vec<usize>,
    /// The hexes around each, [`NONE`] beyond the edge.
    beside: Vec<[u32; 6]>,
    /// The place of each hex of the square of [`Map::side`] about the middle.
    places: Vec<u32>,
    /// The farthest ring.
    reach: i32,
    /// Of each zone of the recipe a number for its biome path, the same for the same path, and its
    /// climate.
    paths: Vec<usize>,
    climates: Vec<Climate>,
}

/// A patch: hexes of one biome path side by side.
struct Patch {
    hexes: Vec<Place>,
    /// Whether it holds a starting hex.
    start: bool,
}

/// A world's patches, and which of them each hex lies in.
struct Patches {
    all: Vec<Patch>,
    of: Vec<u32>,
}

impl Patches {
    fn of(&self, at: Place) -> usize {
        self.of[at] as usize
    }
}

impl<'a> Map<'a> {
    fn new(recipe: &'a Recipe, seed: u32) -> Self {
        let layout = ZoneLayout::new(&recipe.layout(), seed);
        let edge = (recipe.zones.iter())
            .filter(|zone| zone.role == ZoneRole::Edge)
            .map(|zone| zone.rule.a)
            .min()
            .unwrap_or(0)
            .clamp(0, 64);
        let rings = (1..edge.unsigned_abs()).flat_map(|ring| Hex::ORIGIN.ring(ring));
        let hexes = std::iter::once(Hex::ORIGIN).chain(rings);
        let (order, zones): (Vec<Hex>, Vec<usize>) = hexes
            .filter_map(|hex| Some((hex, layout.zone_of(hex)?)))
            .unzip();
        let mut paths: Vec<usize> = Vec::with_capacity(recipe.zones.len());
        let mut known: HashMap<Option<&str>, usize> = HashMap::new();
        for zone in &recipe.zones {
            let path = zone.official.map(|official| official.path.as_str());
            let next = known.len();
            paths.push(*known.entry(path).or_insert(next));
        }
        let reach = (edge - 1).max(0);
        let mut map = Self {
            recipe,
            layout,
            zones,
            beside: Vec::with_capacity(order.len()),
            places: Vec::new(),
            reach,
            paths,
            climates: recipe
                .zones
                .iter()
                .map(|zone| Climate::of(zone.biome))
                .collect(),
            order,
        };
        map.places = vec![NONE; map.side() * map.side()];
        for at in 0..map.order.len() {
            if let Some(cell) = map.cell(map.order[at]) {
                // A world has some ten thousand hexes.
                map.places[cell] = at as u32;
            }
        }
        for at in 0..map.order.len() {
            const SIDES: [(i32, i32); 6] = [(1, 0), (0, 1), (-1, 1), (-1, 0), (0, -1), (1, -1)];
            let hex = map.order[at];
            let beside = SIDES.map(|(q, r)| {
                let next = map.place(Hex::new(hex.q + q, hex.r + r));
                next.map_or(NONE, |next| next as u32)
            });
            map.beside.push(beside);
        }
        map
    }

    fn side(&self) -> usize {
        2 * self.reach.unsigned_abs() as usize + 1
    }

    /// Where `hex` is in [`Map::places`].
    fn cell(&self, hex: Hex) -> Option<usize> {
        let within = |n: i32| {
            (-self.reach..=self.reach)
                .contains(&n)
                .then(|| (n + self.reach) as usize)
        };
        Some(within(hex.r)? * self.side() + within(hex.q)?)
    }

    /// The place of `hex`, `None` beyond the edge.
    fn place(&self, hex: Hex) -> Option<Place> {
        let place = self.places[self.cell(hex)?];
        (place != NONE).then_some(place as usize)
    }

    fn all(&self) -> std::ops::Range<Place> {
        0..self.order.len()
    }

    fn path(&self, at: Place) -> usize {
        self.paths[self.zones[at]]
    }

    fn climate(&self, at: Place) -> Climate {
        self.climates[self.zones[at]]
    }

    fn starts(&self, at: Place) -> bool {
        self.recipe.zones[self.zones[at]].role == ZoneRole::Start
    }

    /// The hexes around `at` inside the world's edge.
    fn around(&self, at: Place) -> impl Iterator<Item = Place> + '_ {
        let beside = self.beside[at].into_iter().filter(|&next| next != NONE);
        beside.map(|next| next as usize)
    }

    fn patches(&self) -> Patches {
        let (mut all, mut of) = (Vec::new(), vec![NONE; self.order.len()]);
        for first in self.all() {
            if of[first] != NONE {
                continue;
            }
            let (own, path) = (all.len() as u32, self.path(first));
            of[first] = own;
            // Those found and not gone on from yet are at its end.
            let (mut hexes, mut next) = (vec![first], 0);
            while let Some(&at) = hexes.get(next) {
                next += 1;
                for other in self.around(at) {
                    if of[other] == NONE && self.path(other) == path {
                        of[other] = own;
                        hexes.push(other);
                    }
                }
            }
            all.push(Patch {
                start: hexes.iter().any(|&at| self.starts(at)),
                hexes,
            });
        }
        Patches { all, of }
    }

    /// The patch that lies around `patch`: the one along three quarters of its side or more.
    fn around_it(&self, patch: &Patch, patches: &Patches) -> Option<usize> {
        let own = patches.of(patch.hexes[0]);
        let mut sides: BTreeMap<usize, usize> = BTreeMap::new();
        for &at in &patch.hexes {
            for other in self.around(at).map(|next| patches.of(next)) {
                if other != own {
                    *sides.entry(other).or_default() += 1;
                }
            }
        }
        let all: usize = sides.values().sum();
        let (&most, &along) = sides.iter().max_by_key(|&(_, &n)| n)?;
        (4 * along >= 3 * all).then_some(most)
    }

    /// Whether `patch` is a spot in the middle of a larger one.
    fn enclosed(&self, patch: &Patch, patches: &Patches) -> bool {
        patch.hexes.len() <= MOST_ENCLOSED
            && !patch.start
            && !self.is_sea(patch.hexes[0])
            && (self.around_it(patch, patches))
                .is_some_and(|other| patches.all[other].hexes.len() > 2 * patch.hexes.len())
    }

    /// The hexes that lie beside one of a clashing climate.
    fn clashing(&self) -> Vec<Place> {
        let beside = |&at: &Place| {
            let own = self.climate(at);
            self.around(at).any(|next| own.clashes(self.climate(next)))
        };
        self.all().filter(beside).collect()
    }

    /// Whether `patch` is smaller than one of its biome is and may join another: none with a start.
    fn small(&self, patch: &Patch) -> bool {
        self.tiny(patch) && !patch.start
    }

    /// Whether `patch` is smaller than one of its biome is, a start's too.
    fn tiny(&self, patch: &Patch) -> bool {
        let sea = self.is_sea(patch.hexes[0]);
        patch.hexes.len() < if sea { LEAST_SEA } else { LEAST }
    }

    /// The hexes about the start at `start` that its own land takes where it lies in none: some
    /// [`START_PATCH`], an uneven blob and no disc.
    fn about_start(&self, start: Place, seed: u32) -> Vec<Place> {
        let hex = self.order[start];
        let uneven = |near: Hex| {
            let draw = mix(u64::from(seed) ^ mix(0xB10B ^ mix(near.q as u64 ^ mix(near.r as u64))));
            // The top bits of a hash: a share of one.
            f64::from(hex.distance(near)) + 1.7 * (draw >> 40) as f64 / (1u64 << 24) as f64
        };
        let mut about: Vec<(f64, Hex, Place)> = (self.all())
            .map(|at| (self.order[at], at))
            .filter(|&(near, at)| at != start && hex.distance(near) <= 4 && !self.starts(at))
            .map(|(near, at)| (uneven(near), near, at))
            .collect();
        about.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        about.truncate(START_PATCH);
        about.into_iter().map(|(.., at)| at).collect()
    }

    fn is_sea(&self, at: Place) -> bool {
        self.recipe.zones[self.zones[at]].biome == Biome::Isles
    }

    /// The hexes of land that lie on none of its two largest continents.
    fn adrift(&self) -> usize {
        let mut land: Vec<bool> = self.all().map(|at| !self.is_sea(at)).collect();
        let (mut lands, mut queue) = (Vec::new(), Vec::new());
        for first in self.all() {
            if !std::mem::take(&mut land[first]) {
                continue;
            }
            let mut size = 0;
            queue.push(first);
            while let Some(at) = queue.pop() {
                size += 1;
                queue.extend(
                    self.around(at)
                        .filter(|&next| std::mem::take(&mut land[next])),
                );
            }
            lands.push(size);
        }
        lands.sort_unstable();
        lands.iter().rev().skip(2).sum()
    }

    /// The hexes that change where its borders are bent, and the zone each takes. The client's own
    /// patches are cells with straight sides; here each hex takes what lies a wandering way off
    /// from it, so that they get bays and tongues as grown lands have.
    fn bent(&self, seed: u32) -> Vec<(Place, usize)> {
        use crate::adventure::Swell;
        let swing = |axis: u64, at: [f64; 2]| -> f64 {
            let bends = BENDS.iter().zip(0u64..).map(|(&(swing, wave), n)| {
                let salt = mix(u64::from(seed) ^ mix(0xBE4D_0000 ^ n << 8 ^ axis));
                swing * Swell { wave, octaves: 1 }.at(salt, at[0], at[1])
            });
            bends.sum()
        };
        let mut found = Vec::new();
        for (at, &hex) in self.order.iter().enumerate() {
            let far = hex.distance(Hex::ORIGIN);
            let by_start = self.starts(at) || self.around(at).any(|next| self.starts(next));
            if by_start || far >= BENT_WITHIN[1] {
                continue;
            }
            let fade = f64::from(far - BENT_WITHIN[0]) / f64::from(BENT_WITHIN[1] - BENT_WITHIN[0]);
            let less = 1.0 - crate::worldgen::smoothstep(fade);
            let site = self.layout.site(hex).map(f64::from);
            let aside = |axis: u64| less * swing(axis, site);
            // Within the world: the conversions are exact enough.
            let from = [(site[0] + aside(1)) as f32, (site[1] + aside(2)) as f32];
            let Some(from) = self.place(self.layout.cell_at(from[0], from[1])) else {
                continue;
            };
            let zone = match self.recipe.zones[self.zones[from]].role {
                ZoneRole::Biome => Some(self.zones[from]),
                ZoneRole::Start => self.kin(self.zones[from]),
                ZoneRole::Edge => None,
            };
            if let Some(zone) = zone.filter(|&zone| self.paths[zone] != self.path(at)) {
                found.push((at, zone));
            }
        }
        found
    }

    /// The hexes the patches of the Peaceful Hills give up to the lands around them: all but
    /// [`PEACEFUL_SIZE`] of each. The rest stays in one piece, grown unevenly from the starts in it
    /// or else from its innermost hex.
    fn given_up(&self, seed: u32) -> Vec<Place> {
        let patches = self.patches();
        let peaceful =
            |patch: &&Patch| self.recipe.zones[self.zones[patch.hexes[0]]].biome == Biome::Peaceful;
        let mut given = Vec::new();
        for patch in patches.all.iter().filter(peaceful) {
            let own = patches.of(patch.hexes[0]);
            let within = |at: Place| self.around(at).filter(|&next| patches.of(next) == own);
            // A patch has some hundred hexes: the conversions are exact.
            let keeps = ((patch.hexes.len() as f64 * PEACEFUL_SIZE).ceil() as usize).max(LEAST);
            let mut from: Vec<Place> = (patch.hexes.iter().copied())
                .filter(|&at| self.starts(at))
                .collect();
            if from.is_empty() {
                // Its border peeled off hex by hex, the last one left.
                let mut left: BTreeSet<Place> = patch.hexes.iter().copied().collect();
                while let Some(&first) = left.first() {
                    let inner: BTreeSet<Place> = (left.iter().copied())
                        .filter(|&at| {
                            self.beside[at]
                                .iter()
                                .all(|&n| left.contains(&(n as usize)))
                        })
                        .collect();
                    if inner.is_empty() {
                        from.push(first);
                        break;
                    }
                    left = inner;
                }
            }
            // The nearest first, each step of a length of its own.
            let step = |at: Place| 10 + (mix(u64::from(seed) ^ mix(0x9EAC ^ at as u64)) % 14);
            let mut next: BTreeSet<(u64, Place)> = from.iter().map(|&at| (0, at)).collect();
            let mut kept: BTreeSet<Place> = BTreeSet::new();
            while let Some((far, at)) = next.pop_first() {
                if kept.len() >= keeps.max(from.len()) {
                    break;
                }
                if kept.insert(at) {
                    next.extend(within(at).map(|near| (far + step(near), near)));
                }
            }
            given.extend(patch.hexes.iter().filter(|&at| !kept.contains(at)));
        }
        given
    }

    /// How far it is from a natural map: its clashing hexes, those of its small patches and its
    /// land off the continents.
    fn faults(&self) -> usize {
        let patches = self.patches();
        let small = |patch: &Patch| self.small(patch) || self.enclosed(patch, &patches);
        let small: usize = (patches.all.iter().filter(|patch| small(patch)))
            .map(|patch| patch.hexes.len())
            .sum();
        2 * self.clashing().len() + small + self.adrift()
    }

    /// What is left of its faults once it is mended: its clashing hexes, its small patches, and its
    /// land off the continents.
    fn left(&self) -> (usize, usize, usize) {
        let patches = self.patches();
        let small = |patch: &&Patch| self.tiny(patch) || self.enclosed(patch, &patches);
        (
            self.clashing().len(),
            patches.all.iter().filter(small).count(),
            self.adrift(),
        )
    }

    /// The zone `hexes` had best take: that of the most hexes around them it would clash with none
    /// of, no starting hex's own. None of snow or heat where `mild`.
    fn best_around(&self, hexes: &[Place], mild: bool) -> Option<usize> {
        // Of more than a few it is faster to look them up.
        let many = (hexes.len() > 8).then(|| {
            let mut own = vec![false; self.order.len()];
            hexes.iter().for_each(|&at| own[at] = true);
            own
        });
        let own = |at: Place| {
            many.as_ref()
                .map_or_else(|| hexes.contains(&at), |own| own[at])
        };
        let mut sides: BTreeMap<usize, usize> = BTreeMap::new();
        let mut climates: Vec<Climate> = Vec::new();
        for &at in hexes {
            for next in self.around(at).filter(|&next| !own(next)) {
                let climate = self.climate(next);
                if !climates.contains(&climate) {
                    climates.push(climate);
                }
                let zone = self.zones[next];
                if self.recipe.zones[zone].role == ZoneRole::Biome {
                    *sides.entry(zone).or_default() += 1;
                }
            }
        }
        let fits = |zone: usize| {
            let climate = self.climates[zone];
            !(mild && climate.harsh()) && !climates.iter().any(|&c| climate.clashes(c))
        };
        (sides.into_iter())
            .filter(|&(zone, _)| fits(zone))
            .max_by_key(|&(zone, n)| (n, std::cmp::Reverse(zone)))
            .map(|(zone, _)| zone)
    }

    /// The zone that the hex `at` of the Peaceful Hills takes of those of `lands`, hexes around it:
    /// the one of the most of them that clashes with none.
    fn taken_by(&self, at: Place, lands: &[Place]) -> Option<usize> {
        let around: Vec<Climate> = self.around(at).map(|next| self.climate(next)).collect();
        let mut sides: BTreeMap<usize, usize> = BTreeMap::new();
        for &land in lands {
            let zone = self.zones[land];
            let grows = self.recipe.zones[zone].role == ZoneRole::Biome;
            if grows && !around.iter().any(|&c| self.climates[zone].clashes(c)) {
                *sides.entry(zone).or_default() += 1;
            }
        }
        (sides.into_iter())
            .max_by_key(|&(zone, n)| (n, std::cmp::Reverse(zone)))
            .map(|(zone, _)| zone)
    }

    /// The weighted zone of the starting zone `zone`'s path, or of its biome.
    fn kin(&self, zone: usize) -> Option<usize> {
        let zones = &self.recipe.zones;
        let grows = |&i: &usize| zones[i].role == ZoneRole::Biome;
        (0..zones.len())
            .filter(grows)
            .find(|&i| self.paths[i] == self.paths[zone])
            .or_else(|| {
                (0..zones.len())
                    .filter(grows)
                    .find(|&i| zones[i].biome == zones[zone].biome)
            })
    }
}

/// The hexes of `recipe`'s world of `seed` that take another zone, and which; with the map as it is
/// then.
fn mended(recipe: &Recipe, seed: u32) -> (Vec<(Hex, usize)>, Map<'_>) {
    let mut map = Map::new(recipe, seed);
    let grown = map.zones.clone();
    // The zone of each hex that was changed, and how many those are.
    let mut changed: Vec<Option<usize>> = vec![None; map.order.len()];
    let mut count = 0;
    let mut change = |map: &mut Map<'_>, hexes: &[Place], zone: usize, most: usize| {
        let new = hexes.iter().filter(|&&at| changed[at].is_none());
        if count + new.count() > most {
            return;
        }
        for &at in hexes {
            if map.zones[at] != zone {
                count += usize::from(changed[at].replace(zone).is_none());
                map.zones[at] = zone;
            }
        }
    };
    // A start stands in a patch of its own biome, not alone in another's.
    let starts: Vec<Place> = map.all().filter(|&at| map.starts(at)).collect();
    for start in starts {
        let patches = map.patches();
        if patches.all[patches.of(start)].hexes.len() >= LEAST {
            continue;
        }
        if let Some(zone) = map.kin(map.zones[start]) {
            let about = map.about_start(start, seed);
            change(&mut map, &about, zone, MOST_JOINED);
        }
    }
    // What the Peaceful Hills give up goes to the lands around them, from outside in.
    let mut given = map.given_up(seed);
    while !given.is_empty() {
        let takes = |&at: &Place| {
            let others = map.around(at).filter(|next| !given.contains(next));
            let lands: Vec<Place> = others
                .filter(|&next| map.recipe.zones[map.zones[next]].biome != Biome::Peaceful)
                .collect();
            map.taken_by(at, &lands).map(|zone| (at, zone))
        };
        let taken: Vec<(Place, usize)> = given.iter().filter_map(takes).collect();
        if taken.is_empty() {
            break;
        }
        for &(at, zone) in &taken {
            change(&mut map, &[at], zone, MOST_JOINED);
        }
        given.retain(|at| !taken.iter().any(|(other, _)| other == at));
    }
    for (at, zone) in map.bent(seed) {
        change(&mut map, &[at], zone, MOST_BENT);
    }
    for _ in 0..10 {
        // Biomes that clash: the smaller patch gives way where it is small, else along its side.
        let patches = map.patches();
        let mut sides: BTreeMap<usize, Vec<Place>> = BTreeMap::new();
        for at in map.clashing() {
            let own = patches.of(at);
            let gives = map.around(at).any(|next| {
                let other = patches.of(next);
                let size = |of: usize| (patches.all[of].start, patches.all[of].hexes.len(), of);
                map.climate(at).clashes(map.climate(next)) && size(own) < size(other)
            });
            if gives && !map.starts(at) {
                sides.entry(own).or_default().push(at);
            }
        }
        let none_clash = sides.is_empty();
        for (patch, side) in sides {
            let patch = &patches.all[patch];
            let whole = !patch.start && patch.hexes.len() < side.len() + LEAST;
            let hexes = if whole { &patch.hexes } else { &side };
            let mild = map.climate(hexes[0]).harsh();
            if let Some(zone) = map.best_around(hexes, mild) {
                change(&mut map, hexes, zone, MOST_MENDED);
            } else {
                for &at in hexes {
                    if let Some(zone) = map.best_around(&[at], mild) {
                        change(&mut map, &[at], zone, MOST_MENDED);
                    }
                }
            }
        }
        // Small patches join a neighbour.
        let patches = map.patches();
        let mut small: Vec<&Patch> = (patches.all.iter())
            .filter(|patch| map.small(patch) || map.enclosed(patch, &patches))
            .collect();
        small.sort_by_key(|patch| patch.hexes.len());
        let none_small = small.is_empty();
        for patch in small {
            if let Some(zone) = map.best_around(&patch.hexes, false) {
                change(&mut map, &patch.hexes, zone, MOST_JOINED);
            }
        }
        if none_clash && none_small {
            break;
        }
    }
    let mut mended: Vec<(Hex, usize)> = (changed.iter().enumerate())
        .filter_map(|(at, zone)| Some((map.order[at], zone.filter(|&zone| grown[at] != zone)?)))
        .collect();
    mended.sort_unstable_by_key(|&(hex, _)| hex);
    (mended, map)
}

/// Puts each starting zone of `recipe` somewhere of its own in the world of `seed`: in the middle
/// of a patch of its biome where there is one, else on any land, within [`STARTS_WITHIN`] rings of
/// the middle and [`STARTS_APART`] hexes from the others. The official ones lie on the same hexes
/// in every world, so that all their maps look alike about the arrival.
fn scatter_starts(recipe: &mut Recipe, seed: u32) {
    let starts: Vec<usize> = (0..recipe.zones.len())
        .filter(|&zone| recipe.zones[zone].role == ZoneRole::Start)
        .collect();
    // The lands as they lie without the starts.
    let mut bare = recipe.clone();
    for (&zone, away) in starts.iter().zip(10_000..) {
        bare.zones[zone].rule = ZoneRule::new(Placement::Fixed, away, 0);
    }
    let map = Map::new(&bare, seed);
    let draw =
        |hex: Hex| mix(u64::from(seed) ^ mix(0x57A2_7500 ^ mix(hex.q as u64 ^ mix(hex.r as u64))));
    let mut taken: Vec<Hex> = Vec::new();
    for zone in starts {
        let own = &recipe.zones[zone];
        let like = |at: Place| map.path(at) == map.paths[zone];
        let lies = |hex: Hex| map.place(hex).is_some_and(like);
        // How well a hex suits it, the best first.
        let suits = |at: Place| {
            if map.order[at].within_two().into_iter().all(lies) {
                0
            } else if like(at) && map.around(at).all(like) {
                1
            } else if like(at) {
                2
            } else if recipe.zones[map.zones[at]].biome == own.biome {
                3
            } else {
                4 + u8::from(map.is_sea(at))
            }
        };
        let free = |&at: &Place| {
            let hex = map.order[at];
            let within = (1..=STARTS_WITHIN).contains(&hex.distance(Hex::ORIGIN));
            within
                && taken
                    .iter()
                    .all(|other| hex.distance(*other) >= STARTS_APART)
        };
        let found = (map.all().filter(free)).min_by_key(|&at| (suits(at), draw(map.order[at])));
        if let Some(hex) = found.map(|at| map.order[at]) {
            recipe.zones[zone].rule = ZoneRule::new(Placement::Fixed, hex.q, hex.r);
            taken.push(hex);
        }
    }
}

/// Mends `recipe` for its world of `seed`: each hex that takes another biome is a zone more, fixed
/// on it, a copy of that biome's.
pub(super) fn settle(recipe: &mut Recipe, seed: u32) {
    scatter_starts(recipe, seed);
    let (hexes, _) = mended(recipe, seed);
    fix(recipe, hexes);
}

/// Fixes the zones of `recipe` on the hexes that take them.
fn fix(recipe: &mut Recipe, hexes: Vec<(Hex, usize)>) {
    for (hex, zone) in hexes {
        let mut fixed = recipe.zones[zone].clone();
        fixed.rule = ZoneRule::new(Placement::Fixed, hex.q, hex.r);
        recipe.zones.push(fixed);
    }
}

/// Whether two that clash lie side by side in `recipe`, a world of few biomes: too few others grow
/// between them to keep them apart.
pub(super) fn needs_sea(recipe: &Recipe) -> bool {
    let grows = |zone: &&super::ZoneRecipe| {
        zone.role == ZoneRole::Biome && zone.rule.placement == Placement::Weighted
    };
    let climates: Vec<Climate> = (recipe.zones.iter().filter(grows))
        .map(|zone| Climate::of(zone.biome))
        .collect();
    let clash = |&one: &Climate| climates.iter().any(|&other| one.clashes(other));
    climates.len() <= FEW && climates.iter().any(clash)
}

/// Whether `recipe` has starts in `biome` and nothing of it that grows: each would lie alone in its
/// one hex.
pub(super) fn lone_starts(recipe: &Recipe, biome: Biome) -> bool {
    let mut own = recipe.zones.iter().filter(|zone| zone.biome == biome);
    let grows = |zone: &super::ZoneRecipe| zone.rule.placement == Placement::Weighted;
    own.clone().any(|zone| zone.role == ZoneRole::Start) && !own.any(grows)
}

/// Makes `recipe`, one that [`needs_sea`], a world of wide lands with a sea between them: its own
/// Lost Isles, else `sea`, theirs of another level.
pub(super) fn part(recipe: &mut Recipe, sea: super::ZoneRecipe) {
    let weighted = |zone: &super::ZoneRecipe| {
        zone.role == ZoneRole::Biome && zone.rule.placement == Placement::Weighted
    };
    recipe.noise_scale = FEW_SCALE;
    let is_sea = |zone: &super::ZoneRecipe| zone.biome == Biome::Isles;
    if !recipe
        .zones
        .iter()
        .any(|zone| weighted(zone) && is_sea(zone))
    {
        recipe.zones.push(sea);
    }
    let lands = |zone: &&super::ZoneRecipe| weighted(zone) && !is_sea(zone);
    let land: i32 = recipe
        .zones
        .iter()
        .filter(lands)
        .map(|zone| zone.rule.a)
        .sum();
    for zone in recipe
        .zones
        .iter_mut()
        .filter(|zone| weighted(zone) && is_sea(zone))
    {
        // A weight of a few hundred: the conversion is exact.
        zone.rule.a = (f64::from(land) * FEW_SEA) as i32;
    }
}

/// `recipe` mended for its world of `seed`, and how far it is from a natural map then: its clashing
/// hexes, its small patches, and its land off the continents with the hexes mended.
fn left_over(recipe: &Recipe, seed: u32) -> ((usize, usize, usize), Recipe) {
    let mut settled = recipe.clone();
    scatter_starts(&mut settled, seed);
    let (hexes, map) = mended(&settled, seed);
    let (clashing, small, adrift) = map.left();
    let left = (clashing, small, adrift + hexes.len());
    fix(&mut settled, hexes);
    (left, settled)
}

/// Of [`SEEDS`] seeds from `drawn` on, `drawn` the first, the one with the most natural map once it
/// is mended, those that need the least mending first; with the recipe mended for it ([`settle`]).
pub(super) fn best_seed(recipe: &Recipe, drawn: u32) -> (u32, Recipe) {
    let seeds: Vec<u32> = (0..SEEDS)
        .map(|n| match n {
            0 => drawn,
            // The low 32 bits of a hash.
            n => mix(u64::from(drawn) ^ mix(n)) as u32,
        })
        .collect();
    let faults = share_out(&seeds, |&seed| Map::new(recipe, seed).faults());
    let mut ranked: Vec<(usize, u32)> = faults.into_iter().zip(seeds).collect();
    ranked.sort_by_key(|&(faults, _)| faults);
    let mut best: Option<((usize, usize, usize), Recipe, u32)> = None;
    for few in ranked.chunks(MENDED_SEEDS) {
        let left = share_out(few, |&(_, seed)| left_over(recipe, seed));
        let found =
            (left.into_iter().zip(few)).map(|((left, made), &(_, seed))| (left, made, seed));
        best = best.into_iter().chain(found).min_by_key(|(left, ..)| *left);
        // The next few only where a border or a small patch is left in all of these.
        if matches!(best, Some(((0, 0, _), ..))) {
            break;
        }
    }
    best.map_or_else(
        || (drawn, recipe.clone()),
        |(_, settled, seed)| (seed, settled),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worlds::{TierWorld, ZoneLevel};

    /// The world of `tier` and `seed` as the client lays it out: its clashing hexes, its small
    /// patches and how many zones it has fixed.
    fn read(tier: u8, seed: u32) -> (usize, usize, usize) {
        let world = TierWorld::new(ZoneLevel::new(tier).unwrap(), seed);
        let recipe = world.recipe().unwrap();
        let map = Map::new(&recipe, seed);
        let patches = map.patches();
        let small = |p: &&Patch| map.tiny(p);
        let fixed = (recipe.zones.iter())
            .filter(|zone| zone.rule.placement == Placement::Fixed && zone.role != ZoneRole::Start);
        (
            map.clashing().len(),
            patches.all.iter().filter(small).count(),
            fixed.count(),
        )
    }

    #[test]
    fn climates_keep_apart_in_patches_of_a_size() {
        for tier in [0, 3, 7, 9, 10, 12, 15] {
            for drawn in [7, 4_242, 99_001] {
                let world = TierWorld::new(ZoneLevel::new(tier).unwrap(), drawn);
                let seed = world.natural().seed;
                let (clashing, small, fixed) = read(tier, seed);
                assert_eq!(clashing, 0, "tier {tier} seed {seed}");
                assert_eq!(small, 0, "tier {tier} seed {seed}: small patches");
                assert!(fixed <= MOST_MENDED);
            }
        }
    }

    /// No world is laid out about its middle as another: its starts lie on hexes of their own,
    /// nothing but the edge grows in rings, and its borders are bent.
    #[test]
    fn no_two_worlds_share_a_scheme() {
        for tier in [0, 1, 2, 3, 10] {
            let mut arrivals = std::collections::HashSet::new();
            for drawn in 1..=6 {
                let world = TierWorld::new(ZoneLevel::new(tier).unwrap(), drawn * 7_919).natural();
                let recipe = world.recipe().unwrap();
                recipe.validate().unwrap();
                arrivals.insert(recipe.spawn_hex(world.seed));
                for zone in &recipe.zones {
                    let rule = zone.rule;
                    match rule.placement {
                        Placement::Ring => assert_eq!(zone.role, ZoneRole::Edge, "tier {tier}"),
                        Placement::Weighted => assert_eq!(rule.b, 0, "tier {tier}"),
                        _ => {}
                    }
                }
                let bent = (recipe.zones.iter())
                    .filter(|zone| {
                        zone.rule.placement == Placement::Fixed && zone.role == ZoneRole::Biome
                    })
                    .count();
                assert!(bent > 500, "tier {tier}: {bent} hexes bent");
            }
            assert!(arrivals.len() >= 5, "tier {tier}: {arrivals:?}");
        }
    }

    #[test]
    fn the_cursed_vale_and_the_fae_forest_are_opposites() {
        let clash = |a, b| Climate::of(a).clashes(Climate::of(b));
        assert!(clash(Biome::Undead, Biome::Fae) && clash(Biome::Fae, Biome::Undead));
        for other in [Biome::Tundra, Biome::Dragon, Biome::Highlands, Biome::Isles] {
            assert!(!clash(Biome::Undead, other) && !clash(Biome::Fae, other));
        }
        assert!(!clash(Biome::Undead, Biome::Undead) && !clash(Biome::Fae, Biome::Fae));
    }

    #[test]
    fn worlds_are_mended_the_same_way_again() {
        let world = TierWorld::new(ZoneLevel::new(12).unwrap(), 21);
        assert_eq!(world.recipe().unwrap(), world.recipe().unwrap());
    }
}
