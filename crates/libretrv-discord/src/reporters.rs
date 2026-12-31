//! Gives a role to those who wrote enough forum posts with a tag, such as bug reports that were fixed, and shows who
//! wrote the most.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tracing::{info, warn};

use crate::config::{BoardConfig, ReportersConfig, Snowflake};
use crate::discord::{Discord, DiscordError, snowflakes};

pub struct Reporters {
    discord: Arc<Discord>,
    config: ReportersConfig,
}

impl Reporters {
    #[must_use]
    pub fn new(discord: Arc<Discord>, config: ReportersConfig) -> Self {
        Self { discord, config }
    }

    #[must_use]
    pub fn every(&self) -> Duration {
        Duration::from_secs(self.config.every_seconds)
    }

    /// Counts the posts and gives the role to each who has enough and is without it, and brings the board up to date.
    pub fn turn(&self) {
        if let Err(error) = self.give() {
            warn!(%error, "the reporters' role was not given to all");
        }
    }

    fn give(&self) -> Result<(), DiscordError> {
        let mut posts = BTreeMap::new();
        for post in self.discord.posts_of(self.config.forum)? {
            let tags = snowflakes(&post["applied_tags"]);
            let counts = tags.iter().any(|tag| self.config.tags.contains(tag));
            // A post that closes in between is in both lists.
            if counts && let Some(id) = post["id"].as_str() {
                posts.insert(id.to_owned(), post["owner_id"].clone());
            }
        }
        let mut written = BTreeMap::<Snowflake, u32>::new();
        for user in posts
            .values()
            .filter_map(|user| user.as_str()?.parse().ok())
        {
            *written.entry(user).or_insert(0) += 1;
        }
        let mut roles = BTreeMap::<Snowflake, _>::new();
        for member in self.discord.members()? {
            let id = member["user"]["id"].as_str().and_then(|id| id.parse().ok());
            if let Some(id) = id
                && member["user"]["bot"] != true
            {
                roles.insert(id, snowflakes(&member["roles"]));
            }
        }
        // Who left the server neither gets the role nor stands on the board.
        written.retain(|user, _| roles.contains_key(user));
        let role = self.config.role;
        for (&user, &count) in &written {
            let has = roles[&user].contains(&role);
            if count >= self.config.posts && !has && !self.discord.protects(user) {
                self.discord.set_role(user, role, true)?;
                info!(%user, count, "gave the reporters' role");
            }
        }
        match &self.config.board {
            Some(board) => {
                let mut counts: BTreeMap<_, _> = written
                    .iter()
                    .map(|(&user, &count)| (user, (count, 0)))
                    .collect();
                for (&user, &exploits) in &board.exploits {
                    if roles.contains_key(&user) {
                        counts.entry(user).or_insert((0, 0)).1 = exploits;
                    }
                }
                self.show(board, &counts)
            }
            None => Ok(()),
        }
    }

    /// Keeps the bot's one message in the board's channel right.
    fn show(
        &self,
        board: &BoardConfig,
        counts: &BTreeMap<Snowflake, (u32, u32)>,
    ) -> Result<(), DiscordError> {
        let said = json!({
            "embeds": [{ "title": board.title, "description": places(board, counts), "color": board.color }],
            "allowed_mentions": { "parse": [] },
        });
        let messages = self.discord.last_messages(board.channel)?;
        let own = messages.iter().find(|message| {
            let by = message["author"]["id"].as_str();
            by.and_then(|id| id.parse().ok())
                .is_some_and(|id| self.discord.is_self(id))
        });
        let Some(own) = own else {
            return self.discord.post_made(board.channel, &said);
        };
        let (old, new) = (&own["embeds"][0], &said["embeds"][0]);
        if ["title", "description", "color"]
            .iter()
            .all(|part| old[part] == new[part])
        {
            return Ok(());
        }
        let Some(id) = own["id"].as_str().and_then(|id| id.parse().ok()) else {
            return Ok(());
        };
        self.discord.edit_message(board.channel, id, &said)
    }
}

/// The board's text, from each user's posts and exploits; those with as many of both together share a place.
fn places(board: &BoardConfig, counts: &BTreeMap<Snowflake, (u32, u32)>) -> String {
    let total = |&(posts, exploits): &(u32, u32)| posts.saturating_add(exploits);
    let mut order: Vec<_> = counts.iter().collect();
    order.sort_by_key(|&(user, count)| (Reverse(total(count)), *user));
    let mut lines = vec![board.text.clone(), String::new()];
    for (user, count) in order.iter().take(board.places) {
        let place = 1 + order
            .iter()
            .filter(|(_, more)| total(more) > total(count))
            .count();
        let shown = match place {
            1 => "\u{1f947}".to_owned(),
            2 => "\u{1f948}".to_owned(),
            3 => "\u{1f949}".to_owned(),
            place => format!("**{place}.**"),
        };
        let (posts, exploits) = count;
        let starred = match exploits {
            0 => String::new(),
            exploits => format!(" | **{exploits}** \u{2b50}"),
        };
        lines.push(format!("{shown} <@{user}> **{posts}**{starred}"));
    }
    lines.join("\n")
}
