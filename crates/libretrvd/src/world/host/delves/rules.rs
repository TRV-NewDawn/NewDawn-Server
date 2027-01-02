//! A delve's world rules on the world host (data/delves/rules.yaml).

use std::collections::BTreeSet;
use std::sync::{Arc, LazyLock};

use libretrv_content::tables::ItemCatalog;
use libretrv_store::{ItemRow, Store, WorldId};
use libretrv_world::abilities::AbilityInput;
use libretrv_world::delves::Refusal;
use libretrv_world::{DelveKind, EntityId, GrantError, SessionId};
use serde::Deserialize;
use tracing::debug;

use super::super::{Delivery, WorldHost};
use crate::protocol;
use crate::world::actions;
use crate::world::build::{self, BuildRequest};

/// The profile key of the rides an account made delve usable, item paths.
pub(in crate::world::host) const RIDES_KEY: &str = "delve_rides";

/// data/delves/rules.yaml, built into the binary.
const RULES_YAML: &str = include_str!("../../../../../../data/delves/rules.yaml");

/// data/delves/rules.yaml: a delve's world rules no prefab gives. Its file holds each value's
/// source.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RulesData {
    #[allow(dead_code, reason = "the file's provenance line")]
    src: String,
    /// The conveyance kinds the world bars.
    barred_rides: Vec<Ride>,
    /// The delve kinds where delve-usable rides pass the bar.
    usable_in: Vec<DelveKind>,
    /// Whether a player places anything.
    placing: bool,
}

impl RulesData {
    /// [`RulesData::barred_rides`], a bit each (bit `kind`, as 0xA2 f6 and the inbox take them).
    fn barred(&self) -> u8 {
        (self.barred_rides.iter()).fold(0, |barred, ride| barred | 1 << *ride as u8)
    }

    /// The conveyance kinds a player of a `mode` delve rides whatever the bar, a bit each. That is
    /// the bar slot's kind of each ride of `items` on its bar (`on_bar`: prefab and slot type)
    /// that is delve usable, or that its player `made` so, in a delve of [`RulesData::usable_in`]. None elsewhere.
    pub(in crate::world::host) fn passed(
        &self,
        mode: DelveKind,
        on_bar: &[(&str, usize)],
        items: &ItemCatalog,
        made: &BTreeSet<String>,
    ) -> u8 {
        if !self.usable_in.contains(&mode) {
            return 0;
        }
        let usable = |path: &str| usable(items, made, path);
        (on_bar.iter())
            .filter(|(path, _)| usable(path))
            .filter_map(|(_, slot)| protocol::conveyance_kind(i64::try_from(*slot).ok()?))
            .filter_map(|kind| u32::try_from(kind).ok())
            .fold(0, |passed, kind| passed | 1 << kind)
    }
}

/// Whether the ride `path` is delve usable, or its player `made` it so (`FUN_1407f5cd0`).
fn usable(items: &ItemCatalog, made: &BTreeSet<String>, path: &str) -> bool {
    items.get(path).is_some_and(|item| item.delve_usable)
        || made.iter().any(|ride| ride.eq_ignore_ascii_case(path))
}

/// A conveyance kind, as the exe's enum names and numbers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Ride {
    Mount = 0,
    Cart = 1,
    Wings = 2,
    Boat = 3,
}

/// The rules, parsed once.
pub(crate) fn data() -> &'static RulesData {
    static DATA: LazyLock<RulesData> = LazyLock::new(|| {
        serde_norway::from_str(RULES_YAML).expect("built-in data/delves/rules.yaml")
    });
    &DATA
}

impl WorldHost {
    /// The conveyance kinds the delve `world` bars, a bit each; none outside a delve's world.
    pub(in crate::world::host) fn delve_barred_rides(&self, world: WorldId) -> u8 {
        match self.registry.delve(world) {
            Some(_) => data().barred(),
            None => 0,
        }
    }

    /// The conveyance kinds `session`'s player may not ride in `world`, a bit each: its delve's
    /// bar but the kinds its bar's delve-usable rides pass; none outside a delve's
    /// world.
    fn delve_rides_of(&self, store: &mut Store, session: SessionId, world: WorldId) -> u8 {
        let Some(delve) = self.registry.delve(world) else {
            return 0;
        };
        let barred = data().barred();
        let mode = delve.order().mode;
        let items = &self.registry.content().items;
        let passed = self.player_profile(store, session).map_or(0, |profile| {
            let on_bar = self.entry.players().chosen_on_bar(&profile);
            data().passed(mode, &on_bar, items, &profile.delve_rides)
        });
        barred & !passed
    }

    /// The conveyance kinds `session`'s player may not ride in `world` once no no-ride holds, a
    /// bit each: in a delve's its own bar, else the world's
    /// ([`WorldHost::barred_rides`]).
    pub(in crate::world::host) fn rides_barred_for(
        &self,
        session: SessionId,
        world: WorldId,
    ) -> u8 {
        let own = (self.registry.delve(world))
            .and_then(|_| self.members.get(&session))
            .map(|member| member.inbox.world_barred());
        own.unwrap_or_else(|| self.barred_rides(world))
    }

    /// `session`'s player, just joined to `world`: in a delve's, its rides barred, to its client
    /// (0xA2 f6) and its connection.
    pub(in crate::world::host) fn delve_rules_joined(
        &mut self,
        store: &mut Store,
        session: SessionId,
        world: WorldId,
    ) {
        let barred = self.delve_rides_of(store, session, world);
        let Some(member) = self.members.get(&session).filter(|_| barred != 0) else {
            return;
        };
        member.inbox.bar_rides(barred);
        let bar = protocol::no_ride_update(member.entity.0, barred);
        self.deliver_frame(session, vec![bar], Delivery::Reliable);
    }

    /// `session`'s player chose another conveyance in a delve's world: its own bar worked out
    /// again and, when it changed, to its connection and its client, which keeps
    /// every kind barred while a no-ride holds.
    pub(in crate::world::host) fn delve_rides_rechosen(
        &mut self,
        store: &mut Store,
        session: SessionId,
    ) {
        let Some(world) = self.registry.world_of(session) else {
            return;
        };
        let barred = self.delve_rides_of(store, session, world);
        let Some(member) = self.members.get(&session).filter(|_| data().barred() != 0) else {
            return;
        };
        if self.registry.delve(world).is_none() || member.inbox.world_barred() == barred {
            return;
        }
        member.inbox.bar_rides(barred);
        let bar = protocol::no_ride_update(member.entity.0, member.inbox.barred_rides());
        self.deliver_frame(session, vec![bar], Delivery::Reliable);
    }

    /// `AddToDelveUsable ()` of `item`, held by `session`'s player: the ride it wears in the item's
    /// slot is delve usable from now on, and one of the item is used up. Whether it was; else its
    /// client hears `OnBlocked`, 0 where nothing is worn there (`FUN_140605140`).
    pub(crate) fn make_delve_usable(
        &mut self,
        store: &mut Store,
        session: SessionId,
        item: i64,
    ) -> bool {
        let content = Arc::clone(self.registry.content());
        let held = u64::try_from(item)
            .ok()
            .and_then(|id| self.registry.inventory(session)?.usable(EntityId(id)))
            .map(|(kind, at, slot)| (kind, at, slot.item.prefab.clone()));
        let Some((kind, at, prefab)) = held else {
            return false;
        };
        let Some(slot) = (content.items.get(&prefab)).and_then(|def| def.delve_unlocks) else {
            return false;
        };
        let Some(profile) = self.player_profile(store, session) else {
            return false;
        };
        let Some(member) = self.members.get(&session) else {
            return false;
        };
        let (account, own) = (member.account, member.entity.0);
        let on_bar = self.entry.players().chosen_on_bar(&profile);
        let worn = (on_bar.iter())
            .find(|(_, on)| i64::try_from(*on) == Ok(slot))
            .map(|(path, _)| (*path).to_owned());
        let mut rides = profile.delve_rides.clone();
        let refused = match &worn {
            None => Some(0),
            Some(path) => usable(&content.items, &rides, path).then_some(1),
        };
        if let Some(why) = refused {
            let answer = protocol::delve_unlock_blocked(own, kind.index(), item, why);
            self.deliver_frame(session, vec![answer], Delivery::Reliable);
            return false;
        }
        rides.extend(worn);
        let kept = serde_json::json!(rides);
        let starter = self.entry.starter_items();
        let commit = |store: &mut Store, filled: &[ItemRow], emptied: &[(u32, u32)]| {
            (store.profile())
                .set_extras_with_items(account, &[(RIDES_KEY, &kept)], (filled, emptied))
                .map_err(|error| GrantError::World(error.into()))
        };
        let taken =
            (self.registry).take_items_with(store, account, (kind, at, 1), &starter, commit);
        let change = match taken {
            Ok((change, ())) => change,
            Err(error) => {
                debug!(session = %session, %error, "a delve unlock not taken");
                return false;
            }
        };
        if let Some(member) = self.members.get_mut(&session) {
            member.delve_rides = rides;
        }
        let answer = protocol::delve_unlock_consumed(own, kind.index(), item);
        self.deliver_frame(session, vec![answer], Delivery::Reliable);
        self.route(change.events, None);
        self.delve_rides_rechosen(store, session);
        true
    }

    /// Whether `input` of `session`'s player is the begin of a conveyance its own bar in a delve's
    /// world bars: then `CancelInteractionRPC (counter)` to its player, the refusal
    /// counted.
    pub(in crate::world::host) fn delve_ride_refused(
        &mut self,
        session: SessionId,
        input: &AbilityInput,
    ) -> bool {
        let AbilityInput::Other { counter, path, .. } = input else {
            return false;
        };
        let world = self.registry.world_of(session);
        let delve = world.filter(|&world| self.registry.delve(world).is_some());
        let barred = delve.map_or(0, |world| self.rides_barred_for(session, world));
        let def = (barred != 0).then(|| self.registry.content().items.get(path));
        let rides = def
            .flatten()
            .is_some_and(|def| actions::rides_barred(def, barred));
        let Some(entity) = self
            .members
            .get(&session)
            .map(|member| member.entity)
            .filter(|_| rides)
        else {
            return false;
        };
        debug!(session = %session, "a mount begun in a delve's world; cancelled");
        let cancel = protocol::cancel_interaction(entity.0, *counter);
        self.deliver_frame(session, vec![cancel], Delivery::Reliable);
        self.count_refused(&Refusal::MountInDelve);
        true
    }

    /// Whether `request` of `session`'s player in `world` is a placement its delve's world refuses:
    /// then the editor gets the cells back as the world holds them, no text, the refusal
    /// counted.
    pub(in crate::world::host) fn delve_place_refused(
        &mut self,
        world: WorldId,
        session: SessionId,
        request: &BuildRequest,
    ) -> bool {
        if data().placing || self.registry.delve(world).is_none() {
            return false;
        }
        let (cells, item) = match request {
            BuildRequest::Place { pos, to, item, .. } => {
                let line = build::line_cells(*pos, to.unwrap_or(*pos), build::MAX_LINE);
                (line, item)
            }
            BuildRequest::PlaceObject { pos, item, .. }
            | BuildRequest::Framework { pos, item, .. } => (vec![*pos], item),
            BuildRequest::Turn { .. }
            | BuildRequest::Damage { .. }
            | BuildRequest::Destroy { .. } => return false,
        };
        debug!(session = %session, request = request.name(), "a placement in a delve's world; the editor gets the cells back");
        self.put_back(world, session, &cells, item);
        self.count_refused(&Refusal::PlaceInDelve);
        true
    }
}
