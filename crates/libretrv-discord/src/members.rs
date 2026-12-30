//! Gives everyone in the Discord server one role, such as one whose icon stands next to their name.

use std::sync::Arc;
use std::time::Duration;

use tracing::{info, warn};

use crate::config::{MembersConfig, Snowflake};
use crate::discord::{Discord, DiscordError, snowflakes};

pub struct Members {
    discord: Arc<Discord>,
    config: MembersConfig,
}

impl Members {
    #[must_use]
    pub fn new(discord: Arc<Discord>, config: MembersConfig) -> Self {
        Self { discord, config }
    }

    #[must_use]
    pub fn every(&self) -> Duration {
        Duration::from_secs(self.config.every_seconds)
    }

    /// Gives the role to each member without it.
    pub fn turn(&self) {
        if let Err(error) = self.give() {
            warn!(%error, "the members' role was not given to all");
        }
    }

    fn give(&self) -> Result<(), DiscordError> {
        let role = self.config.role;
        for member in self.discord.members()? {
            let user = &member["user"];
            let Some(id) = user["id"].as_str().and_then(|id| id.parse().ok()) else {
                continue;
            };
            let has = snowflakes(&member["roles"]).contains(&role);
            // One who has not accepted the rules yet would get past them with a role.
            let waits = member["pending"] == true;
            if has || waits || user["bot"] == true || self.discord.protects(id) {
                continue;
            }
            match self.discord.set_role(id, role, true) {
                Ok(()) => info!(user = %id, "gave the members' role"),
                // One who just left must not hold up the others.
                Err(DiscordError::Refused(404, _)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}
