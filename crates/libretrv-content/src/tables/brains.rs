//! The brain classes of the NPC prefabs: each creature of [`CREATURE_PREFABS`] by the class its
//! behaviour host (0xDE) names in f0 (`immobile`, `wanderer`, `scriptable`, ...), and how each
//! `wanderer` goes about ([`Wander`]).

use std::collections::BTreeMap;

use serde::Serialize;

use super::activities::NPC_PREFABS;
use super::catalog::text;
use crate::binfab::{self, Value};
use crate::{Error, Install};

/// The behaviour host's component type.
const BEHAVIOUR_HOST: u64 = 0xDE;

/// The brain's component type: f3 how often it decides, f12 its pace.
const BRAIN: u64 = 0x56;

/// The class of those that walk or turn by themselves.
const WANDERER: &str = "wanderer";

/// The entity kind of a creature, 44 (`0x58` zigzag).
const CREATURE: u8 = 0x58;

/// Where the install files its creatures.
const CREATURE_PREFABS: [&str; 2] = [NPC_PREFABS, "prefabs/placeable/block/npc/**"];

/// How a creature of the `wanderer` brain goes about, each by its own prefab. Many never walk: a
/// merchant turns at every decision, a dressed-up Qubesly at one of four. The official server's did
/// so, all 40 kinds seen in seven recordings; none whose `walks` is 0 took a step.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Wander {
    /// The chance of a decision to turn, when it isn't to walk (0xDE's class f0).
    pub turns: f32,
    /// The chance of a decision to walk (0xDE's class f1).
    pub walks: f32,
    /// How far a walk goes at most, in blocks (0xDE's class f2).
    pub radius: f32,
    /// The time between two decisions, in seconds (0x56 f3).
    pub decides: f32,
    /// Its pace, a share of its full speed (0x56 f12).
    pub pace: f32,
}

impl Default for Wander {
    /// A hub animal's, which most have.
    fn default() -> Self {
        Self {
            turns: 0.25,
            walks: 0.5,
            radius: 2.0,
            decides: 1.3,
            pace: 0.3,
        }
    }
}

/// The brain class of every NPC creature prefab by path (`npc/outpost/adventurine_merchant`),
/// ASCII case folded.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct NpcBrains {
    by_path: BTreeMap<String, String>,
    wanderers: BTreeMap<String, Wander>,
}

impl NpcBrains {
    /// Reads the brain class of every creature the install files in `npc/` and
    /// `placeable/block/npc/`; empty where the install has none.
    pub fn load(install: &Install) -> Result<Self, Error> {
        let mut brains = Self::default();
        for prefabs in CREATURE_PREFABS {
            for entry in install.entries(prefabs)? {
                let data = install.read_entry(entry)?;
                if let Some((class, wander)) = brain_and_wander(&data) {
                    let path = key(entry.path());
                    if let Some(wander) = wander {
                        brains.wanderers.insert(path.clone(), wander);
                    }
                    brains.by_path.insert(path, class);
                }
            }
        }
        Ok(brains)
    }

    /// A table of the given `(path, class)` pairs, paths as [`NpcBrains::brain`] takes them. Its
    /// wanderers go about by [`Wander::default`].
    #[must_use]
    pub fn from_brains<P: AsRef<str>, C: Into<String>>(
        brains: impl IntoIterator<Item = (P, C)>,
    ) -> Self {
        let by_path: BTreeMap<String, String> = brains
            .into_iter()
            .map(|(path, class)| (key(path.as_ref()), class.into()))
            .collect();
        let wanderers = (by_path.iter())
            .filter(|(_, class)| *class == WANDERER)
            .map(|(path, _)| (path.clone(), Wander::default()))
            .collect();
        Self { by_path, wanderers }
    }

    /// The same, `path` a wanderer that goes about by `wander`.
    #[must_use]
    pub fn with_wanderer(mut self, path: &str, wander: Wander) -> Self {
        self.by_path.insert(key(path), WANDERER.to_owned());
        self.wanderers.insert(key(path), wander);
        self
    }

    /// How the creature prefab `path` goes about; `None` for one that is no wanderer.
    #[must_use]
    pub fn wander(&self, path: &str) -> Option<Wander> {
        self.wanderers.get(&key(path)).copied()
    }

    /// The brain class of the creature prefab `path` (`prefabs/` and `.binfab` left out), ASCII
    /// case ignored; `None` for one that is no creature with a brain.
    #[must_use]
    pub fn brain(&self, path: &str) -> Option<&str> {
        self.by_path.get(&key(path)).map(String::as_str)
    }

    /// How many creatures the table holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.by_path.len()
    }

    /// Whether it holds none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_path.is_empty()
    }
}

/// A prefab's path as the table keeps it.
fn key(path: &str) -> String {
    let path = path.trim_start_matches("prefabs/");
    path.trim_end_matches(".binfab").to_ascii_lowercase()
}

/// The brain class of a creature prefab's bytes: its behaviour host's f0, a polymorphic object
/// whose type name is the class; `None` for another kind or a creature without one.
#[must_use]
pub fn brain_of(data: &[u8]) -> Option<String> {
    brain_and_wander(data).map(|(class, _)| class)
}

/// The same, and a wanderer's [`Wander`], the values its prefab leaves out 0 for the three of its
/// class and the default for the others.
fn brain_and_wander(data: &[u8]) -> Option<(String, Option<Wander>)> {
    let entity = binfab::parse_entity(data).ok()?;
    if entity.kind != CREATURE {
        return None;
    }
    let host = binfab::parse_sections(entity.component(BEHAVIOUR_HOST)?);
    let definition = host.sections.first()?.get(0).and_then(Value::as_object)?;
    let class = text(definition, 0);
    let wander = (class == WANDERER).then(|| {
        let own = definition.get(1).and_then(Value::as_object);
        let of_class = |field| own.and_then(|own| own.get(field)?.as_f32()).unwrap_or(0.0);
        let brain = entity.component(BRAIN).map(binfab::parse_sections);
        let brain = brain.as_ref().and_then(|brain| brain.sections.first());
        let of_brain = |field| brain.and_then(|brain| brain.get(field)?.as_f32());
        let default = Wander::default();
        Wander {
            turns: of_class(0),
            walks: of_class(1),
            radius: of_class(2),
            decides: of_brain(3)
                .filter(|time| *time > 0.0)
                .unwrap_or(default.decides),
            pace: of_brain(12)
                .filter(|pace| *pace > 0.0)
                .unwrap_or(default.pace),
        }
    });
    (!class.is_empty()).then_some((class, wander))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::write_install;

    /// A creature prefab whose behaviour host names `class` (the install's form: f0 the class's
    /// object, f1 -1).
    fn creature(class: &str) -> Vec<u8> {
        let mut host = vec![0x2e, 0x08, u8::try_from(class.len()).unwrap()];
        host.extend_from_slice(class.as_bytes());
        host.extend_from_slice(&[0xae, 0x01, 0x1e, 0x1e, 0x10, 0x01, 0x1e]);
        let mut components = vec![0xde, 0x01, u8::try_from(host.len()).unwrap()];
        components.extend(host);
        let mut entity = vec![CREATURE, 0x00, u8::try_from(components.len()).unwrap()];
        entity.extend(components);
        entity
    }

    /// The geode hub's Amberine is placed as a block's NPC. Her brain is read alongside those of
    /// the `npc/` creatures, so she starts like any `scriptable` NPC (trvd's world host,
    /// `golden_thread`).
    #[test]
    fn block_creatures_get_brains() {
        let dir = tempfile::tempdir().expect("tempdir");
        let amberine = "placeable/block/npc/scriptable_npc_pebble_amberine_interactive";
        let files = vec![
            (
                "prefabs/npc/hub/qubesly_scriptable_01.binfab",
                creature("scriptable"),
            ),
            (
                "prefabs/npc/merchant_granny_hub.binfab",
                creature("wanderer"),
            ),
            (
                "prefabs/placeable/block/npc/scriptable_npc_pebble_amberine_interactive.binfab",
                creature("scriptable"),
            ),
            (
                "prefabs/placeable/block/sign.binfab",
                creature("scriptable"),
            ),
        ];
        write_install(dir.path(), &files);
        let install = Install::open(dir.path()).expect("open");
        let brains = NpcBrains::load(&install).expect("brains");
        assert_eq!(brains.brain(amberine), Some("scriptable"));
        assert_eq!(
            brains.brain(&format!("prefabs/{amberine}.binfab")),
            Some("scriptable")
        );
        assert_eq!(
            brains.brain("npc/hub/qubesly_scriptable_01"),
            Some("scriptable")
        );
        assert_eq!(brains.brain("npc/merchant_granny_hub"), Some("wanderer"));
        assert_eq!(brains.brain("placeable/block/sign"), None);
        assert_eq!(brains.len(), 3);
    }
}
