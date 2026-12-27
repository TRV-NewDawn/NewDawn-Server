//! The slash commands and what they answer.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tracing::{info, warn};

use crate::card::{Card, Reply, pages};
use crate::config::Snowflake;
use crate::discord::Discord;
use crate::links::Links;
use crate::lock;
use crate::moderation::Moderation;
use crate::text::{MESSAGE_MAX, clock, messages, moment, number, plain, plain_to};
use crate::tickets::{self, Tickets};
use crate::trove::{Trove, TroveError, encoded};

/// Commands worked on at once; past that a user is told nothing, and Discord says that the bot did not answer.
const AT_ONCE: usize = 16;

/// Commands of one user in a minute.
const PER_MINUTE: usize = 10;
const MINUTE: Duration = Duration::from_secs(60);

/// Lines of an answer.
const LISTED: usize = 10;

/// Characters shown of what an event is.
const ABOUT_MAX: usize = 150;

/// Characters that one types for a command.
const TYPED_MAX: usize = 60;

/// Suggestions that Discord takes.
const SUGGESTED: usize = 25;
/// Players that the API finds at most, and the letters it wants.
const FOUND: usize = 20;
const LETTERS: usize = 3;
/// Pages of the Marketplace that are looked through for suggestions, each of 100.
const MARKET_PAGES: u64 = 3;

const DOWN: &str = "The server does not answer right now; try again in a while.";

/// The commands there are.
pub const NAMES: [&str; 7] = [
    "player", "price", "event", "top", "status", "link", "unlink",
];

/// The commands of `chosen` as Discord is told of them; the others are gone from the server.
#[must_use]
pub fn described(chosen: &[String]) -> Value {
    let text = |name: &str, about: &str, required: bool| json!({ "type": 3, "name": name, "description": about, "required": required, "max_length": TYPED_MAX, "autocomplete": true });
    let command = |name: &str, about: &str, options: Vec<Value>| json!({ "type": 1, "name": name, "description": about, "options": options });
    let all = [
        command(
            "player",
            "Shows a player whose profile is public, or your own once you linked it.",
            vec![text("name", "The player's name in game", false)],
        ),
        command(
            "price",
            "Shows what the Marketplace asks for an item.",
            vec![text("item", "The item's name, or a part of it", true)],
        ),
        command(
            "event",
            "Shows the events that are on or start within a week.",
            vec![],
        ),
        command(
            "top",
            "Shows the first places of a leaderboard.",
            vec![text(
                "board",
                "The leaderboard's name, or a part of it",
                false,
            )],
        ),
        command(
            "status",
            "Shows whether the server works and how many play.",
            vec![],
        ),
        command("link", "Links your Discord account to your player.", vec![]),
        command("unlink", "Ends the link to your player.", vec![]),
    ];
    let is_chosen = |command: &Value| chosen.iter().any(|name| command["name"] == **name);
    all.into_iter().filter(is_chosen).collect()
}

pub struct Commands {
    discord: Arc<Discord>,
    trove: Arc<Trove>,
    links: Arc<Links>,
    moderation: Option<Moderation>,
    tickets: Option<Tickets>,
    working: AtomicUsize,
    asked: Mutex<HashMap<Snowflake, Vec<Instant>>>,
}

fn sorry(error: &TroveError) -> String {
    match error {
        TroveError::Missing => "There is no such thing.",
        TroveError::Off => "The server has this part of its API off.",
        TroveError::TooMany => "Too many people asked at once; try again in a minute.",
        TroveError::Down | TroveError::Refused(_) => DOWN,
    }
    .to_owned()
}

fn text_of<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_default()
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value["items"].as_array().into_iter().flatten()
}

/// `lines` as one message.
fn whole(lines: &[String]) -> String {
    messages(lines).swap_remove(0)
}

impl Commands {
    #[must_use]
    pub fn new(discord: Arc<Discord>, trove: Arc<Trove>, links: Arc<Links>) -> Self {
        Self {
            discord,
            trove,
            links,
            moderation: None,
            tickets: None,
            working: AtomicUsize::new(0),
            asked: Mutex::default(),
        }
    }

    /// Answers the staff's commands too.
    #[must_use]
    pub fn with_moderation(mut self, moderation: Option<Moderation>) -> Self {
        self.moderation = moderation;
        self
    }

    /// Opens and closes tickets too.
    #[must_use]
    pub fn with_tickets(mut self, tickets: Option<Tickets>) -> Self {
        self.tickets = tickets;
        self
    }

    /// Answers `interaction` on a thread of its own.
    pub fn take(self: &Arc<Self>, interaction: Value) {
        if self.working.fetch_add(1, Ordering::Relaxed) >= AT_ONCE {
            self.working.fetch_sub(1, Ordering::Relaxed);
            warn!("a command was left unanswered: too many at once");
            return;
        }
        let commands = Arc::clone(self);
        std::thread::spawn(move || {
            commands.respond(&interaction);
            commands.working.fetch_sub(1, Ordering::Relaxed);
        });
    }

    fn respond(&self, interaction: &Value) {
        let guild = text_of(interaction, "guild_id").parse().ok();
        let user = text_of(&interaction["member"]["user"], "id").parse::<Snowflake>();
        let (id, key) = (text_of(interaction, "id"), text_of(interaction, "token"));
        // Both are parts of addresses.
        let safe = |part: &str| {
            let breaks =
                |c: char| !c.is_ascii_graphic() || matches!(c, '/' | '\\' | '?' | '#' | '%');
            !part.is_empty() && !part.contains("..") && !part.contains(breaks)
        };
        let Ok(user) = user else {
            warn!("an interaction of nobody in the server was left out");
            return;
        };
        let kind = interaction["type"].as_u64();
        if !matches!(kind, Some(2..=5)) || guild != Some(self.discord.guild()) {
            warn!("an interaction that is no command of this server was left out");
            return;
        }
        if !safe(id) || !safe(key) {
            warn!("a command was left out: its id or key cannot be part of an address");
            return;
        }
        match kind {
            Some(3) if text_of(&interaction["data"], "custom_id").starts_with(tickets::MARK) => {
                return self.ticket(user, id, key, interaction);
            }
            Some(3) => return self.turn(user, id, key, interaction),
            Some(5) => return self.send_ticket(user, id, key, &interaction["data"]),
            Some(4) => return self.suggest(id, key, &interaction["data"]),
            _ => {}
        }
        let name = text_of(&interaction["data"], "name").to_owned();
        let options = interaction["data"]["options"].as_array();
        let option = options.and_then(|options| options.first());
        let typed = option.map(|option| text_of(option, "value").trim().to_owned());
        let moderation = self.moderation.as_ref().filter(|of| of.has(&name));
        let private = moderation.is_some() || matches!(name.as_str(), "link" | "unlink");
        if let Err(error) = self.discord.hold_on(id, key, private) {
            warn!(command = name, %error, "a command was not answered");
            return;
        }
        let reply = if let Some(moderation) = moderation {
            moderation.run(user, &name, interaction).into()
        } else if self.passes(user) {
            self.answer(user, &name, typed.as_deref().unwrap_or_default(), key)
        } else {
            "You asked many times; wait a minute.".into()
        };
        match self.discord.answer(key, &reply) {
            Ok(()) => info!(command = name, "answered"),
            Err(error) => warn!(command = name, %error, "a command was not answered"),
        }
    }

    /// Counts a command of `user`; whether it is within its limit.
    fn passes(&self, user: Snowflake) -> bool {
        let now = Instant::now();
        let mut asked = lock(&self.asked);
        asked.retain(|_, times| {
            times.retain(|at| now.duration_since(*at) < MINUTE);
            !times.is_empty()
        });
        let times = asked.entry(user).or_default();
        times.push(now);
        times.len() <= PER_MINUTE
    }

    /// Shows the form of a ticket, or closes one.
    fn ticket(&self, user: Snowflake, id: &str, key: &str, interaction: &Value) {
        let Some(tickets) = &self.tickets else {
            return;
        };
        let form = tickets.form(text_of(&interaction["data"], "custom_id"));
        let answered = match &form {
            Some(form) => self.discord.show_form(id, key, form),
            None => self.discord.pressed(id, key),
        };
        if let Err(error) = answered {
            warn!(%error, "a button was not answered");
            return;
        }
        if form.is_none() && self.passes(user) {
            tickets.close(user, interaction);
        }
    }

    fn send_ticket(&self, user: Snowflake, id: &str, key: &str, data: &Value) {
        let Some(tickets) = &self.tickets else {
            return;
        };
        if let Err(error) = self.discord.hold_on(id, key, true) {
            warn!(%error, "a form was not answered");
            return;
        }
        let reply = if self.passes(user) {
            tickets.open(user, data)
        } else {
            "You asked many times; wait a minute.".into()
        };
        if let Err(error) = self.discord.answer(key, &reply) {
            warn!(%error, "a form was not answered");
        }
    }

    /// Turns the page of an answer, for whoever presses its button.
    fn turn(&self, user: Snowflake, id: &str, key: &str, interaction: &Value) {
        if let Err(error) = self.discord.pressed(id, key) {
            warn!(%error, "a button was not answered");
            return;
        }
        if !self.passes(user) {
            return;
        }
        let pressed = text_of(&interaction["data"], "custom_id");
        let mut parts = pressed.splitn(3, ':');
        let (of, page, what) = (parts.next(), parts.next(), parts.next());
        let page = page.and_then(|page| page.parse::<u64>().ok());
        let (Some(of), Some(page @ 1..), Some(what)) = (of, page, what) else {
            return;
        };
        let turned = match (of, what.parse()) {
            ("top", Ok(board)) => self.places(board, page),
            ("price", _) => self.price(what, page),
            _ => return,
        };
        // An answer that is there is better than one about what went wrong.
        match turned {
            Ok(reply) => {
                if let Err(error) = self.discord.answer(key, &reply) {
                    warn!(%error, "a page was not turned");
                }
            }
            Err(error) => warn!(%error, "a page was not turned"),
        }
    }

    /// Offers what one who is typing may mean.
    fn suggest(&self, id: &str, key: &str, data: &Value) {
        let options = data["options"].as_array().into_iter().flatten();
        let typed = options
            .filter(|option| option["focused"] == true)
            .map(|option| text_of(option, "value").trim().to_lowercase())
            .next()
            .unwrap_or_default();
        let known = match text_of(data, "name") {
            "top" => self.board_names(),
            "price" => self.item_names(),
            "player" => self.player_names(&typed),
            _ => Ok(Vec::new()),
        };
        let known = known.unwrap_or_default();
        let chosen = suggestions(known, &typed);
        if let Err(error) = self.discord.suggest(id, key, &chosen) {
            warn!(%error, "nothing was suggested");
        }
    }

    fn board_names(&self) -> Result<Vec<String>, TroveError> {
        let boards = self.trove.public("boards")?;
        let boards = boards["boards"].as_array().into_iter().flatten();
        Ok(boards
            .map(|board| text_of(board, "name").to_owned())
            .collect())
    }

    fn item_names(&self) -> Result<Vec<String>, TroveError> {
        let mut names = Vec::new();
        for page in 1..=MARKET_PAGES {
            let found = self
                .trove
                .public(&format!("market?per_page=100&page={page}"))?;
            names.extend(items(&found).map(|price| text_of(price, "name").to_owned()));
            if page * 100 >= found["total"].as_u64().unwrap_or_default() {
                break;
            }
        }
        Ok(names)
    }

    /// The players with a public profile whose name starts with `typed`. All that start with the same letters are asked
    /// for once, unless there are more than the API tells.
    fn player_names(&self, typed: &str) -> Result<Vec<String>, TroveError> {
        let first: String = typed.chars().take(LETTERS).collect();
        if first.chars().count() < LETTERS {
            return Ok(Vec::new());
        }
        let find = |start: &str| {
            self.trove
                .public(&format!("players?name={}", encoded(start)))
        };
        let mut found = find(&first)?;
        if items(&found).count() >= FOUND && first != typed {
            found = find(typed)?;
        }
        Ok(items(&found)
            .map(|player| text_of(player, "name").to_owned())
            .collect())
    }

    fn answer(&self, user: Snowflake, name: &str, typed: &str, key: &str) -> Reply {
        let answer = match name {
            "player" => self.player(user, typed),
            "price" => self.price(typed, 1),
            "event" => self.events(),
            "top" => self.top(typed),
            "status" => self.status(),
            "link" => return Links::begin(&self.links, user, key).into(),
            "unlink" => return self.links.unlink(user).into(),
            _ => return "This command is gone.".into(),
        };
        answer.unwrap_or_else(|error| sorry(&error).into())
    }

    fn player(&self, user: Snowflake, name: &str) -> Result<Reply, TroveError> {
        let path = if name.is_empty() {
            let linked = match self.links.account_of(user) {
                Some(account) => Some(account),
                None => self.trove.connected(user)?,
            };
            let Some(account) = linked else {
                return Ok("Give a player's name, or link your own player with /link.".into());
            };
            format!("players/by-id/{account}")
        } else {
            format!("players/{}", encoded(name))
        };
        let player = match self.trove.public(&path) {
            Err(TroveError::Missing) if name.is_empty() => {
                return Ok(
                    "Your profile is private; you can show it under Privacy on the account page."
                        .into(),
                );
            }
            Err(TroveError::Missing) => {
                return Ok(
                    format!("There is no player {} with a public profile.", plain(name)).into(),
                );
            }
            player => player?,
        };
        let mastery = |of: &str| number(player["mastery"][of].as_f64().unwrap_or_default());
        let mut lines = vec![format!(
            "Mastery **{}**, Geode mastery **{}**, battle mastery **{}**",
            mastery("trv"),
            mastery("geode"),
            mastery("battle")
        )];
        if let Some(rank) = player["power_rank"].as_f64() {
            lines.push(format!("Power rank **{}**", number(rank)));
        }
        if let Some(club) = player["club"]["name"].as_str() {
            lines.push(format!("Club: {}", plain(club)));
        }
        let mut classes: Vec<&Value> = player["classes"].as_array().into_iter().flatten().collect();
        classes.sort_by_key(|class| {
            let of = |name: &str| class[name].as_i64().unwrap_or_default();
            std::cmp::Reverse((of("power_rank"), of("level")))
        });
        if !classes.is_empty() {
            lines.push("**Classes**".to_owned());
        }
        for class in classes.into_iter().take(LISTED) {
            let level = class["level"].as_i64().unwrap_or_default();
            lines.push(format!(
                "- {} level {level}",
                plain(text_of(class, "class"))
            ));
        }
        Ok(Reply::Card(Card {
            title: plain(text_of(&player, "name")),
            text: whole(&lines),
            ..Card::default()
        }))
    }

    fn price(&self, item: &str, page: u64) -> Result<Reply, TroveError> {
        if item.is_empty() {
            return Ok("Give an item's name.".into());
        }
        let found = self.trove.public(&format!(
            "market?per_page={LISTED}&page={page}&name={}",
            encoded(item)
        ))?;
        let lines: Vec<String> = items(&found)
            .map(|price| {
                let name = |of: &str, else_of: &str| {
                    plain(
                        price[of]
                            .as_str()
                            .unwrap_or_else(|| text_of(price, else_of)),
                    )
                };
                let each = |of: &str| number(price[of].as_f64().unwrap_or_default());
                format!(
                    "**{}**: from {} {} each, {} on average, {} for sale",
                    name("name", "item"),
                    each("lowest_each"),
                    name("currency_name", "currency"),
                    each("average_each"),
                    each("count"),
                )
            })
            .collect();
        if lines.is_empty() {
            return Ok(format!("Nobody sells {} right now.", plain(item)).into());
        }
        let total = found["total"].as_u64().unwrap_or_default();
        let (pages, footer) = pages(page, LISTED as u64, total, |page| {
            format!("price:{page}:{item}")
        });
        Ok(Reply::Card(Card {
            title: format!("Marketplace: {}", plain(item)),
            text: whole(&lines),
            footer,
            pages,
            red: false,
        }))
    }

    fn events(&self) -> Result<Reply, TroveError> {
        let found = self.trove.public("events?days=7&per_page=20")?;
        let list = |on: bool| -> Vec<String> {
            let events = items(&found).filter(|event| (event["on"] == true) == on);
            let lines = events.filter_map(|event| {
                let name = plain(event["name"].as_str()?);
                let at = |of: &str| event[of].as_str().and_then(moment);
                let when = match (on, at("starts_at"), at("ends_at")) {
                    (true, _, Some(end)) => format!("until {end}"),
                    (true, _, None) => String::new(),
                    (false, Some(start), Some(end)) => format!("{start} to {end}"),
                    (false, Some(start), None) => format!("from {start}"),
                    (false, None, _) => return None,
                };
                let about = event["description"].as_str().unwrap_or_default();
                let about = plain_to(about, ABOUT_MAX);
                let parts = [format!("**{name}**"), when, about];
                let parts = parts.into_iter().filter(|part| !part.is_empty());
                Some(parts.collect::<Vec<_>>().join("\n"))
            });
            lines.take(LISTED).collect()
        };
        let (on, next) = (list(true), list(false));
        if on.is_empty() && next.is_empty() {
            return Ok("Nothing is on or starts within a week.".into());
        }
        let mut lines = Vec::new();
        for (heading, events) in [("## On now", on), ("## Next", next)] {
            if !events.is_empty() {
                lines.push(heading.to_owned());
                lines.extend(events);
            }
        }
        Ok(Reply::Card(Card {
            title: "Events".to_owned(),
            text: whole(&lines),
            ..Card::default()
        }))
    }

    fn top(&self, typed: &str) -> Result<Reply, TroveError> {
        let boards = self.trove.public("boards")?;
        let boards: Vec<&Value> = boards["boards"].as_array().into_iter().flatten().collect();
        let wanted = typed.to_lowercase();
        let named = |board: &&&Value| text_of(board, "name").to_lowercase() == wanted;
        let holds = |board: &&&Value| text_of(board, "name").to_lowercase().contains(&wanted);
        let found: Vec<&&Value> = match boards.iter().find(named) {
            Some(board) => vec![board],
            None => boards.iter().filter(holds).collect(),
        };
        match found[..] {
            [] if typed.is_empty() => Ok("There are no leaderboards.".into()),
            [] => Ok(format!("There is no leaderboard {}.", plain(typed)).into()),
            [board] => self.places(board["id"].as_i64().ok_or(TroveError::Down)?, 1),
            _ => {
                let mut said = "Which one? ".to_owned();
                for (at, board) in found.iter().enumerate() {
                    let name = plain(text_of(board, "name"));
                    if said.chars().count() + name.chars().count() + 8 > MESSAGE_MAX {
                        said.push_str(" ...");
                        break;
                    }
                    said.push_str(if at == 0 { "" } else { ", " });
                    said.push_str(&name);
                }
                Ok(said.into())
            }
        }
    }

    /// A page of the leaderboard `id`.
    fn places(&self, id: i64, page: u64) -> Result<Reply, TroveError> {
        let ranking = self
            .trove
            .public(&format!("boards/{id}?per_page={LISTED}&page={page}"))?;
        let board = &ranking["board"];
        let timed = board["lowest_first"] == true;
        let mut lines: Vec<String> = items(&ranking)
            .map(|row| {
                let score = row["score"].as_f64().unwrap_or_default();
                format!(
                    "{}\\. **{}**: {}",
                    row["position"].as_i64().unwrap_or_default(),
                    plain(row["name"].as_str().unwrap_or("someone")),
                    if timed { clock(score) } else { number(score) },
                )
            })
            .collect();
        if lines.is_empty() {
            lines.push("Nobody is on it yet.".to_owned());
        }
        if let Some(end) = ranking["period_ends_at"].as_str().and_then(moment) {
            lines.push(format!("Starts again {end}"));
        }
        let total = ranking["total"].as_u64().unwrap_or_default();
        let (pages, footer) = pages(page, LISTED as u64, total, |page| {
            format!("top:{page}:{id}")
        });
        Ok(Reply::Card(Card {
            title: plain(text_of(board, "name")),
            text: whole(&lines),
            footer,
            pages,
            red: false,
        }))
    }

    fn status(&self) -> Result<Reply, TroveError> {
        let status = match self.trove.public("status") {
            Err(TroveError::Down) => {
                return Ok(Reply::Card(Card {
                    title: "The server does not answer".to_owned(),
                    text: "Try again in a while.".to_owned(),
                    red: true,
                    ..Card::default()
                }));
            }
            status => status?,
        };
        let parts = match self.trove.public("status/parts") {
            Err(TroveError::Missing | TroveError::Off) => None,
            parts => Some(parts?),
        };
        let mut lines = Vec::new();
        let mut broken = false;
        let known = parts.as_ref().and_then(|parts| parts["parts"].as_array());
        for part in known.into_iter().flatten() {
            let name = text_of(part, "part");
            if !self.discord.shows(name) {
                continue;
            }
            let name = match name {
                "game" => "The game",
                "sign_in" => "Signing in",
                "downloads" => "Downloading",
                "mail" => "Mail",
                _ => continue,
            };
            lines.push(match text_of(part, "state") {
                "up" => format!("\u{1f7e2} {name} works"),
                "down" => {
                    broken = true;
                    let since = part["since"].as_str().and_then(moment);
                    let since = since.map_or_else(String::new, |since| format!(" since {since}"));
                    format!("\u{1f534} {name} does not work{since}")
                }
                _ => format!("\u{26aa} {name} could not be checked"),
            });
        }
        let online = status["players_online"].as_f64().unwrap_or_default();
        lines.push(format!("Players online: **{}**", number(online)));
        if let Some(since) = status["started_at"].as_str().and_then(moment) {
            lines.push(format!("Running since {since}"));
        }
        let name = plain(text_of(&status, "name"));
        Ok(Reply::Card(Card {
            title: if broken {
                format!("Something is wrong with {name}")
            } else {
                format!("{name} is up")
            },
            text: whole(&lines),
            footer: format!("Build {}", text_of(&status, "build")),
            red: broken,
            pages: None,
        }))
    }
}

/// Those of `known` that `typed`, in small letters, may mean: first the ones that start with it.
fn suggestions(known: Vec<String>, typed: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut fit: Vec<(bool, String)> = known
        .into_iter()
        .filter(|name| !name.is_empty() && name.chars().count() <= TYPED_MAX)
        .filter_map(|name| {
            let small = name.to_lowercase();
            let fits = small.contains(typed) && seen.insert(small.clone());
            fits.then(|| (!small.starts_with(typed), name))
        })
        .collect();
    fit.sort();
    let fit = fit.into_iter().map(|(_, name)| name);
    fit.take(SUGGESTED).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestions_start_with_what_was_typed_and_come_once() {
        let known = ["Zq Ore", "Old Zq", "Other", "zq ore", ""].map(str::to_owned);
        assert_eq!(suggestions(known.to_vec(), "zq"), ["Zq Ore", "Old Zq"]);
        let many = (0..90).map(|n| format!("Zq {n}")).collect();
        assert_eq!(suggestions(many, "").len(), SUGGESTED);
        assert!(suggestions(vec!["x".repeat(61)], "x").is_empty());
    }
}
