//! What keeps spammers and raids out of the Discord server: a channel that is a trap, a look at who writes in many
//! channels at once, and a pause for new members when too many join. It also stops one of the staff who takes the server
//! apart. It sees who writes where, and reads what only to find invites to other servers.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tracing::{info, warn};

use crate::config::{GuardConfig, Punish, Snowflake};
use crate::discord::{Discord, DiscordError, snowflakes};
use crate::invites;
use crate::lock;
use crate::state::State;
use crate::text::{messages, plain};

pub(crate) const MEMBERS: u64 = 1 << 1;
const AUDIT_LOG: u64 = 1 << 2;
const MESSAGES: u64 = 1 << 9;
const CONTENT: u64 = 1 << 15;

/// Milliseconds from 1970 to the first of Discord's ids.
const FIRST_ID: i64 = 1_420_070_400_000;

/// Milliseconds for which a user's messages are remembered, so that they can be removed.
const REMEMBERED: i64 = 600_000;
const REMEMBERED_MAX: usize = 50;

/// Milliseconds for which everything else that a caught user wrote goes too.
const CAUGHT: i64 = 60_000;

/// The longest timeout that Discord has is 28 days; a minute less, for clocks that differ.
pub(crate) const TIMEOUT_MAX: i64 = 28 * 86_400 - 60;

const HELD_MAX: usize = 1000;
const JOBS_MAX: usize = 4096;

/// Invites whose server is remembered.
const INVITES_MAX: usize = 1000;

/// Names in one message about a raid.
const NAMED: usize = 30;

/// When Discord made the id, in milliseconds since 1970.
pub(crate) fn made(id: Snowflake) -> i64 {
    i64::try_from(id.0 >> 22).unwrap_or_default() + FIRST_ID
}

pub(crate) fn now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

/// How staff reads of a user.
pub(crate) fn called(name: &str, id: Snowflake) -> String {
    format!("**{}** ({id})", plain(name))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    Honeypot,
    Spam,
}

#[derive(Clone, Copy)]
struct Posted {
    at: i64,
    channel: Snowflake,
    id: Snowflake,
}

struct Caught {
    until: i64,
    how: How,
    /// It is one whom the guard does nothing to.
    spared: bool,
}

struct User {
    id: Snowflake,
    name: String,
}

enum Job {
    Caught {
        user: User,
        roles: Vec<Snowflake>,
        how: How,
        posted: Vec<Posted>,
    },
    /// One more message of a caught user.
    Remove(Snowflake, Posted),
    Raid(Vec<User>),
    /// One who joined during a raid.
    Hold(User),
    Young(User),
    /// One who destroyed so many things.
    Nuke(Snowflake, u64),
}

/// A message with invites in it.
struct Inviting {
    user: User,
    /// `None` when Discord did not say.
    roles: Option<Vec<Snowflake>>,
    posted: Posted,
    codes: Vec<String>,
}

#[derive(Default)]
struct Seen {
    posted: HashMap<Snowflake, VecDeque<Posted>>,
    caught: HashMap<Snowflake, Caught>,
    joined: VecDeque<(i64, User)>,
    /// Until when who joins belongs to a raid, in milliseconds since 1970.
    raid: i64,
    held: Vec<Snowflake>,
    /// When each of the staff destroyed something, in milliseconds since 1970, and how much.
    destroyed: HashMap<Snowflake, VecDeque<(i64, u64)>>,
}

pub struct Guard {
    discord: Arc<Discord>,
    state: Arc<State>,
    config: GuardConfig,
    seen: Mutex<Seen>,
    jobs: SyncSender<Job>,
    inviting: SyncSender<Inviting>,
}

impl Guard {
    /// The guard, with a thread of its own for what it does in Discord.
    #[must_use]
    pub fn start(discord: Arc<Discord>, state: Arc<State>, config: GuardConfig) -> Arc<Self> {
        let (jobs, todo) = sync_channel(JOBS_MAX);
        let (inviting, invites) = sync_channel(JOBS_MAX);
        let guard = Arc::new(Self {
            discord,
            state,
            config,
            seen: Mutex::default(),
            jobs,
            inviting,
        });
        let works = Arc::clone(&guard);
        std::thread::spawn(move || works.work(&todo));
        // On its own, so that many invites to look up do not hold up the rest.
        if guard.config.invites.is_some() {
            let works = Arc::clone(&guard);
            std::thread::spawn(move || works.look_up(&invites));
        }
        guard
    }

    /// What Discord has to send for it; what people write only when it looks for invites.
    #[must_use]
    pub fn intents(&self) -> u64 {
        let of = &self.config;
        let messages = of.honeypot.is_some() || of.spam.is_some() || of.invites.is_some();
        let members = of.raid.is_some() || of.young.is_some();
        u64::from(messages) * MESSAGES
            + u64::from(members) * MEMBERS
            + u64::from(of.nuke.is_some()) * AUDIT_LOG
            + u64::from(of.invites.is_some()) * CONTENT
    }

    /// Whether who joins now belongs to a raid.
    #[must_use]
    pub fn in_raid(&self) -> bool {
        now() * 1000 < lock(&self.seen).raid
    }

    /// Looks at an event of the gateway; what has to be done about it is done later.
    pub fn see(&self, kind: &str, event: &Value) {
        let guild = event["guild_id"].as_str().and_then(|id| id.parse().ok());
        if guild != Some(self.discord.guild()) {
            return;
        }
        if matches!(kind, "MESSAGE_CREATE" | "MESSAGE_UPDATE")
            && let Some(inviting) = self.invites(event)
            && self.inviting.try_send(inviting).is_err()
        {
            warn!("too many invites at once; one was not looked up");
        }
        let jobs = match kind {
            "MESSAGE_CREATE" => self.wrote(event).into_iter().collect(),
            "GUILD_MEMBER_ADD" => self.joined(event),
            "GUILD_AUDIT_LOG_ENTRY_CREATE" => self.logged(event).into_iter().collect(),
            _ => return,
        };
        for job in jobs {
            self.later(job);
        }
    }

    fn later(&self, job: Job) {
        if self.jobs.try_send(job).is_err() {
            warn!("the guard has too much to do; something was left out");
        }
    }

    /// Looks at an entry of the audit log.
    fn logged(&self, entry: &Value) -> Option<Job> {
        let much = match entry["action_type"].as_u64()? {
            // A channel or role deleted, a member kicked or banned.
            12 | 32 | 20 | 22 => 1,
            // Many members removed at once; Discord writes the number as text.
            21 => {
                let removed = &entry["options"]["members_removed"];
                removed.as_str().and_then(|text| text.parse().ok())?
            }
            _ => return None,
        };
        let id = |of: &Value| of.as_str().and_then(|id| id.parse::<Snowflake>().ok());
        let by = id(&entry["user_id"])?;
        if self.discord.is_self(by) {
            return None;
        }
        self.count(by, made(id(&entry["id"])?), much)
    }

    fn count(&self, by: Snowflake, at: i64, much: u64) -> Option<Job> {
        let nuke = self.config.nuke.as_ref()?;
        let span = i64::try_from(nuke.seconds * 1000).unwrap_or(i64::MAX);
        let mut seen = lock(&self.seen);
        seen.destroyed.retain(|_, done| {
            done.retain(|(then, _)| at - then < span);
            !done.is_empty()
        });
        let done = seen.destroyed.entry(by).or_default();
        done.push_back((at, much));
        let all = done
            .iter()
            .fold(0_u64, |all, (_, much)| all.saturating_add(*much));
        if all < nuke.actions {
            return None;
        }
        seen.destroyed.remove(&by);
        Some(Job::Nuke(by, all))
    }

    /// Counts a member whom `by` kicked or banned with the bot's own command, which the audit log has as the bot's doing.
    pub(crate) fn removed_member(&self, by: Snowflake) {
        if let Some(job) = self.count(by, now() * 1000, 1) {
            self.later(job);
        }
    }

    fn wrote(&self, message: &Value) -> Option<Job> {
        // A message or a reply; the others are Discord's own, such as the one about a new member.
        let written = matches!(message["type"].as_u64(), Some(0 | 19));
        if !written || message["webhook_id"].is_string() || message["author"]["bot"] == true {
            return None;
        }
        let id = |of: &Value| of.as_str().and_then(|id| id.parse::<Snowflake>().ok());
        let user = id(&message["author"]["id"])?;
        let posted = Posted {
            id: id(&message["id"])?,
            channel: id(&message["channel_id"])?,
            at: made(id(&message["id"])?),
        };
        let at = posted.at;

        let mut seen = lock(&self.seen);
        seen.posted.retain(|_, posted| {
            posted.retain(|posted| at - posted.at < REMEMBERED);
            !posted.is_empty()
        });
        seen.caught.retain(|_, caught| caught.until > at);

        let honeypot = self.config.honeypot.as_ref();
        let trapped = honeypot.is_some_and(|honeypot| honeypot.channel == posted.channel);
        if let Some(caught) = seen.caught.get(&user)
            && (caught.how == How::Honeypot || !trapped)
        {
            return (!caught.spared).then_some(Job::Remove(user, posted));
        }
        let of_user = seen.posted.entry(user).or_default();
        of_user.push_back(posted);
        if of_user.len() > REMEMBERED_MAX {
            of_user.pop_front();
        }
        let how = if trapped {
            How::Honeypot
        } else {
            let spam = self.config.spam.as_ref()?;
            let since = at - i64::try_from(spam.seconds * 1000).unwrap_or(i64::MAX);
            let lately = of_user.iter().filter(|posted| posted.at >= since);
            let channels: HashSet<Snowflake> = lately.map(|posted| posted.channel).collect();
            if channels.len() < spam.channels {
                return None;
            }
            How::Spam
        };
        let posted = seen.posted.remove(&user).unwrap_or_default();
        let caught = Caught {
            until: at + CAUGHT,
            how,
            spared: false,
        };
        seen.caught.insert(user, caught);
        Some(Job::Caught {
            user: User {
                id: user,
                name: name_of(&message["author"]),
            },
            roles: snowflakes(&message["member"]["roles"]),
            how,
            posted: posted.into(),
        })
    }

    fn invites(&self, message: &Value) -> Option<Inviting> {
        self.config.invites.as_ref()?;
        if message["webhook_id"].is_string() || message["author"]["bot"] == true {
            return None;
        }
        let codes = invites::of(message);
        if codes.is_empty() {
            return None;
        }
        let id = |of: &Value| of.as_str().and_then(|id| id.parse::<Snowflake>().ok());
        let roles = &message["member"]["roles"];
        Some(Inviting {
            user: User {
                id: id(&message["author"]["id"])?,
                name: name_of(&message["author"]),
            },
            roles: roles.is_array().then(|| snowflakes(roles)),
            posted: Posted {
                id: id(&message["id"])?,
                channel: id(&message["channel_id"])?,
                at: 0,
            },
            codes,
        })
    }

    /// Looks at each invite and removes the messages that invite to other servers.
    fn look_up(&self, todo: &Receiver<Inviting>) {
        let mut known = HashMap::new();
        for inviting in todo {
            if known.len() > INVITES_MAX {
                known.clear();
            }
            if let Err(error) = self.invited(&inviting, &mut known) {
                let who = called(&inviting.user.name, inviting.user.id);
                let channel = inviting.posted.channel;
                self.tell(&format!(
                    "{who} posted an invite in <#{channel}>. Nothing was done about it: {error}."
                ));
            }
        }
    }

    fn invited(
        &self,
        inviting: &Inviting,
        known: &mut HashMap<String, Option<(Snowflake, String)>>,
    ) -> Result<(), DiscordError> {
        let allow = self
            .config
            .invites
            .iter()
            .flat_map(|invites| &invites.allow);
        let allow: HashSet<Snowflake> = allow.copied().chain([self.discord.guild()]).collect();
        let mut other = None;
        for code in &inviting.codes {
            let to = match known.get(code) {
                Some(to) => to.clone(),
                None => {
                    let to = self.discord.invited_to(code)?;
                    known.insert(code.clone(), to.clone());
                    to
                }
            };
            if to
                .as_ref()
                .is_none_or(|(server, _)| !allow.contains(server))
            {
                other = Some(to);
                break;
            }
        }
        let Some(other) = other else {
            return Ok(());
        };
        let user = &inviting.user;
        if self.discord.protects(user.id) {
            return Ok(());
        }
        let roles = match &inviting.roles {
            Some(roles) => roles.clone(),
            None => snowflakes(&self.discord.member(user.id)?["roles"]),
        };
        let is_spared = roles.iter().any(|role| self.config.spare.contains(role));
        if is_spared || self.discord.ranks()?.is_staff(user.id, &roles) {
            return Ok(());
        }
        let posted = inviting.posted;
        let why = "The guard: an invite to another server";
        match self.discord.remove(posted.channel, &[posted.id], why) {
            Ok(()) => {}
            // It is gone already.
            Err(DiscordError::Refused(404, _)) => return Ok(()),
            Err(error) => return Err(error),
        }
        let to = other.map_or_else(
            || "an invite that leads nowhere".to_owned(),
            |(_, name)| format!("an invite to **{}**", plain(&name)),
        );
        self.tell(&format!(
            "{} posted {to} in <#{}>, and the message was removed.",
            called(&user.name, user.id),
            posted.channel
        ));
        Ok(())
    }

    fn joined(&self, member: &Value) -> Vec<Job> {
        let user = &member["user"];
        let id = user["id"].as_str().and_then(|id| id.parse().ok());
        let at = member["joined_at"].as_str();
        let at = at.and_then(|at| OffsetDateTime::parse(at, &Rfc3339).ok());
        let (Some(id), Some(at)) = (id, at) else {
            return Vec::new();
        };
        if user["bot"] == true {
            return Vec::new();
        }
        let user = || User {
            id,
            name: name_of(user),
        };
        let at = at.unix_timestamp() * 1000 + i64::from(at.millisecond());
        if let Some(raid) = &self.config.raid {
            let mut seen = lock(&self.seen);
            if at < seen.raid {
                if seen.held.len() < HELD_MAX && !seen.held.contains(&id) {
                    seen.held.push(id);
                }
                return vec![Job::Hold(user())];
            }
            let span = i64::try_from(raid.seconds * 1000).unwrap_or(i64::MAX);
            seen.joined
                .retain(|(joined, user)| at - joined < span && user.id != id);
            seen.joined.push_back((at, user()));
            if seen.joined.len() >= raid.joins {
                seen.raid = at + i64::try_from(raid.pause_minutes * 60_000).unwrap_or_default();
                let members: Vec<User> = seen.joined.drain(..).map(|(_, user)| user).collect();
                seen.held = members.iter().map(|user| user.id).collect();
                return vec![Job::Raid(members)];
            }
        }
        let young = self.config.young.as_ref();
        let days = young.and_then(|young| i64::try_from(young.days).ok());
        let is_young = days.is_some_and(|days| at - made(id) < days * 86_400_000);
        is_young.then(|| Job::Young(user())).into_iter().collect()
    }

    fn work(&self, todo: &Receiver<Job>) {
        for job in todo {
            match job {
                Job::Caught {
                    user,
                    roles,
                    how,
                    posted,
                } => self.catch(&user, &roles, how, &posted),
                Job::Remove(user, posted) => {
                    let spared = |caught: &Caught| caught.spared;
                    if !lock(&self.seen).caught.get(&user).is_some_and(spared) {
                        self.remove(&[posted]);
                    }
                }
                Job::Raid(members) => self.raid(&members),
                Job::Hold(user) => {
                    let held = self.hold(user.id);
                    let who = called(&user.name, user.id);
                    self.tell(&match held {
                        Ok(()) => format!("{who} joined during the raid and is timed out."),
                        Err(error) => {
                            format!(
                                "{who} joined during the raid and is **not** timed out: {error}."
                            )
                        }
                    });
                }
                Job::Nuke(user, all) => self.disarm(user, all),
                Job::Young(user) => {
                    let made = made(user.id) / 1000;
                    let who = called(&user.name, user.id);
                    self.tell(&format!(
                        "{who} joined with a new Discord account, made <t:{made}:R>."
                    ));
                }
            }
        }
    }

    fn tell(&self, text: &str) {
        info!(text, "the guard");
        if let Err(error) = self.discord.post(self.config.channel, text) {
            warn!(%error, "the staff was not told what the guard did");
        }
    }

    /// Removes messages; returns how many are left.
    fn remove(&self, posted: &[Posted]) -> usize {
        let mut left = 0;
        for posted in posted {
            let removed = self
                .discord
                .remove(posted.channel, &[posted.id], "The guard");
            match removed {
                Ok(()) | Err(DiscordError::Refused(404, _)) => {}
                Err(error) => {
                    warn!(%error, "a message was not removed");
                    left += 1;
                }
            }
        }
        left
    }

    fn catch(&self, user: &User, roles: &[Snowflake], how: How, posted: &[Posted]) {
        let who = called(&user.name, user.id);
        let did = match how {
            How::Honeypot => "wrote in the trap channel",
            How::Spam => "wrote in many channels at once",
        };
        if self.discord.protects(user.id) {
            self.spare(user.id);
            return self.tell(&format!(
                "{who} {did} and was left alone, as one who is protected."
            ));
        }
        let ranks = match self.discord.ranks() {
            Ok(ranks) => ranks,
            Err(error) => {
                self.spare(user.id);
                return self.tell(&format!(
                    "{who} {did}. Nothing was done, because Discord did not say who is staff: {error}."
                ));
            }
        };
        let is_spared = roles.iter().any(|role| self.config.spare.contains(role));
        if is_spared || ranks.is_staff(user.id, roles) {
            self.spare(user.id);
            return self.tell(&format!(
                "{who} {did} and was left alone, as one of the staff. Ask whether it was them; the account may be stolen."
            ));
        }
        let (punish, seconds) = match (how, &self.config.honeypot, &self.config.spam) {
            (How::Honeypot, Some(honeypot), _) => (honeypot.punish, honeypot.delete_hours * 3600),
            _ => (Punish::Timeout, 0),
        };
        let minutes = self.config.spam.as_ref().map(|spam| spam.timeout_minutes);
        let length = match how {
            How::Honeypot => TIMEOUT_MAX,
            How::Spam => minutes
                .and_then(|minutes| i64::try_from(minutes * 60).ok())
                .map_or(TIMEOUT_MAX, |length| length.min(TIMEOUT_MAX)),
        };
        let why = format!("The guard: {did}");
        let (done, what) = match punish {
            Punish::Timeout => {
                let until = now() + length;
                let done = self.discord.time_out(user.id, Some(until), &why);
                (done, format!("timed out until <t:{until}:f>"))
            }
            Punish::Kick => {
                let done = self.discord.ban(user.id, seconds, &why);
                let done = done.and_then(|()| self.discord.unban(user.id, &why));
                (done, "removed from the server".to_owned())
            }
            Punish::Ban => (
                self.discord.ban(user.id, seconds, &why),
                "banned".to_owned(),
            ),
        };
        let left = self.remove(posted);
        let mut said = match &done {
            Ok(()) => {
                self.state
                    .record(user.id, "the guard".to_owned(), &what, did);
                format!("{who} {did} and was {what}.")
            }
            Err(error) => format!("{who} {did}. It could **not** be {what}: {error}."),
        };
        if left > 0 {
            said.push_str(&format!(" {left} of the messages could not be removed."));
        }
        self.tell(&said);
    }

    /// Takes the staff's roles from one who takes the server apart; a bot is kicked, since its own role stays.
    fn disarm(&self, user: Snowflake, all: u64) {
        let seconds = self.config.nuke.clone().unwrap_or_default().seconds;
        let did =
            format!("deleted or removed {all} channels, roles or members within {seconds} seconds");
        let found = self
            .discord
            .ranks()
            .and_then(|ranks| Ok((ranks, self.discord.member(user)?)));
        let (ranks, member) = match found {
            Ok(found) => found,
            Err(error) => {
                return self.tell(&format!(
                    "**Nuke:** {user} {did}. They could **not** be stopped: {error}."
                ));
            }
        };
        let who = called(&name_of(&member["user"]), user);
        if ranks.owns(user) || self.discord.protects(user) {
            return self.tell(&format!(
                "**Nuke:** {who} {did} and was left alone, as the owner or one who is protected. Ask whether it was them; the account may be stolen."
            ));
        }
        let why = format!("The guard: {did}");
        let roles = snowflakes(&member["roles"]);
        let powers = ranks.powers(&roles);
        let (done, what) = if member["user"]["bot"] == true {
            (self.discord.kick(user, &why), "kicked".to_owned())
        } else {
            let kept: Vec<Snowflake> = roles
                .into_iter()
                .filter(|role| !powers.contains(role))
                .collect();
            let names: Vec<String> = powers.iter().map(|role| format!("<@&{role}>")).collect();
            (
                self.discord.keep_roles(user, &kept, &why),
                format!("stripped of the staff's roles: {}", names.join(" ")),
            )
        };
        self.tell(&match done {
            Ok(()) => {
                self.state.record(user, "the guard".to_owned(), "stripped of the staff's roles", &did);
                format!("**Nuke:** {who} {did} and was {what}. Give roles back only once you know it was them.")
            }
            Err(error) => format!("**Nuke:** {who} {did}. They could **not** be {what}: {error}."),
        });
    }

    fn spare(&self, user: Snowflake) {
        if let Some(caught) = lock(&self.seen).caught.get_mut(&user) {
            caught.spared = true;
        }
    }

    fn pause_seconds(&self) -> i64 {
        let raid = self.config.raid.clone().unwrap_or_default();
        i64::try_from(raid.pause_minutes * 60).unwrap_or_default()
    }

    fn hold(&self, user: Snowflake) -> Result<(), DiscordError> {
        let until = now() + self.pause_seconds();
        self.discord
            .time_out(user, Some(until), "The guard: joined during a raid")
    }

    fn raid(&self, members: &[User]) {
        let until = now() + self.pause_seconds();
        let paused = self.discord.pause_invites(Some(until));
        let mut said = vec![format!(
            "**Raid:** {} accounts joined at once. {}",
            members.len(),
            match paused {
                Ok(()) => format!("Nobody can join until <t:{until}:t>."),
                Err(error) => format!("New members could **not** be stopped: {error}."),
            }
        )];
        let held = members.iter().filter(|user| self.hold(user.id).is_ok());
        let held = held.count();
        said.push(format!(
            "{held} of them are timed out until then. /raid ends it, or bans them all."
        ));
        let names = members.iter().take(NAMED);
        said.extend(names.map(|user| called(&user.name, user.id)));
        if members.len() > NAMED {
            said.push(format!("and {} more", members.len() - NAMED));
        }
        for text in messages(&said) {
            self.tell(&text);
        }
    }

    /// Lets nobody join for a while, at the staff's word; returns until when.
    pub(crate) fn pause(&self) -> Result<i64, DiscordError> {
        let until = now() + self.pause_seconds();
        self.discord.pause_invites(Some(until)).map(|()| until)
    }

    /// Lets people join again and those held speak; returns how many were let go, and how many not.
    pub(crate) fn end_raid(&self, why: &str) -> Result<(usize, usize), DiscordError> {
        self.discord.pause_invites(None)?;
        let held = {
            let mut seen = lock(&self.seen);
            seen.raid = 0;
            seen.joined.clear();
            std::mem::take(&mut seen.held)
        };
        let mut left = Vec::new();
        for &user in &held {
            match self.discord.time_out(user, None, why) {
                Ok(()) | Err(DiscordError::Refused(404, _)) => {}
                Err(error) => {
                    warn!(%error, "one held in a raid was not let go");
                    left.push(user);
                }
            }
        }
        let counts = (held.len() - left.len(), left.len());
        lock(&self.seen).held.extend(left);
        Ok(counts)
    }

    /// Bans those of the last raid; returns how many of how many.
    pub(crate) fn ban_held(&self, why: &str) -> Result<(usize, usize), DiscordError> {
        let held = lock(&self.seen).held.clone();
        let mut banned = 0;
        for some in held.chunks(200) {
            banned += self.discord.ban_all(some, why)?;
        }
        lock(&self.seen).held.retain(|user| !held.contains(user));
        Ok((banned, held.len()))
    }
}

fn name_of(user: &Value) -> String {
    user["username"].as_str().unwrap_or("someone").to_owned()
}
