//! The HTTP API's switch, its scopes and the apps that may ask players for them (`api.*`).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::types::{InvalidValue, Timestamp, WebAddress, string_conversions};

/// What a player may let an app read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiScope {
    /// The sign-in on another website ([`Feature::OpenId`](crate::Feature::OpenId)).
    Openid,
    /// Who the player is.
    Profile,
    /// The items held.
    Inventory,
    /// Credits and cubits.
    Currencies,
    /// The time played.
    Playtime,
    /// The Claims window.
    Claims,
    /// Collections, recipes, badges and titles.
    Collections,
    /// The game's counters.
    Stats,
    /// Every club, with the rank held.
    Clubs,
    /// The items held, with what was rolled on each.
    Items,
    /// The friends.
    Friends,
    /// The last trades.
    Trades,
    /// The Marketplace listings.
    Listings,
}

impl ApiScope {
    /// Every scope, in the order a player reads them.
    pub const ALL: [Self; 13] = [
        Self::Openid,
        Self::Profile,
        Self::Inventory,
        Self::Currencies,
        Self::Playtime,
        Self::Claims,
        Self::Collections,
        Self::Stats,
        Self::Clubs,
        Self::Items,
        Self::Friends,
        Self::Trades,
        Self::Listings,
    ];

    /// Its name on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Self::Openid => "openid",
            Self::Profile => "profile",
            Self::Inventory => "inventory",
            Self::Currencies => "currencies",
            Self::Playtime => "playtime",
            Self::Claims => "claims",
            Self::Collections => "collections",
            Self::Stats => "stats",
            Self::Clubs => "clubs",
            Self::Items => "items",
            Self::Friends => "friends",
            Self::Trades => "trades",
            Self::Listings => "listings",
        }
    }

    /// What it lets an app see, as the player who is asked reads it.
    pub fn text(self) -> &'static str {
        match self {
            Self::Openid => "Who you are: your In-Game Name and account number",
            Self::Profile => {
                "Your name in game, account number, classes and levels, and when you joined and last logged in"
            }
            Self::Inventory => "The items in your bags and chests and what you wear",
            Self::Currencies => "Your credits and cubits",
            Self::Playtime => "How long you have played",
            Self::Claims => "The gifts in your Claims window",
            Self::Collections => "Your collections, recipes, badges and titles",
            Self::Stats => "Your game counters, such as items forged",
            Self::Clubs => "Your clubs and your rank in each",
            Self::Items => "The items you hold, with the rarity, level and stats of each",
            Self::Friends => "The names of your friends and since when you are friends",
            Self::Trades => "Your last 100 trades: with whom, and what each of you gave",
            Self::Listings => "What you have up on the Marketplace, its price and what it sold for",
        }
    }
}

impl fmt::Display for ApiScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for ApiScope {
    type Err = InvalidValue;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|scope| scope.name() == text)
            .ok_or_else(|| {
                let names = Self::ALL.map(Self::name).join(", ");
                InvalidValue::new(format!("no such scope; there are {names}"))
            })
    }
}

/// A part of the API that is switched alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum ApiPart {
    /// The server's status, for anyone.
    Status,
    /// The leaderboards, for anyone.
    Boards,
    /// What players see of each other, for anyone.
    Players,
    /// What the Marketplace asks for each item, for anyone.
    Market,
    /// The clubs, for anyone.
    ClubList,
    /// Who won the last contests, for anyone.
    Winners,
    /// The event calendar, for anyone.
    Events,
    /// A player's own data, for the apps the player allows.
    Own(ApiScope),
}

impl ApiPart {
    /// Every part, what anyone may read first.
    pub fn all() -> impl Iterator<Item = Self> {
        let public = [
            Self::Status,
            Self::Boards,
            Self::Players,
            Self::Market,
            Self::ClubList,
            Self::Winners,
            Self::Events,
        ];
        public.into_iter().chain(ApiScope::ALL.map(Self::Own))
    }

    /// Its name on the wire: a scope's own for a player's data.
    pub fn name(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Boards => "boards",
            Self::Players => "players",
            Self::Market => "market",
            Self::ClubList => "club_list",
            Self::Winners => "winners",
            Self::Events => "events",
            Self::Own(scope) => scope.name(),
        }
    }

    /// What it gives.
    pub fn text(self) -> &'static str {
        match self {
            Self::Status => {
                "The server's name, build and players online, and whether its parts work"
            }
            Self::Boards => "The leaderboards",
            Self::Players => {
                "What players see of each other: classes, mastery, power rank, badges, titles and club"
            }
            Self::Market => "What the Marketplace asks for each item, without who sells it",
            Self::ClubList => {
                "The clubs, with their level, message and the members whose profile is public"
            }
            Self::Winners => "Who won the last contests",
            Self::Events => "The events and bonuses that are on and that come next",
            Self::Own(scope) => scope.text(),
        }
    }
}

impl fmt::Display for ApiPart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl From<ApiPart> for String {
    fn from(part: ApiPart) -> Self {
        part.name().to_owned()
    }
}

impl FromStr for ApiPart {
    type Err = InvalidValue;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::all().find(|part| part.name() == text).ok_or_else(|| {
            let names: Vec<_> = Self::all().map(Self::name).collect();
            InvalidValue::new(format!("no such part; there are {}", names.join(", ")))
        })
    }
}

impl TryFrom<String> for ApiPart {
    type Error = InvalidValue;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

/// Longest [`RedirectAddress`], in characters.
pub const REDIRECT_MAX: usize = 500;

/// An address an app gets its players back at: `https://`, `http://` on `localhost` or `127.0.0.1`, or a scheme
/// of the app's own with a dot in it (`org.example.app:/back`). Without a fragment, user or wildcard; a request
/// must name it to the letter.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RedirectAddress(String);

impl RedirectAddress {
    /// Trims and validates an address.
    pub fn new(text: impl Into<String>) -> Result<Self, InvalidValue> {
        let text = text.into();
        let trimmed = text.trim();
        if trimmed.len() > REDIRECT_MAX {
            return Err(InvalidValue::new(format!(
                "a redirect address is longer than {REDIRECT_MAX} characters"
            )));
        }
        if !trimmed
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"\"'<>\\^`{|}#*".contains(&b))
        {
            return Err(InvalidValue::new(
                "a redirect address has no spaces, quotes, '*' or '#'",
            ));
        }
        if source_of(trimmed).is_none() {
            return Err(InvalidValue::new(
                "a redirect address starts with https://, with http:// on localhost or 127.0.0.1, or with a scheme \
                 of the app's own such as org.example.app:/",
            ));
        }
        Ok(Self(trimmed.to_owned()))
    }

    /// The address as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Where it leads, as a content security policy names it: its scheme and host, or its own scheme.
    pub fn source(&self) -> String {
        source_of(&self.0).unwrap_or_default()
    }
}

string_conversions!(RedirectAddress);

fn source_of(address: &str) -> Option<String> {
    let (scheme, rest) = address.split_once(':')?;
    let web = matches!(scheme, "https" | "http");
    if !web {
        let own = scheme.starts_with(|c: char| c.is_ascii_lowercase())
            && scheme.contains('.')
            && scheme
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"+-.".contains(&b));
        return (own && rest.starts_with('/')).then(|| format!("{scheme}:"));
    }
    let authority = rest.strip_prefix("//")?.split(['/', '?']).next()?;
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    let named = host.starts_with(|c: char| c.is_ascii_alphanumeric())
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b));
    let numbered = port.is_none_or(|port| {
        port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|port| port > 0)
    });
    let safe = scheme == "https" || matches!(host, "localhost" | "127.0.0.1");
    (named && numbered && safe).then(|| format!("{scheme}://{authority}"))
}

/// Longest name of an app, in characters.
pub const APP_NAME_MAX: usize = 50;

/// Longest text of an app about itself, in characters.
pub const APP_ABOUT_MAX: usize = 300;

/// Most redirect addresses of an app.
pub const APP_REDIRECTS_MAX: usize = 10;

/// Most requests a minute that an app's own limit allows.
pub const APP_PER_MINUTE_MAX: u32 = 6000;

/// How many hours an app's old secret may work beside its new one, at most.
pub const APP_SECRET_KEEP_MAX: u32 = 7 * 24;

/// Parameters of `api.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiSetParams {
    /// Whether it answers.
    pub on: bool,
    /// The parts to switch; the whole API when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<ApiPart>,
}

/// Parameters of `api.app_add`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiAppAddParams {
    /// Its name, which players see, at most [`APP_NAME_MAX`] characters.
    pub name: String,
    /// What it is for, which players see, at most [`APP_ABOUT_MAX`] characters.
    pub about: String,
    /// Its page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<WebAddress>,
    /// Where players may be sent back to, 1 to [`APP_REDIRECTS_MAX`].
    pub redirects: Vec<RedirectAddress>,
    /// What it may ask for.
    pub scopes: Vec<ApiScope>,
    /// Whether it cannot keep a secret (it runs on players' devices or in their browsers): it gets none.
    #[serde(default)]
    pub public: bool,
}

impl ApiAppAddParams {
    pub(crate) fn check(&self) -> Result<(), InvalidValue> {
        check_facts(
            Some(&self.name),
            Some(&self.about),
            Some(&self.redirects),
            Some(&self.scopes),
        )
    }
}

fn check_facts(
    name: Option<&str>,
    about: Option<&str>,
    redirects: Option<&[RedirectAddress]>,
    scopes: Option<&[ApiScope]>,
) -> Result<(), InvalidValue> {
    for (what, text, max) in [
        ("an app's name", name, APP_NAME_MAX),
        ("what an app is for", about, APP_ABOUT_MAX),
    ] {
        let Some(text) = text else { continue };
        if text.trim().is_empty()
            || text.chars().count() > max
            || text.chars().any(char::is_control)
        {
            return Err(InvalidValue::new(format!(
                "{what} is 1 to {max} characters, on one line"
            )));
        }
    }
    if redirects.is_some_and(|list| !(1..=APP_REDIRECTS_MAX).contains(&list.len())) {
        return Err(InvalidValue::new(format!(
            "an app has 1 to {APP_REDIRECTS_MAX} redirect addresses"
        )));
    }
    if scopes.is_some_and(<[ApiScope]>::is_empty) {
        return Err(InvalidValue::new("an app asks for at least one scope"));
    }
    Ok(())
}

/// Parameters of `api.app_edit`: what is left out stays.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiAppEditParams {
    /// The app's id (`api.status`).
    pub id: i64,
    /// Its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What it is for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// Its page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<WebAddress>,
    /// It has no page any more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_homepage: bool,
    /// Where players may be sent back to, all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirects: Option<Vec<RedirectAddress>>,
    /// What it may ask for, all of it. What it loses here it can read of nobody any more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scopes: Option<Vec<ApiScope>>,
}

impl ApiAppEditParams {
    pub(crate) fn check(&self) -> Result<(), InvalidValue> {
        if self.no_homepage && self.homepage.is_some() {
            return Err(InvalidValue::new("an app has a page or none, not both"));
        }
        let nothing = self.name.is_none()
            && self.about.is_none()
            && self.homepage.is_none()
            && !self.no_homepage
            && self.redirects.is_none()
            && self.scopes.is_none();
        if nothing {
            return Err(InvalidValue::new("name something to change"));
        }
        check_facts(
            self.name.as_deref(),
            self.about.as_deref(),
            self.redirects.as_deref(),
            self.scopes.as_deref(),
        )
    }
}

/// Parameters of `api.app_switch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiAppSwitchParams {
    /// The app's id (`api.status`).
    pub id: i64,
    /// Whether it works.
    pub on: bool,
}

/// Parameters of `api.app_secret`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiAppSecretParams {
    /// The app's id (`api.status`).
    pub id: i64,
    /// For how many hours the secret before works too, at most [`APP_SECRET_KEEP_MAX`]. At 0 it and every token
    /// end now.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub keep_hours: u32,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes a reference"
)]
fn is_zero(hours: &u32) -> bool {
    *hours == 0
}

impl ApiAppSecretParams {
    pub(crate) fn check(&self) -> Result<(), InvalidValue> {
        if self.keep_hours > APP_SECRET_KEEP_MAX {
            return Err(InvalidValue::new(format!(
                "the old secret works for {APP_SECRET_KEEP_MAX} hours at most"
            )));
        }
        Ok(())
    }
}

/// Parameters of `api.app_remove`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiAppParams {
    /// The app's id (`api.status`).
    pub id: i64,
}

/// How many days of an app's numbers are kept.
pub const APP_DAYS_MAX: u16 = 90;

/// Parameters of `api.openid_key`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiOpenIdKeyParams {
    /// Whether the old key leaves the list of keys at once, for one that someone else has. A website may keep its
    /// own copy of the list for a while.
    #[serde(default)]
    pub drop_old: bool,
}

/// Result of `api.openid_key`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiOpenIdKey {
    /// The new key's public id.
    pub key: String,
    /// When it was made.
    pub made_at: Timestamp,
    /// Until when websites still take what the old one signed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_until: Option<Timestamp>,
}

/// Parameters of `api.app_usage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiAppUsageParams {
    /// The app's id (`api.status`).
    pub id: i64,
    /// How many days, today among them, 1 to [`APP_DAYS_MAX`].
    #[serde(default = "month")]
    pub days: u16,
}

fn month() -> u16 {
    30
}

impl ApiAppUsageParams {
    pub(crate) fn check(&self) -> Result<(), InvalidValue> {
        if (1..=APP_DAYS_MAX).contains(&self.days) {
            Ok(())
        } else {
            Err(InvalidValue::new(format!("days is 1 to {APP_DAYS_MAX}")))
        }
    }
}

/// What an app asked on a day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiAppDay {
    /// The UTC day, `YYYY-MM-DD`.
    pub day: String,
    /// All its requests, the other two among them.
    pub requests: i64,
    /// Those answered with an error, but for its limit.
    pub errors: i64,
    /// Those past its limit.
    pub limited: i64,
}

/// Result of `api.app_usage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiAppUsage {
    /// The app's id.
    pub id: i64,
    /// The days on which it asked something, the last first.
    pub days: Vec<ApiAppDay>,
}

/// Parameters of `api.app_limit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiAppLimitParams {
    /// The app's id (`api.status`).
    pub id: i64,
    /// Requests a minute for one player, 1 to [`APP_PER_MINUTE_MAX`]; the limit that all have when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_minute: Option<u32>,
}

impl ApiAppLimitParams {
    pub(crate) fn check(&self) -> Result<(), InvalidValue> {
        match self.per_minute {
            Some(limit) if !(1..=APP_PER_MINUTE_MAX).contains(&limit) => Err(InvalidValue::new(
                format!("an app's limit is 1 to {APP_PER_MINUTE_MAX} requests a minute"),
            )),
            _ => Ok(()),
        }
    }
}

/// A registered app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiApp {
    /// Its id, for the `api.app_*` methods.
    pub id: i64,
    /// The `client_id` it signs players in with.
    pub client_id: String,
    /// Its name.
    pub name: String,
    /// What it is for.
    pub about: String,
    /// Its page.
    pub homepage: Option<String>,
    /// Where players may be sent back to.
    pub redirects: Vec<String>,
    /// What it may ask for.
    pub scopes: Vec<String>,
    /// Whether it has no secret.
    pub public: bool,
    /// Whether it works.
    pub on: bool,
    /// When it was registered.
    pub created_at: Timestamp,
    /// Players who allow it now.
    pub players: u32,
    /// Its own limit of requests a minute for one player; none for the one that all have.
    #[serde(default)]
    pub per_minute: Option<u32>,
    /// Until when the secret before its last one works too.
    #[serde(default)]
    pub old_secret_until: Option<Timestamp>,
    /// The player who asked for it; none for one an admin registered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<crate::AccountId>,
    /// Whether players read that the admins know its maker.
    #[serde(default)]
    pub verified: bool,
}

/// A part of the API, as `api.status` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiPartInfo {
    /// Its name, for `api.set`.
    pub name: String,
    /// What it gives.
    pub text: String,
    /// Whether it is a scope: a player's own data, for the apps the player allows.
    pub scope: bool,
    /// Whether it answers while the API is on.
    pub on: bool,
}

/// Result of `api.status` and `api.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiStatus {
    /// Whether the API answers.
    pub on: bool,
    /// Whether an admin switched it over trvd.yaml's `api.enabled`.
    pub switched: bool,
    /// Where it answers (`auth.public_url` and `/api`), when that is set.
    pub address: Option<String>,
    /// Every part there is.
    pub parts: Vec<ApiPartInfo>,
    /// The apps, the newest first.
    pub apps: Vec<ApiApp>,
}

/// Result of `api.app_add` and `api.app_secret`: the app and its secret, shown this once (trvd keeps only its
/// digest).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiAppIssued {
    /// The app.
    pub app: ApiApp,
    /// Its `client_secret`; none for a public app.
    pub secret: Option<String>,
}

impl fmt::Debug for ApiAppIssued {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiAppIssued")
            .field("app", &self.app)
            .field("secret", &"<secret>")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_addresses_lead_to_one_place() {
        for (good, source) in [
            (
                "https://app.example.org/back?x=1",
                "https://app.example.org",
            ),
            (
                "https://app.example.org:8443",
                "https://app.example.org:8443",
            ),
            ("http://localhost:3000/cb", "http://localhost:3000"),
            ("http://127.0.0.1/cb", "http://127.0.0.1"),
            ("org.example.app:/back", "org.example.app:"),
        ] {
            assert_eq!(RedirectAddress::new(good).unwrap().source(), source);
        }
        for bad in [
            "",
            "http://app.example.org/back",
            "http://localhost.example.org/",
            "http://127.0.0.1.example.org/",
            "https://user@app.example.org/",
            "https://localhost:x/",
            "https://app.example.org:/",
            "https://app.example.org/#part",
            "https://*.example.org/",
            "https://app.example.org;script-src/",
            "https:/app.example.org",
            "https:///back",
            "javascript:alert(1)",
            "data:text/html,x",
            "myapp:/back",
            "org.example.app:back",
            "/back",
            "https://app.example.org/a b",
            "https://app.example.org/a\r\nX: y",
        ] {
            assert!(RedirectAddress::new(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn scopes_go_by_their_names() {
        for scope in ApiScope::ALL {
            assert_eq!(scope.name().parse::<ApiScope>().unwrap(), scope);
            assert_eq!(serde_json::to_value(scope).unwrap(), scope.name());
        }
        assert!("email".parse::<ApiScope>().is_err());
        for part in ApiPart::all() {
            assert_eq!(part.name().parse::<ApiPart>().unwrap(), part);
            assert_eq!(serde_json::to_value(part).unwrap(), part.name());
        }
        assert_eq!(ApiPart::all().count(), 20);
    }
}
