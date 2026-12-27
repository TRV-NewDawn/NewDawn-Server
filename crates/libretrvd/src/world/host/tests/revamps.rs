//! Class revamps: who gets the kit, and what the clients that do not know one are told of it.

use libretrv_content::revamp::Revamp;
use libretrv_content::tables::{AbilityUses, BARE_EFFECT_COMPONENT, EffectDetail, Prefabs};

use super::*;
use crate::world::content::PlayerBuilder;
use crate::world::content::testing::{built, entry};

const CHILL: &str = "abilities/zqmage/chill";
const WARD: &str = "abilities/zqmage/ward";
const CHILLED: &str = "abilities/zqmage/chilled";
/// The two change places, and their effects are the revamp's own.
const HAIL: &str = "abilities/icemage/revamp/hail";
const WALL: &str = "abilities/icemage/revamp/wall";
const HAILED: &str = "abilities/icemage/revamp/hailed";

fn revamp() -> Arc<Revamp> {
    let copy = |from: &str| format!("{{copy: {from}}}");
    let text = format!(
        "{{class: icemage, version: 1, kit: {{{CHILL}: {WALL}, {WARD}: {HAIL}}}, numbers: {{}}, \
         texts: {{}}, prefabs: {{hail: {}, wall: {}, hailed: {}}}}}",
        copy(CHILL),
        copy(WARD),
        copy(CHILLED)
    );
    Arc::new(Revamp::parse(&text).unwrap())
}

/// A host whose ice mages hold [`CHILL`] and [`WARD`], with the revamp in force when `on`, and a
/// knight to switch to. Alice (session 1, entity 41) knows it; so does Carol (3), and Bob (2)
/// does not. Each one's outbox after all have joined, and what each join sent its own client.
fn mages(on: bool) -> (Fixture, [OutboxReader; 3], [Vec<RawMessage>; 3]) {
    let mut mage = built::knight();
    mage.abilities = vec![
        (1, built::item(CHILL, Some(2))),
        (1, built::item(WARD, Some(3))),
    ];
    let classes = [(0, built::knight()), (6, mage)].into();
    let base = BaseStats::of(Data::builtin());
    let players = PlayerBuilder::from_parts(classes, vec![], vec![], base);
    let mut content = (*tables::placeholder()).clone();
    let shown = |path| {
        let components = vec![BARE_EFFECT_COMPONENT, 0x2C];
        effect_prefab(path, components, 9.0, EffectDetail::Bare)
    };
    let prefabs = content.prefabs.iter().cloned();
    content.prefabs = Prefabs::from_prefabs(prefabs.chain([shown(CHILLED), shown(HAILED)]));
    let uses = vec![
        free_cast(CHILL, Some(2), &[CHILLED]),
        free_cast(WARD, Some(3), &[]),
        free_cast(HAIL, Some(3), &[HAILED]),
        free_cast(WALL, Some(2), &[]),
    ];
    content.abilities = AbilityUses::from_uses(uses).with_readiness(&content.prefabs);
    content.revamps = if on { vec![revamp()] } else { Vec::new() };
    let hub = Arc::new(entry::hub(players, Some(6)));
    let mut f = Fixture::start_with_content(None, hub, Some(6), FIRST_ID, Arc::new(content));
    let knows = vec![revamp().name(), "revamp:knight:7".to_owned()];
    // Another version is another revamp.
    f.known = [
        (1, knows.clone()),
        (2, vec!["revamp:icemage:2".to_owned()]),
        (3, knows),
    ]
    .into();
    let mut joins = [1, 2, 3].map(|session| {
        let account = f.account(["Alice", "Bob", "Carol"][session as usize - 1]);
        f.join(session, account, 40 + session)
    });
    joins.iter_mut().for_each(|(to, _)| drop(drain(to)));
    let [(a, sent_a), (b, sent_b), (c, sent_c)] = joins;
    (f, [a, b, c], [sent_a, sent_b, sent_c])
}

/// Whether any of `messages` names a prefab of a revamp, a player's packed entity among them.
fn names_revamp(messages: &[RawMessage]) -> bool {
    let names = |message: &RawMessage| {
        let mut bytes = message.encode().unwrap();
        if message.type_id == wire::WorldPlayerFullData::TYPE_ID {
            let packed = message.field(1).unwrap().value.as_bytes().unwrap();
            let entity = libretrv_content::inflate::inflate_zlib(packed, 0, 1 << 24).unwrap();
            bytes.extend(entity.data);
        }
        bytes.windows(8).any(|at| at == b"/revamp/")
    };
    messages.iter().any(names)
}

fn paths(f: &Fixture, session: u64) -> Vec<String> {
    let bar = f.host.usable_bar(SessionId(session)).unwrap();
    bar.into_iter().map(|(path, _)| path).collect()
}

/// The own entity of `session`'s player as its client is sent it.
fn own_entity(f: &mut Fixture, session: u64) -> Vec<u8> {
    let profile = f
        .host
        .own_profile(&mut f.store, SessionId(session))
        .unwrap();
    let ids = f.host.own_ids(EntityId(40 + session));
    f.host.entry.players().own(&profile, &ids, 1).unwrap()
}

#[test]
fn a_kit_goes_to_the_clients_that_know_it() {
    let (mut f, _, joined) = mages(true);
    assert_eq!(paths(&f, 1), [WALL, HAIL], "in the places they replace");
    assert_eq!(paths(&f, 2), [CHILL, WARD]);
    let has = |bytes: &[u8], path: &str| bytes.windows(path.len()).any(|at| at == path.as_bytes());
    let (alices, bobs) = (own_entity(&mut f, 1), own_entity(&mut f, 2));
    assert!(has(&alices, HAIL) && has(&alices, WALL) && !has(&alices, CHILL));
    assert!(has(&bobs, CHILL) && !has(&bobs, "/revamp/"));
    // Carol, who joins last, is shown Alice with it; Bob is shown the game's in its places.
    assert!(names_revamp(&joined[2]) && !names_revamp(&joined[1]));

    // Without the setting, none, whatever a client says.
    let (mut f, _, joined) = mages(false);
    assert_eq!(paths(&f, 1), [CHILL, WARD]);
    assert!(!has(&own_entity(&mut f, 1), "/revamp/"));
    assert!(!joined.iter().any(|sent| names_revamp(sent)));
}

/// What a revamped player does is told a client that does not know its kit by the prefabs its own
/// were made of: its effects, its bar at a class switch, and its entity to a newcomer.
#[test]
fn a_client_without_it_is_told_stand_ins() {
    let (mut f, [mut to_alice, mut to_bob, mut to_carol], _) = mages(true);
    let bar = f.host.usable_bar(SessionId(1)).unwrap();
    let (hail, item) = bar[1].clone();
    push(&f, begin(item, 1, &hail), Instant::now());
    f.host.drain_inbox(&mut f.store, SessionId(1));
    let added = |to: &mut OutboxReader| {
        let told = drain(to);
        let (added, _) = f1_changes(&told, 41);
        added
            .into_iter()
            .map(|(id, path, ..)| (id, path))
            .collect::<Vec<_>>()
    };
    let own = added(&mut to_alice);
    assert_eq!(own.len(), 1);
    assert_eq!(own[0].1, HAILED);
    assert_eq!(added(&mut to_carol), own);
    assert_eq!(added(&mut to_bob), [(own[0].0, CHILLED.to_owned())]);
    // A bullet of the revamp's, and an entity with what it holds from its birth.
    let fired = WorldEvent::BulletFired {
        bullet: EntityId(7),
        owner: EntityId(41),
        team: 1,
        draw: 0,
        prefab: HAILED.to_owned(),
        origin: [0.0; 3],
        velocity: [0.0; 3],
        gravity: None,
        yaw: 0.0,
        pitch: None,
        life: Duration::ZERO,
        mask: None,
        start: Instant::now(),
        aim: None,
        returner: None,
        flies: true,
        unpredicted: false,
    };
    let told = |to| match &*f.host.told(&fired, SessionId(to)) {
        WorldEvent::BulletFired { prefab, .. } => prefab.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!([told(1), told(2), told(3)], [HAILED, CHILLED, HAILED]);

    // Away and back: the new bar is shown each as its client knows it, in one update.
    for revamped in [false, true] {
        if revamped {
            f.host.switch_class(&mut f.store, SessionId(1), 6).unwrap();
        } else {
            let bought = f.host.purchase_class(&mut f.store, SessionId(1), "knight");
            assert!(bought.unwrap().unwrap().changed);
        }
        let (bobs, carols) = (drain(&mut to_bob), drain(&mut to_carol));
        assert_eq!(names_revamp(&carols), revamped);
        assert!(!names_revamp(&bobs));
        let bars = |told: &[RawMessage]| deltas(told, 41, 0x194).len();
        assert_eq!((bars(&bobs), bars(&carols)), (1, 1));
    }
    // The stand-ins are items of their own on the bar, each bound to its own key.
    let view = f.host.view_of(EntityId(41)).unwrap();
    let shown = f.host.seen_by(SessionId(2), f.host.shown_profile(&view, 6));
    let slots: Vec<_> = shown
        .swaps
        .values()
        .map(|item| (item.path.as_str(), item.slot_type))
        .collect();
    assert_eq!(slots, [(WARD, Some(3)), (CHILL, Some(2))]);
}
