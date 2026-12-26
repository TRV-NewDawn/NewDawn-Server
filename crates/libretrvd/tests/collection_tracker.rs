//! The collection tracker, end to end: a player reads what it has and lacks and where that comes from, others read
//! only how much of it a public profile has.

mod support;

use std::sync::Arc;

use libretrv_admin::Request;
use libretrv_admin::results::CollectionReport;
use libretrv_content::tables::{
    Collectable, ItemCatalog, ItemDef, Recipe, RecipeBook, RecipeItem, collection_type,
};
use libretrv_store::auth::{Admission, SignUp};
use libretrv_store::{AccountId, Actor, Shows, Store};
use libretrvd::world::content::SYNTHETIC_MARK;
use serde_json::{Value, json};

use support::web::{Browser, get};
use support::*;

fn mount(n: u32) -> String {
    format!("collections/mount/{SYNTHETIC_MARK}_{n}")
}

/// The placeholder content with a named mount 2, which an item that a recipe makes unlocks.
fn content() -> Arc<libretrv_world::WorldContent> {
    let mut content = Arc::unwrap_or_clone(libretrvd::world::tables::placeholder());
    let unlocker = ItemDef {
        unlocks: vec![Collectable {
            kind: collection_type::MOUNT,
            key: mount(2),
        }],
        ..ItemDef::new("item/unlocker/zq_mount")
    };
    let named = ItemDef {
        name_key: "$zq_mount".to_owned(),
        ..ItemDef::new(&mount(2))
    };
    let mut items = content.items.items.clone();
    items.extend([unlocker, named]);
    content
        .names
        .insert("$zq_mount".to_owned(), "Zq <b>horse".to_owned());
    content.recipes = RecipeBook::from_recipes([Recipe {
        id: "zq_mount".to_owned(),
        results: vec![RecipeItem {
            prefab: "item/unlocker/zq_mount".to_owned(),
            count: 1,
            ..RecipeItem::default()
        }],
        ..Recipe::default()
    }]);
    content.collections.insert(
        "mount".to_owned(),
        vec![("Zq horses".to_owned(), vec![mount(2)])],
    );
    Arc::new(content.with_items(ItemCatalog::from_items(items)))
}

/// "Newbie", whose profile is public.
fn prepare(store: &mut Store) {
    use argon2::PasswordHasher;

    let hash = argon2::Argon2::default()
        .hash_password_with_salt(b"old horse 1", &[7; 16])
        .unwrap()
        .to_string();
    let sign_up = SignUp {
        player_name: None,
        login_name: "zqlogin",
        password_hash: &hash,
        code: None,
        email: None,
        admission: Admission {
            open: true,
            invites: true,
            approval: false,
        },
    };
    let made = store.auth().sign_up(Actor::server(), &sign_up).unwrap();
    let named = store
        .accounts()
        .choose_name(Actor::server(), made.account(), "Newbie");
    named.unwrap().unwrap();
    let shows = Shows {
        profile: true,
        off_boards: false,
        ..Shows::default()
    };
    store.visibility().choose(AccountId(1), shows).unwrap();
}

async fn call(harness: &Harness, method: &str, params: Value) {
    let request = Request::from_method_params(method, Some(params)).unwrap();
    let answer: Result<Value, _> = harness.admin().await.call_as(&request).await;
    answer.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_player_sees_what_it_lacks_and_where_it_comes_from() {
    let auth = libretrvd::AuthSettings::libre(&[9; libretrv_codec::SIGNING_KEY_LEN]);
    let harness = Harness::start_with(Options {
        auth: Some(auth.with_api("https://trv.example.org")),
        prepare: Some(Box::new(prepare)),
        world_content: Some(content()),
        ..Options::default()
    })
    .await;
    let addr = harness.auth_addr();
    assert_eq!(get(addr, "/collections").await.status, 401);
    let browser = Browser::signed_in(addr, "zqlogin", "old+horse+1").await;
    let account = browser.get("/").await.body;
    assert!(account.contains("href=\"/collections\""));

    let all = browser.get("/collections").await;
    assert_eq!(all.status, 200);
    assert!(
        all.body.contains("href=\"/collections?kind=mount\""),
        "{}",
        all.body
    );
    let lacked = browser
        .get("/collections?kind=mount&have=no&name=horse")
        .await
        .body;
    assert!(
        lacked.contains("Zq &lt;b&gt;horse") && !lacked.contains("<b>horse"),
        "{lacked}"
    );
    assert!(
        lacked.contains("Zq horses") && lacked.contains(">Crafting</span>"),
        "{lacked}"
    );
    let crafted = browser.get("/collections?from=crafting").await.body;
    assert!(crafted.contains("Zq &lt;b&gt;horse"));
    let unknown = browser
        .get("/collections?kind=mount&from=unknown")
        .await
        .body;
    assert!(!unknown.contains("&lt;b&gt;horse"));
    for wrong in [
        "kind=zq",
        "kind=mount&group=99",
        "group=0",
        "have=zq",
        "from=zq",
        "page=0",
    ] {
        let answer = browser.get(&format!("/collections?{wrong}")).await;
        assert_eq!(answer.status, 400, "{wrong}");
    }

    let grant = json!({"account": 1, "kind": "mount", "prefab": mount(2)});
    let request = Request::from_method_params("collection.grant", Some(grant)).unwrap();
    let _: CollectionReport = harness.admin().await.call_as(&request).await.unwrap();
    let had = browser
        .get("/collections?kind=mount&have=yes&name=horse")
        .await
        .body;
    assert!(had.contains("Zq &lt;b&gt;horse"), "{had}");

    let profile = get(addr, "/players/Newbie").await.body;
    assert!(
        profile.contains("<h2>Collections</h2>") && profile.contains("Mounts"),
        "{profile}"
    );
    assert!(!profile.contains("horse"));

    let off = json!({"on": false, "features": ["collection_tracker"]});
    call(&harness, "feature.set", off).await;
    assert_eq!(browser.get("/collections").await.status, 404);
    assert!(!browser.get("/").await.body.contains("/collections"));
    let profile = get(addr, "/players/Newbie").await.body;
    assert!(!profile.contains("<h2>Collections</h2>"));
}
