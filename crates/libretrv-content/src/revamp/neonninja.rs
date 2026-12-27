//! The numbers of the Neon Ninja's revamp (data/revamps/neonninja.yaml, whose comments say what
//! each does).

use serde::Deserialize;

/// Its `numbers`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NeonNinja {
    pub energy_blade: EnergyBlade,
    pub ramp: Ramp,
    pub final_technique: FinalTechnique,
}

/// Energy Blade: today's Final Technique, shorter, and as key 1.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnergyBlade {
    /// How long its swords last, in seconds.
    pub lasts: f64,
    /// Its cooldown, in seconds, from its use.
    pub cooldown: f64,
}

/// The stacks a ninja's energy swords put on an enemy.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ramp {
    /// What each stack adds to what the enemy takes from the ninja, as a share.
    pub bonus: f64,
    /// The most an enemy holds.
    pub most: u32,
    /// How long after the last one all go, in seconds.
    pub lasts: f64,
}

/// Final Technique: a charged dash whose enemies are then slashed one after another.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FinalTechnique {
    /// Its cooldown, in seconds, from its release.
    pub cooldown: f64,
    /// How long a full charge takes, in seconds.
    pub charge: f32,
    /// The slashes of a tap and of a full charge.
    pub slashes: [u32; 2],
    /// When the first slash comes after the dash, in seconds.
    pub first: f32,
    /// How long one slash comes after another, in seconds.
    pub apart: f32,
    /// How long a slash takes to cross, in seconds, as the original client is shown it.
    pub crosses: f32,
    /// A slash's damage as a share of the thrown star's.
    pub share: f32,
    /// The throw of the stars, whose fuel and tiers count for a slash too.
    pub throw: String,
    /// The star's hit at each tier of the throw: prefabs whose damage over time begins with it.
    pub stars: Vec<String>,
    /// What an enemy that is not a slash's target takes of it, as a share.
    pub collateral: f32,
    /// How far a slash goes to each side of its target, in blocks.
    pub reach: f32,
    /// Its half width, in blocks.
    pub radius: f32,
    /// How far it tilts from level, up or down, in degrees.
    pub tilt: f32,
    /// How far apart, seen from the enemy, the beginnings of two slashes on it in a row lie, in
    /// degrees.
    pub turn: f32,
    /// How often a direction is drawn before a slash settles for less.
    pub draws: u32,
    /// The clone left where the last slash on an enemy ends.
    pub clone: String,
    /// The effect of the class gem, with which slashes add to the ramp and gain by it.
    pub gem: String,
}

impl FinalTechnique {
    /// The slashes of a charge held `held` seconds: evenly from the first number to the second over
    /// the charge, to the nearest whole one, and no more after it.
    #[must_use]
    pub fn slashes_of(&self, held: f32) -> u32 {
        let [tapped, full] = self.slashes;
        let share = if self.charge > 0.0 {
            (held / self.charge).clamp(0.0, 1.0)
        } else {
            1.0
        };
        tapped + (full.saturating_sub(tapped) as f32 * share).round() as u32
    }
}
