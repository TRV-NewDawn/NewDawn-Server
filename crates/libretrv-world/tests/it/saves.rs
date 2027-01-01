//! What is stored together: items with the chests they moved through and the objects they became.
//! A stop is the store read without a last flush.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use libretrv_store::{AccountId, ItemRow, ObjectId, Store};
use libretrv_world::chests::{COMMUNITY_CHESTS, ChestMove};

use libretrv_world::{
    BlockPos, ContainerKind, EntityId, ItemStack, ObjectItem, Position, Rotation, SessionId,
    WorldError,
};

use crate::common::Harness;
use crate::trading::{BAG, SCROLL, STONE, on_file};

struct Scene {
    t: Harness,
    side: rusqlite::Connection,
    alice: AccountId,
    bob: AccountId,
    chest: EntityId,
    object: ObjectId,
}

impl Scene {
    /// Alice and Bob beside a community chest that holds Alice's three scrolls, all stored.
    fn new(path: &Path) -> Self {
        let mut t = on_file(path);
        let (alice, bob) = (t.account("Alice"), t.account("Bob"));
        t.join(1, alice);
        t.join(2, bob);
        let surface = libretrv_world::provisional::FLAT_SURFACE_Y;
        let near = Position::new(40.5, surface as f32 + 1.0, 42.5);
        for session in [1, 2] {
            (t.registry)
                .move_player(SessionId(session), near, Rotation::default(), [0.0; 3])
                .unwrap();
        }
        let cell = BlockPos::new(40, surface + 1, 40);
        let placed = (t.registry)
            .place_object(&mut t.store, SessionId(1), COMMUNITY_CHESTS[0], cell, 0)
            .unwrap();
        let (chest, object) = (placed.object.entity.unwrap(), placed.object.id);
        (t.registry)
            .grant_items(&mut t.store, alice, &[ItemStack::new(SCROLL, 3)], &[])
            .unwrap();
        let side = rusqlite::Connection::open(path).unwrap();
        let mut scene = Self {
            t,
            side,
            alice,
            bob,
            chest,
            object,
        };
        scene.deposit(1);
        scene.flush().unwrap();
        assert_eq!(scene.scrolls(), (0, 0, 3));
        scene
    }

    fn deposit(&mut self, session: u64) {
        let deposit = ChestMove::Deposit {
            from: BAG,
            at: 0,
            count: 3,
            target: None,
        };
        self.chest_move(session, deposit);
    }

    fn withdraw(&mut self, session: u64) {
        let withdraw = ChestMove::Withdraw {
            at: 0,
            count: 3,
            to: Some(BAG),
            target: None,
        };
        self.chest_move(session, withdraw);
    }

    fn chest_move(&mut self, session: u64, request: ChestMove) {
        let (store, now) = (&mut self.t.store, Instant::now());
        (self.t.registry)
            .chest_move(store, SessionId(session), self.chest, request, now)
            .unwrap();
    }

    fn flush(&mut self) -> Result<(), WorldError> {
        self.t.registry.flush_all(&mut self.t.store).map(|_| ())
    }

    fn refuse(&self, when: &str) {
        let sql = format!(
            "CREATE TRIGGER zq_refuse BEFORE {when} BEGIN SELECT RAISE(ABORT, 'zq refused'); END;"
        );
        self.side.execute_batch(&sql).unwrap();
    }

    fn allow(&self) {
        self.side.execute_batch("DROP TRIGGER zq_refuse;").unwrap();
    }

    /// The scrolls stored of Alice, Bob and the chest.
    fn scrolls(&mut self) -> (u32, u32, u32) {
        let store = &mut self.t.store;
        let bag = |store: &mut Store, account| -> u32 {
            let rows = store.items().load(account).unwrap().into_iter();
            rows.filter(|row| row.prefab == SCROLL)
                .map(|row| row.count)
                .sum()
        };
        let (alice, bob) = (bag(store, self.alice), bag(store, self.bob));
        let chest = store.chest_items().load(self.object).unwrap();
        (alice, bob, chest.iter().map(|row| row.count).sum())
    }
}

#[test]
fn withdrawal_waits_for_its_chest() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Scene::new(&dir.path().join("trvd.db"));
    s.withdraw(1);
    s.refuse("DELETE ON chest_items");
    assert!(s.flush().is_err());
    assert_eq!(s.scrolls(), (0, 0, 3));
    s.allow();
    s.flush().unwrap();
    assert_eq!(s.scrolls(), (3, 0, 0));
}

#[test]
fn withdrawal_waits_beside_a_refused_player() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Scene::new(&dir.path().join("trvd.db"));
    s.withdraw(2);
    (s.t.registry)
        .grant_items(&mut s.t.store, s.alice, &[ItemStack::new(STONE, 1)], &[])
        .unwrap();
    s.refuse(&format!(
        "INSERT ON items WHEN NEW.account_id = {}",
        s.alice.0
    ));
    assert!(s.flush().is_err());
    let (_, bob, chest) = s.scrolls();
    assert_eq!(bob + chest, 3);
}

#[test]
fn withdrawal_is_stored_whole_with_a_purchase() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Scene::new(&dir.path().join("trvd.db"));
    s.withdraw(1);
    let given = [ItemStack::new(STONE, 1)];
    (s.t.registry)
        .exchange_items(
            &mut s.t.store,
            s.alice,
            (&[], &given),
            &[],
            |store, filled, emptied| {
                let written = store.items().write(s.alice, filled, emptied);
                Ok(written.map_err(WorldError::from)?)
            },
        )
        .unwrap();
    let (alice, _, chest) = s.scrolls();
    assert_eq!(alice + chest, 3);
}

#[test]
fn withdrawal_is_stored_whole_on_leave() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Scene::new(&dir.path().join("trvd.db"));
    s.withdraw(1);
    (s.t.registry).leave(&mut s.t.store, SessionId(1)).unwrap();
    let (alice, _, chest) = s.scrolls();
    assert_eq!(alice + chest, 3);
}

/// One player's refused rows hold back its own chest, not another's trade.
#[test]
fn refused_deposit_stays_out_of_the_chest() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Scene::new(&dir.path().join("trvd.db"));
    s.withdraw(1);
    s.flush().unwrap();
    s.deposit(1);
    s.refuse(&format!(
        "DELETE ON items WHEN OLD.account_id = {}",
        s.alice.0
    ));
    assert!(s.flush().is_err());
    (s.t.registry)
        .commit_held(
            &mut s.t.store,
            &[SessionId(2)],
            |_| Ok(vec![Default::default()]),
            |store, held| {
                let written = store.items().write_held(held);
                Ok(written.map_err(WorldError::from)?)
            },
        )
        .unwrap();
    assert_eq!(s.scrolls(), (3, 0, 0));
}

#[test]
fn placed_object_is_stored_with_its_cost() {
    let dir = tempfile::tempdir().unwrap();
    let mut t = on_file(&dir.path().join("trvd.db"));
    let alice = t.account("Alice");
    let held = ItemRow {
        container: ContainerKind::Build.index(),
        slot: 0,
        prefab: STONE.into(),
        count: 1,
        data: None,
    };
    t.store.items().write(alice, &[held], &[]).unwrap();
    t.join(1, alice);
    let cell = BlockPos::new(40, libretrv_world::provisional::FLAT_SURFACE_Y + 1, 40);
    let object = ObjectItem {
        item: STONE.into(),
        spawn: COMMUNITY_CHESTS[0].into(),
    };
    (t.registry)
        .place_held_object(&mut t.store, SessionId(1), &object, cell, (0, 0))
        .unwrap();
    assert!(t.store.items().load(alice).unwrap().is_empty());
}

/// A block out of the build bag and a fixture on a plot are stored with the item each took, by the
/// next write of the bag.
#[test]
fn placed_block_and_fixture_are_stored_with_their_cost() {
    let held = |slot, prefab: &str| ItemRow {
        container: ContainerKind::Build.index(),
        slot,
        prefab: prefab.into(),
        count: 1,
        data: None,
    };
    let chest = "placeable/crafting/forge_interactive";
    let item = |path: &str| libretrv_content::tables::ItemDef {
        category: "Items".into(),
        stackable: true,
        ..libretrv_content::tables::ItemDef::new(path)
    };
    let items = [STONE, "zq_chest", "zq_other"].map(item).to_vec();
    let items = libretrv_content::tables::ItemCatalog::from_items(items);
    let content = Arc::unwrap_or_clone(crate::common::content()).with_items(items);
    let worlds = crate::common::plotted_worlds(&content.blocks);
    let store = Store::open_in_memory().unwrap();
    let mut t = Harness::with_factory(store, Arc::new(content), Box::new(worlds));
    let alice = t.account("Alice");
    let rows = [held(0, STONE), held(1, "zq_chest")];
    t.store.items().write(alice, &rows, &[]).unwrap();
    t.join(1, alice);
    let bag = |t: &mut Harness, path: &str| {
        let rows = t.store.items().load(alice).unwrap();
        rows.iter().filter(|row| row.prefab == path).count()
    };
    let floor = crate::common::SURFACE + 1;

    let at = BlockPos::new(30, floor, 30);
    (t.registry)
        .place_held_block(SessionId(1), at, crate::common::RED, STONE, None)
        .unwrap();
    t.buy(alice, "zq_other");
    let hub = t.hub;
    assert_eq!(bag(&mut t, STONE), 0);
    assert_eq!(t.store.chunk_edits().load_all(hub).unwrap().len(), 1);

    let plot = crate::common::EAST;
    t.place(1, plot).unwrap();
    let object = ObjectItem {
        item: "zq_chest".into(),
        spawn: chest.into(),
    };
    let cell = BlockPos::new(plot[0] + 3, floor, plot[1] + 11);
    (t.registry)
        .place_held_object(&mut t.store, SessionId(1), &object, cell, (0, 0))
        .unwrap();
    t.buy(alice, "zq_other");
    assert_eq!(bag(&mut t, "zq_chest"), 0);
    let build = t.store.cornerstones().latest(alice, 0).unwrap().unwrap();
    assert!(build.fixtures.unwrap().to_string().contains(chest));
}

/// A player whose items the store refuses holds back the ground it changed, not another's.
#[test]
fn refused_builder_holds_back_its_own_ground() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Scene::new(&dir.path().join("trvd.db"));
    let floor = libretrv_world::provisional::FLAT_SURFACE_Y;
    let block = crate::common::RED;
    for (session, account, x) in [(1, s.alice, -40), (2, s.bob, 200)] {
        s.t.edit(session, BlockPos::new(x, floor + 1, -40), block)
            .unwrap();
        (s.t.registry)
            .grant_items(&mut s.t.store, account, &[ItemStack::new(STONE, 1)], &[])
            .unwrap();
    }
    s.refuse(&format!(
        "INSERT ON items WHEN NEW.account_id = {}",
        s.alice.0
    ));
    assert!(s.flush().is_err());
    let cells = |s: &mut Scene| s.t.store.chunk_edits().load_all(s.t.hub).unwrap().len();
    let stones = |s: &mut Scene, account| {
        let rows = s.t.store.items().load(account).unwrap();
        rows.iter().filter(|row| row.prefab == STONE).count()
    };
    let (alice, bob) = (s.alice, s.bob);
    assert_eq!(cells(&mut s), 1);
    assert_eq!((stones(&mut s, alice), stones(&mut s, bob)), (0, 1));
    s.allow();
    s.flush().unwrap();
    assert_eq!(cells(&mut s), 2);
    assert_eq!((stones(&mut s, alice), stones(&mut s, bob)), (1, 1));
}
