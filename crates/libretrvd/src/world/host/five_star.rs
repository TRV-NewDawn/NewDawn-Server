//! What a five-star dungeon's run pays its players at its end (data/rewards.yaml `five_star`), to
//! the Claims window: its kind's or its land's completion claims, some for the first of a day
//! alone, and the claim of each boss's wave beaten, once a week. The claims are in
//! `prefabs/claim/dungeon`.

use std::collections::BTreeMap;

use libretrv_store::Store;
use libretrv_world::SessionId;
use libretrv_world::crafting::game_day;
use libretrv_world::five_star::Kind;
use libretrv_world::tower::week_end;
use libretrv_world::worlds::Biome;
use serde::{Deserialize, Serialize};
use tracing::debug;

use super::WorldHost;
use crate::world::content::{Claiming, FiveStarRow};

/// The key of `profile_meta`'s `extra` that keeps what was paid this week and today ([`Paid`]).
const PAID_KEY: &str = "five_star_bosses";

/// The boss waves a player was paid in the week that ends at `week`, Unix milliseconds, and how
/// often each claim that a day has so many of in the game day `day`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Paid {
    week: i64,
    waves: Vec<u32>,
    #[serde(default)]
    day: i64,
    #[serde(default)]
    today: BTreeMap<String, u32>,
}

impl Paid {
    /// The claims that the end of a run of `row` at zone level `level` pays at `now` for the boss's
    /// waves `bosses`, which are kept as paid.
    fn due(&mut self, row: &FiveStarRow, (bosses, level): (&[u32], u8), now: i64) -> Vec<String> {
        if self.week <= now {
            (self.week, self.waves) = (week_end(now), Vec::new());
        }
        if self.day != game_day(now) {
            (self.day, self.today) = (game_day(now), BTreeMap::new());
        }
        let mut keys = Vec::new();
        for cleared in &row.cleared {
            if let Some(most) = cleared.a_day {
                let paid = self.today.entry(cleared.claim.clone()).or_default();
                if *paid >= most {
                    continue;
                }
                *paid += 1;
            }
            keys.push(cleared.claim.clone());
        }
        for &wave in bosses {
            if let Some(claim) = row.claim(wave, level)
                && !self.waves.contains(&wave)
            {
                self.waves.push(wave);
                keys.push(claim.to_owned());
            }
        }
        keys
    }
}

impl WorldHost {
    /// Pays `session`'s player the end of a five-star run of the kind `kind` in `land` at zone level
    /// `level`, with the claims of the boss's waves `bosses` that it was not paid this week.
    pub(super) fn pay_five_star(
        &mut self,
        store: &mut Store,
        session: SessionId,
        (kind, land, level): (Kind, Biome, u8),
        bosses: &[u32],
    ) {
        let Some(account) = self.members.get(&session).map(|member| member.account) else {
            return;
        };
        let rewards = std::sync::Arc::clone(&self.rewards);
        let Some(row) = rewards.five_star(kind, land) else {
            return;
        };
        let mut paid: Paid = self.stored_extra(store, account, PAID_KEY);
        let keys = paid.due(row, (bosses, level), crate::tower::now_ms());
        let mark = serde_json::to_value(paid).unwrap_or_default();
        let marks = [(PAID_KEY, &mark)];
        match self.give_claim(store, account, &keys, Claiming::Items, &marks) {
            Ok(gave) => self.tell_gave(account, gave),
            Err(reason) => debug!(?reason, claims = keys.len(), "no five-star claim given"),
        }
    }
}

#[cfg(test)]
mod tests {
    use libretrv_content::Install;
    use libretrv_content::tables::Claims;
    use libretrv_world::worlds::Biome;

    use super::Paid;
    use crate::world::content::RewardsData;

    /// A run's end pays its completion's claim each time, and each boss's once a week.
    #[test]
    fn bosses_pay_once_a_week() {
        let row = &RewardsData::builtin().five_star["uplands"];
        let (mut paid, now) = (Paid::default(), 1_798_000_000_000);
        let key = |n: u32| format!("giantlands_5star_p{n:02}");
        let cleared = || row.cleared[0].claim.clone();
        let first = paid.due(row, (&[2, 3], 13), now);
        assert_eq!(first, [cleared(), key(1), key(2)]);
        assert_eq!(
            paid.due(row, (&[2, 3, 5], 13), now + 1),
            [cleared(), key(3)]
        );
        let week = 7 * 24 * 3_600_000;
        assert_eq!(paid.due(row, (&[2], 13), now + week), [cleared(), key(1)]);
    }

    /// Geode Topside's first run of a day pays gold, silver and bronze, its second the last two,
    /// each other bronze (seen, 37 ends), its Uber 12 dungeons' as its own.
    #[test]
    fn topside_pays_by_the_day() {
        let row = |kind| RewardsData::builtin().five_star(kind, Biome::VugHollow);
        let (row, depths) = (row("topside").unwrap(), row("depths").unwrap());
        assert!(std::ptr::eq(row, depths));
        let elsewhere = RewardsData::builtin().five_star("depths", Biome::Fae);
        assert!(elsewhere.is_none());
        let (mut paid, now) = (Paid::default(), 1_798_000_000_000);
        let mut ends = |now| {
            let due = paid.due(row, (&[], 15), now).into_iter();
            due.map(|key| key.replace("geode_surface_5star_", ""))
                .collect::<Vec<_>>()
        };
        let day = 24 * 3_600_000;
        for now in [now, now + day] {
            assert_eq!(ends(now), ["bronze", "silver", "gold"]);
            assert_eq!(ends(now + 1), ["bronze", "silver"]);
            assert_eq!(ends(now + 2), ["bronze"]);
        }
    }

    /// The Uplands pay a claim at each prime boss wave from 2 to 113, those from 73 on at Uber 11
    /// alone; with the install `TRV_INSTALL` names, each is one of its claims.
    #[test]
    fn uplands_pay_completion_and_waves() {
        let row = &RewardsData::builtin().five_star["uplands"];
        assert_eq!(row.claim(2, 13), Some("giantlands_5star_p01"));
        assert_eq!(row.claim(4, 13), None);
        assert_eq!(row.claim(71, 13), Some("giantlands_5star_p20"));
        assert_eq!(row.claim(73, 13), None);
        assert_eq!(row.claim(113, 14), Some("giantlands_5star_p30"));
        let prime = |n: u32| n > 1 && (2..n).all(|d| !n.is_multiple_of(d));
        let primes: Vec<u32> = (1..=113).filter(|&n| prime(n)).collect();
        assert_eq!(row.boss_waves.keys().copied().collect::<Vec<_>>(), primes);
        let root = std::env::var_os("TRV_INSTALL").map(std::path::PathBuf::from);
        let Some(root) = root.filter(|root| root.join("manifest.txt").is_file()) else {
            eprintln!("no TRV install: the claims' keys unchecked");
            return;
        };
        let install = Install::open(root).expect("the install opens");
        let claims = Claims::load(&install).expect("the claims");
        let rows = RewardsData::builtin().five_star.values();
        let cleared = rows.flat_map(|row| row.cleared.iter().map(|cleared| &cleared.claim));
        let keys = cleared.chain(row.boss_waves.values());
        for key in keys {
            assert!(claims.get(key).is_some(), "{key}");
        }
    }
}
