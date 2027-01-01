//! Operations end to end (`libretrvd::reload`): a data file of `world.data_dir` changed while a
//! player plays is picked up by `server.reload` without dropping its session, and one that does
//! not parse changes nothing. Every value is made up.

mod support;

use std::time::Duration;

use libretrv_admin::data_files::{
    DataCheckParams, DataChecked, DataFile, DataFiles, DataRestoreParams, DataSaveParams,
    DataShowParams, DataText, DataWhen,
};
use libretrv_admin::operations::ReloadReport;
use libretrv_admin::results::MobList;
use libretrv_admin::{AdminError, Feature, FeatureSetParams, Request};
use libretrv_codec::generated::exe_103_457 as wire;
use libretrv_codec::{Blob, Message as _};
use libretrv_world::data::Data;
use libretrvd::world::net_event::{self, Param};

use support::*;

/// The most mobs one `mob.spawn` brings: one a spawn offset of data/tuning.yaml's.
async fn spawn_max(harness: &Harness) -> u32 {
    let list: MobList = harness
        .admin()
        .await
        .call_as(&Request::MobList)
        .await
        .unwrap();
    list.spawn_max
}

/// The client's `Ping` and trvd's answer to it: the session is alive.
async fn pings(player: &mut Player) {
    let ping = wire::WorldNetEvent {
        entity_id: player.entity,
        params: Blob::new(
            "NetEventParams",
            net_event::encode_params(&[Param::F64(12.5), Param::F64(0.0)]),
        ),
        event_name: "Ping".to_owned(),
        event_constant: Some(84),
        ..Default::default()
    };
    player.world.send(&ping.to_raw()).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        match player.world.read(left).await {
            Some(Read::Message(message)) if message.type_id == wire::WorldNetEvent::TYPE_ID => {
                if server_event(&message).1 == "Ping" {
                    return;
                }
            }
            Some(Read::Message(_)) => {}
            Some(Read::Closed) => panic!("the session ended"),
            None => panic!("no Ping answered within 30 s"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reload_keeps_sessions() {
    let data = tempfile::tempdir().unwrap();
    let tuning_path = data.path().join("tuning.yaml");
    let tuning = Data::builtin_text("tuning.yaml").unwrap();
    // Two admin spawn offsets of the five at start.
    let five = "offsets: [[3.0, 0.0, 0.0], [3.0, 0.0, 2.0], [3.0, 0.0, -2.0], [5.0, 0.0, 1.0], \
                [5.0, 0.0, -1.0]]";
    assert!(
        tuning.contains(five),
        "data/tuning.yaml's admin_spawn changed"
    );
    let two = tuning.replacen(five, "offsets: [[3.0, 0.0, 0.0], [3.0, 0.0, 2.0]]", 1);
    std::fs::write(&tuning_path, &two).unwrap();
    let harness = Harness::start_with(Options {
        data_dir: Some(data.path().to_owned()),
        ..Options::default()
    })
    .await;
    assert_eq!(spawn_max(&harness).await, 2, "the folder's tuning at start");
    let glyph = 900_000_000_000_361;
    harness.allow_and_skip(glyph, "Zqreload").await;
    let mut player = enter(&harness, glyph, "zqreload@example.invalid", 36).await;

    // Three offsets now: the reload takes the changed file, and the session goes on.
    let three = tuning.replacen(
        five,
        "offsets: [[3.0, 0.0, 0.0], [3.0, 0.0, 2.0], [3.0, 0.0, -2.0]]",
        1,
    );
    std::fs::write(&tuning_path, &three).unwrap();
    let mut admin = harness.admin().await;
    let report: ReloadReport = admin.call_as(&Request::ServerReload).await.unwrap();
    assert_eq!(report.data_files, ["tuning.yaml"]);
    assert!(
        report.applied.is_empty() && report.restart.is_empty(),
        "{report:?}"
    );
    assert!(report.worlds_kept >= 1, "the hub runs on: {report:?}");
    assert_eq!(spawn_max(&harness).await, 3);
    pings(&mut player).await;

    // Read again unchanged, nothing is reloaded; a file that does not parse changes nothing.
    let again: ReloadReport = admin.call_as(&Request::ServerReload).await.unwrap();
    assert!(again.data_files.is_empty(), "{again:?}");
    std::fs::write(&tuning_path, "admin_spawn: [not, a, table").unwrap();
    let refused = admin.call(&Request::ServerReload).await.unwrap_err();
    let refused = refused.rpc().expect("trvd's refusal");
    assert_eq!(refused.code, AdminError::INVALID_STATE, "{refused:?}");
    assert!(refused.message.contains("tuning.yaml"), "{refused:?}");
    assert_eq!(spawn_max(&harness).await, 3);
    pings(&mut player).await;
}

/// The refusal of `request`.
async fn refusal(admin: &mut libretrv_admin::AdminClient, request: Request) -> AdminError {
    let refused = admin.call(&request).await.unwrap_err();
    refused.rpc().expect("trvd's refusal").clone()
}

/// A drop file reaches the worlds that are open, play's rewards change at once, and a file read at
/// the start is said to take a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_takes_each_file_as_it_can() {
    let folder = tempfile::tempdir().unwrap();
    let harness = Harness::start_with(Options {
        data_dir: Some(folder.path().to_owned()),
        ..Options::default()
    })
    .await;
    let mut admin = harness.admin().await;
    let builtin = |file: &str| Data::builtin_text(file).unwrap();
    let write = |file: &str, text: &str| std::fs::write(folder.path().join(file), text).unwrap();

    write(
        "loot_tags.yaml",
        &format!("{}\n# Zq\n", builtin("loot_tags.yaml")),
    );
    let report: ReloadReport = admin.call_as(&Request::ServerReload).await.unwrap();
    assert_eq!(report.data_files, ["loot_tags.yaml"]);
    assert_eq!(report.worlds_kept, 0, "the open worlds take it: {report:?}");

    write(
        "tuning.yaml",
        &format!("{}\n# Zq\n", builtin("tuning.yaml")),
    );
    let report: ReloadReport = admin.call_as(&Request::ServerReload).await.unwrap();
    assert_eq!(report.data_files, ["tuning.yaml"]);
    assert!(
        report.worlds_kept >= 1,
        "the hub keeps its rules: {report:?}"
    );

    // The hub runs with what was before the tuning: it keeps its drops too.
    write(
        "loot_tags.yaml",
        &format!("{}\n# Zq 2\n", builtin("loot_tags.yaml")),
    );
    let report: ReloadReport = admin.call_as(&Request::ServerReload).await.unwrap();
    assert!(report.worlds_kept >= 1, "{report:?}");

    let subclass = libretrv_world::start_data::builtin_text("subclass.yaml").unwrap();
    write("subclass.yaml", &format!("{subclass}\n# Zq\n"));
    for _ in 0..2 {
        let report: ReloadReport = admin.call_as(&Request::ServerReload).await.unwrap();
        assert_eq!(report.data_restart, ["subclass.yaml"]);
        assert!(report.data_files.is_empty(), "{report:?}");
    }
    write("subclass.yaml", "nonsense: [");
    let refused = refusal(&mut admin, Request::ServerReload).await;
    assert!(refused.message.contains("subclass.yaml"), "{refused:?}");
}

/// The data files over the admin socket: listed, checked, saved over what was read alone, and
/// taken back; refused while the feature is off.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn data_files_are_saved_and_taken_back() {
    let folder = tempfile::tempdir().unwrap();
    let harness = Harness::start_with(Options {
        data_dir: Some(folder.path().to_owned()),
        ..Options::default()
    })
    .await;
    let mut admin = harness.admin().await;
    for on in [false, true] {
        let set = Request::FeatureSet(FeatureSetParams {
            on,
            features: vec![Feature::DataFiles],
        });
        admin.call(&set).await.unwrap();
        assert_eq!(admin.call(&Request::DataFiles).await.is_ok(), on);
    }

    let files: DataFiles = admin.call_as(&Request::DataFiles).await.unwrap();
    assert!(files.folder && files.files.iter().all(|row| !row.own && !row.waits));
    let file = "delves/loot.yaml";
    let show = |which| {
        Request::DataShow(DataShowParams {
            file: file.to_owned(),
            which,
        })
    };
    let first: DataFile = admin.call_as(&show(DataText::Current)).await.unwrap();
    assert_eq!(first.text, Data::builtin_text(file).unwrap());
    let own = format!("{}\n# Zq\n", first.text);
    let save = |text: &str, hash: &str| {
        Request::DataSave(DataSaveParams {
            file: file.to_owned(),
            text: text.to_owned(),
            hash: Some(hash.to_owned()),
        })
    };

    // A check keeps nothing, and a wrong text changes nothing.
    let check = DataCheckParams {
        file: file.to_owned(),
        text: own.clone(),
    };
    let checked: DataChecked = admin.call_as(&Request::DataCheck(check)).await.unwrap();
    assert_eq!(checked.when, DataWhen::Now);
    refusal(&mut admin, save("nonsense: [", &first.hash)).await;
    assert!(!folder.path().join(file).exists());

    let report: ReloadReport = admin.call_as(&save(&own, &first.hash)).await.unwrap();
    assert_eq!(
        (report.data_files, report.worlds_kept),
        (vec![file.to_owned()], 0)
    );
    assert_eq!(
        std::fs::read_to_string(folder.path().join(file)).unwrap(),
        own
    );
    let stale = refusal(&mut admin, save(&first.text, &first.hash)).await;
    assert!(stale.message.contains("meanwhile"), "{stale:?}");

    let restore = |to| {
        Request::DataRestore(DataRestoreParams {
            file: file.to_owned(),
            to,
            hash: None,
        })
    };
    admin.call(&restore(DataText::Builtin)).await.unwrap();
    assert!(!folder.path().join(file).exists());
    admin.call(&restore(DataText::Before)).await.unwrap();
    let last: DataFile = admin.call_as(&show(DataText::Current)).await.unwrap();
    assert!(last.row.own && last.text == own);

    let other = DataShowParams {
        file: "../trvd.yaml".to_owned(),
        which: DataText::Current,
    };
    let missing = refusal(&mut admin, Request::DataShow(other)).await;
    assert_eq!(missing.code, AdminError::NOT_FOUND, "{missing:?}");
}
