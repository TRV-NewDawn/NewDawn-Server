//! The depths' five-star dungeons, which stand in place of most large ones at Uber 12: the
//! Colosseum of Despair and the Kraken Zephyr. A crew of forty stands in one from the start. Its
//! console starts five rooms at once: two bosses, and in each other room an assault of three calls
//! or a lesser boss. An assault's calls wait for a player to strike its skulls. Each room leaves a small chest, and the last one a Rune Vault where the
//! console stood, with a tiny quest's offer beside it. Seen in 312 runs.
//!
//! And the Geode Topside's own eleven, at every level, whose run is the same but for its crew, its
//! rooms, its time and its end: two bosses with a large chest each, three rooms of an assault or a
//! swarm with a small one each, and no vault. Seen in 242.
//!
//! The run itself is the Sundered Uplands' ([`crate::skulls`]), of one round. No run was seen to
//! reach the end of its time; the console standing again then is chosen here.

use std::sync::Arc;
use std::time::{Duration, Instant};

use libretrv_content::dungeon::Kit;

use crate::dungeon_runs::{ChestRole, Prop, RunKey, RunProp, stand};
use crate::dungeons::{KitClass, PlacedDungeon, Spot};
use crate::events::{EntityId, Outgoing, SessionId, WorldEvent};
use crate::instance::{Cleared, Instance, spot_draw as draw};
use crate::mobs::MobRole;
use crate::skulls::{FiveStarRole, FiveStarRoomKind, Skulls, Wave};

/// A five-star dungeon of the depths or of the Topside.
#[derive(Debug, PartialEq, Eq)]
pub struct Site {
    /// The last part of its kit's name.
    name: &'static str,
    /// Whether it is one of the Topside's own.
    pub(crate) topside: bool,
    /// How many its crew is.
    crew: usize,
    /// How long a run may take, by the clock the client is told.
    seconds: u64,
}

const fn depths(name: &'static str) -> Site {
    Site {
        name,
        topside: false,
        crew: 40,
        seconds: 300,
    }
}

const fn topside(name: &'static str, crew: usize, seconds: u64) -> Site {
    Site {
        name,
        topside: true,
        crew,
        seconds,
    }
}

/// Them all. The time of `hangcave` and `shatteredobservatory`, which none was seen to tell, is a
/// guess: most others'.
const SITES: [Site; 13] = [
    depths("colosseum_of_despair"),
    depths("kraken_zephyr"),
    topside("ancientsrest", 30, 210),
    topside("biodomes", 30, 200),
    topside("crownkeep", 40, 180),
    topside("flower", 40, 180),
    topside("forge", 40, 180),
    topside("geosky", 30, 180),
    topside("hangcave", 30, 180),
    topside("shatteredobservatory", 30, 180),
    topside("timeprison", 30, 180),
    topside("undertowkraken", 40, 180),
    topside("walledkeep", 30, 180),
];

/// The folder of the Topside's kits in the dungeon archive.
const TOPSIDE_KITS: &str = "geode/dungeon_fivestar/";

/// The share of its crew that is promoted: 142 of 6,461.
const PROMOTED: f64 = 0.022;

/// The Topside's crew, by births.
const TOPSIDE_CREW: [(&str, u32); 4] = [
    ("foxspirit_shadowfish", 2869),
    ("pentapod_shadowcaster", 2247),
    ("moray_shadowmage", 1329),
    ("biped_crabwarrior", 660),
];

/// The share of it that is promoted: 187 of 7,105.
const TOPSIDE_PROMOTED: f64 = 0.026;

/// The Topside's bosses, by their quests.
const TOPSIDE_BOSSES: [(&str, u32); 2] = [
    ("npc/moray_shadowmage", 378),
    ("npc/pentapod_shadowcaster", 149),
];

/// The two that come with each once it fights.
const TOPSIDE_ADDS: [&str; 2] = ["npc/foxspirit_shadowfish"; 2];

/// The Topside's other rooms, by their quests.
const TOPSIDE_ROOMS: [(&str, u32); 3] = [("crabs", 428), ("foxes", 260), ("swarm", 108)];

/// The Topside's two assaults: each call's crab warriors and foxes.
const TOPSIDE_CALLS: [[(usize, usize); 2]; 2] = [[(2, 1), (2, 2)], [(0, 3), (0, 4)]];

/// Its crew, by how many of 162 whole crews each was.
const CREW_KINDS: [(&str, u32); 14] = [
    ("depths/biped_tail_depths_fire", 695),
    ("depths/biped_tail_depths_air", 690),
    ("depths/biped_tail_depths_water", 644),
    ("depths/blastflower_depths_fire", 608),
    ("depths/clam_depths_air", 550),
    ("depths/crab_depths_water", 522),
    ("depths/fae_depths_water", 463),
    ("depths/dragonfly_depths_fire", 450),
    ("depths/floateye_depths_water", 398),
    ("shadow_knight", 384),
    ("depths/iguana_depths_air", 339),
    ("depths/observer_depths_air", 305),
    ("depths/pentapod_depths_fire", 251),
    ("depths/soulthief_depths_fire", 181),
];

/// The bosses of its first two rooms, by births.
const BOSSES: [(&str, u32); 3] = [
    ("npc/depths/biped_tail_depths_air_boss", 310),
    ("npc/depths/clam_depths_fire_boss", 210),
    ("npc/depths/crab_depths_water_boss", 77),
];

/// Its lesser bosses, by births.
const MINI_BOSSES: [(&str, u32); 3] = [
    ("npc/depths/clam_depths_air", 179),
    ("npc/depths/crab_depths_water", 121),
    ("npc/depths/biped_tail_depths_fire", 66),
];

/// How often one of its other three rooms is an assault.
const ASSAULTS: f64 = 0.6;

/// Its two assaults, half of the rooms each: the prefabs of the first three calls and how many
/// each brings. The fourth brings two of each.
const CALLS: [[(&str, usize); 3]; 2] = [
    [
        ("npc/depths/biped_tail_depths_fire", 2),
        ("npc/depths/biped_tail_depths_water", 3),
        ("npc/depths/biped_tail_depths_air", 4),
    ],
    [
        ("npc/depths/iguana_depths_air", 3),
        ("npc/depths/pentapod_depths_fire", 3),
        ("npc/depths/floateye_depths_water", 3),
    ],
];

/// The tiny quest's offer its end leaves, and where from its console.
const OFFER: &str = "gameplay/tinyquest/offer_5star";
const OFFER_AT: [f32; 3] = [1.0, 0.0, 1.0];
const TOPSIDE_OFFER_AT: [f32; 3] = [0.0, 0.0, -1.0];

/// The one `kit` is.
pub(crate) fn site(kit: &Kit) -> Option<&'static Site> {
    let (topside, name) = match kit.name.strip_prefix(TOPSIDE_KITS) {
        Some(name) => (true, name),
        None => (false, kit.name.as_str()),
    };
    let mut sites = SITES.iter();
    sites.find(|site| site.topside == topside && site.name == name)
}

/// The one of `kinds` at `part` of their weights.
fn pick(kinds: &[(&'static str, u32)], part: f64) -> &'static str {
    let mut left = part * f64::from(kinds.iter().map(|(_, weight)| weight).sum::<u32>());
    let found = kinds.iter().find(|(_, weight)| {
        left -= f64::from(*weight);
        left < 0.0
    });
    found.or(kinds.last()).map_or("", |(kind, _)| kind)
}

/// The quests of the bosses, by their prefabs; a Topside's assaults, swarm and bosses are named by
/// [`Site::quest`]. One holds the original's own misspelling.
const BOSS_QUESTS: [(&str, &str); 8] = [
    (
        "npc/depths/biped_tail_depths_air_boss",
        "quest_kill_biped_tail_depths_air_dungeon_5star",
    ),
    (
        "npc/depths/clam_depths_fire_boss",
        "quest_kill_clam_depths_fire_dungeon_5star",
    ),
    (
        "npc/depths/crab_depths_water_boss",
        "quest_kill_crab_depths_water_dunegon_5star",
    ),
    ("npc/depths/clam_depths_air", "quest_kill_clam_depths_air"),
    (
        "npc/depths/crab_depths_water",
        "quest_kill_crab_depths_water",
    ),
    (
        "npc/depths/biped_tail_depths_fire",
        "quest_kill_biped_tail_depths_fire",
    ),
    ("npc/moray_shadowmage", "quest_kill_moraymage_dungeon_5star"),
    (
        "npc/pentapod_shadowcaster",
        "quest_kill_pentapod_dungeon_5star",
    ),
];

/// The names of the quests of the rooms with no boss, and of the runs themselves.
pub(crate) fn quest_names() -> impl Iterator<Item = String> {
    let bosses = BOSS_QUESTS.iter().map(|(_, quest)| (*quest).to_owned());
    let rooms = [&SITES[0], &SITES[2]].into_iter().flat_map(|site| {
        let kinds = [FiveStarRoomKind::Assault(0), FiveStarRoomKind::Assault(1)].into_iter();
        let swarm = site.topside.then_some(FiveStarRoomKind::Swarm);
        kinds.chain(swarm).filter_map(|kind| site.quest(kind))
    });
    let rooms = rooms.map(str::to_owned);
    (bosses.chain(rooms)).chain(SITES.iter().map(Site::master_quest))
}

impl Site {
    /// The name of the quest of a room of `kind`.
    pub(crate) fn quest(&self, kind: FiveStarRoomKind) -> Option<&'static str> {
        match (kind, self.topside) {
            (FiveStarRoomKind::Depths(prefab, _), _) => {
                let mut quests = BOSS_QUESTS.iter();
                quests
                    .find(|(boss, _)| *boss == prefab)
                    .map(|(_, name)| *name)
            }
            (FiveStarRoomKind::Assault(0), true) => Some("quest_assault_crabwarrior_5star"),
            (FiveStarRoomKind::Assault(_), true) => {
                Some("quest_assault_foxspirit_shadowfish_5star")
            }
            (FiveStarRoomKind::Assault(0), false) => Some("quest_assault_biped_tail_depths"),
            (FiveStarRoomKind::Assault(_), false) => Some("quest_assault_depths_fish"),
            (FiveStarRoomKind::Swarm, true) => Some("quest_swarm_crabwarrior_5star"),
            _ => None,
        }
    }

    /// The name of the whole run's quest.
    fn master_quest(&self) -> String {
        match self.name {
            "colosseum_of_despair" => "quest_maxuber_fivestar_colosseum".to_owned(),
            "kraken_zephyr" => "quest_maxuber_fivestar_kraken".to_owned(),
            "ancientsrest" => "quest_geode_fivestar_ancientrest".to_owned(),
            name => format!("quest_geode_fivestar_{name}"),
        }
    }

    /// How long a run may take.
    pub(crate) fn limit(&self) -> Duration {
        Duration::from_secs(self.seconds)
    }

    /// The tags of everything born in one, before the land's.
    pub(crate) fn tags(&self) -> &'static [&'static str] {
        if self.topside {
            &["topsideFivestarNPC", "5star_npc"]
        } else {
            &["5star_npc"]
        }
    }

    /// The chest that a room of `kind` leaves.
    pub(crate) fn chest(&self, kind: FiveStarRoomKind) -> Prop {
        match kind {
            FiveStarRoomKind::Depths(_, MobRole::DepthsBoss) if self.topside => {
                Prop::TopsideBossChest
            }
            _ => Prop::DepthsSubChest,
        }
    }
}

/// Where the crew of `site` stands in `dungeon`: spread over its enemy spots.
pub(crate) fn crew_spots(site: &Site, dungeon: &PlacedDungeon) -> Vec<[i32; 3]> {
    let spots = dungeon.spots().into_iter();
    let all: Vec<[i32; 3]> = spots
        .filter(|(spot, _)| *spot == Spot::Enemy)
        .map(|(_, at)| at)
        .collect();
    let count = all.len().min(site.crew);
    (0..count).map(|i| all[i * all.len() / count]).collect()
}

/// The prefab of the crew's mob at `at`, in the `npc` folder, and whether it is promoted.
pub(crate) fn crew(site: &Site, at: [i32; 3]) -> (&'static str, bool) {
    let (kinds, promoted) = if site.topside {
        (&TOPSIDE_CREW[..], TOPSIDE_PROMOTED)
    } else {
        (&CREW_KINDS[..], PROMOTED)
    };
    let kind = pick(kinds, draw(at, 0xDE_0001));
    (kind, draw(at, 0xDE_0002) < promoted)
}

/// The run's five rooms among its quest spots `quests` and its boss spots `bosses`. The Topside's
/// two bosses take boss spots, where a kit has any, and its other rooms quest spots: so in all 76
/// recorded runs of the seven kits that have both.
pub(crate) fn rooms(
    site: &Site,
    quests: &[[i32; 3]],
    bosses: &[[i32; 3]],
) -> Vec<([i32; 3], FiveStarRoomKind)> {
    let shuffled = |spots: &[[i32; 3]]| {
        let mut spots = spots.to_vec();
        spots.sort_by(|&a, &b| draw(a, 0xDE_0003).total_cmp(&draw(b, 0xDE_0003)));
        spots
    };
    let mut ranked = shuffled(quests);
    if site.topside {
        let mut bosses = shuffled(bosses);
        let left = bosses.split_off(bosses.len().min(2));
        bosses.append(&mut ranked);
        bosses.extend(left);
        ranked = bosses;
    }
    let room = |(index, at)| {
        let part = draw(at, 0xDE_0004);
        let kind = if index < 2 {
            let bosses = if site.topside {
                &TOPSIDE_BOSSES[..]
            } else {
                &BOSSES[..]
            };
            FiveStarRoomKind::Depths(pick(bosses, part), MobRole::DepthsBoss)
        } else if site.topside {
            match pick(&TOPSIDE_ROOMS, part) {
                "crabs" => FiveStarRoomKind::Assault(0),
                "foxes" => FiveStarRoomKind::Assault(1),
                _ => FiveStarRoomKind::Swarm,
            }
        } else if draw(at, 0xDE_0005) < ASSAULTS {
            FiveStarRoomKind::Assault((part * CALLS.len() as f64) as usize)
        } else {
            FiveStarRoomKind::Depths(pick(&MINI_BOSSES, part), MobRole::DepthsMini)
        };
        (at, kind)
    };
    ranked.into_iter().take(5).enumerate().map(room).collect()
}

/// The prefabs of the calls of `site`'s assault `index`.
fn calls(site: &Site, index: usize) -> Vec<Vec<String>> {
    if site.topside {
        let calls = &TOPSIDE_CALLS[index.min(TOPSIDE_CALLS.len() - 1)];
        let call = |&(crabs, foxes): &(usize, usize)| {
            let mut mobs = vec!["npc/biped_crabwarrior".to_owned(); crabs];
            mobs.extend(vec!["npc/foxspirit_shadowfish".to_owned(); foxes]);
            mobs
        };
        return calls.iter().map(call).collect();
    }
    let calls = &CALLS[index.min(CALLS.len() - 1)];
    let of = |&(mob, count): &(&str, usize)| vec![mob.to_owned(); count];
    let last = calls.iter().flat_map(|(mob, _)| of(&(mob, 2))).collect();
    calls.iter().map(of).chain([last]).collect()
}

impl Instance {
    /// The tags of the land at `at`.
    fn land_tags(&self, at: [i32; 3]) -> Vec<String> {
        let ground = self.adventure_ground();
        let tags = ground.and_then(|ground| {
            let zone = ground.zone_at(at[0], at[2])?;
            let tags = ground.recipe().zones[zone].tags.iter();
            Some(tags.map(|&tag| tag.to_owned()).collect())
        });
        tags.unwrap_or_default()
    }

    /// The Cursed Skulls of the Topside's swarm at `at`.
    pub(crate) fn topside_swarm(&self, site: &Site, at: [i32; 3], reach: i32) -> Skulls {
        let name = site.quest(FiveStarRoomKind::Swarm).map(str::to_owned);
        let swarm = crate::world_quests::Swarm {
            quest: name.clone().unwrap_or_default(),
            mob: "biped_crabwarrior".to_owned(),
            kills: 30,
            live: 10,
            call: 10,
        };
        let tags = [crate::kill_quests::SWARM_TAG, "dungeon"].into_iter();
        let tags = tags.chain(site.tags().iter().copied()).chain(["quest"]);
        Skulls {
            five_star: Some(FiveStarRole::Round),
            swarm: Some(swarm),
            tags: (tags.map(str::to_owned))
                .chain(self.land_tags(at))
                .collect(),
            ..Skulls::of_spot(name, Vec::new(), reach)
        }
    }

    /// The Cursed Skulls of `site`'s assault `index` at `at`.
    pub(crate) fn depths_assault(
        &self,
        site: &Site,
        at: [i32; 3],
        index: usize,
        reach: i32,
    ) -> Skulls {
        let role = if site.topside {
            MobRole::Wave
        } else {
            MobRole::DepthsWave
        };
        let wave = |mobs| Wave {
            mobs,
            role,
            loot: Vec::new(),
            titan: None,
        };
        let waves = calls(site, index).into_iter().map(wave).collect();
        let tags = [crate::kill_quests::ASSAULT_TAG, "dungeon"].into_iter();
        let tags = tags.chain(site.tags().iter().copied()).chain(["quest"]);
        let tags = tags.map(str::to_owned);
        let name = site
            .quest(FiveStarRoomKind::Assault(index))
            .map(str::to_owned);
        let last = (!site.topside).then(|| "noloot".to_owned());
        Skulls {
            five_star: Some(FiveStarRole::Round),
            tags: (tags.chain(self.land_tags(at))).chain(last).collect(),
            ..Skulls::of_spot(name, waves, reach)
        }
    }

    /// The boss or lesser boss `prefab` of the room at `at` of the run of `site` woken at `origin`
    /// is born.
    pub(crate) fn spawn_depths_boss(
        &mut self,
        (site, origin): (&Site, [i32; 3]),
        (prefab, role): (&str, MobRole),
        level: u8,
        at: [i32; 3],
        now: Instant,
    ) -> Option<(EntityId, Vec<Outgoing>)> {
        let content = Arc::clone(self.content());
        let kind = content.data.by_prefab(prefab)?;
        let mut seed = content.mob_seed(kind, level, role);
        let boss = (role == MobRole::DepthsBoss).then_some("boss");
        let tags = ["killquest", "dungeon"].into_iter();
        let tags = tags.chain(site.tags().iter().copied()).chain(["quest"]);
        let tags = tags.chain(boss).map(str::to_owned);
        for tag in tags.chain(self.land_tags(at)) {
            if !seed.tags.contains(&tag) {
                seed.tags.push(tag);
            }
        }
        let seed = content.data.spawn_layers().boss_affixed(seed, level);
        let view = self.born(&seed, stand(at), at, 0.0, now);
        let events = self.birth_told(&view, now);
        let due = now + crate::dungeon_runs::ACTIVATE_AFTER;
        self.runs.activations.push((due, view.entity, false));
        if site.topside
            && let Some(mind) = self.sim.ents.brain.get_mut(&view.entity)
        {
            let adds = TOPSIDE_ADDS.iter().filter_map(|add| {
                let kind = content.data.by_prefab(add)?;
                let mut seed = content.mob_seed(kind, level, MobRole::BossMinion);
                for tag in crate::kill_quests::BOSS_MINION_TAGS {
                    if !seed.tags.iter().any(|held| held == tag) {
                        seed.tags.push(tag.to_owned());
                    }
                }
                Some(seed)
            });
            mind.adds = Some((adds.collect(), None));
            if let Some(run) = self.runs.runs.get_mut(&origin) {
                run.mobs.push(view.entity);
            }
        }
        Some((view.entity, events))
    }

    /// The run woken at `origin` is won: its portals, its vault and its offer stand, and the
    /// players `present` are credited.
    pub(crate) fn finish_depths(
        &mut self,
        origin: [i32; 3],
        present: &[SessionId],
        now: Instant,
    ) -> Vec<Outgoing> {
        let run = self.runs.runs.get_mut(&origin);
        let taken = run.and_then(|run| Some((Arc::clone(&run.dungeon), run.five_star.take()?)));
        let Some((dungeon, run)) = taken else {
            return Vec::new();
        };
        let topside = run.site.is_some_and(|site| site.topside);
        let hud = WorldEvent::MasterQuestChanged {
            master: run.master_id,
            bounds: run.bounds,
            center: stand(run.master_spot.0),
            quests: Vec::new(),
            done: Vec::new(),
            wave: run.round,
            started: run.phase_started.unwrap_or(now),
            duration_s: run.limit().as_secs_f64(),
            remove: true,
        };
        let mut events = self.to_all(&hud);
        self.runs.cleared.insert(origin);
        let portals = self.portal_plan(&dungeon);
        events.extend(self.stand_portals(origin, &portals.quest));
        let name = run.site.map(Site::master_quest);
        events.extend(self.credit_five_star_clear(
            present,
            name.as_deref(),
            ChestRole::Vault,
            Cleared::Large,
        ));
        let at = stand(run.master_spot.0);
        if !topside {
            let vault = self.sim.ids.next();
            let entry = RunProp {
                prop: Prop::RuneVault,
                run: RunKey::Dungeon(origin),
                partner: None,
            };
            self.spawn_prop(vault, entry, at);
            self.lock_five_star_vault((vault, Prop::RuneVault), origin);
            let shown = self.prop_shown(vault);
            events.extend(shown.iter().flat_map(|event| self.to_all(event)));
        }
        let from = if topside { TOPSIDE_OFFER_AT } else { OFFER_AT };
        let beside = [0, 1, 2].map(|axis| at[axis] + from[axis]);
        events.extend(self.stand_machine(origin, OFFER, beside, now));
        events.extend(self.dungeon_done(
            (dungeon.kit.name.clone(), KitClass::FiveStar),
            present,
            now,
        ));
        let paid = present.iter().map(|&session| {
            let cleared = crate::Act::FiveStarCleared { in_time: true };
            (session, cleared)
        });
        self.runs.five_star_acts.extend(paid);
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rooms_and_calls_are_as_recorded() {
        let spots: Vec<[i32; 3]> = (0..12).map(|i| [i * 17, 40, i * 5]).collect();
        for site in &SITES {
            let rooms = rooms(site, &spots, &[]);
            assert_eq!(rooms.len(), 5);
            let large = rooms
                .iter()
                .filter(|(_, kind)| site.chest(*kind) == Prop::TopsideBossChest);
            assert_eq!(large.count(), if site.topside { 2 } else { 0 });
        }
        let rooms = rooms(&SITES[0], &spots, &[]);
        let bosses = rooms
            .iter()
            .filter(|(_, kind)| matches!(kind, FiveStarRoomKind::Depths(_, MobRole::DepthsBoss)));
        assert_eq!(bosses.count(), 2);
        for index in 0..CALLS.len() {
            let calls = calls(&SITES[0], index);
            assert_eq!(calls.iter().map(Vec::len).sum::<usize>(), 15);
            assert_eq!(calls[3].len(), 6);
        }
        let (quests, bosses) = spots.split_at(7);
        let placed = super::rooms(&SITES[2], quests, bosses);
        let held = placed.iter().map(|(at, _)| bosses.contains(at));
        assert_eq!(held.collect::<Vec<_>>(), [true, true, false, false, false]);
        let sizes = |index| {
            calls(&SITES[2], index)
                .iter()
                .map(Vec::len)
                .collect::<Vec<_>>()
        };
        assert_eq!((sizes(0), sizes(1)), (vec![3, 4], vec![3, 4]));
    }

    /// The kits themselves, when `TRV_DUNGEONS` or `TRV_DUNGEON_ARCHIVE` names their folder: none is drawn as an
    /// ordinary large dungeon, each lays out inside its square, and each has the console's spot,
    /// five rooms and a crew's places.
    #[test]
    fn private_kits_hold_a_run() {
        use libretrv_content::dungeon::{KitLimits, load_archive, load_kits};
        let limits = KitLimits::DEFAULT;
        let files = || Arc::new(crate::dungeons::FilePieces::new(limits));
        if let Some(root) = std::env::var_os("TRV_DUNGEONS") {
            let (kits, failed) = load_kits(std::path::Path::new(&root), &limits).unwrap();
            assert!(failed.is_empty(), "{failed:?}");
            hold_a_run(&crate::dungeons::Kits::new(kits, files(), &[]), 2);
        }
        if let Some(root) = std::env::var_os("TRV_DUNGEON_ARCHIVE") {
            let kinds = &crate::data::KitData::builtin().kinds;
            let (kits, _) = load_archive(std::path::Path::new(&root), kinds, &limits).unwrap();
            hold_a_run(&crate::dungeons::Kits::archive(kits, files(), &[]), 11);
        }
    }

    fn hold_a_run(kits: &crate::dungeons::Kits, sites: usize) {
        let mut found = 0;
        for (kit, drawn) in kits.draws() {
            let Some(site) = site(kit) else { continue };
            found += 1;
            assert!(drawn.out.is_some(), "{}", kit.name);
            let mut laid = 0;
            for seed in 0..40 {
                let Some(layout) = crate::dungeons::assemble(kit, seed) else {
                    continue;
                };
                let dungeon = PlacedDungeon::new(Arc::clone(kit), layout, [0, 40, 0]);
                assert!(dungeon.master_spot().is_some());
                let spots = dungeon.spots();
                let rooms = spots
                    .iter()
                    .filter(|(spot, _)| {
                        *spot == Spot::Quest || (site.topside && *spot == Spot::Boss)
                    })
                    .count();
                let ([x0, z0], [x1, z1]) = dungeon.extent();
                if laid == 0 {
                    println!(
                        "{}: {rooms} rooms, {} of the crew, {} by {}, boss {:?}",
                        kit.name,
                        crew_spots(site, &dungeon).len(),
                        x1 - x0 + 1,
                        z1 - z0 + 1,
                        dungeon.boss_spot()
                    );
                }
                laid += 1;
                assert!(rooms >= 5, "{}: {rooms}", kit.name);
                assert_eq!(crew_spots(site, &dungeon).len(), site.crew, "{}", kit.name);
            }
            assert!(laid > 0, "{}", kit.name);
        }
        assert_eq!(found, sites);
    }

    #[test]
    fn every_creature_is_known() {
        let data = crate::data::Data::builtin();
        let crew = CREW_KINDS.iter().map(|(kind, _)| format!("npc/{kind}"));
        let bosses = BOSSES.iter().chain(&MINI_BOSSES);
        let bosses = bosses.map(|(kind, _)| (*kind).to_owned());
        let calls = CALLS.iter().flatten().map(|(kind, _)| (*kind).to_owned());
        let topside = TOPSIDE_CREW.iter().map(|(kind, _)| format!("npc/{kind}"));
        for prefab in crew.chain(bosses).chain(calls).chain(topside) {
            assert!(data.by_prefab(&prefab).is_some(), "{prefab}");
        }
    }
}
