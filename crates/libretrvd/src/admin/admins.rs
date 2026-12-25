//! The people who use the admin panel in their own name (`admins.*`), who a signed-in name is, and
//! the actions that wait for a second one of them (`approvals.*`).

use libretrv_admin::results::{AdminInfo, AdminsReport, ApprovalInfo, ApprovalRun};
use libretrv_admin::{
    AdminAddParams, AdminError, AdminParams, AdminSetParams, AdminsSecondParams, ApprovalParams,
    Person, PersonRole, Request, to_result,
};
use libretrv_store::{Actor, AdminRole, AdminRow, ApprovalRow, Store, StoreError};
use serde_json::Value;
use time::OffsetDateTime;

use super::{Backend, JobError, timestamp};

fn stored(role: PersonRole) -> AdminRole {
    match role {
        PersonRole::Owner => AdminRole::Owner,
        PersonRole::Admin => AdminRole::Admin,
        PersonRole::Moderator => AdminRole::Moderator,
        PersonRole::EventHost => AdminRole::EventHost,
        PersonRole::ReadOnly => AdminRole::ReadOnly,
    }
}

fn shown(role: AdminRole) -> PersonRole {
    match role {
        AdminRole::Owner => PersonRole::Owner,
        AdminRole::Admin => PersonRole::Admin,
        AdminRole::Moderator => PersonRole::Moderator,
        AdminRole::EventHost => PersonRole::EventHost,
        AdminRole::ReadOnly => PersonRole::ReadOnly,
    }
}

/// The role of `actor`; `None` for a user of the host, who may do everything.
pub(super) fn role_of(store: &mut Store, actor: Actor) -> Result<Option<PersonRole>, JobError> {
    let Actor::Person { id, .. } = actor else {
        return Ok(None);
    };
    Ok(Some(shown(store.admins().get(id)?.role)))
}

fn admin_info(row: AdminRow) -> AdminInfo {
    AdminInfo {
        id: row.id.unsigned_abs(),
        login: row.login,
        name: row.name,
        role: shown(row.role),
        added_at: timestamp(row.added_at),
    }
}

fn approval_info(row: ApprovalRow) -> Result<ApprovalInfo, AdminError> {
    Ok(ApprovalInfo {
        id: row.id.unsigned_abs(),
        asked_by: row.asked_by.unsigned_abs(),
        asked_name: row.asked_name,
        method: row.method,
        params: serde_json::from_str(&row.params).map_err(|error| {
            AdminError::internal(format!("a kept action could not be read: {error}"))
        })?,
        asked_at: timestamp(row.asked_at),
        ends_at: timestamp(row.ends_at),
    })
}

pub(super) fn row_id(id: u64) -> i64 {
    i64::try_from(id).unwrap_or(i64::MAX)
}

impl Backend {
    /// The admin the panel's proxy signed in as `login`. Looked up for every request, so that a
    /// role taken away is gone at once.
    pub(super) async fn signed_in(&self, login: String) -> Result<Person, AdminError> {
        let asked = login.clone();
        let found = self
            .store(move |store| Ok(store.admins().signed_in_as(&asked)?))
            .await?;
        let row = found.ok_or_else(|| {
            AdminError::forbidden(format!(
                "{login:?} is signed in, and is not an admin here; an owner adds them, or the host \
                 does with trvctl admin add"
            ))
        })?;
        Ok(Person {
            id: row.id.unsigned_abs(),
            name: row.name,
            role: shown(row.role),
        })
    }

    /// `admins.list`.
    pub(super) async fn admins_list(&self) -> Result<Value, AdminError> {
        let (rows, second) = self
            .store(|store| Ok((store.admins().list()?, store.admins().second_asked()?)))
            .await?;
        to_result(&AdminsReport {
            admins: rows.into_iter().map(admin_info).collect(),
            second,
        })
    }

    /// `admins.second`.
    pub(super) async fn admins_second(
        &self,
        actor: Actor,
        params: AdminsSecondParams,
    ) -> Result<Value, AdminError> {
        self.store(move |store| Ok(store.admins().ask_second(actor, params.on)?))
            .await?;
        self.admins_list().await
    }

    /// Keeps `request` of admin `asker` until a second one agrees; the answer that says so.
    pub(super) async fn ask_second(
        &self,
        actor: Actor,
        asker: i64,
        request: &Request,
    ) -> Result<AdminError, AdminError> {
        let method = request.method();
        let params = to_result(request)?["params"].take();
        // A name can move to someone else before the second admin agrees.
        if ["account", "world"]
            .iter()
            .any(|name| params[name].is_string())
        {
            return Err(AdminError::invalid_params(
                "this waits for a second admin, so it needs an id, not a name",
            ));
        }
        self.store(move |store| {
            Ok((store.admins()).ask(actor, asker, method, &params.to_string())?)
        })
        .await?;
        Ok(AdminError::new(
            AdminError::WAITING,
            "another admin has to agree first; this waits for them for 24 hours",
        ))
    }

    /// `approvals.list`.
    pub(super) async fn approvals(&self) -> Result<Value, AdminError> {
        let now = OffsetDateTime::now_utc();
        let rows = self
            .store(move |store| Ok(store.admins().waiting(now)?))
            .await?;
        let infos = rows.into_iter().map(approval_info);
        to_result(&infos.collect::<Result<Vec<_>, _>>()?)
    }

    /// `approvals.agree`: runs the action as who asked for it, whose role has to allow it still.
    /// Refused by the game's rules, it waits again.
    pub(super) async fn approval_agreed(
        &self,
        actor: Actor,
        params: ApprovalParams,
    ) -> Result<Value, AdminError> {
        let Actor::Person {
            id: decider,
            uid,
            pid,
        } = actor
        else {
            return Err(AdminError::forbidden(
                "only an admin with a name can agree; on the host, trvctl runs the action itself",
            ));
        };
        let id = row_id(params.id);
        let now = OffsetDateTime::now_utc();
        let (row, asker) = self
            .store(move |store| {
                let mut admins = store.admins();
                let waiting = admins.waiting(now)?.into_iter().find(|row| row.id == id);
                let waiting = waiting.ok_or(StoreError::ApprovalNotFound(id))?;
                let asker = admins.get(waiting.asked_by)?;
                if !shown(asker.role).allows(&waiting.method) {
                    let why = "who asked for this may no longer do it";
                    return Err(StoreError::AdminRefused(why).into());
                }
                Ok((admins.agree(actor, decider, id)?, asker.id))
            })
            .await?;
        let approval = approval_info(row)?;
        let request = Request::from_method_params(&approval.method, Some(approval.params.clone()))?;
        request.validate()?;
        let asker = Actor::Person {
            id: asker,
            uid,
            pid,
        };
        match self.dispatch(asker, request).await {
            Ok(result) => to_result(&ApprovalRun { approval, result }),
            Err(error) => {
                self.store(move |store| Ok(store.admins().wait_again(id)?))
                    .await?;
                Err(error)
            }
        }
    }

    /// `approvals.refuse`.
    pub(super) async fn approval_refused(
        &self,
        actor: Actor,
        params: ApprovalParams,
    ) -> Result<Value, AdminError> {
        let decider = match actor {
            Actor::Person { id, .. } => Some(id),
            Actor::Admin { .. } | Actor::Server { .. } => None,
        };
        let row = self
            .store(move |store| Ok((store.admins()).refuse(actor, decider, row_id(params.id))?))
            .await?;
        to_result(&approval_info(row)?)
    }

    /// `admins.add`.
    pub(super) async fn admins_add(
        &self,
        actor: Actor,
        params: AdminAddParams,
    ) -> Result<Value, AdminError> {
        let AdminAddParams { login, name, role } = params;
        let row = self
            .store(move |store| Ok(store.admins().add(actor, &login, &name, stored(role))?))
            .await?;
        to_result(&admin_info(row))
    }

    /// `admins.set`.
    pub(super) async fn admins_set(
        &self,
        actor: Actor,
        params: AdminSetParams,
    ) -> Result<Value, AdminError> {
        let AdminSetParams { id, name, role } = params;
        let role = role.map(stored);
        let row = self
            .store(move |store| {
                Ok((store.admins()).set(actor, row_id(id), name.as_deref(), role)?)
            })
            .await?;
        to_result(&admin_info(row))
    }

    /// `admins.remove`.
    pub(super) async fn admins_remove(
        &self,
        actor: Actor,
        params: AdminParams,
    ) -> Result<Value, AdminError> {
        let row = self
            .store(move |store| Ok(store.admins().remove(actor, row_id(params.id))?))
            .await?;
        to_result(&admin_info(row))
    }
}
