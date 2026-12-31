//! Gifts and claims.

use super::*;

/// The claims' answers in `messages`: each event's name and its id.
fn claim_answers(messages: &[RawMessage]) -> Vec<(String, Vec<Param>)> {
    let events = messages
        .iter()
        .filter_map(|m| wire::WorldNetEvent::from_raw(m).ok());
    let answers = events.filter(|e| e.event_name.starts_with("Claim"));
    let answers = answers.map(|e| {
        (
            e.event_name,
            net_event::parse_params(&e.params.bytes).unwrap(),
        )
    });
    answers.collect()
}

/// A CLAIM 50 ms after the last is refused, `ClaimFailed (id, 0)`, its claim left waiting;
/// 100 ms after it, the client's own spacing, it is paid.
#[test]
fn second_press_within_50ms_refused() {
    use libretrv_store::claims::{CLAIMED, UNCLAIMED};

    let (mut f, alice, mut to_alice, gift) = gifting();
    gift(&mut f, alice);
    gift(&mut f, alice);
    drain(&mut to_alice);
    let ids = f.store.claims().list(alice).unwrap();
    let ids: Vec<String> = ids.into_iter().map(|row| row.id).collect();
    let text = |id: &str| Param::text(id.as_bytes().to_vec());
    let t0 = Instant::now();
    let presses = [
        (&ids[0], t0, net_event::CLAIM_SUCCEEDED),
        (
            &ids[1],
            t0 + Duration::from_millis(50),
            net_event::CLAIM_FAILED,
        ),
        (
            &ids[1],
            t0 + Duration::from_millis(150),
            net_event::CLAIM_SUCCEEDED,
        ),
    ];
    let mut states = Vec::new();
    for (id, at, answer) in presses {
        f.host.claim(&mut f.store, SessionId(1), id, at);
        let answers = claim_answers(&drain(&mut to_alice));
        let [(name, params)] = &answers[..] else {
            panic!("not one answer: {answers:?}");
        };
        assert_eq!((name.as_str(), &params[0]), (answer, &text(id)));
        let rows = f.store.claims().list(alice).unwrap();
        states.push(rows.iter().map(|row| row.state).collect::<Vec<_>>());
    }
    let expected = [
        vec![CLAIMED, UNCLAIMED],
        vec![CLAIMED, UNCLAIMED],
        vec![CLAIMED, CLAIMED],
    ];
    assert_eq!(states, expected);
}

/// A claim whose stone would pass the stone's carry limit of 1 waits: `ClaimFailed (id, 3)` and
/// the line `$Claims_ItemCapReached` in one frame, its row still waiting, while the first is paid.
#[test]
fn claim_over_carry_limit_waits() {
    use libretrv_store::claims::{CLAIMED, UNCLAIMED};
    use libretrv_world::item_limits::ItemLimits;

    let (mut f, alice, mut to_alice, gift) = gifting();
    let limits = ItemLimits::new([("item/zq_stone".to_owned(), 1, 0)]);
    f.host.registry.set_item_limits(limits);
    gift(&mut f, alice);
    gift(&mut f, alice);
    drain(&mut to_alice);
    let rows = f.store.claims().list(alice).unwrap();
    let ids: Vec<String> = rows.into_iter().map(|row| row.id).collect();
    let t0 = Instant::now();
    f.host.claim(&mut f.store, SessionId(1), &ids[0], t0);
    drain(&mut to_alice);
    let later = t0 + Duration::from_millis(150);
    f.host.claim(&mut f.store, SessionId(1), &ids[1], later);
    let told = drain(&mut to_alice);
    let text = Param::text(ids[1].as_bytes().to_vec());
    let failed = (
        net_event::CLAIM_FAILED.to_owned(),
        vec![text, Param::Int(3)],
    );
    assert_eq!(claim_answers(&told), [failed]);
    let line = told
        .iter()
        .find_map(|m| wire::ChatMessage::from_raw(m).ok());
    let line = line.map(|line| line.text.expose().clone());
    assert_eq!(line.as_deref(), Some("$Claims_ItemCapReached"));
    let rows = f.store.claims().list(alice).unwrap();
    let states: Vec<_> = rows.iter().map(|row| row.state).collect();
    assert_eq!(states, [CLAIMED, UNCLAIMED]);
}

/// A name colour's claim the install pays at once (a contest's prize) puts the colour on the name
/// as it is written Claimed, for its template's seconds.
#[test]
fn a_name_colour_paid_at_once_is_held() {
    use crate::world::content::{Catalog, Claiming, PlayerBuilder, StoreData};
    use libretrv_content::tables::{Claim, Claims};
    const PRIZE: &str = "club_leaderboard_title";
    const WEEK_S: i64 = 7 * 86_400;
    let prize = Claim {
        kind: "ClaimTitleColor".into(),
        title_colour: Some(2),
        auto: true,
        expires_in: WEEK_S,
        ..Claim::default()
    };
    let mut content = Arc::unwrap_or_clone(tables::placeholder());
    content.claims = Claims::from_claims([(PRIZE.to_owned(), prize)]);
    let mut f = Fixture::start_with_content(None, synthetic(), None, FIRST_ID, Arc::new(content));
    let (content, players) = (f.host.registry().content(), PlayerBuilder::synthetic());
    let catalog = Catalog::load(class_page(), StoreData::builtin(), content, &players);
    f.host.set_catalog(Arc::new(catalog.unwrap()));
    let alice = f.account("Alice");
    let (_to_alice, _) = f.join(1, alice, 41);
    let now = f.host.registry().wall_ms(Instant::now());
    let mark = serde_json::json!({"1100": 1});
    f.host
        .give_claim(
            &mut f.store,
            alice,
            &[PRIZE.to_owned()],
            Claiming::Items,
            &[("contests_paid", &mark)],
        )
        .unwrap();
    let rows = f.store.claims().list(alice).unwrap();
    let states: Vec<_> = rows.iter().map(|row| row.state).collect();
    assert_eq!(states, [libretrv_store::claims::CLAIMED]);
    let held = f.store.titles().colours(alice).unwrap();
    let [(2, until)] = held[..] else {
        panic!("not the prize's colour: {held:?}");
    };
    assert!((until - now - WEEK_S * 1_000).abs() < 60_000, "{until}");
}

/// The window lists at most 350 claims: the 351st gift's update adds it, removes the
/// oldest and gives the map's count as 350.
#[test]
fn the_351st_claim_removes_the_oldest() {
    use libretrv_entity::ComponentView;

    let (mut f, alice, mut to_alice, gift) = gifting();
    for _ in 0..350 {
        gift(&mut f, alice);
        drain(&mut to_alice);
    }
    gift(&mut f, alice);
    let told = drain(&mut to_alice);
    let bodies = told
        .iter()
        .filter(|m| m.type_id == wire::WorldEntityUpdate::TYPE_ID)
        .flat_map(update_components)
        .filter(|(wire, _)| *wire == protocol::CLAIMS_COMPONENT);
    let patches: Vec<_> = bodies
        .map(|(wire, body)| {
            ComponentView::parse_delta(wire, &body)
                .unwrap()
                .patch(0, 0)
                .unwrap()
        })
        .collect();
    let [patch] = &patches[..] else {
        panic!("not one claims delta: {patches:?}");
    };
    let added: Vec<u64> = patch.entries.iter().map(|(key, _)| *key).collect();
    assert_eq!(
        (added, &patch.removed[..], patch.count),
        (vec![351], &[1][..], 350)
    );
    // The next entry lists the 350 the store keeps waiting, the oldest first.
    let listed = f.host.listed_claims(&mut f.store, alice, None);
    let keys: Vec<u64> = listed.iter().map(|claim| claim.key).collect();
    assert_eq!((keys.len(), keys[0]), (350, 1));
}

/// A gift of a collection's entry, which no bag holds, is unlocked once claimed, and is claimed
/// too by a player who has it. One that no player can own is not given.
#[test]
fn a_gifted_mount_is_unlocked() {
    use super::super::claims::{AdHoc, Gift, GiftRefusal};
    use crate::world::content::SYNTHETIC_MARK;
    use libretrv_content::tables::{ItemCatalog, ItemDef, collection_type};
    use libretrv_store::claims::CLAIMED;

    let mount = format!("collections/mount/{SYNTHETIC_MARK}_2");
    let none = "collections/mount/zq_none";
    let items = [mount.as_str(), none].map(ItemDef::new);
    let items = ItemCatalog::from_items(items.to_vec());
    let content = Arc::unwrap_or_clone(tables::placeholder()).with_items(items);
    let mut f = Fixture::start_with_content(None, synthetic(), None, FIRST_ID, Arc::new(content));
    let alice = f.account("Alice");
    let (mut to_alice, _) = f.join(1, alice, 41);
    let owns = |f: &mut Fixture| {
        let collected = f.host.stored_collected(&mut f.store, alice);
        (f.host.entry.players()).earned_of(&collected, collection_type::MOUNT, &mount)
    };
    let gift = |f: &mut Fixture, item: &str| {
        let adhoc = AdHoc {
            set: None,
            items: vec![(item.to_owned(), 1)],
            text: "$AdHocClaim_Enjoy".to_owned(),
        };
        (f.host).give_gift(&mut f.store, Actor::server(), alice, Gift::AdHoc(adhoc))
    };
    assert!(matches!(gift(&mut f, none), Err(GiftRefusal::NoItem)));
    assert!(!owns(&mut f));
    let start = Instant::now();
    for press in 0..2 {
        assert!(gift(&mut f, &mount).unwrap());
        drain(&mut to_alice);
        let rows = f.store.claims().list(alice).unwrap();
        let id = rows.iter().find(|row| row.state != CLAIMED).unwrap();
        let at = start + Duration::from_secs(press);
        f.host.claim(&mut f.store, SessionId(1), &id.id, at);
        let answers = claim_answers(&drain(&mut to_alice));
        assert_eq!(answers[0].0, net_event::CLAIM_SUCCEEDED);
        assert!(owns(&mut f));
    }
}

/// A gift of the highest set, claimed in the game's own content: the hat, the face, the weapons of
/// the class that claims it, a ring and twelve gems, in the bag of an account whose bags are full size.
#[test]
fn maxed_set_claimed_whole() {
    use libretrv_store::claims::CLAIMED;
    use libretrv_world::inventory::{ContainerKind, ItemData};
    use libretrv_world::maxed::SetDamage;

    let Some(root) = std::env::var_os("TRV_INSTALL").map(std::path::PathBuf::from) else {
        eprintln!("TRV_INSTALL is not set: skipped");
        return;
    };
    let install = libretrv_content::Install::open(&root).expect("the install opens");
    let stats = crate::world::content::BaseStats::of(libretrv_world::data::Data::builtin());
    let players = crate::world::content::PlayerBuilder::load(&install, stats).unwrap();
    let entry = HubEntry::synthetic_with(players, Some(0)).unwrap();
    let content = tables::from_install(&root).unwrap();
    content
        .full_bags_on
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let mut f = Fixture::start_with_content(None, Arc::new(entry), None, FIRST_ID, content);
    let alice = f.account("Alice");
    let (mut to_alice, _) = f.join(1, alice, 41);
    let start = Instant::now();
    for (at, damage) in (0..).zip([SetDamage::TunedMagic, SetDamage::TunedPhysical]) {
        let gift = AdHoc {
            items: Vec::new(),
            text: "$AdHocClaim_Enjoy".to_owned(),
            set: Some(damage),
        };
        let mut row = f.host.gift_row(&gift, i64::MAX).unwrap();
        row.id = protocol::claim_id(row.given_at);
        row.seq = f.store.claims().add(alice, &row).unwrap();
        assert!(f.host.tell_new_claim(alice, &row));
        drain(&mut to_alice);
        let when = start + Duration::from_secs(at);
        f.host.claim(&mut f.store, SessionId(1), &row.id, when);
        let answers = claim_answers(&drain(&mut to_alice));
        assert_eq!(answers[0].0, net_event::CLAIM_SUCCEEDED, "{damage:?}");
        let rows = f.store.claims().list(alice).unwrap();
        assert!(
            rows.iter()
                .any(|kept| kept.id == row.id && kept.state == CLAIMED)
        );
    }
    let held = f.host.registry().inventory(SessionId(1)).unwrap();
    let made = |kind| {
        let slots = (0..150).filter_map(move |at| held.container(kind).unwrap().get(at));
        slots.filter(|slot| matches!(slot.item.data, ItemData::Gear(_) | ItemData::Gem(_)))
    };
    // Alice plays a Boomeranger, whose sets hold a bow and a sword.
    assert_eq!(made(ContainerKind::Adventure).count(), 34);
}

/// A five-star run's end pays by its dungeon's land and level, not by the land under the player,
/// whom its box may hold over the one beside it: its completion's claim each time, and each boss's
/// once a week.
#[test]
fn five_star_end_pays_by_its_own_land() {
    use crate::world::content::{Catalog, PlayerBuilder, StoreData};
    use libretrv_content::tables::{Claim, Claims};
    use libretrv_world::Act;
    use libretrv_world::worlds::{Biome, ZoneLevel};
    const DEFAULT: &str = "giantlands_5star_default";
    let bosses = [2, 3, 73].map(|wave| {
        let row = &crate::world::content::RewardsData::builtin().five_star[&Biome::Giantlands];
        row.boss_waves[&wave].clone()
    });
    let mut object = libretrv_entity::ObjectBuilder::new("claimpoints").unwrap();
    object
        .set_in(0, 11, libretrv_entity::Val::Bool(false))
        .unwrap();
    let claim = Claim {
        kind: "claimpoints".into(),
        object: object.encode(),
        points: 1,
        ..Claim::default()
    };
    let mut content = Arc::unwrap_or_clone(tables::placeholder());
    let keys = bosses.iter().cloned().chain([DEFAULT.to_owned()]);
    content.claims = Claims::from_claims(keys.map(|key| (key, claim.clone())));
    let mut f = Fixture::start_with_content(None, synthetic(), None, FIRST_ID, Arc::new(content));
    let (content, players) = (f.host.registry().content(), PlayerBuilder::synthetic());
    let catalog = Catalog::load(class_page(), StoreData::builtin(), content, &players);
    f.host.set_catalog(Arc::new(catalog.unwrap()));
    let (admin, uber10) = (Actor::Admin { uid: 1, pid: 1 }, ZoneLevel::new(13).unwrap());
    let hosted = (f.host).create_tier_world(&mut f.store, admin, uber10, Some(23_757));
    f.hub = hosted.unwrap().world.id;
    let alice = f.account("Alice");
    let (_to_alice, _) = f.join(1, alice, 41);
    // Another land, as at the edge of the box.
    let ground = f.host.registry().instance(f.hub).unwrap();
    let ground = ground.adventure_ground().unwrap();
    let mut cells = (-40..=40).flat_map(|x| (-40..=40).map(move |z| [x * 100, z * 100]));
    let beside = cells.find(|&[x, z]| {
        let zone = ground
            .zone_at(x, z)
            .map(|zone| &ground.recipe().zones[zone]);
        zone.is_some_and(|zone| zone.biome != Biome::Giantlands)
    });
    let [x, z] = beside
        .expect("a zone of another land")
        .map(|v| v as f32 + 0.5);
    f.moved(1, [x, 200.0, z]);
    let under = f.host.registry().biome_of(SessionId(1)).unwrap();
    assert_ne!(under, Biome::Giantlands);
    let mut paid = |level: u8, bosses: &[u32]| {
        let before = f.store.claims().list(alice).unwrap().len();
        let act = Act::FiveStarCleared {
            kind: "uplands",
            land: Biome::Giantlands,
            level,
            in_time: false,
            bosses: bosses.to_vec(),
        };
        f.host.registry.note_act(SessionId(1), act);
        f.host.count_acts(&mut f.store);
        let rows = f.store.claims().list(alice).unwrap().into_iter();
        let new = rows.skip(before).map(|row| row.template.unwrap());
        new.collect::<Vec<String>>()
    };
    let [first, second, deep] = bosses.each_ref().map(String::as_str);
    assert_eq!(paid(13, &[2, 73]), [DEFAULT, first]);
    assert_eq!(paid(13, &[2, 3]), [DEFAULT, second]);
    assert_eq!(paid(14, &[3, 73]), [DEFAULT, deep]);
}
