//! The server's own changes of a player's items: an admin's grants and removals, and what an
//! account holds.

use std::sync::Arc;
use std::time::Instant;

use crate::chests::Storage;
use crate::content::WorldContent;
use crate::error::WorldError;
use crate::events::{EntityId, EntityIds, Outgoing, SessionId};
use crate::ground::{Group, Written};
use crate::instance::Instance;
use crate::inventory::{
    ContainerKind, Inventory, InventoryRefusal, InventoryUpdate, ItemData, Sweep,
};
use crate::loot::ItemStack;
use crate::registry::Registry;
use std::collections::BTreeMap;

use libretrv_content::tables::Material;
use libretrv_store::{AccountId, Held, HeldChest, HeldRows, ItemRow, Store, StoreError};

/// What a grant or a removal changed.
#[derive(Clone, Debug, PartialEq)]
pub struct HeldChange {
    /// Whether the account's player was in a world, so that the change reached it at once.
    pub online: bool,
    /// The slots that changed.
    pub update: InventoryUpdate,
    /// What the players present are told; none for an account in no world.
    pub events: Vec<Outgoing>,
}

/// What [`Registry::grant_items_with`] gives: the item it first takes one of, the stacks, what it
/// puts in an empty slot of its own, and the size the bag and the geode bag grow to first (a bag
/// expansion, [`Registry::expanded_bags`]).
pub type Given<'a> = (
    Option<EntityId>,
    &'a [ItemStack],
    &'a [(ContainerKind, usize, ItemStack)],
    Option<usize>,
);

/// When a change of an account's items reaches the store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Saved {
    /// In its commit, which writes the rows it is given: the account's whole unsaved slots with
    /// the change's over them.
    AtCommit,
    /// At the next flush, as play's own moves do; its commit is given no rows.
    AtFlush,
}

/// A session's inventory as a [`Registry::commit_held`] change tries it.
struct Tried {
    session: SessionId,
    account: AccountId,
    inventory: Inventory,
}

/// An account's rows a [`Registry::commit_held`] writes.
#[derive(Debug)]
struct AccountRows {
    account: AccountId,
    filled: Vec<ItemRow>,
    emptied: Vec<(u32, u32)>,
}

/// Rows waiting for the store that must be written with what an account gains
/// ([`Registry::pending_of`]). They may be written again at the next flush, which changes nothing.
#[derive(Debug, Default)]
pub struct Pending {
    rows: Vec<AccountRows>,
    chests: Vec<crate::chests::UnsavedChest>,
}

impl Pending {
    /// Calls `write` with them as the store writes them.
    pub fn with<T>(&self, write: impl FnOnce(&Held<'_>) -> T) -> T {
        with_held(&self.rows, &self.chests, write)
    }
}

/// Why a grant or a removal changed nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GrantError {
    /// The inventory's rules refuse it: a prefab the item catalog lacks, no room, no item there.
    #[error("refused: {0}")]
    Refused(#[from] InventoryRefusal),
    /// The store failed.
    #[error(transparent)]
    World(#[from] WorldError),
}

/// Who holds items in `instance`: the accounts of its players, and every storage they reach (its
/// placed community chests and its club's two).
pub(crate) fn holders(instance: &Instance) -> (Vec<AccountId>, Vec<crate::chests::Storage>) {
    let members = instance.players().map(|(_, view)| view.account).collect();
    let club = instance.club().into_iter().flat_map(|club| {
        [false, true].map(|officer| crate::chests::Storage::Club { club, officer })
    });
    let storage = instance
        .objects()
        .filter(|object| crate::chests::is_community_chest(&object.path))
        .map(|object| crate::chests::Storage::Placed(object.id))
        .chain(club)
        .collect();
    (members, storage)
}

/// Calls `write` with the store's [`Held`] of `rows` and `chests`.
fn with_held<T>(
    rows: &[AccountRows],
    chests: &[crate::chests::UnsavedChest],
    write: impl FnOnce(&Held<'_>) -> T,
) -> T {
    let players: Vec<HeldRows<'_>> = rows
        .iter()
        .map(|rows| HeldRows {
            account: rows.account,
            filled: &rows.filled,
            emptied: &rows.emptied,
        })
        .collect();
    let chest_rows: Vec<HeldChest<'_>> = chests
        .iter()
        .map(|chest| HeldChest {
            storage: chest.key.stored(),
            filled: &chest.filled,
            emptied: &chest.emptied,
        })
        .collect();
    write(&Held {
        players: &players,
        chests: &chest_rows,
    })
}

/// Puts each of `placed` in its slot of `inventory` under a new id from `ids` when the slot is
/// empty; a filled slot keeps what it holds.
pub(crate) fn put_empty(
    inventory: &mut Inventory,
    placed: &[(ContainerKind, usize, ItemStack)],
    ids: &EntityIds,
) -> InventoryUpdate {
    let mut update = InventoryUpdate::default();
    for (kind, at, stack) in placed {
        // A filled slot refuses (`NoRoom`).
        if let Ok(put) = inventory.put_new(*kind, *at, stack, ids) {
            update.merge(put);
        }
    }
    update
}

/// `stacks` as they are given: a plain fish is a fresh one, not "Fermented"
/// ([`crate::fishing::given`]), and each plain gem one made at level 1 ([`crate::gems::given`]).
fn fresh(content: &WorldContent, stacks: &[ItemStack], ids: &EntityIds) -> Vec<ItemStack> {
    let mut fresh = Vec::new();
    for stack in stacks {
        if stack.data != ItemData::Plain {
            fresh.push(stack.clone());
        } else if let Some(fish) = crate::fishing::given(&content.fishing, &stack.prefab) {
            fresh.push(stack.clone().with_data(ItemData::Fish(fish)));
        } else {
            let gem = |_| {
                let gem = crate::gems::given(content, &stack.prefab, ids.next().0)?;
                Some(ItemStack::new(stack.prefab.clone(), 1).with_data(gem))
            };
            match (0..stack.count).map(gem).collect::<Option<Vec<_>>>() {
                Some(gems) if !gems.is_empty() => fresh.extend(gems),
                _ => fresh.push(stack.clone()),
            }
        }
    }
    fresh
}

impl Registry {
    /// Gives `stacks` to `account`'s player, each stack all of it or nothing and the whole grant
    /// all or nothing ([`Inventory::add`]: into the container its category names, onto a stack
    /// of the same item first).
    pub fn grant_items(
        &mut self,
        store: &mut Store,
        account: AccountId,
        stacks: &[ItemStack],
        starter: &[(ContainerKind, usize, ItemStack)],
    ) -> Result<HeldChange, GrantError> {
        let done = |_: &mut Store, _: &[ItemRow], _: &[(u32, u32)]| Ok(());
        let given = (None, stacks, &[][..], None);
        let (change, ()) =
            self.grant_given(store, account, given, starter, Saved::AtFlush, done)?;
        Ok(change)
    }

    /// Gives `stacks` as [`Registry::grant_items`] does once `commit` has stored the rows it is
    /// given. Those are the account's whole unsaved slots with the change's over them. First it
    /// takes one of the item `spent` names (a Credit Pouch's use). It puts each of `placed` in its
    /// slot when that is empty. That is the starter weapon of a class a product grants, as
    /// [`Registry::grant_class`] puts it, and a filled slot keeps what it holds. Returns
    /// `commit`'s result beside the change.
    pub fn grant_items_with<T>(
        &mut self,
        store: &mut Store,
        account: AccountId,
        given: Given<'_>,
        starter: &[(ContainerKind, usize, ItemStack)],
        commit: impl FnOnce(&mut Store, &[ItemRow], &[(u32, u32)]) -> Result<T, GrantError>,
    ) -> Result<(HeldChange, T), GrantError> {
        self.grant_given(store, account, given, starter, Saved::AtCommit, commit)
    }

    /// [`Registry::grant_items_with`], the change `saved` as it says.
    fn grant_given<T>(
        &mut self,
        store: &mut Store,
        account: AccountId,
        (spent, stacks, placed, bags): Given<'_>,
        starter: &[(ContainerKind, usize, ItemStack)],
        saved: Saved,
        commit: impl FnOnce(&mut Store, &[ItemRow], &[(u32, u32)]) -> Result<T, GrantError>,
    ) -> Result<(HeldChange, T), GrantError> {
        let items = self.content().items.clone();
        let ids = self.entity_ids().clone();
        let now = self.wall_ms(Instant::now());
        let stacks = fresh(self.content(), stacks, &ids);
        let add = |inventory: &mut Inventory| {
            let mut update = InventoryUpdate::default();
            for kind in [
                ContainerKind::Adventure,
                ContainerKind::Build,
                ContainerKind::Geode,
            ] {
                if let Some(size) = bags {
                    update.merge(inventory.grow(kind, size));
                }
            }
            if let Some(spent) = spent {
                let held = inventory.usable(spent).map(|(kind, at, _)| (kind, at));
                let (kind, at) = held.ok_or(InventoryRefusal::NoItem)?;
                update.merge(inventory.take(kind, at, 1)?);
            }
            update.merge(put_empty(inventory, placed, &ids));
            for stack in &stacks {
                update.merge(inventory.add(stack, &items, &ids, now)?);
            }
            Ok(update)
        };
        self.change_items(store, account, starter, add, saved, commit)
    }

    /// Takes `count` of the item in slot `at` of `kind` from `account`'s player for good
    /// ([`Inventory::take`]). `starter` is what a new account holds.
    pub fn take_items(
        &mut self,
        store: &mut Store,
        account: AccountId,
        kind: ContainerKind,
        at: usize,
        count: u32,
        starter: &[(ContainerKind, usize, ItemStack)],
    ) -> Result<HeldChange, GrantError> {
        let take = |inventory: &mut Inventory| Ok(inventory.take(kind, at, count)?);
        let flush = |_: &mut Store, _: &[ItemRow], _: &[(u32, u32)]| Ok(());
        let (change, ()) =
            self.change_items(store, account, starter, take, Saved::AtFlush, flush)?;
        Ok(change)
    }

    /// [`Registry::take_items`] once `commit` has stored what the take pays for and the rows it
    /// is given, the account's whole unsaved slots with the take's over them: a used
    /// item's unlocks, a Club Card's club. Returns `commit`'s result beside the change.
    pub fn take_items_with<T>(
        &mut self,
        store: &mut Store,
        account: AccountId,
        (kind, at, count): (ContainerKind, usize, u32),
        starter: &[(ContainerKind, usize, ItemStack)],
        commit: impl FnOnce(&mut Store, &[ItemRow], &[(u32, u32)]) -> Result<T, GrantError>,
    ) -> Result<(HeldChange, T), GrantError> {
        let take = |inventory: &mut Inventory| Ok(inventory.take(kind, at, count)?);
        self.change_items(store, account, starter, take, Saved::AtCommit, commit)
    }

    /// Takes `count` of the prefab `prefab` from `account`'s player as a craft takes an
    /// ingredient ([`Inventory::take_prefab`]): a fee of the game's, such as the Shadow Tower's
    /// flux. `starter` is what a new account holds.
    pub fn take_prefab(
        &mut self,
        store: &mut Store,
        account: AccountId,
        prefab: &str,
        count: u64,
        starter: &[(ContainerKind, usize, ItemStack)],
    ) -> Result<HeldChange, GrantError> {
        let items = self.content().items.clone();
        let take = |inventory: &mut Inventory| Ok(inventory.take_prefab(prefab, count, &items)?);
        let flush = |_: &mut Store, _: &[ItemRow], _: &[(u32, u32)]| Ok(());
        let (change, ()) =
            self.change_items(store, account, starter, take, Saved::AtFlush, flush)?;
        Ok(change)
    }

    /// [`Registry::take_prefab`] once `commit` has stored what the take pays for and the rows it is
    /// given, as [`Registry::take_items_with`] does: both are kept or neither.
    pub fn take_prefab_with<T>(
        &mut self,
        store: &mut Store,
        account: AccountId,
        (prefab, count): (&str, u64),
        starter: &[(ContainerKind, usize, ItemStack)],
        commit: impl FnOnce(&mut Store, &[ItemRow], &[(u32, u32)]) -> Result<T, GrantError>,
    ) -> Result<(HeldChange, T), GrantError> {
        let items = self.content().items.clone();
        let take = |inventory: &mut Inventory| Ok(inventory.take_prefab(prefab, count, &items)?);
        self.change_items(store, account, starter, take, Saved::AtCommit, commit)
    }

    /// Takes `take` from `account`'s player as a craft takes its ingredients
    /// ([`Inventory::take_prefab`]), then gives it `give` ([`Inventory::add`]), all of it or
    /// nothing. This happens once `commit` has stored what goes with it and the rows it is given.
    /// Those are the account's whole unsaved slots with the change's over them. It serves a
    /// progression request's cost and refund ([`crate::progression`]), and an NPC purchase.
    pub fn exchange_items<T>(
        &mut self,
        store: &mut Store,
        account: AccountId,
        (take, give): (&[Material], &[ItemStack]),
        starter: &[(ContainerKind, usize, ItemStack)],
        commit: impl FnOnce(&mut Store, &[ItemRow], &[(u32, u32)]) -> Result<T, GrantError>,
    ) -> Result<(HeldChange, T), GrantError> {
        let items = self.content().items.clone();
        let ids = self.entity_ids().clone();
        let now = self.wall_ms(Instant::now());
        let give = fresh(self.content(), give, &ids);
        let exchange = |inventory: &mut Inventory| {
            let mut update = InventoryUpdate::default();
            for material in take {
                let count = u64::try_from(material.count).unwrap_or_default();
                update.merge(inventory.take_prefab(&material.prefab, count, &items)?);
            }
            for stack in &give {
                update.merge(inventory.add(stack, &items, &ids, now)?);
            }
            Ok(update)
        };
        self.change_items(store, account, starter, exchange, Saved::AtCommit, commit)
    }

    /// Applies `change` to the live inventories of `sessions` (players in one world), one update
    /// per session in their order. Then it calls `commit` with the world's held state. That is
    /// every member's unsaved rows (but an unchanged member's the store refused at the last flush)
    /// and every unsaved chest slot of the world. The updates' rows go over the changed sessions'
    /// (module docs).
    pub fn commit_held<T>(
        &mut self,
        store: &mut Store,
        sessions: &[SessionId],
        change: impl FnOnce(&mut [&mut Inventory]) -> Result<Vec<InventoryUpdate>, GrantError>,
        commit: impl FnOnce(&mut Store, &Held<'_>) -> Result<T, GrantError>,
    ) -> Result<(Vec<HeldChange>, T), GrantError> {
        let first = sessions.first().copied();
        let world = first
            .and_then(|session| self.world_of(session))
            .ok_or(WorldError::UnknownSession(first.unwrap_or(SessionId(0))))?;
        let instance = self
            .instance(world)
            .ok_or(WorldError::UnknownWorld(world))?;
        let mut tried: Vec<Tried> = Vec::new();
        for &session in sessions {
            let account = instance.player(session).map(|view| view.account);
            let named = tried.iter().any(|side| side.session == session);
            match (account, self.inventory(session)) {
                (Some(account), Some(inventory)) if !named => tried.push(Tried {
                    session,
                    account,
                    inventory: inventory.clone(),
                }),
                _ => return Err(WorldError::UnknownSession(session).into()),
            }
        }
        let (members, storage) = holders(instance);
        let accounts: Vec<AccountId> = tried.iter().map(|side| side.account).collect();
        self.settle(store, &accounts)?;
        let updates = {
            let mut sides: Vec<&mut Inventory> =
                tried.iter_mut().map(|side| &mut side.inventory).collect();
            change(&mut sides)?
        };
        if updates.len() != tried.len() {
            let counts = (updates.len(), tried.len());
            let why = format!(
                "commit_held: {} updates for {} sessions",
                counts.0, counts.1
            );
            return Err(WorldError::InvalidContent(why).into());
        }
        let changed: Vec<(AccountId, &InventoryUpdate)> = tried
            .iter()
            .map(|side| side.account)
            .zip(&updates)
            .collect();
        let (members, storage) = self.writable(members, storage, &changed);
        let rows = self.held_rows(&members, &changed);
        let chests = self.chests.unsaved_of(storage);
        let committed = with_held(&rows, &chests, |held| commit(store, held))?;
        // Committed: from here to the assignment nothing may fail.
        if let Some(instance) = self.instance_mut(world) {
            for side in &mut tried {
                if let Some(player) = instance.player_mut(side.session) {
                    std::mem::swap(&mut player.inventory, &mut side.inventory);
                }
            }
        }
        for written in &rows {
            self.mark_slots_written(written.account);
        }
        self.chests.mark_written(&chests);
        let mut outcome = Vec::with_capacity(updates.len());
        for (side, update) in tried.iter().zip(updates) {
            let quick_slots = self
                .inventory(side.session)
                .filter(|_| !update.quick_slots.is_empty())
                .map(Inventory::quick_slots_json);
            if let Some(quick_slots) = quick_slots {
                self.note_quick_slots(side.account, quick_slots);
            }
            let events = self.gear_outcome(side.session, update.clone(), &[]);
            outcome.push(HeldChange {
                online: true,
                update,
                events,
            });
        }
        Ok((outcome, committed))
    }

    /// The flush's write of `world`'s items: its players' unsaved slots and its chests' in one
    /// transaction, as [`Registry::commit_held`] writes them, so that a move between a player and
    /// a chest is stored whole or not at all.
    pub(crate) fn write_world_items(
        &mut self,
        store: &mut Store,
        world: libretrv_store::WorldId,
    ) -> (usize, Option<WorldError>) {
        let Some(instance) = self.instance(world) else {
            return (0, None);
        };
        let (members, storage) = holders(instance);
        let (members, storage) = self.writable(members, storage, &[]);
        let rows = self.held_rows(&members, &[]);
        let chests = self.chests.unsaved_of(storage);
        if rows.is_empty() && chests.is_empty() {
            return (0, None);
        }
        let written = rows
            .iter()
            .map(|rows| rows.filled.len() + rows.emptied.len());
        let written: usize = written.sum();
        let stored = with_held(&rows, &chests, |held| store.items().write_held(held));
        let error = match stored {
            Ok(()) => {
                for rows in &rows {
                    self.mark_slots_written(rows.account);
                }
                self.chests.mark_written(&chests);
                return (written, None);
            }
            Err(error) => WorldError::from(error),
        };
        tracing::warn!(world = %world, %error, "writing a world's items in one transaction failed; each player with the chests it used");
        let alone = (rows.iter())
            .filter_map(|rows| self.write_items(store, rows.account).ok())
            .sum();
        (alone, Some(error))
    }

    /// What of `members` and `storage` one write may take, with what is linked to them
    /// ([`Registry::link`]). A member the store refused at the last flush, and one whose items wait
    /// with changed ground, is left to the flush with all that is linked to it, unless a `changed`
    /// account is.
    fn writable(
        &self,
        members: Vec<AccountId>,
        storage: Vec<Storage>,
        changed: &[(AccountId, &InventoryUpdate)],
    ) -> (Vec<AccountId>, Vec<Storage>) {
        let mut group = Group {
            accounts: members.into_iter().collect(),
            storage: storage.into_iter().collect(),
            ..Group::default()
        };
        self.link(&mut group);
        for account in group.accounts.clone() {
            let refused = self.slots_refused(account);
            let mut its = Group::of(account);
            self.link(&mut its);
            if !refused && its.ground.is_empty()
                || (changed.iter()).any(|(of, _)| its.accounts.contains(of))
            {
                continue;
            }
            if refused {
                tracing::warn!(account = %account, "a member's unsaved items were refused at the last flush; a move between owners leaves them to the flush");
            }
            group.accounts.retain(|of| !its.accounts.contains(of));
            group.storage.retain(|key| !its.storage.contains(key));
        }
        (
            group.accounts.into_iter().collect(),
            group.storage.into_iter().collect(),
        )
    }

    /// Writes the ground each of `accounts` changed with what waits with it ([`crate::ground`]), so
    /// that the rest of its waiting rows may go in one commit with what they pay for.
    fn settle(&mut self, store: &mut Store, accounts: &[AccountId]) -> Result<(), WorldError> {
        for &account in accounts {
            if self.waits_with_ground(Group::before_write(account)) {
                self.write_linked(store, Group::before_write(account))?;
            }
        }
        Ok(())
    }

    /// The rows of `accounts` waiting for the store and those linked to them, to be written in one
    /// commit with what they pay for; what waits with changed ground is written first, and on an
    /// error nothing it paid for may be stored.
    pub fn pending_of(
        &mut self,
        store: &mut Store,
        accounts: &[AccountId],
    ) -> Result<Pending, StoreError> {
        self.settle(store, accounts).map_err(|error| match error {
            WorldError::Store(error) => error,
            other => StoreError::InvalidInput(other.to_string()),
        })?;
        let mut group = Group {
            accounts: accounts.iter().copied().collect(),
            ..Group::default()
        };
        self.link(&mut group);
        Ok(self.pending(&group, &[]))
    }

    fn pending(&self, group: &Group, changed: &[(AccountId, &InventoryUpdate)]) -> Pending {
        let accounts: Vec<AccountId> = group.accounts.iter().copied().collect();
        Pending {
            rows: self.held_rows(&accounts, changed),
            chests: self.chests.unsaved_of(group.storage.iter().copied()),
        }
    }

    /// [`Registry::pending_of`] `account`, with `update` over its slots.
    pub(crate) fn pending_with(
        &mut self,
        store: &mut Store,
        account: AccountId,
        update: &InventoryUpdate,
    ) -> Result<Pending, WorldError> {
        self.settle(store, &[account])?;
        let mut group = Group::of(account);
        self.link(&mut group);
        Ok(self.pending(&group, &[(account, update)]))
    }

    /// Writes `group` and all that is linked to it ([`Registry::link`]) in one transaction. On an
    /// error all of it stays unsaved.
    pub(crate) fn write_linked(
        &mut self,
        store: &mut Store,
        mut group: Group,
    ) -> Result<Written, WorldError> {
        self.link(&mut group);
        loop {
            let pending = self.pending(&group, &[]);
            let ground = self.ground_rows(&group.ground)?;
            if pending.rows.is_empty() && pending.chests.is_empty() && ground.is_empty() {
                return Ok(Written::default());
            }
            let revisions = match pending.with(|held| ground.write(store, held)) {
                Ok(revisions) => revisions,
                Err(StoreError::WorldNotFound(world)) if self.forget_ground(&mut group, world) => {
                    tracing::warn!(world = %world, "changed ground of a world the store no longer holds; its players' items go without it");
                    continue;
                }
                Err(error) => {
                    for rows in &pending.rows {
                        self.mark_slots_refused(rows.account);
                    }
                    return Err(error.into());
                }
            };
            for rows in &pending.rows {
                self.mark_slots_written(rows.account);
            }
            self.chests.mark_written(&pending.chests);
            let slots = |rows: &AccountRows| rows.filled.len() + rows.emptied.len();
            return Ok(Written {
                slots: pending.rows.iter().map(slots).sum(),
                ..self.mark_ground(&ground, &revisions)
            });
        }
    }

    /// Writes `account`'s waiting slots, with the chests it moved items through and the ground it
    /// changed.
    pub(crate) fn write_slots(
        &mut self,
        store: &mut Store,
        account: AccountId,
    ) -> Result<usize, WorldError> {
        Ok(self.write_linked(store, Group::of(account))?.slots)
    }

    /// Writes every chest's waiting slots, each with who moved items through it; what fails stays
    /// unsaved. Returns the first error.
    pub(crate) fn write_chests(&mut self, store: &mut Store) -> Option<WorldError> {
        let mut failure = None;
        for key in self.chests.unsaved_keys() {
            if let Err(error) = self.write_linked(store, Group::chest(key)) {
                tracing::warn!(chest = ?key, %error, "writing a chest failed; it stays unsaved");
                failure.get_or_insert(error);
            }
        }
        failure
    }

    /// The rows [`Registry::commit_held`] writes: each of `members`' unsaved slots, with each
    /// `changed` account's update over its own.
    fn held_rows(
        &self,
        members: &[AccountId],
        changed: &[(AccountId, &InventoryUpdate)],
    ) -> Vec<AccountRows> {
        let mut slots: BTreeMap<AccountId, BTreeMap<(u32, u32), Option<ItemRow>>> = members
            .iter()
            .filter_map(|account| Some((*account, self.unsaved_slots(*account)?.clone())))
            .collect();
        for (account, update) in changed {
            let (filled, emptied) = update.rows();
            let rows = slots.entry(*account).or_default();
            for row in filled {
                rows.insert((row.container, row.slot), Some(row));
            }
            for slot in emptied {
                rows.insert(slot, None);
            }
        }
        slots
            .into_iter()
            .filter(|(_, rows)| !rows.is_empty())
            .map(|(account, rows)| {
                let mut written = AccountRows {
                    account,
                    filled: Vec::new(),
                    emptied: Vec::new(),
                };
                for (slot, row) in rows {
                    match row {
                        Some(row) => written.filled.push(row),
                        None => written.emptied.push(slot),
                    }
                }
                written
            })
            .collect()
    }

    /// What `account`'s player holds: its live inventory in a world, else its stored items as a
    /// join would load them, a new account's starter items included (written then, as a join
    /// writes them). `starter` is what a new account holds.
    pub fn held_items(
        &mut self,
        store: &mut Store,
        account: AccountId,
        starter: &[(ContainerKind, usize, ItemStack)],
    ) -> Result<Inventory, WorldError> {
        if let Some(session) = self.session_of(account) {
            return Ok(self.inventory(session).cloned().unwrap_or_default());
        }
        let inventory = self.stored_inventory(store, account, Inventory::new(), starter)?;
        self.write_items(store, account)?;
        Ok(inventory)
    }

    /// Applies `change` to `account`'s items, live or stored, once `commit` took
    /// it, the change `saved` as it says; nothing changes when either refuses.
    pub(crate) fn change_items<T>(
        &mut self,
        store: &mut Store,
        account: AccountId,
        starter: &[(ContainerKind, usize, ItemStack)],
        change: impl FnOnce(&mut Inventory) -> Result<InventoryUpdate, GrantError>,
        saved: Saved,
        commit: impl FnOnce(&mut Store, &[ItemRow], &[(u32, u32)]) -> Result<T, GrantError>,
    ) -> Result<(HeldChange, T), GrantError> {
        if let Some(session) = self.session_of(account) {
            let held = self.inventory(session);
            let mut tried = held.ok_or(WorldError::UnknownSession(session))?.clone();
            let update = change(&mut tried)?;
            let committed = self.commit_change(store, account, &update, saved, commit)?;
            let player = self.player_mut(session);
            let player = player.ok_or(WorldError::UnknownSession(session))?;
            player.inventory = tried;
            let quick_slots =
                (!update.quick_slots.is_empty()).then(|| player.inventory.quick_slots_json());
            self.note_saved(account, &update, quick_slots, saved);
            let events = self.gear_outcome(session, update.clone(), &[]);
            let change = HeldChange {
                online: true,
                update,
                events,
            };
            return Ok((change, committed));
        }
        let mut inventory = self.stored_inventory(store, account, Inventory::new(), starter)?;
        let mut update = change(&mut inventory)?;
        // An item used on grant waits in the stored bag: its player's next join uses it
        // (`Inventory::divert_held`).
        let (content, ids) = (Arc::clone(self.content()), self.entity_ids().clone());
        let now = self.wall_ms(Instant::now());
        update.merge(inventory.keep_diverted(&content.items, &ids, now)?);
        let committed = self.commit_change(store, account, &update, saved, commit)?;
        let quick_slots = (!update.quick_slots.is_empty()).then(|| inventory.quick_slots_json());
        self.note_saved(account, &update, quick_slots, saved);
        // Committed and noted: what fails to be written now waits for the next flush.
        if let Err(error) = self.write_items(store, account) {
            tracing::warn!(account = %account, %error, "an item change stays unsaved");
        }
        let change = HeldChange {
            online: false,
            update,
            events: Vec::new(),
        };
        Ok((change, committed))
    }

    /// `commit` of `update`, a change of `account`'s items: given the account's whole unsaved
    /// slots with the update's over them when it is `saved` [`Saved::AtCommit`], else nothing.
    fn commit_change<T>(
        &mut self,
        store: &mut Store,
        account: AccountId,
        update: &InventoryUpdate,
        saved: Saved,
        commit: impl FnOnce(&mut Store, &[ItemRow], &[(u32, u32)]) -> Result<T, GrantError>,
    ) -> Result<T, GrantError> {
        if saved == Saved::AtFlush {
            return commit(store, &[], &[]);
        }
        // `commit` writes this account's rows alone: what waits with a chest or ground goes first.
        let mut group = Group::before_write(account);
        self.link(&mut group);
        if !group.storage.is_empty() || !group.ground.is_empty() {
            self.write_linked(store, group)?;
        }
        let rows = self.held_rows(&[account], &[(account, update)]);
        match rows.first() {
            Some(rows) => commit(store, &rows.filled, &rows.emptied),
            None => commit(store, &[], &[]),
        }
    }

    /// Notes `update` of `account`'s items ([`Registry::note_inventory`]); the slots a commit
    /// wrote ([`Saved::AtCommit`]: all of the account's) are forgotten then, its quick slots kept.
    fn note_saved(
        &mut self,
        account: AccountId,
        update: &InventoryUpdate,
        quick_slots: Option<serde_json::Value>,
        saved: Saved,
    ) {
        self.note_inventory(account, update, quick_slots);
        if saved == Saved::AtCommit {
            self.mark_slots_written(account);
        }
    }

    /// Takes from each player in a world what decayed by `now` ([`Inventory::decay`], the tick's
    /// sweep). This runs once a second of the wall clock, the rules' least unit. The player is
    /// told the slots as of a grant, and the change is written at the next flush. What auto-use
    /// items used up goes at each call ([`Registry::spend_worn`]).
    pub fn decay(&mut self, now: Instant) -> Vec<Outgoing> {
        let mut events = self.spend_worn(now);
        let wall = self.wall_ms(now);
        let second = wall.div_euclid(1000);
        if self.decayed.replace(second) == Some(second) {
            return events;
        }
        let (content, ids) = (Arc::clone(self.content()), self.entity_ids().clone());
        let sessions: Vec<SessionId> = self.instances().flat_map(Instance::sessions).collect();
        for session in sessions {
            let eating = self.eating(session);
            let Some(player) = self.player_mut(session) else {
                continue;
            };
            let sweep = (Sweep::Tick, eating);
            let update = player.inventory.decay(&content.items, &ids, wall, sweep);
            if update.is_empty() {
                continue;
            }
            let quick_slots =
                (!update.quick_slots.is_empty()).then(|| player.inventory.quick_slots_json());
            let account = player.account;
            self.note_inventory(account, &update, quick_slots);
            events.extend(self.gear_outcome(session, update, &[]));
        }
        events
    }

    /// The session of `account`'s player, when it is in a world.
    pub(crate) fn session_of(&self, account: AccountId) -> Option<SessionId> {
        let world = self.world_of_account(account)?;
        self.instance(world)?
            .players()
            .find(|(_, view)| view.account == account)
            .map(|(session, _)| session)
    }
}
