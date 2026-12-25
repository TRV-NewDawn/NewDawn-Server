//! What happens on the server, told to the staff in their channel.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tracing::{info, warn};

use crate::config::AlertsConfig;
use crate::discord::Discord;
use crate::state::State;
use crate::text::{messages, moment, plain};
use crate::trove::{Trove, TroveError};

/// Reads without an answer until the staff is told that the server is gone.
const GONE_AFTER: u32 = 3;

pub struct Alerts {
    discord: Arc<Discord>,
    trove: Arc<Trove>,
    state: Arc<State>,
    config: AlertsConfig,
    unanswered: u32,
    told_gone: bool,
}

impl Alerts {
    #[must_use]
    pub fn new(
        discord: Arc<Discord>,
        trove: Arc<Trove>,
        state: Arc<State>,
        config: AlertsConfig,
    ) -> Self {
        Self {
            discord,
            trove,
            state,
            config,
            unanswered: 0,
            told_gone: false,
        }
    }

    #[must_use]
    pub fn every(&self) -> Duration {
        Duration::from_secs(self.config.every_seconds)
    }

    fn tells(&self, kind: &str) -> bool {
        self.config.kinds.iter().any(|told| told == kind)
    }

    /// Posts `text`; whether it arrived.
    fn post(&self, text: &str) -> bool {
        let posted = self.discord.post(self.config.channel, text);
        if let Err(error) = &posted {
            warn!(%error, "an alert was not posted");
        }
        posted.is_ok()
    }

    fn move_on(&self, cursor: i64) {
        if let Err(error) = self.state.change(|kept| kept.cursor = Some(cursor)) {
            warn!(%error, "where the feed stands was not written");
        }
    }

    /// Reads the feed once and tells what is new. What Discord does not take waits for the next turn.
    pub fn turn(&mut self) {
        let cursor = self.state.read().cursor;
        let page = match self.trove.events(cursor) {
            Ok(page) => page,
            Err(error) => return self.unanswered(&error),
        };
        self.unanswered = 0;
        if self.told_gone && self.post("The server answers again.") {
            self.told_gone = false;
        }
        let (Some(next), Some(newest)) = (page["next"].as_i64(), page["newest"].as_i64()) else {
            warn!("the feed's answer is not one");
            return;
        };
        if cursor.is_some_and(|cursor| cursor > newest) {
            warn!("the server's events start again; those before now are not told");
            return self.move_on(newest);
        }
        let mut told = Vec::new();
        for event in page["events"].as_array().into_iter().flatten() {
            let kind = event["kind"].as_str().unwrap_or_default();
            if self.tells(kind)
                && let Some(line) = line(kind, event)
            {
                told.push((event["id"].as_i64().unwrap_or_default(), line));
            }
        }
        while !told.is_empty() {
            let lines: Vec<String> = told.iter().map(|(_, line)| line.clone()).collect();
            let text = &messages(&lines)[0];
            if !self.post(text) {
                return;
            }
            let sent = text.lines().count();
            let last = told.drain(..sent).next_back();
            if let Some((id, _)) = last {
                self.move_on(id);
            }
        }
        if cursor != Some(next) {
            self.move_on(next);
        }
        if cursor.is_none() {
            info!("the feed is followed from here on");
        }
    }

    fn unanswered(&mut self, error: &TroveError) {
        warn!(%error, "the feed was not read");
        if *error != TroveError::Down {
            return;
        }
        self.unanswered += 1;
        let gone = self.unanswered >= GONE_AFTER && !self.told_gone;
        if gone && self.tells("server_down") {
            self.told_gone = self.post("The server does not answer.");
        }
    }
}

/// What `event` of the kind `kind` is called; `None` for a kind without words.
fn line(kind: &str, event: &Value) -> Option<String> {
    let details = &event["details"];
    let word = |name: &str| details[name].as_str().unwrap_or_default();
    let player = &event["player"];
    let who = match (player["name"].as_str(), player["id"].as_i64()) {
        (Some(name), Some(id)) => format!("**{}** (account {id})", plain(name)),
        (None, Some(id)) => format!("Account {id}"),
        _ => "Someone".to_owned(),
    };
    let until = details["until"].as_str().and_then(moment);
    let until = until.map_or_else(
        || "with no end set".to_owned(),
        |until| format!("until {until}"),
    );
    Some(match kind {
        "sign_up" => format!("{who} signed up."),
        "sign_up_waiting" => format!("{who} signed up and waits for approval."),
        "new_device" => format!("{who} signed in from a new device."),
        "disowned" => {
            format!("{who} said that a sign-in was not theirs, and everyone was signed out.")
        }
        "banned" => format!("{who} was banned {until}."),
        "muted" => format!("{who} was muted {until}."),
        "trade_blocked" => format!("{who} was kept from trading {until}."),
        "denied" if player.is_null() => format!("A network was denied {until}."),
        "denied" => format!("{who} was denied."),
        "player_report" => format!(
            "{who} was reported (report {}).",
            details["report"].as_i64()?
        ),
        "cheat_signal" => format!("Cheat signal, {who}: {}", plain(word("words"))),
        "appeal" => format!("{who} wrote an appeal against their ban."),
        "app_request" => format!("{who} asked for an app."),
        "rare_drop" => {
            let item = details["item_name"]
                .as_str()
                .unwrap_or_else(|| word("item"));
            format!("{who} got {}.", plain(item))
        }
        "contest_won" => {
            let rank = details["rank"].as_i64()?;
            format!("{who} came in at place {rank} in {}.", plain(word("name")))
        }
        "backup_failed" => "A backup failed; the server's log says why.".to_owned(),
        "server_up" if details["after_crash"] == true => {
            "The server is up; it had not stopped in order.".to_owned()
        }
        "server_up" => "The server is up.".to_owned(),
        "server_down" => "The server stopped.".to_owned(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::config::KINDS;

    #[test]
    fn every_kind_has_words() {
        for kind in KINDS {
            let event = json!({
                "player": {"id": 7, "name": null},
                "details": {"report": 1, "rank": 1, "until": null},
            });
            let said = line(kind, &event).unwrap();
            assert!(!said.contains('\n') && said.len() > 10, "{kind}: {said}");
        }
        assert_eq!(line("new_kind", &json!({})), None);
    }
}
