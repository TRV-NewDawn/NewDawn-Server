//! What a PvP match pays each player still in at its end ([`Placing`]; data/minigames.yaml
//! `pvp:`'s `xp`, `placement`, `daily` and `least_s`), at the tick after the end.

use std::sync::Arc;
use std::time::Instant;

use libretrv_store::Store;
use libretrv_world::dungeon_runs::ChestRole;
use libretrv_world::progress::Track;
use serde::{Deserialize, Serialize};
use tracing::debug;

use super::{Delivery, WorldHost};
use super::pvp::Placing;
use super::tally::PvpCount;
use crate::world::content::{Bonus, Claiming};

/// The key of `profile_meta`'s `extra` under which trvd keeps the game day of a player's last
/// PvP match and whether its first completed and first won were paid then.
pub(crate) const PVP_DAILY_KEY: &str = "pvp_daily";

/// The colour of the day's first match's notices.
const GOLD: i32 = -2_686_976;

/// A player's PvP day ([`PVP_DAILY_KEY`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct PvpDay {
    /// The game day, from 1970-01-01 11:00 UTC.
    day: i64,
    completed: bool,
    won: bool,
}

impl WorldHost {
    /// Pays `placing`'s player its match at `now`.
    pub(super) fn pay_placing(&mut self, store: &mut Store, placing: &Placing, now: Instant) {
        let Some(data) = self.pvp_data() else {
            return;
        };
        let (session, account, game) = (placing.session, placing.account, placing.game);
        self.count_pvp(session, PvpCount::Played, 1, game);
        if placing.won {
            self.count_pvp(session, PvpCount::Won, 1, game);
        }
        self.count_pvp(session, PvpCount::Seconds, placing.seconds, game);
        self.count_pvp(session, PvpCount::Points, placing.points, game);
        if placing.idle {
            self.count_pvp(session, PvpCount::Idle, 1, game);
        }
        let content = Arc::clone(self.registry.content());
        let slowdown = content.data.tuning().mastery.slowdown;
        let (source, by) = if placing.idle {
            (data.xp.idle, 1.0)
        } else if placing.won {
            let doubled = self.bonus_on(Bonus::PvpXp);
            (data.xp.win, if doubled { 2.0 } else { 1.0 })
        } else {
            (data.xp.loss, 1.0)
        };
        let grant = content.pvp_mastery.grant(source, 0, "", by, slowdown);
        self.earn_track(store, session, Track::Pvp, grant.as_slice());
        if !placing.idle {
            let end = if placing.won {
                ChestRole::MatchWon
            } else {
                ChestRole::MatchLost
            };
            self.quest_reward(store, session, end);
        }
        if placing.idle || !placing.claims {
            return;
        }
        let placement = &data.placement;
        let mut keys = vec![match placing.place {
            0 => placement.win.clone(),
            1 => placement.second.clone(),
            _ => placement.rest.clone(),
        }];
        if placing.first_blood {
            keys.push(placement.first_blood.clone());
        }
        let today = libretrv_world::crafting::game_day(self.registry.wall_ms(now));
        let stored: PvpDay = self.stored_extra(store, account, PVP_DAILY_KEY);
        let mut day = if stored.day == today {
            stored
        } else {
            PvpDay {
                day: today,
                ..PvpDay::default()
            }
        };
        let mut firsts = Vec::new();
        if !day.completed {
            keys.push(data.daily.complete.clone());
            day.completed = true;
            firsts.push(["$PVP_FirstGameOfDay", "$Claims_PVP_daily_complete"]);
        }
        if placing.won && !day.won {
            keys.push(data.daily.win.clone());
            day.won = true;
            firsts.push(["$PVP_FirstWinOfDay", "$Claims_PVP_daily_win"]);
        }
        keys.retain(|key| !key.is_empty());
        if keys.is_empty() {
            return;
        }
        let mark = serde_json::to_value(day).unwrap_or_default();
        let marks = [(PVP_DAILY_KEY, &mark)];
        let gave = match self.give_claim(store, account, &keys, Claiming::Items, &marks) {
            Ok(gave) => gave,
            Err(reason) => return debug!(?reason, "a PvP match's claims not paid"),
        };
        for [key, claim] in firsts {
            let line = crate::protocol::delves::forms::loc(key, GOLD, &[claim.to_owned()]);
            self.deliver_frame(session, vec![line], Delivery::Reliable);
        }
        // What reached the bag moved the adventures in the give (`bag`).
        self.tell_gave(account, gave);
    }
}
