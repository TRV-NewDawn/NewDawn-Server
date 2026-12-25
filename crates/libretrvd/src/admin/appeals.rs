//! `appeals.list` and `appeals.answer` (`libretrv_store::appeals`).

use libretrv_admin::appeals::{
    AppealAnswerParams, AppealAnswered, AppealInfo, AppealReply, AppealsListParams,
};
use libretrv_admin::{AdminError, to_result};
use libretrv_store::{Actor, AppealRow, SanctionRow, Store};
use serde_json::Value;
use time::OffsetDateTime;

use super::moderation::{label_of, sanction_info};
use super::{Backend, JobError, timestamp};

fn appeal_info(
    store: &mut Store,
    row: AppealRow,
    ban: &SanctionRow,
) -> Result<AppealInfo, JobError> {
    Ok(AppealInfo {
        id: u64::try_from(row.id).unwrap_or(0),
        account: label_of(store, row.account)?,
        ban: sanction_info(store, ban, OffsetDateTime::now_utc())?,
        text: row.text,
        created_at: timestamp(row.created_at),
        reply: row.answer.map(|answer| AppealReply {
            text: answer.text,
            at: timestamp(answer.at),
            by: answer.by,
            lifted: answer.lifted,
        }),
    })
}

impl Backend {
    /// `appeals.list`.
    pub(super) async fn appeals(&self, params: AppealsListParams) -> Result<Value, AdminError> {
        let list = self
            .store(move |store| {
                let rows = store.appeals().list(params.all)?;
                rows.into_iter()
                    .map(|(row, ban)| appeal_info(store, row, &ban))
                    .collect::<Result<Vec<_>, _>>()
            })
            .await?;
        to_result(&list)
    }

    /// `appeals.answer`.
    pub(super) async fn answer_appeal(
        &self,
        actor: Actor,
        params: AppealAnswerParams,
    ) -> Result<Value, AdminError> {
        let id = i64::try_from(params.id).unwrap_or(i64::MAX);
        let by = self.author(actor).await?;
        let (account, appeal) = self
            .store(move |store| {
                let (row, ban) =
                    store
                        .appeals()
                        .answer(actor, &by, id, &params.text, params.lift)?;
                Ok((row.account, appeal_info(store, row, &ban)?))
            })
            .await?;
        let mailed = match &appeal.reply {
            Some(reply) => {
                let (text, lifted) = (reply.text.clone(), reply.lifted);
                self.shared.mail_appeal_reply(account, &text, lifted).await
            }
            None => false,
        };
        to_result(&AppealAnswered { appeal, mailed })
    }
}
