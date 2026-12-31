//! The bot's configuration, a YAML file. The two secrets are in files of their own, which it names.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Deserializer};
use zeroize::Zeroizing;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {0}: {1}")]
    Read(PathBuf, std::io::Error),
    #[error("the configuration is wrong: {0}")]
    Yaml(#[from] serde_norway::Error),
    #[error("{0}")]
    Wrong(String),
}

/// A Discord id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Snowflake(pub u64);

impl fmt::Display for Snowflake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl std::str::FromStr for Snowflake {
    type Err = std::num::ParseIntError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse().map(Self)
    }
}

impl<'de> Deserialize<'de> for Snowflake {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Number(u64),
            Text(String),
        }
        match Written::deserialize(from)? {
            Written::Number(id) => Ok(Self(id)),
            Written::Text(id) => id.parse().map_err(serde::de::Error::custom),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub discord: DiscordConfig,
    /// The game server; absent, the bot asks none and has no part that needs one.
    pub trove: Option<TroveConfig>,
    /// The file where the bot keeps its links and where it stands in the feed.
    pub state: PathBuf,
    /// What the staff is told; absent, nothing.
    pub alerts: Option<AlertsConfig>,
    #[serde(default)]
    pub roles: RolesConfig,
    /// What keeps spammers and raids out; absent, nothing.
    pub guard: Option<GuardConfig>,
    /// Where new members are told of; absent, nowhere.
    pub arrivals: Option<ArrivalsConfig>,
    /// Where the staff is told of who leaves; absent, nowhere.
    pub departures: Option<DeparturesConfig>,
    /// The staff's commands; absent, there are none.
    pub moderation: Option<ModerationConfig>,
    /// Private threads with the staff; absent, there are none.
    pub tickets: Option<TicketsConfig>,
    /// Forum posts that are closed for their tag; absent, none.
    pub posts: Option<PostsConfig>,
    /// Announcement channels whose messages are published; absent, none.
    pub publish: Option<PublishConfig>,
    /// A role that everyone gets; absent, none.
    pub members: Option<MembersConfig>,
    /// A role for those who wrote enough posts with a tag; absent, none.
    pub reporters: Option<ReportersConfig>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportersConfig {
    pub role: Snowflake,
    pub forum: Snowflake,
    /// A post with any of these tags counts once.
    pub tags: Vec<Snowflake>,
    /// How many posts it takes.
    pub posts: u32,
    /// How often the bot counts.
    #[serde(default = "five_minutes")]
    pub every_seconds: u64,
    /// Where those with the most posts are shown; absent, nowhere.
    pub board: Option<BoardConfig>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardConfig {
    /// A channel in which only the bot writes.
    pub channel: Snowflake,
    pub title: String,
    pub text: String,
    #[serde(default)]
    pub color: u32,
    #[serde(default = "ten")]
    pub places: usize,
    /// How many exploits each user reported, counted by hand. They count for the place, not for the role.
    #[serde(default)]
    pub exploits: BTreeMap<Snowflake, u32>,
}

fn ten() -> usize {
    10
}

fn five_minutes() -> u64 {
    300
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MembersConfig {
    pub role: Snowflake,
    /// How often the bot looks.
    #[serde(default = "half_a_minute")]
    pub every_seconds: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishConfig {
    pub channels: Vec<Snowflake>,
    /// How often the bot looks.
    #[serde(default = "half_a_minute")]
    pub every_seconds: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostsConfig {
    /// The ids of the tags that close a post.
    pub close: Vec<Snowflake>,
    /// How often the bot looks.
    #[serde(default = "half_a_minute")]
    pub every_seconds: u64,
}

fn half_a_minute() -> u64 {
    30
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TicketsConfig {
    /// Where the buttons stand and the threads are made.
    pub channel: Snowflake,
    /// The staff's channel, told of each ticket.
    pub alerts: Snowflake,
    /// Roles that a new ticket notifies there.
    #[serde(default)]
    pub ping: Vec<Snowflake>,
    /// What stands above the buttons.
    pub text: String,
    /// The buttons, one for each kind of ticket.
    pub kinds: Vec<String>,
    /// How many one user may have open.
    #[serde(default = "tickets_each")]
    pub each: usize,
}

fn tickets_each() -> usize {
    3
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArrivalsConfig {
    pub channel: Snowflake,
    /// What is written above the picture; `{user}` and `{server}` stand for their names.
    #[serde(default = "arrival_text")]
    pub text: String,
    /// A PNG of 1000 by 320 to draw on, in place of the bot's own.
    pub picture: Option<PathBuf>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeparturesConfig {
    pub channel: Snowflake,
}

fn arrival_text() -> String {
    "{user} joined {server}.".to_owned()
}

/// Each part is on when it is there.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuardConfig {
    /// The staff's channel, told of all that the guard does.
    pub channel: Snowflake,
    /// Roles it never acts against, besides the staff's own.
    #[serde(default)]
    pub spare: Vec<Snowflake>,
    pub honeypot: Option<Honeypot>,
    pub spam: Option<Spam>,
    pub raid: Option<Raid>,
    pub young: Option<Young>,
    pub nuke: Option<Nuke>,
    pub invites: Option<Invites>,
}

/// Invites to other Discord servers.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Invites {
    /// Servers, besides this one, to which anybody may invite.
    #[serde(default)]
    pub allow: Vec<Snowflake>,
}

/// A channel in which nobody has a reason to write.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Honeypot {
    pub channel: Snowflake,
    #[serde(default)]
    pub punish: Punish,
    /// How far back Discord removes the messages of one who is kicked or banned.
    #[serde(default = "a_day")]
    pub delete_hours: u64,
}

fn a_day() -> u64 {
    24
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Punish {
    /// Silent for 28 days, the longest that Discord has.
    #[default]
    Timeout,
    /// Banned and let back at once, which also removes the messages.
    Kick,
    Ban,
}

/// One user who writes in many channels at once.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Spam {
    pub channels: usize,
    pub seconds: u64,
    pub timeout_minutes: u64,
}

impl Default for Spam {
    fn default() -> Self {
        Self {
            channels: 4,
            seconds: 15,
            timeout_minutes: 1440,
        }
    }
}

/// Many who join at once.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Raid {
    pub joins: usize,
    pub seconds: u64,
    /// How long nobody can join, and those who did are kept silent.
    pub pause_minutes: u64,
}

impl Default for Raid {
    fn default() -> Self {
        Self {
            joins: 10,
            seconds: 60,
            pause_minutes: 60,
        }
    }
}

/// Discord accounts made a short while ago.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Young {
    pub days: u64,
}

/// One of the staff who deletes channels and roles or removes members, many in a short time.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Nuke {
    pub actions: u64,
    pub seconds: u64,
}

impl Default for Nuke {
    fn default() -> Self {
        Self {
            actions: 5,
            seconds: 60,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModerationConfig {
    /// The staff's channel, told of every command that did something.
    pub channel: Snowflake,
    pub commands: Vec<String>,
    /// Whether one who is warned or timed out gets a message that says why.
    #[serde(default)]
    pub tell_user: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscordConfig {
    pub application: Snowflake,
    /// The one server the bot works in.
    pub guild: Snowflake,
    pub token_file: PathBuf,
    /// The page that the bot names itself with to Discord, as Discord asks of every bot.
    pub page: String,
    /// The slash commands it answers; all of them when absent.
    #[serde(default = "all_commands")]
    pub commands: Vec<String>,
    /// The parts of the server that `/status` tells of ([`PARTS`]).
    #[serde(default = "all_parts")]
    pub status_parts: Vec<String>,
    /// Users whom the bot never warns, times out, kicks or bans, whoever asks for it.
    #[serde(default)]
    pub protected: Vec<Snowflake>,
    #[serde(default = "discord_api")]
    pub api: String,
    /// Where Discord keeps avatars.
    #[serde(default = "discord_pictures")]
    pub pictures: String,
}

/// What the server looks at in itself, as `/api/v1/status/parts` calls it.
pub const PARTS: [&str; 4] = ["game", "sign_in", "downloads", "mail"];

fn all_parts() -> Vec<String> {
    PARTS.map(str::to_owned).to_vec()
}

fn discord_pictures() -> String {
    "https://cdn.discordapp.com".to_owned()
}

fn discord_api() -> String {
    "https://discord.com/api/v10".to_owned()
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TroveConfig {
    /// Where trvd's web endpoint is for the bot, such as `http://trvd:8791`.
    pub address: String,
    /// The `client_id` of the bot's app.
    pub app: String,
    pub secret_file: PathBuf,
}

/// The kinds of the feed that the bot has words for.
pub const KINDS: [&str; 17] = [
    "sign_up",
    "sign_up_waiting",
    "new_device",
    "disowned",
    "banned",
    "muted",
    "trade_blocked",
    "denied",
    "player_report",
    "cheat_signal",
    "appeal",
    "app_request",
    "rare_drop",
    "contest_won",
    "backup_failed",
    "server_up",
    "server_down",
];

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlertsConfig {
    /// The staff's channel.
    pub channel: Snowflake,
    /// The kinds of events told there ([`KINDS`]).
    pub kinds: Vec<String>,
    #[serde(default = "alert_seconds")]
    pub every_seconds: u64,
}

fn alert_seconds() -> u64 {
    10
}

/// Roles for linked players; without a rule the bot touches no role.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RolesConfig {
    /// A player gets the role of the highest level it has reached.
    pub mastery: Vec<MasteryRole>,
    pub clubs: Vec<ClubRole>,
    /// How often a linked player is looked up again.
    pub every_hours: u64,
}

impl Default for RolesConfig {
    fn default() -> Self {
        Self {
            mastery: Vec::new(),
            clubs: Vec::new(),
            every_hours: 6,
        }
    }
}

impl RolesConfig {
    #[must_use]
    pub fn on(&self) -> bool {
        !self.mastery.is_empty() || !self.clubs.is_empty()
    }

    #[must_use]
    pub fn every(&self) -> Duration {
        Duration::from_secs(self.every_hours * 3600)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MasteryRole {
    /// The mastery level from which a player has it.
    pub level: i64,
    pub role: Snowflake,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClubRole {
    /// The club's number, as `/api/v1/clubs` has it.
    pub club: i64,
    pub role: Snowflake,
}

impl GuardConfig {
    fn check(&self) -> Result<(), String> {
        let within = |name: &str, value: u64, from: u64, to: u64| {
            let fits = (from..=to).contains(&value);
            fits.then_some(())
                .ok_or_else(|| format!("guard.{name} is a number from {from} to {to}"))
        };
        if let Some(honeypot) = &self.honeypot {
            within("honeypot.delete_hours", honeypot.delete_hours, 0, 168)?;
        }
        if let Some(spam) = &self.spam {
            within("spam.channels", spam.channels as u64, 2, 20)?;
            within("spam.seconds", spam.seconds, 1, 300)?;
            within("spam.timeout_minutes", spam.timeout_minutes, 1, 40_320)?;
        }
        if let Some(raid) = &self.raid {
            within("raid.joins", raid.joins as u64, 3, 1000)?;
            within("raid.seconds", raid.seconds, 1, 3600)?;
            within("raid.pause_minutes", raid.pause_minutes, 1, 1440)?;
        }
        if let Some(young) = &self.young {
            within("young.days", young.days, 1, 365)?;
        }
        if let Some(nuke) = &self.nuke {
            within("nuke.actions", nuke.actions, 2, 100)?;
            within("nuke.seconds", nuke.seconds, 5, 3600)?;
        }
        Ok(())
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| ConfigError::Read(path.to_owned(), error))?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let config: Self = serde_norway::from_str(text)?;
        config.check()?;
        Ok(config)
    }

    fn check(&self) -> Result<(), ConfigError> {
        let wrong = |why: String| Err(ConfigError::Wrong(why));
        let api = &self.discord.api;
        if !(api.starts_with("https://") || is_local(api)) {
            return wrong("discord.api must be https://".to_owned());
        }
        let pictures = &self.discord.pictures;
        if !(pictures.starts_with("https://") || is_local(pictures)) {
            return wrong("discord.pictures must be https://".to_owned());
        }
        if let Some(arrivals) = &self.arrivals
            && !(1..=1000).contains(&arrivals.text.chars().count())
        {
            return wrong("arrivals.text has from 1 to 1000 characters".to_owned());
        }
        if !self.discord.page.starts_with("https://") {
            return wrong("discord.page must be https://".to_owned());
        }
        let known = |name: &&String| crate::commands::NAMES.contains(&name.as_str());
        if let Some(name) = self.discord.commands.iter().find(|name| !known(name)) {
            return wrong(format!(
                "discord.commands: {name} is no command; they are {}",
                crate::commands::NAMES.join(", ")
            ));
        }
        let parts = &self.discord.status_parts;
        if let Some(part) = parts.iter().find(|part| !PARTS.contains(&part.as_str())) {
            return wrong(format!(
                "discord.status_parts: {part} is no part; they are {}",
                PARTS.join(", ")
            ));
        }
        let Some(trove) = &self.trove else {
            let needs = |part: &str| wrong(format!("{part} needs trove, the game server"));
            if self.alerts.is_some() {
                return needs("alerts");
            }
            if self.roles.on() {
                return needs("roles");
            }
            if let Some(name) = self.discord.commands.first() {
                return needs(&format!("discord.commands: {name}"));
            }
            return self.check_rest();
        };
        let address = &trove.address;
        if !(address.starts_with("http://") || address.starts_with("https://")) {
            return wrong("trove.address must be http:// or https://".to_owned());
        }
        if let Some(alerts) = &self.alerts {
            if let Some(kind) = alerts
                .kinds
                .iter()
                .find(|kind| !KINDS.contains(&kind.as_str()))
            {
                return wrong(format!(
                    "alerts.kinds: {kind} is no kind; they are {}",
                    KINDS.join(", ")
                ));
            }
            if !(5..=3600).contains(&alerts.every_seconds) {
                return wrong("alerts.every_seconds is a number from 5 to 3600".to_owned());
            }
        }
        self.check_rest()
    }

    /// Checks the parts that need no game server.
    fn check_rest(&self) -> Result<(), ConfigError> {
        let wrong = |why: String| Err(ConfigError::Wrong(why));
        if let Some(guard) = &self.guard {
            guard.check().map_err(ConfigError::Wrong)?;
        }
        if let Some(moderation) = &self.moderation {
            let known = crate::moderation::NAMES;
            if let Some(name) = moderation
                .commands
                .iter()
                .find(|name| !known.contains(&name.as_str()))
            {
                return wrong(format!(
                    "moderation.commands: {name} is no command; they are {}",
                    known.join(", ")
                ));
            }
            let raid = self
                .guard
                .as_ref()
                .is_some_and(|guard| guard.raid.is_some());
            if !raid && moderation.commands.iter().any(|name| name == "raid") {
                return wrong("moderation.commands: raid needs guard.raid".to_owned());
            }
        }
        if let Some(tickets) = &self.tickets {
            let within = |text: &str, most: usize| (1..=most).contains(&text.chars().count());
            if !within(&tickets.text, 1900) {
                return wrong("tickets.text has from 1 to 1900 characters".to_owned());
            }
            let fits = tickets.kinds.iter().all(|kind| within(kind, 40));
            if !(1..=5).contains(&tickets.kinds.len()) || !fits {
                return wrong(
                    "tickets.kinds has from 1 to 5 names of up to 40 characters".to_owned(),
                );
            }
            if !(1..=20).contains(&tickets.each) {
                return wrong("tickets.each is a number from 1 to 20".to_owned());
            }
        }
        if let Some(posts) = &self.posts {
            if posts.close.is_empty() {
                return wrong("posts.close names no tag".to_owned());
            }
            if !(10..=3600).contains(&posts.every_seconds) {
                return wrong("posts.every_seconds is a number from 10 to 3600".to_owned());
            }
        }
        if let Some(publish) = &self.publish {
            if publish.channels.is_empty() {
                return wrong("publish.channels names no channel".to_owned());
            }
            if !(10..=3600).contains(&publish.every_seconds) {
                return wrong("publish.every_seconds is a number from 10 to 3600".to_owned());
            }
        }
        if let Some(members) = &self.members
            && !(10..=3600).contains(&members.every_seconds)
        {
            return wrong("members.every_seconds is a number from 10 to 3600".to_owned());
        }
        if let Some(reporters) = &self.reporters {
            if reporters.tags.is_empty() || reporters.posts == 0 {
                return wrong("reporters needs tags, and posts of 1 or more".to_owned());
            }
            if !(60..=86400).contains(&reporters.every_seconds) {
                return wrong("reporters.every_seconds is a number from 60 to 86400".to_owned());
            }
            if let Some(board) = &reporters.board
                && !(1..=25).contains(&board.places)
            {
                return wrong("reporters.board.places is a number from 1 to 25".to_owned());
            }
            if let Some(board) = &reporters.board
                && board.exploits.values().any(|count| *count == 0)
            {
                return wrong("reporters.board.exploits are numbers of 1 or more".to_owned());
            }
        }
        // A sign-in that is not renewed for 30 days ends.
        if !(1..=168).contains(&self.roles.every_hours) {
            return wrong("roles.every_hours is a number from 1 to 168".to_owned());
        }
        Ok(())
    }
}

fn all_commands() -> Vec<String> {
    crate::commands::NAMES.map(str::to_owned).to_vec()
}

/// Whether `address` is plain HTTP on this machine, as a stand-in of Discord's is in a test.
pub(crate) fn is_local(address: &str) -> bool {
    let rest = address
        .strip_prefix("http://")
        .or_else(|| address.strip_prefix("ws://"));
    rest.is_some_and(|rest| rest.starts_with("127.0.0.1:"))
}

/// The secret in the file `path`.
pub(crate) fn secret(path: &Path) -> Result<Zeroizing<String>, ConfigError> {
    let text = std::fs::read_to_string(path).map(Zeroizing::new);
    let text = text.map_err(|error| ConfigError::Read(path.to_owned(), error))?;
    let secret = text.trim();
    if secret.is_empty() || !secret.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(ConfigError::Wrong(format!(
            "{} has no secret on one line",
            path.display()
        )));
    }
    Ok(Zeroizing::new(secret.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../../../deploy/discord-bot/bot.example.yaml");

    #[test]
    fn the_example_is_right_and_has_roles_off() {
        let config = Config::parse(EXAMPLE).unwrap();
        assert!(!config.roles.on());
        assert_eq!(config.discord.api, discord_api());
        assert!(config.alerts.is_some());
    }

    #[test]
    fn without_a_game_server_what_needs_one_is_refused() {
        let start = EXAMPLE.find("\ntrove:").unwrap();
        let end = EXAMPLE.find("\n# Where the bot keeps").unwrap();
        let none = format!("{}{}", &EXAMPLE[..start], &EXAMPLE[end..]);
        let why = |text: &str| Config::parse(text).unwrap_err().to_string();
        assert!(why(&none).contains("alerts needs trove"));
        let mut value: serde_json::Value = serde_norway::from_str(&none).unwrap();
        value.as_object_mut().unwrap().remove("alerts");
        value["roles"] = serde_json::json!({ "mastery": [{ "level": 1, "role": "9" }] });
        assert!(why(&value.to_string()).contains("roles needs trove"));
        value.as_object_mut().unwrap().remove("roles");
        assert!(why(&value.to_string()).contains("player needs trove"));
        value["discord"]["commands"] = serde_json::json!([]);
        assert!(Config::parse(&value.to_string()).unwrap().trove.is_none());
        value["guard"] = serde_json::json!({ "channel": "1", "young": { "days": 0 } });
        assert!(why(&value.to_string()).contains("guard.young.days"));
    }

    #[test]
    fn commands_are_chosen() {
        let few = EXAMPLE.replace(
            "[player, price, event, top, status, link, unlink]",
            "[event]",
        );
        let few = Config::parse(&few).unwrap().discord.commands;
        let told = crate::commands::described(&few);
        assert_eq!(told.as_array().unwrap().len(), 1);
        assert_eq!(told[0]["name"], "event");
        let all = crate::commands::described(&all_commands());
        assert_eq!(all.as_array().unwrap().len(), 7);
    }

    #[test]
    fn the_guard_and_the_staffs_commands_are_off_until_written() {
        let config = Config::parse(EXAMPLE).unwrap();
        assert!(config.guard.is_none() && config.moderation.is_none());
        let with = |more: &str| Config::parse(&format!("{EXAMPLE}\n{more}\n"));
        let config = with("guard: { channel: \"3\", honeypot: { channel: \"4\" }, raid: {} }");
        let guard = config.unwrap().guard.unwrap();
        assert_eq!(guard.honeypot.unwrap().punish, Punish::Timeout);
        assert!(guard.spam.is_none() && guard.raid.unwrap().joins == 10);
        for wrong in [
            "guard: { channel: \"3\", spam: { channels: 1 } }",
            "guard: { channel: \"3\", honeypot: { channel: \"4\", punish: jail } }",
            "moderation: { channel: \"3\", commands: [warm] }",
            "moderation: { channel: \"3\", commands: [raid] }",
        ] {
            assert!(with(wrong).is_err(), "{wrong}");
        }
        assert!(with("moderation: { channel: \"3\", commands: [warn] }").is_ok());
        let config = Config::parse(EXAMPLE).unwrap();
        assert!(config.arrivals.is_none() && config.departures.is_none());
        assert!(with("departures: { channel: \"3\" }").is_ok());
        assert!(with("arrivals: { channel: \"3\" }").is_ok());
        assert!(with("arrivals: { channel: \"3\", text: \"\" }").is_err());
    }

    #[test]
    fn a_wrong_setting_is_refused() {
        for (from, to) in [
            ("player_report", "password_changed"),
            ("https://trv.example.org", "http://trv.example.org"),
            ("state:", "stat:"),
            ("[player, price,", "[player, prize,"),
            ("[game, sign_in,", "[game, sign_on,"),
        ] {
            assert!(EXAMPLE.contains(from), "{from}");
            assert!(Config::parse(&EXAMPLE.replace(from, to)).is_err(), "{to}");
        }
        assert!(!is_local("http://127.0.0.1.example.org"));
    }
}
