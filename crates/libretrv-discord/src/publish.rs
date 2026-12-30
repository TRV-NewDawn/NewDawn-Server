//! Publishes what is written in announcement channels, so that the servers which follow them get it too.

use std::sync::Arc;
use std::time::Duration;

use tracing::{info, warn};

use crate::config::{PublishConfig, Snowflake};
use crate::discord::{Discord, DiscordError};
use crate::state::State;

/// Published already, or brought here from a channel that this one follows.
const NOT_OURS_TO_PUBLISH: u64 = 1 | 1 << 1;

pub struct Publish {
    discord: Arc<Discord>,
    state: Arc<State>,
    config: PublishConfig,
}

impl Publish {
    #[must_use]
    pub fn new(discord: Arc<Discord>, state: Arc<State>, config: PublishConfig) -> Self {
        Self {
            discord,
            state,
            config,
        }
    }

    #[must_use]
    pub fn every(&self) -> Duration {
        Duration::from_secs(self.config.every_seconds)
    }

    /// Looks at each channel once.
    pub fn turn(&self) {
        for &channel in &self.config.channels {
            if let Err(error) = self.look(channel) {
                warn!(%error, %channel, "a channel's messages were not published");
            }
        }
    }

    fn look(&self, channel: Snowflake) -> Result<(), DiscordError> {
        let messages = self.discord.last_messages(channel)?;
        let id = |message: &serde_json::Value| message["id"].as_str()?.parse::<u64>().ok();
        let Some(seen) = self.state.read().published.get(&channel.0).copied() else {
            // What stood there before stays as it is.
            self.keep(channel, messages.iter().filter_map(id).max().unwrap_or(0));
            return Ok(());
        };
        let mut new: Vec<_> = messages
            .iter()
            .filter_map(|message| Some((id(message)?, message)))
            .filter(|(id, _)| *id > seen)
            .collect();
        new.sort_by_key(|(id, _)| *id);
        for (id, message) in new {
            let flags = message["flags"].as_u64().unwrap_or_default();
            // Discord publishes neither its own notices, such as of a pin, nor a message twice.
            if message["type"] == 0 && flags & NOT_OURS_TO_PUBLISH == 0 {
                match self.discord.publish(channel, Snowflake(id)) {
                    Ok(()) => info!(message = id, "published a message"),
                    // One that is gone or cannot be published must not hold up the others.
                    Err(DiscordError::Refused(400 | 404, code)) => {
                        warn!(message = id, code, "a message was not published");
                    }
                    Err(error) => return Err(error),
                }
            }
            self.keep(channel, id);
        }
        Ok(())
    }

    fn keep(&self, channel: Snowflake, seen: u64) {
        let written = self.state.change(|kept| {
            kept.published.insert(channel.0, seen);
        });
        if let Err(error) = written {
            warn!(%error, "how far a channel is published was not written");
        }
    }
}
