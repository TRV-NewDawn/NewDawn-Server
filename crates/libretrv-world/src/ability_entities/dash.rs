//! A player's teleport's hits on its way (the neon ninja's Stasis Blade;
//! `FUN_14075cf80`, `FUN_14075b990`, `FUN_14075b790`).

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;

use libretrv_content::tables::{DamageParameters, Rush, UseKind};

use super::{EntitySpawn, Target, cells, unit};
use crate::combat::{MOB_HEIGHT, TARGET_RADIUS, segment_segment};
use crate::events::{EntityId, Outgoing};
use crate::geom::{BlockPos, Position};
use crate::instance::Sim;
use crate::motion::{Blocks, PLAYER_BOUNDS, blink_stop};

/// The radius of a teleport's way, in blocks: its path query is a capsule of 1.0 about it
/// (`FUN_14075cf80` -> `FUN_14090ca10`, `FUN_140f56830`).
pub(crate) const DASH_RADIUS: f32 = 1.0;

/// A charge and a leap's slam wear blocks when their f3 is under this (`FUN_14075bc40`: `f3 < 15`).
const SLAM_WEAR_REACH: f32 = 15.0;

impl Sim {
    /// The hits of `owner`'s teleport at `path` on its way `(from, to)` at `now` over `blocks`:
    /// what they tell, and whom it hit.
    pub(crate) fn dash(
        &mut self,
        blocks: &Blocks,
        owner: EntityId,
        path: &str,
        (from, to): ([f32; 3], [f32; 3]),
        now: Instant,
    ) -> (Vec<Outgoing>, Vec<EntityId>) {
        let content = Arc::clone(&self.content);
        let Some(UseKind::Dash(dash)) = content.abilities.get(path).map(|use_| &use_.kind) else {
            return (Vec::new(), Vec::new());
        };
        let on_way =
            |target: &Target| target.hostile && meets_line(target, (from, to), DASH_RADIUS);
        let targets: Vec<Target> = self
            .targets(owner, now)
            .into_iter()
            .filter(on_way)
            .collect();
        let mut events =
            self.hit_targets(blocks, (owner, owner, None), (&targets, &dash.hit), now, 0);
        let way = ((from, to), DASH_RADIUS);
        events.extend(self.dash_blocks(blocks, owner, way, &dash.hit, &mut BTreeSet::new(), now));
        (events, targets.iter().map(|target| target.entity).collect())
    }

    /// The blocks within `radius` of the way `(from, to)` that `hit` of `owner`'s dash wears at
    /// `now` over `blocks`: none of `worn`, which takes them in, and plants as any other
    /// (`FUN_14075b790`).
    fn dash_blocks(
        &mut self,
        blocks: &Blocks,
        owner: EntityId,
        ((from, to), radius): (([f32; 3], [f32; 3]), f32),
        hit: &DamageParameters,
        worn: &mut BTreeSet<BlockPos>,
        now: Instant,
    ) -> Vec<Outgoing> {
        let attack = hit.hit.block_attack().filter(|attack| attack.damage > 0);
        let Some(attack) = attack.filter(|_| radius < SLAM_WEAR_REACH) else {
            return Vec::new();
        };
        let mut events = Vec::new();
        for cell in cells::way_cells(from, to, radius) {
            if worn.insert(cell) {
                events.extend(self.wear_cell(blocks, owner, cell, attack, now));
            }
        }
        events
    }

    /// `owner`'s blink at `path` along the unit `direction` at `now` over `blocks`:
    /// what its 0x146's birth tells, and where its player stops; nothing for no blink or no owner.
    pub(crate) fn blink(
        &mut self,
        blocks: &Blocks,
        owner: EntityId,
        path: &str,
        direction: [f32; 3],
        now: Instant,
    ) -> (Vec<Outgoing>, Option<[f32; 3]>) {
        let content = Arc::clone(&self.content);
        let ability = content.abilities.get(path);
        let (Some(ability), Some(feet)) = (ability, self.at(owner, now)) else {
            return (Vec::new(), None);
        };
        let UseKind::Blink(blink) = &ability.kind else {
            return (Vec::new(), None);
        };
        let mut events = Vec::new();
        if let Some(spawner) = &ability.spawner {
            let flat = unit([direction[0], 0.0, direction[2]]);
            let yaw = flat.map(super::yaw_of).or_else(|| self.yaw(owner));
            let inherit = (!spawner.stats.is_empty()).then(|| spawner.stats.clone());
            let spawn = EntitySpawn {
                yaw,
                turn: spawner.turn,
                inherit,
                ..EntitySpawn::new(&spawner.prefab, feet, owner)
            };
            events.extend(self.spawn_at(blocks, spawn, now, 0));
        }
        let bounds = PLAYER_BOUNDS.map(|side| side * self.size_factor(owner));
        let delta = direction.map(|axis| axis * blink.distance);
        (events, Some(blink_stop(feet, bounds, delta, blocks)))
    }

    /// The path hit of `owner`'s charge `rush` at `now`, its feet gone from `from` to `to` over
    /// `blocks`: each hostile not in `hit` and each block not in `worn`, which take them in
    /// (`FUN_14075bd30`). What it tells.
    pub(crate) fn rush_path(
        &mut self,
        blocks: &Blocks,
        owner: EntityId,
        rush: &Rush,
        (from, to): ([f32; 3], [f32; 3]),
        (hit, worn): (&mut BTreeSet<EntityId>, &mut BTreeSet<BlockPos>),
        now: Instant,
    ) -> Vec<Outgoing> {
        let Some(lift) = self.lift(owner, now) else {
            return Vec::new();
        };
        let way = (lifted(from, lift), lifted(to, lift));
        let new = |target: &Target| !hit.contains(&target.entity);
        let targets: Vec<Target> = (self.targets(owner, now).into_iter())
            .filter(|target| target.hostile && new(target) && meets_line(target, way, rush.radius))
            .collect();
        hit.extend(targets.iter().map(|target| target.entity));
        let mut events =
            self.hit_targets(blocks, (owner, owner, None), (&targets, &rush.path), now, 0);
        let way = (way, rush.radius);
        events.extend(self.dash_blocks(blocks, owner, way, &rush.path, worn, now));
        events
    }

    /// The end hit of `owner`'s charge `rush` at `now` where it stands, its jump heading along
    /// `heading`: the hostiles about it, and the blocks about the one ahead (`FUN_14075bfc0`).
    /// What it tells.
    pub(crate) fn rush_end(
        &mut self,
        blocks: &Blocks,
        owner: EntityId,
        rush: &Rush,
        heading: [f32; 3],
        now: Instant,
    ) -> Vec<Outgoing> {
        let Some(centre) = self.box_centre(owner, now) else {
            return Vec::new();
        };
        let near =
            |target: &Target| target.hostile && meets_line(target, (centre, centre), rush.radius);
        let targets: Vec<Target> = self.targets(owner, now).into_iter().filter(near).collect();
        let mut events =
            self.hit_targets(blocks, (owner, owner, None), (&targets, &rush.end), now, 0);
        let flat = heading[0].hypot(heading[2]);
        let ahead = || {
            let (x, z) = (centre[0] + heading[0] / flat, centre[2] + heading[2] / flat);
            Position::new(x, centre[1], z).block()
        };
        let cell = if flat > 0.0 { ahead() } else { None };
        let cell = cell.filter(|cell| blocks.shown_cell(*cell).is_some_and(|cell| cell.is_solid()));
        if let Some(cell) = cell {
            let at = Position::centre_of(cell).to_array();
            let about = ((at, at), rush.radius);
            events.extend(self.dash_blocks(
                blocks,
                owner,
                about,
                &rush.end,
                &mut BTreeSet::new(),
                now,
            ));
        }
        events
    }

    /// The slam of `owner`'s leap at `path` where it stands at `now` over `blocks`:
    /// what it tells.
    pub(crate) fn leap_slam(
        &mut self,
        blocks: &Blocks,
        owner: EntityId,
        path: &str,
        now: Instant,
    ) -> Vec<Outgoing> {
        let content = Arc::clone(&self.content);
        let Some(UseKind::Leap(leap)) = content.abilities.get(path).map(|use_| &use_.kind) else {
            return Vec::new();
        };
        let Some(centre) = self.box_centre(owner, now) else {
            return Vec::new();
        };
        let near =
            |target: &Target| target.hostile && meets_line(target, (centre, centre), leap.radius);
        let targets: Vec<Target> = self.targets(owner, now).into_iter().filter(near).collect();
        let mut events =
            self.hit_targets(blocks, (owner, owner, None), (&targets, &leap.hit), now, 0);
        let about = ((centre, centre), leap.radius);
        events.extend(self.dash_blocks(blocks, owner, about, &leap.hit, &mut BTreeSet::new(), now));
        events
    }

    /// How far above its feet `id`'s box centre stands at `now`.
    fn lift(&self, id: EntityId, now: Instant) -> Option<f32> {
        Some(self.box_centre(id, now)?[1] - self.at(id, now)?[1])
    }
}

fn lifted([x, y, z]: [f32; 3], lift: f32) -> [f32; 3] {
    [x, y + lift, z]
}

/// Whether `target`'s body lies within `radius` of the line from `from` to `to`: each of its
/// capsules, else the column of [`TARGET_RADIUS`] and [`MOB_HEIGHT`] on its feet.
pub(crate) fn meets_line(target: &Target, (from, to): ([f32; 3], [f32; 3]), radius: f32) -> bool {
    let mut cores = target.cores().peekable();
    if cores.peek().is_none() {
        let head = [target.feet[0], target.feet[1] + MOB_HEIGHT, target.feet[2]];
        return segment_segment(from, to, target.feet, head) <= radius + TARGET_RADIUS;
    }
    cores.any(|core| segment_segment(from, to, core.from, core.to) <= radius + core.radius)
}
