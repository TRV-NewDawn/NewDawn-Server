//! Where the adventure worlds' biomes lie beside each other. The client works a world's layout out
//! by itself from the zone list and the seed (`crate::zones`), so trvd may only choose among what
//! both of them read: the noise's scale, the seed and hexes a zone is fixed on. A world's patches
//! are made larger than the official ones ([`NOISE_SCALE`]); of a few seeds the one with the most
//! natural map is taken ([`best_seed`]); and what is left over, small patches and biomes no
//! climate puts side by side, is mended hex by hex ([`settle`]).

use std::collections::{BTreeMap, HashMap, VecDeque};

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

/// A world's hexes, each with its zone.
struct Map<'a> {
    recipe: &'a Recipe,
    layout: ZoneLayout,
    zones: HashMap<Hex, usize>,
    /// The hexes in a fixed order, so that a world is mended the same way every time.
    order: Vec<Hex>,
}

/// A patch: hexes of one biome path side by side.
struct Patch {
    hexes: Vec<Hex>,
    /// Whether it holds a starting hex.
    start: bool,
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
        let order: Vec<Hex> = std::iter::once(Hex::ORIGIN).chain(rings).collect();
        let zones = (order.iter())
            .filter_map(|&hex| Some((hex, layout.zone_of(hex)?)))
            .collect();
        Self {
            recipe,
            layout,
            zones,
            order,
        }
    }

    fn path(&self, hex: Hex) -> Option<&'static str> {
        let zone = &self.recipe.zones[*self.zones.get(&hex)?];
        zone.official.map(|official| official.path.as_str())
    }

    fn climate(&self, hex: Hex) -> Climate {
        let zone = self.zones.get(&hex).map(|&zone| &self.recipe.zones[zone]);
        zone.map_or(Climate::Mild, |zone| Climate::of(zone.biome))
    }

    fn starts(&self, hex: Hex) -> bool {
        (self.zones.get(&hex)).is_some_and(|&zone| self.recipe.zones[zone].role == ZoneRole::Start)
    }

    /// The hexes around `hex` inside the world's edge.
    fn around(&self, hex: Hex) -> impl Iterator<Item = Hex> + '_ {
        const SIDES: [(i32, i32); 6] = [(1, 0), (0, 1), (-1, 1), (-1, 0), (0, -1), (1, -1)];
        (SIDES.into_iter())
            .map(move |(q, r)| Hex::new(hex.q + q, hex.r + r))
            .filter(|hex| self.zones.contains_key(hex))
    }

    /// Its patches, each hex's index among them.
    fn patches(&self) -> (Vec<Patch>, HashMap<Hex, usize>) {
        let (mut patches, mut of) = (Vec::new(), HashMap::new());
        for &first in &self.order {
            if of.contains_key(&first) || !self.zones.contains_key(&first) {
                continue;
            }
            let path = self.path(first);
            let (mut hexes, mut queue) = (Vec::new(), VecDeque::from([first]));
            of.insert(first, patches.len());
            while let Some(hex) = queue.pop_front() {
                hexes.push(hex);
                for next in self.around(hex) {
                    if self.path(next) == path && !of.contains_key(&next) {
                        of.insert(next, patches.len());
                        queue.push_back(next);
                    }
                }
            }
            patches.push(Patch {
                start: hexes.iter().any(|&hex| self.starts(hex)),
                hexes,
            });
        }
        (patches, of)
    }

    /// The patch that lies around `patch`: the one along three quarters of its side or more.
    fn around_it(&self, patch: &Patch, of: &HashMap<Hex, usize>) -> Option<usize> {
        let own = of[&patch.hexes[0]];
        let mut sides: BTreeMap<usize, usize> = BTreeMap::new();
        for &hex in &patch.hexes {
            for next in self.around(hex).filter(|next| of[next] != own) {
                *sides.entry(of[&next]).or_default() += 1;
            }
        }
        let all: usize = sides.values().sum();
        let (&most, &along) = sides.iter().max_by_key(|&(_, &n)| n)?;
        (4 * along >= 3 * all).then_some(most)
    }

    /// Whether `patch` is a spot in the middle of a larger one.
    fn enclosed(&self, patch: &Patch, patches: &[Patch], of: &HashMap<Hex, usize>) -> bool {
        patch.hexes.len() <= MOST_ENCLOSED
            && !patch.start
            && !self.is_sea(patch.hexes[0])
            && (self.around_it(patch, of))
                .is_some_and(|other| patches[other].hexes.len() > 2 * patch.hexes.len())
    }

    /// The hexes that lie beside one of a clashing climate.
    fn clashing(&self) -> Vec<Hex> {
        let beside = |hex: &Hex| {
            let own = self.climate(*hex);
            self.around(*hex)
                .any(|next| own.clashes(self.climate(next)))
        };
        self.order.iter().copied().filter(beside).collect()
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

    /// The hexes about the start `hex` that its own land takes where it lies in none: some
    /// [`START_PATCH`], an uneven blob and no disc.
    fn about_start(&self, hex: Hex, seed: u32) -> Vec<Hex> {
        let uneven = |near: Hex| {
            let draw = mix(u64::from(seed) ^ mix(0xB10B ^ mix(near.q as u64 ^ mix(near.r as u64))));
            // The top bits of a hash: a share of one.
            f64::from(hex.distance(near)) + 1.7 * (draw >> 40) as f64 / (1u64 << 24) as f64
        };
        let mut about: Vec<(f64, Hex)> = (self.order.iter().copied())
            .filter(|&near| near != hex && hex.distance(near) <= 4 && !self.starts(near))
            .map(|near| (uneven(near), near))
            .collect();
        about.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        about.truncate(START_PATCH);
        about.into_iter().map(|(_, near)| near).collect()
    }

    fn is_sea(&self, hex: Hex) -> bool {
        (self.zones.get(&hex)).is_some_and(|&zone| self.recipe.zones[zone].biome == Biome::Isles)
    }

    /// The hexes of land that lie on none of its two largest continents.
    fn adrift(&self) -> usize {
        let (mut seen, mut lands) = (std::collections::HashSet::new(), Vec::new());
        for &first in self.order.iter().filter(|&&hex| !self.is_sea(hex)) {
            if !seen.insert(first) {
                continue;
            }
            let (mut size, mut queue) = (0, vec![first]);
            while let Some(hex) = queue.pop() {
                size += 1;
                queue.extend(
                    self.around(hex)
                        .filter(|&next| !self.is_sea(next) && seen.insert(next)),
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
    fn bent(&self, seed: u32) -> Vec<(Hex, usize)> {
        use crate::adventure::Swell;
        let swing = |axis: u64, at: [f64; 2]| -> f64 {
            let bends = BENDS.iter().zip(0u64..).map(|(&(swing, wave), n)| {
                let salt = mix(u64::from(seed) ^ mix(0xBE4D_0000 ^ n << 8 ^ axis));
                swing * Swell { wave, octaves: 1 }.at(salt, at[0], at[1])
            });
            bends.sum()
        };
        let mut found = Vec::new();
        for &hex in &self.order {
            let far = hex.distance(Hex::ORIGIN);
            let by_start = self.starts(hex) || self.around(hex).any(|next| self.starts(next));
            if by_start || far >= BENT_WITHIN[1] {
                continue;
            }
            let fade = f64::from(far - BENT_WITHIN[0]) / f64::from(BENT_WITHIN[1] - BENT_WITHIN[0]);
            let less = 1.0 - crate::worldgen::smoothstep(fade);
            let at = self.layout.site(hex).map(f64::from);
            let aside = |axis: u64| less * swing(axis, at);
            // Within the world: the conversions are exact enough.
            let from = [(at[0] + aside(1)) as f32, (at[1] + aside(2)) as f32];
            let Some(&zone) = self.zones.get(&self.layout.cell_at(from[0], from[1])) else {
                continue;
            };
            let zone = match self.recipe.zones[zone].role {
                ZoneRole::Biome => Some(zone),
                ZoneRole::Start => self.kin(zone),
                ZoneRole::Edge => None,
            };
            let path = |zone: usize| self.recipe.zones[zone].official.map(|o| o.path.as_str());
            if let Some(zone) = zone.filter(|&zone| path(zone) != self.path(hex)) {
                found.push((hex, zone));
            }
        }
        found
    }

    /// How far it is from a natural map: its clashing hexes, those of its small patches and its
    /// land off the continents.
    fn faults(&self) -> usize {
        let (patches, of) = self.patches();
        let small = |patch: &Patch| self.small(patch) || self.enclosed(patch, &patches, &of);
        let small: usize = (patches.iter().filter(|patch| small(patch)))
            .map(|patch| patch.hexes.len())
            .sum();
        2 * self.clashing().len() + small + self.adrift()
    }

    /// The zone `hexes` had best take: that of the most hexes around them it would clash with none
    /// of, no starting hex's own. None of snow or heat where `mild`.
    fn best_around(&self, hexes: &[Hex], mild: bool) -> Option<usize> {
        let mut sides: BTreeMap<usize, usize> = BTreeMap::new();
        let mut climates = Vec::new();
        for &hex in hexes {
            for next in self.around(hex).filter(|next| !hexes.contains(next)) {
                climates.push(self.climate(next));
                let zone = self.zones[&next];
                if self.recipe.zones[zone].role == ZoneRole::Biome {
                    *sides.entry(zone).or_default() += 1;
                }
            }
        }
        let fits = |zone: usize| {
            let climate = Climate::of(self.recipe.zones[zone].biome);
            !(mild && climate.harsh()) && !climates.iter().any(|&c| climate.clashes(c))
        };
        (sides.into_iter())
            .filter(|&(zone, _)| fits(zone))
            .max_by_key(|&(zone, n)| (n, std::cmp::Reverse(zone)))
            .map(|(zone, _)| zone)
    }

    /// The weighted zone of the starting zone `zone`'s path, or of its biome.
    fn kin(&self, zone: usize) -> Option<usize> {
        let of = |zone: usize| self.recipe.zones[zone].official.map(|o| o.path.as_str());
        let zones = &self.recipe.zones;
        let grows = |&i: &usize| zones[i].role == ZoneRole::Biome;
        (0..zones.len())
            .filter(grows)
            .find(|&i| of(i) == of(zone))
            .or_else(|| {
                (0..zones.len())
                    .filter(grows)
                    .find(|&i| zones[i].biome == zones[zone].biome)
            })
    }
}

/// The hexes of `recipe`'s world of `seed` that take another zone, and which.
fn mended(recipe: &Recipe, seed: u32) -> Vec<(Hex, usize)> {
    let mut map = Map::new(recipe, seed);
    let grown = map.zones.clone();
    let mut changed: BTreeMap<(i32, i32), usize> = BTreeMap::new();
    let mut change = |map: &mut Map<'_>, hexes: &[Hex], zone: usize, most: usize| {
        let new = hexes.iter().filter(|h| !changed.contains_key(&(h.q, h.r)));
        if changed.len() + new.count() > most {
            return false;
        }
        for &hex in hexes.iter().filter(|&&hex| map.zones[&hex] != zone) {
            changed.insert((hex.q, hex.r), zone);
        }
        for &hex in hexes {
            map.zones.insert(hex, zone);
        }
        true
    };
    // A start stands in a patch of its own biome, not alone in another's.
    let starts: Vec<Hex> = (map.order.iter().copied())
        .filter(|&hex| map.starts(hex))
        .collect();
    for hex in starts {
        let (patches, of) = map.patches();
        if patches[of[&hex]].hexes.len() >= LEAST {
            continue;
        }
        if let Some(zone) = map.kin(map.zones[&hex]) {
            let about = map.about_start(hex, seed);
            change(&mut map, &about, zone, MOST_JOINED);
        }
    }
    for (hex, zone) in map.bent(seed) {
        change(&mut map, &[hex], zone, MOST_BENT);
    }
    for _ in 0..10 {
        // Biomes that clash: the smaller patch gives way where it is small, else along its side.
        let (patches, of) = map.patches();
        let mut sides: BTreeMap<usize, Vec<Hex>> = BTreeMap::new();
        for hex in map.clashing() {
            let own = of[&hex];
            let gives = map.around(hex).any(|next| {
                let other = of[&next];
                let size = |at: usize| (patches[at].start, patches[at].hexes.len(), at);
                map.climate(hex).clashes(map.climate(next)) && size(own) < size(other)
            });
            if gives && !map.starts(hex) {
                sides.entry(own).or_default().push(hex);
            }
        }
        let none_clash = sides.is_empty();
        for (patch, side) in sides {
            let patch = &patches[patch];
            let whole = !patch.start && patch.hexes.len() < side.len() + LEAST;
            let hexes = if whole { &patch.hexes } else { &side };
            let mild = map.climate(hexes[0]).harsh();
            if let Some(zone) = map.best_around(hexes, mild) {
                change(&mut map, hexes, zone, MOST_MENDED);
            } else {
                for hex in hexes.clone() {
                    if let Some(zone) = map.best_around(&[hex], mild) {
                        change(&mut map, &[hex], zone, MOST_MENDED);
                    }
                }
            }
        }
        // Small patches join a neighbour.
        let (patches, of) = map.patches();
        let mut small: Vec<&Patch> = (patches.iter())
            .filter(|patch| map.small(patch) || map.enclosed(patch, &patches, &of))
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
    (changed.into_iter())
        .map(|((q, r), zone)| (Hex::new(q, r), zone))
        .filter(|(hex, zone)| grown[hex] != *zone)
        .collect()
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
        let path = own.official.map(|official| official.path.as_str());
        let like = |hex: Hex| map.zones.contains_key(&hex) && map.path(hex) == path;
        // How well a hex suits it, the best first.
        let suits = |hex: Hex| {
            let biome = map.zones.get(&hex).map(|&at| recipe.zones[at].biome);
            if hex.within_two().into_iter().all(like) {
                0
            } else if like(hex) && map.around(hex).all(like) {
                1
            } else if like(hex) {
                2
            } else if biome == Some(own.biome) {
                3
            } else {
                4 + u8::from(map.is_sea(hex))
            }
        };
        let free = |hex: &&Hex| {
            let within = (1..=STARTS_WITHIN).contains(&hex.distance(Hex::ORIGIN));
            within
                && taken
                    .iter()
                    .all(|other| hex.distance(*other) >= STARTS_APART)
        };
        let found = (map.order.iter().filter(free)).min_by_key(|&&hex| (suits(hex), draw(hex)));
        if let Some(&hex) = found {
            recipe.zones[zone].rule = ZoneRule::new(Placement::Fixed, hex.q, hex.r);
            taken.push(hex);
        }
    }
}

/// Mends `recipe` for its world of `seed`: each hex that takes another biome is a zone more, fixed
/// on it, a copy of that biome's.
pub(super) fn settle(recipe: &mut Recipe, seed: u32) {
    scatter_starts(recipe, seed);
    for (hex, zone) in mended(recipe, seed) {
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
    settle(&mut settled, seed);
    let map = Map::new(&settled, seed);
    let (patches, of) = map.patches();
    let small = |patch: &&Patch| map.tiny(patch) || map.enclosed(patch, &patches, &of);
    let mended = settled.zones.len() - recipe.zones.len();
    let left = (
        map.clashing().len(),
        patches.iter().filter(small).count(),
        map.adrift() + mended,
    );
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
        let (patches, _) = map.patches();
        let small = |p: &&Patch| map.tiny(p);
        let fixed = (recipe.zones.iter())
            .filter(|zone| zone.rule.placement == Placement::Fixed && zone.role != ZoneRole::Start);
        (
            map.clashing().len(),
            patches.iter().filter(small).count(),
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
