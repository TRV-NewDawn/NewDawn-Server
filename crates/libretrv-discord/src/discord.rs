//! Discord's HTTP API, as much of it as the bot uses.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use ureq::Agent;
use zeroize::Zeroizing;

use crate::card::Reply;
use crate::config::{ConfigError, DiscordConfig, Snowflake, secret};
use crate::trove::encoded;
use crate::{http, lock};

/// Times a request is sent, while Discord says to wait.
const TRIES: usize = 4;
/// The longest wait that a request sits out.
const WAIT_MAX: Duration = Duration::from_secs(60);

/// The most bytes of an avatar.
const AVATAR_MAX: u64 = 4 * 1024 * 1024;

/// Characters of a reason in the audit log, of which Discord takes 512.
const WHY_MAX: usize = 400;

/// A message hides the previews of links; only its reader sees an answer that is private.
const NO_PREVIEWS: u64 = 1 << 2;
const PRIVATE: u64 = 1 << 6;

#[derive(Debug, thiserror::Error)]
pub enum DiscordError {
    #[error("Discord refused it with {0}, code {1}")]
    Refused(u16, i64),
    #[error("the bot's configuration protects them")]
    Protected,
    #[error("Discord wants a longer wait")]
    Limited,
    #[error("Discord does not answer: {0}")]
    Down(String),
}

/// The bot's hands in Discord.
pub struct Discord {
    agent: Agent,
    api: String,
    pictures: String,
    token: Zeroizing<String>,
    named: String,
    application: Snowflake,
    guild: Snowflake,
    parts: Vec<String>,
    protected: Vec<Snowflake>,
    /// Until when a route may not be asked.
    waits: Mutex<HashMap<String, Instant>>,
}

/// Discord's bits of what a role may do.
pub(crate) mod may {
    pub(crate) const KICK: u64 = 1 << 1;
    pub(crate) const BAN: u64 = 1 << 2;
    pub(crate) const ADMINISTRATOR: u64 = 1 << 3;
    pub(crate) const MANAGE_CHANNELS: u64 = 1 << 4;
    pub(crate) const MANAGE_SERVER: u64 = 1 << 5;
    pub(crate) const WRITE: u64 = 1 << 11;
    pub(crate) const MANAGE_MESSAGES: u64 = 1 << 13;
    pub(crate) const MANAGE_ROLES: u64 = 1 << 28;
    pub(crate) const MANAGE_THREADS: u64 = 1 << 34;
    pub(crate) const WRITE_IN_THREADS: u64 = 1 << 38;
    pub(crate) const TIME_OUT: u64 = 1 << 40;
    pub(crate) const STAFF: u64 = KICK
        | BAN
        | ADMINISTRATOR
        | MANAGE_CHANNELS
        | MANAGE_SERVER
        | MANAGE_MESSAGES
        | MANAGE_ROLES
        | TIME_OUT;
}

/// The server's owner, and its roles with their place and what they may do.
pub(crate) struct Ranks {
    pub(crate) server: String,
    owner: Snowflake,
    roles: HashMap<Snowflake, (i64, u64)>,
}

impl Ranks {
    fn of(guild: &Value) -> Option<Self> {
        let everyone = guild["id"].as_str();
        let mut roles = HashMap::new();
        for role in guild["roles"].as_array()? {
            if role["id"].as_str() == everyone {
                continue;
            }
            let may = role["permissions"].as_str()?.parse().ok()?;
            let id = role["id"].as_str()?.parse().ok()?;
            roles.insert(id, (role["position"].as_i64()?, may));
        }
        Some(Self {
            server: guild["name"].as_str().unwrap_or("the server").to_owned(),
            owner: guild["owner_id"].as_str()?.parse().ok()?,
            roles,
        })
    }

    /// The place of a user's highest role; the owner is above all.
    pub(crate) fn place(&self, user: Snowflake, roles: &[Snowflake]) -> i64 {
        if user == self.owner {
            return i64::MAX;
        }
        let places = roles.iter().filter_map(|role| self.roles.get(role));
        places.map(|(place, _)| *place).max().unwrap_or_default()
    }

    pub(crate) fn is_staff(&self, user: Snowflake, roles: &[Snowflake]) -> bool {
        let mut held = roles.iter().filter_map(|role| self.roles.get(role));
        user == self.owner || held.any(|(_, may)| may & may::STAFF != 0)
    }

    pub(crate) fn owns(&self, user: Snowflake) -> bool {
        user == self.owner
    }

    /// Those of `roles` with a permission of the staff's.
    pub(crate) fn powers(&self, roles: &[Snowflake]) -> Vec<Snowflake> {
        let strong = |role: &&Snowflake| {
            let role = self.roles.get(role);
            role.is_some_and(|(_, may)| may & may::STAFF != 0)
        };
        roles.iter().filter(strong).copied().collect()
    }
}

/// How many members Discord tells of at once.
const MEMBERS_MAX: usize = 1000;

/// The ids in the list `ids`.
pub(crate) fn snowflakes(ids: &Value) -> Vec<Snowflake> {
    let ids = ids.as_array().into_iter().flatten();
    ids.filter_map(|id| id.as_str()?.parse().ok()).collect()
}

/// `at`, in seconds since 1970, as Discord reads it.
fn stamp(at: i64) -> Option<String> {
    let at = OffsetDateTime::from_unix_timestamp(at).ok()?;
    at.format(&Rfc3339).ok()
}

/// The one way a message is made: it mentions nobody.
pub(crate) fn message(text: &str) -> Value {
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
            pictures: config.pictures.trim_end_matches('/').to_owned(),
            token: secret(&config.token_file)?,
            named: format!(
                "DiscordBot ({}, {})",
                config.page,
                env!("CARGO_PKG_VERSION")
            ),
            application: config.application,
            guild: config.guild,
            parts: config.status_parts.clone(),
            protected: config.protected.clone(),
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

    /// Whether the bot does nothing to `user`.
    pub(crate) fn protects(&self, user: Snowflake) -> bool {
        self.protected.contains(&user)
    }

    /// Whether `user` is the bot itself.
    pub(crate) fn is_self(&self, user: Snowflake) -> bool {
        self.application == user
    }

    fn may_touch(&self, user: Snowflake) -> Result<(), DiscordError> {
        if self.protects(user) {
            return Err(DiscordError::Protected);
        }
        Ok(())
    }

    /// Whether `/status` tells of `part`.
    pub(crate) fn shows(&self, part: &str) -> bool {
        self.parts.iter().any(|shown| shown == part)
    }

    pub(crate) fn api(&self) -> &str {
        &self.api
    }

    fn ask(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, DiscordError> {
        self.ask_for(method, path, body, None)
    }

    /// Asks with `why` for the server's audit log.
    fn ask_for(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        why: Option<&str>,
    ) -> Result<Value, DiscordError> {
        let body = body.map(|body| ("application/json", body.to_string().into_bytes()));
        self.send(method, path, body.as_ref(), why)
    }

    /// Sends a body of the type it names.
    fn send(
        &self,
        method: &str,
        path: &str,
        body: Option<&(&str, Vec<u8>)>,
        why: Option<&str>,
    ) -> Result<Value, DiscordError> {
        let why = why.map(|why| encoded(&why.chars().take(WHY_MAX).collect::<String>()));
        // An interaction's address holds its own key.
        let own = path.starts_with("/interactions/") || path.starts_with("/webhooks/");
        let token = Zeroizing::new(format!("Bot {}", *self.token));
        let mut headers = vec![("User-Agent", self.named.as_str())];
        if !own {
            headers.push(("Authorization", token.as_str()));
        }
        if let Some(why) = &why {
            headers.push(("X-Audit-Log-Reason", why));
        }
        let address = format!("{}{path}", self.api);
        let route = route(method, path);
        for _ in 0..TRIES {
            self.wait(route.as_deref())?;
            let answer = http::send(&self.agent, method, &address, &headers, body.cloned())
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

    /// Posts a message as it was made.
    pub(crate) fn post_made(&self, channel: Snowflake, made: &Value) -> Result<(), DiscordError> {
        let path = format!("/channels/{channel}/messages");
        self.ask("POST", &path, Some(made)).map(|_| ())
    }

    pub(crate) fn edit_message(
        &self,
        channel: Snowflake,
        message: Snowflake,
        made: &Value,
    ) -> Result<(), DiscordError> {
        let path = format!("/channels/{channel}/messages/{message}");
        self.ask("PATCH", &path, Some(made)).map(|_| ())
    }

    /// Makes a thread of `channel` that only the staff sees and those who are added.
    pub(crate) fn private_thread(
        &self,
        channel: Snowflake,
        name: &str,
    ) -> Result<Snowflake, DiscordError> {
        let path = format!("/channels/{channel}/threads");
        let body = json!({ "name": name, "type": 12, "invitable": false, "auto_archive_duration": 10_080 });
        let thread = self.ask("POST", &path, Some(&body))?;
        let id = thread["id"].as_str().and_then(|id| id.parse().ok());
        id.ok_or_else(|| DiscordError::Down("no thread".to_owned()))
    }

    pub(crate) fn add_to_thread(
        &self,
        thread: Snowflake,
        user: Snowflake,
    ) -> Result<(), DiscordError> {
        let path = format!("/channels/{thread}/thread-members/{user}");
        self.ask("PUT", &path, None).map(|_| ())
    }

    /// Closes `thread`, so that only the staff can open it again.
    pub(crate) fn lock_thread(&self, thread: Snowflake) -> Result<(), DiscordError> {
        let body = json!({ "archived": true, "locked": true });
        self.ask("PATCH", &format!("/channels/{thread}"), Some(&body))
            .map(|_| ())
    }

    /// The threads and forum posts that are open.
    pub(crate) fn open_threads(&self) -> Result<Vec<Value>, DiscordError> {
        let path = format!("/guilds/{}/threads/active", self.guild);
        let mut open = self.ask("GET", &path, None)?;
        match open["threads"].take() {
            Value::Array(threads) => Ok(threads),
            _ => Err(DiscordError::Down("no list of threads".to_owned())),
        }
    }

    /// Every post of `forum`, open or closed.
    pub(crate) fn posts_of(&self, forum: Snowflake) -> Result<Vec<Value>, DiscordError> {
        let mut all = self.open_threads()?;
        all.retain(|post| post["parent_id"] == forum.to_string());
        let mut before = String::new();
        loop {
            let path = format!("/channels/{forum}/threads/archived/public?limit=100{before}");
            let mut page = self.ask("GET", &path, None)?;
            let Value::Array(posts) = page["threads"].take() else {
                return Err(DiscordError::Down("no list of threads".to_owned()));
            };
            let last = posts.last();
            let last = last.and_then(|post| post["thread_metadata"]["archive_timestamp"].as_str());
            let last = last.map(|at| format!("&before={}", at.replace('+', "%2B")));
            all.extend(posts);
            match last {
                Some(last) if page["has_more"] == true => before = last,
                _ => return Ok(all),
            }
        }
    }

    /// Closes `thread`; writing in it opens it again.
    pub(crate) fn close_thread(&self, thread: Snowflake) -> Result<(), DiscordError> {
        let body = json!({ "archived": true });
        let path = format!("/channels/{thread}");
        self.ask_for("PATCH", &path, Some(&body), Some("Its tag closes it"))
            .map(|_| ())
    }

    /// Whether `thread` is locked or gone.
    pub(crate) fn is_locked(&self, thread: Snowflake) -> Result<bool, DiscordError> {
        match self.ask("GET", &format!("/channels/{thread}"), None) {
            Ok(thread) => Ok(thread["thread_metadata"]["locked"] == true),
            Err(DiscordError::Refused(404, _)) => Ok(true),
            Err(error) => Err(error),
        }
    }

    /// Shows the one who pressed a button a form.
    pub(crate) fn show_form(&self, id: &str, key: &str, form: &Value) -> Result<(), DiscordError> {
        let path = format!("/interactions/{id}/{key}/callback");
        self.ask("POST", &path, Some(&json!({ "type": 9, "data": form })))
            .map(|_| ())
    }

    /// Posts `text` with the PNG `picture`.
    pub(crate) fn post_picture(
        &self,
        channel: Snowflake,
        text: &str,
        picture: &[u8],
    ) -> Result<(), DiscordError> {
        // A PNG holds its own marks, and never this line.
        const LINE: &str = "libretrv-picture-of-an-arrival";
        let mut said = message(text);
        said["attachments"] = json!([{ "id": 0, "filename": "arrival.png" }]);
        let mut body = format!(
            "--{LINE}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\n\
             Content-Type: application/json\r\n\r\n{said}\r\n\
             --{LINE}\r\nContent-Disposition: form-data; name=\"files[0]\"; \
             filename=\"arrival.png\"\r\nContent-Type: image/png\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(picture);
        body.extend_from_slice(format!("\r\n--{LINE}--\r\n").as_bytes());
        let kind = format!("multipart/form-data; boundary={LINE}");
        let path = format!("/channels/{channel}/messages");
        self.send("POST", &path, Some(&(kind.as_str(), body)), None)
            .map(|_| ())
    }

    pub(crate) fn user(&self, user: Snowflake) -> Result<Value, DiscordError> {
        self.ask("GET", &format!("/users/{user}"), None)
    }

    /// The server's name and how many members it has.
    pub(crate) fn size(&self) -> Result<(String, u64), DiscordError> {
        let path = format!("/guilds/{}?with_counts=true", self.guild);
        let guild = self.ask("GET", &path, None)?;
        let name = guild["name"].as_str().map(str::to_owned);
        name.zip(guild["approximate_member_count"].as_u64())
            .ok_or_else(|| DiscordError::Down("the server has no size".to_owned()))
    }

    /// The avatar `named` of `user` as a PNG, or the one that Discord gives to who has none.
    pub(crate) fn avatar(
        &self,
        user: Snowflake,
        named: Option<&str>,
    ) -> Result<Vec<u8>, DiscordError> {
        let at = &self.pictures;
        let address = named.map_or_else(
            || format!("{at}/embed/avatars/{}.png", (user.0 >> 22) % 6),
            |named| format!("{at}/avatars/{user}/{}.png?size=256", encoded(named)),
        );
        http::fetch(&self.agent, &address, AVATAR_MAX).map_err(DiscordError::Down)
    }

    /// Tells the one who typed a command that an answer comes, for its eyes only when `private`.
    pub(crate) fn hold_on(&self, id: &str, key: &str, private: bool) -> Result<(), DiscordError> {
        let path = format!("/interactions/{id}/{key}/callback");
        let flags = if private { PRIVATE } else { 0 };
        let body = json!({ "type": 5, "data": { "flags": flags } });
        self.ask("POST", &path, Some(&body)).map(|_| ())
    }

    /// Tells the one who pressed a button that its message changes.
    pub(crate) fn pressed(&self, id: &str, key: &str) -> Result<(), DiscordError> {
        let path = format!("/interactions/{id}/{key}/callback");
        self.ask("POST", &path, Some(&json!({ "type": 6 })))
            .map(|_| ())
    }

    /// Offers `choices` to one who is typing.
    pub(crate) fn suggest(
        &self,
        id: &str,
        key: &str,
        choices: &[String],
    ) -> Result<(), DiscordError> {
        let path = format!("/interactions/{id}/{key}/callback");
        let choices = choices.iter();
        let choices = choices.map(|choice| json!({ "name": choice, "value": choice }));
        let body = json!({ "type": 8, "data": { "choices": choices.collect::<Vec<_>>() } });
        self.ask("POST", &path, Some(&body)).map(|_| ())
    }

    /// Puts `reply` in the place of that.
    pub(crate) fn answer(&self, key: &str, reply: &Reply) -> Result<(), DiscordError> {
        let path = format!("/webhooks/{}/{key}/messages/@original", self.application);
        self.ask("PATCH", &path, Some(&reply.message())).map(|_| ())
    }

    /// Who has which place in the server, as it is now.
    pub(crate) fn ranks(&self) -> Result<Ranks, DiscordError> {
        let guild = self.ask("GET", &format!("/guilds/{}", self.guild), None)?;
        Ranks::of(&guild).ok_or_else(|| DiscordError::Down("the server has no owner".to_owned()))
    }

    /// Keeps `member` silent until `until`, in seconds since 1970, or lets it speak again.
    pub(crate) fn time_out(
        &self,
        member: Snowflake,
        until: Option<i64>,
        why: &str,
    ) -> Result<(), DiscordError> {
        if until.is_some() {
            self.may_touch(member)?;
        }
        let path = format!("/guilds/{}/members/{member}", self.guild);
        let body = json!({ "communication_disabled_until": until.and_then(stamp) });
        self.ask_for("PATCH", &path, Some(&body), Some(why))
            .map(|_| ())
    }

    pub(crate) fn kick(&self, member: Snowflake, why: &str) -> Result<(), DiscordError> {
        self.may_touch(member)?;
        let path = format!("/guilds/{}/members/{member}", self.guild);
        self.ask_for("DELETE", &path, None, Some(why)).map(|_| ())
    }

    /// Bans `user` and removes what it wrote in the last `delete_seconds`.
    pub(crate) fn ban(
        &self,
        user: Snowflake,
        delete_seconds: u64,
        why: &str,
    ) -> Result<(), DiscordError> {
        self.may_touch(user)?;
        let path = format!("/guilds/{}/bans/{user}", self.guild);
        let body = json!({ "delete_message_seconds": delete_seconds });
        self.ask_for("PUT", &path, Some(&body), Some(why))
            .map(|_| ())
    }

    pub(crate) fn unban(&self, user: Snowflake, why: &str) -> Result<(), DiscordError> {
        let path = format!("/guilds/{}/bans/{user}", self.guild);
        self.ask_for("DELETE", &path, None, Some(why)).map(|_| ())
    }

    /// Bans up to 200 users at once; returns how many.
    pub(crate) fn ban_all(&self, users: &[Snowflake], why: &str) -> Result<usize, DiscordError> {
        let path = format!("/guilds/{}/bulk-ban", self.guild);
        let users = users.iter().filter(|user| !self.protects(**user));
        let users: Vec<String> = users.map(ToString::to_string).collect();
        if users.is_empty() {
            return Ok(0);
        }
        let body = json!({ "user_ids": users, "delete_message_seconds": 3600 });
        let done = self.ask_for("POST", &path, Some(&body), Some(why))?;
        Ok(done["banned_users"].as_array().map_or(0, Vec::len))
    }

    /// Lets nobody join until `until`, or everyone again.
    pub(crate) fn pause_invites(&self, until: Option<i64>) -> Result<(), DiscordError> {
        let path = format!("/guilds/{}/incident-actions", self.guild);
        let body = json!({ "invites_disabled_until": until.and_then(stamp) });
        self.ask("PUT", &path, Some(&body)).map(|_| ())
    }

    /// The last 100 messages of `channel`, the newest first.
    pub(crate) fn last_messages(&self, channel: Snowflake) -> Result<Vec<Value>, DiscordError> {
        let path = format!("/channels/{channel}/messages?limit=100");
        match self.ask("GET", &path, None)? {
            Value::Array(messages) => Ok(messages),
            _ => Err(DiscordError::Down("the messages are no list".to_owned())),
        }
    }

    /// The server that the invite `code` leads to and its name; `None` when it leads to none.
    pub(crate) fn invited_to(
        &self,
        code: &str,
    ) -> Result<Option<(Snowflake, String)>, DiscordError> {
        let invite = match self.ask("GET", &format!("/invites/{code}"), None) {
            Ok(invite) => invite,
            Err(DiscordError::Refused(404, _)) => return Ok(None),
            Err(error) => return Err(error),
        };
        let id = invite["guild"]["id"]
            .as_str()
            .and_then(|id| id.parse().ok());
        let name = invite["guild"]["name"].as_str().unwrap_or_default();
        Ok(id.map(|id| (id, name.to_owned())))
    }

    /// Sends `message` of an announcement channel to the servers that follow it.
    pub(crate) fn publish(
        &self,
        channel: Snowflake,
        message: Snowflake,
    ) -> Result<(), DiscordError> {
        let path = format!("/channels/{channel}/messages/{message}/crosspost");
        self.ask("POST", &path, None).map(|_| ())
    }

    /// Removes at most 100 messages of `channel`, none older than 14 days.
    pub(crate) fn remove(
        &self,
        channel: Snowflake,
        messages: &[Snowflake],
        why: &str,
    ) -> Result<(), DiscordError> {
        let of = format!("/channels/{channel}/messages");
        match messages {
            [] => return Ok(()),
            [one] => self.ask_for("DELETE", &format!("{of}/{one}"), None, Some(why)),
            many => {
                let many: Vec<String> = many.iter().map(ToString::to_string).collect();
                let body = json!({ "messages": many });
                self.ask_for("POST", &format!("{of}/bulk-delete"), Some(&body), Some(why))
            }
        }
        .map(|_| ())
    }

    /// Seconds that everyone waits between two messages in `channel`.
    pub(crate) fn slow(
        &self,
        channel: Snowflake,
        seconds: u64,
        why: &str,
    ) -> Result<(), DiscordError> {
        let body = json!({ "rate_limit_per_user": seconds });
        self.ask_for(
            "PATCH",
            &format!("/channels/{channel}"),
            Some(&body),
            Some(why),
        )
        .map(|_| ())
    }

    /// What `channel` allows everyone and denies them.
    pub(crate) fn everyone_in(&self, channel: Snowflake) -> Result<(u64, u64), DiscordError> {
        let channel = self.ask("GET", &format!("/channels/{channel}"), None)?;
        let everyone = self.guild.to_string();
        let rules = channel["permission_overwrites"].as_array();
        let rule = rules
            .into_iter()
            .flatten()
            .find(|rule| rule["id"] == *everyone);
        let bits = |rule: &Value, name: &str| {
            let bits = rule[name].as_str().and_then(|bits| bits.parse().ok());
            bits.ok_or_else(|| DiscordError::Down("a permission is no number".to_owned()))
        };
        rule.map_or(Ok((0, 0)), |rule| {
            Ok((bits(rule, "allow")?, bits(rule, "deny")?))
        })
    }

    pub(crate) fn set_everyone_in(
        &self,
        channel: Snowflake,
        (allow, deny): (u64, u64),
        why: &str,
    ) -> Result<(), DiscordError> {
        let path = format!("/channels/{channel}/permissions/{}", self.guild);
        if (allow, deny) == (0, 0) {
            return self.ask_for("DELETE", &path, None, Some(why)).map(|_| ());
        }
        let body = json!({ "type": 0, "allow": allow.to_string(), "deny": deny.to_string() });
        self.ask_for("PUT", &path, Some(&body), Some(why))
            .map(|_| ())
    }

    /// Writes to `user` alone; Discord refuses it when the user takes no messages from the server.
    pub(crate) fn tell(&self, user: Snowflake, text: &str) -> Result<(), DiscordError> {
        let body = json!({ "recipient_id": user.to_string() });
        let channel = self.ask("POST", "/users/@me/channels", Some(&body))?;
        let channel = channel["id"].as_str().and_then(|id| id.parse().ok());
        let channel = channel.ok_or_else(|| DiscordError::Down("no channel".to_owned()))?;
        self.post(channel, text)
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

    /// A member as Discord tells of it.
    pub(crate) fn member(&self, member: Snowflake) -> Result<Value, DiscordError> {
        let path = format!("/guilds/{}/members/{member}", self.guild);
        self.ask("GET", &path, None)
    }

    /// Everyone in the server, as Discord tells of them.
    pub(crate) fn members(&self) -> Result<Vec<Value>, DiscordError> {
        let mut all = Vec::new();
        let mut after = Snowflake(0);
        loop {
            let guild = self.guild;
            let path = format!("/guilds/{guild}/members?limit={MEMBERS_MAX}&after={after}");
            let Value::Array(page) = self.ask("GET", &path, None)? else {
                return Ok(all);
            };
            let last = page.last().and_then(|member| member["user"]["id"].as_str());
            let last = last.and_then(|id| id.parse().ok());
            let is_full = page.len() == MEMBERS_MAX;
            all.extend(page);
            match last {
                Some(last) if is_full => after = last,
                _ => return Ok(all),
            }
        }
    }

    /// Leaves `member` with `roles` and no others.
    pub(crate) fn keep_roles(
        &self,
        member: Snowflake,
        roles: &[Snowflake],
        why: &str,
    ) -> Result<(), DiscordError> {
        self.may_touch(member)?;
        let path = format!("/guilds/{}/members/{member}", self.guild);
        let roles: Vec<String> = roles.iter().map(ToString::to_string).collect();
        self.ask_for("PATCH", &path, Some(&json!({ "roles": roles })), Some(why))
            .map(|_| ())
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
