//! A mob's parts that come off as its health falls and are back as it heals (0x1B2).

use libretrv_content::tables::{PartEntry, Prefab};

use crate::ability_entities::sweep::Body;
use crate::events::{Dressed, EntityId, Outgoing, WorldEvent};
use crate::instance::Sim;

/// A mob's or a minion's parts: its prefab's entries and rig pieces, which are off, and a minion's
/// owner and skeleton.
#[derive(Debug, Clone)]
pub(crate) struct Parts {
    entries: Vec<PartEntry>,
    pieces: usize,
    off: Vec<bool>,
    dressed: Option<(EntityId, String)>,
    /// The body with every part on, once one came off.
    whole: Option<Body>,
}

impl Parts {
    /// Those of a boss or a minion of `prefab`, all on; `None` for a prefab with none.
    pub(crate) fn of(prefab: &Prefab) -> Option<Self> {
        (!prefab.parts.is_empty()).then(|| Self {
            off: vec![false; prefab.parts.len()],
            entries: prefab.parts.clone(),
            pieces: prefab.pieces,
            dressed: None,
            whole: None,
        })
    }

    /// Those of a minion of `prefab`, whose rig `owner`'s skin may dress.
    pub(crate) fn of_minion(prefab: &Prefab, owner: EntityId) -> Option<Self> {
        let skeleton = prefab.rig.as_ref().map(|rig| rig.skeleton.clone());
        let dressed = skeleton.map(|skeleton| (owner, skeleton));
        Self::of(prefab).map(|parts| Self { dressed, ..parts })
    }

    /// The entries still on whose share is above `fraction`, in list order, now off.
    fn shed(&mut self, fraction: f32) -> Vec<usize> {
        let entries = self.entries.iter().zip(&mut self.off).enumerate();
        let due = entries.filter(|(_, (entry, off))| !**off && entry.share > fraction);
        due.map(|(index, (_, off))| {
            *off = true;
            index
        })
        .collect()
    }

    /// The entries off whose share is no longer above `fraction`, in list order, now back on; none
    /// of a minion's.
    fn regain(&mut self, fraction: f32) -> Vec<usize> {
        if self.dressed.is_some() {
            return Vec::new();
        }
        let entries = self.entries.iter().zip(&mut self.off).enumerate();
        let due = entries.filter(|(_, (entry, off))| **off && entry.share <= fraction);
        due.map(|(index, (_, off))| {
            *off = false;
            index
        })
        .collect()
    }

    /// The whole body without the shapes of the parts that are off.
    fn body(&self) -> Option<Body> {
        let off = self.off.iter().zip(&self.entries).filter(|(off, _)| **off);
        off.fold(self.whole.clone(), |body, (_, entry)| {
            let without = body.as_ref()?.without(&entry.attach);
            without.or(body)
        })
    }

    /// The event of the parts `back` on `mob`.
    fn told_back(&self, mob: EntityId, back: &[usize]) -> WorldEvent {
        let erased = self.off.iter().zip(&self.entries);
        let erased = erased.filter(|(off, entry)| **off && entry.piece.is_some());
        WorldEvent::MobPartsBack {
            mob,
            parts: (back.iter())
                .map(|&i| (i, self.entries[i].clone()))
                .collect(),
            entries: self.entries.len(),
            pieces: self.pieces.saturating_sub(erased.count()),
        }
    }

    /// The event of the parts `lost` of `mob`, told as they come off `now` or later.
    fn told(&self, mob: EntityId, lost: &[usize], now: bool) -> WorldEvent {
        let entries = &self.entries;
        let erased = self.off.iter().zip(entries.iter());
        let erased = erased.filter(|(off, entry)| **off && entry.piece.is_some());
        let off = self.off.iter().zip(entries.iter()).filter(|(off, _)| **off);
        let dressed = self.dressed.as_ref().map(|(owner, skeleton)| Dressed {
            owner: *owner,
            skeleton: skeleton.clone(),
            off: off.map(|(_, entry)| entry.attach.clone()).collect(),
        });
        WorldEvent::MobPartsLost {
            mob,
            parts: lost.iter().map(|&i| (i, entries[i].clone())).collect(),
            entries: entries.len(),
            pieces: self.pieces.saturating_sub(erased.count()),
            now,
            dressed,
        }
    }

    /// What a player who comes later is told of `mob`'s parts: all it lost; `None` while every
    /// part is on.
    pub(crate) fn shown(&self, mob: EntityId) -> Option<WorldEvent> {
        let lost: Vec<usize> = (0..self.off.len()).filter(|&i| self.off[i]).collect();
        (!lost.is_empty()).then(|| self.told(mob, &lost, false))
    }
}

impl Sim {
    /// The parts' pass of a tick: the parts each mob and minion sheds or regains, in id order,
    /// each shape on a lost part's bone out of its body until it is back, its viewers told.
    pub(crate) fn shed_parts(&mut self) -> Vec<Outgoing> {
        let mut told = Vec::new();
        for (&holder, parts) in &mut self.ents.parts {
            let Some(vitals) = self.ents.vitals.get(&holder) else {
                continue;
            };
            let fraction = (vitals.now() as i64) as f32 / vitals.max as f32;
            let (lost, back) = (parts.shed(fraction), parts.regain(fraction));
            if lost.is_empty() && back.is_empty() {
                continue;
            }
            if let Some(body) = self.ents.body.get_mut(&holder) {
                parts.whole.get_or_insert_with(|| body.clone());
                if let Some(now) = parts.body() {
                    *body = now;
                }
            }
            if !lost.is_empty() {
                told.push((holder, parts.told(holder, &lost, true)));
            }
            if !back.is_empty() {
                told.push((holder, parts.told_back(holder, &back)));
            }
        }
        (told.iter())
            .flat_map(|(holder, event)| self.to_viewers(*holder, event))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libretrv_content::tables::RigPiece;

    #[test]
    fn parts_return_at_their_shares() {
        let part = |share: f32, key| PartEntry {
            attach: format!("AP_{key}"),
            share,
            sound: String::new(),
            piece: Some(RigPiece {
                key,
                model: format!("zq_{key}"),
            }),
        };
        let prefab = Prefab {
            parts: vec![part(0.8, 1), part(0.6, 2), part(0.4, 3)],
            pieces: 9,
            ..Prefab::default()
        };
        let mut parts = Parts::of(&prefab).unwrap();
        assert_eq!(parts.shed(0.3), [0, 1, 2]);
        assert!(parts.regain(0.3).is_empty());
        assert_eq!(parts.regain(0.6), [1, 2]);
        let WorldEvent::MobPartsBack {
            parts: back,
            pieces,
            ..
        } = parts.told_back(EntityId(7), &[1, 2])
        else {
            panic!("no return");
        };
        assert_eq!((back.len(), pieces), (2, 8));
        assert_eq!((parts.shed(0.5), parts.regain(1.0)), (vec![1], vec![0, 1]));
        assert!(parts.shown(EntityId(7)).is_none());
    }
}
