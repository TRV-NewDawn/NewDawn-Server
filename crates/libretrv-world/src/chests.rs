//! Community chests: a placed object's own storage, which every player of its world may use. The
//! server's own one in a hub is different: every hub's shows the same things, the commons
//! ([`libretrv_store::Commons`]), as a hub ends after hours.

use std::cell::RefCell;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Instant;

use libretrv_store::{
    AccountId, ChestRow, CommonsSlot, CommonsTake, ObjectId, Store, StoreError, WorldKind,
};
use tracing::warn;

use crate::clubs::{ClubId, Permission};
use crate::content::WorldContent;
use crate::error::WorldError;
use crate::events::{EntityId, EntityIds, Outgoing, SessionId, WorldEvent};
use crate::grants::{GrantError, Saved};
use crate::ground::Group;
use crate::instance::Instance;
use crate::inventory::{
    Container, ContainerKind, Inventory, InventoryChange, InventoryRefusal, InventoryUpdate, Slot,
    row_data, row_item,
};
use crate::objects::ObjectView;
use crate::registry::Registry;

/// Why a chest move was not made ([`Registry::chest_move`]); nothing changed.
#[derive(Debug, thiserror::Error)]
pub enum ChestError {
    /// The player is in no world.
    #[error("the player is in no world")]
    NotInWorld,
    /// The rules refuse it: no community chest of its world, out of reach, or the move's own.
    #[error("refused: {0}")]
    Refused(#[from] InventoryRefusal),
    /// A club chest outside its club's world, or for a player whose rank there lacks the chest's
    /// permission (ClubChest, OfficerChest).
    #[error("the player's club rank does not open this chest")]
    Rank,
    /// The commons changed under the move: what the player was shown is no longer there.
    #[error("the Community Chest changed meanwhile")]
    Changed,
    /// The player took as much from the commons today as one may.
    #[error("the player has taken its {0} of today from the Community Chest")]
    Share(u32),
    /// The chest could not be read from the store.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The player's own side of the move failed.
    #[error(transparent)]
    World(#[from] WorldError),
}

/// The community chests' prefab (the install: the one community chest object).
pub const COMMUNITY_CHESTS: [&str; 1] = ["placeable/chest_community_interactive"];

/// Whether the placed object of prefab `path` is a community chest.
#[must_use]
pub(crate) fn is_community_chest(path: &str) -> bool {
    COMMUNITY_CHESTS
        .iter()
        .any(|chest| chest.eq_ignore_ascii_case(path))
}

/// The club chests' interactives, whose kind their 0xD8 gives
/// ([`ChestKind::of_number`]).
pub const CLUB_CHESTS: [&str; 2] = [
    "placeable/chest_club_interactive",
    "placeable/chest_club_officer_interactive",
];

/// What a placed chest is, its prefab's 0xD8 f0 (the install: 0, 1 and 2 on the three chest
/// interactives; [`crate::WorldContent::chest_kind`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChestKind {
    /// 0: a community chest, its own storage.
    Community,
    /// 1: a Club Chest, its club's storage.
    Club,
    /// 2: a Club Officer Chest, its club's officers' storage.
    Officer,
}

impl ChestKind {
    /// A club's two, the Club Chest's and the officers'.
    pub(crate) const CLUBS: [Self; 2] = [Self::Club, Self::Officer];

    /// The kind of 0xD8 f0 `number`.
    #[must_use]
    pub fn of_number(number: i64) -> Option<Self> {
        match number {
            0 => Some(Self::Community),
            1 => Some(Self::Club),
            2 => Some(Self::Officer),
            _ => None,
        }
    }

    /// The club permission that opens it; `None` for a community chest.
    #[must_use]
    pub fn permission(self) -> Option<Permission> {
        match self {
            Self::Community => None,
            Self::Club => Some(Permission::ClubChest),
            Self::Officer => Some(Permission::OfficerChest),
        }
    }

    /// The world service the client's window shows it in, for a club's (`FUN_14073bdd0`).
    #[must_use]
    pub fn service(self) -> Option<&'static str> {
        match self {
            Self::Community => None,
            Self::Club => Some("clubchest"),
            Self::Officer => Some("officerchest"),
        }
    }
}

/// Whose storage a chest shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Storage {
    /// A community chest's own.
    Placed(ObjectId),
    /// A club's chest of a kind, the officer chest's with `officer`.
    Club { club: ClubId, officer: bool },
}

impl Storage {
    /// The store's name for it ([`libretrv_store::Held`]).
    pub(crate) fn stored(self) -> libretrv_store::ChestStorage {
        match self {
            Self::Placed(object) => libretrv_store::ChestStorage::Placed(object),
            Self::Club { club, officer } => libretrv_store::ChestStorage::Club { club, officer },
        }
    }
}

/// A move into or out of a community chest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChestMove {
    /// `GiveTo` the chest: `count` of the item in slot `at` of the player's `from`, to the
    /// chest's slot `target`, or wherever it goes.
    Deposit {
        /// The player's container.
        from: ContainerKind,
        /// Its slot.
        at: usize,
        /// How many.
        count: u32,
        /// The chest's slot, `None` for wherever it goes.
        target: Option<usize>,
    },
    /// `TakeFrom` the chest: `count` of the item in the chest's slot `at`, to the player's `to`,
    /// its slot `target` or wherever it goes. A right click names no container of the player's:
    /// the item goes to its category's.
    Withdraw {
        /// The chest's slot.
        at: usize,
        /// How many.
        count: u32,
        /// The player's container, `None` for its category's.
        to: Option<ContainerKind>,
        /// Its slot, `None` for wherever it goes.
        target: Option<usize>,
    },
}

/// What an admin took out of a club's chest ([`Registry::take_from_club_chest`]).
#[derive(Debug)]
pub struct ClubChestTaken {
    /// The club.
    pub club: ClubId,
    /// The item's prefab.
    pub prefab: String,
    /// How many.
    pub count: u32,
    /// What the players of its world are told.
    pub events: Vec<Outgoing>,
}

/// A chest's slots not yet written, as the store writes them ([`Chests::unsaved_of`]).
#[derive(Debug)]
pub(crate) struct UnsavedChest {
    /// Whose storage.
    pub(crate) key: Storage,
    /// What the filled slots hold.
    pub(crate) filled: Vec<ChestRow>,
    pub(crate) emptied: Vec<u32>,
}

/// The chests the registry has loaded, community and club, and the slots it has yet to write.
#[derive(Debug, Default)]
pub(crate) struct Chests {
    held: BTreeMap<Storage, Container>,
    unsaved: BTreeMap<Storage, BTreeSet<usize>>,
    /// Who moved items into or out of the unsaved ones: their rows are written with the chest's.
    movers: BTreeMap<Storage, BTreeSet<AccountId>>,
    /// How many slots a community chest holds.
    slots: usize,
    /// How often a day one player may take something from the commons.
    takes: u32,
}

impl Chests {
    /// Whether a slot waits to be written.
    pub(crate) fn is_unsaved(&self) -> bool {
        !self.unsaved.is_empty()
    }

    /// No chest loaded yet, a community chest of `slots` slots
    /// ([`crate::WorldContent::chest_slots`]).
    pub(crate) fn new(slots: usize) -> Self {
        Self {
            slots,
            ..Self::default()
        }
    }

    /// The storage of `key`, of `slots` slots, loaded from the store the first time.
    fn load(
        &mut self,
        store: &mut Store,
        key: Storage,
        slots: usize,
        ids: &crate::events::EntityIds,
        tiers: &libretrv_content::tables::GemTiers,
    ) -> Result<&mut Container, libretrv_store::StoreError> {
        let vacant = match self.held.entry(key) {
            Entry::Occupied(held) => return Ok(held.into_mut()),
            Entry::Vacant(vacant) => vacant,
        };
        let (kind, rows) = match key {
            Storage::Placed(object) => (ContainerKind::Service, store.chest_items().load(object)?),
            Storage::Club { club, officer } => (
                ContainerKind::ClubService,
                store.club_chest_items().load(club, officer)?,
            ),
        };
        let chest = read(Container::new(kind, slots), &rows, ids, tiers);
        Ok(vacant.insert(chest))
    }

    /// Loads the community chest of `object` from the store (its world's load).
    pub(crate) fn preload(
        &mut self,
        store: &mut Store,
        object: ObjectId,
        ids: &crate::events::EntityIds,
        tiers: &libretrv_content::tables::GemTiers,
    ) -> Result<(), libretrv_store::StoreError> {
        let slots = self.slots;
        (self.load(store, Storage::Placed(object), slots, ids, tiers)).map(|_| ())
    }

    /// The community chest of `object` as loaded, if it is.
    pub(crate) fn held(&self, object: ObjectId) -> Option<&Container> {
        self.held.get(&Storage::Placed(object))
    }

    /// The store's rows of `slots` of the loaded chest of `object`: what the filled ones hold and
    /// the emptied ones; `None` for a chest not loaded.
    fn rows_of(&self, key: Storage, slots: &BTreeSet<usize>) -> Option<UnsavedChest> {
        let chest = self.held.get(&key)?;
        let mut filled = Vec::new();
        let mut emptied = Vec::new();
        for &at in slots {
            let Ok(slot) = u32::try_from(at) else {
                continue;
            };
            match row_of(chest, at) {
                Some(row) => filled.push(row),
                None => emptied.push(slot),
            }
        }
        Some(UnsavedChest {
            key,
            filled,
            emptied,
        })
    }

    /// The unsaved slots of the storage among `keys` (what a world's players reach: its placed
    /// community chests and its club's two), as the store writes them: what a move between owners
    /// writes with it ([`crate::Registry::commit_held`]).
    pub(crate) fn unsaved_of(&self, keys: impl IntoIterator<Item = Storage>) -> Vec<UnsavedChest> {
        keys.into_iter()
            .filter_map(|key| self.rows_of(key, self.unsaved.get(&key)?))
            .collect()
    }

    /// Forgets the unsaved slots of `written`'s chests, which the store holds now: nothing
    /// changed them since [`Chests::unsaved_of`] read them.
    pub(crate) fn mark_written(&mut self, written: &[UnsavedChest]) {
        for chest in written {
            self.unsaved.remove(&chest.key);
            self.movers.remove(&chest.key);
        }
    }

    /// The storage with slots not yet written.
    pub(crate) fn unsaved_keys(&self) -> Vec<Storage> {
        self.unsaved.keys().copied().collect()
    }

    /// Adds to `accounts` and `storage` all that must be written with them: who moved items through
    /// a chest among them, the chests those moved items through, and so on.
    pub(crate) fn link(&self, accounts: &mut BTreeSet<AccountId>, storage: &mut BTreeSet<Storage>) {
        loop {
            let before = (accounts.len(), storage.len());
            for (key, movers) in &self.movers {
                if storage.contains(key) || !movers.is_disjoint(accounts) {
                    storage.insert(*key);
                    accounts.extend(movers);
                }
            }
            if before == (accounts.len(), storage.len()) {
                return;
            }
        }
    }

    /// Reads every loaded chest from the store again, each at its size: after a change of the
    /// store's rows (`crate::gear::restat`), with nothing unsaved. A chest that doesn't read is
    /// forgotten, to be loaded at its next use.
    pub(crate) fn reload(
        &mut self,
        store: &mut Store,
        ids: &crate::events::EntityIds,
        tiers: &libretrv_content::tables::GemTiers,
    ) {
        let held = std::mem::take(&mut self.held);
        for (key, chest) in held {
            if let Err(error) = self.load(store, key, chest.len(), ids, tiers) {
                warn!(chest = ?key, %error, "a chest did not read again; it loads at its next use");
            }
        }
    }

    /// Forgets the community chest of `object`, taken away.
    pub(crate) fn forget(&mut self, object: ObjectId) {
        self.held.remove(&Storage::Placed(object));
        self.unsaved.remove(&Storage::Placed(object));
        self.movers.remove(&Storage::Placed(object));
    }

    /// Forgets `club`'s chests, all written, its world unloaded: the next load of its world,
    /// maybe on another thread, reads them from the store.
    pub(crate) fn release_club(&mut self, club: ClubId) {
        self.held
            .retain(|key, _| !matches!(key, Storage::Club { club: of, .. } if *of == club));
    }
}

/// `chest` with the stored `rows` in it.
fn read(
    mut chest: Container,
    rows: &[ChestRow],
    ids: &EntityIds,
    tiers: &libretrv_content::tables::GemTiers,
) -> Container {
    for row in rows {
        let Ok(at) = usize::try_from(row.slot) else {
            continue;
        };
        let item = chest
            .valid(at)
            .then(|| row_item(&row.prefab, row.data.as_ref(), ids));
        match item.flatten() {
            Some((item, _)) => chest.put(
                at,
                Some(Slot {
                    item,
                    count: row.count,
                }),
            ),
            None => {
                warn!(chest = ?chest.kind(), slot = row.slot, "a chest's stored slot does not read; left in the store")
            }
        }
    }
    chest.settle(tiers);
    chest
}

/// What the store keeps of `chest`'s slot `at`.
fn row_of(chest: &Container, at: usize) -> Option<ChestRow> {
    let held = chest.get(at)?;
    Some(ChestRow {
        slot: u32::try_from(at).ok()?,
        prefab: held.item.prefab.clone(),
        count: held.count,
        data: row_data(&held.item, None).flatten(),
    })
}

/// A chest a move or a look names: its object, where it stands, and whose storage it shows,
/// `None` for the commons, which nothing holds here ([`Registry::commons_move`]).
struct Named {
    cell: crate::geom::BlockPos,
    kind: ChestKind,
    key: Option<Storage>,
    slots: usize,
}

/// Whether the chest `object` of `instance` shows the commons: the server's own in a hub.
fn is_commons(instance: &Instance, object: &ObjectView) -> bool {
    instance.kind() == WorldKind::Hub && object.owner.is_none() && is_community_chest(&object.path)
}

/// Makes the move `request` at `wall_ms` between a player and a chest's `container`; returns what
/// changes on each side. What may not be traded may not go in, only out.
fn moved(
    inventory: &mut Inventory,
    container: &mut Container,
    request: ChestMove,
    content: &WorldContent,
    ids: &EntityIds,
    wall_ms: i64,
) -> Result<(InventoryUpdate, InventoryChange), InventoryRefusal> {
    match request {
        ChestMove::Deposit {
            from,
            at,
            count,
            target,
        } => {
            let held = inventory.container(from).and_then(|bag| bag.get(at));
            let shut = held.is_some_and(|held| {
                (content.items.get(&held.item.prefab)).is_some_and(|def| {
                    let stack = crate::trade::stack_of(held, count);
                    !crate::trade::tradable(def, &stack, wall_ms)
                })
            });
            if shut {
                return Err(InventoryRefusal::CannotHold);
            }
            inventory.give_to_container(from, at, count, container, target, &content.items, ids)
        }
        ChestMove::Withdraw {
            at,
            count,
            to,
            target,
        } => {
            let by_category = || {
                let held = container.get(at)?;
                let def = content.items.get(&held.item.prefab)?;
                Some(ContainerKind::for_category(&def.category))
            };
            let to = to.or_else(by_category).ok_or(InventoryRefusal::NoItem)?;
            inventory.take_from_container(container, at, count, to, target, &content.items, ids)
        }
    }
}

impl Registry {
    /// The chest shown as `chest` in `session`'s player's world: a community chest, or a club's
    /// in its club's world for a rank that opens it.
    fn named_chest(&self, session: SessionId, chest: EntityId) -> Result<Named, ChestError> {
        let world = self.world_of(session).ok_or(ChestError::NotInWorld)?;
        let instance = self.instance(world).ok_or(ChestError::NotInWorld)?;
        let content = instance.content();
        let (object, kind) = (instance.objects())
            .find(|view| view.entity == Some(chest))
            .and_then(|view| Some((view, content.chest_kind(&view.path)?)))
            .ok_or(InventoryRefusal::NoAccess)?;
        let cell = object.cell;
        let Some(permission) = kind.permission() else {
            let (key, slots) = match is_commons(instance, object) {
                true => (None, content.data.tuning().commons.slots),
                false => (Some(Storage::Placed(object.id)), self.chests.slots),
            };
            return Ok(Named {
                cell,
                kind,
                key,
                slots,
            });
        };
        let account = instance
            .player(session)
            .ok_or(ChestError::NotInWorld)?
            .account;
        let club = instance.club().ok_or(ChestError::Rank)?;
        let standing = instance.club_standing(account);
        if !standing.is_some_and(|standing| standing.has(permission)) {
            return Err(ChestError::Rank);
        }
        let club_kind = instance.club_kind().ok_or(ChestError::Rank)?;
        let officer = kind == ChestKind::Officer;
        Ok(Named {
            cell,
            kind,
            key: Some(Storage::Club { club, officer }),
            slots: content.data.clubs().chest_size(club_kind),
        })
    }

    /// `session`'s player moves items into or out of the chest shown as `chest`, at `now`, within
    /// tuning.yaml's loot `chest_reach`. It is a community chest's own storage
    /// ([`WorldEvent::ChestChanged`] to the players holding its column). Or it is its club's
    /// ([`WorldEvent::ClubChestChanged`] to every player of the world). The change is written at
    /// the next flush. What may not be traded may not go in, only out.
    pub fn chest_move(
        &mut self,
        store: &mut Store,
        session: SessionId,
        chest: EntityId,
        request: ChestMove,
        now: Instant,
    ) -> Result<Vec<Outgoing>, ChestError> {
        let named = self.named_chest(session, chest)?;
        let world = self.world_of(session).ok_or(ChestError::NotInWorld)?;
        let instance = self.instance(world).ok_or(ChestError::NotInWorld)?;
        let content = Arc::clone(instance.content());
        let ids = instance.ids().clone();
        let standing = instance
            .player(session)
            .ok_or(ChestError::NotInWorld)?
            .position;
        let centre = crate::geom::Position::centre_of(named.cell);
        if standing.distance_squared(centre).sqrt()
            > f64::from(content.data.tuning().loot.chest_reach)
        {
            return Err(InventoryRefusal::NoAccess.into());
        }
        let Some(key) = named.key else {
            return self.commons_move(store, session, named.slots, request, now);
        };
        let club = named.kind.permission().is_some();
        let sessions: Vec<SessionId> = instance
            .sessions()
            .filter(|other| club || instance.has_column(*other, named.cell))
            .collect();
        let wall = self.wall_ms(now);
        let mut chests = std::mem::take(&mut self.chests);
        let done = (|| -> Result<_, ChestError> {
            let container = chests.load(store, key, named.slots, &ids, &content.gem_tiers)?;
            let player = self.player_mut(session).ok_or(ChestError::NotInWorld)?;
            let account = player.account;
            let (update, change) = moved(
                &mut player.inventory,
                container,
                request,
                &content,
                &ids,
                wall,
            )?;
            (chests.unsaved.entry(key).or_default()).extend(change.slots.iter().map(|(at, _)| *at));
            chests.movers.entry(key).or_default().insert(account);
            Ok((account, update, change))
        })();
        self.chests = chests;
        let (account, update, change) = done?;
        self.note_inventory(account, &update, None);
        let mut events = self.gear_outcome(session, update, &[]);
        let event = if club {
            WorldEvent::ClubChestChanged {
                kind: named.kind,
                change,
            }
        } else {
            WorldEvent::ChestChanged { chest, change }
        };
        events.extend(
            sessions
                .into_iter()
                .map(|to| Outgoing::new(to, event.clone())),
        );
        Ok(events)
    }

    /// The commons as the store has it now, of `slots` slots.
    fn commons(&self, rows: &[ChestRow], slots: usize) -> Container {
        let chest = Container::new(ContainerKind::Service, slots);
        read(chest, rows, self.entity_ids(), &self.content().gem_tiers)
    }

    /// [`Registry::chest_move`] of the commons. Other hubs' threads move things there, too, so it is
    /// read for the move and written with the player's side of it at once.
    fn commons_move(
        &mut self,
        store: &mut Store,
        session: SessionId,
        slots: usize,
        request: ChestMove,
        now: Instant,
    ) -> Result<Vec<Outgoing>, ChestError> {
        let account = self.located(session)?.1.player(session);
        let account = account.ok_or(ChestError::NotInWorld)?.account;
        let rows = store.commons().load()?;
        let (content, ids) = (Arc::clone(self.content()), self.entity_ids().clone());
        let wall = self.wall_ms(now);
        let most = self.chests.takes;
        let take = matches!(request, ChestMove::Withdraw { .. }).then(|| CommonsTake {
            day: crate::crafting::game_day(wall),
            most,
        });
        let chest = RefCell::new((self.commons(&rows, slots), Vec::new()));
        let change = |inventory: &mut Inventory| {
            let (chest, touched) = &mut *chest.borrow_mut();
            let (update, change) = moved(inventory, chest, request, &content, &ids, wall)?;
            touched.extend(change.slots.iter().map(|(at, _)| *at));
            Ok(update)
        };
        let commit = |store: &mut Store, filled: &[_], emptied: &[_]| {
            let (chest, touched) = &*chest.borrow();
            let slots: Vec<CommonsSlot> = (touched.iter())
                .filter_map(|&at| {
                    let slot = u32::try_from(at).ok()?;
                    Some(CommonsSlot {
                        slot,
                        before: rows.iter().find(|row| row.slot == slot).cloned(),
                        after: row_of(chest, at),
                    })
                })
                .collect();
            let written = (store.commons()).commit(account, (filled, emptied), &slots, take);
            written.map_err(|error| GrantError::World(error.into()))
        };
        let done = self.change_items(store, account, &[], change, Saved::AtCommit, commit);
        let (change, ()) = done.map_err(|error| match error {
            GrantError::Refused(why) => why.into(),
            GrantError::World(WorldError::Store(StoreError::CommonsChanged)) => ChestError::Changed,
            GrantError::World(WorldError::Store(StoreError::CommonsTaken)) => {
                ChestError::Share(most)
            }
            GrantError::World(error) => error.into(),
        })?;
        Ok(change.events)
    }

    /// How often a day one player may take something from the commons.
    pub fn set_commons_takes(&mut self, takes: u32) {
        self.chests.takes = takes;
    }

    /// Whether the chest shown as `chest` in `session`'s player's world shows the commons.
    #[must_use]
    pub fn shows_commons(&self, session: SessionId, chest: EntityId) -> bool {
        self.named_chest(session, chest)
            .is_ok_and(|named| named.key.is_none())
    }

    /// Whether `object` of `world` is a chest that shows the commons.
    #[must_use]
    pub fn is_commons(&self, world: libretrv_store::WorldId, object: &ObjectView) -> bool {
        (self.instance(world)).is_some_and(|instance| is_commons(instance, object))
    }

    /// Reads every chest this registry loaded from the store again, its unsaved slots written
    /// first: after the admin's restat of stored gear changed the store's rows
    /// (`crate::gear::restat`).
    pub fn reload_chests(&mut self, store: &mut Store) -> Result<(), WorldError> {
        let content = std::sync::Arc::clone(self.content());
        let ids = self.entity_ids().clone();
        if let Some(error) = self.write_chests(store) {
            return Err(error);
        }
        self.chests.reload(store, &ids, &content.gem_tiers);
        Ok(())
    }

    /// The slots of the loaded community chest of `object`, for its spawn's ServiceInventory; `None`
    /// for an object that is no community chest or a chest with nothing loaded yet (an empty
    /// one).
    #[must_use]
    pub fn chest_of(&self, object: ObjectId) -> Option<&Container> {
        self.chests.held(object)
    }

    /// The kind of the chest shown as `chest` in `session`'s player's world and its slots, loaded
    /// from the store the first time (for the window's ServiceInventory). It is `None` for an
    /// entity that is no chest there, or a club chest the player's rank does not open.
    pub fn chest(
        &mut self,
        store: &mut Store,
        session: SessionId,
        chest: EntityId,
    ) -> Result<Option<(ChestKind, Container)>, WorldError> {
        let Ok(named) = self.named_chest(session, chest) else {
            return Ok(None);
        };
        let instance = self.located_mut(session)?;
        let (ids, content) = (instance.ids().clone(), Arc::clone(instance.content()));
        let Some(key) = named.key else {
            let rows = store.commons().load().map_err(WorldError::from)?;
            return Ok(Some((named.kind, self.commons(&rows, named.slots))));
        };
        let held = (self.chests)
            .load(store, key, named.slots, &ids, &content.gem_tiers)
            .map_err(WorldError::from)?;
        Ok(Some((named.kind, held.clone())))
    }

    /// The slots of the club chest of `kind` of the club whose world `world` is, loaded from the
    /// store the first time, whatever chests stand there. They are what every player entering
    /// the world is shown in its service (both chests filled at a new member's entry). It is
    /// `None` outside a club's world and for a community chest's kind.
    pub fn club_chest_held(
        &mut self,
        store: &mut Store,
        world: libretrv_store::WorldId,
        kind: ChestKind,
    ) -> Result<Option<Container>, WorldError> {
        let Some(instance) = self.instance(world) else {
            return Ok(None);
        };
        let (Some(club), Some(club_kind)) = (instance.club(), instance.club_kind()) else {
            return Ok(None);
        };
        if kind.permission().is_none() {
            return Ok(None);
        }
        let (ids, content) = (instance.ids().clone(), Arc::clone(instance.content()));
        let key = Storage::Club {
            club,
            officer: kind == ChestKind::Officer,
        };
        let slots = content.data.clubs().chest_size(club_kind);
        let held = (self.chests)
            .load(store, key, slots, &ids, &content.gem_tiers)
            .map_err(WorldError::from)?;
        Ok(Some(held.clone()))
    }

    /// Takes `count` of the item in slot `at` of the chest of `kind` of the club whose world
    /// `world` is, its whole stack without `count`, for good (an admin's). Every player of the
    /// world is told ([`WorldEvent::ClubChestChanged`]). It is written at once; if that fails, at
    /// the next flush.
    pub fn take_from_club_chest(
        &mut self,
        store: &mut Store,
        world: libretrv_store::WorldId,
        kind: ChestKind,
        at: usize,
        count: Option<u32>,
    ) -> Result<ClubChestTaken, GrantError> {
        let held = self.club_chest_held(store, world, kind)?;
        let mut chest = held.ok_or(WorldError::UnknownWorld(world))?;
        let slot = chest.get(at).cloned().ok_or(InventoryRefusal::NoItem)?;
        let count = count.unwrap_or(slot.count);
        if count < 1 || count > slot.count {
            return Err(InventoryRefusal::BadCount.into());
        }
        let before = [(at, slot.item.id)];
        let prefab = slot.item.prefab.clone();
        let left = slot.count - count;
        let rest = Slot {
            count: left,
            ..slot
        };
        chest.put(at, (left > 0).then_some(rest));
        let change = InventoryChange::of(&chest, &[at], &before);
        let instance = self.instance(world);
        let instance = instance.ok_or(WorldError::UnknownWorld(world))?;
        let club = instance.club().ok_or(WorldError::UnknownWorld(world))?;
        let told = WorldEvent::ClubChestChanged { kind, change };
        let events = (instance.sessions())
            .map(|to| Outgoing::new(to, told.clone()))
            .collect();
        let key = Storage::Club {
            club,
            officer: kind == ChestKind::Officer,
        };
        self.chests.held.insert(key, chest);
        self.chests.unsaved.entry(key).or_default().insert(at);
        if let Err(error) = self.write_linked(store, Group::chest(key)) {
            warn!(chest = ?key, %error, "writing a chest failed; it stays unsaved");
        }
        Ok(ClubChestTaken {
            club,
            prefab,
            count,
            events,
        })
    }

    /// The kind of the chest shown as `chest` in `session`'s player's world, whatever its rank;
    /// `None` for an entity that is no chest there.
    #[must_use]
    pub fn chest_kind(&self, session: SessionId, chest: EntityId) -> Option<ChestKind> {
        let instance = self.instance(self.world_of(session)?)?;
        let view = instance.objects().find(|view| view.entity == Some(chest))?;
        instance.content().chest_kind(&view.path)
    }
}
