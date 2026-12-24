//! `name.search`: what it lists is what the setting methods take, on made-up content and on the
//! install `TRV_INSTALL` names.

mod support;

use std::sync::Arc;

use libretrv_admin::results::{NameMatches, PuppetStatus};
use libretrv_admin::{
    AdminClient, AdminError, NAME_SEARCH_MAX, NameSearchKind, NameSearchParams, Request,
};
use libretrv_content::tables::{Activity, Claim, Claims, ItemCatalog, ItemDef};
use libretrv_entity::{ObjectBuilder, Val};
use libretrvd::world::content::{BaseStats, PlayerBuilder, StoreData};
use serde_json::{Value, json};
use support::*;

const GLYPH: u64 = 900_000_000_000_981;
const EMAIL: &str = "zq.names@example.invalid";
const PUPPET_GLYPH: u64 = 900_000_000_000_982;

const STORE: &str = "
class_page: {credits: 500, cubits: 5000, order: reversed, src: made up}
boxes: []
products:
  - {home: STARTERPACK, id: ZQ_BUNDLE, items: {item/crafting/zq_ore: 5}, src: ours}
collectables: {tab: STYLE, tables: {}, observed: {}}
new: []
entitlements:
  - {id: ZQ_MAKEGOOD, items: {item/crafting/zq_ore: 50}, src: ours}
";

async fn search(
    admin: &mut AdminClient,
    kind: NameSearchKind,
    within: Option<&str>,
    query: &str,
    limit: Option<u32>,
) -> NameMatches {
    let params = NameSearchParams {
        kind,
        query: query.to_owned(),
        within: within.map(str::to_owned),
        limit,
    };
    admin.call_as(&Request::NameSearch(params)).await.unwrap()
}

/// The request that sets `name` of `kind` on account 1, or on the puppet `puppet` of account 2.
fn setting(kind: NameSearchKind, within: Option<&str>, name: &str, puppet: u32) -> Request {
    let (method, params) = match kind {
        NameSearchKind::Star => (
            "progression.set",
            json!({"account": 1, "system": within, "node": name, "action": "unlock"}),
        ),
        NameSearchKind::Adventure => ("adventures.grant", json!({"account": 1, "id": name})),
        NameSearchKind::StoryStep => ("goldenthread.set", json!({"account": 1, "step": name})),
        NameSearchKind::Counter => (
            "metrics.set",
            json!({"account": 1, "metric": name, "value": 3}),
        ),
        NameSearchKind::Badge => (
            "badges.grant",
            json!({"account": 1, "group": name, "rank": 0}),
        ),
        NameSearchKind::Title => ("titles.grant", json!({"account": 1, "title": name})),
        NameSearchKind::Gift => ("claims.grant", json!({"account": 1, "key": name})),
        NameSearchKind::Product => ("store.grant", json!({"account": 1, "product": name})),
        NameSearchKind::Entitlement => ("store.grant", json!({"account": 1, "entitlement": name})),
        NameSearchKind::Costume => (
            "puppet.act",
            json!({"puppet": puppet, "action": {"kind": "costume", "costume": name}}),
        ),
        NameSearchKind::Command => ("player.command", json!({"account": 1, "line": name})),
        NameSearchKind::Collectable => (
            "collection.grant",
            json!({"account": 1, "kind": within, "prefab": name}),
        ),
        NameSearchKind::GemAbility => (
            "gem.grant",
            json!({"account": 1, "size": "big", "ability": name}),
        ),
        NameSearchKind::PvpMap => ("pvp.open", json!({"mode": "dm_2", "map": name})),
        NameSearchKind::Dungeon => ("world.dungeon_place", json!({"world": 1, "kit": name})),
    };
    Request::from_method_params(method, Some(params)).unwrap()
}

/// Why trvd refuses to set `name`, if it does.
async fn refused(admin: &mut AdminClient, request: &Request) -> Option<AdminError> {
    let error = admin.call(request).await.err()?;
    Some(error.rpc().unwrap_or_else(|| panic!("{error}")).clone())
}

/// Sets the first and the last names of each of `kinds`: each is taken, but for an adventure past
/// the most a player holds and a costume of another class than the puppet's. A made-up name is not.
async fn set_what_is_listed(harness: &Harness, kinds: &[(NameSearchKind, Option<&str>)]) {
    harness.allow_and_skip(GLYPH, "Zq Names").await;
    harness.allow_and_skip(PUPPET_GLYPH, "Zq Puppet").await;
    let _player = enter(harness, GLYPH, EMAIL, 1).await;
    let mut admin = harness.admin().await;
    let puppet: Value = json!({"account": 2, "visible": true, "name": "Zq"});
    let puppet = Request::from_method_params("puppet.add", Some(puppet)).unwrap();
    let puppet: PuppetStatus = admin.call_as(&puppet).await.unwrap();
    for &(kind, within) in kinds {
        let listed = search(&mut admin, kind, within, "", Some(NAME_SEARCH_MAX)).await;
        assert!(!listed.names.is_empty(), "{kind:?} {within:?}");
        let made_up = match kind {
            NameSearchKind::Command => "!zq_nothing",
            _ => "zq_nothing",
        };
        let request = setting(kind, within, made_up, puppet.id);
        let unknown = if kind == NameSearchKind::Command {
            admin.call(&request).await.unwrap()["reply"].to_string()
        } else {
            refused(&mut admin, &request).await.unwrap().message
        };
        let names = &listed.names;
        let tried = names.iter().take(3).chain(names.iter().rev().take(3));
        for name in tried {
            if kind == NameSearchKind::Costume {
                // A puppet wears what its account owns.
                let own = json!({"account": 2, "kind": "costume", "prefab": name.name});
                let own = Request::from_method_params("collection.grant", Some(own)).unwrap();
                admin.call(&own).await.unwrap();
            }
            let request = setting(kind, within, &name.name, puppet.id);
            if kind == NameSearchKind::Command {
                let reply = admin.call(&request).await.unwrap()["reply"].to_string();
                assert_ne!(reply, unknown, "{name:?}");
                continue;
            }
            if let Some(error) = refused(&mut admin, &request).await {
                let expected = match kind {
                    NameSearchKind::Adventure => "refused: TooMany",
                    NameSearchKind::Costume => "the costume is another class's",
                    _ => panic!("{kind:?} {name:?}: {error:?}"),
                };
                assert_eq!(error.message, expected, "{name:?}");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn listed_names_are_accepted() {
    let ore = ItemDef {
        category: "Crafting".into(),
        ..ItemDef::new("item/crafting/zq_ore")
    };
    let content = Arc::unwrap_or_clone(libretrvd::world::tables::placeholder());
    let names = [("$ZqOre_item_name", "Zq Ore"), ("$ZqWalk", "Take a Walk")];
    let names = names.map(|(key, text)| (key.to_owned(), text.to_owned()));
    let mut content = content
        .with_items(ItemCatalog::from_items(vec![ore]))
        .with_names(names.into());
    let gift = |key: &str| {
        let mut object = ObjectBuilder::new("claimprefab").unwrap();
        object.set_in(0, 11, Val::Bool(true)).unwrap();
        let claim = Claim {
            kind: "ClaimPrefab".into(),
            object: object.encode(),
            items: vec![("item/crafting/zq_ore".into(), 1)],
            ..Claim::default()
        };
        (key.to_owned(), claim)
    };
    content.claims = Claims::from_claims(["zq_makegood", "a_zq_gift", "zq [odd]"].map(gift));
    let walk = Activity {
        id: "adv_zq_walk".into(),
        name: "$ZqWalk".into(),
        ..Activity::default()
    };
    Arc::make_mut(&mut content.activities)
        .by_id
        .insert(walk.id.clone(), walk);
    let archive = tempfile::tempdir().unwrap();
    for file in ["e_g_pvp_zq.blueprint", "E_Upper.blueprint", "zq.txt"] {
        std::fs::write(archive.path().join(file), b"zq").unwrap();
    }
    let harness = Harness::start_with(Options {
        world_content: Some(Arc::new(content)),
        store_data: Some(Arc::new(StoreData::parse(STORE).unwrap())),
        minigame_archive: Some(archive.path().to_owned()),
        ..Options::default()
    })
    .await;
    set_what_is_listed(
        &harness,
        &[
            (NameSearchKind::Counter, None),
            (NameSearchKind::Gift, None),
            (NameSearchKind::Product, None),
            (NameSearchKind::Entitlement, None),
            (NameSearchKind::Command, None),
            (NameSearchKind::Collectable, Some("mount")),
        ],
    )
    .await;

    let mut admin = harness.admin().await;
    // Every word, in the name or in its text; a name that starts with the query first.
    let gifts = search(&mut admin, NameSearchKind::Gift, None, "ZQ", None).await;
    let names: Vec<_> = gifts.names.iter().map(|name| &name.name[..]).collect();
    assert_eq!(names, ["zq [odd]", "zq_makegood", "a_zq_gift"]);
    let gift = search(&mut admin, NameSearchKind::Gift, None, "gift zq", None).await;
    assert_eq!((gift.total, &gift.names[0].name[..]), (1, "a_zq_gift"));
    let found = search(
        &mut admin,
        NameSearchKind::Adventure,
        None,
        "walk take",
        None,
    )
    .await;
    assert_eq!(found.names[0].name, "adv_zq_walk");
    assert_eq!(found.names[0].text.as_deref(), Some("Take a Walk"));
    let maps = search(&mut admin, NameSearchKind::PvpMap, None, "", None).await;
    let names: Vec<_> = maps.names.iter().map(|name| &name.name[..]).collect();
    assert_eq!(names, ["e_g_pvp_zq"]);
    // The first 30 without a limit, and the count of all.
    let counters = search(&mut admin, NameSearchKind::Counter, None, "", None).await;
    assert_eq!(counters.names.len(), 30);
    assert!(counters.total > 100);
    let none = search(&mut admin, NameSearchKind::Counter, None, "zq zq", Some(1)).await;
    assert_eq!((none.names.len(), none.total), (0, 0));

    // A system no host serves is refused; nothing is audited.
    let unknown = json!({"kind": "star", "within": "zq_system"});
    let unknown = Request::from_method_params("name.search", Some(unknown)).unwrap();
    let error = refused(&mut admin, &unknown).await.unwrap();
    assert_eq!(error.code, AdminError::INVALID_PARAMS);
    let mut store = libretrv_store::Store::open(&harness.db_path).unwrap();
    let audit = store.audit().tail(1, Some("name.search")).unwrap();
    assert!(audit.is_empty());
}

/// Every kind lists names of the install trvd accepts, but those of the archive (`dungeon`,
/// `pvp_map`) and of a captured entry (`title`); `placeable` finds the items that place an object.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn install_names_are_accepted() {
    let Some(root) = std::env::var_os("TRV_INSTALL") else {
        return eprintln!("TRV_INSTALL is not set: skipped");
    };
    let root = std::path::PathBuf::from(root);
    if !root.join("manifest.txt").is_file() {
        return eprintln!("no TRV install at {}: skipped", root.display());
    }
    let content = libretrvd::world::tables::from_install(&root).unwrap();
    let install = libretrv_content::Install::open(&root).unwrap();
    let stats = BaseStats::of(libretrv_world::data::Data::builtin());
    let players = PlayerBuilder::load(&install, stats)
        .unwrap()
        .with_items(Arc::clone(&content.items));
    let harness = Harness::start_with(Options {
        content: Some(Arc::new(
            libretrvd::HubEntry::synthetic_with(players, None).unwrap(),
        )),
        world_content: Some(content),
        ..Options::default()
    })
    .await;
    let mut kinds: Vec<(NameSearchKind, Option<&str>)> = NameSearchKind::ALL
        .into_iter()
        .filter(|kind| {
            !matches!(
                kind,
                NameSearchKind::Star
                    | NameSearchKind::Collectable
                    | NameSearchKind::Dungeon
                    | NameSearchKind::PvpMap
                    | NameSearchKind::Title
            )
        })
        .map(|kind| (kind, None))
        .collect();
    for system in ["standard", "fishing", "gearcrafting", "runecrafting"] {
        kinds.push((NameSearchKind::Star, Some(system)));
    }
    for kind in libretrv_admin::CollectionKindName::ALL {
        kinds.push((NameSearchKind::Collectable, Some(kind.as_str())));
    }
    set_what_is_listed(&harness, &kinds).await;

    let placeable = json!({"query": "chest", "kind": "placeable", "limit": 5});
    let placeable = Request::from_method_params("item.search", Some(placeable)).unwrap();
    let found = harness.admin().await.call(&placeable).await.unwrap();
    assert!(found["total"].as_u64().unwrap() > 0);
}
