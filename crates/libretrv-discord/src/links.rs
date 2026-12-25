//! Discord users linked to their players by the device sign-in, and the roles that brings when there are rules for
//! them.
//!
//! Without a rule the bot keeps a player's account number and ends the sign-in at once. With one it keeps the
//! sign-in, which it renews at each look; one that the player withdrew, or that ended, takes the link and the roles.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use tracing::{info, warn};

use crate::config::{RolesConfig, Snowflake};
use crate::discord::{Discord, DiscordError};
use crate::lock;
use crate::state::{Link, State};
use crate::trove::{Tokens, Trove, TroveError};

/// Sign-ins waited for at once.
const WAITING_MAX: usize = 20;

/// Until a player whose roles could not be read or set is looked at again.
const AGAIN: Duration = Duration::from_secs(1800);

/// Between the looks at two players, so that neither server is asked in a burst.
const PAUSE: Duration = Duration::from_millis(500);

const DOWN: &str = "The server does not answer right now; try again in a while.";

pub struct Links {
    discord: Arc<Discord>,
    trove: Arc<Trove>,
    state: Arc<State>,
    roles: RolesConfig,
    /// The last /link of each user that waits for its player.
    waiting: Mutex<HashMap<Snowflake, u64>>,
    begun: AtomicU64,
    /// Held while a link or its roles change, so that a sign-in is never renewed twice.
    turn: Mutex<()>,
    /// When each player is looked at again.
    due: Mutex<HashMap<Snowflake, Instant>>,
}

/// Why a link has no roles to give now.
enum Unread {
    /// The player's sign-in ended.
    Ended,
    Later(String),
}

impl From<DiscordError> for Unread {
    fn from(error: DiscordError) -> Self {
        Self::Later(error.to_string())
    }
}

impl Links {
    #[must_use]
    pub fn new(
        discord: Arc<Discord>,
        trove: Arc<Trove>,
        state: Arc<State>,
        roles: RolesConfig,
    ) -> Self {
        Self {
            discord,
            trove,
            state,
            roles,
            waiting: Mutex::default(),
            begun: AtomicU64::new(0),
            turn: Mutex::default(),
            due: Mutex::default(),
        }
    }

    pub(crate) fn account_of(&self, user: Snowflake) -> Option<i64> {
        self.state
            .read()
            .links
            .get(&user.0)
            .map(|link| link.account)
    }

    fn scopes(&self) -> &'static str {
        if self.roles.clubs.is_empty() {
            "profile"
        } else {
            "profile clubs"
        }
    }

    /// Starts a sign-in for `user`, and waits for it on a thread that puts how it ended in the place of the answer
    /// `key`. Returns what to tell meanwhile.
    pub(crate) fn begin(links: &Arc<Self>, user: Snowflake, key: &str) -> String {
        if lock(&links.waiting).len() >= WAITING_MAX {
            return "Many people are linking right now; try again in a while.".to_owned();
        }
        let started = match links.trove.start_sign_in(links.scopes()) {
            Ok(started) => started,
            Err(error) => {
                warn!(%error, "a sign-in did not start");
                return DOWN.to_owned();
            }
        };
        let part = |name: &str| started[name].as_str().map(str::to_owned);
        let parts = (
            part("device_code"),
            part("user_code"),
            part("verification_uri"),
        );
        let (Some(device), Some(code), Some(page)) = parts else {
            return DOWN.to_owned();
        };
        let seconds = |name: &str| started[name].as_u64().map(Duration::from_secs);
        let interval = seconds("interval").unwrap_or(Duration::from_secs(5));
        let until = Instant::now() + seconds("expires_in").unwrap_or(Duration::from_secs(600));
        let mine = links.begun.fetch_add(1, Ordering::Relaxed);
        lock(&links.waiting).insert(user, mine);
        let (links, key) = (Arc::clone(links), key.to_owned());
        std::thread::spawn(move || {
            let Some(said) = links.wait_for(user, mine, &device, interval, until) else {
                return;
            };
            if let Err(error) = links.discord.answer(&key, &said.into()) {
                warn!(%error, "how a link ended was not told");
            }
        });
        format!(
            "Open <{page}> and type the code **{code}** within 10 minutes.\n\
             Do this only if you typed /link yourself, and give the code to nobody."
        )
    }

    /// Waits until the player answers; `None` once a newer /link of `user` took its place.
    fn wait_for(
        &self,
        user: Snowflake,
        mine: u64,
        device: &str,
        mut interval: Duration,
        until: Instant,
    ) -> Option<String> {
        let ended = loop {
            std::thread::sleep(interval);
            if lock(&self.waiting).get(&user) != Some(&mine) {
                return None;
            }
            if Instant::now() > until {
                break "The code was not used in time; type /link for another one.".to_owned();
            }
            match self.trove.finish_sign_in(device) {
                Ok(tokens) => break self.finish(user, tokens),
                Err(TroveError::Refused(word)) => match word.as_str() {
                    "authorization_pending" => {}
                    "slow_down" => interval += Duration::from_secs(5),
                    "access_denied" => break "You refused the link.".to_owned(),
                    "expired_token" | "invalid_grant" => {
                        break "The code does not work any more; type /link for another one."
                            .to_owned();
                    }
                    _ => warn!(why = word, "a sign-in was not finished"),
                },
                Err(TroveError::TooMany | TroveError::Down) => {}
                Err(error) => {
                    warn!(%error, "a sign-in was not finished");
                    break DOWN.to_owned();
                }
            }
        };
        let mut waiting = lock(&self.waiting);
        if waiting.get(&user) == Some(&mine) {
            waiting.remove(&user);
        }
        Some(ended)
    }

    fn revoke(&self, refresh: &str) {
        if let Err(error) = self.trove.revoke(refresh) {
            warn!(%error, "a sign-in was not ended");
        }
    }

    fn change(&self, user: Snowflake, link: Option<Link>) {
        let changed = self.state.change(|kept| {
            match link {
                Some(link) => kept.links.insert(user.0, link),
                None => kept.links.remove(&user.0),
            };
        });
        if let Err(error) = changed {
            warn!(%error, "a link was not written");
        }
    }

    /// Links `user` to the player of `tokens`.
    fn finish(&self, user: Snowflake, tokens: Tokens) -> String {
        let _turn = lock(&self.turn);
        let me = match self.trove.own("", &tokens.access) {
            Ok(me) => me,
            Err(error) => {
                self.revoke(&tokens.refresh);
                return match error {
                    TroveError::Refused(_) => {
                        "The link needs your profile; type /link and allow it.".to_owned()
                    }
                    _ => DOWN.to_owned(),
                };
            }
        };
        let Some(account) = me["id"].as_i64() else {
            self.revoke(&tokens.refresh);
            return DOWN.to_owned();
        };
        // The last to sign in has the player, and a user has one player.
        let held = self.state.read().links;
        let others = held
            .iter()
            .filter(|(other, link)| **other != user.0 && link.account == account);
        for (&other, link) in others {
            self.end(Snowflake(other), link);
        }
        if let Some(refresh) = held.get(&user.0).and_then(|link| link.refresh.as_ref()) {
            self.revoke(refresh);
        }
        let on = self.roles.on();
        self.change(
            user,
            Some(Link {
                account,
                refresh: on.then(|| tokens.refresh.clone()),
            }),
        );
        info!(account, "a player was linked");
        if on {
            self.look(user, &tokens.access);
        } else {
            self.revoke(&tokens.refresh);
        }
        let name = me["name"].as_str().map(crate::text::plain);
        format!(
            "You are linked to {}.",
            name.unwrap_or_else(|| "your player".to_owned())
        )
    }

    /// Ends `user`'s link; the roles go too.
    fn end(&self, user: Snowflake, link: &Link) {
        self.change(user, None);
        lock(&self.due).remove(&user);
        if let Some(refresh) = &link.refresh {
            self.revoke(refresh);
        }
        if self.roles.on() {
            self.take_back(user);
        }
        info!(account = link.account, "a link ended");
    }

    /// Takes the roles of `user`, whose link ended; [`Links::sync_due`] tries again what Discord does not take.
    fn take_back(&self, user: Snowflake) {
        let taken = self.give(user, &HashSet::new());
        if let Err(error) = &taken {
            warn!(%error, "the roles of an ended link were not taken");
        }
        let changed = self.state.change(|kept| {
            match taken {
                Ok(()) => kept.owing.remove(&user.0),
                Err(_) => kept.owing.insert(user.0),
            };
        });
        if let Err(error) = changed {
            warn!(%error, "an ended link was not written");
        }
    }

    pub(crate) fn unlink(&self, user: Snowflake) -> String {
        lock(&self.waiting).remove(&user);
        let _turn = lock(&self.turn);
        match self.state.read().links.get(&user.0) {
            Some(link) => {
                self.end(user, link);
                "The link to your player is ended.".to_owned()
            }
            None => "You are not linked to a player.".to_owned(),
        }
    }

    /// Ends the sign-ins kept from when there were roles, when there are none now.
    pub fn end_unused(&self) {
        if self.roles.on() {
            return;
        }
        let _turn = lock(&self.turn);
        for (user, link) in self.state.read().links {
            if let Some(refresh) = &link.refresh {
                self.revoke(refresh);
                let account = link.account;
                self.change(
                    Snowflake(user),
                    Some(Link {
                        account,
                        refresh: None,
                    }),
                );
            }
        }
    }

    /// Looks at the players whose time it is, and gives and takes their roles.
    pub fn sync_due(&self) {
        if !self.roles.on() {
            return;
        }
        let kept = self.state.read();
        for user in kept.owing.into_iter().map(Snowflake) {
            let _turn = lock(&self.turn);
            if self.state.read().links.contains_key(&user.0) {
                self.owes_nothing(user);
            } else {
                self.take_back(user);
            }
        }
        for user in kept.links.into_keys().map(Snowflake) {
            let due = lock(&self.due).get(&user).copied();
            if due.is_some_and(|due| due > Instant::now()) {
                continue;
            }
            self.sync(user);
            std::thread::sleep(PAUSE);
        }
    }

    /// Forgets that `user` had roles to give back: it is linked again, and has what it earned.
    fn owes_nothing(&self, user: Snowflake) {
        let changed = self.state.change(|kept| {
            kept.owing.remove(&user.0);
        });
        if let Err(error) = changed {
            warn!(%error, "a link was not written");
        }
    }

    fn sync(&self, user: Snowflake) {
        let _turn = lock(&self.turn);
        let Some(link) = self.state.read().links.remove(&user.0) else {
            return;
        };
        let Some(refresh) = &link.refresh else {
            self.look_in(user, self.roles.every());
            return;
        };
        let tokens = match self.trove.renew(refresh) {
            Ok(tokens) => tokens,
            Err(TroveError::Refused(word)) if word == "invalid_grant" => {
                return self.end(
                    user,
                    &Link {
                        refresh: None,
                        ..link
                    },
                );
            }
            Err(error) => {
                warn!(%error, account = link.account, "a player was not looked up");
                return self.look_in(user, AGAIN);
            }
        };
        // The one before works no more: the new one is kept before anything else is done.
        self.change(
            user,
            Some(Link {
                account: link.account,
                refresh: Some(tokens.refresh),
            }),
        );
        self.look(user, &tokens.access);
    }

    fn look_in(&self, user: Snowflake, wait: Duration) {
        let due = Instant::now() + wait.min(self.roles.every());
        lock(&self.due).insert(user, due);
    }

    fn look(&self, user: Snowflake, access: &str) {
        let given = self
            .earned(access)
            .and_then(|roles| Ok(self.give(user, &roles)?));
        match given {
            Ok(()) => self.look_in(user, self.roles.every()),
            Err(Unread::Ended) => {
                if let Some(link) = self.state.read().links.get(&user.0) {
                    self.end(user, link);
                }
            }
            Err(Unread::Later(why)) => {
                warn!(why, "a player's roles were not set");
                self.look_in(user, AGAIN);
            }
        }
    }

    /// The roles that the player of `access` earned. A scope that it did not allow earns none.
    fn earned(&self, access: &str) -> Result<HashSet<Snowflake>, Unread> {
        let read = |path: &str| match self.trove.own(path, access) {
            Ok(own) => Ok(own),
            Err(TroveError::Refused(word)) if word == "insufficient_scope" => Ok(Value::Null),
            Err(TroveError::Refused(word)) if word == "invalid_token" => Err(Unread::Ended),
            Err(error) => Err(Unread::Later(error.to_string())),
        };
        let mut roles = HashSet::new();
        if !self.roles.mastery.is_empty() {
            let level = read("")?["mastery"]["trv"].as_i64().unwrap_or_default();
            let reached = self.roles.mastery.iter().filter(|rule| rule.level <= level);
            roles.extend(reached.max_by_key(|rule| rule.level).map(|rule| rule.role));
        }
        if !self.roles.clubs.is_empty() {
            let clubs = read("/clubs")?;
            let clubs = clubs["clubs"].as_array().into_iter().flatten();
            let clubs: HashSet<i64> = clubs.filter_map(|club| club["id"].as_i64()).collect();
            let theirs = self
                .roles
                .clubs
                .iter()
                .filter(|rule| clubs.contains(&rule.club));
            roles.extend(theirs.map(|rule| rule.role));
        }
        Ok(roles)
    }

    /// Leaves `user` with `earned` of the roles that the rules name; other roles are not touched.
    fn give(&self, user: Snowflake, earned: &HashSet<Snowflake>) -> Result<(), DiscordError> {
        let Some(held) = self.discord.roles_of(user)? else {
            return Ok(());
        };
        let mastery = self.roles.mastery.iter().map(|rule| rule.role);
        let managed: HashSet<Snowflake> = mastery
            .chain(self.roles.clubs.iter().map(|rule| rule.role))
            .collect();
        for role in managed {
            let (has, should) = (held.contains(&role), earned.contains(&role));
            if has != should {
                self.discord.set_role(user, role, should)?;
            }
        }
        Ok(())
    }
}
