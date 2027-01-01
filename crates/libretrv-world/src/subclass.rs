//! A player's subclasses: each class it owns may take another class it owns as its subclass, whose
//! stat records and power rank the player has while that class is active
//! ([`crate::stats::Source::Subclass`]; the subclass and star chart design).

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use libretrv_content::tables::{Condition, EffectDetail, Prefabs, prefab_key};
use libretrv_store::Store;
use serde::Deserialize;

use crate::class::ClassId;
use crate::data::DataError;
use crate::effects::in_band;
use crate::events::{Outgoing, SessionId};
use crate::registry::Registry;
use crate::stats::Restat;
use crate::{WorldContent, WorldError, progress};

/// The least time between two of a player's subclass changes (`FUN_1406473e0`: 0.5 s).
pub const SUBCLASS_CHANGE_GAP: Duration = Duration::from_millis(500);

/// The class level some class of the player must have reached before it may take a subclass
/// (`FUN_1406473e0`; the character sheet shows the slot locked until then).
pub const SUBCLASS_UNLOCK_LEVEL: u32 = 10;

/// What a subclass passive's tier gates read of its player: its subclass's power rank
/// ([`Registry::class_power_rank`]) and level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Standing {
    pub(crate) power_rank: i64,
    pub(crate) level: i64,
}

impl Standing {
    /// Whether `condition`, a subclass power rank or level band, holds for `standing`; never
    /// without a subclass, and `None` for any other condition.
    pub(crate) fn holds(standing: Option<Self>, condition: &Condition) -> Option<bool> {
        let (value, (low, high, mode)) = match condition {
            Condition::SubclassPowerRank { low, high, mode } => {
                (standing.map(|s| s.power_rank), (low, high, mode))
            }
            Condition::SubclassLevel { low, high, mode } => {
                (standing.map(|s| s.level), (low, high, mode))
            }
            _ => return None,
        };
        Some(value.is_some_and(|value| in_band(*mode, *low, *high, value)))
    }
}

/// The Boomeranger's fairy and the Dracolyte's burn, by the paths of their files.
const FAIRY: &str = "abilities/subclass/adventurer/adventurer_effect";
const BURN: &str = "abilities/subclass/dracolyte/dracolyte_effect";

pub(crate) const SUBCLASS_YAML: &str = include_str!("../../../data/subclass.yaml");

/// data/subclass.yaml.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubclassData {
    /// The Dracolyte's chances at 35,000 and 40,000, by tier.
    #[serde(deserialize_with = "crate::data::unique")]
    burn_chances: BTreeMap<u32, f64>,
}

impl SubclassData {
    /// The data file trvd started with ([`crate::start_data`]).
    fn builtin() -> &'static Self {
        static BUILTIN: LazyLock<SubclassData> = LazyLock::new(|| {
            let text = crate::start_data::text("subclass.yaml", SUBCLASS_YAML);
            SubclassData::parse(text).expect("data/subclass.yaml")
        });
        &BUILTIN
    }

    /// The data of `text`; a tier other than 8 and 9 or a chance outside 0 to 1 refuses it.
    pub(crate) fn parse(text: &str) -> Result<Self, DataError> {
        let fault = |what: String| DataError(format!("subclass.yaml: {what}"));
        let data: Self = serde_norway::from_str(text).map_err(|error| fault(error.to_string()))?;
        if !data.burn_chances.keys().copied().eq([8, 9]) {
            return Err(fault("burn_chances takes tiers 8 and 9".to_owned()));
        }
        if !(data.burn_chances.values()).all(|chance| (0.0..=1.0).contains(chance)) {
            return Err(fault("a burn chance is 0 to 1".to_owned()));
        }
        Ok(data)
    }
}

/// The fairy's heals at 35,000 and 40,000, 45 and 50 %, which no file of the game's names.
pub(crate) fn unnamed_heals() -> impl Iterator<Item = String> {
    (8..=9).map(|tier| format!("{FAIRY}_heal_tier{tier}"))
}

/// Gives the last two tiers, from 35,000 and 40,000 on, what the game's files leave out: the
/// fairy's go on with the seventh's heal, and the burn's do not exist. Their triggers are never
/// told, so that a client needs no file of them.
pub(crate) fn mend_last_tiers(prefabs: &mut Prefabs) {
    for tier in 8..=9 {
        let heal = format!("{FAIRY}_heal_tier{tier}");
        let Some(mut spawn) = prefabs
            .get(&format!("{FAIRY}_spawn_heal_tier{tier}"))
            .filter(|_| prefabs.get(&heal).is_some())
            .cloned()
        else {
            continue;
        };
        if let Some(EffectDetail::Trigger(on)) = spawn.effect.as_mut().map(|e| &mut e.detail) {
            on.applies.effect = heal;
            prefabs.add(spawn);
        }
    }
    for (&tier, &chance) in &SubclassData::builtin().burn_chances {
        let path = format!("{BURN}_tier{tier}");
        // The fairy's band is that of every class.
        let band = prefabs
            .get(&format!("{FAIRY}_tier{tier}"))
            .map(|of| of.requirements.clone());
        let seventh = prefabs.get(&format!("{BURN}_tier7")).cloned();
        let Some((mut burn, band)) = seventh.zip(band).filter(|_| prefabs.get(&path).is_none())
        else {
            continue;
        };
        if let Some(EffectDetail::Trigger(on)) = burn.effect.as_mut().map(|e| &mut e.detail) {
            on.chance = chance;
            burn.path = path;
            burn.requirements = band;
            prefabs.add(burn);
        }
    }
}

/// The subclass gates of the chain `passive` wears: every subclass band among the requirements of
/// the prefabs it reaches, those under a `setall` or `setnone` too.
fn gates(content: &WorldContent, passive: &str) -> Vec<Condition> {
    let Some(ability) = content.abilities.get(passive) else {
        return Vec::new();
    };
    let reach = content.prefabs.reach(ability.reaches());
    let requirements = reach.prefabs.iter().filter_map(|p| p.requirements.as_ref());
    let mut conditions: Vec<&Condition> = requirements.flat_map(|r| &r.conditions).collect();
    let mut gates = Vec::new();
    while let Some(condition) = conditions.pop() {
        match condition {
            Condition::SetAll(inner) | Condition::SetNone(inner) => conditions.extend(inner),
            gate if Standing::holds(None, gate).is_some() => gates.push(gate.clone()),
            _ => {}
        }
    }
    gates
}

/// Why a subclass was refused. Messages hold class ids only.
#[derive(Debug, thiserror::Error)]
pub enum SubclassRefusal {
    /// The class or the subclass is not in the class table.
    #[error("class {0} is not in the class table")]
    UnknownClass(ClassId),
    /// The account does not own the class or the subclass.
    #[error("class {0} is not owned")]
    NotOwned(ClassId),
    /// A class cannot be its own subclass.
    #[error("a class cannot be its own subclass")]
    ItsOwn,
    /// The class has that subclass already.
    #[error("the class has that subclass already")]
    Unchanged,
    /// No class of the player has reached [`SUBCLASS_UNLOCK_LEVEL`].
    #[error("no class has reached level {SUBCLASS_UNLOCK_LEVEL}")]
    Locked,
    /// The player's last change was less than [`SUBCLASS_CHANGE_GAP`] ago.
    #[error("the last subclass change was less than 0.5 s ago")]
    TooSoon,
    /// The player is in no world, or the store failed.
    #[error(transparent)]
    World(#[from] WorldError),
}

impl Registry {
    /// The subclasses of `session`'s player's classes; `None` when it is in no world.
    #[must_use]
    pub fn subclasses(&self, session: SessionId) -> Option<&BTreeMap<ClassId, ClassId>> {
        self.player(session).map(|player| &player.subclasses)
    }

    /// Whether `session`'s player may give `class` the subclass `subclass` at `now`, as a
    /// client's `SetSubclass` asks.
    pub fn check_subclass(
        &self,
        store: &mut Store,
        session: SessionId,
        (class, subclass): (ClassId, ClassId),
        now: Instant,
    ) -> Result<(), SubclassRefusal> {
        self.check_assignment(store, session, class, Some(subclass))?;
        let player = self
            .player(session)
            .ok_or(WorldError::UnknownSession(session))?;
        if player.subclasses.get(&class) == Some(&subclass) {
            return Err(SubclassRefusal::Unchanged);
        }
        let top = player.progress.values().map(|p| p.level).max();
        if top.unwrap_or(progress::Progress::START.level) < SUBCLASS_UNLOCK_LEVEL {
            return Err(SubclassRefusal::Locked);
        }
        let since = player
            .subclass_changed
            .map(|at| now.saturating_duration_since(at));
        if since.is_some_and(|since| since < SUBCLASS_CHANGE_GAP) {
            return Err(SubclassRefusal::TooSoon);
        }
        Ok(())
    }

    /// Gives `class` of `session`'s player the subclass `subclass` at `now` when
    /// [`Registry::check_subclass`] allows it: when `class` is the active class, its stats follow
    /// (every player of its world is told, the player its power rank when it changed).
    pub fn set_subclass(
        &mut self,
        store: &mut Store,
        session: SessionId,
        (class, subclass): (ClassId, ClassId),
        now: Instant,
    ) -> Result<Vec<Outgoing>, SubclassRefusal> {
        self.check_subclass(store, session, (class, subclass), now)?;
        let events = self.put_subclass(session, class, Some(subclass));
        if let Some(player) = self.player_mut(session) {
            player.subclass_changed = Some(now);
        }
        Ok(events)
    }

    /// An admin's subclass of `class` for `session`'s player, `None` to clear it (trvd's
    /// `subclass.set`): checked only for the classes owned and the subclass not the class itself,
    /// then applied as [`Registry::set_subclass`] applies it.
    pub fn assign_subclass(
        &mut self,
        store: &mut Store,
        session: SessionId,
        class: ClassId,
        subclass: Option<ClassId>,
    ) -> Result<Vec<Outgoing>, SubclassRefusal> {
        self.check_assignment(store, session, class, subclass)?;
        Ok(self.put_subclass(session, class, subclass))
    }

    /// The checks of every subclass change: both classes known and owned, and the subclass not the
    /// class itself.
    fn check_assignment(
        &self,
        store: &mut Store,
        session: SessionId,
        class: ClassId,
        subclass: Option<ClassId>,
    ) -> Result<(), SubclassRefusal> {
        let account = self
            .player(session)
            .ok_or(WorldError::UnknownSession(session))?
            .account;
        for asked in std::iter::once(class).chain(subclass) {
            if !self.content().classes.contains(asked) {
                return Err(SubclassRefusal::UnknownClass(asked));
            }
            if !self.owns_class(store, account, asked)? {
                return Err(SubclassRefusal::NotOwned(asked));
            }
        }
        if subclass == Some(class) {
            return Err(SubclassRefusal::ItsOwn);
        }
        Ok(())
    }

    /// How many classes `session`'s player owns at `level` and `power_rank` or above
    /// ([`Registry::class_power_rank`]): the subclass badge's count (trvd's badges).
    pub fn classes_at(
        &self,
        store: &mut Store,
        session: SessionId,
        (level, power_rank): (i64, i64),
    ) -> Result<usize, WorldError> {
        let player = (self.player(session)).ok_or(WorldError::UnknownSession(session))?;
        let mut count = 0;
        for entry in self.content().classes.iter() {
            let at = player.progress.get(&entry.id).copied().unwrap_or_default();
            let rank = self.class_power_rank(session, entry.id).unwrap_or(i64::MIN);
            // The store is asked only of a class that reaches both.
            if i64::from(at.level) >= level
                && rank >= power_rank
                && self.owns_class(store, player.account, entry.id)?
            {
                count += 1;
            }
        }
        Ok(count)
    }

    /// Works out `session`'s player's [`Standing`] again and, when a gate of the passive it wears
    /// for its subclass changed whether it holds, wears that passive anew at `now`:
    /// what that tells. Nothing for a player in no world.
    pub(crate) fn follow_subclass(&mut self, session: SessionId, now: Instant) -> Vec<Outgoing> {
        let Some(player) = self.player(session) else {
            return Vec::new();
        };
        let subclass = player.subclasses.get(&player.class).copied();
        let standing = subclass.and_then(|sub| {
            let level = player.progress.get(&sub).copied().unwrap_or_default().level;
            Some(Standing {
                power_rank: self.class_power_rank(session, sub)?,
                level: i64::from(level),
            })
        });
        let was = player.subclass_standing;
        let content = Arc::clone(self.content());
        let passive = subclass
            .and_then(|sub| content.classes.get(sub))
            .and_then(|entry| content.abilities.subclass_passive(&entry.key))
            .map(prefab_key);
        let worn = |path: &str| prefab_key(path) == passive.as_deref().unwrap_or_default();
        let wears = passive.is_some() && player.worn.iter().any(|on| worn(&on.path));
        if let Some(player) = self.player_mut(session) {
            player.subclass_standing = standing;
        }
        if was == standing || !wears {
            return Vec::new();
        }
        let gates = gates(&content, passive.as_deref().unwrap_or_default());
        let held = |standing| -> Vec<Option<bool>> {
            (gates.iter())
                .map(|gate| Standing::holds(standing, gate))
                .collect()
        };
        if held(was) == held(standing) {
            return Vec::new();
        }
        self.located_mut(session)
            .map(|instance| instance.put_on_worn(session, |on| worn(&on.path), false, now))
            .unwrap_or_default()
    }

    /// Sets the subclass of `class`, restating when it is the active class.
    fn put_subclass(
        &mut self,
        session: SessionId,
        class: ClassId,
        subclass: Option<ClassId>,
    ) -> Vec<Outgoing> {
        let Some(player) = self.player_mut(session) else {
            return Vec::new();
        };
        match subclass {
            Some(subclass) => player.subclasses.insert(class, subclass),
            None => player.subclasses.remove(&class),
        };
        if player.class != class {
            return Vec::new();
        }
        let what = Restat {
            class: true,
            equipment: false,
        };
        self.restat(session, what)
    }
}

#[cfg(test)]
mod tests {
    use libretrv_content::tables::Readiness;

    use super::*;

    /// With the install, from 35,000 on the fairy heals 45 and then 50 %, and the burn goes on at
    /// its raised chances, in the bands of the other classes, told to nobody.
    #[test]
    fn last_tiers_have_their_passives() {
        let Some(root) = std::env::var_os("TRV_INSTALL") else {
            eprintln!("TRV_INSTALL is not set: skipped");
            return;
        };
        let install = libretrv_content::Install::open(root).unwrap();
        let content = WorldContent::from_install(&install, "en").unwrap();
        let prefabs = &content.prefabs;
        let trigger = |path: &str| {
            let found = prefabs.get(path).expect(path);
            match &found.effect.as_ref().expect(path).detail {
                EffectDetail::Trigger(on) => (on.chance, on.cooldown, on.applies.effect.clone()),
                other => panic!("{path}: {other:?}"),
            }
        };
        for tier in 8..=9 {
            let heal = format!("{FAIRY}_heal_tier{tier}");
            assert_eq!(trigger(&format!("{FAIRY}_spawn_heal_tier{tier}")).2, heal);
            let shown = format!("{:?}", prefabs.get(&heal).unwrap().effect);
            let share = ["0.45", "0.5"][tier - 8];
            assert!(shown.contains(&format!("health_share: {share}")), "{shown}");
        }
        let seventh = trigger(&format!("{BURN}_tier7"));
        for (tier, chance) in [(8, 0.25), (9, 0.3)] {
            let path = format!("{BURN}_tier{tier}");
            assert_eq!(trigger(&path), (chance, seventh.1, seventh.2.clone()));
            let burn = prefabs.get(&path).unwrap();
            assert!(!crate::effects::shows(burn));
            let fairy = prefabs.get(&format!("{FAIRY}_tier{tier}")).unwrap();
            assert_eq!(burn.requirements, fairy.requirements);
        }
        for class in ["adventurer", "dracolyte"] {
            let passive = format!("abilities/subclass/{class}/{class}");
            assert!(content.abilities.engine_ready(&passive), "{class}");
            let bands = gates(&content, &passive);
            for rank in [0, 29_999, 34_999, 35_000, 39_999, 40_000, 60_000] {
                let standing = Some(Standing {
                    power_rank: rank,
                    level: 30,
                });
                let ranks = bands
                    .iter()
                    .filter(|gate| matches!(gate, Condition::SubclassPowerRank { .. }));
                let open = ranks.filter(|gate| Standing::holds(standing, gate) == Some(true));
                assert_eq!(open.count(), 1, "{class} at {rank}");
            }
        }
        for tier in 8..=9 {
            let burn = format!("{BURN}_tier{tier}");
            assert!(Readiness::of_chain(&burn, prefabs).chain_ready());
        }
    }
}
