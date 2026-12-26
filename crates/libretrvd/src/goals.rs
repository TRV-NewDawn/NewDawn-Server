//! What all players work toward together (`libretrv_store::goals`): what can be counted, and the job that tells the
//! players how a goal stands and gives its gift. The counting itself is the store's.

use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use libretrv_admin::goals::{GoalGift, GoalState};
use libretrv_admin::{AdminError, Feature};
use libretrv_content::tables::player_metric;
use libretrv_store::AccountId;
use libretrv_store::goals::{Goal, GoalStep};
use tokio::time::{Instant, MissedTickBehavior};
use tracing::{info, warn};

use crate::admin::{Backend, JobError, gift_of};
use crate::protocol;
use crate::schedule::now_ms;
use crate::server::Shared;

const LOOK: Duration = Duration::from_secs(5);
/// The gifts given at each look.
const GIFTS: u32 = 100;
/// How long gifts wait once one could not be given.
const REST: Duration = Duration::from_secs(60);

/// What a goal can count: its name, it in words, and the counters (`KPlayerMetric`) that only play moves, and only up.
pub(crate) const COUNTS: [(&str, &str, &[&str]); 38] = [
    (
        "ore",
        "ore mined",
        &[
            "ShapestoneMined",
            "FormiciteMined",
            "InfiniumMined",
            "CinnabarMined",
            "PrimordialFlameMined",
            "GlacialShardMined",
            "CrystallizedCloudMined",
            "GlUpperMined",
            "GlLowerMined",
        ],
    ),
    ("shapestone", "Shapestone Ore mined", &["ShapestoneMined"]),
    ("formicite", "Formicite Ore mined", &["FormiciteMined"]),
    ("infinium", "Infinium Ore mined", &["InfiniumMined"]),
    ("cinnabar", "Cinnabar mined", &["CinnabarMined"]),
    (
        "primordial_flame",
        "Primordial Flame mined",
        &["PrimordialFlameMined"],
    ),
    (
        "glacial_shard",
        "Glacial Shards mined",
        &["GlacialShardMined"],
    ),
    (
        "crystallized_cloud",
        "Crystallized Cloud mined",
        &["CrystallizedCloudMined"],
    ),
    (
        "cave_ore",
        "ore mined in the Geode caves",
        &[
            "MoonstoneMined",
            "QuirkstoneMined",
            "LunariumMined",
            "BlazineMined",
            "SparkziteMined",
            "EverlightMined",
            "GeminiteMined",
            "ChronozineMined",
            "MightstoneMined",
            "GleamstoneMined",
        ],
    ),
    ("flux", "Flux collected", &["FluxCollected"]),
    ("glim", "Glim collected", &["GlimCollected"]),
    ("blocks_destroyed", "blocks destroyed", &["BlocksDestroyed"]),
    ("blocks_placed", "blocks placed", &["BlocksPlaced"]),
    ("enemies", "enemies defeated", &["EnemyKills"]),
    ("invaders", "invaders defeated", &["InvadersKilled"]),
    (
        "world_bosses",
        "world bosses defeated",
        &["WorldBossesKilled"],
    ),
    (
        "quests",
        "dungeons and lairs completed",
        &["QuestsCompleted"],
    ),
    ("delves", "delve floors completed", &["DelvesCompleted"]),
    (
        "five_star",
        "five-star dungeons completed",
        &["DungeonsRank5Completed"],
    ),
    (
        "titans",
        "Shadow Titans defeated",
        &[
            "DreadnoughtNormalKills",
            "DreadnoughtHardKills",
            "DreadnoughtUltraKills",
            "HydraNormalKills",
            "HydraHardKills",
            "HydraUltraKills",
        ],
    ),
    (
        "adventures",
        "adventures completed",
        &["AdventuresCompleted"],
    ),
    (
        "challenge_levels",
        "challenge levels reached",
        &["ChallengesCompleted"],
    ),
    ("club_xp", "club experience earned", &["ClubXPGained"]),
    ("fish", "fish caught", &["ItemsFished"]),
    ("boxes", "boxes opened", &["BoxesOpened"]),
    (
        "deconstructed",
        "items collected with the Loot Collector",
        &["ItemsDeconstructed"],
    ),
    ("composted", "items composted", &["ItemsComposted"]),
    ("harvests", "plants harvested", &["GardeningHarvests"]),
    ("watered", "plants watered", &["GardeningUpkeeps"]),
    ("forged", "gear upgrades", &["ItemsForged"]),
    (
        "gem_upgrades",
        "gem upgrades tried",
        &["GemUpgradeAttempts"],
    ),
    ("eggs", "companion eggs found", &["CompanionEggsFound"]),
    ("reliquaries", "reliquaries charged", &["ReliquaryCharged"]),
    ("pinatas", "pinatas thrown", &["PinatasThrown"]),
    ("somber_souls", "Somber Souls gathered", &["DarkSoulMined"]),
    (
        "golden_souls",
        "Golden Souls gathered",
        &["GoldenSoulMined"],
    ),
    ("pvp_matches", "PvP matches played", &["PVPGamesPlayed"]),
    ("pvp_kills", "opponents defeated in PvP", &["PVPEnemyKills"]),
];

/// What `counts` names in words, and the numbers of its counters.
pub(crate) fn counted_as(counts: &str) -> Option<(&'static str, Vec<i64>)> {
    let (_, unit, metrics) = COUNTS.iter().find(|(name, ..)| *name == counts)?;
    let ids = metrics.iter().map(|name| player_metric(name));
    Some((unit, ids.collect::<Option<_>>()?))
}

pub(crate) fn unit(goal: &Goal) -> &'static str {
    counted_as(&goal.goal.counts).map_or("", |(unit, _)| unit)
}

pub(crate) fn state(goal: &Goal, now: i64) -> GoalState {
    if goal.reached_at.is_some() {
        GoalState::Reached
    } else if now < goal.goal.starts_at {
        GoalState::Planned
    } else if now < goal.goal.ends_at {
        GoalState::Running
    } else {
        GoalState::Ended
    }
}

/// How much of `goal` is done, in whole percent.
pub(crate) fn percent(goal: &Goal) -> i64 {
    let done = i128::from(goal.counted) * 100 / i128::from(goal.goal.target.max(1));
    i64::try_from(done.min(100)).unwrap_or(100)
}

pub(crate) fn gift(goal: &Goal) -> Option<GoalGift> {
    serde_json::from_str(goal.goal.gift.as_deref()?).ok()
}

/// The goals as last read, for the pages.
#[derive(Default)]
pub(crate) struct Book(RwLock<Arc<Vec<Goal>>>);

impl Book {
    /// The newest first; none while the feature is off.
    pub(crate) fn all(&self) -> Arc<Vec<Goal>> {
        Arc::clone(&self.0.read().unwrap_or_else(PoisonError::into_inner))
    }

    fn set(&self, goals: Vec<Goal>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(goals);
    }
}

/// Where the giving of each goal's gift is.
#[derive(Default)]
struct Giving {
    /// The last account tried, by goal.
    after: HashMap<i64, AccountId>,
    rests: Option<Instant>,
}

pub(crate) fn serve(shared: &Arc<Shared>) {
    let task = Arc::clone(shared);
    shared.tracker.spawn(async move {
        let backend = Backend::new(Arc::clone(&task));
        let mut looks = tokio::time::interval(LOOK);
        looks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut giving = Giving::default();
        loop {
            tokio::select! {
                () = task.shutdown.cancelled() => return,
                _ = looks.tick() => {}
            }
            if let Err(error) = look(&task, &backend).await {
                warn!(%error, "the community goals were not read");
                continue;
            }
            if task.feature_on(Feature::CommunityGoals)
                && giving.rests.is_none_or(|until| until <= Instant::now())
            {
                giving.rests = None;
                if let Err(error) = give(&task, &backend, &mut giving).await {
                    warn!(%error, "a goal's gift was not given; it is tried again");
                    giving.rests = Some(Instant::now() + REST);
                }
            }
        }
    });
}

/// Reads the goals, lets them count while the feature is on, and tells the players in the game what is new.
pub(crate) async fn look(shared: &Shared, backend: &Backend) -> Result<(), AdminError> {
    let on = shared.feature_on(Feature::CommunityGoals);
    let (steps, goals) = backend
        .store(move |store| {
            let steps = store.goals().turn(on, now_ms())?;
            let goals = if on { store.goals().all()? } else { Vec::new() };
            Ok((steps, goals))
        })
        .await?;
    shared.goals.set(goals);
    for (goal, step) in steps {
        let line = line(&goal, step);
        crate::moderation::announce(shared, None, |session| {
            protocol::system_line(session.id, &line)
        });
        info!(goal = goal.id, ?step, "a community goal came further");
    }
    Ok(())
}

/// What the chat says of `goal` at `step`.
fn line(goal: &Goal, step: GoalStep) -> String {
    let title = &goal.goal.title;
    let grouped = |n: i64| crate::web::grouped(n);
    let of = format!("{} {}", grouped(goal.goal.target), unit(goal));
    match step {
        GoalStep::Started => format!("Community goal: {title}. All players together: {of}."),
        GoalStep::Quarter(n) => format!(
            "Community goal: {title}. {}% done, {} of {of}.",
            i32::from(n) * 25,
            grouped(goal.counted)
        ),
        GoalStep::Reached => {
            let gift = match (&goal.goal.gift, goal.goal.for_all) {
                (None, _) => "",
                (Some(_), true) => " Every player gets a gift in the Claims window.",
                (Some(_), false) => " Everyone who took part gets a gift in the Claims window.",
            };
            format!("Community goal reached: {title}. {of}.{gift}")
        }
    }
}

/// Gives the next of the gifts that are due.
async fn give(shared: &Shared, backend: &Backend, giving: &mut Giving) -> Result<(), AdminError> {
    let goals = shared.goals.all();
    let owed = |goal: &&Goal| {
        goal.reached_at.is_some() && goal.paid_at.is_none() && goal.goal.gift.is_some()
    };
    let Some(goal) = goals.iter().rev().find(owed) else {
        return Ok(());
    };
    let id = goal.id;
    let gift = gift(goal).ok_or_else(|| AdminError::internal("the gift does not read"))?;
    let gift = gift_of(gift.template, &gift.items, gift.text.as_deref())?;
    let after = giving.after.get(&id).copied();
    let due = {
        let goal = goal.clone();
        backend
            .store(move |store| Ok(store.goals().due(&goal, after, GIFTS)?))
            .await?
    };
    let Some(last) = due.last() else {
        // Those who were missed on the way come again from the first.
        if giving.after.remove(&id).is_none() {
            backend
                .store(move |store| Ok(store.goals().paid(id, now_ms())?))
                .await?;
            info!(goal = id, "every gift of a community goal is given");
        }
        return Ok(());
    };
    giving.after.insert(id, *last);
    let mut failed = None;
    for account in due {
        let gift = gift.clone();
        let given = backend
            .for_account(account, move |store, host| {
                host.give_goal(store, id, account, &gift)
                    .map_err(JobError::from)
            })
            .await;
        failed = given.err().or(failed);
    }
    failed.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_goal_counts_only_what_play_moves_up() {
        let rules = include_str!("../../../data/metrics.yaml");
        for (name, unit, metrics) in COUNTS {
            assert!(!unit.is_empty());
            assert_eq!(counted_as(name).unwrap().1.len(), metrics.len(), "{name}");
            for metric in metrics {
                let rule = rules
                    .lines()
                    .find(|line| line.trim_start().starts_with(&format!("{metric}:")));
                let rule = rule.unwrap_or_else(|| panic!("nothing moves {metric}"));
                for other in [
                    "best",
                    "streak",
                    "depth",
                    "paragon",
                    "pieces_since",
                    "seconds",
                ] {
                    assert!(
                        !rule.contains(&format!("_{other}"))
                            && !rule.contains(&format!("feed: {other}")),
                        "{rule}"
                    );
                }
            }
        }
    }
}
