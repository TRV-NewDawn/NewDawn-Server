//! Tells a channel of everyone who joins the Discord server, with a picture, and the staff of everyone who leaves it.

use std::sync::Arc;
use std::sync::mpsc::{SyncSender, sync_channel};

use image::RgbImage;
use serde_json::Value;
use time::OffsetDateTime;
use tracing::{info, warn};

use crate::config::{ArrivalsConfig, DeparturesConfig, Snowflake};
use crate::discord::{Discord, DiscordError};
use crate::guard::{MEMBERS, called, made};
use crate::picture::{Arrival, draw, ground};
use crate::text::plain;

/// Those who wait to be told of; the others of a crowd are left out.
const ARRIVALS_MAX: usize = 10;
const DEPARTURES_MAX: usize = 200;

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
    ground: RgbImage,
}

/// Where the gateway hands over who joins, or who leaves.
pub struct Door {
    guild: Snowflake,
    kind: &'static str,
    waiting: SyncSender<Who>,
}

impl Arrivals {
    pub fn new(discord: Arc<Discord>, config: ArrivalsConfig) -> Result<Self, String> {
        let own = config.picture.as_ref().map(|path| {
            std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
        });
        let ground = ground(own.transpose()?.as_deref())?;
        Ok(Self {
            discord,
            config,
            ground,
        })
    }

    /// Tells of arrivals from now on, on a thread of its own.
    #[must_use]
    pub fn open(self) -> Door {
        let guild = self.discord.guild();
        Door::new(guild, "GUILD_MEMBER_ADD", ARRIVALS_MAX, move |who| {
            self.tell(who)
        })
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
            ground: &self.ground,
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

/// Tells the staff of departures from now on, on a thread of its own.
#[must_use]
pub fn departures(discord: Arc<Discord>, config: &DeparturesConfig) -> Door {
    let (guild, channel) = (discord.guild(), config.channel);
    Door::new(guild, "GUILD_MEMBER_REMOVE", DEPARTURES_MAX, move |who| {
        let mut said = called(&who.shown, who.id);
        if who.shown != who.username {
            said.push_str(&format!(", {},", plain(&who.username)));
        }
        discord.post(channel, &format!("{said} is no longer in the server."))
    })
}

impl Door {
    fn new(
        guild: Snowflake,
        kind: &'static str,
        most: usize,
        tell: impl Fn(&Who) -> Result<(), DiscordError> + Send + 'static,
    ) -> Self {
        let (waiting, came) = sync_channel(most);
        std::thread::spawn(move || {
            for who in came {
                if let Err(error) = tell(&who) {
                    warn!(%error, kind, "a member was not told of");
                }
            }
        });
        Self {
            guild,
            kind,
            waiting,
        }
    }

    pub(crate) fn is_of_arrivals(&self) -> bool {
        self.kind == "GUILD_MEMBER_ADD"
    }

    #[must_use]
    pub fn intents(&self) -> u64 {
        MEMBERS
    }

    pub fn see(&self, kind: &str, event: &Value) {
        let guild = event["guild_id"].as_str().and_then(|id| id.parse().ok());
        if kind != self.kind || guild != Some(self.guild) {
            return;
        }
        if let Some(who) = Who::of(&event["user"])
            && self.waiting.try_send(who).is_err()
        {
            warn!("too many come or go at once; one was left out");
        }
    }
}
