//! Closes the posts of forums that the staff gave one of some tags.

use std::sync::Arc;
use std::time::Duration;

use tracing::{info, warn};

use crate::config::{PostsConfig, Snowflake};
use crate::discord::{Discord, DiscordError, snowflakes};
use crate::state::State;

pub struct Posts {
    discord: Arc<Discord>,
    state: Arc<State>,
    config: PostsConfig,
}

impl Posts {
    #[must_use]
    pub fn new(discord: Arc<Discord>, state: Arc<State>, config: PostsConfig) -> Self {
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

    /// Looks at the open posts once.
    pub fn turn(&self) {
        if let Err(error) = self.look() {
            warn!(%error, "the posts were not looked at");
        }
    }

    fn look(&self) -> Result<(), DiscordError> {
        let mut done = self.state.read().posts;
        let before = done.clone();
        for post in self.discord.open_threads()? {
            let Some(id) = post["id"].as_str().and_then(|id| id.parse().ok()) else {
                continue;
            };
            let tags = snowflakes(&post["applied_tags"]);
            if !tags.iter().any(|tag| self.config.close.contains(tag)) {
                done.remove(&id);
            } else if done.insert(id) {
                // One that is open again stays so until it gets the tag anew.
                match self.discord.close_thread(Snowflake(id)) {
                    Ok(()) => info!(post = id, "closed a post"),
                    Err(error) => {
                        warn!(%error, post = id, "a post was not closed");
                        done.remove(&id);
                    }
                }
            }
        }
        if done != before
            && let Err(error) = self.state.change(|kept| kept.posts = done)
        {
            warn!(%error, "the closed posts were not written");
        }
        Ok(())
    }
}
