//! The depths' five-star dungeons, which stand in place of most large ones at Uber 12: the
//! Colosseum of Despair and the Kraken Zephyr. A crew of forty stands in one from the start. Its
//! console starts five rooms at once: two bosses, and in each other room an assault of three calls
//! or a lesser boss. Each room leaves a small chest, and the last one a Rune Vault where the
//! console stood, with a tiny quest's offer beside it. Seen in 312 runs.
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

/// Its kits.
const KITS: [&str; 2] = ["colosseum_of_despair", "kraken_zephyr"];

/// How long a run may take, by the clock the client is told.
pub(crate) const DURATION: Duration = Duration::from_secs(300);

/// The tag of everything born in one.
pub(crate) const CREW_TAG: [&str; 1] = ["5star_npc"];

/// How many its crew is.
const CREW: usize = 40;

/// The share of its crew that is promoted: 142 of 6,461.
const PROMOTED: f64 = 0.022;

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

/// The tiny quest's offer its end leaves, and where from its vault.
const OFFER: &str = "gameplay/tinyquest/offer_5star";
const OFFER_AT: [f32; 3] = [1.0, 0.0, 1.0];

/// Whether `kit` is one.
pub(crate) fn is_kit(kit: &Kit) -> bool {
    KITS.contains(&kit.name.as_str())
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

/// Where its crew stands: spread over its enemy spots.
pub(crate) fn crew_spots(dungeon: &PlacedDungeon) -> Vec<[i32; 3]> {
    let spots = dungeon.spots().into_iter();
    let all: Vec<[i32; 3]> = spots
        .filter(|(spot, _)| *spot == Spot::Enemy)
        .map(|(_, at)| at)
        .collect();
    let count = all.len().min(CREW);
    (0..count).map(|i| all[i * all.len() / count]).collect()
}

/// The prefab of the crew's mob at `at`, in the `npc` folder, and whether it is promoted.
pub(crate) fn crew(at: [i32; 3]) -> (&'static str, bool) {
    let kind = pick(&CREW_KINDS, draw(at, 0xDE_0001));
    (kind, draw(at, 0xDE_0002) < PROMOTED)
}

/// The run's five rooms among its quest spots `all`.
pub(crate) fn rooms(all: &[[i32; 3]]) -> Vec<([i32; 3], FiveStarRoomKind)> {
    let mut ranked = all.to_vec();
    ranked.sort_by(|&a, &b| draw(a, 0xDE_0003).total_cmp(&draw(b, 0xDE_0003)));
    let room = |(index, at)| {
        let part = draw(at, 0xDE_0004);
        let kind = if index < 2 {
            FiveStarRoomKind::Depths(pick(&BOSSES, part), MobRole::DepthsBoss)
        } else if draw(at, 0xDE_0005) < ASSAULTS {
            FiveStarRoomKind::Assault((part * CALLS.len() as f64) as usize)
        } else {
            FiveStarRoomKind::Depths(pick(&MINI_BOSSES, part), MobRole::DepthsMini)
        };
        (at, kind)
    };
    ranked.into_iter().take(5).enumerate().map(room).collect()
}

/// The prefabs of the assault `index`'s calls.
fn calls(index: usize) -> Vec<Vec<String>> {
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

    /// The Cursed Skulls of the assault `index` at `at`.
    pub(crate) fn depths_assault(&self, at: [i32; 3], index: usize, reach: i32) -> Skulls {
        let wave = |mobs| Wave {
            mobs,
            role: MobRole::DepthsWave,
            loot: Vec::new(),
            titan: None,
        };
        let waves = calls(index).into_iter().map(wave).collect();
        let tags = [
            crate::kill_quests::ASSAULT_TAG,
            "dungeon",
            "5star_npc",
            "quest",
        ];
        let tags = tags.into_iter().map(str::to_owned);
        Skulls {
            five_star: Some(FiveStarRole::Round),
            tags: (tags.chain(self.land_tags(at)))
                .chain(["noloot".to_owned()])
                .collect(),
            ..Skulls::of_spot(None, waves, reach)
        }
    }

    /// The boss or lesser boss `prefab` of the room at `at` is born.
    pub(crate) fn spawn_depths_boss(
        &mut self,
        (prefab, role): (&str, MobRole),
        level: u8,
        at: [i32; 3],
        now: Instant,
    ) -> Option<(EntityId, Vec<Outgoing>)> {
        let content = Arc::clone(self.content());
        let kind = content.data.by_prefab(prefab)?;
        let mut seed = content.mob_seed(kind, level, role);
        let boss = (role == MobRole::DepthsBoss).then_some("boss");
        let tags = ["killquest", "dungeon", "5star_npc", "quest"];
        let tags = tags.into_iter().chain(boss).map(str::to_owned);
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
        let hud = WorldEvent::MasterQuestChanged {
            master: run.master_id,
            bounds: run.bounds,
            center: stand(run.master_spot.0),
            quests: Vec::new(),
            done: Vec::new(),
            wave: run.round,
            started: run.phase_started.unwrap_or(now),
            duration_s: DURATION.as_secs_f64(),
            remove: true,
        };
        let mut events = self.to_all(&hud);
        self.runs.cleared.insert(origin);
        let portals = self.portal_plan(&dungeon);
        events.extend(self.stand_portals(origin, &portals.quest));
        events.extend(self.credit_five_star_clear(present, ChestRole::Vault, Cleared::Large));
        let vault = self.sim.ids.next();
        let at = stand(run.master_spot.0);
        let entry = RunProp {
            prop: Prop::RuneVault,
            run: RunKey::Dungeon(origin),
            partner: None,
        };
        self.spawn_prop(vault, entry, at);
        self.lock_five_star_vault((vault, Prop::RuneVault), origin);
        let shown = self.prop_shown(vault);
        events.extend(shown.iter().flat_map(|event| self.to_all(event)));
        let beside = [0, 1, 2].map(|axis| at[axis] + OFFER_AT[axis]);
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
        let rooms = rooms(&spots);
        assert_eq!(rooms.len(), 5);
        let bosses = rooms
            .iter()
            .filter(|(_, kind)| matches!(kind, FiveStarRoomKind::Depths(_, MobRole::DepthsBoss)));
        assert_eq!(bosses.count(), 2);
        for index in 0..CALLS.len() {
            let calls = calls(index);
            assert_eq!(calls.iter().map(Vec::len).sum::<usize>(), 15);
            assert_eq!(calls[3].len(), 6);
        }
    }

    /// The two kits themselves, when `TRV_DUNGEONS` names their folder: neither is drawn as an
    /// ordinary large dungeon, each lays out inside its square, and each has the console's spot,
    /// five rooms and a crew's places.
    #[test]
    fn private_kits_hold_a_run() {
        use libretrv_content::dungeon::{KitLimits, load_kits};
        let Some(root) = std::env::var_os("TRV_DUNGEONS") else {
            return;
        };
        let limits = KitLimits::DEFAULT;
        let (kits, failed) = load_kits(std::path::Path::new(&root), &limits).unwrap();
        assert!(failed.is_empty(), "{failed:?}");
        let files = Arc::new(crate::dungeons::FilePieces::new(limits));
        let kits = crate::dungeons::Kits::new(kits, files, &[]);
        let mut found = 0;
        for (kit, drawn) in kits.draws().filter(|(kit, _)| is_kit(kit)) {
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
                    .filter(|(spot, _)| *spot == Spot::Quest)
                    .count();
                let ([x0, z0], [x1, z1]) = dungeon.extent();
                if laid == 0 {
                    println!(
                        "{}: {rooms} rooms, {} of the crew, {} by {}, boss {:?}",
                        kit.name,
                        crew_spots(&dungeon).len(),
                        x1 - x0 + 1,
                        z1 - z0 + 1,
                        dungeon.boss_spot()
                    );
                }
                laid += 1;
                assert!(rooms >= 5, "{}: {rooms}", kit.name);
                assert_eq!(crew_spots(&dungeon).len(), CREW, "{}", kit.name);
            }
            assert!(laid > 0, "{}", kit.name);
        }
        assert_eq!(found, 2);
    }

    #[test]
    fn every_creature_is_known() {
        let data = crate::data::Data::builtin();
        let crew = CREW_KINDS.iter().map(|(kind, _)| format!("npc/{kind}"));
        let bosses = BOSSES.iter().chain(&MINI_BOSSES);
        let bosses = bosses.map(|(kind, _)| (*kind).to_owned());
        let calls = CALLS.iter().flatten().map(|(kind, _)| (*kind).to_owned());
        for prefab in crew.chain(bosses).chain(calls) {
            assert!(data.by_prefab(&prefab).is_some(), "{prefab}");
        }
    }
}
