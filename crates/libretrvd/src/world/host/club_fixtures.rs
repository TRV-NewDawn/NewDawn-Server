//! The world host's part of club fixtures (`libretrv_world::club_fixtures`). A club's world
//! carries out each fixture request of a member standing in it, on its own thread. It is one
//! plan (the book's rules), one store transaction, then the book, the world and the clients.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, PoisonError};
use std::time::Instant;

use libretrv_content::blueprint::Blueprint;
use libretrv_content::tables::Modifier;
use libretrv_store::{AccountId, Actor, ClubId, Store, WorldId};
use libretrv_world::abilities::FIXTURE_WORN;
use libretrv_world::club_fixtures::{self as fixtures, FixtureRefusal, Request, Stamp};
use libretrv_world::club_heroes;
use libretrv_world::clubs::{LogEntry, Permission, Plan};
use libretrv_world::inventory::ContainerKind;
use libretrv_world::stats::Granted;
use libretrv_world::{Block, BlockChange, EntityId, GrantError, ObjectId, ObjectSpec, SessionId};
use tracing::{debug, info, warn};

use super::{Delivery, WorldHost, block_of};
use crate::protocol;
use crate::protocol::clubs::FixtureServices;
use crate::world::inventory::{self, ChestTransfer};
use crate::world::net_event::{self, FixtureEvent, FixtureSite, Param};
use crate::world::stamp::{self, QuarterTurn};

/// The donation box, which the Union's blueprint stands: its window is the client's, the
/// `clubvault` service's.
const DONATION_BOX: &str = "placeable/chest_club_vault_interactive";

/// The Clubit Stand of each market tier, `<this><tier from 0>_interactive` (the market's
/// blueprints).
const STAND: &str = "placeable/block/fixture/market_bonus_";

/// The Beacon of Heroes' switches, `<this><tier from 1>`: each use puts the next beam on the beacon
/// (their trigger `abilities/fixture/spotlight_vfx_cycle_0N`, 0x1F4 PrefabCycle).
const SWITCH: &str = "placeable/block/fixture/spotlight_vfxswitch_interactive_0";

/// The beams, `<this>none` and `<this><number from 01>`, and how many more each tier has.
const BEAM: &str = "placeable/block/fixture/spotlight_vfx_";
const BEAMS_A_TIER: usize = 4;

/// How far from its switch a beacon is looked for, in blocks (the trigger's s3 f2).
const BEACON_REACH: i64 = 100;

/// How far from the player a fixture may be set down, in blocks between it and the nearest cell of
/// its box. The client's own measure is 10 to where it's pointed at (`FUN_14062d980`), and no player
/// stands still while it's on its way.
const REACH: i64 = 16;

/// The fixture blueprints a request may stamp or take away, read off the world thread
/// (`crate::clubs::fixture_blueprints`), each with the prefabs of its entities the install lacks,
/// which are not placed.
#[derive(Default)]
pub(crate) struct FixtureBlueprints(HashMap<String, (Arc<Blueprint>, HashSet<String>)>);

impl FixtureBlueprints {
    /// Keeps `blueprint`, read for `name`, and the prefabs it names that the install lacks.
    pub(crate) fn insert(
        &mut self,
        name: String,
        blueprint: Arc<Blueprint>,
        missing: HashSet<String>,
    ) {
        self.0.insert(name, (blueprint, missing));
    }

    fn get(&self, name: &str) -> Option<&(Arc<Blueprint>, HashSet<String>)> {
        self.0.get(name)
    }
}

/// The blueprints `event` may stamp or take away in `club`'s world: the fixture's at its tier,
/// and for an upgrade of a placed one at the next tier too. Who only asks whether it may be placed gets
/// the answer without the wait for them: OpenTRV takes a late one for an older trvd's.
pub(crate) fn wanted_blueprints(
    club: &libretrv_world::clubs::Club,
    event: &FixtureEvent,
) -> Vec<String> {
    let owned = &club.fixtures;
    let held = match *event {
        FixtureEvent::Place {
            site: FixtureSite::Unchosen,
            ..
        } => None,
        FixtureEvent::Place { slot, .. } | FixtureEvent::LevelUp { slot } => owned.owned.get(&slot),
        FixtureEvent::Remove { kind, index } => owned.at_place(kind, index).map(|(_, held)| held),
        FixtureEvent::Pay { .. } => None,
    };
    let Some(held) = held else {
        return Vec::new();
    };
    let Some(def) = fixtures::data().get(&held.prefab) else {
        return Vec::new();
    };
    let mut tiers = vec![held.tier];
    if matches!(event, FixtureEvent::LevelUp { .. }) && held.place.is_some() && held.tier < 2 {
        tiers.push(held.tier + 1);
    }
    tiers.into_iter().map(|tier| def.blueprint(tier)).collect()
}

/// The blueprints of the fixtures that stand in `club`'s world ([`WorldHost::mend_fixtures`]).
pub(crate) fn standing_blueprints(club: &libretrv_world::clubs::Club) -> Vec<String> {
    let owned = club.fixtures.owned.values();
    let standing = owned.filter(|held| held.place.is_some());
    let blueprints =
        standing.filter_map(|held| Some(fixtures::data().get(&held.prefab)?.blueprint(held.tier)));
    blueprints.collect()
}

/// A fixture request planned: the club's plan, and the blueprints it takes away and stamps.
struct Planned {
    plan: Plan,
    unstamp: Option<Stamp>,
    stamp: Option<Stamp>,
    /// Its club log entries, posted once it is stored (`WorldHost::club_log`).
    log: Vec<LogEntry>,
}

/// Whether a blueprint of `extent` with its origin at `at` is within a player's [`REACH`].
fn near(feet: [i32; 3], at: [i32; 3], (min, max): ([i64; 3], [i64; 3])) -> bool {
    (0..3).all(|axis| {
        let (feet, at) = (i64::from(feet[axis]), i64::from(at[axis]));
        (at + min[axis] - REACH..=at + max[axis] + REACH).contains(&feet)
    })
}

/// The beam after `path` on a beacon of `tier`, from 1, and none again after the last.
fn next_beam(path: &str, tier: usize) -> String {
    let shown = path.strip_prefix(BEAM).and_then(|name| name.parse().ok());
    match (shown.unwrap_or(0) + 1) % (tier * BEAMS_A_TIER + 1) {
        0 => format!("{BEAM}none"),
        next => format!("{BEAM}{next:02}"),
    }
}

/// The blocks of `plan`, each with its data word.
fn blocks_of(plan: &stamp::StampPlan) -> Vec<(BlockChange, u32)> {
    let words = plan.words.iter().copied();
    plan.cells.iter().copied().zip(words).collect()
}

/// The turn of a fixture placed with `turns` quarter turns.
fn turn_of(turns: u8) -> QuarterTurn {
    QuarterTurn::from_degrees(u32::from(turns % 4) * 90).unwrap_or(QuarterTurn::R0)
}

impl WorldHost {
    /// `session`'s player's fixture event `event`, which came on the entity `actor`, carried out
    /// with `blueprints` and answered.
    pub(crate) fn club_fixture_event(
        &mut self,
        store: &mut Store,
        session: SessionId,
        actor: u64,
        event: FixtureEvent,
        blueprints: &FixtureBlueprints,
    ) {
        let request = self.fixture_request_of(session, event, blueprints);
        let done = match event {
            FixtureEvent::Place {
                site: FixtureSite::Unchosen,
                ..
            } => request.and_then(|request| self.may_request(session, &request)),
            _ => request
                .and_then(|request| self.fixture_request(store, session, &request, blueprints)),
        };
        if let Err(refusal) = done {
            debug!(?refusal, ?event, "a fixture request refused");
            self.count_refused(&refusal);
        }
        let code = |done: &Result<(), FixtureRefusal>| done.err().map_or(0, FixtureRefusal::code);
        let (name, params, notice) = match event {
            FixtureEvent::Place { .. } => {
                let placed = Param::Uint(u64::from(done.is_ok()));
                (net_event::STARTED_PLACEMENT, vec![placed], true)
            }
            FixtureEvent::Remove { .. } => (
                net_event::REMOVE_FIXTURE,
                vec![Param::Int(code(&done))],
                false,
            ),
            FixtureEvent::LevelUp { .. } => {
                (net_event::LEVEL_UP, vec![Param::Int(code(&done))], false)
            }
            FixtureEvent::Pay { .. } => (net_event::PAY_UPKEEP, Vec::new(), true),
        };
        let mut frame = Vec::new();
        // `PayUpkeep ()` says it was paid: a refusal is its notice alone.
        if !(matches!(event, FixtureEvent::Pay { .. }) && done.is_err()) {
            frame.push(protocol::clubs::fixture_answer(actor, name, &params));
        }
        if let (Err(refusal), true) = (done, notice) {
            let with = self.placement_about(session, event, refusal);
            frame.push(protocol::clubs::club_notice(refusal.key(), &with));
        }
        self.deliver_frame(session, frame, Delivery::Reliable);
    }

    /// What the words of `refusal` of the placement `event` name: the type whose places are all taken,
    /// or the fixture that somebody else has placed.
    fn placement_about(
        &self,
        session: SessionId,
        event: FixtureEvent,
        refusal: FixtureRefusal,
    ) -> Vec<String> {
        let FixtureEvent::Place { kind, slot, .. } = event else {
            return Vec::new();
        };
        let about = match refusal {
            FixtureRefusal::NoOpenSlot => {
                (fixtures::kind::TITLES.get(usize::from(kind))).map(|title| (*title).to_owned())
            }
            FixtureRefusal::AlreadyPlaced => {
                let club = self.club_world_of(session).map(|(_, _, club)| club);
                club.ok()
                    .zip(self.club_book().ok())
                    .and_then(|(club, book)| {
                        let book = book.read().unwrap_or_else(PoisonError::into_inner);
                        let owned = book.club(club)?.fixtures.owned.get(&slot)?;
                        Some(fixtures::data().get(&owned.prefab)?.name_key())
                    })
            }
            _ => None,
        };
        about.into_iter().collect()
    }

    /// Whether `session`'s player may make `request` as things are, the site aside.
    fn may_request(&self, session: SessionId, request: &Request) -> Result<(), FixtureRefusal> {
        let (account, _, club) = self.club_world_of(session)?;
        self.fixture_plan(club, account, request).map(|_| ())
    }

    /// The request `event` of `session`'s player: a placement's blueprint origin where the player
    /// chose it, or in front of it, looking at it.
    fn fixture_request_of(
        &self,
        session: SessionId,
        event: FixtureEvent,
        blueprints: &FixtureBlueprints,
    ) -> Result<Request, FixtureRefusal> {
        Ok(match event {
            FixtureEvent::Place {
                kind,
                index,
                slot,
                site,
            } => {
                let (_, world, club) = self.club_world_of(session)?;
                let placed = |at, turns| Request::Place {
                    kind,
                    index,
                    slot,
                    at,
                    turns,
                };
                if site == FixtureSite::Unchosen {
                    return Ok(placed([0; 3], 0));
                }
                let wanted = {
                    let book = self.club_book()?;
                    let book = book.read().unwrap_or_else(PoisonError::into_inner);
                    let found = book.club(club).ok_or(FixtureRefusal::InternalError)?;
                    wanted_blueprints(found, &event)
                };
                let name = wanted.first().ok_or(FixtureRefusal::NoFixtureInThatSlot)?;
                let (blueprint, _) = blueprints.get(name).ok_or(FixtureRefusal::InternalError)?;
                let instance = self
                    .registry
                    .instance(world)
                    .ok_or(FixtureRefusal::InternalError)?;
                let view = instance
                    .player(session)
                    .ok_or(FixtureRefusal::InternalError)?;
                let feet = block_of(view.position);
                let facing = QuarterTurn::of_yaw(view.rotation.yaw);
                let (site, turns) = match site {
                    FixtureSite::At(at, turns) => (Some(at), turns),
                    _ => (None, (facing.quarters() + 2) % 4),
                };
                let extent = stamp::turned_extent(blueprint, turn_of(turns))
                    .ok_or(FixtureRefusal::InternalError)?;
                let at = match site {
                    Some(at) => Some(at).filter(|at| near(feet, *at, extent)),
                    None => stamp::front_origin(feet, facing, extent),
                };
                placed(at.ok_or(FixtureRefusal::BadSite)?, turns)
            }
            FixtureEvent::Remove { kind, index } => Request::Remove { kind, index },
            FixtureEvent::LevelUp { slot } => Request::LevelUp { slot },
            FixtureEvent::Pay { kind, index } => Request::Pay { kind, index },
        })
    }

    /// A fixture merchant's offer `at` of `prefab` bought by `session`'s player, its entity `own`,
    /// answered `OnPurchaseCompleted` (`merchants`).
    pub(super) fn purchase_fixture(
        &mut self,
        store: &mut Store,
        session: SessionId,
        (own, at): (u64, u64),
        prefab: &str,
    ) {
        let request = Request::Buy {
            prefab: prefab.to_owned(),
        };
        let done = self.fixture_request(store, session, &request, &FixtureBlueprints::default());
        let mut frame = vec![protocol::purchase_completed(own, at, done.is_ok())];
        if let Err(refusal) = done {
            debug!(?refusal, prefab, "a fixture purchase refused");
            self.count_refused(&refusal);
            frame.push(protocol::clubs::club_notice(refusal.key(), &[]));
        }
        self.deliver_frame(session, frame, Delivery::Reliable);
    }

    /// `session`'s player's `GiveTo` of `count` of its slot `at` of `from` into its club's vault,
    /// shown by the world service `vault`: Clubits only, under the vault's cap.
    pub(crate) fn club_donate(
        &mut self,
        store: &mut Store,
        session: SessionId,
        vault: EntityId,
        (from, at, count): (ContainerKind, usize, u32),
    ) {
        if let Err(refusal) = self.donate(store, session, Some(vault), (from, at, count)) {
            debug!(?refusal, "a donation refused");
            self.fixture_notice(session, refusal);
        }
    }

    /// The Clubits in the vault of the club whose world `session`'s player is in.
    fn vault_of(&self, session: SessionId) -> i64 {
        let club = self.club_world_of(session).map(|(_, _, club)| club);
        let (Ok(club), Ok(book)) = (club, self.club_book()) else {
            return 0;
        };
        let book = book.read().unwrap_or_else(PoisonError::into_inner);
        (book.club(club)).map_or(0, |found| found.fixtures.clubits)
    }

    /// Counts `refusal` and tells `session`'s client why, of a full vault how much it holds.
    fn fixture_notice(&mut self, session: SessionId, refusal: FixtureRefusal) {
        self.count_refused(&refusal);
        let full = (refusal == FixtureRefusal::VaultFull).then(|| {
            let (_, _, club) = self.club_world_of(session).ok()?;
            let book = self.club_book().ok()?;
            let book = book.read().unwrap_or_else(PoisonError::into_inner);
            book.club(club)?.fixtures.cap()
        });
        let with: Vec<String> = full.flatten().iter().map(i64::to_string).collect();
        let notice = protocol::clubs::club_notice(refusal.key(), &with);
        self.deliver_frame(session, vec![notice], Delivery::Reliable);
    }

    /// `session`'s player's chest transfer event on its 0x82A ([`ChestTransfer`]). A check is
    /// answered whether it may give to the vault of the club whose world it stands in (a member
    /// above Initiate, [`fixtures::donates`]). A gift into the `ClubVault` gets its donation's
    /// Result, code 0 when given, 1 when refused. The client shows its own line for either.
    pub(crate) fn club_chest_transfer(
        &mut self,
        store: &mut Store,
        session: SessionId,
        asked: ChestTransfer,
    ) {
        let Some(own) = self.members.get(&session).map(|member| member.entity.0) else {
            return;
        };
        let (name, params) = match asked {
            ChestTransfer::Check { request } => {
                let member = self.club_world_of(session).is_ok_and(|(account, _, club)| {
                    self.club_book().is_ok_and(|book| {
                        let book = book.read().unwrap_or_else(PoisonError::into_inner);
                        fixtures::donates(&book, club, account)
                    })
                });
                let answer = vec![Param::Int64(request), Param::Uint(u64::from(member))];
                (inventory::ON_CHEST_DEPOSIT_RESPONSE, answer)
            }
            ChestTransfer::Give {
                request,
                from: (from, at),
                count,
                into,
            } => {
                let given = if into == inventory::CLUB_VAULT_NAME {
                    self.donate(store, session, None, (from, at, count))
                } else {
                    Err(FixtureRefusal::InternalError)
                };
                let (code, text) = match given {
                    Ok(()) => (0, Vec::new()),
                    Err(refusal) => {
                        debug!(?refusal, "a donation refused");
                        self.count_refused(&refusal);
                        (1, refusal.key().as_bytes().to_vec())
                    }
                };
                let result = Param::Result {
                    code,
                    text: libretrv_codec::Secret::new(text),
                };
                let answer = vec![Param::Int64(request), result];
                (inventory::ON_TRANSFER_ITEM_RESPONSE, answer)
            }
        };
        let index = inventory::CHEST_TRANSFER_INDEX;
        let answer = protocol::net_event_message(own, name, &params, index);
        self.deliver_frame(session, vec![answer], Delivery::Reliable);
    }

    /// Gives `count` of the Clubits in slot `at` of `from` into the club's vault, shown by the
    /// world service `vault` when the request names it.
    fn donate(
        &mut self,
        store: &mut Store,
        session: SessionId,
        vault: Option<EntityId>,
        (from, at, count): (ContainerKind, usize, u32),
    ) -> Result<(), FixtureRefusal> {
        let (account, world, club) = self.club_world_of(session)?;
        let instance = self
            .registry
            .instance(world)
            .ok_or(FixtureRefusal::InternalError)?;
        let [shown, ..] = instance
            .club_world_services()
            .ok_or(FixtureRefusal::InternalError)?;
        let held = (self.registry.inventory(session))
            .and_then(|inventory| inventory.container(from)?.get(at))
            .filter(|slot| slot.item.prefab == fixtures::CLUBIT && slot.count >= count);
        if vault.is_some_and(|vault| vault != shown) || held.is_none() || count == 0 {
            return Err(FixtureRefusal::InternalError);
        }
        let request = Request::Donate {
            clubits: i64::from(count),
        };
        let Planned { plan, log, .. } = self.fixture_plan(club, account, &request)?;
        let changes = plan.changes.clone();
        let starter = self.entry.starter_items();
        let commit = |store: &mut Store, filled: &[_], emptied: &[_]| {
            let by = Some(account);
            let written =
                (store.clubs()).write_with_items(Actor::server(), by, &changes, (filled, emptied));
            written.map_err(|error| GrantError::World(error.into()))
        };
        let taken =
            (self.registry).take_items_with(store, account, (from, at, count), &starter, commit);
        let (held, ()) = taken.map_err(|error| {
            warn!(%error, "a donation could not be stored; nothing changed");
            FixtureRefusal::InternalError
        })?;
        self.route(held.events, None);
        info!(account = %account, %club, clubits = count, "Clubits donated to a club's vault");
        self.fixtures_applied(club, world, &plan);
        self.club_log(club, log);
        Ok(())
    }

    /// Whether `subject` is a club fixture's object `session`'s player uses: the
    /// donation box stands, its window the client's; the Clubit Stand pays the vault, refused it is
    /// cancelled and its notice shown.
    pub(super) fn club_fixture_interaction(
        &mut self,
        store: &mut Store,
        session: SessionId,
        subject: i64,
    ) -> Option<Result<(), FixtureRefusal>> {
        let world = self.registry.world_of(session)?;
        let instance = self.registry.instance(world)?;
        instance.club()?;
        let named = u64::try_from(subject).ok().map(EntityId);
        let object = instance
            .objects()
            .find(|object| object.entity.is_some() && object.entity == named)?;
        let (path, cell) = (object.path.to_ascii_lowercase(), object.cell);
        if path == DONATION_BOX {
            return Some(Ok(()));
        }
        let switch = path.strip_prefix(SWITCH).and_then(|tier| tier.parse().ok());
        if let Some(tier) = switch {
            let turned = self.turn_beacon(store, session, tier, cell);
            if let Err(refusal) = turned {
                debug!(?refusal, "a beacon's switch refused");
                self.fixture_notice(session, refusal);
            }
            return Some(turned);
        }
        if !(path.starts_with(STAND) && path.ends_with("_interactive")) {
            return None;
        }
        let held = self.vault_of(session);
        let paid = self.fixture_request(
            store,
            session,
            &Request::Stand,
            &FixtureBlueprints::default(),
        );
        match paid {
            // The player is told how many came (`FUN_14023f9a0`).
            Ok(()) => {
                let came = self.vault_of(session) - held;
                let key = "$ClubVault_Added_Message";
                let notice = protocol::clubs::club_notice(key, &[came.to_string()]);
                self.deliver_frame(session, vec![notice], Delivery::Reliable);
            }
            Err(refusal) => {
                debug!(?refusal, "a Clubit Stand's use refused");
                self.fixture_notice(session, refusal);
            }
        }
        Some(paid)
    }

    /// `session`'s player uses a beacon's switch of `tier` at `cell`: its beam gives way to the next.
    fn turn_beacon(
        &mut self,
        store: &mut Store,
        session: SessionId,
        tier: usize,
        cell: libretrv_world::BlockPos,
    ) -> Result<(), FixtureRefusal> {
        let (account, world, club) = self.club_world_of(session)?;
        let may = {
            let book = self.club_book()?;
            let book = book.read().unwrap_or_else(PoisonError::into_inner);
            let standing = book.standing(club, account);
            standing.is_some_and(|standing| standing.has(Permission::FixtureInteract))
        };
        if !may {
            return Err(FixtureRefusal::InsufficientPrivilege);
        }
        let away = |at: libretrv_world::BlockPos| {
            let (at, from) = (at.to_i64(), cell.to_i64());
            (0..3)
                .map(|axis| (at[axis] - from[axis]).pow(2))
                .sum::<i64>()
        };
        let instance = (self.registry.instance(world)).ok_or(FixtureRefusal::InternalError)?;
        let beams = instance.objects().filter(|object| {
            object.path.starts_with(BEAM) && away(object.cell) <= BEACON_REACH.pow(2)
        });
        let beam = (beams.min_by_key(|object| away(object.cell)).cloned())
            .ok_or(FixtureRefusal::NoFixtureInThatSlot)?;
        let next = ObjectSpec {
            path: next_beam(&beam.path, tier),
            cell: beam.cell,
            rotation: beam.rotation,
            tilt: beam.tilt,
        };
        let (server, note) = (Actor::server(), Some("a beacon's beam"));
        let gone = (self.registry).admin_remove_objects(store, server, world, &[beam.id], note);
        let gone = gone.map_err(|error| {
            warn!(%error, "a beacon's beam could not be taken away");
            FixtureRefusal::InternalError
        })?;
        self.route(gone.events, None);
        let specs = [next];
        match (self.registry).admin_place_objects(store, server, world, &specs, None, note) {
            Ok(placed) => {
                self.route(placed.events, None);
                Ok(())
            }
            Err(error) => {
                warn!(%error, "a beacon's beam could not be shown");
                Err(FixtureRefusal::InternalError)
            }
        }
    }

    /// The account, world and club of `session`'s player standing in a club's world.
    fn club_world_of(
        &self,
        session: SessionId,
    ) -> Result<(AccountId, WorldId, ClubId), FixtureRefusal> {
        let account = self.members.get(&session).map(|member| member.account);
        let world = self.registry.world_of(session);
        let club = world.and_then(|world| self.registry.instance(world)?.club());
        match (account, world, club) {
            (Some(account), Some(world), Some(club)) => Ok((account, world, club)),
            _ => Err(FixtureRefusal::InternalError),
        }
    }

    fn club_book(&self) -> Result<libretrv_world::clubs::SharedClubs, FixtureRefusal> {
        self.clubs.clone().ok_or(FixtureRefusal::InternalError)
    }

    /// The book's plan of `request` of `account` in `club` now, as a club [`Plan`].
    fn fixture_plan(
        &self,
        club: ClubId,
        account: AccountId,
        request: &Request,
    ) -> Result<Planned, FixtureRefusal> {
        let book = self.club_book()?;
        let now = self.registry.wall_ms(Instant::now());
        let book = book.read().unwrap_or_else(PoisonError::into_inner);
        let planned = fixtures::plan(&book, club, account, request, now)?;
        let plan = Plan {
            by: Some(account),
            at: now.div_euclid(1000),
            changes: planned.changes,
            touched: [club].into(),
            ..Plan::default()
        };
        Ok(Planned {
            plan,
            unstamp: planned.unstamp,
            stamp: planned.stamp,
            log: planned.log,
        })
    }

    /// Whether `request` places, takes up or upgrades `club`'s Rally of Heroes (part F's Rally).
    fn moves_the_rally(&self, club: ClubId, request: &Request) -> bool {
        let Some(book) = &self.clubs else {
            return false;
        };
        let book = book.read().unwrap_or_else(PoisonError::into_inner);
        let Some(fixtures) = book.club(club).map(|found| &found.fixtures) else {
            return false;
        };
        let owned = match request {
            Request::Place { slot, .. } | Request::LevelUp { slot } => fixtures.owned.get(slot),
            Request::Remove { kind, index } => {
                fixtures.at_place(*kind, *index).map(|(_, owned)| owned)
            }
            _ => None,
        };
        owned.is_some_and(|owned| owned.prefab.eq_ignore_ascii_case(club_heroes::RALLY))
    }

    /// Carries out `request` of `session`'s player in its club's world: the plan,
    /// the store, the book, then the blueprints and the clients.
    fn fixture_request(
        &mut self,
        store: &mut Store,
        session: SessionId,
        request: &Request,
        blueprints: &FixtureBlueprints,
    ) -> Result<(), FixtureRefusal> {
        let (account, world, club) = self.club_world_of(session)?;
        let rally = self.moves_the_rally(club, request);
        let taken_up = matches!(request, Request::Remove { .. } | Request::LevelUp { .. });
        if rally && taken_up && self.registry.rally_has_heroes(world) {
            return Err(FixtureRefusal::HasAdventureNpc);
        }
        let Planned {
            plan,
            unstamp,
            stamp,
            log,
        } = self.fixture_plan(club, account, request)?;
        let loaded = |stamp: &Option<Stamp>| {
            stamp
                .as_ref()
                .is_none_or(|stamp| blueprints.get(&stamp.blueprint).is_some())
        };
        if !loaded(&unstamp) || !loaded(&stamp) {
            warn!("a fixture's blueprint was not read; the request is refused");
            return Err(FixtureRefusal::InternalError);
        }
        if let Some(stamped) = &stamp {
            let cells = |stamp: &Stamp| {
                let (blueprint, _) = blueprints.get(&stamp.blueprint)?;
                stamp::taken_cells(blueprint, stamp.at, turn_of(stamp.turns))
            };
            let gone: HashSet<_> = unstamp.iter().filter_map(cells).flatten().collect();
            let mut new = cells(stamped).ok_or(FixtureRefusal::BadSite)?;
            new.retain(|cell| !gone.contains(cell));
            if !(self.registry).fixture_fits(session, &new, unstamp.is_some()) {
                return Err(FixtureRefusal::BadSite);
            }
        }
        if let Err(error) = store
            .clubs()
            .write(Actor::server(), Some(account), &plan.changes)
        {
            warn!(%error, "a fixture request could not be stored; nothing changed");
            return Err(FixtureRefusal::InternalError);
        }
        info!(account = %account, %club, ?request, "a club fixture request done");
        if rally && unstamp.is_some() {
            // Its points stand where the next tier has walls.
            let cleared = self.registry.clear_rally(world);
            self.route(cleared, None);
        }
        if let Some(gone) = &unstamp {
            self.unstamp_fixture(store, world, gone, blueprints);
        }
        if let Some(stamped) = &stamp {
            self.stamp_fixture(store, world, stamped, blueprints);
        }
        self.fixtures_applied(club, world, &plan);
        self.club_log(club, log);
        // The Rally's points and heroes stand where its fixture now does (part F).
        if rally
            && (stamp.is_some() || unstamp.is_some())
            && let Some(change) = self.registry.move_rally(world)
        {
            self.rally_changed(change);
        }
        Ok(())
    }

    /// `plan` of `club` is stored: the book takes it, the world's players are shown the
    /// services, this host's members their buffs, and `crate::clubs` the club.
    fn fixtures_applied(&mut self, club: ClubId, world: WorldId, plan: &Plan) {
        if let Some(book) = &self.clubs {
            book.write()
                .unwrap_or_else(PoisonError::into_inner)
                .apply(plan);
        }
        self.show_club_fixtures(world);
        self.give_club_buffs();
        if let Some(news) = &self.club_news
            && news.send(club).is_err()
        {
            debug!("the club service is gone; the club's members are not told");
        }
    }

    /// Stamps a fixture's blueprint: its blocks and its objects, the server's (`!stamp`'s path).
    fn stamp_fixture(
        &mut self,
        store: &mut Store,
        world: WorldId,
        stamped: &Stamp,
        blueprints: &FixtureBlueprints,
    ) {
        let Some(plan) = self.fixture_stamp_plan(stamped, blueprints) else {
            return;
        };
        let note = format!("club fixture {} at {:?}", stamped.blueprint, stamped.at);
        let server = Actor::server();
        let blocks = blocks_of(&plan);
        debug!(
            plan.stand_ins,
            plan.unmapped, stamped.blueprint, "a club's fixture stamped"
        );
        match self.registry.stamp_fixture(store, world, &blocks, &note) {
            Ok(outcome) => {
                for cell in &outcome.previous {
                    self.registry.forget_wear(world, cell.pos);
                }
                self.route(outcome.events, None);
            }
            Err(error) => return warn!(%error, "a fixture's blocks could not be stamped"),
        }
        if plan.objects.is_empty() {
            return;
        }
        let placed = (self.registry).admin_place_objects(
            store,
            server,
            world,
            &plan.objects,
            None,
            Some(&note),
        );
        match placed {
            Ok(placed) => {
                self.route(placed.events, None);
            }
            Err(error) => warn!(%error, "a fixture's objects could not be placed; its blocks stay"),
        }
    }

    /// Takes a placed fixture's blueprint away: its cells cleared, its objects removed.
    fn unstamp_fixture(
        &mut self,
        store: &mut Store,
        world: WorldId,
        gone: &Stamp,
        blueprints: &FixtureBlueprints,
    ) {
        let Some(plan) = self.fixture_stamp_plan(gone, blueprints) else {
            return;
        };
        let note = format!("club fixture {} taken up at {:?}", gone.blueprint, gone.at);
        let server = Actor::server();
        let objects: Vec<ObjectId> =
            self.registry
                .instance(world)
                .map_or_else(Vec::new, |instance| {
                    (plan.objects.iter())
                        .filter_map(|spec| {
                            // The beacon's beam is another than at first once it was switched.
                            let beam = |path: &str| path.starts_with(BEAM);
                            instance.object_at(spec.cell).filter(|object| {
                                object.path == spec.path || beam(&spec.path) && beam(&object.path)
                            })
                        })
                        .map(|object| object.id)
                        .collect()
                });
        if !objects.is_empty() {
            match (self.registry).admin_remove_objects(store, server, world, &objects, Some(&note))
            {
                Ok(removed) => {
                    self.route(removed.events, None);
                }
                Err(error) => warn!(%error, "a fixture's objects could not be removed"),
            }
        }
        let cleared: Vec<BlockChange> = (plan.cells.iter())
            .map(|cell| BlockChange {
                pos: cell.pos,
                block: Block::Air,
            })
            .collect();
        match self
            .registry
            .admin_stamp(store, server, world, &cleared, Some(&note))
        {
            Ok(outcome) => {
                for cell in &outcome.previous {
                    self.registry.forget_wear(world, cell.pos);
                }
                self.route(outcome.events, None);
            }
            Err(error) => warn!(%error, "a fixture's blocks could not be cleared"),
        }
    }

    /// Gives the blocks of the fixtures of `club` that stand in `world`, just loaded, their own
    /// colours and keeps them from everybody's tools, where they were placed before fixtures had that.
    pub(crate) fn mend_fixtures(
        &mut self,
        club: ClubId,
        world: WorldId,
        blueprints: &FixtureBlueprints,
    ) {
        let standing: Vec<Stamp> = {
            let Ok(book) = self.club_book() else {
                return;
            };
            let book = book.read().unwrap_or_else(PoisonError::into_inner);
            let owned = book.club(club).into_iter();
            let owned = owned.flat_map(|found| found.fixtures.owned.values());
            owned
                .filter_map(|held| {
                    let (place, def) = (held.place?, fixtures::data().get(&held.prefab)?);
                    Some(Stamp {
                        blueprint: def.blueprint(held.tier),
                        at: place.at,
                        turns: place.turns,
                    })
                })
                .collect()
        };
        for stamped in standing {
            if let Some(plan) = self.fixture_stamp_plan(&stamped, blueprints) {
                let blocks = blocks_of(&plan);
                let mended = self.registry.mend_fixture(world, &blocks);
                if mended > 0 {
                    info!(%club, blueprint = stamped.blueprint, mended, "a club's fixture made as its blueprint has it");
                }
            }
        }
    }

    /// The blocks and objects of `stamped`'s blueprint at its origin and turns, the objects the
    /// install lacks left out.
    fn fixture_stamp_plan(
        &self,
        stamped: &Stamp,
        blueprints: &FixtureBlueprints,
    ) -> Option<stamp::StampPlan> {
        let (blueprint, missing) = blueprints.get(&stamped.blueprint)?;
        let blocks = &self.registry.content().blocks;
        match stamp::plan_stamp(blueprint, stamped.at, turn_of(stamped.turns), blocks) {
            Ok(mut plan) => {
                // The Rally's Hero Rally Points are part F's own server objects
                // (`Registry::move_rally`).
                plan.objects.retain(|object| {
                    !missing.contains(&object.path) && club_heroes::point_of(&object.path).is_none()
                });
                Some(plan)
            }
            Err(error) => {
                warn!(
                    ?error,
                    blueprint = stamped.blueprint,
                    "a fixture's blueprint cannot be stamped"
                );
                None
            }
        }
    }

    /// Sends the players of `world`, a club's, its `clubvault`, `clubfixtures` and
    /// `fixtureservice` as its club holds them now.
    pub(crate) fn show_club_fixtures(&mut self, world: WorldId) {
        let updates = {
            let Some(instance) = self.registry.instance(world) else {
                return;
            };
            let (Some(club), Some([vault, held, places, _])) =
                (instance.club(), instance.club_world_services())
            else {
                return;
            };
            if self.chest_service().is_none() {
                // The services were left out of the entry (`WorldHost::club_services`).
                return;
            }
            let Some(book) = &self.clubs else {
                return;
            };
            let book = book.read().unwrap_or_else(PoisonError::into_inner);
            let Some(found) = book.club(club) else {
                return;
            };
            let services = FixtureServices {
                ids: [vault.0, held.0, places.0],
                fixtures: &found.fixtures,
                level: fixtures::club_level(found),
            };
            let now = self.registry.wall_ms(Instant::now());
            let mut next_id = || self.registry.next_entity_id().0;
            services.updates(now, &mut next_id, &self.registry.content().items)
        };
        let updates = match updates {
            Ok(updates) => updates,
            Err(error) => return warn!(%error, "a club's fixture services could not be built"),
        };
        let sessions: Vec<SessionId> = (self.members.keys().copied())
            .filter(|session| self.registry.world_of(*session) == Some(world))
            .collect();
        for session in sessions {
            self.deliver_frame(session, updates.clone(), Delivery::Reliable);
        }
    }

    /// The fixture buffs `account`'s primary club gives its player in `world` now
    /// ([`fixtures::buffs_of`]); none without a club book.
    pub(super) fn club_buffs_for(&self, account: AccountId, world: WorldId) -> Vec<Modifier> {
        let Some(book) = &self.clubs else {
            return Vec::new();
        };
        let pvp = self.registry.pvp_state(world);
        let now = self.registry.wall_ms(Instant::now());
        let book = book.read().unwrap_or_else(PoisonError::into_inner);
        fixtures::buffs_of(&book, account, pvp, now)
    }

    /// The fixture effects beyond buffs `account` wears in `world` now
    /// ([`fixtures::effects_of`]).
    pub(super) fn club_worn_for(&self, account: AccountId, world: WorldId) -> Vec<String> {
        let Some(book) = &self.clubs else {
            return Vec::new();
        };
        let pvp = self.registry.pvp_state(world);
        let now = self.registry.wall_ms(Instant::now());
        let book = book.read().unwrap_or_else(PoisonError::into_inner);
        fixtures::effects_of(&book, account, pvp, now)
    }

    /// What `session`'s player wears of its club's fixtures ([`WorldHost::club_worn_for`], as
    /// last given), each under [`FIXTURE_WORN`].
    pub(super) fn fixture_worn(&self, session: SessionId) -> Vec<(u64, String)> {
        let worn = self
            .members
            .get(&session)
            .map(|member| member.club_worn.iter());
        let worn = worn.into_iter().flatten();
        worn.map(|path| (FIXTURE_WORN, path.clone())).collect()
    }

    /// Gives each player of this host the fixture buffs it is due now, where they changed
    /// ([`Granted::ClubFixtures`]), told to its world as a restat, and puts on or ends the fixture
    /// effects beyond buffs where those changed ([`WorldHost::fixture_worn`]).
    pub(crate) fn give_club_buffs(&mut self) {
        let sessions: Vec<(SessionId, AccountId)> = (self.members.iter())
            .map(|(session, member)| (*session, member.account))
            .collect();
        for (session, account) in sessions {
            let Some(world) = self.registry.world_of(session) else {
                continue;
            };
            let due = self.club_buffs_for(account, world);
            let worn = self.club_worn_for(account, world);
            let Some(member) = self.members.get_mut(&session) else {
                continue;
            };
            if member.club_worn != worn {
                member.club_worn = worn;
                self.rewear(session);
            }
            let Some(member) = self.members.get_mut(&session) else {
                continue;
            };
            if member.club_buffs == due {
                continue;
            }
            member.club_buffs.clone_from(&due);
            match self
                .registry
                .set_granted(session, Granted::ClubFixtures, due)
            {
                Ok(events) => {
                    self.route(events, None);
                }
                Err(error) => debug!(session = %session, %error, "no fixture buffs to set"),
            }
        }
    }

    /// At the end of each game day, when the Clubit Stands pay again, and on Mondays of the rent
    /// period, every player of this host is given the buffs it is due and every club's world served
    /// here its services.
    pub(super) fn follow_fixture_periods(&mut self, now: Instant) {
        let wall = self.registry.wall_ms(now);
        match self.fixture_day_end {
            Some(end) if wall < end => return,
            Some(_) => {}
            None => return self.fixture_day_end = Some(fixtures::day_end(wall)),
        }
        self.fixture_day_end = Some(fixtures::day_end(wall));
        self.give_club_buffs();
        let worlds: Vec<WorldId> = (self.registry.instances())
            .filter(|instance| instance.club().is_some())
            .map(libretrv_world::Instance::id)
            .collect();
        for world in worlds {
            self.show_club_fixtures(world);
        }
    }

    /// `club`'s fixtures changed elsewhere (`crate::clubs`: an auto-pay): its world's players, if
    /// it is served here, are shown its services, and this host's players their buffs.
    pub(crate) fn club_fixtures_changed(&mut self, club: ClubId) {
        let world = (self.registry.instances())
            .find(|instance| instance.club() == Some(club))
            .map(libretrv_world::Instance::id);
        if let Some(world) = world {
            self.show_club_fixtures(world);
        }
        self.give_club_buffs();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beacon_shows_its_beams_in_turn() {
        let mut path = format!("{BEAM}none");
        let mut shown = Vec::new();
        for _ in 0..6 {
            path = next_beam(&path, 1);
            shown.push(path.trim_start_matches(BEAM).to_owned());
        }
        assert_eq!(shown, ["01", "02", "03", "04", "none", "01"]);
        assert_eq!(next_beam(&format!("{BEAM}04"), 3), format!("{BEAM}05"));
    }
}
