//! The admin methods of the mail that admins write to players (`crate::mailing`).

use libretrv_admin::mailing::{
    MailPreview, MailPreviewParams, MailSendParams, MailStopParams, MailingInfo, Mailings,
};
use libretrv_admin::{AdminError, Timestamp, to_result};
use libretrv_store::mailings::{Mailing, NEWS_PER_DAY};
use libretrv_store::{Actor, StoreError};
use serde_json::Value;
use time::OffsetDateTime;

use super::admins::row_id;
use super::{Backend, resolve_account};
use crate::mailing::PAUSE;
use crate::post::words_to_one;

fn info(mailing: Mailing) -> MailingInfo {
    MailingInfo {
        id: mailing.id.unsigned_abs(),
        title: mailing.title,
        text: mailing.text,
        at: Timestamp::from_unix_seconds(mailing.created_at.unix_timestamp())
            .unwrap_or_else(Timestamp::now),
        by: mailing.created_by,
        stopped: mailing.stopped,
        waiting: mailing.waiting,
        sent: mailing.sent,
        failed: mailing.failed,
        left: mailing.left,
    }
}

impl Backend {
    /// `mail.preview`.
    pub(super) async fn mail_preview(
        &self,
        params: MailPreviewParams,
    ) -> Result<Value, AdminError> {
        let one = params.account.is_some();
        let receivers = self
            .store(move |store| {
                let Some(account) = &params.account else {
                    return Ok(store.mailings().receivers()?);
                };
                let account = resolve_account(store, account)?;
                Ok(u32::from(store.auth().email(account)?.is_some()))
            })
            .await?;
        let (subject, text) = self.shared.mail_draft(&params.title, &params.text, one);
        to_result(&MailPreview {
            receivers,
            subject,
            text,
        })
    }

    /// `mail.send`.
    pub(super) async fn mail_send(
        &self,
        actor: Actor,
        params: MailSendParams,
    ) -> Result<Value, AdminError> {
        let title = params.title.trim().to_owned();
        let now = OffsetDateTime::now_utc();
        if let Some(account) = params.account {
            let speaks = self.shared.speaks();
            self.store(move |store| {
                let account = resolve_account(store, &account)?;
                let language = speaks.to(store, account)?;
                let content = words_to_one(language, &title, &params.text)
                    .map_err(|error| StoreError::InvalidInput(error.message))?;
                Ok(store
                    .mailings()
                    .write_to(actor, account, &title, &content, now)?)
            })
            .await?;
            self.shared.web_sign_ups.queued.notify_one();
        } else {
            let by = self.author(actor).await?;
            let expected = params.receivers.unwrap_or_default();
            self.store(move |store| {
                let words = (title.as_str(), params.text.trim());
                Ok(store.mailings().start(actor, &by, words, expected, now)?)
            })
            .await?;
            self.shared.web_sign_ups.news.notify_one();
        }
        self.mailings().await
    }

    /// `mail.mailings`.
    pub(super) async fn mailings(&self) -> Result<Value, AdminError> {
        let (receivers, mailings) = self
            .store(|store| {
                let mailings = store.mailings();
                Ok((mailings.receivers()?, mailings.list()?))
            })
            .await?;
        to_result(&Mailings {
            receivers,
            per_day: NEWS_PER_DAY,
            pause_seconds: u32::try_from(PAUSE.as_secs()).unwrap_or(u32::MAX),
            mailings: mailings.into_iter().map(info).collect(),
        })
    }

    /// `mail.stop`.
    pub(super) async fn mail_stop(
        &self,
        actor: Actor,
        params: MailStopParams,
    ) -> Result<Value, AdminError> {
        let now = OffsetDateTime::now_utc();
        self.store(move |store| Ok(store.mailings().stop(actor, row_id(params.id), now)?))
            .await?;
        self.mailings().await
    }
}
