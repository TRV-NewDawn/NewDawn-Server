//! What admins plan for later, end to end: tasks run by themselves with their author's rights, once, and never late.

mod support;

use std::time::Duration;

use libretrv_admin::{AdminError, ClientError, Request};
use libretrv_store::schedule::{NewTask, Repeat};
use libretrv_store::{Actor, SiteSetting, Store};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::macros::format_description;

use support::*;

async fn call(harness: &Harness, login: Option<&str>, request: Value) -> Result<Value, AdminError> {
    let request: Request = serde_json::from_value(request).unwrap();
    match harness.admin().await.call_for(login, &request).await {
        Ok(value) => Ok(value),
        Err(ClientError::Rpc(error)) => Err(error),
        Err(other) => panic!("{other}"),
    }
}

async fn switch(harness: &Harness, on: bool) {
    let set = json!({"method": "feature.set", "params": {"on": on, "features": ["scheduler"]}});
    call(harness, None, set).await.unwrap();
}

/// `seconds` from now by the clock in UTC.
fn soon(seconds: i64) -> String {
    let at = OffsetDateTime::now_utc() + time::Duration::seconds(seconds);
    at.format(format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second]"
    ))
    .unwrap()
}

fn save(name: &str, at: &str, repeat: &str, work: Value) -> Value {
    let mut params = json!({"name": name, "at": at, "zone": "UTC", "repeat": repeat});
    params["method"] = work["method"].clone();
    params["params"] = work["params"].clone();
    json!({"method": "schedule.save", "params": params})
}

fn say(text: &str) -> Value {
    json!({"method": "server.say", "params": {"text": text}})
}

/// The log once it has `lines`, the newest first: name, outcome and why.
async fn log(harness: &Harness, lines: usize) -> Vec<(String, String, String)> {
    for _ in 0..200 {
        let list = call(harness, None, json!({"method": "schedule.list"}))
            .await
            .unwrap();
        let log = list["log"].as_array().unwrap();
        if log.len() >= lines && log.iter().all(|run| run["outcome"] != "unknown") {
            let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
            let line = |run: &Value| (text(&run["name"]), text(&run["outcome"]), text(&run["why"]));
            return log.iter().map(line).collect();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the log never had {lines} lines");
}

async fn audited(harness: &Harness, action: &str) -> Vec<Value> {
    let tail = json!({"method": "audit.tail", "params": {"n": 50, "action_prefix": action}});
    let rows = call(harness, None, tail).await.unwrap();
    rows.as_array().unwrap().clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_runs_once_with_its_authors_rights() {
    let harness = Harness::start().await;
    switch(&harness, false).await;
    let off = call(&harness, None, json!({"method": "schedule.list"})).await;
    assert_eq!(off.unwrap_err().code, AdminError::INVALID_STATE);
    switch(&harness, true).await;
    for (login, role) in [
        ("rick", "owner"),
        ("morty", "event_host"),
        ("summer", "read_only"),
    ] {
        let add = json!({"method": "admins.add", "params": {"login": login, "name": login, "role": role}});
        call(&harness, None, add).await.unwrap();
    }

    let gift = json!({"method": "claims.grant_all", "params": {"items": [{"item": "item/zq", "count": 1}]}});
    let refused = |answer: Result<Value, AdminError>| answer.unwrap_err().code;
    let sneaky = save("Gift", &soon(60), "once", gift.clone());
    let sneaky = call(&harness, Some("morty"), sneaky).await;
    assert_eq!(refused(sneaky), AdminError::INVALID_STATE);
    let looks = save("Hello", &soon(60), "once", say("hi"));
    let looks = call(&harness, Some("summer"), looks).await;
    assert_eq!(refused(looks), AdminError::FORBIDDEN);
    let grave = json!({"method": "server.lock", "params": {"on": true}});
    let grave = call(&harness, None, save("Lock", &soon(60), "once", grave)).await;
    assert_eq!(refused(grave), AdminError::INVALID_PARAMS);
    let over = call(&harness, None, save("Old", &soon(-60), "once", say("hi"))).await;
    assert_eq!(refused(over), AdminError::INVALID_PARAMS);
    let mut nowhere = save("Zone", &soon(60), "once", say("hi"));
    nowhere["params"]["zone"] = json!("Nowhere/Zq");
    let nowhere = call(&harness, None, nowhere).await;
    assert_eq!(refused(nowhere), AdminError::INVALID_PARAMS);

    // An event host cannot take over what an owner planned.
    let list = call(
        &harness,
        Some("rick"),
        save("Gift", &soon(600), "daily", gift),
    )
    .await
    .unwrap();
    let id = list["tasks"][0]["id"].clone();
    let mut taken = save("Gift", &soon(600), "daily", say("hi"));
    taken["params"]["id"] = id.clone();
    for request in [
        taken,
        json!({"method": "schedule.pause", "params": {"id": id, "paused": true}}),
        json!({"method": "schedule.delete", "params": {"id": id}}),
    ] {
        let answer = call(&harness, Some("morty"), request).await;
        assert_eq!(refused(answer), AdminError::INVALID_STATE);
    }

    let hello = save("Hello", &soon(2), "weekly", say("hi"));
    call(&harness, Some("morty"), hello).await.unwrap();
    let ran = ("Hello".to_owned(), "ran".to_owned(), String::new());
    assert_eq!(log(&harness, 1).await, [ran]);
    let said = audited(&harness, "server.say").await;
    assert_eq!(said.len(), 1);
    assert_eq!(said[0]["actor_name"], "morty");
    let list = call(&harness, None, json!({"method": "schedule.list"}))
        .await
        .unwrap();
    let hello = (list["tasks"].as_array().unwrap().iter()).find(|task| task["name"] == "Hello");
    assert!(
        hello.unwrap()["next"].is_string(),
        "it runs again next week"
    );

    // A role taken away takes its tasks' rights with it.
    let again = save("Again", &soon(2), "once", say("hi"));
    call(&harness, Some("morty"), again).await.unwrap();
    let lower = json!({"method": "admins.set", "params": {"id": 2, "role": "read_only"}});
    call(&harness, None, lower).await.unwrap();
    let lines = log(&harness, 2).await;
    assert_eq!(lines[0].1, "failed");
    assert!(lines[0].2.contains("no longer"), "{lines:?}");
    assert_eq!(audited(&harness, "server.say").await.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_planned_gift_waits_for_a_second_admin() {
    let harness = Harness::start().await;
    switch(&harness, true).await;
    for login in ["rick", "beth"] {
        let add = json!({"method": "admins.add", "params": {"login": login, "name": login, "role": "owner"}});
        call(&harness, None, add).await.unwrap();
    }
    let second = json!({"method": "admins.second", "params": {"on": true}});
    call(&harness, Some("rick"), second).await.unwrap();
    let gift = json!({"method": "claims.grant_all", "params": {"items": [{"item": "item/zq", "count": 1}]}});
    let gift = save("Gift", &soon(1), "once", gift);
    call(&harness, Some("rick"), gift).await.unwrap();
    assert_eq!(log(&harness, 1).await[0].1, "waiting");
    let waiting = call(&harness, None, json!({"method": "approvals.list"}))
        .await
        .unwrap();
    assert_eq!(waiting[0]["method"], "claims.grant_all");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missed_task_is_skipped() {
    let mut harness = Harness::start_with(Options {
        prepare: Some(Box::new(|store: &mut Store| {
            let off = [(SiteSetting::Features, Some("scheduler=0"))];
            let mut site = store.moderation();
            site.set_site_settings(Actor::server(), &off).unwrap();
            let task = |name: &str, repeat| NewTask {
                name: name.to_owned(),
                method: "server.say".to_owned(),
                params: r#"{"text":"late"}"#.to_owned(),
                at: "2026-01-01T10:00".to_owned(),
                zone: "UTC".to_owned(),
                repeat,
            };
            let host = Actor::Admin { uid: 0, pid: 1 };
            let mut schedule = store.schedule();
            schedule
                .save(host, None, &task("Zq once", Repeat::Once), 1000)
                .unwrap();
            schedule
                .save(host, None, &task("Zq daily", Repeat::Daily), 2000)
                .unwrap();
        })),
        ..Options::default()
    })
    .await;
    // Off, it stands still.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    switch(&harness, true).await;
    let lines = log(&harness, 2).await;
    assert_eq!(lines.len(), 2);
    assert!(lines.iter().all(|line| line.1 == "skipped"), "{lines:?}");
    assert!(lines[0].2.contains("down"));
    assert!(audited(&harness, "server.say").await.is_empty());
    harness.restart().await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(log(&harness, 2).await.len(), 2, "no burst after a restart");
}
