//! JSON over HTTP, for Discord and for trvd.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use ureq::http::{Request, Response};
use ureq::tls::{RootCerts, TlsConfig};
use ureq::{Agent, Body};

const TIMEOUT: Duration = Duration::from_secs(10);
const ANSWER_MAX: u64 = 4 * 1024 * 1024;

pub(crate) struct Answer {
    pub(crate) status: u16,
    /// Null when it is no JSON.
    pub(crate) body: Value,
    headers: ureq::http::HeaderMap,
}

impl Answer {
    /// The header `name`, a number of seconds.
    pub(crate) fn seconds(&self, name: &str) -> Option<Duration> {
        let value = self.headers.get(name)?.to_str().ok()?;
        Duration::try_from_secs_f64(value.parse().ok()?).ok()
    }

    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }
}

pub(crate) fn agent() -> Agent {
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::WebPki)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .build();
    Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        .max_redirects(0)
        .tls_config(tls)
        .build()
        .into()
}

/// Sends a request with the body `body`, of the type it names.
pub(crate) fn send(
    agent: &Agent,
    method: &str,
    address: &str,
    headers: &[(&str, &str)],
    body: Option<(&str, Vec<u8>)>,
) -> Result<Answer, String> {
    let mut request = Request::builder().method(method).uri(address);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let answered = match body {
        Some((kind, body)) => {
            let request = request.header("Content-Type", kind).body(body);
            agent.run(request.map_err(|error| error.to_string())?)
        }
        None => agent.run(request.body(()).map_err(|error| error.to_string())?),
    };
    read(answered.map_err(|error| error.to_string())?)
}

/// The bytes at `address`, at most `most`.
pub(crate) fn fetch(agent: &Agent, address: &str, most: u64) -> Result<Vec<u8>, String> {
    let mut answer = agent
        .get(address)
        .call()
        .map_err(|error| error.to_string())?;
    if !answer.status().is_success() {
        return Err(format!("status {}", answer.status().as_u16()));
    }
    let bytes = answer.body_mut().with_config().limit(most).read_to_vec();
    bytes.map_err(|error| error.to_string())
}

fn read(answer: Response<Body>) -> Result<Answer, String> {
    let (parts, mut body) = answer.into_parts();
    let bytes = body.with_config().limit(ANSWER_MAX).read_to_vec();
    let bytes = bytes.map_err(|error| error.to_string())?;
    Ok(Answer {
        status: parts.status.as_u16(),
        body: serde_json::from_slice(&bytes).unwrap_or_default(),
        headers: parts.headers,
    })
}
