//! The people who use the admin panel in their own name (`admins.*`), and who a signed-in name is.

use libretrv_admin::results::{AdminInfo, AdminsReport};
use libretrv_admin::{
    AdminAddParams, AdminError, AdminParams, AdminSetParams, Person, PersonRole, to_result,
};
use libretrv_store::{Actor, AdminRole, AdminRow};
use serde_json::Value;

use super::{Backend, timestamp};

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

fn admin_info(row: AdminRow) -> AdminInfo {
    AdminInfo {
        id: row.id.unsigned_abs(),
        login: row.login,
        name: row.name,
        role: shown(row.role),
        added_at: timestamp(row.added_at),
    }
}

fn row_id(id: u64) -> i64 {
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
        let rows = self.store(|store| Ok(store.admins().list()?)).await?;
        to_result(&AdminsReport {
            admins: rows.into_iter().map(admin_info).collect(),
        })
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
