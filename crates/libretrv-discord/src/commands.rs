//! The slash commands and what they answer.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tracing::{info, warn};

use crate::config::Snowflake;
use crate::discord::Discord;
use crate::links::Links;
use crate::lock;
use crate::moderation::Moderation;
use crate::text::{MESSAGE_MAX, messages, moment, number, plain};
use crate::trove::{Trove, TroveError, encoded};

/// Commands worked on at once; past that a user is told nothing, and Discord says that the bot did not answer.
const AT_ONCE: usize = 16;

/// Commands of one user in a minute.
const PER_MINUTE: usize = 10;
const MINUTE: Duration = Duration::from_secs(60);

/// Lines of an answer.
const LISTED: usize = 10;

const DOWN: &str = "The server does not answer right now; try again in a while.";

/// The commands there are.
pub const NAMES: [&str; 6] = ["player", "price", "event", "top", "link", "unlink"];

/// The commands of `chosen` as Discord is told of them; the others are gone from the server.
#[must_use]
pub fn described(chosen: &[String]) -> Value {
    let text = |name: &str, about: &str, required: bool| json!({ "type": 3, "name": name, "description": about, "required": required, "max_length": 60 });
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
        if interaction["type"] != 2 || guild != Some(self.discord.guild()) {
            warn!("an interaction that is no command of this server was left out");
            return;
        }
        if !safe(id) || !safe(key) {
            warn!("a command was left out: its id or key cannot be part of an address");
            return;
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
        let text = if let Some(moderation) = moderation {
            moderation.run(user, &name, interaction)
        } else if self.passes(user) {
            self.answer(user, &name, typed.as_deref().unwrap_or_default(), key)
        } else {
            "You asked many times; wait a minute.".to_owned()
        };
        match self.discord.answer(key, &text) {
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

    fn answer(&self, user: Snowflake, name: &str, typed: &str, key: &str) -> String {
        let answer = match name {
            "player" => self.player(user, typed),
            "price" => self.price(typed),
            "event" => self.events(),
            "top" => self.top(typed),
            "link" => return Links::begin(&self.links, user, key),
            "unlink" => return self.links.unlink(user),
            _ => return "This command is gone.".to_owned(),
        };
        answer.unwrap_or_else(|error| sorry(&error))
    }

    fn player(&self, user: Snowflake, name: &str) -> Result<String, TroveError> {
        let path = if name.is_empty() {
            let Some(account) = self.links.account_of(user) else {
                return Ok("Give a player's name, or link your own player with /link.".to_owned());
            };
            format!("players/by-id/{account}")
        } else {
            format!("players/{}", encoded(name))
        };
        let player = match self.trove.public(&path) {
            Err(TroveError::Missing) if name.is_empty() => {
                return Ok(
                    "Your profile is private; you can show it under Privacy on the account page."
                        .to_owned(),
                );
            }
            Err(TroveError::Missing) => {
                return Ok(format!(
                    "There is no player {} with a public profile.",
                    plain(name)
                ));
            }
            player => player?,
        };
        let mastery = |of: &str| player["mastery"][of].as_i64().unwrap_or_default();
        let mut lines = vec![
            format!("**{}**", plain(text_of(&player, "name"))),
            format!(
                "Mastery {}, Geode mastery {}, battle mastery {}",
                mastery("trv"),
                mastery("geode"),
                mastery("battle")
            ),
        ];
        if let Some(rank) = player["power_rank"].as_f64() {
            lines.push(format!("Power rank {}", number(rank)));
        }
        if let Some(club) = player["club"]["name"].as_str() {
            lines.push(format!("Club: {}", plain(club)));
        }
        let mut classes: Vec<&Value> = player["classes"].as_array().into_iter().flatten().collect();
        classes.sort_by_key(|class| {
            let of = |name: &str| class[name].as_i64().unwrap_or_default();
            std::cmp::Reverse((of("power_rank"), of("level")))
        });
        for class in classes.into_iter().take(LISTED) {
            let level = class["level"].as_i64().unwrap_or_default();
            lines.push(format!(
                "- {} level {level}",
                plain(text_of(class, "class"))
            ));
        }
        Ok(whole(&lines))
    }

    fn price(&self, item: &str) -> Result<String, TroveError> {
        if item.is_empty() {
            return Ok("Give an item's name.".to_owned());
        }
        let found = self
            .trove
            .public(&format!("market?per_page={LISTED}&name={}", encoded(item)))?;
        let mut lines: Vec<String> = items(&found)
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
            return Ok(format!("Nobody sells {} right now.", plain(item)));
        }
        more(&found, lines.len(), &mut lines);
        Ok(whole(&lines))
    }

    fn events(&self) -> Result<String, TroveError> {
        let found = self.trove.public("events?days=7&per_page=20")?;
        let lines = items(&found).filter_map(|event| {
            let name = plain(event["name"].as_str()?);
            let at = |of: &str| event[of].as_str().and_then(moment);
            Some(
                match (event["on"] == true, at("starts_at"), at("ends_at")) {
                    (true, _, Some(end)) => format!("**{name}** is on until {end}"),
                    (true, _, None) => format!("**{name}** is on"),
                    (false, Some(start), Some(end)) => format!("**{name}** from {start} to {end}"),
                    (false, Some(start), None) => format!("**{name}** from {start}"),
                    (false, None, _) => return None,
                },
            )
        });
        let lines: Vec<String> = lines.take(LISTED).collect();
        if lines.is_empty() {
            return Ok("Nothing is on or starts within a week.".to_owned());
        }
        Ok(whole(&lines))
    }

    fn top(&self, typed: &str) -> Result<String, TroveError> {
        let boards = self.trove.public("boards")?;
        let boards: Vec<&Value> = boards["boards"].as_array().into_iter().flatten().collect();
        let wanted = typed.to_lowercase();
        let named = |board: &&&Value| text_of(board, "name").to_lowercase() == wanted;
        let holds = |board: &&&Value| text_of(board, "name").to_lowercase().contains(&wanted);
        let found: Vec<&&Value> = match boards.iter().find(named) {
            Some(board) => vec![board],
            None => boards.iter().filter(holds).collect(),
        };
        let board = match found[..] {
            [] if typed.is_empty() => return Ok("There are no leaderboards.".to_owned()),
            [] => return Ok(format!("There is no leaderboard {}.", plain(typed))),
            [board] => board,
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
                return Ok(said);
            }
        };
        let id = board["id"].as_i64().ok_or(TroveError::Down)?;
        let ranking = self
            .trove
            .public(&format!("boards/{id}?per_page={LISTED}"))?;
        let mut lines = vec![format!("**{}**", plain(text_of(board, "name")))];
        lines.extend(items(&ranking).map(|row| {
            format!(
                "{}\\. {}: {}",
                row["position"].as_i64().unwrap_or_default(),
                plain(row["name"].as_str().unwrap_or("someone")),
                number(row["score"].as_f64().unwrap_or_default()),
            )
        }));
        if lines.len() == 1 {
            lines.push("Nobody is on it yet.".to_owned());
        }
        Ok(whole(&lines))
    }
}

/// Says how many of `found` are not among the `shown`.
fn more(found: &Value, shown: usize, lines: &mut Vec<String>) {
    let total = found["total"].as_u64().unwrap_or_default();
    let left = total.saturating_sub(shown as u64);
    if left > 0 {
        lines.push(format!("and {left} more; give more of the name"));
    }
}
