//! "Have you played Trove before?" (`world.tutorial_skip`): who is asked, and what a yes gives.

use std::collections::{BTreeMap, BTreeSet};

use libretrv_content::tables::{
    Activities, Activity, Claim, Claims, Collectable, ItemCatalog, ItemDef, Objective,
};
use libretrv_world::adventures::{Adventurer, Event};
use libretrv_world::golden_thread::{PlayedBefore, ThreadData};
use tokio::sync::mpsc::UnboundedReceiver;

use super::*;
use crate::broadcasts::{Shout, Shouts};
use crate::travel::{Destination, Trip};
use crate::world::content::{
    BaseStats, COLLECTION_KINDS, Catalog, DEFAULT_MAGRIDER, DEFAULT_MOUNT, Equippable,
    PlayerBuilder, StoreData,
};
use crate::world::host::golden_thread::tutorial_pending;

const PICK: &str = "golden_thread_adventureworld_select_starter_class";
const TALK: &str = "golden_thread_adventureworld_interact_qubesly";
const SHOES: &str = "golden_thread_adventureworld_craft_shoes";
const STYLE: &str = "golden_thread_adventureworld_apply_style";
const HUB: &str = "golden_thread_adventureworld_hub";
const QUBESLY: &str = "golden_thread_00_interact";
const TIP: &str = "golden_thread_hidden_craft_shoes";
const POTION: &str = "item/zq_potion";
const ORE: &str = "item/zq_ore";
const MOUNT: i64 = 2;

/// A host whose new accounts begin in the tutorial and are asked there, and what it shouts and
/// where it sends its players.
struct Village {
    f: Fixture,
    tutorial: WorldId,
    hub: WorldId,
    asked: UnboundedReceiver<Shout>,
    trips: UnboundedReceiver<Trip>,
}

impl Village {
    fn on(content: Arc<libretrv_world::WorldContent>, players: &PlayerBuilder, asks: bool) -> Self {
        let entry = Arc::new(HubEntry::synthetic_with(players.clone(), Some(0)).unwrap());
        let f = Fixture::start_with_content(None, entry, Some(0), FIRST_ID, content);
        let mut start = libretrv_world::new_start::NewStart::builtin().clone();
        (start.tutorial, start.tutorial_skip) = (true, asks);
        let mut f = f.on(start);
        let content = Arc::clone(f.host.registry().content());
        let catalog = Catalog::load(class_page(), StoreData::builtin(), &content, players);
        f.host.set_catalog(Arc::new(catalog.unwrap()));
        let (shouts, asked) = Shouts::new();
        f.host.set_shouts(shouts);
        let (sender, trips) = tokio::sync::mpsc::unbounded_channel();
        f.host.set_trips(sender);
        let made = f
            .host
            .serve_tutorial_world(&mut f.store, 1_795_000_000, 7, false);
        let tutorial = made.unwrap().world.id;
        let hub = f.hub;
        Self {
            f,
            tutorial,
            hub,
            asked,
            trips,
        }
    }

    /// One whose tutorial is a talk paying five potions, the horse's shoes paying the horse, and a
    /// style paying two ores, beside the hidden thread of the shoes, paying one ore.
    fn small(asks: bool) -> Self {
        let step = |id: &str, kind: &str, claim: &str, objective: Objective| Activity {
            id: id.into(),
            category: 1,
            claim: claim.into(),
            objective: Objective {
                kind: kind.into(),
                count: 1,
                ..objective
            },
            ..Activity::default()
        };
        let talk = |npc: &str| Objective {
            targets: vec![npc.into()],
            ..Objective::default()
        };
        let to_hub = Objective {
            world: Some("Hub".into()),
            zone: Some(-1),
            ..Objective::default()
        };
        let none = Objective::default;
        let thread = [
            step(PICK, "starterclass", "", none()),
            step(TALK, "interacted", TALK, talk("npc/zq_village")),
            step(SHOES, "craftingComplete", SHOES, none()),
            step(STYLE, "mounttype", STYLE, none()),
            step(HUB, "requestWorld", "", to_hub),
            step(QUBESLY, "interacted", "", talk("npc/zq_hub")),
        ];
        let mut book = Activities::default();
        let order = thread.iter().map(|step| step.id.clone()).collect();
        book.threads.insert("golden_thread".into(), order);
        book.threads.insert(TIP.into(), vec![TIP.into()]);
        let tip = step(TIP, "craftingComplete", TIP, none());
        for step in thread.into_iter().chain([tip]) {
            book.by_id.insert(step.id.clone(), step);
        }
        let items = |prefab: &str, count| Claim {
            kind: "ClaimPrefab".into(),
            items: vec![(prefab.into(), count)],
            auto: true,
            ..Claim::default()
        };
        let horse = Claim {
            kind: "ClaimCollectable".into(),
            collectables: vec![Collectable {
                kind: MOUNT,
                key: DEFAULT_MOUNT.into(),
            }],
            auto: true,
            ..Claim::default()
        };
        let mut content = Arc::unwrap_or_clone(tables::placeholder());
        content.activities = Arc::new(book);
        content.claims = Claims::from_claims([
            (TALK.to_owned(), items(POTION, 5)),
            (SHOES.to_owned(), horse),
            (STYLE.to_owned(), items(ORE, 2)),
            (TIP.to_owned(), items(ORE, 1)),
        ]);
        let defs = [POTION, ORE].map(|path| ItemDef {
            category: "Crafting".into(),
            stackable: true,
            ..ItemDef::new(path)
        });
        let content = content.with_items(ItemCatalog::from_items(defs.to_vec()));
        // The cart is not the horse's step's: the tutorial's world gives it.
        let collections = COLLECTION_KINDS.iter().map(|kind| {
            let path = match kind.kind {
                MOUNT => DEFAULT_MOUNT,
                5 => DEFAULT_MAGRIDER,
                _ => return Vec::new(),
            };
            vec![Equippable {
                path: path.to_owned(),
                slot_type: Some(kind.slot_type),
            }]
        });
        let players = PlayerBuilder::synthetic().with_collections(collections.collect());
        let players = players.with_unlocks(&libretrv_content::tables::Unlocks::default());
        Self::on(Arc::new(content), &players, asks)
    }

    /// `account`'s client, OpenTRV, enters `world`.
    fn joins(&mut self, session: u64, account: AccountId, world: WorldId) {
        self.enters(session, account, world, true);
    }

    fn enters(&mut self, session: u64, account: AccountId, world: WorldId, at_once: bool) {
        self.f.hub = world;
        let entity = 40 + session;
        (self.f).join_unloaded(session, account, entity, Seat::Client);
        let draws = libretrv_world::Drawing {
            distance: 192,
            at_once,
        };
        let (host, store) = (&mut self.f.host, &mut self.f.store);
        host.draw_distance(world, EntityId(entity), draws);
        host.client_loaded(store, SessionId(session));
    }

    /// A new account in the tutorial's world, its class picked.
    fn newcomer(&mut self, session: u64, name: &str) -> AccountId {
        let account = self.f.account(name);
        self.joins(session, account, self.tutorial);
        assert!(!self.was_asked(), "not before its class");
        let (host, store) = (&mut self.f.host, &mut self.f.store);
        let session = SessionId(session);
        host.unlock_starter_class(store, session, "PLAYERCLASS_KNIGHT")
            .unwrap();
        host.starter_class_selected(store, session);
        host.follow_adventures(store);
        account
    }

    fn was_asked(&mut self) -> bool {
        matches!(self.asked.try_recv(), Ok(Shout::PlayedBefore { .. }))
    }

    /// Whether the host sent a player to the hub.
    fn sent_to_hub(&mut self) -> bool {
        let trip = self.trips.try_recv();
        trip.is_ok_and(|trip| trip.to == Destination::Hub)
    }

    fn answers(&mut self, session: u64, yes: bool) {
        let (host, store) = (&mut self.f.host, &mut self.f.store);
        host.played_before(store, SessionId(session), yes);
    }

    fn says_yes(&mut self, session: u64) {
        self.answers(session, true);
    }

    fn does(&mut self, session: u64, event: &Event<'_>) {
        self.f.host.adventure_event(SessionId(session), event);
        self.f.host.follow_adventures(&mut self.f.store);
    }

    fn leaves(&mut self, session: u64) {
        self.f.host.leave(&mut self.f.store, SessionId(session));
    }

    fn record(&self, session: u64) -> Adventurer {
        (self.f.host.quest_record(SessionId(session)))
            .unwrap()
            .clone()
    }

    /// How many potions and ores `session`'s player holds.
    fn holds(&self, session: u64) -> [u64; 2] {
        let held = self.f.host.registry().inventory(SessionId(session));
        [POTION, ORE].map(|prefab| held.unwrap().count_of(prefab))
    }

    fn owns(&mut self, account: AccountId) -> BTreeSet<(String, String)> {
        let rows = self.f.store.profile().collection_rows(account).unwrap();
        rows.into_iter().collect()
    }
}

const TALKS: Event<'static> = Event::Interacted {
    prefab: "npc/zq_village",
};

/// A new account is asked once its class is picked. Its yes completes and pays the steps up to the
/// hub's arrival, the hidden thread's too, gives the cart no step pays, and sends it to the hub,
/// whose arrival holds Qubesly's quest. A second yes, a relogin and an admin's `goldenthread set`
/// pay nothing again.
#[test]
fn a_yes_skips_the_tutorial_once() {
    let mut village = Village::small(true);
    let alice = village.newcomer(1, "Alice");
    assert!(village.was_asked());
    assert_eq!(village.record(1).tracked, TALK);
    village.says_yes(1);
    let skipped = village.record(1);
    assert_eq!(skipped.played_before, Some(PlayedBefore::Skipped));
    assert_eq!(skipped.tracked, HUB, "the arrival is left");
    assert!(skipped.reached(STYLE) && skipped.reached(TIP));
    assert_eq!(village.holds(1), [5, 3]);
    for (kind, key) in [("mount", DEFAULT_MOUNT), ("magrider", DEFAULT_MAGRIDER)] {
        let owned = village.owns(alice);
        assert!(
            owned.contains(&(kind.to_owned(), key.to_owned())),
            "{owned:?}"
        );
    }
    assert!(village.sent_to_hub());
    assert!(!tutorial_pending(&mut village.f.store, alice));

    village.says_yes(1);
    assert!(!village.sent_to_hub(), "a second yes");
    village.leaves(1);

    // Back in the village after an unclean end, it goes on to the hub.
    village.joins(2, alice, village.tutorial);
    assert!(village.sent_to_hub() && !village.was_asked());
    village.leaves(2);
    village.joins(3, alice, village.hub);
    village.f.host.follow_adventures(&mut village.f.store);
    assert_eq!(village.record(3).tracked, QUBESLY);
    assert_eq!(village.holds(3), [5, 3]);

    let admin = Actor::Admin { uid: 1, pid: 1 };
    let set = crate::world::host::GoldenThreadChange::Past(PICK);
    let (host, store) = (&mut village.f.host, &mut village.f.store);
    host.change_golden_thread(store, admin, alice, set).unwrap();
    village.leaves(3);
    assert!(tutorial_pending(&mut village.f.store, alice));
    village.joins(4, alice, village.tutorial);
    village.says_yes(4);
    assert!(!village.was_asked() && !village.sent_to_hub());
    assert_eq!(
        village.record(4).tracked,
        TALK,
        "it plays what it was set to"
    );
    assert_eq!(village.holds(4), [5, 3]);
}

/// Who logs out with the question open is asked again; who goes on with the tutorial is not. Its
/// yes still counts then, and pays only what it has not done by hand.
#[test]
fn a_step_by_hand_is_a_no() {
    let mut village = Village::small(true);
    let alice = village.newcomer(1, "Alice");
    assert!(village.was_asked());
    village.leaves(1);
    village.joins(2, alice, village.tutorial);
    assert!(village.was_asked(), "not answered yet");

    village.does(2, &TALKS);
    assert_eq!(village.holds(2), [5, 0]);
    assert_eq!(village.record(2).played_before, Some(PlayedBefore::No));
    village.leaves(2);
    village.joins(3, alice, village.tutorial);
    assert!(!village.was_asked(), "it said no");
    village.says_yes(3);
    assert!(village.sent_to_hub());
    assert_eq!(village.holds(3), [5, 3], "the talk is not paid again");
}

/// A yes from the hub, where a player went with the question open, leaves nothing of the tutorial.
#[test]
fn a_yes_counts_in_the_hub() {
    let mut village = Village::small(true);
    let alice = village.newcomer(1, "Alice");
    village.leaves(1);
    village.joins(2, alice, village.hub);
    assert_eq!(village.record(2).tracked, TALK);
    village.says_yes(2);
    village.f.host.follow_adventures(&mut village.f.store);
    assert!(!village.sent_to_hub(), "it stands there");
    assert_eq!(village.record(2).tracked, QUBESLY);
    assert_eq!(village.holds(2), [5, 3]);
}

/// A no from the hub ends the tutorial that was left early, and pays nothing of it.
#[test]
fn a_no_in_the_hub_ends_the_tutorial() {
    let mut village = Village::small(true);
    let alice = village.newcomer(1, "Alice");
    village.leaves(1);
    village.joins(2, alice, village.hub);
    assert_eq!(village.record(2).tracked, TALK);
    village.answers(2, false);
    village.f.host.follow_adventures(&mut village.f.store);
    assert_eq!(village.record(2).tracked, QUBESLY);
    assert_eq!(village.holds(2), [0, 0]);
}

/// A client that tells a no is not asked again, and the original's client is never asked.
#[test]
fn a_told_no_is_kept() {
    let mut village = Village::small(true);
    let alice = village.newcomer(1, "Alice");
    assert!(village.was_asked());
    village.leaves(1);
    village.enters(2, alice, village.tutorial, false);
    assert!(!village.was_asked(), "the original's client");
    village.leaves(2);
    village.joins(3, alice, village.tutorial);
    assert!(village.was_asked());
    village.answers(3, false);
    village.leaves(3);
    village.joins(4, alice, village.tutorial);
    assert!(!village.was_asked() && !village.sent_to_hub());
    assert_eq!(village.record(4).tracked, TALK);
}

/// A skip that a crash cuts short goes on at the next login, which leads to the hub, with what is
/// not paid yet.
#[test]
fn a_skip_cut_short_goes_on() {
    let mut village = Village::small(true);
    let alice = village.newcomer(1, "Alice");
    let (host, store) = (&mut village.f.host, &mut village.f.store);
    host.quest_change(store, SessionId(1), true, |host, store| {
        host.with_record(SessionId(1), |record| {
            record.played_before = Some(PlayedBefore::Yes);
        });
        assert!(host.complete_one(store, SessionId(1), TALK));
        // trvd ends here: what the step's own commit holds is what there is.
        let stored: Adventurer = host
            .read_extra(store, alice, crate::world::host::adventures::ADVENTURES_KEY)
            .unwrap();
        assert!(stored.reached(TALK));
        assert_eq!(stored.played_before, Some(PlayedBefore::Yes));
    });
    village.leaves(1);
    assert!(!tutorial_pending(&mut village.f.store, alice));
    village.joins(2, alice, village.hub);
    village.f.host.follow_adventures(&mut village.f.store);
    assert_eq!(village.record(2).tracked, QUBESLY);
    assert_eq!(village.holds(2), [5, 3]);
}

/// With `world.tutorial_skip` off nobody is asked, and a yes is ignored.
#[test]
fn nobody_is_asked_with_the_switch_off() {
    let mut village = Village::small(false);
    village.newcomer(1, "Alice");
    village.says_yes(1);
    assert!(!village.was_asked() && !village.sent_to_hub());
    assert_eq!(village.record(1).tracked, TALK);
}

/// What `objective` counts, done once by play.
fn by_play(objective: &Objective) -> Event<'_> {
    let target = || objective.targets.first().map_or("", String::as_str);
    match objective.kind_folded().as_str() {
        "interacted" => Event::Interacted { prefab: target() },
        "itemacquired" => Event::Gained {
            prefab: target(),
            count: objective.count,
            tags: &[],
            looted: false,
            rarity: None,
        },
        "craftingcomplete" => Event::Crafted {
            recipe: objective.recipes.first().map_or("", String::as_str),
            station: "",
            count: 1,
        },
        "mounttype" => Event::Mounted,
        "cornerstoneclaimed" => Event::CornerstoneClaimed,
        "quest" => Event::Quest {
            name: None,
            zone: 0,
        },
        "equipped" => match objective.slots.first() {
            Some(&slot) => Event::Equipped { slot },
            None => Event::Chose {
                kind: objective.collections[0],
            },
        },
        "stattotal" => Event::StatTotal {
            stat: objective.stats[0],
            total: objective.count,
        },
        other => panic!("a tutorial step of the kind {other}"),
    }
}

/// On the install's own tutorial (`TRV_INSTALL`): an account that says yes ends up with the
/// threads, the currencies, the claims, the experience and the mastery of one that played every
/// step. It differs by what the steps do not pay: it has the cart and the pole at once, and a piece
/// of the dungeon's gear in its bag.
#[test]
fn a_yes_gives_what_the_played_tutorial_does() {
    let Some(root) = std::env::var_os("TRV_INSTALL") else {
        return eprintln!("TRV_INSTALL is not set: skipped");
    };
    let content = tables::from_install(std::path::Path::new(&root)).unwrap();
    let install = libretrv_content::Install::open(&root).unwrap();
    let players = PlayerBuilder::load(&install, BaseStats::of(Data::builtin()));
    let players = players.unwrap().with_world(&content);
    let mut village = Village::on(content, &players, true);
    let book = Arc::clone(&village.f.host.registry().content().activities);
    let data = ThreadData::builtin();

    let played = village.newcomer(1, "Alice");
    assert!(village.was_asked());
    let mut by_hand = 0;
    while let Some(step) = village.record(1).step_to_skip(&book, data) {
        let objective = &book.get(&step).unwrap().objective;
        if objective.kind_folded() == "metric" {
            let (host, store) = (&mut village.f.host, &mut village.f.store);
            // The Loot Collector's first use, whose counter the step reads.
            host.quest_change(store, SessionId(1), true, |host, store| {
                host.complete_one(store, SessionId(1), &step)
            });
        } else {
            village.does(1, &by_play(objective));
        }
        by_hand += 1;
        assert!(
            village.record(1).reached(&step) && by_hand < 40,
            "{step} by play"
        );
    }
    let skipped = village.newcomer(2, "Bob");
    village.says_yes(2);

    let done = |village: &Village, session| {
        let record = village.record(session);
        let held: Vec<String> = record.held.iter().map(|held| held.id.clone()).collect();
        let done: Vec<String> = record.completed.keys().cloned().collect();
        (done, held, record.tracked, record.today, record.owed)
    };
    assert_eq!(done(&village, 1), done(&village, 2));
    let claims = |village: &mut Village, account| {
        let rows = village.f.store.claims().list(account).unwrap();
        let mut rows: Vec<_> = rows
            .into_iter()
            .map(|row| (row.template, row.state))
            .collect();
        rows.sort();
        rows
    };
    assert_eq!(claims(&mut village, played), claims(&mut village, skipped));
    let wallet = |village: &mut Village, account| village.f.store.wallets().get(account).unwrap();
    assert_eq!(wallet(&mut village, played), wallet(&mut village, skipped));
    let experience = |village: &Village, session| {
        let progress = village
            .f
            .host
            .registry()
            .player_progress(SessionId(session));
        format!("{:?}", progress.unwrap_or_default())
    };
    assert_eq!(experience(&village, 1), experience(&village, 2));

    // Owned: the cart and the pole more.
    let (by_play, by_yes) = (village.owns(played), village.owns(skipped));
    assert!(by_play.is_subset(&by_yes));
    let more: Vec<&str> = by_yes.difference(&by_play).map(|(_, key)| &**key).collect();
    let stand_ins = players.stand_ins();
    let others = stand_ins.iter().map(|(_, key)| key.as_str());
    let others: BTreeSet<&str> = others.filter(|key| *key != DEFAULT_MOUNT).collect();
    assert_eq!(more.iter().copied().collect::<BTreeSet<_>>(), others);

    // Held: the dungeon's pieces more, all else the same.
    let stacks = |village: &Village, session| {
        let held = village.f.host.registry().inventory(SessionId(session));
        let slots = held
            .unwrap()
            .items()
            .map(|(_, _, slot)| (slot.item.prefab.clone(), slot.count));
        let mut all: BTreeMap<String, u32> = BTreeMap::new();
        slots.for_each(|(prefab, count)| *all.entry(prefab).or_default() += count);
        all
    };
    let (by_play, by_yes) = (stacks(&village, 1), stacks(&village, 2));
    let gear: Vec<_> = (by_yes.iter())
        .filter(|(prefab, count)| by_play.get(*prefab) != Some(*count))
        .collect();
    eprintln!("steps {by_hand}, owned {more:?}, gear {gear:?}");
    assert!(
        by_play
            .iter()
            .all(|(prefab, count)| by_yes.get(prefab) >= Some(count))
    );
    assert!(!gear.is_empty() && gear.iter().all(|(prefab, _)| prefab.contains("equipment/")));
}
