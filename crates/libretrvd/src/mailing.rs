//! The mail that admins write to players: to one through the queue of [`crate::post`], and news to all who agreed to
//! it, one mail at a time with a long pause between two, so that the mail server's name stays good.

use std::sync::Arc;
use std::time::Duration;

use libretrv_admin::Feature;
use libretrv_store::mailings::DueNews;
use time::OffsetDateTime;
use tracing::{info, warn};

use crate::mail::Mail;
use crate::post::cause;
use crate::server::Shared;
use crate::texts::{self, Language, t};

/// The pause between two news mails.
pub(crate) const PAUSE: Duration = Duration::from_secs(30);

/// The pause after one that failed.
const PAUSE_FAILED: Duration = Duration::from_secs(600);

/// The page that ends the news, with the key of its mail.
pub(crate) const STOP: &str = "/unsubscribe";

/// The paragraphs of what an admin wrote.
pub(crate) fn paragraphs(text: &str) -> Vec<String> {
    let lines = text.lines().map(str::trim);
    lines
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

impl Shared {
    /// The address that ends the news of who has `key`.
    fn stop_link(&self, key: &str) -> Option<String> {
        let site = self.auth.public_url.as_deref()?;
        Some(format!("{}{STOP}?key={key}", site.trim_end_matches('/')))
    }

    /// The subject and text of a mail that an admin writes, to one player or as news.
    pub(crate) fn mail_draft(&self, title: &str, text: &str, one: bool) -> (String, String) {
        let mail = Mail {
            language: Language::English,
            to: String::new(),
            title: title.trim().to_owned(),
            lines: paragraphs(text),
            code: None,
            link: None,
            unasked: if one {
                t!("mail.to_one")
            } else {
                t!("mail.why_news")
            }
            .to_owned(),
            unsubscribe: if one {
                None
            } else {
                self.stop_link("their-own-key")
            },
        };
        let host = self.auth.public_host.as_deref();
        (
            mail.subject(&self.auth.name),
            mail.text(&self.auth.name, host),
        )
    }

    async fn news_mail(&self, due: &DueNews) -> Result<Mail, String> {
        let language = self.language_of(due.account).await;
        let stop = self.stop_link(&due.stop_key);
        Ok(Mail {
            language,
            to: due.to.clone(),
            title: due.title.clone(),
            lines: paragraphs(&due.text),
            code: None,
            link: None,
            unasked: texts::speak(language, || t!("mail.why_news")).to_owned(),
            unsubscribe: Some(stop.ok_or("auth.public_url is not set")?),
        })
    }

    /// Sends the next news mail; how long to wait for the one after, `None` when none can go now.
    async fn send_news(&self) -> Option<Duration> {
        if !self.feature_on(Feature::PlayerMail) {
            return None;
        }
        let now = OffsetDateTime::now_utc();
        let due = match self
            .store
            .call(move |store| store.mailings().next(now))
            .await
        {
            Ok(Ok(due)) => due?,
            Ok(Err(error)) => {
                warn!(%error, "the next news mail was not read");
                return None;
            }
            Err(_) => return None,
        };
        let sent = match self.news_mail(&due).await {
            Ok(mail) => self.deliver(mail).await,
            Err(why) => Err(why),
        };
        let (mailing, account, went) = (due.mailing, due.account, sent.is_ok());
        let now = OffsetDateTime::now_utc();
        let noted = self
            .store
            .call(move |store| store.mailings().tried(mailing, account, went, now))
            .await;
        if !matches!(noted, Ok(Ok(()))) {
            warn!(
                mailing,
                "what became of a news mail was not noted; no more go for now"
            );
            return Some(PAUSE_FAILED);
        }
        match sent {
            Ok(()) => {
                info!(mailing, %account, "a news mail is sent");
                Some(PAUSE)
            }
            Err(why) => {
                let why = cause(&why);
                warn!(mailing, %account, why, "a news mail was not sent");
                Some(PAUSE_FAILED)
            }
        }
    }
}

/// Sends the news that wait until trvd stops.
pub(crate) fn serve(shared: &Arc<Shared>) {
    let task = Arc::clone(shared);
    shared.tracker.spawn(async move {
        loop {
            let pause = task.send_news().await;
            let told = task.web_sign_ups.news.notified();
            tokio::select! {
                () = task.shutdown.cancelled() => return,
                // A new mailing does not shorten the pause after a mail.
                () = told, if pause.is_none() => {}
                () = tokio::time::sleep(pause.unwrap_or(PAUSE)) => {}
            }
        }
    });
}
