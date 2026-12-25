//! The webhooks as admins set them up. What is sent is tested in `libretrvd::webhooks`.

mod support;

use libretrv_admin::{AdminError, ClientError, Request};
use serde_json::{Value, json};

use support::*;

async fn call(harness: &Harness, login: Option<&str>, request: Value) -> Result<Value, AdminError> {
    let request: Request = serde_json::from_value(request).unwrap();
    match harness.admin().await.call_for(login, &request).await {
        Ok(value) => Ok(value),
        Err(ClientError::Rpc(error)) => Err(error),
        Err(other) => panic!("{other}"),
    }
}

fn save(url: &str, kinds: &[&str]) -> Value {
    json!({"method": "webhook.save", "params": {"name": "Zq", "url": url, "kinds": kinds}})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_webhook_keeps_its_secrets() {
    let harness = Harness::start().await;
    let list = json!({"method": "webhook.list"});
    for on in [false, true] {
        let set = json!({"method": "feature.set", "params": {"on": on, "features": ["webhooks"]}});
        call(&harness, None, set).await.unwrap();
        let listed = call(&harness, None, list.clone()).await;
        assert_eq!(listed.is_ok(), on);
    }
    for (login, role) in [
        ("rick", "owner"),
        ("unity", "admin"),
        ("morty", "event_host"),
        ("summer", "read_only"),
        ("beth", "moderator"),
    ] {
        let add = json!({"method": "admins.add", "params": {"login": login, "name": login, "role": role}});
        call(&harness, None, add).await.unwrap();
        let listed = call(&harness, Some(login), list.clone()).await;
        assert_eq!(listed.is_ok(), matches!(role, "owner" | "admin"), "{role}");
    }

    let address = "https://hooks.example.org/zq-token";
    for refused in [
        save("http://hooks.example.org/zq", &["rare_drop"]),
        save("https://127.0.0.1/zq", &["rare_drop"]),
        save("https://localhost/zq", &["rare_drop"]),
        save(address, &[]),
        save(address, &["zq"]),
        save(address, &["password_changed"]),
        json!({"method": "webhook.save", "params": {"name": "Zq", "kinds": ["rare_drop"]}}),
    ] {
        let answer = call(&harness, None, refused.clone()).await;
        assert_eq!(
            answer.unwrap_err().code,
            AdminError::INVALID_PARAMS,
            "{refused}"
        );
    }
    let made = save(address, &["rare_drop", "server_up", "rare_drop"]);
    let made = call(&harness, Some("rick"), made).await.unwrap();
    let secret = made["secret"].as_str().unwrap().to_owned();
    assert!(secret.starts_with("whsec_") && secret.len() > 40);
    let hook = &made["webhooks"][0];
    assert_eq!(hook["host"], "hooks.example.org");
    assert_eq!(hook["kinds"], json!(["rare_drop", "server_up"]));
    assert_eq!(hook["by"], "admin rick");
    let id = hook["id"].clone();

    let edit = json!({"method": "webhook.save", "params": {"id": id, "name": "New", "format": "discord", "kinds": ["contest_won"]}});
    let edited = call(&harness, None, edit).await.unwrap();
    assert_eq!(edited["webhooks"][0]["host"], "hooks.example.org");
    let again = json!({"method": "webhook.secret", "params": {"id": id}});
    let again = call(&harness, None, again).await.unwrap()["secret"].clone();
    assert_ne!(again, json!(secret));
    let audit = json!({"method": "audit.tail", "params": {"n": 50, "action_prefix": "webhook."}});
    let audit = call(&harness, None, audit).await.unwrap();
    assert_eq!(audit.as_array().unwrap().len(), 3);
    let listed = call(&harness, None, list.clone()).await.unwrap();
    for told in [edited, audit, listed] {
        let told = told.to_string();
        assert!(
            !told.contains("zq-token") && !told.contains("whsec_"),
            "{told}"
        );
    }

    for (method, more) in [
        ("webhook.switch", json!({"id": id, "on": false})),
        ("webhook.delete", json!({"id": id})),
    ] {
        call(&harness, None, json!({"method": method, "params": more}))
            .await
            .unwrap();
    }
    let gone = json!({"method": "webhook.test", "params": {"id": id}});
    assert_eq!(
        call(&harness, None, gone).await.unwrap_err().code,
        AdminError::INVALID_STATE
    );
}
