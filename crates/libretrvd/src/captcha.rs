//! The human check of the web page (`captcha.set`): Cloudflare Turnstile's widget, whose
//! answer trvd asks Cloudflare about. The player's address is not sent.

use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use ureq::tls::{RootCerts, TlsConfig};
use zeroize::Zeroizing;

/// Where Cloudflare says whether an answer is a human's.
pub(crate) const VERIFY: &str = "https://challenges.cloudflare.com/turnstile/v0/siteverify";

/// What the widget's answer is for: the widget names it, and the answer must.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    SignUp,
    Forgot,
}

impl Action {
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::SignUp => "sign-up",
            Self::Forgot => "forgot",
        }
    }
}

/// Longest answer of the widget.
const TOKEN_MAX: usize = 2048;

const TIMEOUT: Duration = Duration::from_secs(5);

/// The widget's keys.
pub(crate) struct Captcha {
    pub(crate) site_key: String,
    pub(crate) secret: Zeroizing<String>,
}

/// What Cloudflare says of a token.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Verdict {
    success: bool,
    #[serde(rename = "error-codes")]
    errors: Vec<String>,
    hostname: Option<String>,
    action: Option<String>,
}

/// Cloudflare did not answer.
#[derive(Debug, thiserror::Error)]
#[error("Cloudflare does not answer: {0}")]
pub(crate) struct Unreachable(String);

impl Captcha {
    /// Whether `token` is the widget's answer for a human, for `action` on the page at
    /// `host`.
    pub(crate) async fn is_human(
        &self,
        verify: &str,
        token: &str,
        host: Option<&str>,
        action: Action,
    ) -> Result<bool, Unreachable> {
        if token.is_empty() || token.len() > TOKEN_MAX {
            return Ok(false);
        }
        let verdict = ask(verify, &self.secret, token).await?;
        let here = host.is_none_or(|host| verdict.hostname.as_deref() == Some(host));
        Ok(verdict.success && here && verdict.action.as_deref() == Some(action.word()))
    }

    /// Whether Cloudflare knows the secret key: it says so before it looks at the token.
    pub(crate) async fn is_known(&self, verify: &str) -> Result<bool, Unreachable> {
        let verdict = ask(verify, &self.secret, "trvd-asks-about-the-key").await?;
        let secret_refused = |error: &String| error.ends_with("-input-secret");
        Ok(verdict.success || !verdict.errors.iter().any(secret_refused))
    }
}

/// What asks other servers over the web, with the roots browsers have.
pub(crate) fn web_agent() -> ureq::Agent {
    web_agent_within(TIMEOUT)
}

/// [`web_agent`] with `timeout` for a whole answer.
pub(crate) fn web_agent_within(timeout: Duration) -> ureq::Agent {
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::WebPki)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .build();
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .tls_config(tls)
        .build()
        .into()
}

async fn ask(verify: &str, secret: &str, token: &str) -> Result<Verdict, Unreachable> {
    let verify = verify.to_owned();
    let secret = Zeroizing::new(secret.to_owned());
    let token = token.to_owned();
    let asked = tokio::task::spawn_blocking(move || {
        let form = [("secret", secret.as_str()), ("response", &token)];
        let mut answer = web_agent().post(&verify).send_form(form)?;
        answer.body_mut().with_config().limit(65_536).read_to_vec()
    });
    let body = match asked.await {
        Ok(Ok(body)) => body,
        Ok(Err(error)) => return Err(Unreachable(error.to_string())),
        Err(error) => return Err(Unreachable(error.to_string())),
    };
    serde_json::from_slice(&body).map_err(|error| Unreachable(error.to_string()))
}
