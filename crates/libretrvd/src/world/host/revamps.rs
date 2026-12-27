//! Class revamps (`classes.revamps`, [`libretrv_content::revamp`]): who has a revamped class's kit,
//! and what the clients that know none are told of one who has.
//!
//! A revamped kit goes to a player whose client said at its login that it knows the revamp
//! ([`crate::sessions::Session::revamps`]); it takes the places of the class's abilities as a gem's
//! swap does ([`WorldHost::swap_ins`]). The original client has none of a revamp's prefabs and may
//! not survive being told one, so for a client that does not know the revamp each stands as the
//! prefab it was made of: in the others' view of the player ([`WorldHost::seen_by`]) and in each
//! event that names one ([`WorldHost::told`]).

use std::borrow::Cow;
use std::sync::Arc;

use libretrv_content::revamp::{Revamp, stand_in};
use libretrv_content::tables::prefab_key;
use libretrv_world::{SessionId, WorldEvent};

use super::{Seat, WorldHost};
use crate::world::content::{Equippable, PlayerProfile};

impl WorldHost {
    /// The revamps in force that a client which said it knows `known` has: all of them for a
    /// puppet, which draws nothing.
    pub(super) fn revamps_known(&self, seat: &Seat, known: &[String]) -> Vec<Arc<Revamp>> {
        let ours = self.registry.content().revamps.iter();
        let puppet = matches!(seat, Seat::Puppet { .. });
        ours.filter(|revamp| puppet || known.contains(&revamp.name()))
            .cloned()
            .collect()
    }

    /// What takes the place of `session`'s player's abilities by its class's revamp, each by the
    /// prefab key it replaces: nothing without one, or where its client does not know it.
    pub(super) fn revamped(&self, session: SessionId) -> Vec<(String, Equippable)> {
        let member = self.members.get(&session);
        let known = member.map_or(&[][..], |member| &member.revamps);
        if known.is_empty() {
            return Vec::new();
        }
        let Some(class) = self.engine_class_key(session) else {
            return Vec::new();
        };
        let revamp = known.iter().find(|revamp| revamp.class() == class);
        let kit = revamp.into_iter().flat_map(|revamp| revamp.kit());
        kit.map(|(from, to)| (prefab_key(from), self.equippable(to)))
            .collect()
    }

    fn equippable(&self, path: &str) -> Equippable {
        let path = prefab_key(path);
        let ability = self.registry.content().abilities.get(&path);
        let slot_type = ability.and_then(|ability| ability.slot_type);
        Equippable {
            slot_type: slot_type.and_then(|t| usize::try_from(t).ok()),
            path,
        }
    }

    /// Which of the revamps in force `to`'s client lacks, a bit for each: above 0, it is told
    /// stand-ins. Players of the same bits are told the same.
    pub(super) fn lacks(&self, to: SessionId) -> u64 {
        let ours = &self.registry.content().revamps;
        if ours.is_empty() {
            return 0;
        }
        let known = self.members.get(&to).map_or(&[][..], |m| &m.revamps);
        let bits = ours.iter().zip(0..u64::BITS);
        bits.filter(|(revamp, _)| !known.iter().any(|k| Arc::ptr_eq(k, revamp)))
            .fold(0, |bits, (_, at)| bits | 1 << at)
    }

    /// The prefab `to`'s client is told for `path`, when not `path` itself.
    fn told_for(&self, to: SessionId, path: &str) -> Option<String> {
        let known = self.members.get(&to).map_or(&[][..], |m| &m.revamps);
        let base = stand_in(&self.registry.content().revamps, path)?;
        stand_in(known, path).is_none().then(|| base.to_owned())
    }

    /// `event` as `to`'s client may be told it.
    pub(super) fn told<'e>(&self, event: &'e WorldEvent, to: SessionId) -> Cow<'e, WorldEvent> {
        if self.lacks(to) == 0 {
            return Cow::Borrowed(event);
        }
        let named: Vec<&String> = match event {
            WorldEvent::EffectAdded { prefab, .. } | WorldEvent::BulletFired { prefab, .. } => {
                vec![prefab]
            }
            WorldEvent::AbilityEntitySpawned(view) => {
                let effects = view.effects.iter().map(|effect| &effect.prefab);
                std::iter::once(&view.prefab).chain(effects).collect()
            }
            _ => return Cow::Borrowed(event),
        };
        if named.iter().all(|path| self.told_for(to, path).is_none()) {
            return Cow::Borrowed(event);
        }
        let mut told = event.clone();
        let change = |path: &mut String| {
            if let Some(base) = self.told_for(to, path) {
                *path = base;
            }
        };
        match &mut told {
            WorldEvent::EffectAdded { prefab, .. } | WorldEvent::BulletFired { prefab, .. } => {
                change(prefab);
            }
            WorldEvent::AbilityEntitySpawned(view) => {
                change(&mut view.prefab);
                view.effects.iter_mut().for_each(|e| change(&mut e.prefab));
            }
            _ => {}
        }
        Cow::Owned(told)
    }

    /// `profile`, another player's, as `to`'s client may be shown it: each of a revamp's abilities
    /// it does not know as the one it was made of, in the same place.
    pub(super) fn seen_by(&self, to: SessionId, mut profile: PlayerProfile) -> PlayerProfile {
        if self.lacks(to) != 0 {
            for item in profile.swaps.values_mut() {
                if let Some(base) = self.told_for(to, &item.path) {
                    *item = self.equippable(&base);
                }
            }
        }
        profile
    }
}
