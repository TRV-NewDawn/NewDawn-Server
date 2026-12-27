//! Tickets: a private thread for each question to the staff, opened with a button and closed with another.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tracing::{info, warn};

use crate::card::{Card, Reply};
use crate::config::{Snowflake, TicketsConfig};
use crate::discord::{Discord, DiscordError, may, message};
use crate::state::State;
use crate::text::{plain, plain_to};

const SUBJECT_MAX: usize = 80;
const TEXT_MAX: usize = 1500;

/// What the ids of its buttons and forms begin with.
pub(crate) const MARK: &str = "ticket:";

/// An open ticket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ticket {
    pub user: u64,
    pub kind: String,
}

pub struct Tickets {
    discord: Arc<Discord>,
    state: Arc<State>,
    config: TicketsConfig,
}

/// What was typed into the field `id` of a form.
fn typed<'a>(form: &'a Value, id: &str) -> Option<&'a str> {
    match form {
        Value::Array(all) => all.iter().find_map(|one| typed(one, id)),
        Value::Object(of) if of.get("custom_id").is_some_and(|own| own == id) => {
            of.get("value")?.as_str()
        }
        Value::Object(of) => ["components", "component"]
            .iter()
            .find_map(|name| typed(of.get(*name)?, id)),
        _ => None,
    }
}

fn with_buttons(mut message: Value, buttons: Vec<Value>) -> Value {
    message["components"] = json!([{ "type": 1, "components": buttons }]);
    message
}

impl Tickets {
    #[must_use]
    pub fn new(discord: Arc<Discord>, state: Arc<State>, config: TicketsConfig) -> Self {
        Self {
            discord,
            state,
            config,
        }
    }

    /// Posts the message whose buttons open tickets.
    pub fn show(discord: &Discord, config: &TicketsConfig) -> Result<(), DiscordError> {
        let buttons = config.kinds.iter().enumerate().map(|(at, kind)| {
            json!({ "type": 2, "style": 1, "label": kind, "custom_id": format!("{MARK}open:{at}") })
        });
        let shown = with_buttons(message(&config.text), buttons.collect());
        discord.post_made(config.channel, &shown)
    }

    /// The form for a ticket of the kind that was pressed.
    pub(crate) fn form(&self, pressed: &str) -> Option<Value> {
        let at = pressed.strip_prefix(MARK)?.strip_prefix("open:")?;
        let kind = self.config.kinds.get(at.parse::<usize>().ok()?)?;
        let field = |id: &str, label: &str, style: u8, most: usize| {
            json!({ "type": 18, "label": label, "component": {
                "type": 4, "custom_id": id, "style": style, "min_length": 1, "max_length": most, "required": true,
            }})
        };
        Some(json!({
            "title": kind,
            "custom_id": format!("{MARK}made:{at}"),
            "components": [
                field("subject", "Subject", 1, SUBJECT_MAX),
                field("text", "What is it about?", 2, TEXT_MAX),
            ],
        }))
    }

    /// Opens the ticket of a form that was sent; returns what its user is told.
    pub(crate) fn open(&self, user: Snowflake, data: &Value) -> Reply {
        let sent = data["custom_id"].as_str().unwrap_or_default();
        let at = sent
            .strip_prefix(MARK)
            .and_then(|of| of.strip_prefix("made:"));
        let kind = at.and_then(|at| self.config.kinds.get(at.parse::<usize>().ok()?));
        let form = &data["components"];
        let (Some(kind), Some(subject), Some(text)) =
            (kind, typed(form, "subject"), typed(form, "text"))
        else {
            return "This form is gone; press the button again.".into();
        };
        if self.open_of(user) >= self.config.each {
            return "You have as many open tickets as you may have; close one first.".into();
        }
        match self.make(user, kind, subject, text) {
            Ok(thread) => {
                info!(%user, kind, "a ticket was opened");
                format!("Your ticket is open: <#{thread}>").into()
            }
            Err(error) => {
                warn!(%error, "a ticket was not opened");
                "Your ticket could not be opened; try again in a while.".into()
            }
        }
    }

    /// How many tickets of `user` are open; those that Discord no longer has or that the staff locked are forgotten.
    fn open_of(&self, user: Snowflake) -> usize {
        let tickets = self.state.read().tickets;
        let own = tickets.iter().filter(|(_, ticket)| ticket.user == user.0);
        let own: Vec<u64> = own.map(|(thread, _)| *thread).collect();
        if own.len() < self.config.each {
            return own.len();
        }
        let gone = |thread: &u64| matches!(self.discord.is_locked(Snowflake(*thread)), Ok(true));
        let (gone, open): (Vec<u64>, Vec<u64>) = own.into_iter().partition(gone);
        self.keep(|tickets| tickets.retain(|thread, _| !gone.contains(thread)));
        open.len()
    }

    fn keep(&self, change: impl FnOnce(&mut std::collections::BTreeMap<u64, Ticket>)) {
        if let Err(error) = self.state.change(|kept| change(&mut kept.tickets)) {
            warn!(%error, "a ticket was not written");
        }
    }

    fn make(
        &self,
        user: Snowflake,
        kind: &str,
        subject: &str,
        text: &str,
    ) -> Result<Snowflake, DiscordError> {
        let name: String = format!("{kind}: {subject}").chars().take(100).collect();
        let thread = self.discord.private_thread(self.config.channel, &name)?;
        self.keep(|tickets| {
            let kind = kind.to_owned();
            tickets.insert(thread.0, Ticket { user: user.0, kind });
        });
        let lines = text.lines().map(|line| plain_to(line, TEXT_MAX));
        let card = Reply::Card(Card {
            title: plain_to(subject, SUBJECT_MAX),
            text: lines.collect::<Vec<_>>().join("\n"),
            footer: kind.to_owned(),
            ..Card::default()
        });
        let mut first = card.message();
        first["content"] = json!(format!("<@{user}>"));
        let close = json!({ "type": 2, "style": 4, "label": "Close the ticket", "custom_id": format!("{MARK}close") });
        self.discord
            .post_made(thread, &with_buttons(first, vec![close]))?;
        self.discord.add_to_thread(thread, user)?;

        let ping = self.config.ping.iter().map(|role| format!("<@&{role}> "));
        let ping: String = ping.collect();
        let mut told = message(&format!(
            "{ping}<@{user}> opened <#{thread}> ({}).",
            plain(kind)
        ));
        told["allowed_mentions"]["roles"] = self
            .config
            .ping
            .iter()
            .map(|role| json!(role.to_string()))
            .collect();
        if let Err(error) = self.discord.post_made(self.config.alerts, &told) {
            warn!(%error, "the staff was not told of a ticket");
        }
        Ok(thread)
    }

    /// Closes the ticket in whose thread the button was pressed, for its user or the staff.
    pub(crate) fn close(&self, user: Snowflake, interaction: &Value) {
        let thread = interaction["channel_id"].as_str();
        let Some(thread) = thread.and_then(|id| id.parse::<Snowflake>().ok()) else {
            return;
        };
        let Some(ticket) = self.state.read().tickets.get(&thread.0).cloned() else {
            return;
        };
        let bits = interaction["member"]["permissions"].as_str();
        let bits: u64 = bits.and_then(|bits| bits.parse().ok()).unwrap_or_default();
        let staff = bits & (may::MANAGE_THREADS | may::ADMINISTRATOR) != 0;
        if ticket.user != user.0 && !staff {
            return;
        }
        let closed = self
            .discord
            .post(thread, &format!("<@{user}> closed this ticket."))
            .and_then(|()| self.discord.lock_thread(thread));
        if let Err(error) = closed {
            warn!(%error, "a ticket was not closed");
            return;
        }
        self.keep(|tickets| {
            tickets.remove(&thread.0);
        });
        let told = format!("<@{user}> closed <#{thread}> of <@{}>.", ticket.user);
        if let Err(error) = self.discord.post(self.config.alerts, &told) {
            warn!(%error, "the staff was not told of a ticket");
        }
    }
}
