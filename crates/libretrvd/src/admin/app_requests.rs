//! `api.requests`, `api.request_answer` and `api.app_verify` (`libretrv_store::app_requests`).

use libretrv_admin::app_requests::{
    ApiAppVerifyParams, ApiRequestAnswerParams, ApiRequestsParams, AppRequestInfo, AppRequestState,
};
use libretrv_admin::{AdminError, to_result};
use libretrv_store::app_requests::{AppRequest, RequestState};
use libretrv_store::auth::digest;
use libretrv_store::{Actor, Store};
use serde_json::Value;
use tracing::info;

use super::api::{CLIENT, SECRET, no_random, shown};
use super::moderation::label_of;
use super::{Backend, JobError, timestamp};
use crate::web::api::made;

fn request_info(store: &mut Store, row: AppRequest) -> Result<AppRequestInfo, JobError> {
    Ok(AppRequestInfo {
        id: u64::try_from(row.id).unwrap_or(0),
        account: label_of(store, row.account)?,
        name: row.name,
        about: row.about,
        homepage: row.homepage,
        redirects: row.redirects,
        scopes: row.scopes,
        public: row.public,
        created_at: timestamp(row.created_at),
        state: match row.state {
            RequestState::Open => AppRequestState::Open,
            RequestState::Approved => AppRequestState::Approved,
            RequestState::Refused => AppRequestState::Refused,
        },
        reply: row.reply,
        answered_at: row.answered_at.map(timestamp),
        answered_by: row.answered_by,
        app: row.app,
    })
}

impl Backend {
    /// `api.requests`.
    pub(super) async fn app_requests(
        &self,
        params: ApiRequestsParams,
    ) -> Result<Value, AdminError> {
        let list = self
            .store(move |store| {
                let rows = store.app_requests().list(params.all)?;
                rows.into_iter()
                    .map(|row| request_info(store, row))
                    .collect::<Result<Vec<_>, _>>()
            })
            .await?;
        to_result(&list)
    }

    /// `api.request_answer`. The secret an app gets here nobody sees: its player makes one on the website.
    pub(super) async fn answer_app_request(
        &self,
        actor: Actor,
        params: ApiRequestAnswerParams,
    ) -> Result<Value, AdminError> {
        let mut random = [0u8; 12];
        crate::token::fill_random(&mut random).map_err(no_random)?;
        let client_id = format!("{CLIENT}{}", hex::encode(random));
        let secret = digest(&made(SECRET).map_err(no_random)?);
        let by = self.author(actor).await?;
        let id = i64::try_from(params.id).unwrap_or(i64::MAX);
        let answered = self
            .store(move |store| {
                let approve = params.approve.then_some((client_id.as_str(), secret));
                let text = params.text.as_deref().map(str::trim);
                let row = store.app_requests().answer(actor, &by, id, text, approve)?;
                request_info(store, row)
            })
            .await?;
        info!(
            request = id,
            approved = params.approve,
            "an admin answered a request for an app"
        );
        to_result(&answered)
    }

    /// `api.app_verify`.
    pub(super) async fn verify_app(
        &self,
        actor: Actor,
        ApiAppVerifyParams { id, verified }: ApiAppVerifyParams,
    ) -> Result<Value, AdminError> {
        let app = self
            .store(move |store| Ok(store.oauth().verify_app(actor, id, verified)?))
            .await?;
        info!(app = id, verified, "an admin marked an app");
        to_result(&shown(app))
    }
}
