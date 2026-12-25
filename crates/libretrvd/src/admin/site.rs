//! The admin methods that set up the web page's sign-up (`crate::web::setup`): the mail server and
//! its proof, the human check's keys, and the address an account proved.

use std::sync::Arc;

use libretrv_admin::results::AccountEmail;
use libretrv_admin::{
    AccountParams, AdminError, CaptchaSetParams, MailConfirmParams, MailSecurity, MailSetParams,
    MailTestParams, to_result,
};
use libretrv_store::auth::is_email;
use libretrv_store::{Actor, SiteSecret, SiteSetting};
use serde_json::Value;
use tokio::time::Instant;
use tracing::info;
use zeroize::Zeroizing;

use super::{Backend, admin_account, audit};
use crate::captcha::Captcha;
use crate::mail::{Mail, Mailer, Relay};
use crate::web::proofs::Typed;

impl Backend {
    /// `mail.set`.
    pub(super) async fn mail_set(
        &self,
        actor: Actor,
        params: MailSetParams,
    ) -> Result<Value, AdminError> {
        let ups = &self.shared.web_sign_ups;
        let kept = ups.setup();
        let mailer = match params.host {
            None => None,
            Some(host) => {
                let from = params.from.map(String::from).unwrap_or_default();
                if !is_email(&from) {
                    let why = "the from address is not an email address";
                    return Err(AdminError::invalid_params(why));
                }
                let security = params.security.unwrap_or_default();
                let port = params.port.unwrap_or(match security {
                    MailSecurity::Tls => 465,
                    MailSecurity::Starttls | MailSecurity::None => 587,
                });
                let relay = Relay {
                    host: host.into(),
                    port,
                    security,
                    username: params.username.map(String::from),
                    from,
                };
                let typed = params.password.map(|typed| Zeroizing::new(typed.into()));
                if typed.is_none() && (kept.mailer.as_ref()).is_some_and(|kept| kept.relay == relay)
                {
                    return to_result(&self.status_of_auth().await?);
                }
                // The password kept goes to no other server, nor in the open.
                let same = kept.mailer.filter(|kept| {
                    kept.relay.host == relay.host && kept.relay.username == relay.username
                });
                let password = typed.or_else(|| same.and_then(|kept| kept.password.clone()));
                if relay.username.is_some() && password.is_none() {
                    let why = "the mail server's password is needed";
                    return Err(AdminError::invalid_params(why));
                }
                Some(Mailer { relay, password })
            }
        };
        let relay = mailer.as_ref().map(|mailer| to_result(&mailer.relay));
        let relay = relay.transpose()?.map(|relay| relay.to_string());
        let password = mailer.as_ref().and_then(|mailer| mailer.password.clone());
        self.store(move |store| {
            let settings = [
                (SiteSetting::MailServer, relay.as_deref()),
                (SiteSetting::MailProven, None),
            ];
            let password = password.as_ref().map(|password| password.as_str());
            let secrets = [(SiteSecret::MailPassword, password)];
            Ok(store.moderation().set_site(actor, &settings, &secrets)?)
        })
        .await?;
        info!(set = mailer.is_some(), "an admin changed the mail server");
        ups.tests.end(&());
        ups.set_setup(|setup| {
            setup.mailer = mailer.map(Arc::new);
            setup.proven = false;
        });
        to_result(&self.status_of_auth().await?)
    }

    /// `mail.test`.
    pub(super) async fn mail_test(
        &self,
        actor: Actor,
        params: MailTestParams,
    ) -> Result<Value, AdminError> {
        let to = String::from(params.to);
        if !is_email(&to) {
            let why = "that is not an email address";
            return Err(AdminError::invalid_params(why));
        }
        let tests = &self.shared.web_sign_ups.tests;
        let code = tests
            .start((), (), &to, Instant::now())
            .map_err(|error| AdminError::internal(error.to_string()))?
            .ok_or_else(|| AdminError::internal("the test could not start"))?;
        let mail = Mail {
            to,
            subject: format!("{}: your test code is {code}", self.shared.auth.name),
            text: format!(
                "The mail server works.\n\nType {code} in the admin page to finish. It works for \
                 15 minutes.\n"
            ),
        };
        if let Err(why) = self.shared.send_mail(mail).await {
            tests.end(&());
            return Err(AdminError::invalid_state(why));
        }
        self.store(move |store| Ok(audit(store, actor, "mail.test", "server", "sent")?))
            .await?;
        to_result(&self.status_of_auth().await?)
    }

    /// `mail.confirm`.
    pub(super) async fn mail_confirm(
        &self,
        actor: Actor,
        params: MailConfirmParams,
    ) -> Result<Value, AdminError> {
        let ups = &self.shared.web_sign_ups;
        match ups.tests.typed(&(), params.code.as_str(), Instant::now()) {
            Typed::Right(..) => {}
            Typed::Wrong(0) => {
                let why = "too many wrong codes: send another test mail";
                return Err(AdminError::invalid_state(why));
            }
            Typed::Wrong(_) => {
                let why = "that is not the code in the test mail";
                return Err(AdminError::invalid_params(why));
            }
            Typed::Gone => {
                let why = "no test mail waits for its code: send one";
                return Err(AdminError::invalid_state(why));
            }
        }
        self.store(move |store| {
            let settings = [(SiteSetting::MailProven, Some("1"))];
            Ok(store.moderation().set_site_settings(actor, &settings)?)
        })
        .await?;
        ups.set_setup(|setup| setup.proven = setup.mailer.is_some());
        info!("an admin proved the mail server");
        to_result(&self.status_of_auth().await?)
    }

    /// `captcha.set`.
    pub(super) async fn captcha_set(
        &self,
        actor: Actor,
        params: CaptchaSetParams,
    ) -> Result<Value, AdminError> {
        let ups = &self.shared.web_sign_ups;
        let captcha = match params.site_key.map(String::from) {
            None => None,
            Some(site_key) => {
                let secret = match params.secret {
                    Some(secret) => Zeroizing::new(secret.into()),
                    None => match ups.setup().captcha {
                        Some(kept) if kept.site_key == site_key => kept.secret.clone(),
                        _ => return Err(AdminError::invalid_params("the secret key is needed")),
                    },
                };
                let captcha = Captcha { site_key, secret };
                let known = captcha.is_known(&self.shared.auth.captcha_verify).await;
                if !known.map_err(|error| AdminError::invalid_state(error.to_string()))? {
                    let why = "Cloudflare does not know that secret key";
                    return Err(AdminError::invalid_params(why));
                }
                Some(Arc::new(captcha))
            }
        };
        let kept = captcha.clone();
        self.store(move |store| {
            let (site_key, secret) = kept.as_ref().map_or((None, None), |kept| {
                (Some(kept.site_key.as_str()), Some(kept.secret.as_str()))
            });
            let settings = [(SiteSetting::CaptchaKey, site_key)];
            let secrets = [(SiteSecret::CaptchaSecret, secret)];
            Ok(store.moderation().set_site(actor, &settings, &secrets)?)
        })
        .await?;
        info!(set = captcha.is_some(), "an admin changed the human check");
        ups.set_setup(|setup| setup.captcha = captcha);
        to_result(&self.status_of_auth().await?)
    }

    /// `account.email`.
    pub(super) async fn account_email(&self, params: AccountParams) -> Result<Value, AdminError> {
        let account = self.account_id(params.account).await?;
        let email = self
            .store(move |store| Ok(store.auth().email(account)?))
            .await?;
        to_result(&AccountEmail {
            account: admin_account(account),
            email,
        })
    }
}
