//! "Have you played Trove before?" (`world.tutorial_skip`): asked of a new account in the tutorial's
//! world once it has picked its class, and at each login there until it answers. An OpenTRV older than
//! January 2027 tells trvd a yes alone, so who completes a step of the tutorial after it was asked has
//! said no, too.
//!
//! A yes completes the steps left up to the hub's arrival as play does, each paid by its own claim,
//! and the hub's arrival completes the last. What the account answered and how far the skip is lie
//! in its quest record, which each payment writes in its own commit: a skip cut short goes on at the
//! next login, and nothing of it is paid again.

use std::sync::Arc;

use libretrv_store::{ItemRow, Store, WorldKind};
use libretrv_world::adventures::Adventurer;
use libretrv_world::golden_thread::{PlayedBefore, ThreadData};
use libretrv_world::{GrantError, Room, SessionId};
use tracing::{debug, info, warn};

use super::adventures::ADVENTURES_KEY;
use super::bag::BagCause;
use super::{Delivery, WorldHost};
use crate::broadcasts::Shout;
use crate::protocol;
use crate::travel::Destination;

impl WorldHost {
    fn played_before_of(&self, session: SessionId) -> Option<PlayedBefore> {
        self.quest_record(session)
            .and_then(|record| record.played_before)
    }

    /// Whether `session`'s player's tutorial is being skipped now.
    pub(super) fn skips_tutorial(&self, session: SessionId) -> bool {
        self.played_before_of(session) == Some(PlayedBefore::Yes)
    }

    /// Whether `session`'s player was asked whether it skips the tutorial and may still answer: its
    /// client keeps the question over a walk to the hub.
    pub(super) fn may_answer(&self, store: &mut Store, session: SessionId) -> bool {
        let asked = |record: &Adventurer| record.played_asked;
        self.quest_record(session).is_some_and(asked)
            && self.played_before_of(session).is_none()
            && self.may_skip(store, session)
    }

    /// Whether `session`'s player completes the step `id` of the guide by play although it was
    /// asked: its no.
    pub(super) fn plays_tutorial(&self, session: SessionId, id: &str) -> bool {
        let asked = (self.members.get(&session)).is_some_and(|member| member.played_asked);
        let thread = self.registry.content().activities.thread_of(id);
        let guide = ThreadData::builtin().tracked.as_str();
        asked
            && self.played_before_of(session).is_none()
            && thread.is_some_and(|(thread, _)| thread.eq_ignore_ascii_case(guide))
    }

    /// Whether `session`'s player may skip the tutorial: it is before it, and its class is picked.
    fn may_skip(&self, store: &mut Store, session: SessionId) -> bool {
        let start = self.entry.new_start();
        if !start.is_some_and(|start| start.tutorial && start.tutorial_skip) {
            return false;
        }
        let pending = |record: &Adventurer| record.tutorial_pending(ThreadData::builtin());
        let Some(account) = self.members.get(&session).map(|member| member.account) else {
            return false;
        };
        let picked = !self.registry.classes_owned()
            || (store.profile().owned_classes(account)).is_ok_and(|owned| !owned.is_empty());
        picked && self.quest_record(session).is_some_and(pending)
    }

    fn world_kind_of(&self, session: SessionId) -> Option<WorldKind> {
        let world = self.registry.world_of(session)?;
        self.registry
            .instance(world)
            .map(libretrv_world::Instance::kind)
    }

    /// Asks `session`'s player in the tutorial's world whether it has played before, once a visit,
    /// until it has answered. Only OpenTRV is asked, which alone wants the land at once: the
    /// original's client puts the name into another sentence.
    pub(super) fn ask_played_before(&mut self, store: &mut Store, session: SessionId) {
        let asked = (self.members.get(&session)).is_none_or(|member| member.played_asked);
        let draws = self.registry.draw_distance(session);
        if asked
            || !draws.is_some_and(|draws| draws.at_once)
            || self.world_kind_of(session) != Some(WorldKind::Tutorial)
            || self.played_before_of(session).is_some()
            || !self.may_skip(store, session)
        {
            return;
        }
        if let Some(member) = self.members.get_mut(&session) {
            member.played_asked = true;
            let account = member.account;
            self.shout(Shout::PlayedBefore { account });
            self.quest_change(store, session, true, |host, _| {
                host.with_record(session, |record| record.played_asked = true);
            });
        }
    }

    /// `session`'s client has loaded its world: a skip cut short goes on, one that waits for the
    /// hub alone leaves for it, and who has not answered is asked.
    pub(super) fn newcomer_loaded(&mut self, store: &mut Store, session: SessionId) {
        match self.played_before_of(session) {
            None => self.ask_played_before(store, session),
            Some(PlayedBefore::No) => {}
            Some(PlayedBefore::Yes) => self.skip_tutorial(store, session),
            Some(PlayedBefore::Skipped) => self.leave_tutorial(session),
        }
    }

    /// `session`'s player's answer: after a `yes` what is left of its tutorial is skipped. One that
    /// comes after a yes, or once the tutorial is over, is ignored.
    pub(crate) fn played_before(&mut self, store: &mut Store, session: SessionId, yes: bool) {
        let open = matches!(
            self.played_before_of(session),
            None | Some(PlayedBefore::No)
        );
        if !open || !self.may_skip(store, session) {
            debug!(session = %session, yes, "an answer to a question no longer asked; ignored");
            return;
        }
        if !yes {
            self.quest_change(store, session, true, |host, _| {
                host.with_record(session, |record| {
                    record.played_before = Some(PlayedBefore::No);
                })
            });
            self.tutorial_left(store, session);
            if self.world_kind_of(session) == Some(WorldKind::Hub) {
                self.world_entered(session);
            }
            return;
        }
        self.count_act(session, "tutorial_skipped", 1);
        self.skip_tutorial(store, session);
        // Who walked off to the hub with the question open has its arrival behind it.
        if self.world_kind_of(session) == Some(WorldKind::Hub) {
            self.world_entered(session);
        }
    }

    /// Completes and pays the steps left of `session`'s player's tutorial, gives what else the
    /// tutorial's world would have, and takes it to the hub.
    fn skip_tutorial(&mut self, store: &mut Store, session: SessionId) {
        let data = ThreadData::builtin();
        let book = Arc::clone(&self.registry.content().activities);
        self.quest_change(store, session, true, |host, store| {
            host.with_record(session, |record| {
                record.played_before = Some(PlayedBefore::Yes);
            });
            while let Some(step) =
                (host.quest_record(session)).and_then(|record| record.step_to_skip(&book, data))
            {
                if !host.complete_one(store, session, &step) {
                    warn!(session = %session, step, "a skipped step did not complete");
                    return;
                }
            }
            // The cart's recipe and the pole are no step's, so they come as what trvd owns every
            // other player in their place.
            let stand_ins = host.entry.players().stand_ins();
            host.give_collectables(store, session, stand_ins);
            host.give_tutorial_gear(store, session);
        });
        if self.played_before_of(session) != Some(PlayedBefore::Skipped) {
            return;
        }
        info!(session = %session, "the tutorial skipped");
        let told = vec![protocol::world_line(&data.skip.told)];
        self.deliver_frame(session, told, Delivery::Reliable);
        self.leave_tutorial(session);
    }

    /// Ends the skip with what the tutorial's dungeon drops, put in the bag in the commit that
    /// marks the skip's end.
    fn give_tutorial_gear(&mut self, store: &mut Store, session: SessionId) {
        let Some(account) = self.members.get(&session).map(|member| member.account) else {
            return;
        };
        let ended = self.with_record(session, |record| {
            record.played_before = Some(PlayedBefore::Skipped);
            serde_json::to_value(&*record).unwrap_or_default()
        });
        let Some(record) = ended else {
            return;
        };
        let gear = self.registry.tutorial_gear(session);
        let commit = |store: &mut Store, filled: &[ItemRow], emptied: &[(u32, u32)]| {
            let marks = [(ADVENTURES_KEY, &record)];
            let stored =
                (store.profile()).set_extras_with_items(account, &marks, (filled, emptied));
            stored.map_err(|error| GrantError::World(error.into()))
        };
        let starter = self.entry.starter_items();
        let given = (None, &gear[..], &[][..], Room::default());
        let given = self.moved_by(BagCause::Moved, |host| {
            (host.registry).grant_items_with(store, account, given, &starter, commit)
        });
        match given {
            Ok((change, ())) => {
                self.route(change.events, None);
            }
            // The mark goes with the record's own write.
            Err(error) => warn!(account = %account, %error, "the tutorial's gear not given"),
        }
    }

    /// Takes `session`'s player from the tutorial's world to the hub once nothing but its arrival
    /// there is left of the tutorial.
    fn leave_tutorial(&mut self, session: SessionId) {
        let data = ThreadData::builtin();
        let only_hub = (self.quest_record(session)).is_some_and(|record| {
            !record.tutorial_pending(data) && !record.reached(&data.tutorial_done)
        });
        if only_hub && self.world_kind_of(session) == Some(WorldKind::Tutorial) {
            self.take_trip(session, Destination::Hub);
        }
    }
}
