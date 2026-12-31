//! Walks the cave's tree of room slots. Four paths leave the entrance, one a heading, each through
//! every tier. They never step back, no two rooms touch that are not joined, and each keeps to the
//! quarter of the cave ahead of it, so they never meet.

use std::collections::HashMap;

use serde::Deserialize;

use super::CaveData;
use crate::delves::ground::Dice;
use crate::delves::ground::templates::Face;

/// cave_x.yaml `walk`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WalkData {
    /// How many more slots than sideways a room off its path's line lies ahead of the entrance.
    pub inside: i32,
    /// A path's next step by the last one, in the frame of its heading.
    pub path: Rows,
    /// A branch's next step by the last one, in the frame of its last level step.
    pub branch: Rows,
    /// The paths' shares of steps past their first tier, for the share test.
    pub shares: Steps,
    pub src: String,
}

/// The next step's weights after each step.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rows {
    pub ahead: Steps,
    pub side: Steps,
    pub up: Steps,
    pub down: Steps,
}

/// Weights of steps; `side` is each of the two sides'.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Steps {
    pub ahead: f64,
    pub side: f64,
    #[serde(default)]
    pub back: f64,
    pub up: f64,
    pub down: f64,
}

impl Steps {
    /// The weight of `step` for one heading for `heading`.
    #[must_use]
    pub fn of(&self, step: Face, heading: Face) -> f64 {
        match step {
            Face::U => self.up,
            Face::D => self.down,
            step if step == heading => self.ahead,
            step if step == heading.opposite() => self.back,
            _ => self.side,
        }
    }
}

impl Rows {
    /// The weights after `previous` for one heading for `heading`.
    fn after(&self, previous: Face, heading: Face) -> &Steps {
        match previous {
            Face::U => &self.up,
            Face::D => &self.down,
            step if step == heading => &self.ahead,
            _ => &self.side,
        }
    }
}

/// cave_x.yaml `tier`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TierData {
    pub rooms: u32,
    pub force_at: u32,
    pub last: u8,
    pub end: Vec<String>,
    pub src: String,
}

/// The headings of the paths out of the entrance, in the order laid.
pub const HEADINGS: [Face; 4] = [Face::S, Face::W, Face::N, Face::E];

/// Every step.
const STEPS: [Face; 6] = [Face::S, Face::W, Face::N, Face::E, Face::U, Face::D];

/// `step` turned `turns` quarters (E -> S -> W -> N).
#[must_use]
pub fn turn(step: Face, turns: u32) -> Face {
    (0..turns % 4).fold(step, |face, _| face.turned())
}

/// A room's role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Entrance,
    /// On a path.
    Main,
    /// On a branch, before its end.
    Branch,
    /// A path's or a branch's last room.
    End,
}

impl Role {
    /// Its name in the sites.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Entrance => "entrance",
            Self::Main => "main",
            Self::Branch => "branch",
            Self::End => "end",
        }
    }
}

/// A room slot of the tree.
#[derive(Clone, Debug, PartialEq)]
pub struct Room {
    pub slot: [i32; 3],
    /// The faces its links open.
    pub faces: Vec<Face>,
    pub role: Role,
    pub tier: u8,
    /// The heading of the path it is on or branches off.
    pub heading: Face,
    /// Whether it lies behind a branch sign.
    pub signed: bool,
    /// The step into it (none for the entrance).
    pub entered: Option<Face>,
    /// For a path's last room: its kit's names.
    pub kits: Vec<String>,
}

/// An airlock: on the step `step` out of the room at `near`; a tier's (the far tier) or a
/// branch's (`None`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Airlock {
    /// The near room's slot.
    pub near: [i32; 3],
    pub step: Face,
    /// The far tier, `None` for a branch's.
    pub tier: Option<u8>,
}

/// A path out of the entrance.
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub heading: Face,
    /// Its rooms in order, the entrance first.
    pub rooms: Vec<usize>,
    /// The steps into them.
    pub steps: Vec<Face>,
    /// How far ahead of the entrance each tier from 2 begins, in slots.
    pub planes: Vec<i32>,
}

/// A branch off a path.
#[derive(Clone, Debug, PartialEq)]
pub struct Branch {
    /// The room it leaves.
    pub from: usize,
    /// Its rooms in order, its end last.
    pub rooms: Vec<usize>,
    /// The steps into them.
    pub steps: Vec<Face>,
}

/// The tree of a cave's rooms.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// The rooms, the entrance first.
    pub rooms: Vec<Room>,
    /// Each slot's room.
    pub at: HashMap<[i32; 3], usize>,
    pub airlocks: Vec<Airlock>,
    /// The paths, in the order laid.
    pub paths: Vec<Path>,
    /// The branches, in the order laid.
    pub branches: Vec<Branch>,
    /// The cy range.
    pub cy: [i32; 2],
    /// [`WalkData::inside`].
    pub inside: i32,
}

impl Layout {
    /// How far `slot` lies from the entrance along `heading`, and how far beside it.
    #[must_use]
    pub fn along(&self, slot: [i32; 3], heading: Face) -> [i32; 2] {
        let from = self.rooms.first().map_or([0; 3], |room| room.slot);
        ahead_and_beside(from, slot, heading)
    }

    /// Whether a room can go one step from room `from` to `slot`: free, within the cy range and
    /// its path's share of the cave, and next to no room but `from`.
    #[must_use]
    pub fn open(&self, slot: [i32; 3], from: usize, heading: Face) -> bool {
        let [ahead, beside] = self.along(slot, heading);
        (self.cy[0]..=self.cy[1]).contains(&slot[1])
            && ahead >= 1
            && (beside == 0 || ahead - beside >= self.inside)
            && !self.at.contains_key(&slot)
            && STEPS
                .iter()
                .all(|&step| self.at.get(&next(slot, step)).is_none_or(|&k| k == from))
    }

    /// How far ahead tier `tier` of the path heading for `heading` lies, inclusive.
    #[must_use]
    pub fn band(&self, heading: Face, tier: u8) -> [i32; 2] {
        let planes = (self.paths.iter().find(|path| path.heading == heading))
            .map_or(&[][..], |path| &path.planes);
        let k = usize::from(tier);
        let low = k.checked_sub(2).and_then(|i| planes.get(i));
        let high = k.checked_sub(1).and_then(|i| planes.get(i));
        [
            low.copied().unwrap_or(i32::MIN),
            high.map_or(i32::MAX, |ahead| ahead - 1),
        ]
    }

    /// Lays a room of `role` and `tier` at `slot` on the path heading for `heading`, linked to
    /// room `from` by `step` when given.
    pub fn add(
        &mut self,
        slot: [i32; 3],
        role: Role,
        tier: u8,
        heading: Face,
        from: Option<(usize, Face)>,
    ) -> usize {
        let k = self.rooms.len();
        self.rooms.push(Room {
            slot,
            faces: Vec::new(),
            role,
            tier,
            heading,
            signed: false,
            entered: from.map(|(_, step)| step),
            kits: Vec::new(),
        });
        self.at.insert(slot, k);
        if let Some((from, step)) = from {
            self.rooms[from].faces.push(step);
            self.rooms[k].faces.push(step.opposite());
        }
        k
    }
}

/// How far `slot` lies from `from` along `heading`, and how far beside it.
#[must_use]
pub fn ahead_and_beside(from: [i32; 3], slot: [i32; 3], heading: Face) -> [i32; 2] {
    let along = |face: Face| {
        let d = face.step();
        (0..3).map(|a| (slot[a] - from[a]) * d[a]).sum::<i32>()
    };
    [along(heading), along(heading.turned()).abs()]
}

/// The slot one `step` from `slot`.
#[must_use]
pub fn next(slot: [i32; 3], step: Face) -> [i32; 3] {
    let d = step.step();
    [slot[0] + d[0], slot[1] + d[1], slot[2] + d[2]]
}

/// A step out of room `from` drawn by `weigh` among the steps `allowed` takes; `None` when none is.
pub fn draw(
    weigh: impl Fn(Face) -> f64,
    allowed: impl Fn(Face) -> bool,
    dice: &mut Dice,
) -> Option<Face> {
    let options: Vec<(Face, f64)> = (STEPS.iter())
        .map(|&step| (step, weigh(step)))
        .filter(|&(step, weight)| weight > 0.0 && allowed(step))
        .collect();
    dice.weighted(&options).map(|k| options[k].0)
}

/// Lays the path heading for `heading` out of the entrance (room 0). A step ahead is always open:
/// a path never steps back, and the paths keep apart.
pub fn path(layout: &mut Layout, data: &CaveData, heading: Face, dice: &mut Dice) {
    let rule = &data.tier;
    let mut path = Path {
        heading,
        rooms: vec![0],
        steps: Vec::new(),
        planes: Vec::new(),
    };
    let (mut here, mut tier, mut count, mut step) = (0, 1u8, 1u32, heading);
    loop {
        let slot = next(layout.rooms[here].slot, step);
        path.steps.push(step);
        let airlock = step == heading && count >= rule.rooms;
        if airlock && tier >= rule.last {
            let end = layout.add(slot, Role::End, tier, heading, Some((here, step)));
            layout.rooms[end].kits = rule.end.clone();
            path.rooms.push(end);
            break;
        }
        if airlock {
            tier += 1;
            count = 0;
            path.planes.push(layout.along(slot, heading)[0]);
            layout.airlocks.push(Airlock {
                near: layout.rooms[here].slot,
                step,
                tier: Some(tier),
            });
        }
        here = layout.add(slot, Role::Main, tier, heading, Some((here, step)));
        path.rooms.push(here);
        count += 1;
        step = if count >= rule.force_at {
            heading
        } else {
            let row = data.walk.path.after(step, heading);
            let from = layout.rooms[here].slot;
            draw(
                |s| {
                    if s == heading.opposite() {
                        0.0
                    } else {
                        row.of(s, heading)
                    }
                },
                |s| layout.open(next(from, s), here, heading),
                dice,
            )
            .unwrap_or(heading)
        };
    }
    layout.paths.push(path);
}

/// Lays a branch off room `from`: its first step `first`, at most `length` rooms (the last its
/// end), within its path's share of the cave and `from`'s tier.
pub fn branch(
    layout: &mut Layout,
    data: &CaveData,
    from: usize,
    first: Face,
    length: u32,
    dice: &mut Dice,
) {
    let Room { tier, heading, .. } = layout.rooms[from];
    let mut laid = Branch {
        from,
        rooms: Vec::new(),
        steps: Vec::new(),
    };
    let (mut here, mut step, mut level) = (from, first, first);
    loop {
        let slot = next(layout.rooms[here].slot, step);
        here = layout.add(slot, Role::Branch, tier, heading, Some((here, step)));
        layout.rooms[here].signed = true;
        laid.rooms.push(here);
        laid.steps.push(step);
        if laid.rooms.len() >= length as usize {
            break;
        }
        let row = data.walk.branch.after(step, level);
        let drawn = draw(|s| row.of(s, level), |s| opens(layout, here, s), dice);
        let Some(drawn) = drawn else {
            break;
        };
        step = drawn;
        if step.is_side() {
            level = step;
        }
    }
    layout.rooms[here].role = Role::End;
    layout.branches.push(laid);
}

/// Whether a branch can step by `step` out of room `from`, in its tier.
#[must_use]
pub fn opens(layout: &Layout, from: usize, step: Face) -> bool {
    let room = &layout.rooms[from];
    let slot = next(room.slot, step);
    let [low, high] = layout.band(room.heading, room.tier);
    layout.open(slot, from, room.heading)
        && (low..=high).contains(&layout.along(slot, room.heading)[0])
}

/// The tree of cave `data`'s rooms grown from `seed` (its draws the ground's first).
#[must_use]
pub fn layout(data: &CaveData, seed: u64) -> Layout {
    let mut layout = Layout {
        cy: data.rooms_cy.range,
        inside: data.walk.inside,
        ..Layout::default()
    };
    let mut dice = Dice::new(seed);
    layout.add(data.entrance.slot, Role::Entrance, 1, Face::S, None);
    for heading in HEADINGS {
        path(&mut layout, data, heading, &mut dice);
    }
    super::branches::lay(&mut layout, data, &mut dice);
    layout
}
