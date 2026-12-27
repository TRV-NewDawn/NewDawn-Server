//! The staff's commands. Whoever types one needs the permission that Discord itself asks for the same thing, and a higher
//! role than the one it is about, so that the bot gives nobody more power than it has.

use std::sync::Arc;

use serde_json::{Value, json};
use tracing::warn;

use crate::config::{ModerationConfig, Snowflake};
use crate::discord::{Discord, DiscordError, may, snowflakes};
use crate::guard::{Guard, TIMEOUT_MAX, called, made, now};
use crate::state::{Closed, State};
use crate::text::{messages, plain, plain_to};

/// Characters of a reason.
const REASON_MAX: usize = 300;

/// Cases of a user in one answer.
const LISTED: usize = 10;

/// Discord removes several messages at once only when they are younger than 14 days; an hour less, for a slow answer.
const REMOVABLE: i64 = 14 * 86_400 - 3600;

const WRITING: u64 = may::WRITE | may::WRITE_IN_THREADS;

/// The commands there are.
pub const NAMES: [&str; 12] = [
    "warn",
    "timeout",
    "untimeout",
    "kick",
    "ban",
    "unban",
    "history",
    "purge",
    "slowmode",
    "lock",
    "unlock",
    "raid",
];

/// The permission that `command` asks for.
fn needs(command: &str) -> u64 {
    match command {
        "kick" => may::KICK,
        "ban" | "unban" => may::BAN,
        "purge" => may::MANAGE_MESSAGES,
        "slowmode" => may::MANAGE_CHANNELS,
        // They change what a channel allows.
        "lock" | "unlock" => may::MANAGE_ROLES,
        "raid" => may::MANAGE_SERVER,
        _ => may::TIME_OUT,
    }
}

/// The commands of `chosen` as Discord is told of them. Discord shows each to those who have its permission.
#[must_use]
pub fn described(chosen: &[String]) -> Vec<Value> {
    let user = |required: bool| json!({ "type": 6, "name": "user", "description": "Who it is about", "required": required });
    let reason = |required: bool| json!({ "type": 3, "name": "reason", "description": "Why, for the staff and the audit log", "required": required, "max_length": REASON_MAX });
    let choices = |of: &[(&str, i64)]| -> Vec<Value> {
        of.iter()
            .map(|(name, value)| json!({ "name": name, "value": value }))
            .collect()
    };
    let lengths = choices(&[
        ("5 minutes", 5),
        ("10 minutes", 10),
        ("1 hour", 60),
        ("6 hours", 360),
        ("1 day", 1440),
        ("1 week", 10_080),
        ("28 days", 40_320),
    ]);
    let back = choices(&[
        ("nothing", 0),
        ("the last hour", 1),
        ("the last day", 24),
        ("the last week", 168),
    ]);
    let about = |name: &str| match name {
        "warn" => ("Warns a member.", vec![user(true), reason(true)]),
        "timeout" => (
            "Keeps a member from writing and speaking for a while.",
            vec![
                user(true),
                json!({ "type": 4, "name": "length", "description": "For how long", "required": true, "choices": lengths }),
                reason(false),
            ],
        ),
        "untimeout" => (
            "Lets a member write and speak again.",
            vec![user(true), reason(false)],
        ),
        "kick" => (
            "Removes a member, who can come back with an invite.",
            vec![user(true), reason(false)],
        ),
        "ban" => (
            "Bans a user.",
            vec![
                user(true),
                reason(false),
                json!({ "type": 4, "name": "remove", "description": "Which of their messages go too; nothing unless you choose", "choices": back }),
            ],
        ),
        "unban" => (
            "Ends a ban.",
            vec![
                json!({ "type": 3, "name": "id", "description": "The user's number", "required": true, "max_length": 20 }),
                reason(false),
            ],
        ),
        "history" => ("Shows what was done about a user before.", vec![user(true)]),
        "purge" => (
            "Removes the last messages of this channel.",
            vec![
                json!({ "type": 4, "name": "count", "description": "How many", "required": true, "min_value": 1, "max_value": 100 }),
                user(false),
            ],
        ),
        "slowmode" => (
            "Sets how long everyone waits between two messages here.",
            vec![
                json!({ "type": 4, "name": "seconds", "description": "0 turns it off", "required": true, "min_value": 0, "max_value": 21600 }),
            ],
        ),
        "lock" => (
            "Lets nobody write in this channel but roles that it names.",
            vec![reason(false)],
        ),
        "unlock" => ("Opens a channel that /lock closed.", vec![]),
        _ => (
            "Stops new members, or ends a raid.",
            vec![
                json!({ "type": 3, "name": "do", "description": "What to do", "required": true, "choices": [
                    { "name": "Let nobody join for a while", "value": "pause" },
                    { "name": "End it: let people join and release those held", "value": "end" },
                    { "name": "Ban everyone held in the last raid", "value": "ban" },
                ] }),
            ],
        ),
    };
    let chosen = NAMES
        .into_iter()
        .filter(|name| chosen.iter().any(|chosen| chosen == name));
    let command = |name: &str| {
        let (about, options) = about(name);
        json!({
            "type": 1,
            "name": name,
            "description": about,
            "options": options,
            "default_member_permissions": needs(name).to_string(),
        })
    };
    chosen.map(command).collect()
}

pub struct Moderation {
    discord: Arc<Discord>,
    state: Arc<State>,
    guard: Option<Arc<Guard>>,
    config: ModerationConfig,
}

/// A command and who typed it.
struct Typed<'a> {
    name: &'a str,
    interaction: &'a Value,
    by: Snowflake,
    /// How staff reads of the one who typed it.
    who: String,
    may: u64,
}

impl Typed<'_> {
    fn option(&self, name: &str) -> &Value {
        let options = self.interaction["data"]["options"].as_array();
        let mut options = options.into_iter().flatten();
        let option = options.find(|option| option["name"] == name);
        option.map_or(&Value::Null, |option| &option["value"])
    }

    fn reason(&self) -> &str {
        let reason = self.option("reason").as_str().map(str::trim);
        reason
            .filter(|reason| !reason.is_empty())
            .unwrap_or("no reason given")
    }

    /// What the audit log says.
    fn why(&self) -> String {
        let name = self.interaction["member"]["user"]["username"].as_str();
        let name = name.unwrap_or("someone");
        format!("{name} ({}): {}", self.by, self.reason())
    }

    fn channel(&self) -> Result<Snowflake, Refusal> {
        let channel = self.interaction["channel_id"].as_str();
        let channel = channel.and_then(|id| id.parse().ok());
        channel
            .ok_or_else(|| Refusal::Said("Discord did not say which channel this is.".to_owned()))
    }

    fn target(&self) -> Result<Target, Refusal> {
        let id = self.option("user").as_str();
        let id: Snowflake = id
            .and_then(|id| id.parse().ok())
            .ok_or_else(|| Refusal::Said("Name a user.".to_owned()))?;
        let resolved = &self.interaction["data"]["resolved"];
        let name = &resolved["users"][id.to_string()]["username"];
        let member = resolved["members"].get(id.to_string());
        Ok(Target {
            id,
            who: called(name.as_str().unwrap_or("someone"), id),
            roles: member.map(|member| snowflakes(&member["roles"])),
        })
    }
}

struct Target {
    id: Snowflake,
    who: String,
    /// `None` for one who is not in the server.
    roles: Option<Vec<Snowflake>>,
}

/// Why nothing was done.
enum Refusal {
    Said(String),
    Discord(DiscordError),
}

impl From<DiscordError> for Refusal {
    fn from(error: DiscordError) -> Self {
        Self::Discord(error)
    }
}

impl Refusal {
    fn text(self) -> String {
        match self {
            Self::Said(text) => text,
            Self::Discord(DiscordError::Refused(403, _)) => {
                "Discord does not let the bot do that: it lacks the permission, or its role is not above theirs."
                    .to_owned()
            }
            Self::Discord(DiscordError::Refused(404, _)) => {
                "Discord does not find that; it may be gone already.".to_owned()
            }
            Self::Discord(error) => format!("It did not work: {error}."),
        }
    }
}

fn refuse<T>(text: &str) -> Result<T, Refusal> {
    Err(Refusal::Said(text.to_owned()))
}

impl Moderation {
    #[must_use]
    pub fn new(
        discord: Arc<Discord>,
        state: Arc<State>,
        guard: Option<Arc<Guard>>,
        config: ModerationConfig,
    ) -> Self {
        Self {
            discord,
            state,
            guard,
            config,
        }
    }

    pub(crate) fn has(&self, command: &str) -> bool {
        self.config.commands.iter().any(|name| name == command)
    }

    /// Does the command `name` that `user` typed; returns the answer, which only that user sees.
    pub(crate) fn run(&self, user: Snowflake, name: &str, interaction: &Value) -> String {
        let member = &interaction["member"];
        let may = member["permissions"].as_str();
        let typed = Typed {
            name,
            interaction,
            by: user,
            who: called(
                member["user"]["username"].as_str().unwrap_or("someone"),
                user,
            ),
            may: may.and_then(|may| may.parse().ok()).unwrap_or_default(),
        };
        if !allowed(typed.may, needs(name)) {
            return "You may not do that.".to_owned();
        }
        let done = match name {
            "warn" | "timeout" | "untimeout" | "kick" | "ban" => self.against(&typed),
            "unban" => self.unban(&typed),
            "history" => typed.target().map(|target| self.history(&target)),
            "purge" => self.purge(&typed),
            "slowmode" => self.slowmode(&typed),
            "lock" => self.close(&typed),
            "unlock" => self.open(&typed),
            "raid" => self.raid(&typed),
            _ => refuse("This command is gone."),
        };
        done.unwrap_or_else(Refusal::text)
    }

    fn log(&self, text: &str) {
        if let Err(error) = self.discord.post(self.config.channel, text) {
            warn!(%error, "the staff was not told of a command");
        }
    }

    /// Does something about a user, whose role must be below that of the one who asks.
    fn against(&self, typed: &Typed) -> Result<String, Refusal> {
        let target = typed.target()?;
        if target.id == typed.by {
            return refuse("That is you.");
        }
        if self.discord.protects(target.id) && typed.name != "untimeout" {
            return refuse("The bot's configuration protects that user.");
        }
        if target.roles.is_none() && typed.name != "ban" {
            return refuse("That user is not in the server.");
        }
        let ranks = self.discord.ranks()?;
        let theirs = ranks.place(target.id, target.roles.as_deref().unwrap_or_default());
        let own = snowflakes(&typed.interaction["member"]["roles"]);
        if ranks.place(typed.by, &own) <= theirs {
            return refuse("Your highest role has to be above theirs.");
        }
        let why = typed.why();
        let what = match typed.name {
            "timeout" => {
                let minutes = typed.option("length").as_i64().filter(|&length| length > 0);
                let Some(minutes) = minutes else {
                    return refuse("Say for how long.");
                };
                let until = now() + minutes.saturating_mul(60).min(TIMEOUT_MAX);
                self.discord.time_out(target.id, Some(until), &why)?;
                format!("timed out until <t:{until}:f>")
            }
            "untimeout" => {
                self.discord.time_out(target.id, None, &why)?;
                "let speak again".to_owned()
            }
            "kick" => {
                self.discord.kick(target.id, &why)?;
                "kicked".to_owned()
            }
            "ban" => {
                let hours = typed.option("remove").as_u64().unwrap_or_default().min(168);
                self.discord.ban(target.id, hours * 3600, &why)?;
                "banned".to_owned()
            }
            _ => "warned".to_owned(),
        };
        if let Some(guard) = &self.guard
            && matches!(typed.name, "kick" | "ban")
        {
            guard.removed_member(typed.by);
        }
        let reason = plain_to(typed.reason(), REASON_MAX);
        self.state
            .record(target.id, typed.who.clone(), &what, typed.reason());
        self.log(&format!(
            "{} was {what} by {}: {reason}",
            target.who, typed.who
        ));
        let mut said = format!("{} was {what}.", target.who);
        if matches!(typed.name, "warn" | "timeout") {
            let text = format!("You were {what} in **{}**: {reason}", plain(&ranks.server));
            if !self.config.tell_user {
                said.push_str(" They were not told why; tell them yourself.");
            } else if let Err(error) = self.discord.tell(target.id, &text) {
                warn!(%error, "a user was not told of a command");
                said.push_str(" They take no messages from the bot, so tell them yourself.");
            }
        }
        Ok(said)
    }

    fn unban(&self, typed: &Typed) -> Result<String, Refusal> {
        let id = typed.option("id").as_str().map(str::trim);
        let Some(id) = id.and_then(|id| id.parse::<Snowflake>().ok()) else {
            return refuse("Give the user's number, such as the staff channel shows it.");
        };
        self.discord.unban(id, &typed.why())?;
        self.state
            .record(id, typed.who.clone(), "unbanned", typed.reason());
        self.log(&format!(
            "The ban of {id} was ended by {}: {}",
            typed.who,
            plain_to(typed.reason(), REASON_MAX)
        ));
        Ok(format!("The ban of {id} is ended."))
    }

    fn history(&self, target: &Target) -> String {
        let cases = self.state.read().cases.remove(&target.id.0);
        let cases = cases.unwrap_or_default();
        let mut lines = vec![format!(
            "{}, on Discord since <t:{}:D>",
            target.who,
            made(target.id) / 1000
        )];
        if cases.is_empty() {
            lines.push("Nothing was done about them with the bot.".to_owned());
        }
        lines.extend(cases.iter().rev().take(LISTED).map(|case| {
            format!(
                "- <t:{}:d> {} by {}: {}",
                case.at,
                case.what,
                case.by,
                plain(&case.reason)
            )
        }));
        if cases.len() > LISTED {
            lines.push(format!("and {} older", cases.len() - LISTED));
        }
        messages(&lines).swap_remove(0)
    }

    fn purge(&self, typed: &Typed) -> Result<String, Refusal> {
        let channel = typed.channel()?;
        let count = typed.option("count").as_u64().unwrap_or_default();
        let count = usize::try_from(count).unwrap_or_default().min(100);
        let of = typed.option("user").as_str();
        let found = self.discord.last_messages(channel)?;
        let oldest = now() - REMOVABLE;
        let removable = found.iter().filter_map(|message| {
            let id: Snowflake = message["id"].as_str()?.parse().ok()?;
            let theirs = of.is_none_or(|of| message["author"]["id"] == *of);
            let author = message["author"]["id"].as_str()?.parse().ok()?;
            let theirs = theirs && !self.discord.protects(author);
            let fits = theirs && message["pinned"] != true && made(id) / 1000 > oldest;
            fits.then_some(id)
        });
        let ids: Vec<Snowflake> = removable.take(count).collect();
        if ids.is_empty() {
            return refuse(
                "There is nothing to remove among the last 100 messages. Pinned ones and those older than 14 days stay.",
            );
        }
        self.discord.remove(channel, &ids, &typed.why())?;
        self.log(&format!(
            "{} removed {} messages in <#{channel}>.",
            typed.who,
            ids.len()
        ));
        Ok(format!("{} messages are removed.", ids.len()))
    }

    fn slowmode(&self, typed: &Typed) -> Result<String, Refusal> {
        let channel = typed.channel()?;
        let seconds = typed.option("seconds").as_u64();
        let Some(seconds) = seconds.filter(|&seconds| seconds <= 21_600) else {
            return refuse("Give a number of seconds up to 21600.");
        };
        self.discord.slow(channel, seconds, &typed.why())?;
        self.log(&format!(
            "{} set the slow mode of <#{channel}> to {seconds} seconds.",
            typed.who
        ));
        Ok(format!("Slow mode is {seconds} seconds."))
    }

    fn close(&self, typed: &Typed) -> Result<String, Refusal> {
        let channel = typed.channel()?;
        let (allow, deny) = self.discord.everyone_in(channel)?;
        if deny & may::WRITE != 0 {
            return refuse("Nobody can write here already.");
        }
        let before = Closed {
            allow: allow & WRITING,
            deny: deny & WRITING,
        };
        let written = self.state.change(|kept| {
            kept.closed.insert(channel.0, before);
        });
        if let Err(error) = written {
            warn!(%error, "a closed channel was not written");
            return refuse("The bot cannot write down how the channel was, so it stays open.");
        }
        let closed = (allow & !WRITING, deny | WRITING);
        self.discord
            .set_everyone_in(channel, closed, &typed.why())?;
        self.log(&format!(
            "{} closed <#{channel}>: {}",
            typed.who,
            plain_to(typed.reason(), REASON_MAX)
        ));
        Ok("The channel is closed; /unlock opens it.".to_owned())
    }

    fn open(&self, typed: &Typed) -> Result<String, Refusal> {
        let channel = typed.channel()?;
        let Some(before) = self.state.read().closed.remove(&channel.0) else {
            return refuse("/lock did not close this channel.");
        };
        let (allow, deny) = self.discord.everyone_in(channel)?;
        let opened = (
            (allow & !WRITING) | before.allow,
            (deny & !WRITING) | before.deny,
        );
        self.discord
            .set_everyone_in(channel, opened, &typed.why())?;
        let written = self.state.change(|kept| {
            kept.closed.remove(&channel.0);
        });
        if let Err(error) = written {
            warn!(%error, "an opened channel was not written");
        }
        self.log(&format!("{} opened <#{channel}> again.", typed.who));
        Ok("The channel is open again.".to_owned())
    }

    fn raid(&self, typed: &Typed) -> Result<String, Refusal> {
        let Some(guard) = &self.guard else {
            return refuse("The guard is off.");
        };
        let said = match typed.option("do").as_str() {
            Some("pause") => format!("Nobody can join until <t:{}:t>.", guard.pause()?),
            Some("end") => {
                let (freed, left) = guard.end_raid(&typed.why())?;
                let mut said = format!("People can join again; {freed} held members are released.");
                if left > 0 {
                    said.push_str(&format!(" {left} could not be; try once more."));
                }
                said
            }
            Some("ban") => {
                if !allowed(typed.may, may::BAN) {
                    return refuse("You may not ban.");
                }
                let (banned, of) = guard.ban_held(&typed.why())?;
                if of == 0 {
                    return refuse("Nobody is held from a raid.");
                }
                format!("{banned} of {of} are banned.")
            }
            _ => return refuse("Say what to do."),
        };
        self.log(&format!("/raid by {}: {said}", typed.who));
        Ok(said)
    }
}

fn allowed(may: u64, needs: u64) -> bool {
    may & (needs | may::ADMINISTRATOR) != 0
}
