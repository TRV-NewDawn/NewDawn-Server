//! Club worlds built by rank: a member builds by its
//! rank's permissions and the zone's mask, a vault club's world takes no edit, the destroyers act
//! only in club worlds and the harvester everywhere but there.

use std::sync::RwLock;

use libretrv_content::tables::{BlockConverter, MeleeShape};
use libretrv_entity::{ComponentView, Val};
use libretrv_store::{ClubId, MemberRow, NewClub};
use libretrv_world::attack::converter_tool;
use libretrv_world::club_world::ClubTemplate;
use libretrv_world::clubs::{Book, ClubRefusal, ClubType, Command, Permission, Rank, zone_masks};
use libretrv_world::{EditRejection, RejectReason, WorldError};

use super::*;

/// The players of [`clubs_fixture`]: the Master, a builder of rank 4 (Captain, the lowest
/// official default holding Modify) and one of rank 5 (Enforcer, the lowest holding
/// ZoneRestrictHigh and Bomb) of both clubs.
pub(super) const MASTER: u64 = 1;
pub(super) const MEMBER: u64 = 2;
pub(super) const CAPTAIN: u64 = 3;
/// A visitor's session: its account holds no place in either club.
const VISITOR: u64 = 4;

/// A host with a club and a vault club of three accounts, the Master and ranks 4 and 5 (sessions
/// [`MASTER`], [`MEMBER`] and [`CAPTAIN`]). Its book is shared and both worlds served. Returns
/// the club, its world and the vault club's world.
fn clubs_fixture() -> (Fixture, [AccountId; 3], ClubId, WorldId, WorldId) {
    clubs_fixture_over(tables::placeholder())
}

/// [`clubs_fixture`] over `content`.
pub(super) fn clubs_fixture_over(
    content: Arc<libretrv_world::WorldContent>,
) -> (Fixture, [AccountId; 3], ClubId, WorldId, WorldId) {
    clubs_fixture_of(content, 1)
}

/// [`clubs_fixture_over`], the clubs' worlds of the template `template`.
fn clubs_fixture_of(
    content: Arc<libretrv_world::WorldContent>,
    template: u32,
) -> (Fixture, [AccountId; 3], ClubId, WorldId, WorldId) {
    clubs_fixture_in(content, template, HubEntry::synthetic(None).unwrap())
}

/// [`clubs_fixture_of`] over the hub entry `entry`.
fn clubs_fixture_in(
    content: Arc<libretrv_world::WorldContent>,
    template: u32,
    entry: HubEntry,
) -> (Fixture, [AccountId; 3], ClubId, WorldId, WorldId) {
    // The hub's community chest service, which a club's world's chest services are built on.
    let entry = Arc::new(entry.with_service(35, "gmworldinventory"));
    let mut f = Fixture::start_with_content(None, entry, None, FIRST_ID, content);
    let accounts = ["Zqmaster", "Zqmember", "Zqcaptain"].map(|name| f.account(name));
    let made = [(0, "Zq Crew"), (1, "Zq Vault")].map(|(kind, name)| {
        let new = NewClub {
            name: name.to_owned(),
            kind,
            creator: accounts[0],
            primary: kind == 0,
            position: i64::from(kind),
            joined_at: 1_000,
            template,
        };
        let club = f.store.clubs().create(Actor::server(), &new).unwrap().club;
        let members = [(accounts[1], 4), (accounts[2], 5)].map(|(account, rank)| {
            libretrv_store::ClubChange::Member(MemberRow {
                club: club.id,
                account,
                name: None,
                rank,
                joined_at: 1_000,
                join_chat: true,
                position: i64::from(kind),
                primary: kind == 0,
                power_rank: 0,
                last_online: None,
            })
        });
        let server = Actor::server();
        f.store.clubs().write(server, None, &members).unwrap();
        (club.id, club.world)
    });
    let data = f.host.registry().content().data.clubs().clone();
    let book = Book::load(&mut f.store, data).unwrap();
    f.host.set_clubs(Arc::new(RwLock::new(book)));
    for (club, _) in made {
        f.host.serve_club_world(&mut f.store, club).unwrap();
    }
    let [(club, world), (_, vault)] = made;
    (f, accounts, club, world, vault)
}

/// `account`'s player of `session` joins `world`, as [`Fixture::join`] the hub; what it is sent.
/// The club log entries posted to the club service so far (`WorldHost::club_log`), each its type,
/// actor and count, by club.
pub(super) fn logs_posted(
    posted: &mut tokio::sync::mpsc::UnboundedReceiver<crate::clubs::ClubPost>,
) -> Vec<(ClubId, u8, i64, i64)> {
    let mut logged = Vec::new();
    while let Ok(post) = posted.try_recv() {
        if let crate::clubs::ClubPost::Log { club, entries } = post {
            let entries = entries.into_iter();
            logged.extend(entries.map(|entry| (club, entry.kind, entry.actor, entry.count)));
        }
    }
    logged
}

pub(super) fn join_in(
    f: &mut Fixture,
    world: WorldId,
    session: u64,
    account: AccountId,
) -> OutboxReader {
    join_told(f, world, session, account).0
}

/// [`join_in`], with what the join itself answers (the game connection's to send).
fn join_told(
    f: &mut Fixture,
    world: WorldId,
    session: u64,
    account: AccountId,
) -> (OutboxReader, Vec<RawMessage>) {
    let (outbox, reader) = outbox();
    let (map, map_reader) = map_outbox();
    f.maps.insert(session, map_reader);
    let entity = 40 + session;
    let join = Join {
        world,
        session: SessionId(session),
        account,
        entity: EntityId(entity),
        outbox,
        map: Some(map),
        seat: Seat::Client,
        embedded: (1..=f.host.entry.embedded_entities() as u64)
            .map(|n| entity * 1000 + n)
            .collect(),
        shown_name: None,
        clock: None,
        started: None,
        revamps: Vec::new(),
    };
    let told = f.host.join(&mut f.store, join).unwrap();
    f.host.client_loaded(&mut f.store, SessionId(session));
    (reader, told)
}

/// The cell `dx` blocks east of `world`'s spawn, on its ground, and the cell under it.
pub(super) fn beside_spawn(f: &Fixture, world: WorldId, dx: i32) -> (BlockPos, BlockPos) {
    let spawn = f.host.registry().instance(world).unwrap().spawn();
    let [x, y, z] = [spawn.x, spawn.y, spawn.z].map(|v| v.floor() as i32);
    (BlockPos::new(x + dx, y, z), BlockPos::new(x + dx, y - 1, z))
}

/// `session`'s placement of a block at `pos`: `Ok`, or why it was refused.
fn place(f: &mut Fixture, session: u64, pos: BlockPos) -> Result<(), RejectReason> {
    let content = Arc::clone(f.host.registry().content());
    let block = Block::Palette(content.blocks.ids_of_path(tables::PLACEHOLDER_BLOCKS[3])[0]);
    match f.host.edit_block(SessionId(session), pos, block) {
        Ok(_) => Ok(()),
        Err(WorldError::EditRejected(EditRejection { reason, .. })) => Err(reason),
        Err(other) => panic!("not an edit's refusal: {other}"),
    }
}

/// `actor`'s club request, as the club service makes it: the book's plan, the store, the book.
pub(super) fn ask(f: &mut Fixture, actor: AccountId, command: Command) {
    let clubs = Arc::clone(f.host.clubs.as_ref().unwrap());
    let plan = clubs.read().unwrap().plan(actor, command, 2_000).unwrap();
    let server = Actor::server();
    f.store
        .clubs()
        .write(server, plan.by, &plan.changes)
        .unwrap();
    clubs.write().unwrap().apply(&plan);
}

/// Whether `world` holds a block at `pos`.
fn solid(f: &Fixture, world: WorldId, pos: BlockPos) -> bool {
    let instance = f.host.registry().instance(world).unwrap();
    instance
        .cell_at(pos, false)
        .is_some_and(|cell| cell.is_solid())
}

/// A club's and a vault club's world entry send every column their manifest lists, each the
/// world's own ground.
#[test]
fn club_entry_sends_all_columns() {
    use crate::world::content::EntryContext;

    let (mut f, [master, ..], _, world, vault) = clubs_fixture();
    for world in [world, vault] {
        // The entry trvd serves the world with (`crate::world::adventure_entry`): the manifest of
        // the columns around its spawn, then a stub of each, which the world host fills.
        let instance = f.host.registry().instance(world).unwrap();
        let kind = instance.kind();
        let spawn = instance.spawn();
        let [x, y, z] = [spawn.x, spawn.y, spawn.z].map(|v| v.floor() as i32);
        let origins = columns::adventure_entry([x, z]);
        let entry = f.host.entry.adventure(wire::WorldData::default(), &origins);
        let at = EntryContext::new(world.0, "club", kind, master.0, 9, 41, [x, y, z]);
        // As the map-data connection sends it (`crate::world::mapdata::serve`).
        let messages = entry.map_data_messages(&at);
        let mut sent = f.host.entry_map_data(world, EntityId(41), messages);
        assert_eq!(columns::drop_stubs(&mut sent), 0, "{kind}");
        let instance = f.host.registry().instance(world).unwrap();
        let ground = |&origin: &[i32; 2]| {
            let column = instance.entry_column(origin, false).unwrap().unwrap();
            protocol::encoded_column(&column)
        };
        let sent: Vec<&RawMessage> = (sent.iter())
            .filter(|message| message.type_id == wire::WorldMapData::TYPE_ID)
            .collect();
        let made: Vec<RawMessage> = origins.iter().map(ground).collect();
        assert_eq!(sent, made.iter().collect::<Vec<_>>(), "{kind}");
        // The columns libretrv-world counts as held at the join are those.
        let set = instance.column_terrain().and_then(|terrain| terrain.set());
        let mut listed = origins.clone();
        listed.sort_unstable();
        assert_eq!(set.unwrap().entry_origins(), listed, "{kind}");
    }
}

#[test]
fn ranks_build_in_club_world() {
    let (mut f, [master, member, _], club, world, vault) = clubs_fixture();
    join_in(&mut f, world, MEMBER, member);
    let (at, _) = beside_spawn(&f, world, 3);
    // A Captain builds: its rank holds Modify and ZoneRestrictLow, the zone the default's.
    assert_eq!(place(&mut f, MEMBER, at), Ok(()));
    // Its rank's Modify taken, as the official Member's, it builds nowhere (the
    // build mask without Modify is 0x40).
    let modify = libretrv_world::clubs::Permission::Modify.id();
    let taken = Command::SetRankPermission {
        club,
        rank: 4,
        permission: modify,
        on: false,
    };
    ask(&mut f, master, taken);
    let next = BlockPos::new(at.x + 1, at.y, at.z);
    assert_eq!(place(&mut f, MEMBER, next), Err(RejectReason::Club));
    // The Master in the vault club's world: nothing there takes an edit.
    join_in(&mut f, vault, MASTER, master);
    let (in_vault, _) = beside_spawn(&f, vault, 6);
    assert!(place(&mut f, MASTER, in_vault).is_err());
}

/// Who comes into a club's world, or back after a death, stands over what the club has built on
/// its spawn.
#[test]
fn arrivals_stand_over_what_is_built() {
    let (mut f, [master, member, _], _, world, _) = clubs_fixture_of(tables::placeholder(), 2);
    join_in(&mut f, world, MASTER, master);
    let (at, _) = beside_spawn(&f, world, 0);
    // Two blocks, a gap too low to stand in, and one more.
    for up in [0, 1, 3] {
        let built = BlockPos::new(at.x, at.y + up, at.z);
        assert_eq!(place(&mut f, MASTER, built), Ok(()));
    }
    let feet = |f: &Fixture, session| {
        let instance = f.host.registry().instance(world).unwrap();
        instance.player(SessionId(session)).unwrap().position.y
    };
    let over = (at.y + 4) as f32;
    join_in(&mut f, world, MEMBER, member);
    assert_eq!(feet(&f, MEMBER), over);
    let now = Instant::now();
    let fell = (f.host.registry).kill_player(SessionId(MASTER), now);
    f.host.route(fell.unwrap(), None);
    f.host.think(&mut f.store, now + mobs::TICK);
    f.host.respawn(SessionId(MASTER));
    assert_eq!(feet(&f, MASTER), over);
}

/// A bomb wears a club's ground only where its thrower's rank holds Bomb and the zone may be
/// damaged.
#[test]
fn bombs_wear_what_they_may() {
    use libretrv_world::abilities::AbilityInput;
    use libretrv_world::ability_entities::ShotHit;

    use super::delve_rules::{BOMB, bomb_chain, content};

    let Some(chain) = bomb_chain() else { return };
    let made = clubs_fixture_over(content(Some(&chain)));
    let (mut f, [master, member, _], club, world, _) = made;
    join_in(&mut f, world, MASTER, master);
    join_in(&mut f, world, MEMBER, member);
    let mut at = Instant::now();
    // How many blocks the player's bomb at its feet wears.
    let mut throw = |f: &mut Fixture, session: u64, counter: i64| {
        let path = BOMB.to_owned();
        let begin = AbilityInput::Begin {
            item: 9_000,
            counter,
            path: path.clone(),
            hit: ShotHit::Full,
        };
        let aim = AbilityInput::Throw {
            item: 9_000,
            counter,
            direction: [0.5, -1.0, 0.0],
            container: 0,
        };
        let end = AbilityInput::End {
            counter,
            path,
            until: None,
        };
        let mut events = Vec::new();
        for input in [begin, aim, end] {
            events.extend((f.host.registry).ability_input(SessionId(session), input, at));
        }
        for _ in 0..50 {
            at += Duration::from_millis(40);
            events.extend(f.host.registry.tick(at));
        }
        at += Duration::from_secs(60);
        let worn = |out: &&Outgoing| matches!(out.event, WorldEvent::BlockDamaged { .. });
        events.iter().filter(worn).count()
    };
    assert_eq!(throw(&mut f, MEMBER, 1), 0);
    assert!(throw(&mut f, MASTER, 2) > 0);
    let (at, _) = beside_spawn(&f, world, 0);
    let instance = f.host.registry().instance(world).unwrap();
    let zones = instance.club_template().unwrap().zone_grid(club);
    let zone = zones.warped_cell_at(at.x as f32, at.z as f32).key();
    let whole = Command::SetZoneDamageable {
        club,
        zone,
        on: false,
    };
    ask(&mut f, master, whole);
    assert_eq!(throw(&mut f, MASTER, 3), 0);
}

/// What a player placed in a club's world is taken away by whoever builds there, so that the things
/// of one who left can go; by no visitor, and nobody takes the server's own.
#[test]
fn builders_take_up_each_others_objects() {
    const OBJECT: &str = "placeable/deco/placeholder_plant";
    let (mut f, [master, member, _], _, world, _) = clubs_fixture();
    let visitor = f.account("Zqvisitor");
    for (session, account) in [(MASTER, master), (MEMBER, member), (VISITOR, visitor)] {
        join_in(&mut f, world, session, account);
    }
    let (at, _) = beside_spawn(&f, world, 3);
    let (own, _) = beside_spawn(&f, world, 5);
    let spec = libretrv_world::ObjectSpec {
        path: OBJECT.to_owned(),
        cell: own,
        rotation: 0,
        tilt: 0,
    };
    (f.host.registry).stand_object(&mut f.store, world, &spec);
    (f.host.registry)
        .place_object(&mut f.store, SessionId(MEMBER), OBJECT, at, 0)
        .unwrap();
    let take = |f: &mut Fixture, session, cell| {
        let now = Instant::now();
        let taken = (f.host.registry).remove_object(&mut f.store, SessionId(session), cell, now);
        match taken {
            Ok(_) => Ok(()),
            Err(WorldError::EditRejected(EditRejection { reason, .. })) => Err(reason),
            Err(other) => panic!("not a refusal: {other}"),
        }
    };
    assert_eq!(take(&mut f, VISITOR, at), Err(RejectReason::NotOwner));
    assert_eq!(take(&mut f, MASTER, own), Err(RejectReason::NotOwner));
    assert_eq!(take(&mut f, MASTER, at), Ok(()));
}

/// A visitor, an account with no place in the club, enters the club's world under rank 0 and
/// builds nothing there: the client holds no record of a club it is not in (`FUN_1402357c0`,
/// `FUN_1407ce160`).
#[test]
fn visitor_cannot_build() {
    let (mut f, [master, member, _], club, world, vault) = clubs_fixture();
    let visitor = f.account("Zqvisitor");
    let clubs = Arc::clone(f.host.clubs.as_ref().unwrap());
    let vault_club = clubs.read().unwrap().club_of_world(vault).unwrap();
    let admits = |club, account, present| clubs.read().unwrap().admits(club, account, present);
    assert_eq!(admits(club, visitor, 0), Ok(Rank::NONMEMBER));
    assert_eq!(admits(club, member, 0), Ok(Rank::CAPTAIN));
    assert_eq!(admits(vault_club, visitor, 0), Err(ClubRefusal::NotMember));
    assert_eq!(admits(club, visitor, 60), Err(ClubRefusal::WorldFull));
    assert_eq!(admits(club, member, 69), Ok(Rank::CAPTAIN));
    let full = admits(club, member, 70).unwrap_err();
    assert_eq!(crate::clubs::entry_code(full), protocol::WORLD_FULL);

    // In the world it builds nowhere, and rank 0 can be given no right to; a Captain beside it builds.
    join_in(&mut f, world, VISITOR, visitor);
    join_in(&mut f, world, MEMBER, member);
    let (at, _) = beside_spawn(&f, world, 3);
    assert_eq!(place(&mut f, VISITOR, at), Err(RejectReason::Club));
    for permission in [
        Permission::Modify,
        Permission::ZoneRestrictLow,
        Permission::ZoneRestrictHigh,
    ] {
        let granted = Command::SetRankPermission {
            club,
            rank: 0,
            permission: permission.id(),
            on: true,
        };
        let refused = clubs.read().unwrap().plan(master, granted, 2_000);
        assert_eq!(refused, Err(ClubRefusal::BadRank));
    }
    assert_eq!(place(&mut f, MEMBER, at), Ok(()));

    let book = clubs.read().unwrap();
    assert_eq!(crate::slash::club_named(&book, " zq CREW "), Some(club));
    assert_eq!(crate::slash::club_named(&book, "Zq"), None);
    drop(book);
    // By its world's text ID too.
    let text = Command::SetWorldTextId {
        club,
        text: "zqbase".to_owned(),
    };
    ask(&mut f, master, text);
    let book = clubs.read().unwrap();
    assert_eq!(crate::slash::club_named(&book, " ZQBASE "), Some(club));
    drop(book);
    let blocked = Command::Block {
        club,
        target: visitor,
    };
    ask(&mut f, master, blocked);
    let refused = admits(club, visitor, 0).unwrap_err();
    assert_eq!(refused, ClubRefusal::Blocked);
    assert_eq!(crate::clubs::entry_code(refused), protocol::WORLD_BLOCKED);
}

#[test]
fn restricted_zone_bars_low_ranks() {
    let (mut f, [master, member, captain], club, world, vault) = clubs_fixture();
    join_in(&mut f, world, MEMBER, member);
    join_in(&mut f, world, CAPTAIN, captain);
    let (at, _) = beside_spawn(&f, world, 3);
    // The zone the cell is in, as the client finds it on the world's grid.
    let data = f.host.registry().content().data.clubs().clone();
    let grid = ClubTemplate::of(&data, 1, false).unwrap().zone_grid(club);
    let zone = grid.cell_at(at.x as f32 + 0.5, at.z as f32 + 0.5).key();
    let expert = zone_masks::EXPERT;
    let restrict = Command::RestrictZone {
        club,
        zone,
        mask: expert,
        level: "officer".into(),
    };
    ask(&mut f, master, restrict);
    // A zone no club world has is refused, so the records stay as few as the world's hexes.
    let far = libretrv_world::zones::Hex::new(0, -20_000).key();
    let beyond = Command::RestrictZone {
        club,
        zone: far,
        mask: expert,
        level: "officer".into(),
    };
    let book = f.host.clubs.as_ref().unwrap().read().unwrap();
    assert!(book.plan(master, beyond, 2_000).is_err());
    drop(book);
    // Expert: a Captain's mask (0x41) misses 0x80, an Enforcer's (0xC1) holds it.
    assert_eq!(place(&mut f, MEMBER, at), Err(RejectReason::Club));
    assert_eq!(place(&mut f, CAPTAIN, at), Ok(()));
    // The world's worldpermissions shows the record, f0 and f1 written.
    let record = |body: &[u8], key: u32| {
        let view = ComponentView::parse(0xE4, body).unwrap();
        let Some(Val::Map(zones)) = view.get(0, 4) else {
            panic!("no zone records");
        };
        let found = zones
            .into_iter()
            .find(|(found, _)| *found == u64::from(key));
        let Some((_, Val::Obj(record))) = found else {
            panic!("no record of the zone");
        };
        [0, 1].map(|num| record.get(0, num).cloned())
    };
    let shown = f.host.world_permissions(SessionId(MEMBER)).unwrap();
    let expert = i64::from(expert);
    assert_eq!(
        record(&shown, zone),
        [Some(Val::Int(1)), Some(Val::Int(expert))]
    );
    // A vault club's world shows every zone closed to everyone.
    join_in(&mut f, vault, MASTER, master);
    let shown = f.host.world_permissions(SessionId(MASTER)).unwrap();
    let nobody = i64::from(zone_masks::NOBODY.cast_signed());
    assert_eq!(
        record(&shown, zone),
        [Some(Val::Int(1)), Some(Val::Int(nobody))]
    );
}

/// A zone restricted by account (`SetZoneRestrictType` 0) takes the builds of the accounts its
/// club named (`SetZoneRestrictPlayer` Modify) whatever their rank, and refuses the others, a
/// Captain whose rank would build there by rank among them (`FUN_1407ce160`).
#[test]
fn account_zone_allows_one() {
    let (mut f, [master, member, captain], club, world, _) = clubs_fixture();
    join_in(&mut f, world, MEMBER, member);
    join_in(&mut f, world, CAPTAIN, captain);
    let (at, _) = beside_spawn(&f, world, 3);
    let data = f.host.registry().content().data.clubs().clone();
    let grid = ClubTemplate::of(&data, 1, false).unwrap().zone_grid(club);
    let zone = grid.cell_at(at.x as f32 + 0.5, at.z as f32 + 0.5).key();
    let by_account = Command::SetZoneRestrictType {
        club,
        zone,
        by_account: true,
    };
    ask(&mut f, master, by_account);
    let builder = Command::SetZoneBuilder {
        club,
        zone,
        target: member,
        on: true,
    };
    ask(&mut f, master, builder);
    assert_eq!(place(&mut f, CAPTAIN, at), Err(RejectReason::Club));
    assert_eq!(place(&mut f, MEMBER, at), Ok(()));
    // A non-member is no builder the client could name.
    let stranger = f.account("Zqstranger");
    let refused = Command::SetZoneBuilder {
        club,
        zone,
        target: stranger,
        on: true,
    };
    let book = f.host.clubs.as_ref().unwrap().read().unwrap();
    let plan = book.plan(master, refused, 2_000);
    assert_eq!(
        plan,
        Err(libretrv_world::clubs::ClubRefusal::TargetNotMember)
    );
    drop(book);

    let shown = f.host.world_permissions(SessionId(MEMBER)).unwrap();
    let view = ComponentView::parse(0xE4, &shown).unwrap();
    let Some(Val::Map(zones)) = view.get(0, 4) else {
        panic!("no zone records");
    };
    let (_, Val::Obj(record)) = zones
        .iter()
        .find(|(key, _)| *key == u64::from(zone))
        .unwrap()
    else {
        panic!("not a record");
    };
    assert_eq!(record.get(0, 0), Some(&Val::Int(0)), "ByAccount");
    let Some(Val::Map(builders)) = record.get(0, 2) else {
        panic!("no builders");
    };
    let (key, Val::Obj(builder)) = &builders[0] else {
        panic!("not a builder record");
    };
    assert_eq!((builders.len(), *key), (1, member.0 as u64));
    assert_eq!(builder.get(0, 1), Some(&Val::Int(1)), "bit 0, Modify");
}

#[test]
fn destroyers_only_in_club_worlds() {
    let (mut f, [master, member, _], _, world, _) = clubs_fixture();
    // The block under the rider's feet, wide open to any hardness; the destroyer's lists and the
    // harvester's as the install's (design F22).
    let converter = |refused: &[i64]| BlockConverter {
        hardness: [0, 100_000],
        refused_flags: 2,
        shape: MeleeShape::Box { size: [1.0; 3] },
        offset: [0.0, -0.5, 0.0],
        period: 1.0 / 60.0,
        refused: refused.to_vec(),
        allowed: Vec::new(),
    };
    let destroyer = converter(&[0, 1, 10, 12, 13, 14, 20, 100, 17]);
    let harvester = converter(&[11, 17]);
    let ride = |f: &mut Fixture, session: u64, converter: &BlockConverter| {
        let world = f.host.registry().world_of(SessionId(session)).unwrap();
        let from = f.host.registry().instance(world).unwrap();
        let from = from.player(SessionId(session)).unwrap().position;
        let reach = AttackReach::Converter {
            converter: converter.clone(),
            from,
            seconds: 0.0,
            yaw: 0.0,
        };
        f.host.hit_by(
            SessionId(session),
            reach,
            converter_tool(100_000),
            Instant::now(),
        );
    };
    // The hub, past its plaza: the destroyer breaks nothing, the harvester does.
    let alice = f.account("Zqalice");
    f.join(4, alice, 44);
    f.step(4, [40.0, 0.0, 0.0]);
    let hub = f.hub;
    let spawn = f.spawn;
    let under = [spawn[0] + 40.0, spawn[1] - 1.0, spawn[2]].map(|v| v.floor() as i32);
    let under = BlockPos::new(under[0], under[1], under[2]);
    assert!(solid(&f, hub, under));
    ride(&mut f, 4, &destroyer);
    assert!(solid(&f, hub, under), "a destroyer in the hub");
    ride(&mut f, 4, &harvester);
    assert!(!solid(&f, hub, under), "the harvester in the hub");
    // The club's world: the harvester takes nothing; the destroyer needs Bomb (the Master's, not
    // a Captain's) and breaks the block then.
    join_in(&mut f, world, MEMBER, member);
    let (_, under) = beside_spawn(&f, world, 0);
    ride(&mut f, MEMBER, &destroyer);
    assert!(solid(&f, world, under), "a Member's destroyer");
    join_in(&mut f, world, MASTER, master);
    ride(&mut f, MASTER, &harvester);
    assert!(solid(&f, world, under), "the harvester in a club world");
    ride(&mut f, MASTER, &destroyer);
    assert!(!solid(&f, world, under), "the Master's destroyer");
}

#[test]
fn club_chest_shared_by_rank() {
    use libretrv_content::tables::{ItemCatalog, ItemDef};
    use libretrv_world::chests::{CLUB_CHESTS, ChestError, ChestMove};
    use libretrv_world::clubs::Permission;
    use libretrv_world::inventory::ContainerKind;

    const POTION: &str = "item/zq_potion";
    const BOUND: &str = "item/zq_bound";
    let item = |path, tradable| ItemDef {
        category: "Items".into(),
        stackable: true,
        tradable,
        ..ItemDef::new(path)
    };
    let items = ItemCatalog::from_items(vec![item(POTION, true), item(BOUND, false)]);
    let content = Arc::new(Arc::unwrap_or_clone(tables::placeholder()).with_items(items));
    let (mut f, [master, member, captain], club, world, _) = clubs_fixture_over(content);
    let mut to_member = join_in(&mut f, world, MEMBER, member);
    let mut to_captain = join_in(&mut f, world, CAPTAIN, captain);
    // A Member places a Club Chest beside the spawn.
    let (at, _) = beside_spawn(&f, world, 2);
    let path = CLUB_CHESTS[0];
    (f.host.registry)
        .place_object(&mut f.store, SessionId(MEMBER), path, at, 0)
        .unwrap();
    let placed = |f: &Fixture, world| {
        let instance = f.host.registry().instance(world).unwrap();
        let chest = instance.objects().find(|object| object.path == path);
        let chest = chest.and_then(|object| object.entity).unwrap();
        let [(_, service), _] = instance.club_chest_services().unwrap();
        (chest, service.0)
    };
    let (chest, service) = placed(&f, world);
    let grant = [
        libretrv_world::ItemStack::new(POTION, 5),
        libretrv_world::ItemStack::new(BOUND, 1),
    ];
    (f.host)
        .grant_items(
            &mut f.store,
            Actor::server(),
            "test",
            member,
            &grant,
            "test",
        )
        .unwrap();
    // What the service's 0x1A6 holds in `frames`: its slots' counts and its officer flag.
    let shown = |frames: &[RawMessage]| -> Vec<(Vec<i64>, bool)> {
        let updates = frames.iter().filter(|m| {
            m.type_id == wire::WorldEntityUpdate::TYPE_ID
                && m.field(0).and_then(|f| f.value.as_int()) == Some(i128::from(service))
        });
        let body = |m: &RawMessage| {
            let run = m.field(1)?.value.as_bytes()?;
            let update = libretrv_entity::UpdateView::parse(run).ok()?;
            Some(update.component(0x1A6)?.body().to_vec())
        };
        let read = |body: Vec<u8>| {
            let view = ComponentView::parse(0x1A6, &body).ok()?;
            let Some(Val::List(slots)) = view.get(0, 0) else {
                return None;
            };
            let counts = (slots.iter()).map(|slot| match slot {
                Val::Obj(slot) => match slot.get(0, 1) {
                    Some(Val::Int(count)) => *count,
                    _ => 0,
                },
                _ => 0,
            });
            Some((counts.collect(), view.get(2, 0) == Some(Val::Bool(true))))
        };
        updates.filter_map(body).filter_map(read).collect()
    };
    let open = |f: &mut Fixture, session: u64, chest: EntityId| {
        let subject = i64::try_from(chest.0).unwrap();
        f.host
            .world_interaction(&mut f.store, SessionId(session), subject, 7);
    };
    // The Captain opens it and is shown nothing: its entry holds the club's slots.
    drain(&mut to_captain);
    open(&mut f, CAPTAIN, chest);
    assert_eq!(shown(&drain(&mut to_captain)), []);
    // The Member deposits through the service; the Captain, who has it open, is told.
    open(&mut f, MEMBER, chest);
    let deposit = ChestMove::Deposit {
        from: ContainerKind::Adventure,
        at: 0,
        count: 3,
        target: None,
    };
    let now = Instant::now();
    (f.host)
        .chest_move(
            &mut f.store,
            SessionId(MEMBER),
            EntityId(service),
            deposit,
            now,
        )
        .unwrap();
    assert!(!drain(&mut to_captain).is_empty(), "the Captain is told");
    // What can't be traded stays with its owner.
    let bound = ChestMove::Deposit {
        from: ContainerKind::Adventure,
        at: 1,
        count: 1,
        target: None,
    };
    let refused = (f.host).chest_move(
        &mut f.store,
        SessionId(MEMBER),
        EntityId(service),
        bound,
        now,
    );
    let cannot = libretrv_world::InventoryRefusal::CannotHold;
    assert!(
        matches!(&refused, Err(ChestError::Refused(why)) if *why == cannot),
        "{refused:?}"
    );
    let held = |f: &mut Fixture, session: u64, chest| {
        let found = (f.host.registry).chest(&mut f.store, SessionId(session), chest);
        found
            .unwrap()
            .map(|(_, held)| held.get(0).map(|slot| slot.count))
    };
    assert_eq!(held(&mut f, CAPTAIN, chest), Some(Some(3)));
    // Its rank's ClubChest taken, the Member is refused, and shown nothing.
    let taken = Command::SetRankPermission {
        club,
        rank: 4,
        permission: Permission::ClubChest.id(),
        on: false,
    };
    ask(&mut f, master, taken);
    let withdraw = ChestMove::Withdraw {
        at: 0,
        count: 1,
        to: Some(ContainerKind::Adventure),
        target: None,
    };
    let refused = f.host.chest_move(
        &mut f.store,
        SessionId(MEMBER),
        EntityId(service),
        withdraw,
        now,
    );
    assert!(matches!(refused, Err(ChestError::Rank)), "{refused:?}");
    assert_eq!(held(&mut f, MEMBER, chest), None);
    // The Captain takes one: the Member, its ClubChest taken, is told still, as every player of
    // the world is.
    drain(&mut to_member);
    let take = ChestMove::Withdraw {
        at: 0,
        count: 1,
        to: Some(ContainerKind::Adventure),
        target: None,
    };
    (f.host)
        .chest_move(
            &mut f.store,
            SessionId(CAPTAIN),
            EntityId(service),
            take,
            now,
        )
        .unwrap();
    let on_service = |m: &RawMessage| {
        m.type_id == wire::WorldEntityUpdate::TYPE_ID
            && m.field(0).and_then(|f| f.value.as_int()) == Some(i128::from(service))
    };
    assert!(drain(&mut to_member).iter().any(on_service));
    // A restart: the world unloaded with nobody in it, served again; the chest keeps the slot.
    f.host.leave(&mut f.store, SessionId(MEMBER));
    f.host.leave(&mut f.store, SessionId(CAPTAIN));
    let later = Instant::now() + Duration::from_secs(1);
    let ended = f.host.end_idle_clubs(&mut f.store, later, Duration::ZERO);
    assert!(ended.contains(&world), "{ended:?}");
    f.host.serve_club_world(&mut f.store, club).unwrap();
    join_in(&mut f, world, CAPTAIN, captain);
    let (chest, _) = placed(&f, world);
    assert_eq!(held(&mut f, CAPTAIN, chest), Some(Some(2)));
}

/// A club's world's entry adds the club's six services and a vault club's its two chests, each
/// leaving out a hub service. A player's entry shows both chests as the club holds them, whatever
/// its rank. A deposit tells every player of the world the one slot it changed.
#[test]
fn entry_serves_club_services() {
    use libretrv_content::tables::{ItemCatalog, ItemDef};
    use libretrv_store::WorldKind;
    use libretrv_world::chests::{CLUB_CHESTS, ChestMove};
    use libretrv_world::inventory::ContainerKind;

    use crate::protocol::clubs::{CLUB_CHEST, hub_services_left_out};
    use crate::world::content::{EntryContext, ServiceEntity};

    const POTION: &str = "item/zq_potion";
    let items = ItemCatalog::from_items(vec![ItemDef {
        category: "Items".into(),
        stackable: true,
        ..ItemDef::new(POTION)
    }]);
    let content = Arc::new(Arc::unwrap_or_clone(tables::placeholder()).with_items(items));
    let (mut f, [_, member, captain], _, world, vault) = clubs_fixture_over(content);
    let names = |services: &[ServiceEntity]| -> Vec<String> {
        let names = services.iter().map(|service| service.name.clone());
        names.map(Option::unwrap_or_default).collect()
    };
    let club_services = f.host.club_services(world);
    let named = [
        "clubchest",
        "officerchest",
        "clubvault",
        "clubfixtures",
        "fixtureservice",
        "adventureservice",
    ];
    assert_eq!(names(&club_services), named);
    assert_eq!(names(&f.host.club_services(vault)), named[..2]);
    // The entry leaves the hub's community chest out of a vault club's world and its fishing out
    // of a club's.
    let hub = f
        .host
        .entry
        .as_ref()
        .clone()
        .with_service(31, "FishingService");
    let held = |entry: HubEntry| names(&entry.services().cloned().collect::<Vec<_>>());
    let in_vault = held(
        hub.clone()
            .without_services(hub_services_left_out(WorldKind::VaultClub)),
    );
    assert!(!in_vault.iter().any(|name| name == CHEST_SERVICE));
    assert!(in_vault.iter().any(|name| name == "FishingService"));
    let in_world = held(
        hub.clone()
            .without_services(hub_services_left_out(WorldKind::Club)),
    );
    assert!(!in_world.iter().any(|name| name == "FishingService"));

    // A Member puts 3 potions into a Club Chest.
    let mut to_member = join_in(&mut f, world, MEMBER, member);
    let (at, _) = beside_spawn(&f, world, 2);
    (f.host.registry)
        .place_object(&mut f.store, SessionId(MEMBER), CLUB_CHESTS[0], at, 0)
        .unwrap();
    let (chest, chests) = {
        let instance = f.host.registry().instance(world).unwrap();
        let chest = instance.objects().find(|o| o.path == CLUB_CHESTS[0]);
        (
            chest.and_then(|o| o.entity).unwrap(),
            instance.club_chest_services().unwrap(),
        )
    };
    let [(_, service), (_, officer)] = chests.map(|(kind, id)| (kind, id.0));
    let grant = [libretrv_world::ItemStack::new(POTION, 4)];
    (f.host)
        .grant_items(
            &mut f.store,
            Actor::server(),
            "test",
            member,
            &grant,
            "test",
        )
        .unwrap();
    let subject = i64::try_from(chest.0).unwrap();
    f.host
        .world_interaction(&mut f.store, SessionId(MEMBER), subject, 7);
    let deposit = |count| ChestMove::Deposit {
        from: ContainerKind::Adventure,
        at: 0,
        count,
        target: None,
    };
    (f.host)
        .chest_move(
            &mut f.store,
            SessionId(MEMBER),
            EntityId(service),
            deposit(3),
            Instant::now(),
        )
        .unwrap();

    // A Captain enters after: its entry shows the club chest holding them in slot 0, and the
    // officers' chest too, which its rank does not open.
    let mut to_captain = join_in(&mut f, world, CAPTAIN, captain);
    let bodies = f.host.club_entry_bodies(&mut f.store, SessionId(CAPTAIN));
    let built: Vec<(u64, u64)> = bodies.iter().map(|(id, wire, _)| (*id, *wire)).collect();
    assert!(built.contains(&(officer, CLUB_CHEST)), "{built:?}");
    let entry = f.host.entry.as_ref().clone().with_services(club_services);
    let mut context = EntryContext::new(
        world.0,
        "zq",
        WorldKind::Club,
        captain.0,
        1,
        40 + CAPTAIN,
        [0; 3],
    );
    context.service_bodies = bodies;
    let rendered = entry.player_loaded_messages(&context);
    let chest_slots = rendered.iter().find_map(|message| {
        let state = wire::WorldServiceState::from_raw(message).ok()?;
        (state.entity_id == Some(service)).then_some(())?;
        let view = libretrv_entity::EntityView::parse(&state.entity).ok()?;
        match view.component(CLUB_CHEST)?.get(0, 0)? {
            Val::List(slots) => Some(slots),
            _ => None,
        }
    });
    let chest_slots = chest_slots.expect("the club chest's service in the entry");
    let size = f
        .host
        .registry()
        .content()
        .data
        .clubs()
        .chest_size(ClubType::World);
    assert_eq!(chest_slots.len(), size);
    assert!(matches!(&chest_slots[0], Val::Obj(slot) if slot.get(0, 1) == Some(&Val::Int(3))));

    // One more potion: the Captain, who never opened the chest, is told the one slot.
    drain(&mut to_member);
    drain(&mut to_captain);
    (f.host)
        .chest_move(
            &mut f.store,
            SessionId(MEMBER),
            EntityId(service),
            deposit(1),
            Instant::now(),
        )
        .unwrap();
    let patches: Vec<_> = (drain(&mut to_captain).iter())
        .filter(|m| m.type_id == wire::WorldEntityUpdate::TYPE_ID)
        .filter(|m| m.field(0).and_then(|f| f.value.as_int()) == Some(i128::from(service)))
        .filter_map(|m| {
            let run = m.field(1)?.value.as_bytes()?;
            let update = libretrv_entity::UpdateView::parse(run).ok()?;
            update.component(CLUB_CHEST)?.patch(0, 0)
        })
        .collect();
    assert_eq!(patches.len(), 1, "one delta to the Captain");
    assert_eq!(patches[0].count, u64::try_from(size).unwrap());
    let changed: Vec<u64> = patches[0].entries.iter().map(|(at, _)| *at).collect();
    assert_eq!(changed, [0]);
}

/// A club chest's withdrawal not flushed yet, then a move between owners. The move's one
/// commit writes the club's storage with the players' rows. So after a crash (nothing
/// flushed) the potions are with their new owner alone, not in the chest too.
#[test]
fn chest_trade_never_duplicates() {
    use libretrv_content::tables::{ItemCatalog, ItemDef};
    use libretrv_store::MovedStack;
    use libretrv_world::chests::{CLUB_CHESTS, ChestMove};
    use libretrv_world::inventory::ContainerKind;

    const POTION: &str = "item/zq_potion";
    const BAG: ContainerKind = ContainerKind::Adventure;
    let items = ItemCatalog::from_items(vec![ItemDef {
        category: "Items".into(),
        stackable: true,
        ..ItemDef::new(POTION)
    }]);
    let content = Arc::new(Arc::unwrap_or_clone(tables::placeholder()).with_items(items));
    let (mut f, [_, member, captain], club, world, _) = clubs_fixture_over(content);
    join_in(&mut f, world, MEMBER, member);
    join_in(&mut f, world, CAPTAIN, captain);
    let (at, _) = beside_spawn(&f, world, 2);
    (f.host.registry)
        .place_object(&mut f.store, SessionId(MEMBER), CLUB_CHESTS[0], at, 0)
        .unwrap();
    let (chest, service) = {
        let instance = f.host.registry().instance(world).unwrap();
        let chest = instance.objects().find(|o| o.path == CLUB_CHESTS[0]);
        let [(_, service), _] = instance.club_chest_services().unwrap();
        (chest.and_then(|o| o.entity).unwrap(), service)
    };
    let grant = [libretrv_world::ItemStack::new(POTION, 3)];
    (f.host)
        .grant_items(
            &mut f.store,
            Actor::server(),
            "test",
            member,
            &grant,
            "test",
        )
        .unwrap();
    let subject = i64::try_from(chest.0).unwrap();
    f.host
        .world_interaction(&mut f.store, SessionId(MEMBER), subject, 7);
    let now = Instant::now();
    let deposit = ChestMove::Deposit {
        from: BAG,
        at: 0,
        count: 3,
        target: None,
    };
    (f.host)
        .chest_move(&mut f.store, SessionId(MEMBER), service, deposit, now)
        .unwrap();
    f.host.registry.flush_all(&mut f.store).unwrap();
    assert_eq!(
        f.store.club_chest_items().load(club, false).unwrap().len(),
        1
    );
    // Taken back out, noted and not flushed: the store's chest still holds the potions.
    let withdraw = ChestMove::Withdraw {
        at: 0,
        count: 3,
        to: Some(BAG),
        target: None,
    };
    (f.host)
        .chest_move(&mut f.store, SessionId(MEMBER), service, withdraw, now)
        .unwrap();
    assert_eq!(
        f.store.club_chest_items().load(club, false).unwrap().len(),
        1
    );

    // The Member gives the three to the Captain, one commit.
    let (items, ids) = (
        f.host.registry().content().items.clone(),
        f.host.registry().entity_ids().clone(),
    );
    let slot = {
        let held = f.host.registry().inventory(SessionId(MEMBER)).unwrap();
        let mut found = held
            .items()
            .filter(|(kind, _, s)| *kind == BAG && s.item.prefab == POTION);
        found.next().map(|(_, at, _)| at).unwrap()
    };
    let gave = [MovedStack {
        prefab: POTION.into(),
        count: 3,
        data: None,
    }];
    f.host
        .registry
        .commit_held(
            &mut f.store,
            &[SessionId(MEMBER), SessionId(CAPTAIN)],
            |sides| {
                let [giver, taker] = sides else {
                    unreachable!("two sides")
                };
                let given = giver.take(BAG, slot, 3)?;
                let taken = taker.add(&grant[0], &items, &ids, 0)?;
                Ok(vec![given, taken])
            },
            |store, held| {
                let gave: [&[MovedStack]; 2] = [&gave, &[]];
                let logged = store.trades().commit(held, [member, captain], gave);
                Ok(logged.map_err(WorldError::from)?)
            },
        )
        .unwrap();
    // A crash: nothing flushed. The store holds the three once, the Captain's.
    let potions = |f: &mut Fixture, account| -> u32 {
        let rows = f.store.items().load(account).unwrap();
        rows.iter()
            .filter(|r| r.prefab == POTION)
            .map(|r| r.count)
            .sum()
    };
    assert!(
        f.store
            .club_chest_items()
            .load(club, false)
            .unwrap()
            .is_empty()
    );
    assert_eq!((potions(&mut f, member), potions(&mut f, captain)), (0, 3));
}

/// A club adventure a member takes in its club's world and completes raises that club. Its 300
/// experience goes to the club service, which takes the 200 left of the day's cap. The service
/// levels the club past row 1's 24,000, logs 32 with the level, and gives nothing more that day.
/// The club's state shows the level, the experience within it, the day's and the entry, and the
/// store keeps them.
#[test]
fn club_adventure_raises_level() {
    use libretrv_content::tables::{Activities, Activity, ClubLevelRow, ClubLevels};
    use libretrv_entity::ObjectView;
    use libretrv_store::{ClubChange, ProgressRow};
    use libretrv_world::clubs::{LogKind, Plan};
    const ID: &str = "zq_club_adventure";
    let mut content = Arc::unwrap_or_clone(tables::placeholder());
    let adventure = Activity {
        id: ID.into(),
        category: 2,
        experience: 300.0,
        ..Activity::default()
    };
    let mut book = Activities::default();
    book.by_id.insert(ID.into(), adventure);
    content.activities = Arc::new(book);
    let row = |experience| ClubLevelRow {
        experience,
        places: Vec::new(),
    };
    let levels = ClubLevels::from_rows(vec![row(0), row(24_000), row(30_000)]);
    let (mut f, accounts, club, world, _) = clubs_fixture_over(Arc::new(content));
    let clubs = Arc::clone(f.host.clubs.as_ref().unwrap());
    clubs.write().unwrap().set_levels(levels);
    let (posts, mut posted) = tokio::sync::mpsc::unbounded_channel();
    f.host.set_club_posts(posts);
    // The club 100 short of level 1, its day 200 short of the cap.
    let now = crate::tower::now_ms();
    let day_ends = libretrv_world::crafting::next_reset(1, now).unwrap();
    let seeded = ClubChange::Progress(ProgressRow {
        club,
        experience: 23_900,
        level: 0,
        experience_today: 99_800,
        day_ends,
    });
    let server = Actor::server();
    f.store
        .clubs()
        .write(server, None, std::slice::from_ref(&seeded))
        .unwrap();
    let seed = Plan {
        changes: vec![seeded],
        touched: [club].into(),
        ..Plan::default()
    };
    clubs.write().unwrap().apply(&seed);

    // The member takes it in the club's world and completes it: the club's experience posted.
    let member = accounts[1];
    let _seen = join_in(&mut f, world, MEMBER, member);
    f.host
        .grant_adventure(&mut f.store, server, member, ID)
        .unwrap();
    f.host
        .finish_adventure(&mut f.store, server, member, ID)
        .unwrap();
    let post = posted.try_recv().unwrap();
    let crate::clubs::ClubPost::Experience {
        club: to,
        by,
        amount,
    } = post
    else {
        panic!("not experience: {post:?}");
    };
    assert_eq!((to, by, amount), (club, member, 300));

    // The service's step, as `crate::clubs::experience` takes it: the plan, the store, the book.
    let serve = |f: &mut Fixture, amount| {
        let made = clubs
            .read()
            .unwrap()
            .plan_experience(club, Some(by), amount, now);
        let (plan, gained) = made.unwrap();
        f.store
            .clubs()
            .write(server, plan.by, &plan.changes)
            .unwrap();
        clubs.write().unwrap().apply(&plan);
        gained
    };
    assert_eq!(serve(&mut f, amount), 200);
    assert_eq!(serve(&mut f, amount), 0, "the day's cap is reached");

    // The state: f15 within the level, f16 the level, a new club's 1 and the one gained, f21 the
    // day's, f25 the cap, f7 the entry.
    let book = clubs.read().unwrap();
    let found = book.club(club).unwrap();
    let bytes = crate::protocol::clubs::club_object(found, book.data(), |_| false, 0);
    let view = ObjectView::parse(crate::protocol::clubs::CLUB_CLASS, &bytes).unwrap();
    assert_eq!(view.notes(), []);
    let shown = |field| view.get(0, field);
    assert_eq!(shown(15), Some(Val::Int(100)));
    assert_eq!(shown(16), Some(Val::Int(2)));
    assert_eq!(shown(21), Some(Val::Int(100_000)));
    assert_eq!(shown(25), Some(Val::Bool(true)));
    let Some(Val::Obj(log)) = shown(7) else {
        panic!("f7");
    };
    let Some(Val::Map(entries)) = log.get(0, 0) else {
        panic!("f7.f0");
    };
    let [(_, Val::Obj(entry))] = entries.as_slice() else {
        panic!("one entry: {entries:?}");
    };
    let level = Val::Int(LogKind::ClubLevelChanged.id().into());
    assert_eq!(
        (entry.get(0, 1), entry.get(0, 8)),
        (Some(&level), Some(&Val::Int(2)))
    );
    let at = crate::protocol::clubs::filetime(now);
    assert_eq!(entry.get(0, 2), Some(&Val::I64(at)));
    drop(book);

    // The store keeps it all.
    let data = f.host.registry().content().data.clubs().clone();
    let reloaded = Book::load(&mut f.store, data).unwrap();
    let again = reloaded.club(club).unwrap();
    assert_eq!((again.progress.level, again.progress.experience), (1, 100));
    assert_eq!(again.progress.today_at(now), 100_000);
    assert_eq!(again.log.entries.len(), 1);
}

/// A member is told its club's whole log, in parts, the newest first; a visitor nothing.
#[test]
fn whole_log_told_to_members() {
    use libretrv_world::clubs::LogKind;
    let (mut f, [master, ..], club, world, _) = clubs_fixture();
    let visitor = f.account("Zqvisitor");
    let mut to_master = join_in(&mut f, world, MASTER, master);
    let mut to_visitor = join_in(&mut f, world, VISITOR, visitor);
    let clubs = f.host.clubs.clone().unwrap();
    for at in 0..450 {
        let mut book = clubs.write().unwrap();
        let mut plan = libretrv_world::clubs::Plan::default();
        let entry = LogKind::MotdChanged.at(at).by(master).text("a\tb");
        book.log(&mut plan, club, entry);
        book.apply(&plan);
    }
    drain(&mut to_master);
    drain(&mut to_visitor);
    f.host.tell_club_log(SessionId(MASTER), club, false);
    f.host.tell_club_log(SessionId(VISITOR), club, true);
    let is_log = |m: &RawMessage| m.type_id == crate::protocol::CLUB_LOG;
    assert!(!drain(&mut to_visitor).iter().any(is_log));
    let told: Vec<_> = drain(&mut to_master).into_iter().filter(is_log).collect();
    let left = |m: &RawMessage| m.field(1).and_then(|f| f.value.as_int());
    let lefts: Vec<_> = told.iter().map(left).collect();
    assert_eq!(lefts, [Some(1), Some(0)]);
    let rows = |m: &RawMessage| {
        let text = m
            .field(2)
            .and_then(|f| f.value.as_bytes())
            .map(|b| String::from_utf8_lossy(b).into_owned());
        text.unwrap()
    };
    assert_eq!(rows(&told[0]).lines().count(), 400);
    assert_eq!(rows(&told[1]).lines().count(), 50);
    let newest = rows(&told[0]).lines().next().unwrap().to_owned();
    let cells: Vec<_> = newest.split('\t').collect();
    assert_eq!((cells.len(), cells[0], cells[9]), (10, "450", "a b"));
    // Older clients don't know the marks, so only who asks gets them.
    assert!(told.iter().all(|m| m.field(3).is_none()));
    {
        let mut book = clubs.write().unwrap();
        book.set_developer(master, true);
        let entries = [LogKind::MotdChanged.at(450).by(master)];
        let plan = book.plan_log(club, entries, 0).unwrap();
        book.apply(&plan);
    }
    f.host.tell_club_log(SessionId(MASTER), club, true);
    let told: Vec<_> = drain(&mut to_master).into_iter().filter(is_log).collect();
    let marked = |m: &RawMessage| m.field(3)?.value.as_bytes().map(|bytes| bytes.to_vec());
    let marked: Vec<_> = told.iter().map(marked).collect();
    assert_eq!(marked, [Some(b"451".to_vec()), Some(Vec::new())]);
}

/// An admin takes items out of a club's chests: the players there are told, the store has it at
/// once, and the club's log says so without a name. Without the club's world here, the stored
/// items are read.
#[test]
fn admin_takes_items_from_club_chests() {
    use libretrv_content::tables::{ItemCatalog, ItemDef};
    use libretrv_store::ChestRow;
    use libretrv_world::clubs::LogKind;
    use libretrv_world::{GrantError, InventoryRefusal};

    const ORE: &str = "item/zq_ore";
    let items = ItemCatalog::from_items(vec![ItemDef {
        category: "Items".into(),
        stackable: true,
        name_key: "$Zq_Ore".into(),
        ..ItemDef::new(ORE)
    }]);
    let content = Arc::new(Arc::unwrap_or_clone(tables::placeholder()).with_items(items));
    let (mut f, [master, ..], club, world, _) = clubs_fixture_over(content);
    let (posts, mut posted) = tokio::sync::mpsc::unbounded_channel();
    f.host.set_club_posts(posts);
    for (officer, slot, count) in [(false, 2, 5), (true, 0, 3)] {
        let ore = ChestRow {
            slot,
            prefab: ORE.into(),
            count,
            data: None,
        };
        let mut chests = f.store.club_chest_items();
        chests.write(club, officer, &[ore], &[]).unwrap();
    }
    let held = |f: &mut Fixture, world| -> Vec<(bool, u32, u32)> {
        let slots = f.host.club_chests(&mut f.store, club, world).unwrap();
        (slots.iter())
            .map(|slot| (slot.officer, slot.slot, slot.count))
            .collect()
    };
    assert_eq!(held(&mut f, world), [(false, 2, 5), (true, 0, 3)]);
    assert_eq!(held(&mut f, WorldId(9_999)), [(false, 2, 5), (true, 0, 3)]);
    let mut to_master = join_in(&mut f, world, MASTER, master);
    drain(&mut to_master);
    _ = logs_posted(&mut posted);

    let admin = Actor::server();
    let take = |f: &mut Fixture, officer, slot, count| {
        (f.host).take_from_club_chest(&mut f.store, admin, world, officer, slot, count)
    };
    let some = take(&mut f, false, 2, Some(2)).unwrap();
    assert_eq!((some.prefab.as_str(), some.count), (ORE, 2));
    assert!(
        (drain(&mut to_master).iter()).any(|m| m.type_id == wire::WorldEntityUpdate::TYPE_ID),
        "the player there is told"
    );
    assert_eq!(take(&mut f, true, 0, None).unwrap().count, 3);
    let stored = f.store.club_chest_items().load(club, false).unwrap();
    assert_eq!((stored.len(), stored[0].count), (1, 3));
    let stored = f.store.club_chest_items().load(club, true).unwrap();
    assert!(stored.is_empty());
    assert_eq!(held(&mut f, world), [(false, 2, 3)]);

    let many = take(&mut f, false, 2, Some(4)).unwrap_err();
    let bad_count = InventoryRefusal::BadCount;
    assert!(matches!(many, GrantError::Refused(why) if why == bad_count));
    let none = take(&mut f, true, 0, None).unwrap_err();
    assert!(matches!(none, GrantError::Refused(why) if why == InventoryRefusal::NoItem));

    let mut logged = Vec::new();
    while let Ok(post) = posted.try_recv() {
        if let crate::clubs::ClubPost::Log { entries, .. } = post {
            let entries = entries.into_iter();
            logged.extend(entries.map(|e| (e.kind, e.actor, e.count, e.text, e.dev)));
        }
    }
    let (chest, officers) = (
        LogKind::ChestItemRemoved.id(),
        LogKind::OfficerChestItemRemoved.id(),
    );
    let name = || "$Zq_Ore".to_owned();
    let wanted = [(chest, 0, 2, name(), true), (officers, 0, 3, name(), true)];
    assert_eq!(logged, wanted);
}

/// The blocks a member places and breaks in the club's world are logged together, once they waited
/// or as the last player leaves; the hub's are not logged.
#[test]
fn blocks_changed_in_club_world_are_logged() {
    use libretrv_world::clubs::LogKind;
    const OBJECT: &str = "placeable/deco/placeholder_plant";
    let (mut f, [master, ..], club, world, _) = clubs_fixture();
    let (posts, mut posted) = tokio::sync::mpsc::unbounded_channel();
    f.host.set_club_posts(posts);
    let _told = join_in(&mut f, world, MASTER, master);
    let session = SessionId(MASTER);
    let tool = f.host.tool;
    let now = Instant::now();
    for dx in 2..5 {
        let (_, under) = beside_spawn(&f, world, dx);
        let broken = f.host.registry.break_block(session, under, tool, now);
        assert!(broken.unwrap().change.is_some());
    }
    let (at, _) = beside_spawn(&f, world, 7);
    (f.host.registry)
        .place_object(&mut f.store, session, OBJECT, at, 0)
        .unwrap();
    f.host.follow_club_blocks(now);
    f.host.follow_club_blocks(now + Duration::from_secs(19));
    assert_eq!(logs_posted(&mut posted), [], "they wait");
    f.host.follow_club_blocks(now + Duration::from_secs(20));
    let (placed, broken) = (LogKind::BlocksPlaced.id(), LogKind::BlocksDestroyed.id());
    let wanted = [(club, placed, master.0, 1), (club, broken, master.0, 3)];
    assert_eq!(logs_posted(&mut posted), wanted);

    let (_, under) = beside_spawn(&f, world, 5);
    let last = f.host.registry.break_block(session, under, tool, now);
    assert!(last.unwrap().change.is_some());
    f.host.leave(&mut f.store, session);
    assert_eq!(logs_posted(&mut posted), [(club, broken, master.0, 1)]);

    let visitor = f.account("Zqvisitor");
    f.join(4, visitor, 44);
    let (_, under) = beside_spawn(&f, f.hub, 40);
    _ = (f.host.registry).break_block(SessionId(4), under, tool, now);
    f.host.leave(&mut f.store, SessionId(4));
    assert_eq!(logs_posted(&mut posted), []);
}

/// Armor bought for 450 Clubits and placed in Combat 1,
/// the vault pays the week's rent of 68, the fixture's 0x332 f3 is the period's end, and a member
/// whose primary club it is takes 2.5 % less damage.
#[test]
fn bought_fixture_buffs_members() {
    use std::collections::HashSet;

    use libretrv_content::blueprint::{BlueprintEntity, Colour, Voxel};
    use libretrv_store::{ClubChange, FixtureChange, ProgressRow};
    use libretrv_world::club_fixtures::{self, kind};
    use libretrv_world::clubs::Plan;

    use crate::protocol::clubs::CLUB_FIXTURES;
    use crate::world::host::FixtureBlueprints;
    use crate::world::net_event::{FixtureEvent, FixtureSite};

    let (mut f, [master, member, _], club, world, _) = clubs_fixture();
    let mut to_master = join_in(&mut f, world, MASTER, master);
    join_in(&mut f, world, MEMBER, member);
    let (posts, mut posted) = tokio::sync::mpsc::unbounded_channel();
    f.host.set_club_posts(posts);
    // A club of level 1 (part D's f16), 1,000 Clubits in its vault.
    let clubs = Arc::clone(f.host.clubs.as_ref().unwrap());
    let level = ProgressRow {
        club,
        experience: 0,
        level: 1,
        experience_today: 0,
        day_ends: 0,
    };
    let funded = vec![
        ClubChange::Progress(level),
        ClubChange::Fixture(FixtureChange::Clubits {
            club,
            delta: 1_000,
            cap: None,
        }),
    ];
    (f.store.clubs())
        .write(Actor::server(), None, &funded)
        .unwrap();
    let plan = Plan {
        changes: funded,
        ..Plan::default()
    };
    clubs.write().unwrap().apply(&plan);
    let vault = |clubs: &libretrv_world::clubs::SharedClubs| {
        clubs.read().unwrap().club(club).unwrap().fixtures.clubits
    };
    let taken_by = |f: &Fixture, session: u64| {
        let stats = f.host.registry().stats(SessionId(session));
        stats.unwrap().value(11)
    };
    let damage_taken = |f: &Fixture| taken_by(f, MASTER);
    let before = damage_taken(&f);

    // The combat fixture merchant's armor: into the first free slot, after the Rally of Heroes
    // and the Union.
    let armor = "placeable/fixture/armor";
    (f.host).purchase_fixture(&mut f.store, SessionId(MASTER), (40 + MASTER, 0), armor);
    assert_eq!(vault(&clubs), 550);
    // Logged 28 FixturePurchased by the Master, the cost its count (part D's log).
    let master_id = master.0;
    assert_eq!(logs_posted(&mut posted), [(club, 28, master_id, 450)]);

    // Placed in Combat 1, its blueprint in front of the Master: the week's rent paid.
    let mut blueprints = FixtureBlueprints::default();
    let anvil = Voxel {
        pos: [0, 0, 0],
        block_type: 21,
        colour: Colour {
            r: 90,
            g: 90,
            b: 90,
        },
        flags: 0,
    };
    let taller = Voxel {
        pos: [0, 1, 0],
        ..anvil
    };
    let buildings = [
        ("fixtures/fixture_armor_01", vec![anvil]),
        ("fixtures/fixture_armor_02", vec![anvil, taller]),
        ("fixtures/fixture_vault_01", vec![anvil]),
    ];
    for (name, voxels) in buildings {
        let blueprint = Blueprint {
            version: 5,
            origin: Some([0, 0, 0]),
            bounds: None,
            voxels,
            entities: Vec::<BlueprintEntity>::new(),
        };
        blueprints.insert(name.to_owned(), Arc::new(blueprint), HashSet::new());
    }
    drain(&mut to_master);
    let place = FixtureEvent::Place {
        kind: kind::COMBAT,
        index: 0,
        slot: 2,
        site: FixtureSite::Ahead,
    };
    (f.host).club_fixture_event(&mut f.store, SessionId(MASTER), 9, place, &blueprints);
    assert_eq!(vault(&clubs), 550 - 68);
    let placed = [(club, 31, master_id, 68), (club, 29, master_id, -1)];
    assert_eq!(logs_posted(&mut posted), placed);
    let started = drain(&mut to_master).iter().any(|message| {
        let Ok(event) = wire::WorldNetEvent::from_raw(message) else {
            return false;
        };
        let params = net_event::parse_params(&event.params.bytes).unwrap_or_default();
        event.event_name == net_event::STARTED_PLACEMENT && matches!(params[..], [Param::Uint(1)])
    });
    assert!(started, "StartedPlacement (true)");

    // The fixture in `clubfixtures`: its 0x332 f3 the end of the period, the next Monday 11:00 UTC.
    let end = club_fixtures::period_end(f.host.registry().wall_ms(Instant::now()));
    let bodies = f.host.club_entry_bodies(&mut f.store, SessionId(MASTER));
    let (_, _, body) = (bodies.iter())
        .find(|(_, wire, _)| *wire == CLUB_FIXTURES)
        .expect("the clubfixtures body");
    let view = ComponentView::parse(CLUB_FIXTURES, body).unwrap();
    let Some(Val::List(slots)) = view.get(0, 0) else {
        panic!("the fixtures' slots");
    };
    let Val::Obj(slot) = &slots[2] else {
        panic!("a slot object");
    };
    let Some(Val::Prefab {
        path, overrides, ..
    }) = slot.get(0, 0)
    else {
        panic!("the armor over its prefab");
    };
    assert_eq!(path, armor);
    let (wire, state) = &overrides[0];
    let state = ComponentView::parse_delta(*wire, state).unwrap();
    let paid = match state.get(0, 3) {
        Some(Val::Obj(time)) => time.get(0, 0).cloned(),
        _ => None,
    };
    assert_eq!(paid, Some(Val::I64(end)));

    // The Master, whose primary club it is: the armor's T1 buff, 2.5 % less damage taken.
    assert!((damage_taken(&f) - before + 0.025).abs() < 1e-6);

    // Taken up it gives nothing, and what was paid is gone: set down again, it costs the rent again.
    let asked = |f: &mut Fixture, event: FixtureEvent| {
        (f.host).club_fixture_event(&mut f.store, SessionId(MASTER), 9, event, &blueprints);
        vault(&clubs)
    };
    let (kind, index) = (kind::COMBAT, 0);
    assert_eq!(asked(&mut f, FixtureEvent::Remove { kind, index }), 482);
    assert!((damage_taken(&f) - before).abs() < 1e-6);
    assert_eq!(asked(&mut f, place), 482 - 68);

    // Its next tier is taller. The Union stands there, so it's not built, and nothing is paid.
    let armor = |f: &mut Fixture| {
        let stored = f.store.clubs().live().unwrap();
        let of_club = stored.iter().find(|record| record.club.id == club).unwrap();
        let rows = of_club.fixtures.fixtures.clone();
        rows.into_iter().find(|row| row.slot == 2).unwrap()
    };
    let more = ClubChange::Fixture(FixtureChange::Clubits {
        club,
        delta: 1_586,
        cap: None,
    });
    let changes = vec![more];
    (f.store.clubs())
        .write(Actor::server(), None, &changes)
        .unwrap();
    let plan = Plan {
        changes,
        ..Plan::default()
    };
    clubs.write().unwrap().apply(&plan);
    let [x, y, z] = armor(&mut f).place.expect("it stands").at;
    let union = FixtureEvent::Place {
        kind: 0,
        index: 0,
        slot: 1,
        site: FixtureSite::At([x, y + 1, z], 0),
    };
    assert_eq!(asked(&mut f, union), 2_000);
    assert_eq!(asked(&mut f, FixtureEvent::LevelUp { slot: 2 }), 2_000);
    assert_eq!(armor(&mut f).tier, 0);
    asked(&mut f, FixtureEvent::Remove { kind: 0, index: 0 });
    assert_eq!(
        asked(&mut f, FixtureEvent::LevelUp { slot: 2 }),
        2_000 - 1_540
    );
    let built = armor(&mut f);
    assert_eq!((built.tier, built.paid_until), (1, end));
    assert!((damage_taken(&f) - before + 0.05).abs() < 1e-6);

    // Who is kicked while online has it no more.
    assert!((taken_by(&f, MEMBER) - before + 0.05).abs() < 1e-6);
    let target = member;
    ask(&mut f, master, Command::Kick { club, target });
    let badge = f.host.club_badge(member);
    f.host.club_badge_changed(member, &badge);
    assert!((taken_by(&f, MEMBER) - before).abs() < 1e-6);
}

/// The heroes of [`hero_content`]: three the Rally draws and one only a Repose of Heroes does,
/// each with its adventure and stay.
const HEROES: [(&str, f32, f64); 4] = [
    ("npc/fixtures/adventure_boot_muddy", 8.0, 86_400.0),
    ("npc/fixtures/adventure_foxspirit_celestial", 4.0, 43_200.0),
    ("npc/fixtures/adventure_mimic_chaoschestgold", 1.0, 3_600.0),
    ("npc/fixtures/adventure_giant_radiant", 0.0, 21_600.0),
];

/// The placeholder content with [`HEROES`]: their `club/adventure_npcs` weights and their 0x336
/// (an adventure each, the banish's 200). Also their club adventures (category 2, one boss each,
/// 300 experience, at most 5 held and 20 a day), as the install holds them.
fn hero_content() -> libretrv_world::WorldContent {
    use libretrv_content::tables::{Activity, AdventureSource, Objective};
    let mut content = Arc::unwrap_or_clone(tables::placeholder());
    let mut book = (*content.activities).clone();
    for (prefab, rally, stay) in HEROES {
        let id = format!("adv_{}", prefab.rsplit('_').next().unwrap());
        let weights = vec![
            ("placeable/fixture/dormitory".to_owned(), vec![2.0; 3]),
            (
                libretrv_world::club_heroes::RALLY.to_owned(),
                vec![rally; 3],
            ),
        ];
        book.heroes.insert(prefab.to_owned(), weights);
        let source = AdventureSource {
            pool: vec![(id.clone(), 0.0)],
            rotation: stay,
            cost: 200,
            ..AdventureSource::default()
        };
        book.sources.insert(prefab.to_owned(), source);
        let activity = Activity {
            id: id.clone(),
            category: 2,
            experience: 300.0,
            duration: 64_800.0,
            objective: Objective {
                kind: "npckilled".into(),
                count: 1,
                tags: vec!["boss".into()],
                own: vec![vec![(1, vec![0x10, 2])]],
                ..Objective::default()
            },
            ..Activity::default()
        };
        book.by_id.insert(id, activity);
    }
    book.active_limits.insert(2, 5);
    book.daily_caps.insert(2, 20);
    content.activities = Arc::new(book);
    content
}

/// OpenTRV has the player choose where a fixture stands. Asked whether it may be placed at all, trvd
/// answers and changes nothing; set down, its blocks are kept from every tool and give nothing, and
/// no other goes over it, nor out of the player's reach.
#[test]
fn fixture_goes_where_chosen_and_stays_whole() {
    use libretrv_content::blueprint::{Colour, Voxel};
    use libretrv_world::club_fixtures::kind;

    use crate::world::host::FixtureBlueprints;
    use crate::world::net_event::{FixtureEvent, FixtureSite};

    let (mut f, [master, ..], club, world, _) = clubs_fixture();
    let mut to_master = join_in(&mut f, world, MASTER, master);
    let mut blueprints = FixtureBlueprints::default();
    for name in ["fixtures/fixture_adventure_01", "fixtures/fixture_vault_01"] {
        let stone = Voxel {
            pos: [0, 0, 0],
            block_type: 21,
            colour: Colour { r: 9, g: 9, b: 9 },
            flags: 0,
        };
        let blueprint = Blueprint {
            version: 5,
            origin: Some([0, 0, 0]),
            bounds: None,
            voxels: vec![stone],
            entities: Vec::new(),
        };
        let none = std::collections::HashSet::new();
        blueprints.insert(name.to_owned(), Arc::new(blueprint), none);
    }
    let clubs = Arc::clone(f.host.clubs.as_ref().unwrap());
    let placed = |slot: u32| {
        let book = clubs.read().unwrap();
        book.club(club).unwrap().fixtures.owned[&slot].place
    };
    let mut asked = |f: &mut Fixture, slot: u32, site: FixtureSite| {
        let place = FixtureEvent::Place {
            kind: kind::BASE,
            index: 0,
            slot,
            site,
        };
        drain(&mut to_master);
        (f.host).club_fixture_event(&mut f.store, SessionId(MASTER), 9, place, &blueprints);
        let answer = drain(&mut to_master).iter().find_map(|message| {
            let event = wire::WorldNetEvent::from_raw(message).ok()?;
            let params = net_event::parse_params(&event.params.bytes).ok()?;
            (event.event_name == net_event::STARTED_PLACEMENT).then_some(params)
        });
        matches!(answer.as_deref(), Some([Param::Uint(1)]))
    };

    assert!(asked(&mut f, 0, FixtureSite::Unchosen));
    assert_eq!(placed(0), None);

    let instance = f.host.registry().instance(world).unwrap();
    let feet = instance.player(SessionId(MASTER)).unwrap().position;
    let [x, y, z] = [feet.x, feet.y, feet.z].map(|v| v.floor() as i32);
    let far = FixtureSite::At([x + 40, y, z], 1);
    assert!(!asked(&mut f, 0, far) && placed(0).is_none());
    let underfoot = FixtureSite::At([x, y, z], 1);
    assert!(!asked(&mut f, 0, underfoot) && placed(0).is_none());
    let site = FixtureSite::At([x + 3, y, z], 1);
    assert!(asked(&mut f, 0, site));
    let place = placed(0).expect("placed where it was chosen");
    assert_eq!((place.at, place.turns), ([x + 3, y, z], 1));

    let instance = f.host.registry().instance(world).unwrap();
    let cell = instance.cell_at(BlockPos::new(x + 3, y, z), true).unwrap();
    let marks = libretrv_world::PROTECTED_CELL_BIT | libretrv_world::NO_ITEM_CELL_BIT;
    let word = 0x09_0909 | 1 << 27 | marks;
    assert_eq!(cell.data, word, "its own colour and turn");
    assert!(!asked(&mut f, 1, site) && placed(1).is_none());
    // The place it asks for was still free when its player began to choose.
    assert!(asked(&mut f, 1, FixtureSite::At([x - 3, y, z], 1)));
    assert_eq!(placed(1).map(|place| place.index), Some(1));

    // What was dug out of it before that was barred is back when its world is loaded.
    let gone = [libretrv_world::BlockChange {
        pos: BlockPos::new(x + 3, y, z),
        block: Block::Air,
    }];
    let server = Actor::server();
    (f.host
        .registry
        .admin_stamp(&mut f.store, server, world, &gone, None))
    .unwrap();
    f.host.mend_fixtures(club, world, &blueprints);
    let instance = f.host.registry().instance(world).unwrap();
    let cell = instance.cell_at(BlockPos::new(x + 3, y, z), true).unwrap();
    assert_eq!(cell.data, word);
}

/// Each thing done with a club's fixtures asks for its own right: the Captain's rank has none of them, is
/// refused, may once it's given the right, online and in the club's world, and no more once it's taken. Who
/// isn't of the club is refused them all.
#[test]
fn each_fixture_request_asks_for_its_right() {
    use libretrv_content::blueprint::{Colour, Voxel};
    use libretrv_store::{ClubChange, FixtureChange};
    use libretrv_world::club_fixtures::{FixtureRefusal, Request, plan};
    use libretrv_world::clubs::Plan;

    use crate::world::host::FixtureBlueprints;
    use crate::world::net_event::{FixtureEvent, FixtureSite};

    let (mut f, [master, captain, _], club, world, _) = clubs_fixture();
    let visitor = f.account("Zqvisitor");
    join_in(&mut f, world, MEMBER, captain);
    join_in(&mut f, world, VISITOR, visitor);
    let clubs = Arc::clone(f.host.clubs.as_ref().unwrap());
    let funded = vec![ClubChange::Fixture(FixtureChange::Clubits {
        club,
        delta: 1_000,
        cap: None,
    })];
    (f.store.clubs())
        .write(Actor::server(), None, &funded)
        .unwrap();
    clubs.write().unwrap().apply(&Plan {
        changes: funded,
        ..Plan::default()
    });
    let mut blueprints = FixtureBlueprints::default();
    for name in ["fixtures/fixture_vault_01", "fixtures/fixture_vault_02"] {
        let blueprint = Blueprint {
            version: 5,
            origin: Some([0, 0, 0]),
            bounds: None,
            voxels: vec![Voxel {
                pos: [0, 0, 0],
                block_type: 21,
                colour: Colour { r: 9, g: 9, b: 9 },
                flags: 0,
            }],
            entities: Vec::new(),
        };
        let none = std::collections::HashSet::new();
        blueprints.insert(name.to_owned(), Arc::new(blueprint), none);
    }
    let held = || clubs.read().unwrap().club(club).unwrap().fixtures.clone();
    let give = |f: &mut Fixture, permission: Permission, on: bool| {
        let command = Command::SetRankPermission {
            club,
            rank: 4,
            permission: permission.id(),
            on,
        };
        ask(f, master, command);
    };
    let (kind, index, slot) = (0, 0, 1);
    let place = FixtureEvent::Place {
        kind,
        index,
        slot,
        site: FixtureSite::Ahead,
    };
    let steps = [
        (Permission::FixtureAddRemove, place),
        (
            Permission::FixturePurchaseUpgrade,
            FixtureEvent::LevelUp { slot },
        ),
        (
            Permission::FixtureAddRemove,
            FixtureEvent::Remove { kind, index },
        ),
    ];
    for (right, event) in steps {
        let before = held();
        for session in [VISITOR, MEMBER] {
            (f.host).club_fixture_event(&mut f.store, SessionId(session), 9, event, &blueprints);
            assert_eq!(held(), before, "{event:?} without {right:?}");
        }
        give(&mut f, right, true);
        (f.host).club_fixture_event(&mut f.store, SessionId(MEMBER), 9, event, &blueprints);
        assert_ne!(held(), before, "{event:?} with {right:?}");
        give(&mut f, right, false);
    }
    // Those that need more around them, by the plan alone.
    let armor = "placeable/fixture/armor".to_owned();
    let asked = [
        (
            Permission::FixturePurchaseUpgrade,
            Request::Buy { prefab: armor },
        ),
        (
            Permission::FixturePurchaseUpgrade,
            Request::Pay { kind, index },
        ),
        (Permission::FixtureInteract, Request::Stand),
    ];
    for (right, request) in asked {
        for (on, by) in [(false, visitor), (false, captain), (true, captain)] {
            give(&mut f, right, on);
            let refused = plan(&clubs.read().unwrap(), club, by, &request, 0).err();
            let for_rank = refused == Some(FixtureRefusal::InsufficientPrivilege);
            assert_eq!(
                for_rank, !on,
                "{request:?} with {right:?} {on}: {refused:?}"
            );
        }
    }
}

/// A club's Rally of Heroes, placed: three points where its blueprint has them. A Member's use is refused (its rank lacks ControlNPC). The Master's
/// summons a hero into each point at once (kept by the club, its f20 and the store, standing on
/// its point, each row told to the world). A hero's adventure taken by the Member is its club's
/// to its completion. A banish frees its point. At the stays' end new heroes come by themselves.
#[test]
fn rally_holds_three_heroes() {
    use libretrv_world::adventures::Event;
    use libretrv_world::club_heroes::{point_of, turned};

    use crate::protocol::clubs::{ADVENTURES, CLUB_CLASS, club_notice, club_object};
    use crate::world::net_event::{FixtureEvent, FixtureSite};

    let (mut f, [master, member, _], club, world, _) = clubs_fixture_over(Arc::new(hero_content()));
    let mut to_master = join_in(&mut f, world, MASTER, master);
    let mut to_member = join_in(&mut f, world, MEMBER, member);
    drain(&mut to_master);
    drain(&mut to_member);
    let (posts, mut posted) = tokio::sync::mpsc::unbounded_channel();

    // It has no points until it stands, then those of its tier, turned as it is.
    let points_of = |f: &Fixture| -> BTreeMap<u8, (BlockPos, i64)> {
        let instance = f.host.registry().instance(world).unwrap();
        let points = instance.objects().filter_map(|object| {
            let entity = i64::try_from(object.entity?.0).ok()?;
            Some((point_of(&object.path)?, (object.cell, entity)))
        });
        points.collect()
    };
    assert!(points_of(&f).is_empty());
    let floor = libretrv_content::blueprint::Voxel {
        pos: [0, 0, 0],
        block_type: 21,
        colour: libretrv_content::blueprint::Colour { r: 9, g: 9, b: 9 },
        flags: 0,
    };
    let blueprint = Blueprint {
        version: 5,
        origin: Some([0, 0, 0]),
        bounds: None,
        voxels: vec![floor],
        entities: Vec::new(),
    };
    let mut blueprints = crate::world::host::FixtureBlueprints::default();
    let name = "fixtures/fixture_adventure_01".to_owned();
    blueprints.insert(name, Arc::new(blueprint), std::collections::HashSet::new());
    let base = libretrv_world::club_fixtures::kind::BASE;
    let place = FixtureEvent::Place {
        kind: base,
        index: 0,
        slot: 0,
        site: FixtureSite::Ahead,
    };
    f.host
        .club_fixture_event(&mut f.store, SessionId(MASTER), 9, place, &blueprints);
    let clubs = Arc::clone(f.host.clubs.as_ref().unwrap());
    let found = clubs.read().unwrap().club(club).unwrap().clone();
    let placed = found.fixtures.owned[&0].place.expect("the Rally placed");
    let points = points_of(&f);
    assert_eq!(points.len(), 3);
    let data = f.host.registry().content().data.clubs().heroes.clone();
    let [x, y, z] = turned(data.points[0][1], placed.turns);
    let [px, py, pz] = placed.at;
    assert_eq!(points[&1].0, BlockPos::new(px + x, py + y, pz + z));
    drain(&mut to_master);
    drain(&mut to_member);
    f.host.set_club_posts(posts);

    // A Member's rank lacks ControlNPC.
    f.host
        .world_interaction(&mut f.store, SessionId(MEMBER), points[&1].1, 7);
    let refused = club_notice("$ClubUI_FixtureFailure_InsufficientPrivilege", &[]);
    let cancel = protocol::cancel_interaction(40 + MEMBER, 7);
    assert_eq!(drain(&mut to_member), [cancel, refused]);
    drain(&mut to_master);

    // The Master's use fills every point: three heroes of the Rally's weights.
    f.host
        .world_interaction(&mut f.store, SessionId(MASTER), points[&1].1, 8);
    let heroes = clubs.read().unwrap().club(club).unwrap().heroes.clone();
    let summoned = (club, 33, master.0, -1);
    assert_eq!(logs_posted(&mut posted), [summoned; 3], "log 33 a hero");
    let drawn: BTreeSet<&str> = heroes.values().map(|hero| hero.prefab.as_str()).collect();
    let rallied = HEROES[..3].iter().map(|(prefab, ..)| *prefab);
    assert_eq!(drawn, rallied.collect::<BTreeSet<_>>());
    assert!(heroes.values().all(|hero| hero.summoner == Some(master)));
    let stored = f.store.clubs().live().unwrap();
    let stored = stored.iter().find(|record| record.club.id == club).unwrap();
    assert_eq!(stored.heroes.len(), 3);
    let instance = f.host.registry().instance(world).unwrap();
    let standing: BTreeMap<String, (BlockPos, i64)> = (instance.objects())
        .filter(|object| object.path.starts_with("npc/fixtures/"))
        .map(|object| {
            let entity = i64::try_from(object.entity.unwrap().0).unwrap();
            (object.path.clone(), (object.cell, entity))
        })
        .collect();
    for (slot, hero) in &heroes {
        assert_eq!(standing[&hero.prefab].0, points[slot].0, "on its point");
    }
    let [_, _, _, service] = instance.club_world_services().unwrap();
    let to_member_now = drain(&mut to_member);
    assert_eq!(deltas(&to_member_now, service.0, ADVENTURES).len(), 3);
    let book = clubs.read().unwrap();
    let state = club_object(book.club(club).unwrap(), book.data(), |_| true, 0);
    drop(book);
    let view = libretrv_entity::ObjectView::parse(CLUB_CLASS, &state).unwrap();
    let Some(Val::List(infos)) = view.get(0, 20) else {
        panic!("f20");
    };
    assert_eq!(infos.len(), 3);
    let board = f.host.hero_entry_body(SessionId(MEMBER)).unwrap();
    assert_eq!((board.0, board.1), (service.0, ADVENTURES));

    // Every point holds a hero now.
    f.host
        .world_interaction(&mut f.store, SessionId(MASTER), points[&0].1, 9);
    let full = club_notice("$ClubUI_FixtureFailure_HasAdventureNpc", &[]);
    assert!(drain(&mut to_master).contains(&full));

    // The Member takes the point-1 hero's adventure, its club's to its completion.
    let hero = &heroes[&1];
    let id = format!("adv_{}", hero.prefab.rsplit('_').next().unwrap());
    let giver = standing[&hero.prefab].1;
    f.host
        .request_adventure(&mut f.store, SessionId(MEMBER), &id, giver);
    let tags = ["boss".to_owned()];
    let kill = Event::Killed {
        prefab: "npc/boss",
        tags: &tags,
    };
    f.host.adventure_event(SessionId(MEMBER), &kill);
    f.host.follow_adventures(&mut f.store);
    let adventurer = f.host.members[&SessionId(MEMBER)]
        .quests
        .as_ref()
        .map(|ledger| ledger.record().clone());
    let held = adventurer.unwrap().held;
    let taken = held.iter().find(|held| held.id == id).unwrap();
    assert!(taken.done);
    assert_eq!(taken.club, club.0);

    // The Master banishes it: refused while the vault lacks its 200 Clubits (part E's vault);
    // paid, its point is free, its spawn gone.
    drain(&mut to_master);
    f.host.banish_hero(&mut f.store, SessionId(MASTER), 1);
    let short = club_notice("$ClubUI_FixtureFailure_InsufficientCurrency", &[]);
    assert!(drain(&mut to_master).contains(&short));
    assert_eq!(clubs.read().unwrap().club(club).unwrap().heroes.len(), 3);
    let funded = vec![libretrv_store::ClubChange::Fixture(
        libretrv_store::FixtureChange::Clubits {
            club,
            delta: 250,
            cap: None,
        },
    )];
    (f.store.clubs())
        .write(Actor::server(), None, &funded)
        .unwrap();
    let plan = libretrv_world::clubs::Plan {
        changes: funded,
        ..libretrv_world::clubs::Plan::default()
    };
    clubs.write().unwrap().apply(&plan);
    f.host.banish_hero(&mut f.store, SessionId(MASTER), 1);
    let found = clubs.read().unwrap().club(club).unwrap().clone();
    assert_eq!(found.fixtures.clubits, 50);
    assert_eq!(logs_posted(&mut posted), [(club, 34, master.0, 200)]);
    // The others keep their places, by which the window banishes.
    let state = {
        let book = clubs.read().unwrap();
        club_object(&found, book.data(), |_| true, 0)
    };
    let view = libretrv_entity::ObjectView::parse(CLUB_CLASS, &state).unwrap();
    let Some(Val::List(infos)) = view.get(0, 20) else {
        panic!("f20");
    };
    let names = infos.iter().map(|info| match info {
        Val::Obj(info) => info.get(0, 0).cloned(),
        _ => None,
    });
    let named = |slot: u8| Some(Val::Str(found.heroes[&slot].prefab.clone()));
    let names: Vec<Option<Val>> = names.collect();
    assert_eq!(
        (names.len(), &names[0], &names[2]),
        (3, &named(0), &named(2))
    );
    assert!(
        names[1]
            .as_ref()
            .is_none_or(|name| *name == Val::Str(String::new()))
    );
    let heroes = found.heroes;
    assert_eq!(heroes.keys().copied().collect::<Vec<_>>(), [0, 2]);
    let instance = f.host.registry().instance(world).unwrap();
    assert!(instance.objects().all(|object| object.path != hero.prefab));
    assert_eq!(
        instance
            .object_at(points[&1].0)
            .map(|object| object.path.as_str()),
        Some(libretrv_world::club_heroes::point_path(1).as_str())
    );

    // The stays end: new heroes come by themselves into every point.
    let later = Instant::now() + Duration::from_secs(2 * 86_400);
    f.host.heroes_leave(&mut f.store, later);
    let heroes = clubs.read().unwrap().club(club).unwrap().heroes.clone();
    assert_eq!(heroes.len(), 3);
    assert!(heroes.values().all(|hero| hero.summoner.is_none()));

    // Holding heroes, it is not taken up (code 6).
    drain(&mut to_master);
    let remove = FixtureEvent::Remove {
        kind: base,
        index: 0,
    };
    f.host
        .club_fixture_event(&mut f.store, SessionId(MASTER), 9, remove, &blueprints);
    let code = [Param::Int(6)];
    let refused = crate::protocol::clubs::fixture_answer(9, net_event::REMOVE_FIXTURE, &code);
    assert!(drain(&mut to_master).contains(&refused));
    let found = clubs.read().unwrap().club(club).unwrap().clone();
    assert!(found.fixtures.owned[&0].place.is_some(), "still placed");
}

/// Board 1100 ranks clubs, not players. Each goes by the sum of its 50 best members' power
/// ranks (wiki). A member's is the class's whose rank rose last, or its live class's in a
/// world. An invite's is none. The answer's f10 is set and its own row is the asker's
/// primary club's.
#[test]
fn board_1100_ranks_top_fifty() {
    use libretrv_content::tables::{Board, BoardSource, LeaderboardTable};
    let board = |id, reset, source| Board {
        id,
        name: String::new(),
        reset,
        contest_only: false,
        tracking: 0,
        source,
    };
    let classes =
        (0..18).map(|class| board(1000 + class, 0, BoardSource::PowerRankClass { class }));
    let mut boards: Vec<Board> = classes.collect();
    boards.push(board(1100, 2, BoardSource::ClubPowerRank));
    let mut content = (*tables::placeholder()).clone();
    content.leaderboards = LeaderboardTable {
        boards: boards.into_iter().map(|b| (b.id, b)).collect(),
    };
    let (mut f, [master, member, captain], crew, _, _) = clubs_fixture_over(Arc::new(content));
    let club_id = |name: &str| {
        let clubs = f.host.clubs.as_ref().unwrap().read().unwrap();
        clubs.clubs().find(|club| club.name == name).unwrap().id
    };
    let vault = club_id("Zq Vault");
    // A club of 52 members, power ranks 1 to 52: its best 50 count, 3 to 52.
    let made = NewClub {
        name: "Zq Many".to_owned(),
        kind: 0,
        creator: captain,
        primary: false,
        position: 2,
        joined_at: 1_000,
        template: 1,
    };
    let many = f
        .store
        .clubs()
        .create(Actor::server(), &made)
        .unwrap()
        .club
        .id;
    let mut scores = vec![(captain, 1, 1.0)];
    let mut rows = Vec::new();
    for n in 2..=52 {
        let account = f.account(&format!("Zqmany{n}"));
        rows.push(libretrv_store::ClubChange::Member(MemberRow {
            club: many,
            account,
            name: None,
            rank: 3,
            joined_at: 1_000,
            join_chat: true,
            position: 0,
            primary: true,
            power_rank: 0,
            last_online: None,
        }));
        scores.push((account, n, f64::from(u8::try_from(n).unwrap())));
    }
    // An invite's power rank counts for no club.
    let invited = f.account("Zqinvited");
    rows.push(libretrv_store::ClubChange::Member(MemberRow {
        club: crew,
        account: invited,
        name: None,
        rank: 1,
        joined_at: 1_000,
        join_chat: true,
        position: 3,
        primary: false,
        power_rank: 0,
        last_online: None,
    }));
    scores.push((invited, 1, 9_000.0));
    f.store.clubs().write(Actor::server(), None, &rows).unwrap();
    // The Member's class whose power rank rose last counts, not its best.
    scores.push((member, 1, 400.0));
    scores.push((member, 2, 250.0));
    let stored: Vec<_> = scores
        .into_iter()
        .map(|(account, at, score)| {
            let class = 1000 + (at % 18);
            let row = libretrv_store::Score {
                board: class,
                period_ends: 0,
                score,
                at,
            };
            (account, vec![row])
        })
        .collect();
    f.store.metrics().upsert(&[], &stored).unwrap();
    let data = f.host.registry().content().data.clubs().clone();
    let book = Book::load(&mut f.store, data).unwrap();
    *f.host.clubs.as_ref().unwrap().write().unwrap() = book;

    // The Master asks from the hub: its live power rank is its.
    let (mut to_master, _) = f.join(MASTER, master, 41);
    drain(&mut to_master);
    let live = f.host.registry.power_rank(SessionId(MASTER)).unwrap() as f64;
    let asked = net_event::BoardRequest {
        board: 1100,
        ask: net_event::BoardAsk::Page(1, 10),
        request: 500,
    };
    f.host
        .board(&mut f.store, SessionId(MASTER), asked, Instant::now());
    let answers = drain(&mut to_master).into_iter();
    let mut answers = answers.filter(|m| m.type_id == wire::WorldLeaderboardEntries::TYPE_ID);
    let answer = wire::WorldLeaderboardEntries::from_raw(&answers.next().unwrap()).unwrap();
    let many_score: f64 = (3..=52).map(f64::from).sum();
    // The Master's live rank, the Member's last-risen 250 and the Captain's 1; the vault club
    // holds the same three and ties, the lower id first, its rank shared.
    let crew_score = live + 250.0 + 1.0;
    assert!(crew_score < many_score, "the test's clubs rank apart");
    let row = |club: ClubId, score: f64, (position, rank): (u8, u8), name: &str| {
        let mut row = vec![u8::try_from(club.0 * 2).unwrap()];
        row.extend(score.to_le_bytes());
        row.extend([position * 2, rank * 2, u8::try_from(name.len()).unwrap()]);
        row.extend(name.as_bytes());
        row
    };
    let mut records = 3u32.to_le_bytes().to_vec();
    records.extend(row(many, many_score, (1, 1), "Zq Many"));
    records.extend(row(crew, crew_score, (2, 2), "Zq Crew"));
    records.extend(row(vault, crew_score, (3, 2), "Zq Vault"));
    assert_eq!(answer.records.expose(), &records);
    // The ids are clubs: the own row is the Master's primary club's.
    assert_eq!(answer.unknown_10, Some(true));
    assert_eq!((answer.unknown_4, answer.unknown_7), (Some(3), Some(2)));
    assert_eq!(
        answer.unknown_6.map(libretrv_codec::F64Bits::to_f64),
        Some(crew_score)
    );

    // A player off the public boards takes no club with its number off them.
    let off = libretrv_store::Shows {
        profile: false,
        off_boards: true,
        ..libretrv_store::Shows::default()
    };
    f.store.visibility().choose(AccountId(crew.0), off).unwrap();
    let (_, rows) = f.host.api_ranking(&mut f.store, 1100, false).unwrap();
    assert!(rows.iter().any(|row| row.id == crew.0), "{rows:?}");
}

/// Club Power Rank's weekly contest (data/leaderboards.yaml) pays its tier, the "Club Leader
/// Aquamarine" claim, once the week ends to a member whose primary club placed within the cut.
/// It pays no one who holds only an invite or joined after the end.
#[test]
fn rank_contest_pays_members() {
    use crate::world::content::{Catalog, PlayerBuilder, StoreData};
    use libretrv_content::tables::{Board, BoardSource, Claim, Claims, LeaderboardTable};
    use libretrv_entity::ObjectBuilder;
    const WEDNESDAY: i64 = 1_793_793_600_000;
    const MONDAY: i64 = 1_794_222_000_000;
    const KEY: &str = "club_leaderboard_title";
    let board = |id, reset, source| Board {
        id,
        name: String::new(),
        reset,
        contest_only: false,
        tracking: 0,
        source,
    };
    let classes =
        (0..18).map(|class| board(1000 + class, 0, BoardSource::PowerRankClass { class }));
    let mut boards: Vec<Board> = classes.collect();
    boards.push(board(1100, 0, BoardSource::ClubPowerRank));
    // A weekly board, whose period's end the contests pay at, as the install's do.
    let metric = libretrv_content::tables::player_metric("TotalPrestigeLevels").unwrap();
    let weekly = board(50000, 2, BoardSource::PlayerMetric { metric });
    boards.push(Board {
        tracking: 1,
        ..weekly
    });
    let mut content = (*tables::placeholder()).clone();
    content.leaderboards = LeaderboardTable {
        boards: boards.into_iter().map(|b| (b.id, b)).collect(),
    };
    let claim = Claim {
        kind: "ClaimPrefab".into(),
        object: ObjectBuilder::new("claimprefab").unwrap().encode(),
        ..Claim::default()
    };
    content.claims = Claims::from_claims([(KEY.to_owned(), claim)]);
    let (mut f, [master, member, _], crew, _, _) = clubs_fixture_over(Arc::new(content));
    let invited = f.account("Zqinvited");
    let late = f.account("Zqlate");
    let joined = |account, rank, joined_at| {
        libretrv_store::ClubChange::Member(MemberRow {
            club: crew,
            account,
            name: None,
            rank,
            joined_at,
            join_chat: true,
            position: 3,
            primary: rank > 1,
            power_rank: 0,
            last_online: None,
        })
    };
    let changes = [
        joined(invited, 1, 1_000),
        joined(late, 4, MONDAY / 1_000 + 1),
    ];
    f.store
        .clubs()
        .write(Actor::server(), None, &changes)
        .unwrap();
    let ranks = [(member, 250.0), (invited, 9_000.0), (late, 9_000.0)];
    let stored: Vec<_> = (ranks.into_iter())
        .map(|(account, score)| {
            let row = libretrv_store::Score {
                board: 1001,
                period_ends: 0,
                score,
                at: 1,
            };
            (account, vec![row])
        })
        .collect();
    f.store.metrics().upsert(&[], &stored).unwrap();
    let data = f.host.registry().content().data.clubs().clone();
    let book = Book::load(&mut f.store, data).unwrap();
    *f.host.clubs.as_ref().unwrap().write().unwrap() = book;
    f.host
        .registry
        .set_wall_clock(Instant::now(), WEDNESDAY - 21 * 86_400_000);
    let content = Arc::clone(f.host.registry().content());
    let players = PlayerBuilder::synthetic();
    let catalog = Catalog::load(class_page(), StoreData::builtin(), &content, &players);
    f.host.set_catalog(Arc::new(catalog.unwrap()));
    // The shipped contests name no board of Power Rank; one that did would pay by it.
    let file = format!(
        "{{daily: [], weekly: [1100], first_week: 0, weeks: [[]], \
         rewards: [{{boards: [1100], tiers: [[{KEY}, 1, 10, 5000]]}}]}}"
    );
    let file = serde_norway::from_str(&file).unwrap();
    let contests = Contests::of(&file, &content.leaderboards, &content.claims, |_| None);
    assert_eq!(contests.boards(), BTreeSet::from([1100]), "listed weekly");
    f.host.set_contests(&mut f.store, Some(Arc::new(contests)));
    f.host.registry.set_wall_clock(Instant::now(), WEDNESDAY);
    let joined = [(MEMBER, member), (CAPTAIN, invited), (VISITOR, late)];
    for (session, account) in joined {
        let (mut to, _) = f.join(session, account, 40 + session);
        drain(&mut to);
    }
    let at = |f: &mut Fixture, ms| {
        f.host.registry.set_wall_clock(Instant::now(), ms);
        for _ in 0..4 {
            f.host.think(&mut f.store, Instant::now());
        }
    };
    at(&mut f, MONDAY + 1_000);
    let paid = |f: &mut Fixture, account| {
        let rows = f.store.claims().list(account).unwrap().into_iter();
        rows.filter_map(|row| row.template).collect::<Vec<_>>()
    };
    assert_eq!(
        paid(&mut f, member),
        [KEY],
        "the last week alone, then the grace"
    );
    at(&mut f, MONDAY + 62_000);
    assert_eq!(paid(&mut f, member), [KEY, KEY]);
    assert!(paid(&mut f, invited).is_empty(), "an invite places no one");
    assert!(paid(&mut f, late).is_empty(), "joined after the week's end");
    assert!(paid(&mut f, master).is_empty(), "paid at its own join");
}

/// A terraformer turns a zone of a club's world of template 2 as a capture showed (event 1's
/// hex). Its pick sends the area's map columns as they stand. Its countdown's end sends
/// `Cancel`, the whole definition with a fixed zone of the objective appended on the hex, and
/// the item's take, in that order. Then the despawn of the object in the zone. The edit in the
/// zone goes and the one beside the spawn stays. The area's columns go again made anew while
/// the ground past it stays. The stored zone, and its ground, survive the world's restart.
#[test]
fn terraformer_changes_zone() {
    use libretrv_content::tables::{ItemCatalog, ItemDef};
    use libretrv_store::TerraformRow;
    use libretrv_world::terraform;
    use libretrv_world::zones::{Hex, Placement};
    use libretrv_world::{BlockChange, ItemStack, ObjectSpec};

    const TERRAFORMER: &str = "item/terraforming/zq_peaceful_plains";
    const OBJECTIVE: &str = "scenario/objective/home/peaceful_plains";
    const OBJECT: &str = "placeable/deco/placeholder_plant";
    // The backpack's index, field 4 of the observed item RPCs.
    const BAG: u32 = 203;
    // Every terraformer of 103-475 names one of the data's objectives (inst, 33).
    assert_eq!(terraform::objectives().count(), 33);
    let items = ItemCatalog::from_items(vec![ItemDef {
        category: "Items".into(),
        terraform: Some(OBJECTIVE.into()),
        ..ItemDef::new(TERRAFORMER)
    }]);
    let mut content = Arc::unwrap_or_clone(tables::placeholder()).with_items(items);
    // The install's water, kind 19.
    let material = libretrv_content::tables::PlacementMaterial {
        block_type: 19,
        flags: 0,
        value: 0,
    };
    let water = libretrv_content::tables::PlaceableItem {
        path: "placeable/block/gameplay/water".into(),
        material,
        places: None,
        record: Vec::new(),
    };
    let water = libretrv_content::tables::PlaceableItems { items: vec![water] };
    content.blocks = content.blocks.clone().with_items(&water).unwrap();
    let water = content.blocks.item_block(&water.items[0].path).unwrap();
    let (mut f, [master, ..], club, world, _) = clubs_fixture_of(Arc::new(content), 2);
    let mut to_master = join_in(&mut f, world, MASTER, master);
    let (posts, mut posted) = tokio::sync::mpsc::unbounded_channel();
    f.host.set_club_posts(posts);
    let grant = [ItemStack::new(TERRAFORMER, 1)];
    (f.host)
        .grant_items(
            &mut f.store,
            Actor::server(),
            "test",
            master,
            &grant,
            "test",
        )
        .unwrap();
    let held = |f: &Fixture| {
        let inventory = f.host.registry().inventory(SessionId(MASTER)).unwrap();
        let mut items = inventory.items();
        let found = items.find(|(_, _, slot)| slot.item.prefab == TERRAFORMER);
        found.map(|(_, _, slot)| i64::try_from(slot.item.id.0).unwrap())
    };
    let item = held(&f).unwrap();

    // Event 1's hex, q -1 r 0 on ring 1, the Sea of Deep Regret: an edit and an object in its
    // zone, the admin's, and the Master's edit beside the spawn, in the origin's zone.
    // Its key, (r << 16) | (q & 0xFFFF), as the client sent it.
    let (hex, key) = (Hex::new(-1, 0), 0x0000_FFFF);
    let site = f.host.registry.terraform_site(SessionId(MASTER), item, key);
    let area = site.unwrap().site.area;
    let instance = f.host.registry().instance(world).unwrap();
    let zones = instance.club_template().unwrap().zone_grid(club);
    let [sx, sz] = zones.site(hex).map(|at| at.floor() as i32);
    assert!(area.holds(&zones, sx, sz) && area.holds(&zones, sx + 2, sz));
    let origin_of = |x: i32, z: i32| [x.div_euclid(16) * 16, z.div_euclid(16) * 16];
    let in_zone = origin_of(sx, sz);
    let far = zones.site(Hex::new(3, -2)).map(|at| at.floor() as i32);
    let far = origin_of(far[0], far[1]);
    assert!(area.columns.contains(&in_zone) && !area.columns.contains(&far));

    // A fixture its club placed (part E's, a stamped blueprint) by its origin in the zone refuses
    // the terraform; taken up, it no longer does.
    let fixture = |place| {
        let row = libretrv_store::FixtureRow {
            club,
            slot: 2,
            prefab: "placeable/fixture/armor".to_owned(),
            tier: 0,
            paid_until: 0,
            place,
        };
        vec![libretrv_store::ClubChange::Fixture(
            libretrv_store::FixtureChange::Fixture(row),
        )]
    };
    let placed = libretrv_store::FixturePlace {
        kind: 1,
        index: 0,
        at: [sx, 90, sz],
        turns: 0,
        by: master,
    };
    let clubs = Arc::clone(f.host.clubs.as_ref().unwrap());
    for changes in [fixture(Some(placed)), fixture(None)] {
        let blocked = changes == fixture(Some(placed));
        (f.store.clubs())
            .write(Actor::server(), None, &changes)
            .unwrap();
        let plan = libretrv_world::clubs::Plan {
            changes,
            ..libretrv_world::clubs::Plan::default()
        };
        clubs.write().unwrap().apply(&plan);
        let site = f.host.registry.terraform_site(SessionId(MASTER), item, key);
        let refused = matches!(site, Err(terraform::TerraformRefusal::BlockedByFixture));
        assert_eq!(refused, blocked);
    }
    let block = {
        let content = f.host.registry().content();
        Block::Palette(content.blocks.ids_of_path(tables::PLACEHOLDER_BLOCKS[3])[0])
    };
    let stamped = BlockChange {
        pos: BlockPos::new(sx, 90, sz),
        block,
    };
    // Beside it water high over the ground, which falls.
    let spring = BlockChange {
        pos: BlockPos::new(sx - 1, 100, sz),
        block: Block::Palette(water),
    };
    let falls = BlockPos::new(sx - 1, 99, sz);
    let admin = Actor::Admin { uid: 1, pid: 1 };
    let stamp = (f.host.registry).admin_stamp(&mut f.store, admin, world, &[stamped, spring], None);
    assert_eq!(stamp.unwrap().changed, 2);
    for tick in 1..40 {
        let now = Instant::now() + Duration::from_millis(50 * tick);
        f.host.think(&mut f.store, now);
    }
    assert!(solid(&f, world, falls), "the water fell");
    let object = ObjectSpec {
        path: OBJECT.to_owned(),
        cell: BlockPos::new(sx + 2, 90, sz),
        rotation: 0,
        tilt: 0,
    };
    (f.host.registry).stand_object(&mut f.store, world, &object);
    let standing = |f: &Fixture| {
        let instance = f.host.registry().instance(world).unwrap();
        let mut objects = instance.objects();
        objects.find(|o| o.path == OBJECT).map(|o| o.entity)
    };
    assert!(standing(&f).is_some());
    let (beside, _) = beside_spawn(&f, world, 3);
    assert_eq!(place(&mut f, MASTER, beside), Ok(()));
    let ground = |f: &Fixture, origin: [i32; 2]| {
        let instance = f.host.registry().instance(world).unwrap();
        protocol::encoded_column(&instance.entry_column(origin, false).unwrap().unwrap())
    };
    let (zone_before, far_before) = (ground(&f, in_zone), ground(&f, far));
    // The map columns in `frames`, by origin.
    let columns = |frames: Vec<RawMessage>| -> BTreeMap<[i32; 2], RawMessage> {
        (frames.into_iter())
            .filter_map(|message| {
                let column = wire::WorldMapData::from_raw(&message).ok()?;
                Some(([column.x.unwrap_or(0), column.z.unwrap_or(0)], message))
            })
            .collect()
    };
    // An item RPC's item and name, on the terraformer's component.
    let item_rpc = |message: &RawMessage| -> Option<(i64, String)> {
        let event = wire::WorldNetEvent::from_raw(message).ok()?;
        let params = net_event::parse_params(&event.params.bytes).ok()?;
        let [item, name, component, ..] = params.as_slice() else {
            return None;
        };
        let component = component.as_i64()? == i64::from(net_event::TERRAFORMER_COMPONENT_ID);
        let name = String::from_utf8(name.as_text()?.to_vec()).ok()?;
        component.then_some((item.as_i64()?, name))
    };
    let definition_of = |message: &RawMessage| {
        let told = wire::World004dba16::from_raw(message).ok()?;
        let data = wire::WorldData {
            world_id: told.unknown_0,
            world: told.unknown_2?.expose().clone().into(),
            ..wire::WorldData::default()
        };
        reading::parse_world_data(&data.to_raw())
    };

    // The pick: the area's columns as they stand, on the map connection.
    drain(&mut to_master);
    drain(f.maps.get_mut(&MASTER).unwrap());
    f.host
        .set_zone_id(SessionId(MASTER), item, BAG, key)
        .unwrap();
    let told = drain(&mut to_master);
    assert!(
        told.iter()
            .all(|m| item_rpc(m).is_none() && definition_of(m).is_none())
    );
    let burst = columns(drain(f.maps.get_mut(&MASTER).unwrap()));
    let listed: BTreeSet<[i32; 2]> = area.columns.iter().copied().collect();
    assert_eq!(burst.keys().copied().collect::<BTreeSet<_>>(), listed);
    let entity = standing(&f).flatten();
    let entity = entity.expect("the object in the area was shown with its columns");

    // The countdown's end: `Cancel`, the definition, the take, then the despawn.
    let made = f
        .host
        .start_zone_change(&mut f.store, SessionId(MASTER), item, BAG);
    let made = made.unwrap().unwrap();
    // Its club's log: 11 WorldTerraformed by the player (part D's log).
    assert_eq!(logs_posted(&mut posted), [(club, 11, master.0, -1)]);
    let told = drain(&mut to_master);
    assert_eq!(
        item_rpc(&told[0]),
        Some((item, net_event::CANCEL.to_owned()))
    );
    let definition = definition_of(&told[1]).unwrap();
    let zones_told = &definition.scenario.zones;
    assert_eq!(
        zones_told.len(),
        3,
        "the template's two and the terraformed one"
    );
    let appended = &zones_told[2];
    assert_eq!(appended.rule.placement, Placement::Fixed);
    assert_eq!((appended.rule.a, appended.rule.b), (-1, 0));
    assert_eq!(appended.name, "$Objective_PeacefulFields");
    assert_eq!(appended.biome, "biome/homeworld/peacefulfield");
    assert_eq!(held(&f), None, "the terraformer used up");
    let at = protocol::placed_object_position(object.cell.to_array());
    let despawn = protocol::object_despawn(entity.0, at);
    let despawned = told.iter().position(|m| *m == despawn);
    assert!(
        despawned.is_some_and(|at| at > 2),
        "the take, then the despawn"
    );
    assert_eq!(made.zones.len(), 1);
    let instance = f.host.registry().instance(world).unwrap();
    let edits: Vec<BlockPos> = instance.edits().into_iter().map(|e| e.pos).collect();
    assert!(
        edits.contains(&beside) && !edits.contains(&stamped.pos),
        "{edits:?}"
    );
    assert!(!solid(&f, world, falls), "the fall went with its water");
    assert_eq!(standing(&f), None);
    assert!(
        f.store
            .objects()
            .list(world)
            .unwrap()
            .iter()
            .all(|o| o.path != OBJECT)
    );
    let row = TerraformRow {
        q: -1,
        r: 0,
        objective: format!("{OBJECTIVE}#2"),
        imported: false,
    };
    assert_eq!(f.store.worlds().terraforms(world).unwrap(), [row]);

    // The area's columns made anew; the ground past the area as it was.
    let again = columns(drain(f.maps.get_mut(&MASTER).unwrap()));
    assert_eq!(again.keys().copied().collect::<BTreeSet<_>>(), listed);
    let zone_after = ground(&f, in_zone);
    assert_ne!(zone_after, zone_before, "the zone's ground made anew");
    assert_ne!(again[&in_zone], burst[&in_zone]);
    assert_eq!(ground(&f, far), far_before, "the ground past the area");

    // A restart: the world unloaded with nobody in it, served again, keeps the zone.
    f.host.leave(&mut f.store, SessionId(MASTER));
    let later = Instant::now() + Duration::from_secs(1);
    let ended = f.host.end_idle_clubs(&mut f.store, later, Duration::ZERO);
    assert!(ended.contains(&world), "{ended:?}");
    let hosted = f.host.serve_club_world(&mut f.store, club).unwrap();
    assert_eq!(hosted.terraformed.len(), 1);
    assert_eq!(hosted.terraformed[0].name, "$Objective_PeacefulFields");
    assert_eq!(
        ground(&f, in_zone),
        zone_after,
        "the zone's ground after the restart"
    );
}

/// `/club resetzone` gives a zone its first ground back: who holds Terraform may, where it may build
/// too (`FUN_1407ce4c0`), and nothing built there is left, in the store either. The ore that was dug
/// stays away, or a club would have it without end for nothing.
#[test]
fn zone_reset_by_who_may_build() {
    use libretrv_world::BlockChange;
    use libretrv_world::terraform::TerraformRefusal::{
        BlockedByFixture, NoPermission, NoZonePermission, NotTerraformable,
    };
    use libretrv_world::zones::Hex;

    let made = clubs_fixture_of(tables::placeholder(), 2);
    let (mut f, [master, member, _], club, world, vault) = made;
    join_in(&mut f, world, MASTER, master);
    join_in(&mut f, world, MEMBER, member);
    let (posts, mut posted) = tokio::sync::mpsc::unbounded_channel();
    f.host.set_club_posts(posts);
    let (at, _) = beside_spawn(&f, world, 3);
    assert_eq!(place(&mut f, MASTER, at), Ok(()));
    let ore = {
        let instance = f.host.registry().instance(world).unwrap();
        let zones = instance.club_template().unwrap().zone_grid(club);
        let columns = (-60..60).flat_map(|x| (-60..60).map(move |z| [at.x + x, at.z + z]));
        let inside = |&[x, z]: &[i32; 2]| {
            zones.warped_cell_at(x as f32 + 0.5, z as f32 + 0.5) == Hex::ORIGIN
        };
        let columns = columns.filter(inside);
        let mut cells = columns.flat_map(|[x, z]| (20..140).map(move |y| [x, y, z]));
        let is_ore = |&[x, y, z]: &[i32; 3]| {
            let cell = instance.cell_at(BlockPos::new(x, y, z), false);
            cell.is_some_and(|cell| cell.kind == libretrv_world::adventure::ORE_KIND)
        };
        let [x, y, z] = cells.find(is_ore).expect("an ore by the spawn");
        BlockPos::new(x, y, z)
    };
    let dug = (f.host).edit_block(SessionId(MASTER), ore, Block::Air);
    assert!(dug.is_ok());
    let zone = Hex::ORIGIN.key();
    let reset = |f: &mut Fixture, session: u64, club: ClubId| {
        (f.host).reset_zone(&mut f.store, SessionId(session), club.0, zone)
    };
    let restrict = |mask: u32| Command::RestrictZone {
        club,
        zone,
        mask,
        level: String::new(),
    };
    let by_account = |by_account| Command::SetZoneRestrictType {
        club,
        zone,
        by_account,
    };
    assert_eq!(reset(&mut f, MEMBER, club), Err(NoPermission));
    for (closed, open) in [
        (restrict(zone_masks::NOBODY), restrict(zone_masks::STANDARD)),
        (by_account(true), by_account(false)),
    ] {
        ask(&mut f, master, closed);
        assert_eq!(reset(&mut f, MASTER, club), Err(NoZonePermission));
        ask(&mut f, master, open);
    }
    assert_eq!(
        reset(&mut f, MASTER, ClubId(club.0 + 1)),
        Err(NotTerraformable)
    );
    assert!(solid(&f, world, at));
    drain(f.maps.get_mut(&MEMBER).unwrap());

    assert_eq!(reset(&mut f, MASTER, club), Ok(()));
    assert!(!solid(&f, world, at) && !solid(&f, world, ore));
    let edits = f.host.registry().instance(world).unwrap().edits();
    let edits: Vec<BlockPos> = edits.into_iter().map(|edit| edit.pos).collect();
    assert_eq!(edits, [ore]);
    assert_eq!(logs_posted(&mut posted), [(club, 11, master.0, -1)]);
    let shown = drain(f.maps.get_mut(&MEMBER).unwrap());
    let shown = (shown.iter()).filter_map(|message| wire::WorldMapData::from_raw(message).ok());
    let origin = [at.x, at.z].map(|v| v.div_euclid(16) * 16);
    let mut origins = shown.map(|column| [column.x.unwrap_or(0), column.z.unwrap_or(0)]);
    assert!(origins.any(|it| it == origin), "the others see it too");

    // The corner of a fixture that stands in the next zone.
    let block = Block::Palette(
        (f.host.registry().content().blocks).ids_of_path(tables::PLACEHOLDER_BLOCKS[3])[0],
    );
    let corner = [(BlockChange { pos: at, block }, 0)];
    let stamped = (f.host.registry).stamp_fixture(&mut f.store, world, &corner, "a fixture");
    assert_eq!(stamped.unwrap().changed, 1);
    assert_eq!(reset(&mut f, MASTER, club), Err(BlockedByFixture));
    assert!(solid(&f, world, at));

    f.host.leave(&mut f.store, SessionId(MASTER));
    join_in(&mut f, vault, MASTER, master);
    assert_eq!(reset(&mut f, MASTER, club), Err(NotTerraformable));
}

/// A hub merchant's form-A spawn `id` over its prefab `prefab`, its 0x218 one catalog of one offer,
/// `item` for `cost` of `price`, and its behaviour running (as the hub entry cut holds a served
/// merchant's; `tests/store.rs`).
fn hub_store_spawn(
    prefab: &str,
    id: u64,
    item: &str,
    (price, cost): (&str, i64),
) -> wire::WorldSpawnEntity {
    use libretrv_entity::{Body, Obj};
    let none = Obj::new()
        .with(0, Val::Str("none".into()))
        .with(1, Val::Obj(Obj::new()));
    let offer = Obj::new()
        .with(0, Val::Str(item.into()))
        .with(1, Val::Int(1))
        .with(2, Val::Str(price.into()))
        .with(3, Val::Int(cost))
        .with(17, Val::Obj(none));
    let catalog = Obj::new()
        .with(0, Val::List(vec![Val::Obj(offer)]))
        .with(4, Val::Int(-1));
    let mut store = Body::new(0x218).unwrap();
    (store.set_in(1, 0, Val::List(vec![Val::Obj(catalog)]))).unwrap();
    let mut host = Body::new(0xde).unwrap();
    host.set(1, Val::Int(43)).unwrap();
    let mut overrides = Vec::new();
    for body in [store, host] {
        let (wire, body) = (body.wire(), body.encode());
        libretrv_codec::wire::put_varint(&mut overrides, wire);
        libretrv_codec::wire::put_varint(&mut overrides, body.len() as u64);
        overrides.extend_from_slice(&body);
    }
    wire::WorldSpawnEntity {
        entity_id: Some(id),
        entity: overrides.into(),
        asset_path: Some(prefab.into()),
        ..wire::WorldSpawnEntity::default()
    }
}

/// The donation box's flow, as the client runs it. `CheckChestDepositInternal` is answered true
/// to a member and false to an invite or a visitor. Then `TransferItemInternal` of Clubits from
/// the currency bag into the `ClubVault`. They are given, the vault and the member's donations
/// up, logged 36, answered with a Result of code 0. Past the vault's cap, nothing is taken and
/// code 1.
#[test]
fn member_donates_clubits() {
    use libretrv_content::tables::{ItemCatalog, ItemDef};
    use libretrv_schema::ParamKind;
    use libretrv_world::club_fixtures::CLUBIT;
    use libretrv_world::inventory::ContainerKind;

    use crate::world::inventory::{self, ChestTransfer};

    let items = ItemCatalog::from_items(vec![ItemDef {
        category: "Currency".into(),
        stackable: true,
        ..ItemDef::new(CLUBIT)
    }]);
    let content = Arc::new(Arc::unwrap_or_clone(tables::placeholder()).with_items(items));
    let (mut f, [_, member, _], club, world, _) = clubs_fixture_over(content);
    let visitor = f.account("Zqvisitor");
    let invited = f.account("Zqinvited");
    let invite = libretrv_store::ClubChange::Member(MemberRow {
        club,
        account: invited,
        name: None,
        rank: 1,
        joined_at: 1_000,
        join_chat: true,
        position: 3,
        primary: false,
        power_rank: 0,
        last_online: None,
    });
    f.store
        .clubs()
        .write(Actor::server(), None, &[invite])
        .unwrap();
    let data = f.host.registry().content().data.clubs().clone();
    let book = Book::load(&mut f.store, data).unwrap();
    *f.host.clubs.as_ref().unwrap().write().unwrap() = book;
    let mut to_member = join_in(&mut f, world, MEMBER, member);
    let mut to_visitor = join_in(&mut f, world, VISITOR, visitor);
    let mut to_invited = join_in(&mut f, world, CAPTAIN, invited);
    let (posts, mut posted) = tokio::sync::mpsc::unbounded_channel();
    f.host.set_club_posts(posts);
    let grant = [libretrv_world::ItemStack::new(CLUBIT, 500)];
    (f.host)
        .grant_items(
            &mut f.store,
            Actor::server(),
            "test",
            member,
            &grant,
            "test",
        )
        .unwrap();
    drain(&mut to_member);
    // The answer named `name` among `frames`: its request and its second parameter.
    let answer = |frames: &[RawMessage], name: &str, second: ParamKind| {
        let found = frames.iter().find_map(|message| {
            let event = wire::WorldNetEvent::from_raw(message).ok()?;
            let ours = event.event_name == name
                && event.event_constant == Some(inventory::CHEST_TRANSFER_INDEX);
            ours.then_some(event)
        });
        let event = found.expect(name);
        let kinds = [ParamKind::Int64, second];
        let params = net_event::parse_params_as(&event.params.bytes, &kinds).unwrap();
        (params[0].as_i64().unwrap(), params[1].clone())
    };
    let checked = |f: &mut Fixture, session| {
        let check = ChestTransfer::Check { request: 7 };
        (f.host).club_chest_transfer(&mut f.store, SessionId(session), check);
    };
    checked(&mut f, MEMBER);
    let said = answer(
        &drain(&mut to_member),
        "OnChestDepositResponse",
        ParamKind::Uint,
    );
    assert_eq!(said, (7, Param::Uint(1)));
    for (session, to) in [(VISITOR, &mut to_visitor), (CAPTAIN, &mut to_invited)] {
        checked(&mut f, session);
        let said = answer(&drain(to), "OnChestDepositResponse", ParamKind::Uint);
        assert_eq!(said, (7, Param::Uint(0)));
    }

    // The client's request, read as the world connection reads it.
    let slot = |f: &Fixture| {
        let bag = f.host.registry().inventory(SessionId(MEMBER)).unwrap();
        let currency = bag.container(ContainerKind::Currency).unwrap();
        let mut slots = currency.slots();
        slots.position(|slot| slot.is_some_and(|slot| slot.item.prefab == CLUBIT))
    };
    let at = i64::try_from(slot(&f).unwrap()).unwrap();
    let request = |count: i64| {
        let params = [
            Param::Int64(8),
            Param::text("CurrencyInventory"),
            Param::text(inventory::CLUB_VAULT_NAME),
            Param::Int(at),
            Param::Int(count),
            Param::Int(-1),
        ];
        inventory::chest_transfer(inventory::TRANSFER_ITEM_INTERNAL, &params).unwrap()
    };
    let vault = |f: &Fixture| {
        let clubs = f.host.clubs.as_ref().unwrap().read().unwrap();
        let fixtures = &clubs.club(club).unwrap().fixtures;
        (fixtures.clubits, fixtures.donations.get(&member).copied())
    };
    (f.host).club_chest_transfer(&mut f.store, SessionId(MEMBER), request(300));
    let frames = drain(&mut to_member);
    let (asked, result) = answer(&frames, "OnTransferItemResponse", ParamKind::Result);
    assert_eq!(asked, 8);
    assert!(matches!(result, Param::Result { code: 0, .. }));
    assert_eq!(vault(&f), (300, Some(300)));
    let held = f.host.registry().inventory(SessionId(MEMBER)).unwrap();
    assert_eq!(held.count_of(CLUBIT), 200);
    let stored = f.store.items().load(member).unwrap();
    let clubits = stored.iter().filter(|row| row.prefab == CLUBIT);
    assert_eq!(clubits.map(|row| row.count).sum::<u32>(), 200);
    assert_eq!(logs_posted(&mut posted), [(club, 36, member.0, 300)]);

    // The Union's first tier holds 3,000: a gift past it is refused and takes nothing.
    let grant = [libretrv_world::ItemStack::new(CLUBIT, 3_000)];
    (f.host)
        .grant_items(
            &mut f.store,
            Actor::server(),
            "test",
            member,
            &grant,
            "test",
        )
        .unwrap();
    drain(&mut to_member);
    let at = i64::try_from(slot(&f).unwrap()).unwrap();
    let params = [
        Param::Int64(9),
        Param::text("CurrencyInventory"),
        Param::text(inventory::CLUB_VAULT_NAME),
        Param::Int(at),
        Param::Int(3_000),
        Param::Int(-1),
    ];
    let over = inventory::chest_transfer(inventory::TRANSFER_ITEM_INTERNAL, &params).unwrap();
    (f.host).club_chest_transfer(&mut f.store, SessionId(MEMBER), over);
    let frames = drain(&mut to_member);
    let (asked, result) = answer(&frames, "OnTransferItemResponse", ParamKind::Result);
    assert_eq!(asked, 9);
    assert!(matches!(result, Param::Result { code: 1, .. }));
    assert_eq!(vault(&f), (300, Some(300)));
    let held = f.host.registry().inventory(SessionId(MEMBER)).unwrap();
    assert_eq!(held.count_of(CLUBIT), 3_200);
}

/// A T2 market stands its merchants in the club's world (the market's
/// blueprints): the Travelling Club Merchant with data/merchants.yaml's 21 offers, and the hub's
/// flask merchant with its hub spawn's catalog.
#[test]
fn t2_merchants_sell_offers() {
    use std::collections::HashSet;

    use libretrv_content::blueprint::{Colour, Voxel};
    use libretrv_content::tables::{ItemCatalog, ItemDef, NpcBrains, NpcStores};
    use libretrv_store::{ClubChange, FixtureChange, ProgressRow};
    use libretrv_world::club_fixtures::kind;
    use libretrv_world::clubs::Plan;

    use crate::world::host::FixtureBlueprints;
    use crate::world::net_event::{FixtureEvent, FixtureSite};

    const ADVENTURINE: &str = "item/currency/adventurine_01";
    const FLUX: &str = "item/crafting/flux";
    const GEM_BOX: &str = "item/lootbox/gems/empowered_club";
    const HUB_OFFER: &str = "item/consumable/flask_hub_offer";
    const TRAVELLING: &str = "npc/merchant_club_female_02";
    const FLASKS: &str = "npc/merchant_hub_flasks";

    let item = |path: &str, category: &str| ItemDef {
        category: category.into(),
        stackable: true,
        ..ItemDef::new(path)
    };
    let items = [
        (ADVENTURINE, "Crafting"),
        (FLUX, "Crafting"),
        (GEM_BOX, "Items"),
        (HUB_OFFER, "Items"),
    ];
    let items =
        ItemCatalog::from_items(items.map(|(path, category)| item(path, category)).to_vec());
    let mut content = Arc::unwrap_or_clone(tables::placeholder()).with_items(items);
    // Neither prefab holds a catalog of its own; the Travelling Merchant's asks ClubMember.
    let stores =
        NpcStores::from_stores([(TRAVELLING, 0), (FLASKS, 0)]).with_members_only([TRAVELLING]);
    content.npc_stores = Arc::new(stores);
    content.npc_brains = Arc::new(NpcBrains::from_brains([
        (TRAVELLING, "immobile"),
        (FLASKS, "immobile"),
    ]));
    let hub = HubEntry::synthetic(None).unwrap();
    let hub = hub.with_spawn(hub_store_spawn(FLASKS, 900_010, HUB_OFFER, (FLUX, 10)));
    let (mut f, [master, member, _], club, world, _) = clubs_fixture_in(Arc::new(content), 1, hub);
    let visitor = f.account("Zqvisitor");
    let _to_master = join_in(&mut f, world, MASTER, master);
    let mut to_member = join_in(&mut f, world, MEMBER, member);
    let mut to_visitor = join_in(&mut f, world, VISITOR, visitor);

    // A club of level 5, the market's, 4,000 Clubits in its vault: the market bought, placed in
    // Utility 1 and raised to T2.
    let clubs = Arc::clone(f.host.clubs.as_ref().unwrap());
    let level = ProgressRow {
        club,
        experience: 0,
        level: 5,
        experience_today: 0,
        day_ends: 0,
    };
    let funds = FixtureChange::Clubits {
        club,
        delta: 4_000,
        cap: None,
    };
    let funded = vec![ClubChange::Progress(level), ClubChange::Fixture(funds)];
    (f.store.clubs())
        .write(Actor::server(), None, &funded)
        .unwrap();
    let plan = Plan {
        changes: funded,
        ..Plan::default()
    };
    clubs.write().unwrap().apply(&plan);
    let market = "placeable/fixture/market";
    (f.host).purchase_fixture(&mut f.store, SessionId(MASTER), (40 + MASTER, 0), market);
    let ground = |pos: [i32; 3]| Voxel {
        pos,
        block_type: 21,
        colour: Colour {
            r: 90,
            g: 90,
            b: 90,
        },
        flags: 0,
    };
    let blueprint = |entities| {
        let voxels = vec![ground([0, 0, 0]), ground([2, 0, 0])];
        Arc::new(Blueprint {
            version: 5,
            origin: Some([0, 0, 0]),
            bounds: None,
            voxels,
            entities,
        })
    };
    let mut blueprints = FixtureBlueprints::default();
    let t1 = "fixtures/fixture_market_01".to_owned();
    blueprints.insert(t1, blueprint(Vec::new()), HashSet::new());
    let merchants = vec![record([0, 1, 0], TRAVELLING), record([2, 1, 0], FLASKS)];
    let t2 = "fixtures/fixture_market_02".to_owned();
    blueprints.insert(t2, blueprint(merchants), HashSet::new());
    let place = FixtureEvent::Place {
        kind: kind::UTILITY,
        index: 0,
        slot: 2,
        site: FixtureSite::Ahead,
    };
    (f.host).club_fixture_event(&mut f.store, SessionId(MASTER), 9, place, &blueprints);
    let raise = FixtureEvent::LevelUp { slot: 2 };
    (f.host).club_fixture_event(&mut f.store, SessionId(MASTER), 10, raise, &blueprints);
    let held = clubs.read().unwrap().club(club).unwrap().fixtures.owned[&2].tier;
    assert_eq!(held, 1, "the market at T2");

    // Both stand as the world's objects, shown to the member with their catalogs in 0x218.
    let shown = drain(&mut to_member);
    let instance = f.host.registry().instance(world).unwrap();
    let entity = |path: &str| {
        let object = instance.objects().find(|object| object.path == path);
        object.and_then(|object| object.entity).expect(path).0
    };
    let (travelling, flasks) = (entity(TRAVELLING), entity(FLASKS));
    let offers = |id: u64| {
        let spawn = shown.iter().find_map(|message| {
            let spawn = wire::WorldSpawnEntity::from_raw(message).ok()?;
            (spawn.entity_id == Some(id)).then_some(spawn)
        });
        let spawn = spawn.unwrap_or_else(|| panic!("no spawn of {id}"));
        let overrides = libretrv_entity::UpdateView::parse_lenient(&spawn.entity).unwrap();
        let store = overrides.component(0x218).expect("the spawn's 0x218");
        let Some(Val::List(catalogs)) = store.get(1, 0) else {
            panic!("0x218 s1 f0");
        };
        let Some(Val::Obj(catalog)) = catalogs.first() else {
            panic!("no catalog");
        };
        match catalog.get(0, 0) {
            Some(Val::List(offers)) => offers.len(),
            _ => 0,
        }
    };
    assert_eq!((offers(travelling), offers(flasks)), (21, 1));

    // The visitor: the Travelling Merchant turns it away, the flask merchant serves it.
    drain(&mut to_visitor);
    let subject = |id: u64| i64::try_from(id).unwrap();
    (f.host).world_interaction(&mut f.store, SessionId(VISITOR), subject(travelling), 3);
    let cancelled = protocol::cancel_interaction(40 + VISITOR, 3);
    assert!(drain(&mut to_visitor).contains(&cancelled));
    (f.host).world_interaction(&mut f.store, SessionId(VISITOR), subject(flasks), 4);
    assert!(
        drain(&mut to_visitor).is_empty(),
        "the flask merchant's begin stands"
    );

    // The member buys the Club Empowered Gem Box for 1,200 Adventurine, then the flask
    // merchant's offer for 10 Flux.
    let stacks = [
        libretrv_world::ItemStack::new(ADVENTURINE, 1_300),
        libretrv_world::ItemStack::new(FLUX, 15),
    ];
    (f.host)
        .grant_items(
            &mut f.store,
            Actor::server(),
            "test",
            member,
            &stacks,
            "test",
        )
        .unwrap();
    drain(&mut to_member);
    let own = 40 + MEMBER;
    (f.host).world_interaction(&mut f.store, SessionId(MEMBER), subject(travelling), 7);
    assert!(
        drain(&mut to_member).is_empty(),
        "the Travelling Merchant's begin stands"
    );
    f.host.purchase(&mut f.store, SessionId(MEMBER), 0, 1);
    let bought = drain(&mut to_member);
    assert_eq!(
        bought.first(),
        Some(&protocol::purchase_completed_official(own, 1))
    );
    (f.host).world_interaction(&mut f.store, SessionId(MEMBER), subject(flasks), 8);
    f.host.purchase(&mut f.store, SessionId(MEMBER), 0, 0);
    let bought = drain(&mut to_member);
    assert_eq!(
        bought.first(),
        Some(&protocol::purchase_completed_official(own, 0))
    );
    let inventory = f.host.registry().inventory(SessionId(MEMBER)).unwrap();
    let held = [ADVENTURINE, GEM_BOX, FLUX, HUB_OFFER].map(|path| inventory.count_of(path));
    assert_eq!(held, [100, 1, 5, 1]);
}

#[test]
fn heart_adds_club_favourite() {
    use libretrv_content::binfab::{self, Value};
    use libretrv_entity::{Change, ComponentView, UpdateView, Val};
    use libretrv_world::ObjectSpec;

    const HEART: &str = "placeable/homeworldheart_interactive";
    let (mut f, _, club, world, _) = clubs_fixture();
    f.host
        .registry
        .set_wall_clock(Instant::now(), 1_796_551_200_000);
    let visitor = f.account("Zqvisitor");
    let own = 40 + VISITOR;
    let wire = protocol::wire_world_id(world.0);

    // The own 0x114 in `frames`, as a delta.
    let world_log = |frames: &[RawMessage]| -> Option<Vec<u8>> {
        frames.iter().rev().find_map(|message| {
            let to_own = message.type_id == wire::WorldEntityUpdate::TYPE_ID
                && message.field(0).and_then(|f| f.value.as_int()) == Some(i128::from(own));
            to_own.then_some(())?;
            let run = message.field(1)?.value.as_bytes()?;
            let view = UpdateView::parse(run).ok()?;
            Some(
                view.component(protocol::WORLD_LOG_COMPONENT)?
                    .body()
                    .to_vec(),
            )
        })
    };
    // The favourites a 0x114 delta changes: the keys it puts, each with its f1 and f4, and the
    // keys it removes, with the count after.
    let favourites = |body: &[u8]| {
        let view = ComponentView::parse_delta(protocol::WORLD_LOG_COMPONENT, body).unwrap();
        assert!(view.notes().is_empty(), "{:?}", view.notes());
        let patch = view.patch(0, 1).unwrap();
        let put = (patch.entries.iter()).map(|(key, change)| {
            let Change::Replace(Val::Obj(entry)) = change else {
                panic!("not an inserted entry: {change:?}");
            };
            let name = entry.get(0, 1).cloned();
            (*key as i64, name, entry.get(0, 4).cloned())
        });
        let removed: Vec<i64> = patch.removed.iter().map(|key| *key as i64).collect();
        (put.collect::<Vec<_>>(), removed, patch.count)
    };
    // The like count of the definition a `WORLD_004DBA16` in `frames` carries.
    let likes = |frames: &[RawMessage]| {
        let told = frames
            .iter()
            .find_map(|message| wire::World004dba16::from_raw(message).ok())?;
        let definition = told.unknown_2?.expose().clone();
        let doc = binfab::parse_sections(&definition);
        match doc.sections.first()?.get(11) {
            Some(Value::Varint(likes)) => Some(*likes / 2),
            _ => Some(0),
        }
    };
    let status = |frames: &[RawMessage]| {
        frames.iter().find_map(|message| {
            let event = wire::WorldNetEvent::from_raw(message).ok()?;
            (event.event_name == net_event::LIKE_STATUS_CHANGED).then_some(())?;
            let params = net_event::parse_params(&event.params.bytes).ok()?;
            Some((event.entity_id, event.event_constant, params))
        })
    };
    let notice = |frames: &[RawMessage]| {
        frames.iter().find_map(|message| {
            let notice = wire::WorldLocNotification::from_raw(message).ok()?;
            Some(notice.key)
        })
    };

    // A visitor enters: the world goes into its history, by its club's name. A heart stands by
    // the spawn.
    let (mut to_visitor, told) = join_told(&mut f, world, VISITOR, visitor);
    let body = world_log(&told).unwrap();
    let (cell, _) = beside_spawn(&f, world, 3);
    let heart = ObjectSpec {
        path: HEART.to_owned(),
        cell,
        rotation: 0,
        tilt: 0,
    };
    (f.host.registry).stand_object(&mut f.store, world, &heart);
    let instance = f.host.registry().instance(world).unwrap();
    let heart = instance.objects().find(|object| object.path == HEART);
    let heart = heart.and_then(|object| object.entity).unwrap().0;
    drain(&mut to_visitor);
    let view = ComponentView::parse_delta(protocol::WORLD_LOG_COMPONENT, &body).unwrap();
    let Some(Val::Map(history)) = view.get(0, 0) else {
        panic!("no history");
    };
    let [(0, Val::Obj(visit))] = history.as_slice() else {
        panic!("not one visit: {history:?}");
    };
    assert_eq!(visit.get(0, 0), Some(&Val::I64(wire)));
    assert_eq!(visit.get(0, 1), Some(&Val::Str("Zq Crew".into())));

    // Its heart's use likes the world: the event on the heart, the world's one like, and the
    // world among the visitor's favourites, in that order.
    let subject = i64::try_from(heart).unwrap();
    f.host
        .world_interaction(&mut f.store, SessionId(VISITOR), subject, 1);
    let told = drain(&mut to_visitor);
    let liked = Param::Int64(i64::try_from(own).unwrap());
    let (actor, constant, params) = status(&told).unwrap();
    assert_eq!(
        (actor, constant, params),
        (heart, Some(139), vec![liked.clone(), Param::Uint(2)])
    );
    assert_eq!(likes(&told), Some(1));
    let name = Some(Val::Str("Zq Crew".into()));
    let added = (wire, name.clone(), Some(Val::I64(club.0)));
    assert_eq!(
        favourites(&world_log(&told).unwrap()),
        (vec![added.clone()], vec![], 1)
    );
    assert_eq!(f.store.likes().count(world).unwrap(), 1);
    // Asked again by `AddToFavorites`, the like is refused as a duplicate.
    f.host.add_to_favorites(&mut f.store, SessionId(VISITOR));
    let told = drain(&mut to_visitor);
    assert_eq!(
        notice(&told).as_deref(),
        Some("$WorldLike_Error_DuplicateLike")
    );

    // Back in the world, it holds the like among its favourites from the entry.
    f.host.leave(&mut f.store, SessionId(VISITOR));
    let (mut to_visitor, told) = join_told(&mut f, world, VISITOR, visitor);
    let at_join = favourites(&world_log(&told).unwrap());
    assert_eq!(at_join, (vec![added], vec![], 1));

    // The heart's use again unlikes it; the Liked Worlds window's delete of a world not liked is
    // refused, and so is a second unlike too soon after the first.
    f.host
        .world_interaction(&mut f.store, SessionId(VISITOR), subject, 2);
    let told = drain(&mut to_visitor);
    let (_, _, params) = status(&told).unwrap();
    assert_eq!(params, [liked, Param::Uint(0)]);
    assert_eq!(likes(&told), Some(0));
    assert_eq!(
        favourites(&world_log(&told).unwrap()),
        (vec![], vec![wire], 0)
    );
    f.host
        .remove_from_favorites(&mut f.store, SessionId(VISITOR), wire);
    let told = drain(&mut to_visitor);
    assert_eq!(notice(&told).as_deref(), Some("$WorldLike_Error_Throttled"));
    f.host
        .world_interaction(&mut f.store, SessionId(VISITOR), subject, 3);
    drain(&mut to_visitor);
    f.host
        .world_interaction(&mut f.store, SessionId(VISITOR), subject, 4);
    let told = drain(&mut to_visitor);
    assert_eq!(notice(&told).as_deref(), Some("$WorldLike_Error_Throttled"));
    assert_eq!(f.store.likes().count(world).unwrap(), 1);
}

/// The hub's club portals (data/club_hq.yaml). The entry has three "Currently Active NPC"
/// portals, ordered highest x first. The first two lead to board 1100's best club and then a
/// club it does not rank, a vault club never. The third leads to the club world with the most
/// players, the board's best while nobody is in one.
#[test]
fn hub_club_portals_pick_best() {
    use libretrv_entity::UpdateView;

    const PORTAL: &str = "placeable/portal/activenpc_interactive";
    let portal = |id: u64, x: f32| {
        let at = [x, 86.0, 120.5];
        let transform = crate::protocol::transform_component(at, None, Some(0.0));
        let message = crate::protocol::object_spawn(id, PORTAL, transform, at);
        wire::WorldSpawnEntity::from_raw(&message).unwrap()
    };
    let entry = HubEntry::synthetic(None).unwrap();
    let entry = (entry.with_spawn(portal(900_201, 103.5)))
        .with_spawn(portal(900_202, 115.5))
        .with_spawn(portal(900_203, 109.5));
    let (mut f, accounts, crew, crew_world, _) = clubs_fixture_in(tables::placeholder(), 1, entry);
    // A third club, ranked on board 1100 by its member's power rank.
    let new = NewClub {
        name: "Zq Best".to_owned(),
        kind: 0,
        creator: accounts[2],
        primary: false,
        position: 2,
        joined_at: 1_000,
        template: 1,
    };
    let best = f.store.clubs().create(Actor::server(), &new).unwrap().club;
    let ranked = libretrv_store::ClubChange::Member(MemberRow {
        club: best.id,
        account: accounts[1],
        name: None,
        rank: 4,
        joined_at: 1_000,
        join_chat: true,
        position: 2,
        primary: false,
        power_rank: 500,
        last_online: None,
    });
    f.store
        .clubs()
        .write(Actor::server(), None, &[ranked])
        .unwrap();
    let data = f.host.registry().content().data.clubs().clone();
    let book = Book::load(&mut f.store, data).unwrap();
    f.host.set_clubs(Arc::new(RwLock::new(book)));
    f.host.serve_club_world(&mut f.store, best.id).unwrap();
    let (trips, mut asked) = tokio::sync::mpsc::unbounded_channel();
    f.host.set_trips(trips);

    // Each portal's 0x134 f10 and f11 an update in `sent` sets.
    let labels = |sent: &[RawMessage]| -> Vec<(u64, Option<Val>, Option<Val>)> {
        let updates = sent
            .iter()
            .filter(|m| m.type_id == wire::WorldEntityUpdate::TYPE_ID);
        let labels = updates.filter_map(|message| {
            let entity = message.field(0)?.value.as_int()?;
            let view = UpdateView::parse(message.field(1)?.value.as_bytes()?).ok()?;
            let placed = view.component(protocol::PLACED_OBJECT_COMPONENT)?;
            Some((entity as u64, placed.field(10), placed.field(11)))
        });
        labels.collect()
    };
    let to = |world: WorldId, name: &str| {
        let wire = protocol::wire_world_id(world.0);
        (Some(Val::I64(wire)), Some(Val::Str(name.to_owned())))
    };

    // Before the first look, a player in the hub is shown nothing: the spawns lead nowhere.
    let alice = f.account("Zqalice");
    let (mut to_alice, _) = f.join(1, alice, 41);
    assert!(labels(&drain(&mut to_alice)).is_empty());

    // The first look: the ranked club, the unranked one, the board's best for nobody playing.
    let start = Instant::now();
    f.host.think(&mut f.store, start);
    let at = |shown: &[(u64, Option<Val>, Option<Val>)], id: u64| {
        let (_, f10, f11) = shown.iter().find(|(entity, ..)| *entity == id).unwrap();
        (f10.clone(), f11.clone())
    };
    let shown = labels(&drain(&mut to_alice));
    assert_eq!(at(&shown, 900_202), to(best.world, "Zq Best"));
    assert_eq!(at(&shown, 900_203), to(crew_world, "Zq Crew"));
    assert_eq!(at(&shown, 900_201), to(best.world, "Zq Best"));
    // A player in play later is shown them at its load.
    let bob = f.account("Zqbob");
    let (mut to_bob, _) = f.join(2, bob, 42);
    let shown = labels(&drain(&mut to_bob));
    assert_eq!(shown.len(), 3);
    assert_eq!(at(&shown, 900_203), to(crew_world, "Zq Crew"));

    // Players in the crew's world make it trending, at the next look alone.
    f.host.set_club_players(vec![(best.id, 0), (crew, 2)]);
    f.host.think(&mut f.store, start + Duration::from_secs(1));
    assert!(labels(&drain(&mut to_alice)).is_empty());
    f.host.think(&mut f.store, start + Duration::from_secs(31));
    let shown = labels(&drain(&mut to_alice));
    assert_eq!(shown.len(), 1);
    assert_eq!(at(&shown, 900_201), to(crew_world, "Zq Crew"));

    // A begin on a portal goes to its club's world.
    f.host
        .world_interaction(&mut f.store, SessionId(1), 900_202, 7);
    let trip = crate::travel::Trip {
        account: alice,
        to: crate::travel::Destination::Club(best.id),
    };
    assert_eq!(asked.try_recv().ok(), Some(trip));
}

/// The hub trvd builds has its club portals as placed objects: a player is shown where each leads
/// with its spawn, again when a look finds a change, and a begin on one goes there.
#[test]
fn placed_club_portals_lead_to_clubs() {
    use libretrv_entity::UpdateView;
    use libretrv_world::ObjectSpec;

    const PORTAL: &str = "placeable/portal/activenpc_interactive";
    let entry = HubEntry::synthetic(None).unwrap();
    let (mut f, _, crew, crew_world, _) = clubs_fixture_in(tables::placeholder(), 1, entry);
    let (trips, mut asked) = tokio::sync::mpsc::unbounded_channel();
    f.host.set_trips(trips);
    let hub = f.host.registry().hub().unwrap();
    let spawn = f.host.registry().instance(hub).unwrap().spawn();
    for x in [3, 5, 4] {
        let object = ObjectSpec {
            path: PORTAL.to_owned(),
            cell: BlockPos::new(spawn.x as i32 + x, spawn.y as i32, spawn.z as i32),
            rotation: 0,
            tilt: 0,
        };
        (f.host.registry).stand_object(&mut f.store, hub, &object);
    }
    let worlds = |sent: &[RawMessage]| -> Vec<(u64, i64)> {
        let updates = sent
            .iter()
            .filter(|m| m.type_id == wire::WorldEntityUpdate::TYPE_ID);
        let worlds = updates.filter_map(|message| {
            let entity = message.field(0)?.value.as_int()?;
            let view = UpdateView::parse(message.field(1)?.value.as_bytes()?).ok()?;
            let placed = view.component(protocol::PLACED_OBJECT_COMPONENT)?;
            let Some(Val::I64(world)) = placed.field(10) else {
                return None;
            };
            Some((entity as u64, world))
        });
        worlds.collect()
    };
    let crew_wire = protocol::wire_world_id(crew_world.0);

    // Shown before the first look, they lead nowhere; the look tells the player.
    let alice = f.account("Zqalice");
    let (mut to_alice, told) = f.join(1, alice, 41);
    assert!(worlds(&told).is_empty());
    let start = Instant::now();
    f.host.think(&mut f.store, start);
    let shown = worlds(&drain(&mut to_alice));
    assert!(!shown.is_empty() && shown.iter().all(|&(_, world)| world == crew_wire));
    // One that joins later is shown them with their spawns.
    let bob = f.account("Zqbob");
    let (mut to_bob, mut told) = f.join(2, bob, 42);
    told.extend(drain(&mut to_bob));
    assert_eq!(worlds(&told).len(), shown.len());

    let subject = i64::try_from(shown[0].0).unwrap();
    f.host
        .world_interaction(&mut f.store, SessionId(1), subject, 7);
    let trip = crate::travel::Trip {
        account: alice,
        to: crate::travel::Destination::Club(crew),
    };
    assert_eq!(asked.try_recv().ok(), Some(trip));
}

/// A Worldlink Portal leads to the club's world it was crafted in, wherever it is placed, and
/// still does once it was taken up again. One made elsewhere leads nowhere.
#[test]
fn worldlink_portal_leads_where_it_was_made() {
    use libretrv_content::tables::{
        ItemCatalog, ItemDef, Recipe, RecipeBook, RecipeItem, recipe_item_type,
    };

    const PORTAL: &str = "placeable/portal/specific_world";
    const SPAWN: &str = "placeable/portal/specific_world_interactive";
    const RECIPE: &str = "recipe_zq_worldlink";
    let mut content = Arc::unwrap_or_clone(tables::placeholder());
    let def = ItemDef {
        category: "Building".into(),
        stackable: true,
        ..ItemDef::new(PORTAL)
    };
    content.items = ItemCatalog::from_items(vec![def]).into();
    content.objects = libretrv_world::ObjectCatalog::from_pairs([(PORTAL.into(), SPAWN.into())]);
    content.recipes = RecipeBook::from_recipes([Recipe {
        id: RECIPE.into(),
        results: vec![RecipeItem {
            prefab: PORTAL.into(),
            count: 1,
            kind: recipe_item_type::PREFAB,
            ..RecipeItem::default()
        }],
        batch_max: 1,
        ..Recipe::default()
    }]);
    let (mut f, [master, member, _], _, world, vault) = clubs_fixture_over(Arc::new(content));
    let (trips, mut asked) = tokio::sync::mpsc::unbounded_channel();
    f.host.set_trips(trips);
    let club = f.host.clubs.as_ref().unwrap().read().unwrap();
    let vault_club = club.club_of_world(vault).unwrap();
    drop(club);
    join_in(&mut f, vault, MASTER, master);
    let _to_member = f.join(MEMBER, member, 40 + MEMBER);

    // The Master makes one in the vault club's world, the member one in the hub.
    let now = Instant::now();
    for session in [MASTER, MEMBER] {
        f.host
            .begin_craft(&mut f.store, SessionId(session), RECIPE, 1, 0, now);
    }
    f.host.think(&mut f.store, now + Duration::from_millis(100));
    let made_in = |f: &Fixture, session| {
        let bag = f.host.registry().inventory(SessionId(session)).unwrap();
        let held: Vec<_> = (bag.items())
            .filter(|(.., slot)| slot.item.prefab == PORTAL)
            .map(|(.., slot)| slot.item.data.made_in())
            .collect();
        held
    };
    assert_eq!(made_in(&f, MASTER), [Some(vault)]);
    assert_eq!(made_in(&f, MEMBER), [None]);

    // Placed in the other club's world, it leads back to the vault club's.
    f.host.leave(&mut f.store, SessionId(MASTER));
    join_in(&mut f, world, MASTER, master);
    let (at, _) = beside_spawn(&f, world, 3);
    let object = libretrv_world::ObjectItem {
        item: PORTAL.into(),
        spawn: SPAWN.into(),
    };
    (f.host.registry)
        .place_held_object(&mut f.store, SessionId(MASTER), &object, at, (0, 0))
        .unwrap();
    assert!(made_in(&f, MASTER).is_empty());
    let placed = f.host.registry().instance(world).unwrap().objects();
    let placed: Vec<_> = placed.filter(|object| object.cell == at).collect();
    assert_eq!(placed[0].made_in, Some(vault));
    let subject = i64::try_from(placed[0].entity.expect("it can be used").0).unwrap();
    f.host
        .world_interaction(&mut f.store, SessionId(MASTER), subject, 7);
    let trip = crate::travel::Trip {
        account: master,
        to: crate::travel::Destination::Club(vault_club),
    };
    assert_eq!(asked.try_recv().ok(), Some(trip));

    (f.host.registry)
        .remove_object(&mut f.store, SessionId(MASTER), at, now)
        .unwrap();
    assert_eq!(made_in(&f, MASTER), [Some(vault)]);
}

/// A recorded world of made-up columns in a folder, its zone on ring 1 terraformed: flat stone up to y 149, higher than
/// the land of today, a chest and a
/// Rally's point on it. Its players arrive at [8, 150, 8].
fn recorded(origins: &[[i32; 2]]) -> tempfile::TempDir {
    use base64ct::{Base64, Encoding as _};
    use libretrv_content::kiwi::Cell;
    use libretrv_world::{ColumnData, ShellTemplate};

    let dir = tempfile::tempdir().unwrap();
    let stone = Cell {
        kind: 1,
        data: 1,
        light: 0,
    };
    let mut lines = vec![serde_json::json!({"type": "meta", "format": "trv-map-columns/1"})];
    for &origin in origins {
        let sky = Cell {
            light: 15,
            ..Cell::default()
        };
        let cell = |_: usize, y: usize, _: usize| if y < 150 { stone } else { sky };
        let column = ColumnData::generated(origin, &ShellTemplate::blank(), None, cell).unwrap();
        let message = wire::WorldMapData {
            x: Some(origin[0]),
            z: Some(origin[1]),
            column: column.encode(false, &[]).unwrap().into(),
            ..wire::WorldMapData::default()
        };
        let bytes = message.to_raw().encode().unwrap();
        let bytes = Base64::encode_string(&bytes);
        lines.push(
            serde_json::json!({"type": "column", "x": origin[0], "z": origin[1], "bytes": bytes}),
        );
    }
    lines.push(serde_json::json!({"type": "end", "columns": origins.len()}));
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    std::fs::write(dir.path().join("zq.columns.jsonl"), text).unwrap();
    let world = serde_json::json!({
        "name": "Zq", "seed": 77, "spawn": [8, 150, 8], "kind": 11, "hex_size": [75.0, 75.0],
        "noise_scale": [100.0, 100.0], "jitter": 1.0,
        "zones": [
            {"name": "a", "place": [0, 0], "placement": 0},
            {"name": "b", "place": [1, 1], "placement": 0},
            {"name": "c", "place": [-1, 0], "placement": 1, "terraform_objective": "parkinglot"},
        ],
    });
    std::fs::write(dir.path().join("world.json"), world.to_string()).unwrap();
    let objects = serde_json::json!([
        {"prefab": "placeable/chest_personal_basic_interactive", "cell": [3, 150, 5], "yaw": 270.0},
        {"prefab": "placeable/block/fixture/adventure_npc_slot_0_interactive", "cell": [4, 150, 5], "yaw": 0.0},
    ]);
    std::fs::write(dir.path().join("objects.json"), objects.to_string()).unwrap();
    dir
}

/// A recorded world takes the place of a club's: its columns, seed, arrival, zones and objects, also after the world
/// closed. A zone terraformed since is made anew, down to the block column, and the rest stays as it was recorded.
#[test]
fn recorded_world_replaces_a_clubs() {
    use libretrv_store::{NewGround, TerraformRow};
    use libretrv_world::zones::Hex;

    let (mut f, [master, ..], club, world, _) = clubs_fixture_of(tables::placeholder(), 2);
    let around: Vec<[i32; 2]> = (-16..16)
        .flat_map(|x| (-16..16).map(move |z| [x * 16, z * 16]))
        .collect();
    let dir = recorded(&around);
    let content = f.host.registry().content().clone();
    let read = crate::world::club_import::read(dir.path(), master, &content).unwrap();
    assert_eq!(read.columns.len(), around.len());
    assert_eq!(read.left_out.len(), 1, "{:?}", read.left_out);
    let [chest] = read.objects.as_slice() else {
        panic!("{:?}", read.objects);
    };
    assert_eq!((chest.rotation, chest.owner), (1, Some(master)));

    let server = Actor::Admin { uid: 1, pid: 1 };
    let new = NewGround {
        ground: read.ground,
        columns: &read.columns,
        terraforms: &read.terraforms,
        objects: &read.objects,
    };
    (f.host)
        .import_ground(&mut f.store, server, world, &new, false)
        .unwrap();
    f.host.serve_club_world(&mut f.store, club).unwrap();
    let blob = |f: &Fixture, origin: [i32; 2]| {
        let instance = f.host.registry().instance(world).unwrap();
        instance
            .entry_column(origin, false)
            .unwrap()
            .unwrap()
            .column
    };
    {
        let instance = f.host.registry().instance(world).unwrap();
        assert_eq!(instance.spawn().to_array(), [8.5, 150.0, 8.5]);
        assert!(instance.objects().any(|o| o.path == chest.path));
        let template = instance.club_template().unwrap();
        assert_eq!((template.seed(club), template.terraformed.len()), (77, 1));
        let definition =
            protocol::WorldDefinition::club(1, club.0, 0, "Zq".into(), template, [8, 8]);
        assert_eq!(definition.seed, 77);
    }
    for column in &read.columns {
        assert_eq!(blob(&f, column.origin)[..], column.data[..]);
    }

    // What a player built keeps the world from being replaced, unless asked to.
    assert!(
        (f.host
            .import_ground(&mut f.store, server, world, &new, false))
        .is_err(),
        "the objects would be lost"
    );
    (f.host)
        .import_ground(&mut f.store, server, world, &new, true)
        .unwrap();
    let hex = Hex::new(0, 1);
    let row = TerraformRow {
        q: hex.q,
        r: hex.r,
        objective: "scenario/objective/home/peaceful_plains#2".to_owned(),
        imported: false,
    };
    (f.store.worlds())
        .terraform(world, master, &row, (&[], &[]))
        .unwrap();
    f.host.serve_club_world(&mut f.store, club).unwrap();
    let instance = f.host.registry().instance(world).unwrap();
    let zones = instance.club_template().unwrap().zone_grid(club);
    let stone = instance.block_at(BlockPos::new(8, 5, 8));
    let (mut inside, mut outside, mut mixed) = (0, 0, 0);
    for &[ox, oz] in &around {
        let in_hex = |x: i32, z: i32| zones.warped_cell_at(x as f32 + 0.5, z as f32 + 0.5) == hex;
        let here = (0..256)
            .filter(|i| in_hex(ox + i % 16, oz + i / 16))
            .count();
        mixed += usize::from(here > 0 && here < 256);
        for (x, z) in (0..16).flat_map(|i| [(ox + i, oz + i), (ox + i, oz + 15 - i)]) {
            let recorded = (0..160).all(|y| {
                let block = instance.block_at(BlockPos::new(x, y, z));
                block == if y < 150 { stone } else { Block::Air }
            });
            if in_hex(x, z) {
                assert!(!recorded, "({x}, {z})");
                inside += 1;
            } else {
                assert!(recorded, "({x}, {z})");
                outside += 1;
            }
        }
    }
    assert!(
        inside > 100 && outside > 100 && mixed > 4,
        "{inside} {outside} {mixed}"
    );
}
