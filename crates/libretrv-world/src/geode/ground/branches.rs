//! The signed branches of each path: `per_tier` of them a tier, at junction rooms `junction` of
//! its rooms there, `double` of the junctions taking two. Each leaves by a level face, runs
//! `length` rooms (its end included) in its junction's tier, and has the branch airlock on its
//! junction face.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::CaveData;
use super::walk::{self, Airlock, Layout, Role, Steps};
use crate::delves::ground::Dice;

/// cave_x.yaml `branches`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BranchData {
    pub per_tier: BTreeMap<u32, f64>,
    pub junction: [u32; 2],
    pub double: f64,
    /// The first step's weights, in the frame of the path's heading.
    pub faces: Steps,
    pub length: BTreeMap<u32, f64>,
    pub src: String,
}

/// Lays the branches of every tier of every path.
pub fn lay(layout: &mut Layout, data: &CaveData, dice: &mut Dice) {
    let rule = &data.branches;
    for k in 0..layout.paths.len() {
        let tiers = u8::try_from(layout.paths[k].planes.len() + 1).unwrap_or(u8::MAX);
        for tier in 1..=tiers {
            let path: Vec<usize> = (layout.paths[k].rooms.iter().copied())
                .filter(|&k| layout.rooms[k].tier == tier && layout.rooms[k].role != Role::End)
                .collect();
            let count = number(&rule.per_tier, dice);
            let [first, last] = rule.junction;
            let mut junctions: Vec<usize> = (first..=last)
                .filter_map(|n| path.get(usize::try_from(n).ok()?.checked_sub(1)?).copied())
                .collect();
            let mut laid = 0;
            while laid < count && !junctions.is_empty() {
                let from = junctions.swap_remove(dice.below(junctions.len() as u64) as usize);
                let two = laid + 2 <= count && dice.unit() < rule.double;
                for _ in 0..if two { 2 } else { 1 } {
                    laid += u32::from(grow(layout, data, from, dice));
                }
            }
        }
    }
}

/// A number drawn from `weights`.
fn number(weights: &BTreeMap<u32, f64>, dice: &mut Dice) -> u32 {
    let weights: Vec<(u32, f64)> = weights.iter().map(|(&n, &w)| (n, w)).collect();
    dice.weighted(&weights).map_or(1, |k| weights[k].0)
}

/// Grows a branch off room `from` behind an airlock; false when no face of it is free.
fn grow(layout: &mut Layout, data: &CaveData, from: usize, dice: &mut Dice) -> bool {
    let rule = &data.branches;
    let heading = layout.rooms[from].heading;
    let first = walk::draw(
        |step| rule.faces.of(step, heading),
        |step| walk::opens(layout, from, step),
        dice,
    );
    let Some(first) = first else {
        return false;
    };
    let length = number(&rule.length, dice);
    layout.airlocks.push(Airlock {
        near: layout.rooms[from].slot,
        step: first,
        tier: None,
    });
    walk::branch(layout, data, from, first, length, dice);
    true
}
