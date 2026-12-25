//! The people of the admin panel end to end: each call is made in the name its proxy signed in,
//! with that person's role, and the audit log shows them.

mod support;

use libretrv_admin::results::{AdminInfo, AuditEntry, RoleInfo, Sanctioned};
use libretrv_admin::{
    AccountId, AccountRef, AdminAddParams, AdminClient, AdminError, AdminParams, AdminSetParams,
    AuditTailParams, BanParams, ClientError, PersonRole, Request,
};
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
