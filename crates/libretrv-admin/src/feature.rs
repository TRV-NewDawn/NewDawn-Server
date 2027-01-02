//! The features an admin switches on and off while trvd runs. All but [`Feature::starts_on`]'s are off until
//! trvd.yaml's `features` or an admin says otherwise.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::types::InvalidValue;

/// Something a [`Feature`] does not work without.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// The account web page.
    Site,
    /// A mail server that a test mail went through.
    Mail,
    /// The HTTP API.
    Api,
    /// trvd.yaml's `api.feed`.
    Feed,
    /// trvd.yaml's `auth.public_url`.
    PublicUrl,
    /// trvd.yaml's `auth.public_url`, with https and a host name.
    SecureUrl,
    /// trvd.yaml's `discord`.
    DiscordApp,
    /// The addresses that logins came from.
    Addresses,
    /// trvd.yaml's `world.data_dir`.
    DataDir,
    /// Another feature.
    Feature(Feature),
}

impl Need {
    /// What is needed, for whoever switches the feature.
    pub fn text(self) -> &'static str {
        match self {
            Self::Site => "the account web page (auth.mode libre)",
            Self::Mail => "a mail server that is set up and tested",
            Self::Api => "the HTTP API",
            Self::Feed => "api.feed in trvd.yaml",
            Self::PublicUrl => "auth.public_url in trvd.yaml",
            Self::SecureUrl => "auth.public_url in trvd.yaml, with https and a host name",
            Self::DiscordApp => "discord in trvd.yaml",
            Self::Addresses => "admin.address_days above 0 in trvd.yaml",
            Self::DataDir => "world.data_dir in trvd.yaml",
            Self::Feature(feature) => feature.title(),
        }
    }
}

macro_rules! features {
    ($($(#[$doc:meta])* $feature:ident, $name:literal, $title:literal, $text:literal, [$($need:expr),*];)*) => {
        /// A feature that is switched alone.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub enum Feature { $($(#[$doc])* $feature,)* }

        impl Feature {
            /// Every feature, in the order the lists have.
            pub const ALL: &[Self] = &[$(Self::$feature,)*];

            /// Its name on the wire.
            pub fn name(self) -> &'static str {
                match self { $(Self::$feature => $name,)* }
            }

            /// What it is called.
            pub fn title(self) -> &'static str {
                match self { $(Self::$feature => $title,)* }
            }

            /// What it does.
            pub fn text(self) -> &'static str {
                match self { $(Self::$feature => $text,)* }
            }

            /// What it does not work without.
            pub fn needs(self) -> &'static [Need] {
                match self { $(Self::$feature => &[$($need),*],)* }
            }
        }
    };
}

features! {
    /// The account page renames.
    NameChange, "name_change", "In-Game Name change",
        "Players change their In-Game Name on the account page.", [Need::Site];
    /// The list of what is signed in, and the security history.
    Devices, "devices", "Devices and security history",
        "Players see what is signed in to their account, sign single devices out and read their security history.", [Need::Site];
    /// The browsers that skip the 2FA code for a while.
    TrustedBrowsers, "trusted_browsers", "Trusted browsers",
        "Players with 2FA let a browser sign in without the code for 30 days, and end that in their list of devices.", [Need::Site, Need::Feature(Feature::Devices)];
    /// Sign-ins without a password.
    Passkeys, "passkeys", "Passkeys",
        "Players sign in on the website with a fingerprint, a face, a phone or a security key.", [Need::Site, Need::SecureUrl];
    /// Mails about sign-ins from new devices.
    DeviceMails, "device_mails", "Mails about new devices",
        "Mails a player when a new device signs in, with a link for when it was not them.", [Need::Site, Need::Mail];
    /// The download of a player's own data.
    DataDownload, "data_download", "Data download",
        "Players download what the server keeps about them.", [Need::Site];
    /// The deletion of an account by its player.
    AccountDeletion, "account_deletion", "Account deletion",
        "Players delete their own account, 7 days after they ask.", [Need::Site];
    /// The themes of the site and the launcher.
    Themes, "themes", "Themes",
        "The account page and the launcher wear the season's or the event's colours, and players pick their own.", [Need::Site];
    /// The account page in the launcher.
    LauncherAccount, "launcher_account", "Account in the launcher",
        "Players manage their account in the launcher as on the account page.", [Need::Site];
    /// Bug reports from the launcher.
    BugReports, "bug_reports", "Bug reports",
        "Players report problems from the launcher and read the answer there.", [Need::Site];
    /// The list of mods the launcher turns off.
    ModBans, "mod_bans", "Banned mods",
        "The launcher turns the mods on your list off before the game starts.", [Need::Site];
    /// Events for the Discord bot.
    DiscordBot, "discord_bot", "Discord bot",
        "Tells the Discord bot what happens on the server, for its alerts to staff.", [Need::Api, Need::Feed];
    /// Discord accounts on the account page.
    DiscordConnect, "discord_connect", "Discord accounts",
        "Players connect their Discord account on the account page, and the Discord bot then knows their player.", [Need::Site, Need::SecureUrl, Need::DiscordApp];
    /// Appeals of banned players.
    Appeals, "appeals", "Appeals",
        "Banned players read why on the account page and can write one appeal, which you answer in the inbox.", [Need::Site];
    /// Redeem codes on the account page.
    RedeemPage, "redeem_page", "Redeem codes on the website",
        "Players redeem a code on the account page, without being in the game.", [Need::Site];
    /// The players' invite links.
    InviteLinks, "invite_links", "Invite links",
        "Players invite friends with a link and get the reward you set once a friend has played.", [Need::Site, Need::PublicUrl, Need::Addresses];
    /// Players' requests for an app of the HTTP API.
    AppRequests, "app_requests", "App requests",
        "Players ask for an app of the HTTP API on the account page, and you approve or refuse it.", [Need::Site, Need::Api];
    /// Sign-ins on other websites.
    OpenId, "openid", "Sign-in for other websites",
        "Players sign in on other websites with their account here, which tells them only the In-Game Name and account number.", [Need::Site, Need::Api, Need::SecureUrl];
    /// The charts of the admin page.
    Charts, "charts", "Charts",
        "Draws players, sign-ups, money and load over time in the admin page.", [];
    /// The watch over money.
    MoneyWatch, "money_watch", "Money watch",
        "Shows where credits, cubits and flux come from and go, and the days that stand out.", [];
    /// A player's timeline.
    Timeline, "timeline", "Player timeline",
        "Lists what happened to a player by time, in the admin page.", [];
    /// The news.
    News, "news", "News",
        "Posts news and patch notes on the website, in a feed and in the launcher.", [Need::Site];
    /// The calendar page.
    Calendar, "calendar", "Calendar",
        "Shows the coming events and resets on the website.", [Need::Site, Need::Api];
    /// The leaderboards page.
    Leaderboards, "leaderboards", "Leaderboards",
        "Shows the leaderboards on the website.", [Need::Site, Need::Api];
    /// The past winners page.
    Winners, "winners", "Past winners",
        "Keeps the first places of each contest and shows them on the website.", [Need::Site, Need::Api];
    /// The players' pages.
    Profiles, "profiles", "Player profiles",
        "Shows the players who made their profile public on the website.", [Need::Site, Need::Api];
    /// The clubs' pages.
    ClubPages, "club_pages", "Club pages",
        "Shows the clubs on the website.", [Need::Site, Need::Api];
    /// The market page.
    MarketPage, "market", "Market",
        "Keeps the Marketplace's asking prices by day and shows them on the website.", [Need::Site, Need::Api];
    /// The status page.
    StatusPage, "status", "Status page",
        "Checks the server's parts and shows on the website whether they work.", [Need::Site, Need::Api];
    /// The load test.
    LoadTest, "load_test", "Load test",
        "Admins fill a world with test players to see how many it bears.", [];
    /// What admins plan for later.
    Scheduler, "scheduler", "Scheduler",
        "Admins plan announcements, events, gifts, restarts and sign-ups for later, once or again and again.", [];
    /// The mail that admins write to players.
    PlayerMail, "player_mail", "Mail to players",
        "Admins write a mail to one player, or news to all who agreed to it on the account page.", [Need::Site, Need::Mail];
    /// The map of links between accounts.
    AccountLinks, "account_links", "Links between players",
        "Draws which players share an address, invited each other or give things away one way, in the admin page.", [];
    /// The addresses of other programs that are told of events.
    Webhooks, "webhooks", "Webhooks",
        "Tells other programs, such as a Discord channel, what happens on the server.", [];
    /// The map of a world with its dungeons and players.
    WorldMap, "world_map", "World map",
        "Shows a world's dungeons and players on a live map in the admin page, and on a public link that you make for one world.", [Need::Site, Need::PublicUrl];
    /// The players' overlays for their streams.
    StreamOverlay, "stream_overlay", "Stream overlay",
        "Lets players make a link for OBS that shows their mastery, power rank, rare drops and event timers.", [Need::Site, Need::PublicUrl];
    /// The public events as they happen.
    LiveFeed, "live_feed", "Live feed",
        "Other sites and programs can listen to rare drops, contests and the server's state as they happen.", [Need::Api];
    /// The part of the API's page that sends requests.
    ApiTry, "api_try", "Try the API",
        "The API's page sends requests and shows them in five programming languages.", [Need::Site, Need::Api];
    /// What all players work toward together.
    CommunityGoals, "community_goals", "Community goals",
        "All players work toward a goal together, such as an amount of ore, and may get a gift when it is reached.", [];
    /// Builds that players show and vote on.
    Showcase, "showcase", "Build showcase",
        "Players show their cornerstone or club world on the website and vote, in rounds that admins open.", [Need::Site];
    /// What a player has of each collection, what it lacks and where that comes from.
    CollectionTracker, "collection_tracker", "Collection tracker",
        "Players see on the website what they have of each collection, what they lack and where it comes from.", [Need::Site];
    /// The website and the mails in the reader's language.
    Languages, "languages", "Languages",
        "The website and the mails come in the language that a player picks or their browser asks for.", [Need::Site];
    /// The server's version in the launcher.
    ServerVersion, "server_version", "Server version in the launcher",
        "The launcher shows which version of the server is running.", [Need::Site];
    /// How many launchers are open.
    LauncherCount, "launcher_count", "Open launchers",
        "The launcher shows how many players have it open with this server. Only the number is told, and nothing is kept.", [Need::Site];
    /// The colours that the launcher takes for this server.
    LauncherColours, "launcher_colours", "Own colours in the launcher",
        "The launcher takes this server's two colours while a player has it selected.", [Need::Site];
    /// The Network's list of servers.
    NetworkList, "network_list", "Server list",
        "Shows this server in the list that every New Dawn Launcher has, with its name, tags and number of players.", [Need::Site, Need::PublicUrl];
    /// The update log in the launcher.
    UpdateLog, "update_log", "Update log",
        "Launchers show what each version of the game, the launcher and this server changed. The Network passes it on to them.", [Need::Site, Need::Feature(Feature::NetworkList)];
    /// One account of the Network's for many servers.
    NetworkAccounts, "network_accounts", "Network accounts",
        "Players play only with an account of the Network, which works on every server that takes it. Sign-up here closes, and a player who has an account here connects it.", [Need::Site, Need::Feature(Feature::NetworkList)];
    /// The marks by which second Network accounts of one person are found.
    OnePlayerPerPc, "one_player_per_pc", "One Network account on a PC",
        "Characters of two Network accounts cannot be in the game on one PC at the same time, and the admin pages show which players share a PC. The launcher sends a mark of the PC for it, made for this server alone, that says nothing else of it. It is kept as long as login addresses are.", [Need::Feature(Feature::NetworkAccounts)];
    /// The sign-up in the launcher.
    LauncherSignUp, "launcher_sign_up", "Sign-up in the launcher",
        "Players make their account in the launcher. It cannot show the human check, so the mailed code and the limits for each address stand alone.", [Need::Site];
    /// The outline of the land past the draw distance.
    FarLand, "far_land", "Far land",
        "Players whose game asks for it see the outline of the land up to 1024 blocks away.", [];
    /// Tiny Quests.
    TinyQuests, "tiny_quests", "Tiny Quests",
        "Finished dungeons leave a station where players send their allies on Tiny Quests for rewards.", [];
    /// Battle Block.
    BattleBlock, "battle_block", "Battle Block",
        "Players buy Battle Block at the Battle Block Battery, and each one takes a blow that would have killed them.", [];
    /// The server's own titles.
    ServerTitles, "server_titles", "Titles of this server",
        "You give players this server's own titles, such as Developer, on their page. Nothing else gives them.", [];
    /// The looks of players' names.
    NameStyles, "name_styles", "Name styles",
        "Names have the colors and effects that you gave them on a player's page. Only the New Dawn client shows them.", [];
    /// Several of a store product at once.
    BuyMany, "buy_many", "Buying several at once",
        "Players whose game asks for it buy up to 100 of a store product with one click.", [];
    /// Several loot boxes at once.
    OpenMany, "open_many", "Opening several boxes at once",
        "Players whose game asks for it open up to 100 loot boxes with one click. Each box is drawn as if opened alone.", [];
    /// Emotes past the original's.
    CustomEmotes, "custom_emotes", "Custom emotes",
        "Players whose game has them can play the server's own dances, each with the name of who made it. Others see the plain dance.", [];
    /// Addresses in chat.
    ChatLinks, "chat_links", "Links in chat",
        "Players can only write links to the sites you list. Developers can write any.", [];
    /// Every bag slot from the start.
    FullBags, "full_bags", "Full bags",
        "Every player has all bag slots, new and old players alike. Bags grow at the next time they enter a world.", [];
    /// A slower sky.
    LongDays, "long_days", "Long days",
        "Day and night take 24 minutes in place of 8. Players see it at the next time they enter a world.", [];
    /// The data files in the admin panel.
    DataFiles, "data_files", "Data files",
        "Owners change what chests, boxes, bosses and mobs give, and other numbers of the game, in the admin panel.", [Need::DataDir];
}

impl Feature {
    /// Whether it is on until an admin switches it off.
    pub fn starts_on(self) -> bool {
        self == Self::LauncherCount
    }

    /// The admin methods that are refused while it is off.
    pub fn methods(self) -> &'static [&'static str] {
        match self {
            Self::BugReports => &["bugs.list", "bugs.show", "bugs.set", "bugs.delete"],
            Self::ModBans => &["mods.banned", "mods.ban", "mods.allow"],
            Self::Appeals => &["appeals.list", "appeals.answer"],
            Self::AppRequests => &["api.requests", "api.request_answer"],
            Self::InviteLinks => &["invite.reward", "invite.reward_set"],
            Self::OpenId => &["api.openid_key"],
            Self::Charts => &["server.history"],
            Self::MoneyWatch => &["economy.watch"],
            Self::News => &["news.list", "news.save", "news.delete"],
            Self::Timeline => &["account.timeline", "account.sign_ins"],
            // bench.stop stays, for a test that runs when it is switched off.
            Self::LoadTest => &["bench.set"],
            Self::Scheduler => &[
                "schedule.list",
                "schedule.save",
                "schedule.pause",
                "schedule.delete",
            ],
            Self::PlayerMail => &["mail.preview", "mail.send", "mail.mailings", "mail.stop"],
            Self::AccountLinks => &["watch.links"],
            Self::Webhooks => &[
                "webhook.list",
                "webhook.save",
                "webhook.secret",
                "webhook.switch",
                "webhook.test",
                "webhook.delete",
            ],
            Self::WorldMap => &[
                "world.map",
                "world.map_links",
                "world.map_link",
                "world.map_end",
            ],
            Self::CommunityGoals => &["goals.list", "goals.save", "goals.delete"],
            Self::Showcase => &[
                "showcase.list",
                "showcase.picture",
                "showcase.open",
                "showcase.close",
                "showcase.decide",
            ],
            Self::NetworkList => &["network.show", "network.set"],
            Self::DataFiles => &[
                "data.files",
                "data.show",
                "data.check",
                "data.save",
                "data.restore",
            ],
            Self::ChatLinks => &["site.chat_links"],
            Self::UpdateLog => &["updates.list", "updates.save", "updates.delete"],
            Self::LauncherColours => &["site.launcher_colours"],
            Self::NameStyles => &[
                "account.name_style",
                "account.name_style_check",
                "account.name_style_set",
            ],
            Self::NameChange
            | Self::StreamOverlay
            | Self::LiveFeed
            | Self::ApiTry
            | Self::Devices
            | Self::TrustedBrowsers
            | Self::Passkeys
            | Self::RedeemPage
            | Self::DeviceMails
            | Self::DataDownload
            | Self::AccountDeletion
            | Self::Themes
            | Self::LauncherAccount
            | Self::Calendar
            | Self::Leaderboards
            | Self::Winners
            | Self::Profiles
            | Self::ClubPages
            | Self::MarketPage
            | Self::StatusPage
            | Self::CollectionTracker
            | Self::Languages
            | Self::ServerVersion
            | Self::LauncherCount
            | Self::DiscordBot
            | Self::NetworkAccounts
            | Self::OnePlayerPerPc
            | Self::LauncherSignUp
            | Self::FarLand
            | Self::TinyQuests
            | Self::BattleBlock
            | Self::BuyMany
            | Self::OpenMany
            | Self::CustomEmotes
            | Self::ServerTitles
            | Self::FullBags
            | Self::LongDays
            | Self::DiscordConnect => &[],
        }
    }

    /// The feature that the admin method `method` belongs to.
    pub fn of_method(method: &str) -> Option<Self> {
        let mut all = Self::ALL.iter().copied();
        all.find(|feature| feature.methods().contains(&method))
    }
}

impl fmt::Display for Feature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl From<Feature> for String {
    fn from(feature: Feature) -> Self {
        feature.name().to_owned()
    }
}

impl FromStr for Feature {
    type Err = InvalidValue;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let all = Self::ALL.iter().copied();
        all.clone()
            .find(|feature| feature.name() == text)
            .ok_or_else(|| {
                let names: Vec<_> = all.map(Self::name).collect();
                InvalidValue::new(format!("no such feature; there are {}", names.join(", ")))
            })
    }
}

impl TryFrom<String> for Feature {
    type Error = InvalidValue;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

/// Parameters of `feature.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeatureSetParams {
    /// Whether they are on from now.
    pub on: bool,
    /// Which.
    pub features: Vec<Feature>,
}

/// What a feature needs, as `feature.list` tells it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureNeed {
    /// What.
    pub text: String,
    /// Whether it is there.
    pub met: bool,
}

/// A feature, as `feature.list` tells it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureInfo {
    /// Its name, for `feature.set`.
    pub name: String,
    /// What it is called.
    pub title: String,
    /// What it does.
    pub text: String,
    /// Whether it is switched on.
    pub on: bool,
    /// Whether it works: on, with all it needs.
    pub works: bool,
    /// What it needs.
    pub needs: Vec<FeatureNeed>,
    /// The admin methods that are refused while it is off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub methods: Vec<String>,
    /// The method that switches it when `feature.set` does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switch: Option<String>,
}

/// Result of `feature.list` and `feature.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureList {
    /// Every feature.
    pub features: Vec<FeatureInfo>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_feature_has_its_own_name() {
        for feature in Feature::ALL {
            assert_eq!(feature.name().parse::<Feature>().unwrap(), *feature);
        }
        assert!("nothing".parse::<Feature>().is_err());
    }

    #[test]
    fn only_the_open_launchers_start_on() {
        let on = Feature::ALL.iter().filter(|feature| feature.starts_on());
        assert_eq!(on.collect::<Vec<_>>(), [&Feature::LauncherCount]);
    }

    #[test]
    fn its_methods_are_there() {
        for method in Feature::ALL.iter().flat_map(|feature| feature.methods()) {
            assert!(crate::request::METHODS.contains(method), "{method}");
        }
    }

    #[test]
    fn no_feature_waits_for_itself() {
        fn walk(feature: Feature, depth: usize) {
            assert!(depth < Feature::ALL.len(), "{feature} waits in a circle");
            for need in feature.needs() {
                if let Need::Feature(other) = need {
                    walk(*other, depth + 1);
                }
            }
        }
        for feature in Feature::ALL {
            walk(*feature, 0);
        }
    }
}
