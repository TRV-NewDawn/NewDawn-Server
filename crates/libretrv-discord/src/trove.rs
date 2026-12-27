//! trvd's HTTP API: what anyone may read, the device sign-in, and the feed of the bot's own app.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64ct::{Base64, Encoding};
use serde_json::Value;
use ureq::Agent;
use zeroize::Zeroizing;

use crate::config::{ConfigError, Snowflake, TroveConfig, secret};
use crate::{http, lock};

/// How long a public answer is given again: all of Discord shares the bot's 60 requests a minute.
const FRESH: Duration = Duration::from_secs(60);
const HELD_MAX: usize = 256;

const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TroveError {
    #[error("there is no such thing")]
    Missing,
    #[error("that part of the server's API is off")]
    Off,
    #[error("the server had too many requests")]
    TooMany,
    #[error("the server does not answer")]
    Down,
    /// With the API's word for why.
    #[error("the server refused it: {0}")]
    Refused(String),
}

/// The tokens of a player's sign-in.
pub(crate) struct Tokens {
    pub(crate) access: String,
    pub(crate) refresh: String,
}

struct Server {
    address: String,
    app: String,
    secret: Zeroizing<String>,
}

pub struct Trove {
    agent: Agent,
    /// Without one every request fails and none is made.
    server: Option<Server>,
    held: Mutex<HashMap<String, (Instant, Arc<Value>)>>,
}

/// `text` as a part of an address.
pub(crate) fn encoded(text: &str) -> String {
    use std::fmt::Write as _;
    let mut coded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'~') {
            coded.push(char::from(byte));
        } else {
            let _ = write!(coded, "%{byte:02X}");
        }
    }
    coded
}

fn form(fields: &[(&str, &str)]) -> String {
    let fields = fields
        .iter()
        .map(|(name, value)| format!("{name}={}", encoded(value)));
    fields.collect::<Vec<_>>().join("&")
}

impl Trove {
    pub fn new(config: Option<&TroveConfig>) -> Result<Self, ConfigError> {
        let server = config.map(|config| {
            Ok::<_, ConfigError>(Server {
                address: config.address.trim_end_matches('/').to_owned(),
                app: config.app.clone(),
                secret: secret(&config.secret_file)?,
            })
        });
        Ok(Self {
            agent: http::agent(),
            server: server.transpose()?,
            held: Mutex::default(),
        })
    }

    fn basic(&self) -> Zeroizing<String> {
        let Some(Server { app, secret, .. }) = &self.server else {
            return Zeroizing::default();
        };
        let pair = Zeroizing::new(format!("{}:{}", encoded(app), encoded(secret)));
        Zeroizing::new(format!("Basic {}", Base64::encode_string(pair.as_bytes())))
    }

    fn ask(
        &self,
        method: &str,
        path: &str,
        authorization: Option<&str>,
        body: Option<String>,
    ) -> Result<Value, TroveError> {
        let server = self.server.as_ref().ok_or(TroveError::Off)?;
        let address = format!("{}{path}", server.address);
        let mut headers = vec![("User-Agent", "trv-discord")];
        headers.extend(authorization.map(|value| ("Authorization", value)));
        let body = body.map(|body| ("application/x-www-form-urlencoded", body.into_bytes()));
        let answer = http::send(&self.agent, method, &address, &headers, body);
        let answer = answer.map_err(|_| TroveError::Down)?;
        let word = answer.body["error"].as_str().unwrap_or_default();
        match answer.status {
            200 if !answer.body.is_null() => Ok(answer.body),
            404 if word == "off" => Err(TroveError::Off),
            404 if word == "not_found" => Err(TroveError::Missing),
            429 => Err(TroveError::TooMany),
            400..=499 if !word.is_empty() => Err(TroveError::Refused(word.to_owned())),
            _ => Err(TroveError::Down),
        }
    }

    /// What `/api/v1/` and `path` say, at most a minute old.
    pub(crate) fn public(&self, path: &str) -> Result<Arc<Value>, TroveError> {
        if let Some((at, held)) = lock(&self.held).get(path)
            && at.elapsed() < FRESH
        {
            return Ok(Arc::clone(held));
        }
        let read = Arc::new(self.ask("GET", &format!("/api/v1/{path}"), None, None)?);
        let mut held = lock(&self.held);
        if held.len() >= HELD_MAX {
            held.retain(|_, (at, _)| at.elapsed() < FRESH);
        }
        if held.len() < HELD_MAX {
            held.insert(path.to_owned(), (Instant::now(), Arc::clone(&read)));
        }
        Ok(read)
    }

    /// The events past `after`; without it only where the feed stands.
    pub(crate) fn events(&self, after: Option<i64>) -> Result<Value, TroveError> {
        let after = after.map_or_else(String::new, |after| format!("?after={after}"));
        let path = format!("/api/v1/app/events{after}");
        self.ask("GET", &path, Some(&self.basic()), None)
    }

    /// The player who connected the Discord account `user` on the server's account page.
    pub(crate) fn connected(&self, user: Snowflake) -> Result<Option<i64>, TroveError> {
        let path = format!("/api/v1/app/discord?user={user}");
        match self.ask("GET", &path, Some(&self.basic()), None) {
            Ok(player) => Ok(player["id"].as_i64()),
            Err(TroveError::Missing | TroveError::Off | TroveError::Refused(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Starts a sign-in for `scopes`, which the player goes on with in its browser.
    pub(crate) fn start_sign_in(&self, scopes: &str) -> Result<Value, TroveError> {
        let body = form(&[("scope", scopes)]);
        self.ask(
            "POST",
            "/oauth/device_authorization",
            Some(&self.basic()),
            Some(body),
        )
    }

    fn tokens(&self, fields: &[(&str, &str)]) -> Result<Tokens, TroveError> {
        let answer = self.ask(
            "POST",
            "/oauth/token",
            Some(&self.basic()),
            Some(form(fields)),
        )?;
        let token = |name: &str| answer[name].as_str().map(str::to_owned);
        let tokens = token("access_token").zip(token("refresh_token"));
        let (access, refresh) = tokens.ok_or(TroveError::Down)?;
        Ok(Tokens { access, refresh })
    }

    /// The tokens of a sign-in that its player finished.
    pub(crate) fn finish_sign_in(&self, device: &str) -> Result<Tokens, TroveError> {
        self.tokens(&[("grant_type", DEVICE_GRANT), ("device_code", device)])
    }

    /// New tokens for `refresh`, which works no more.
    pub(crate) fn renew(&self, refresh: &str) -> Result<Tokens, TroveError> {
        self.tokens(&[("grant_type", "refresh_token"), ("refresh_token", refresh)])
    }

    pub(crate) fn revoke(&self, token: &str) -> Result<(), TroveError> {
        let body = form(&[("token", token)]);
        self.ask("POST", "/oauth/revoke", Some(&self.basic()), Some(body))
            .map(|_| ())
    }

    /// What `/api/v1/me` and `path` say of the player that `access` is of.
    pub(crate) fn own(&self, path: &str, access: &str) -> Result<Value, TroveError> {
        let bearer = Zeroizing::new(format!("Bearer {access}"));
        self.ask("GET", &format!("/api/v1/me{path}"), Some(&bearer), None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_stays_one_part_of_an_address() {
        assert_eq!(
            encoded("a/../b?c=1 .é"),
            "a%2F%2E%2E%2Fb%3Fc%3D1%20%2E%C3%A9"
        );
    }
}
