//! Discord's HTTP API, as much of it as the bot uses.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use ureq::Agent;
use zeroize::Zeroizing;

use crate::config::{ConfigError, DiscordConfig, Snowflake, secret};
use crate::{http, lock};

/// Times a request is sent, while Discord says to wait.
const TRIES: usize = 4;
/// The longest wait that a request sits out.
const WAIT_MAX: Duration = Duration::from_secs(60);

/// A message hides the previews of links; only its reader sees an answer that is private.
const NO_PREVIEWS: u64 = 1 << 2;
const PRIVATE: u64 = 1 << 6;

#[derive(Debug, thiserror::Error)]
pub enum DiscordError {
    #[error("Discord refused it with {0}, code {1}")]
    Refused(u16, i64),
    #[error("Discord wants a longer wait")]
    Limited,
    #[error("Discord does not answer: {0}")]
    Down(String),
}

/// The bot's hands in Discord.
pub struct Discord {
    agent: Agent,
    api: String,
    token: Zeroizing<String>,
    named: String,
    application: Snowflake,
    guild: Snowflake,
    /// Until when a route may not be asked.
    waits: Mutex<HashMap<String, Instant>>,
}

/// The one way a message is made: it mentions nobody.
fn message(text: &str) -> Value {
    json!({
        "content": text,
        "flags": NO_PREVIEWS,
        "allowed_mentions": { "parse": [] },
    })
}

/// What shares a limit: the method and the channel, server or application asked about. An interaction's own address
/// is asked twice and never again.
fn route(method: &str, path: &str) -> Option<String> {
    let mut parts = path.split('/').skip(1);
    let (of, id) = (parts.next()?, parts.next()?);
    let shared = matches!(of, "channels" | "guilds" | "applications");
    shared.then(|| format!("{method} {of}/{id}"))
}

impl Discord {
    pub fn new(config: &DiscordConfig) -> Result<Self, ConfigError> {
        Ok(Self {
            agent: http::agent(),
            api: config.api.trim_end_matches('/').to_owned(),
            token: secret(&config.token_file)?,
            named: format!(
                "DiscordBot ({}, {})",
                config.page,
                env!("CARGO_PKG_VERSION")
            ),
            application: config.application,
            guild: config.guild,
            waits: Mutex::default(),
        })
    }

    pub(crate) fn token(&self) -> &str {
        &self.token
    }

    #[must_use]
    pub fn guild(&self) -> Snowflake {
        self.guild
    }

    pub(crate) fn api(&self) -> &str {
        &self.api
    }

    fn ask(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, DiscordError> {
        // An interaction's address holds its own key.
        let own = path.starts_with("/interactions/") || path.starts_with("/webhooks/");
        let token = Zeroizing::new(format!("Bot {}", *self.token));
        let mut headers = vec![("User-Agent", self.named.as_str())];
        if !own {
            headers.push(("Authorization", token.as_str()));
        }
        let address = format!("{}{path}", self.api);
        let route = route(method, path);
        for _ in 0..TRIES {
            self.wait(route.as_deref())?;
            let body = body.map(|body| ("application/json", body.to_string()));
            let answer = http::send(&self.agent, method, &address, &headers, body)
                .map_err(DiscordError::Down)?;
            let used_up = answer.header("x-ratelimit-remaining") == Some("0");
            if used_up && let Some(after) = answer.seconds("x-ratelimit-reset-after") {
                self.hold(route.clone(), after);
            }
            match answer.status {
                200..=299 => return Ok(answer.body),
                429 => {
                    let after = answer.body["retry_after"].as_f64();
                    let after = after.and_then(|after| Duration::try_from_secs_f64(after).ok());
                    let after = after.or_else(|| answer.seconds("retry-after"));
                    let after = after.unwrap_or(WAIT_MAX);
                    if answer.body["global"].as_bool() == Some(true) {
                        self.hold(Some(String::new()), after);
                    } else if route.is_some() {
                        self.hold(route.clone(), after);
                    } else if after <= WAIT_MAX {
                        std::thread::sleep(after);
                    } else {
                        return Err(DiscordError::Limited);
                    }
                }
                500.. => return Err(DiscordError::Down(format!("status {}", answer.status))),
                status => {
                    let code = answer.body["code"].as_i64().unwrap_or_default();
                    return Err(DiscordError::Refused(status, code));
                }
            }
        }
        Err(DiscordError::Limited)
    }

    fn hold(&self, route: Option<String>, after: Duration) {
        if let Some(route) = route {
            let until = Instant::now() + after.min(Duration::from_secs(24 * 3600));
            lock(&self.waits).insert(route, until);
        }
    }

    /// Waits until Discord takes requests of `route` again.
    fn wait(&self, route: Option<&str>) -> Result<(), DiscordError> {
        let until = {
            let mut waits = lock(&self.waits);
            let now = Instant::now();
            waits.retain(|_, until| *until > now);
            let of_all = waits.get("").copied();
            of_all.max(route.and_then(|route| waits.get(route).copied()))
        };
        let Some(wait) = until.map(|until| until.saturating_duration_since(Instant::now())) else {
            return Ok(());
        };
        if wait > WAIT_MAX {
            return Err(DiscordError::Limited);
        }
        std::thread::sleep(wait);
        Ok(())
    }

    /// Where the gateway is.
    pub(crate) fn gateway(&self) -> Result<Value, DiscordError> {
        self.ask("GET", "/gateway/bot", None)
    }

    /// Makes `commands` the slash commands of the server, in place of those before.
    pub fn set_commands(&self, commands: &Value) -> Result<(), DiscordError> {
        let path = format!(
            "/applications/{}/guilds/{}/commands",
            self.application, self.guild
        );
        self.ask("PUT", &path, Some(commands)).map(|_| ())
    }

    pub fn post(&self, channel: Snowflake, text: &str) -> Result<(), DiscordError> {
        let path = format!("/channels/{channel}/messages");
        self.ask("POST", &path, Some(&message(text))).map(|_| ())
    }

    /// Tells the one who typed a command that an answer comes, for its eyes only when `private`.
    pub(crate) fn hold_on(&self, id: &str, key: &str, private: bool) -> Result<(), DiscordError> {
        let path = format!("/interactions/{id}/{key}/callback");
        let flags = if private { PRIVATE } else { 0 };
        let body = json!({ "type": 5, "data": { "flags": flags } });
        self.ask("POST", &path, Some(&body)).map(|_| ())
    }

    /// Puts `text` in the place of that.
    pub(crate) fn answer(&self, key: &str, text: &str) -> Result<(), DiscordError> {
        let path = format!("/webhooks/{}/{key}/messages/@original", self.application);
        self.ask("PATCH", &path, Some(&message(text))).map(|_| ())
    }

    /// The roles of `member`; `None` when it is not in the server.
    pub(crate) fn roles_of(
        &self,
        member: Snowflake,
    ) -> Result<Option<Vec<Snowflake>>, DiscordError> {
        let path = format!("/guilds/{}/members/{member}", self.guild);
        match self.ask("GET", &path, None) {
            Ok(member) => {
                let roles = member["roles"].as_array().into_iter().flatten();
                let roles = roles.filter_map(|role| role.as_str()?.parse().ok());
                Ok(Some(roles.collect()))
            }
            Err(DiscordError::Refused(404, _)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn set_role(
        &self,
        member: Snowflake,
        role: Snowflake,
        on: bool,
    ) -> Result<(), DiscordError> {
        let path = format!("/guilds/{}/members/{member}/roles/{role}", self.guild);
        self.ask(if on { "PUT" } else { "DELETE" }, &path, None)
            .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_mentions_nobody() {
        let made = message("@everyone");
        assert_eq!(made["allowed_mentions"], json!({ "parse": [] }));
    }

    #[test]
    fn a_limit_is_of_a_channel_and_never_holds_an_interactions_key() {
        assert_eq!(
            route("POST", "/channels/5/messages").as_deref(),
            Some("POST channels/5")
        );
        assert_eq!(route("POST", "/interactions/5/key/callback"), None);
        assert_eq!(route("GET", "/gateway/bot"), None);
    }
}
