//! Changed ground and the items it took or gave, stored together: the block edits of a world, a
//! club's garden and the builds on lots, each with the items of the players who changed it. The
//! timer leaves both to the ground's own wait ([`crate::FlushPolicy`]); any earlier write of those
//! items takes the ground along.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use libretrv_store::{AccountId, HeldGround, HeldLot, Store, StoreError, WorldId};
use tracing::warn;

use crate::chests::Storage;
use crate::cornerstone::{PlacedCornerstone, Saving};
use crate::error::WorldError;
use crate::geom::ChunkPos;
use crate::registry::{FlushReport, Registry};

/// A piece of ground the store keeps by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Ground {
    /// A storage cell of a world's block edits.
    Cell(WorldId, ChunkPos),
    /// The garden of a club's world.
    Garden(WorldId),
    /// An account's build of a slot, standing or waiting after a failed save.
    Lot(AccountId, u8),
}

impl Ground {
    fn world(self) -> Option<WorldId> {
        match self {
            Self::Cell(world, _) | Self::Garden(world) => Some(world),
            Self::Lot(..) => None,
        }
    }
}

/// What one transaction writes.
#[derive(Clone, Debug, Default)]
pub(crate) struct Group {
    pub(crate) accounts: BTreeSet<AccountId>,
    pub(crate) storage: BTreeSet<Storage>,
    pub(crate) ground: BTreeSet<Ground>,
    /// The account about to be given or to pay something: all it changed goes, whether or not it
    /// has items waiting.
    pub(crate) writer: Option<AccountId>,
}

impl Group {
    pub(crate) fn before_write(account: AccountId) -> Self {
        Self {
            writer: Some(account),
            ..Self::of(account)
        }
    }

    pub(crate) fn of(account: AccountId) -> Self {
        Self {
            accounts: BTreeSet::from([account]),
            ..Self::default()
        }
    }

    pub(crate) fn chest(key: Storage) -> Self {
        Self {
            storage: BTreeSet::from([key]),
            ..Self::default()
        }
    }

    pub(crate) fn ground(ground: Ground) -> Self {
        Self {
            ground: BTreeSet::from([ground]),
            ..Self::default()
        }
    }
}

/// What [`Registry::write_linked`] wrote.
#[derive(Debug, Default)]
pub(crate) struct Written {
    /// Slots of players' inventories.
    pub(crate) slots: usize,
    /// Cells of block edits.
    pub(crate) cells: usize,
    /// The revision of each build.
    pub(crate) lots: BTreeMap<(AccountId, u8), u32>,
}

/// A group's ground as the store writes it.
#[derive(Default)]
pub(crate) struct GroundRows {
    cells: Vec<(WorldId, [i32; 3], Vec<u8>)>,
    gardens: Vec<(WorldId, Vec<libretrv_store::GardenRow>)>,
    lots: Vec<(AccountId, Saving)>,
}

impl GroundRows {
    pub(crate) fn is_empty(&self) -> bool {
        self.cells.is_empty() && self.gardens.is_empty() && self.lots.is_empty()
    }

    /// Writes it with `held` in one transaction; returns its lots' revisions.
    pub(crate) fn write(
        &self,
        store: &mut Store,
        held: &libretrv_store::Held<'_>,
    ) -> Result<Vec<u32>, StoreError> {
        let lots: Vec<HeldLot<'_>> = (self.lots.iter())
            .map(|(owner, saving)| saving.held(*owner))
            .collect();
        let ground = HeldGround {
            cells: &self.cells,
            gardens: &self.gardens,
            lots: &lots,
        };
        store.items().write_with_ground(held, &ground)
    }
}

impl Registry {
    /// Whether any of `accounts` has items not yet written.
    fn any_waits(&self, accounts: &BTreeSet<AccountId>) -> bool {
        (accounts.iter()).any(|account| self.unsaved_slots(*account).is_some())
    }

    /// The ground not yet written that `writer` ([`Group::writer`]) or players with items not yet
    /// written changed, each with those players. What others changed goes by itself.
    fn changed_ground(&self, writer: Option<AccountId>) -> Vec<(Ground, BTreeSet<AccountId>)> {
        let mut changed: Vec<(Ground, BTreeSet<AccountId>)> = Vec::new();
        for (&world, instance) in self.instances_by_id() {
            let cells = instance.edits.editors().iter();
            changed.extend(cells.map(|(&cell, by)| (Ground::Cell(world, cell), by.clone())));
            let garden = &instance.club_garden;
            if garden.unsaved && !garden.gardeners.is_empty() {
                changed.push((Ground::Garden(world), garden.gardeners.clone()));
            }
            let lots = instance.plots.placed().filter(|lot| lot.is_unsaved());
            changed.extend(lots.map(|lot| {
                let owner = lot.owner();
                (Ground::Lot(owner, lot.slot()), BTreeSet::from([owner]))
            }));
        }
        let waiting = self.pending_lots().into_iter();
        changed.extend(
            waiting.map(|(owner, slot)| (Ground::Lot(owner, slot), BTreeSet::from([owner]))),
        );
        for (_, by) in &mut changed {
            by.retain(|account| writer == Some(*account) || self.unsaved_slots(*account).is_some());
        }
        changed.retain(|(_, by)| !by.is_empty());
        changed
    }

    /// Adds to `group` all that must be written with it: who changed its chests and ground, the
    /// chests and ground those changed, and so on.
    pub(crate) fn link(&self, group: &mut Group) {
        let changed = self.changed_ground(group.writer);
        loop {
            self.chests.link(&mut group.accounts, &mut group.storage);
            let before = (group.accounts.len(), group.ground.len());
            for (ground, by) in &changed {
                if group.ground.contains(ground) || !by.is_disjoint(&group.accounts) {
                    group.ground.insert(*ground);
                    group.accounts.extend(by);
                }
            }
            if before == (group.accounts.len(), group.ground.len()) {
                return;
            }
        }
    }

    /// Whether ground not yet written goes with `group`.
    pub(crate) fn waits_with_ground(&self, mut group: Group) -> bool {
        self.link(&mut group);
        !group.ground.is_empty()
    }

    fn standing_lot(&self, owner: AccountId, slot: u8) -> Option<&PlacedCornerstone> {
        let instance = self.instance(self.cornerstone_world(owner)?)?;
        let lots = instance.plots.owned(owner);
        lots.filter_map(|plot| plot.cornerstone.as_deref())
            .find(|lot| lot.slot() == slot)
    }

    /// The rows of `ground`, without what the store holds already; a lot named is written anyway.
    pub(crate) fn ground_rows(&self, ground: &BTreeSet<Ground>) -> Result<GroundRows, WorldError> {
        let blocks = &self.content().blocks;
        let mut rows = GroundRows::default();
        for &ground in ground {
            match ground {
                Ground::Cell(world, cell) => {
                    let edits = self.instance(world).map(|instance| &instance.edits);
                    let blob = edits.map(|edits| edits.unsaved_blob(cell, blocks));
                    if let Some(blob) = blob.transpose()?.flatten() {
                        rows.cells.push((world, [cell.x, cell.y, cell.z], blob));
                    }
                }
                Ground::Garden(world) => {
                    let garden = self.instance(world).and_then(|i| i.unsaved_garden());
                    rows.gardens.extend(garden.map(|garden| (world, garden)));
                }
                Ground::Lot(owner, slot) => {
                    let saving = match self.standing_lot(owner, slot) {
                        Some(lot) => Some(lot.saving(blocks).map_err(WorldError::Encode)?),
                        None => self.pending_lot(owner, slot).cloned(),
                    };
                    rows.lots.extend(saving.map(|saving| (owner, saving)));
                }
            }
        }
        Ok(rows)
    }

    /// Records that the store holds `rows`, its lots as `revisions`.
    pub(crate) fn mark_ground(&mut self, rows: &GroundRows, revisions: &[u32]) -> Written {
        for &(world, [x, y, z], _) in &rows.cells {
            if let Some(instance) = self.instance_mut(world) {
                instance.edits.mark_written(ChunkPos { x, y, z });
            }
        }
        for (world, _) in &rows.gardens {
            if let Some(instance) = self.instance_mut(*world) {
                instance.club_garden.unsaved = false;
                instance.club_garden.gardeners.clear();
            }
        }
        let mut lots = BTreeMap::new();
        for ((owner, saving), &revision) in rows.lots.iter().zip(revisions) {
            lots.insert((*owner, saving.slot), revision);
            if self.standing_lot(*owner, saving.slot).is_none() {
                self.drop_pending_lot(*owner, saving.slot);
                continue;
            }
            let world = self.cornerstone_world(*owner);
            if let Some(instance) = world.and_then(|world| self.instance_mut(world)) {
                instance.plots.each_owned(*owner, |lot| {
                    if lot.slot() == saving.slot {
                        lot.mark_saved(revision);
                    }
                });
            }
        }
        Written {
            slots: 0,
            cells: rows.cells.len(),
            lots,
        }
    }

    /// `group` without the ground of `world`, which is gone from the store: nothing waits with it
    /// any more. Whether there was any.
    pub(crate) fn forget_ground(&mut self, group: &mut Group, world: WorldId) -> bool {
        let before = group.ground.len();
        group.ground.retain(|ground| ground.world() != Some(world));
        if let Some(instance) = self.instance_mut(world) {
            instance.edits.forget_editors();
            instance.club_garden.gardeners.clear();
        }
        before != group.ground.len()
    }

    /// Writes the ground of `world` not yet written, each piece with the items that wait with it:
    /// at `due` what is due by then, all of it with `None`. What fails stays unsaved, the first
    /// error in `failure`.
    pub(crate) fn write_ground(
        &mut self,
        store: &mut Store,
        world: WorldId,
        due: Option<Instant>,
        report: &mut FlushReport,
        failure: &mut Option<WorldError>,
    ) {
        let Some(instance) = self.instance_mut(world) else {
            return;
        };
        if let Err(error) = instance.write_dead(store) {
            warn!(world = %world, %error, "writing killed residents failed; they stay pending");
            failure.get_or_insert(error);
        }
        let edits = due.is_none_or(|now| instance.edits_due(now));
        let mut ground = Vec::new();
        if instance.club_garden.unsaved {
            ground.push(Ground::Garden(world));
        }
        let mut waiting = BTreeSet::new();
        if edits {
            let edited = self.instance(world).map(|i| i.edits.editors().iter());
            let edited = edited.into_iter().flatten();
            waiting.extend(
                edited
                    .filter(|(_, by)| self.any_waits(by))
                    .map(|(cell, _)| *cell),
            );
            ground.extend(waiting.iter().map(|&cell| Ground::Cell(world, cell)));
        }
        for piece in ground {
            match self.write_linked(store, Group::ground(piece)) {
                Ok(written) => report.add(&written),
                Err(error) => {
                    warn!(world = %world, ?piece, %error, "writing changed ground failed; it stays pending with its players' items");
                    failure.get_or_insert(error);
                }
            }
        }
        if !edits {
            return;
        }
        let written = (self.instance_mut(world)).map(|i| i.write_edits(store, &waiting));
        match written {
            Some(Ok(written)) => report.chunks_written += written,
            Some(Err(error)) => {
                warn!(world = %world, %error, "writing block edits failed; they stay pending");
                failure.get_or_insert(error);
            }
            None => {}
        }
    }
}
