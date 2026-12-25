//! The people of the admin panel end to end: each call is made in the name its proxy signed in,
//! with that person's role, and the audit log shows them.

mod support;

use libretrv_admin::results::{
    AboutAccount, AccountSummary, AdminInfo, AdminsReport, ApprovalInfo, ApprovalRun, AuditEntry,
    BackupOpened, BackupPart, BackupReport, BackupsReport, HealthPart, HealthReport, HealthState,
    RoleInfo, Sanctioned,
};
use libretrv_admin::{
    AccountId, AccountRef, AdminAddParams, AdminClient, AdminError, AdminParams, AdminSetParams,
    AdminsSecondParams, ApprovalParams, AuditTailParams, BackupOpenParams, BackupReadParams,
    BanParams, ClientError, HealthParams, PersonRole, Request,
};
use libretrv_store::{Actor, Character, Store};
use serde::de::DeserializeOwned;

use support::*;

const ALPHA: u64 = 900_000_000_000_821;

/// `request` in the name of `login`, as the panel sends it.
async fn call_as<T: DeserializeOwned>(
    admin: &mut AdminClient,
    login: &str,
    request: &Request,
) -> Result<T, AdminError> {
    match admin.call_for(Some(login), request).await {
        Ok(value) => Ok(serde_json::from_value(value).unwrap()),
        Err(ClientError::Rpc(error)) => Err(error),
        Err(other) => panic!("{other}"),
    }
}

fn add(login: &str, name: &str, role: PersonRole) -> Request {
    Request::AdminsAdd(AdminAddParams {
        login: login.to_owned(),
        name: name.to_owned(),
        role,
    })
}

fn ban(account: u64) -> Request {
    Request::AccountBan(BanParams {
        account: AccountRef::Id(AccountId(account)),
        reason: "spam".to_owned(),
        minutes: Some(5),
        told: None,
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_call_has_the_persons_role_and_name() {
    let harness = Harness::start().await;
    let alpha = harness.allow_and_skip(ALPHA, "Alpha").await;
    let mut admin = harness.admin().await;

    // Nobody is on the list: a name gets nothing, a call without one still does everything.
    let refused = call_as::<RoleInfo>(&mut admin, "rick", &Request::AdminRole).await;
    let refused = refused.unwrap_err();
    assert_eq!(refused.code, AdminError::FORBIDDEN);
    assert!(refused.message.contains("trvctl admin add"), "{refused}");
    let rick: AdminInfo = (admin.call_as(&add("rick", "Rick", PersonRole::Owner)).await).unwrap();

    let role: RoleInfo = (call_as(&mut admin, "Rick", &Request::AdminRole).await).unwrap();
    let person = role.person.unwrap();
    assert_eq!((person.id, person.role), (rick.id, PersonRole::Owner));
    assert!(role.methods.iter().any(|method| method == "admins.add"));
    for (login, role) in [
        ("morty", PersonRole::Moderator),
        ("summer", PersonRole::ReadOnly),
    ] {
        let _: AdminInfo = (call_as(&mut admin, "rick", &add(login, login, role)).await).unwrap();
    }

    // The role is the server's to enforce, whatever the page shows.
    let refused = call_as::<Sanctioned>(&mut admin, "summer", &ban(alpha)).await;
    assert_eq!(refused.unwrap_err().code, AdminError::FORBIDDEN);
    let sneaky = add("beth", "Beth", PersonRole::Owner);
    let refused = call_as::<AdminInfo>(&mut admin, "morty", &sneaky).await;
    assert_eq!(refused.unwrap_err().code, AdminError::FORBIDDEN);
    let banned: Sanctioned = (call_as(&mut admin, "morty", &ban(alpha)).await).unwrap();
    assert_eq!(banned.sanction.author.as_deref(), Some("admin morty"));
    let tail = Request::AuditTail(AuditTailParams {
        n: 1,
        action_prefix: Some("account.ban".to_owned()),
    });
    let rows: Vec<AuditEntry> = admin.call_as(&tail).await.unwrap();
    assert_eq!(rows[0].actor_name.as_deref(), Some("morty"));

    // The moderators' socket gives an owner no more than moderation.
    let mut moderator = harness.moderator().await;
    let sneaky = call_as::<AdminInfo>(&mut moderator, "rick", &sneaky).await;
    assert_eq!(sneaky.unwrap_err().code, AdminError::FORBIDDEN);

    // A role taken away is gone at the next call; the last owner stays.
    let lower = Request::AdminsSet(AdminSetParams {
        id: rick.id,
        name: None,
        role: Some(PersonRole::Admin),
    });
    let last = call_as::<AdminInfo>(&mut admin, "rick", &lower).await;
    assert_eq!(last.unwrap_err().code, AdminError::INVALID_STATE);
    let morty = Request::AdminsRemove(AdminParams { id: rick.id + 1 });
    let _: AdminInfo = (call_as(&mut admin, "rick", &morty).await).unwrap();
    let refused = call_as::<Sanctioned>(&mut admin, "morty", &ban(alpha)).await;
    assert_eq!(refused.unwrap_err().code, AdminError::FORBIDDEN);
    let _: Sanctioned = admin.call_as(&ban(alpha)).await.unwrap();
}

/// With a second admin asked for, a grave action waits: who asked cannot agree, another can, once,
/// and it runs in the name of who asked. A call without a name does not wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_grave_action_waits_for_a_second_admin() {
    let harness = Harness::start().await;
    let alpha = harness.allow_and_skip(ALPHA, "Alpha").await;
    let mut admin = harness.admin().await;
    let second = |on| Request::AdminsSecond(AdminsSecondParams { on });
    let _: AdminInfo = (admin.call_as(&add("rick", "Rick", PersonRole::Owner)).await).unwrap();
    assert!(admin.call(&second(true)).await.is_err(), "it takes two");
    let _: AdminInfo = (admin
        .call_as(&add("morty", "Morty", PersonRole::Admin))
        .await)
        .unwrap();
    let refused = call_as::<AdminsReport>(&mut admin, "morty", &second(true)).await;
    assert_eq!(refused.unwrap_err().code, AdminError::FORBIDDEN);

    let delete = |account| {
        Request::from_method_params(
            "account.delete",
            Some(serde_json::json!({"account": account, "confirm": true})),
        )
        .unwrap()
    };
    let on: AdminsReport = (call_as(&mut admin, "rick", &second(true)).await).unwrap();
    assert!(on.second);
    let named = delete(serde_json::json!("Alpha"));
    let named = call_as::<serde_json::Value>(&mut admin, "morty", &named).await;
    assert_eq!(named.unwrap_err().code, AdminError::INVALID_PARAMS);
    let delete = delete(serde_json::json!(alpha));
    let waits = call_as::<serde_json::Value>(&mut admin, "morty", &delete).await;
    assert_eq!(waits.unwrap_err().code, AdminError::WAITING);
    let accounts: Vec<AccountSummary> = admin.call_as(&Request::AccountList).await.unwrap();
    assert_eq!(accounts[0].label.as_deref(), Some("Alpha"), "nothing ran");

    let list = Request::ApprovalsList;
    let waiting: Vec<ApprovalInfo> = (call_as(&mut admin, "rick", &list).await).unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].asked_name, "Morty");
    assert_eq!(waiting[0].params["account"], alpha);
    let agree = Request::ApprovalsAgree(ApprovalParams { id: waiting[0].id });
    let own = call_as::<ApprovalRun>(&mut admin, "morty", &agree).await;
    assert_eq!(own.unwrap_err().code, AdminError::INVALID_STATE);
    assert!(admin.call(&agree).await.is_err(), "nobody is no second");
    let _: ApprovalRun = (call_as(&mut admin, "rick", &agree).await).unwrap();
    let again = call_as::<ApprovalRun>(&mut admin, "rick", &agree).await;
    assert_eq!(again.unwrap_err().code, AdminError::NOT_FOUND);
    let tail = Request::AuditTail(AuditTailParams {
        n: 9,
        action_prefix: Some("a".to_owned()),
    });
    let rows: Vec<AuditEntry> = admin.call_as(&tail).await.unwrap();
    let by = |action: &str| {
        let row = rows.iter().rfind(|row| row.action == action).unwrap();
        row.actor_name.clone().unwrap()
    };
    assert_eq!(by("approvals.agree"), "Rick");
    assert_eq!(by("account.delete"), "Morty");

    // What trvd refuses to run waits again. Without a name nothing waits.
    let restore = Request::from_method_params(
        "account.restore",
        Some(serde_json::json!({"account": alpha, "snapshot": 999, "confirm": true})),
    )
    .unwrap();
    let waits = call_as::<serde_json::Value>(&mut admin, "morty", &restore).await;
    assert_eq!(waits.unwrap_err().code, AdminError::WAITING);
    let waiting: Vec<ApprovalInfo> = admin.call_as(&list).await.unwrap();
    let agree = Request::ApprovalsAgree(ApprovalParams { id: waiting[0].id });
    let failed = call_as::<ApprovalRun>(&mut admin, "rick", &agree).await;
    assert!(failed.is_err());
    let still: Vec<ApprovalInfo> = admin.call_as(&list).await.unwrap();
    assert_eq!(still, waiting);
    let refuse = Request::ApprovalsRefuse(ApprovalParams { id: waiting[0].id });
    let _: ApprovalInfo = (call_as(&mut admin, "morty", &refuse).await).unwrap();
    let error = admin.call(&restore).await.unwrap_err();
    assert!(matches!(error, ClientError::Rpc(error) if error.code != AdminError::WAITING));
}

/// A backup is downloaded by an owner in their own name alone, whole, by its listed name, and the
/// audit log keeps it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_owner_downloads_a_backup() {
    let harness = Harness::start().await;
    let mut admin = harness.admin().await;
    for (login, role) in [
        ("rick", PersonRole::Owner),
        ("beth", PersonRole::Owner),
        ("morty", PersonRole::Admin),
    ] {
        let _: AdminInfo = admin.call_as(&add(login, login, role)).await.unwrap();
    }
    let none: BackupsReport = admin.call_as(&Request::BackupsList).await.unwrap();
    assert!(none.backups.is_empty() && none.last_failure.is_none());
    let made: BackupReport = admin.call_as(&Request::ServerBackup).await.unwrap();
    let list: BackupsReport = admin.call_as(&Request::BackupsList).await.unwrap();
    assert_eq!(list.backups.len(), 1);
    assert_eq!(list.backups[0].bytes, made.bytes);
    assert_eq!(list.every_h, None);

    let open = |name: &str| {
        Request::BackupsOpen(BackupOpenParams {
            name: name.to_owned(),
        })
    };
    let name = list.backups[0].name.as_str();
    let refused = call_as::<BackupOpened>(&mut admin, "morty", &open(name)).await;
    assert_eq!(refused.unwrap_err().code, AdminError::FORBIDDEN);
    assert!(admin.call(&open(name)).await.is_err(), "nobody is no owner");
    for path in ["../trvd.db", "trvd.db", made.path.as_str()] {
        let refused = call_as::<BackupOpened>(&mut admin, "rick", &open(path)).await;
        assert_eq!(refused.unwrap_err().code, AdminError::NOT_FOUND, "{path}");
    }
    let BackupOpened { handle } = (call_as(&mut admin, "rick", &open(name)).await).unwrap();
    let read = |offset| {
        Request::BackupsRead(BackupReadParams {
            handle: handle.clone(),
            offset,
        })
    };
    let other = call_as::<BackupPart>(&mut admin, "beth", &read(0)).await;
    assert_eq!(other.unwrap_err().code, AdminError::NOT_FOUND);
    let mut whole = Vec::new();
    loop {
        let next = read(whole.len() as u64);
        let part: BackupPart = (call_as(&mut admin, "rick", &next).await).unwrap();
        if part.hex.is_empty() {
            break;
        }
        whole.extend(hex::decode(part.hex).unwrap());
    }
    assert!(
        whole == std::fs::read(&made.path).unwrap(),
        "the whole file"
    );
    let over = call_as::<BackupPart>(&mut admin, "rick", &read(0)).await;
    assert_eq!(over.unwrap_err().code, AdminError::NOT_FOUND);
    let tail = Request::AuditTail(AuditTailParams {
        n: 9,
        action_prefix: Some("backups.".to_owned()),
    });
    let rows: Vec<AuditEntry> = admin.call_as(&tail).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].actor_name.as_deref(), Some("rick"));

    // A backup that fails says so, here and in the list: its folder is a file now.
    let dir = std::path::PathBuf::from(&list.dir);
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::write(&dir, "").unwrap();
    assert!(admin.call(&Request::ServerBackup).await.is_err());
    std::fs::remove_file(&dir).unwrap();
    let list: BackupsReport = admin.call_as(&Request::BackupsList).await.unwrap();
    assert!(list.last_failure.is_some());
}

/// The services are looked at once, and not again at once; a mail server that is gone is told.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn health_tells_what_works() {
    let harness = Harness::start().await;
    let mut admin = harness.admin().await;
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let mail = serde_json::json!({
        "host": "127.0.0.1", "port": port, "security": "none", "from": "a@example.org",
    });
    let mail = Request::from_method_params("mail.set", Some(mail)).unwrap();
    admin.call(&mail).await.unwrap();
    let health = |again| Request::ServerHealth(HealthParams { again });
    let first: HealthReport = admin.call_as(&health(false)).await.unwrap();
    let state = |part| (first.checks.iter().find(|check| check.part == part)).unwrap();
    assert_eq!(state(HealthPart::Mail).state, HealthState::Bad);
    assert!(state(HealthPart::Mail).detail.contains("cannot reach"));
    for part in [
        HealthPart::HumanCheck,
        HealthPart::FileHost,
        HealthPart::Certificate,
    ] {
        assert_eq!(state(part).state, HealthState::Off, "{part:?}");
    }
    assert!(state(HealthPart::Disk).detail.contains("GiB free"));
    let again: HealthReport = admin.call_as(&health(true)).await.unwrap();
    assert_eq!(again, first, "at most one look in half a minute");
}

/// What an account is beside its record: who brought it, its classes and its launchers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_is_described() {
    let mut harness = Harness::start_with(Options {
        prepare: Some(Box::new(|store: &mut Store| {
            let root = Actor::Admin { uid: 0, pid: 1 };
            let mut accounts = store.accounts();
            let alpha = accounts
                .allow(root, "900000000000821", Some("Alpha"))
                .unwrap()
                .id;
            for (class_id, level) in [(0, 4), (3, 20)] {
                let character = Character {
                    class_id,
                    level,
                    xp: 1,
                    prestige: 0,
                    gear: None,
                };
                store
                    .profile()
                    .upsert_character_local(alpha, &character)
                    .unwrap();
            }
            let now = time::OffsetDateTime::now_utc();
            store.auth().keep_sign_in(alpha, &[7; 32], now).unwrap();
        })),
        ..Options::default()
    })
    .await;
    let mut admin = harness.admin().await;
    let about = Request::from_method_params(
        "account.about",
        Some(serde_json::json!({"account": "Alpha"})),
    )
    .unwrap();
    let about: AboutAccount = admin.call_as(&about).await.unwrap();
    let classes: Vec<_> = (about.classes.iter())
        .map(|class| (class.class.as_str(), class.level))
        .collect();
    assert_eq!(classes, [("dracolyte", 20), ("knight", 4)]);
    assert_eq!(
        (about.launchers, about.launcher_used_at.is_some()),
        (1, true)
    );
    assert_eq!((about.inviter, about.invited, about.credits), (None, 0, 0));
    harness.stop().await;
}
