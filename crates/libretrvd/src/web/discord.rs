//! The Discord account that a player connects on the account page. Discord leads the player back with a code, by which
//! trvd learns who it is there. Only the browser that began can end it, and only once.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use libretrv_admin::Feature;
use libretrv_admin::http::{Request, Response};
use libretrv_store::AccountId;
use libretrv_store::discord_accounts::DiscordAccount;
use time::OffsetDateTime;
use tokio::time::Instant;
use tracing::{info, warn};

use super::account::{self, Done, Visitor};
use super::form::Form;
use super::page::{self, Notice, Refusal};
use super::session::new_token;
use super::{Web, failed, see, sign_ups, to};
use crate::discord::NotKnown;
use crate::net::{PerAddress, lock};
use crate::server::Shared;
use crate::texts::t;

pub(super) const CONNECT: &str = "/discord/connect";
pub(super) const CALLBACK: &str = "/discord/callback";
pub(super) const DISCONNECT: &str = "/discord/disconnect";

/// How long a player has to agree.
const WAITS: Duration = Duration::from_secs(600);
const WAITING_MAX: usize = 1024;
const TRIES_PER_HOUR: usize = 10;

struct Begun {
    state: String,
    at: Instant,
}

/// Those who went to Discord, by the key of their sign-in here.
pub(super) struct Connecting {
    begun: Mutex<HashMap<[u8; 32], Begun>>,
    tries: PerAddress<AccountId>,
}

impl Connecting {
    pub(super) fn new() -> Self {
        Self {
            begun: Mutex::default(),
            tries: PerAddress::new(Duration::from_secs(3600), TRIES_PER_HOUR),
        }
    }
}

pub(super) fn on(shared: &Shared) -> bool {
    shared.feature_on(Feature::DiscordConnect)
}

/// The address that Discord leads back to, as its app has it.
fn back(shared: &Shared) -> Option<String> {
    let site = shared.auth.public_url.as_deref()?;
    Some(format!("{}{CALLBACK}", site.trim_end_matches('/')))
}

async fn visitor(shared: &Shared, request: &Request) -> Result<Visitor, Response> {
    account::visitor(shared, request).await?.ok_or_else(|| {
        let notice = page::whole(401, t!("why.signed_out"));
        page::sign_in_page(&sign_ups(shared), &notice)
    })
}

/// `GET /discord/connect`: leads on to Discord.
pub(super) async fn begin(shared: &Shared, web: &Web, request: &Request) -> Response {
    let visitor = match visitor(shared, request).await {
        Ok(visitor) => visitor,
        Err(answer) => return answer,
    };
    let (Some(app), Some(back)) = (&shared.auth.discord, back(shared)) else {
        return failed();
    };
    let Ok(state) = new_token() else {
        return failed();
    };
    let now = Instant::now();
    let mut begun = lock(&web.discord.begun);
    begun.retain(|_, begun| now.duration_since(begun.at) < WAITS);
    if begun.len() >= WAITING_MAX {
        return failed();
    }
    let kept = Begun {
        state: state.to_string(),
        at: now,
    };
    begun.insert(visitor.session.key(), kept);
    to(&app.asks_at(&state, &back))
}

/// `GET /discord/callback`: Discord sent the browser here. It gives no cookie to a request that another site began, so
/// a page of this site asks again.
pub(super) async fn end(shared: &Arc<Shared>, web: &Web, request: &Request) -> Response {
    let query = Form::parse(request.query.as_deref().unwrap_or_default().as_bytes());
    let plain = |text: &str| {
        let fits = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
        (1..=512).contains(&text.len()) && text.bytes().all(fits)
    };
    let (code, state) = (query.text("code"), query.text("state"));
    if !plain(code) || !plain(state) {
        return page::hop("/#discord");
    }
    if query.text("here").is_empty() {
        return page::hop(&format!("{CALLBACK}?code={code}&state={state}&here=1"));
    }
    let visitor = match visitor(shared, request).await {
        Ok(visitor) => visitor,
        Err(answer) => return answer,
    };
    match connect(shared, web, &visitor, code, state).await {
        Ok(Some(())) => see("discord"),
        Ok(None) => failed(),
        Err(refused) => account::show(shared, &visitor, &Notice::Refused(refused)).await,
    }
}

async fn connect(
    shared: &Arc<Shared>,
    web: &Web,
    visitor: &Visitor,
    code: &str,
    state: &str,
) -> Result<Option<()>, Refusal> {
    let refuse = |status, why| Err(Refusal::of_page(status, why));
    let now = Instant::now();
    let begun = lock(&web.discord.begun).remove(&visitor.session.key());
    let fits = |begun: Begun| begun.state == state && now.duration_since(begun.at) < WAITS;
    if !begun.is_some_and(fits) {
        return refuse(400, t!("discord.start_again"));
    }
    let account = visitor.login.account;
    if web.discord.tries.full(account, now) {
        return refuse(429, t!("discord.too_many"));
    }
    web.discord.tries.note(account, now);
    let (Some(app), Some(back)) = (shared.auth.discord.clone(), back(shared)) else {
        return Ok(None);
    };
    let code = code.to_owned();
    let asked = tokio::task::spawn_blocking(move || app.person(&code, &back)).await;
    let person = match asked {
        Ok(Ok(person)) => person,
        Ok(Err(error)) => {
            warn!(%error, "account page: a Discord account was not connected");
            return match error {
                NotKnown::Down(_) => refuse(503, t!("discord.down")),
                NotKnown::Refused(_) => refuse(400, t!("discord.start_again")),
            };
        }
        Err(_) => return Ok(None),
    };
    let discord = DiscordAccount {
        id: person.id,
        name: person.name,
    };
    let done = shared
        .store
        .call(move |store| {
            let now = OffsetDateTime::now_utc();
            store.auth().connect_discord(account, &discord, now)
        })
        .await;
    match done {
        Ok(Ok(true)) => {
            info!(%account, "account page: a Discord account is connected");
            Ok(Some(()))
        }
        Ok(Ok(false)) => refuse(409, t!("discord.taken")),
        _ => Ok(None),
    }
}

/// `POST /discord/disconnect`.
pub(super) async fn disconnect(shared: &Shared, visitor: &Visitor) -> Result<Done, Refusal> {
    let account = visitor.login.account;
    let done = shared
        .store
        .call(move |store| store.auth().disconnect_discord(account))
        .await;
    match done {
        Ok(Ok(_)) => Ok(Done::Said("discord-off")),
        _ => Ok(Done::Failed),
    }
}
