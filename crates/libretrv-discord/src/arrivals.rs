//! Tells a channel of everyone who joins the Discord server, with a picture.

use std::sync::Arc;
use std::sync::mpsc::{SyncSender, sync_channel};

use serde_json::Value;
use time::OffsetDateTime;
use tracing::{info, warn};

use crate::config::{ArrivalsConfig, Snowflake};
use crate::discord::{Discord, DiscordError};
use crate::guard::{MEMBERS, made};
use crate::picture::{Arrival, draw};
use crate::text::plain;

/// Arrivals that wait their turn; the others of a crowd are left out.
const WAITING_MAX: usize = 10;

struct Who {
    id: Snowflake,
    username: String,
    shown: String,
    avatar: Option<String>,
}

impl Who {
    /// `None` for a bot.
    fn of(user: &Value) -> Option<Self> {
        if user["bot"] == true {
            return None;
        }
        let text = |name: &str| user[name].as_str().map(str::to_owned);
        let username = text("username")?;
        Some(Self {
            id: user["id"].as_str()?.parse().ok()?,
            shown: text("global_name").unwrap_or_else(|| username.clone()),
            username,
            avatar: text("avatar"),
        })
    }
}

pub struct Arrivals {
    discord: Arc<Discord>,
    config: ArrivalsConfig,
}

/// Where the gateway hands over who joins.
pub struct Door {
    guild: Snowflake,
    waiting: SyncSender<Who>,
}

impl Arrivals {
    #[must_use]
    pub fn new(discord: Arc<Discord>, config: ArrivalsConfig) -> Self {
        Self { discord, config }
    }

    /// Tells of arrivals from now on, on a thread of its own.
    #[must_use]
    pub fn open(self) -> Door {
        let (waiting, came) = sync_channel(WAITING_MAX);
        let guild = self.discord.guild();
        std::thread::spawn(move || {
            for who in came {
                if let Err(error) = self.tell(&who) {
                    warn!(%error, "an arrival was not told");
                }
            }
        });
        Door { guild, waiting }
    }

    /// Tells of `member` as if it joined now.
    pub fn show(&self, member: Snowflake) -> Result<(), DiscordError> {
        let user = self.discord.user(member)?;
        let who = Who::of(&user);
        self.tell(&who.ok_or_else(|| DiscordError::Down("that is no person".to_owned()))?)
    }

    fn tell(&self, who: &Who) -> Result<(), DiscordError> {
        let (server, members) = self.discord.size()?;
        let avatar = self.discord.avatar(who.id, who.avatar.as_deref());
        if let Err(error) = &avatar {
            warn!(%error, "an avatar was not fetched");
        }
        let since = OffsetDateTime::from_unix_timestamp(made(who.id) / 1000).ok();
        let since = since.map(|at| format!("On Discord since {} {}", at.month(), at.year()));
        let picture = draw(&Arrival {
            avatar: avatar.as_deref().ok(),
            names: [&who.shown, &who.username],
            lines: [format!("Member {members}"), since.unwrap_or_default()],
        });
        let text = self.config.text.replace("{server}", &plain(&server));
        let text = text.replace("{user}", &format!("<@{}>", who.id));
        let channel = self.config.channel;
        match picture {
            Ok(png) => self.discord.post_picture(channel, &text, &png)?,
            Err(error) => {
                warn!(error, "a picture was not drawn");
                self.discord.post(channel, &text)?;
            }
        }
        info!(user = %who.id, "told of an arrival");
        Ok(())
    }
}

impl Door {
    #[must_use]
    pub fn intents(&self) -> u64 {
        MEMBERS
    }

    pub fn see(&self, kind: &str, event: &Value) {
        let guild = event["guild_id"].as_str().and_then(|id| id.parse().ok());
        if kind != "GUILD_MEMBER_ADD" || guild != Some(self.guild) {
            return;
        }
        if let Some(who) = Who::of(&event["user"])
            && self.waiting.try_send(who).is_err()
        {
            warn!("too many arrive at once; one was left out");
        }
    }
}
