//! Moderation (migrations 0037 and 0041): bans, chat mutes, trade blocks and kicks of accounts,
//! and the spam reports players file. It also holds the server switches an admin sets at run
//! time (the maintenance lock and the message of the day). It holds the notes admins keep on an
//! account, the addresses accounts log in from and the addresses no one may connect from.

use std::fmt;

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;
use time::OffsetDateTime;
use zeroize::Zeroizing;

use crate::Store;
use crate::audit::{self, Actor};
use crate::error::{Result, StoreError};
use crate::events::{self, EventKind};
use crate::ids::AccountId;
use crate::links::WHO;
use crate::profile::map_account_fk;
use crate::ts::{self, Ts};

/// The longest reason a sanction keeps, in characters.
pub const REASON_MAX: usize = 200;

/// The longest outcome a resolved report keeps, in characters.
pub const OUTCOME_MAX: usize = 200;

/// The longest message of the day, in characters.
pub const MOTD_MAX: usize = 500;

/// The longest note on an account, in characters.
pub const NOTE_MAX: usize = 500;

/// What a sanction does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SanctionKind {
    /// The account may not log in.
    Ban,
    /// The account's player may not speak in chat.
    Mute,
    /// The account's session was ended or sent to the hub, once.
    Kick,
    /// The account may not trade, at a trading post or in the Marketplace.
    Trade,
}

impl SanctionKind {
    /// Its name, as the row and the admin protocol keep it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ban => "ban",
            Self::Mute => "mute",
            Self::Kick => "kick",
            Self::Trade => "trade",
        }
    }

    fn of_str(text: &str) -> Option<Self> {
        match text {
            "ban" => Some(Self::Ban),
            "mute" => Some(Self::Mute),
            "kick" => Some(Self::Kick),
            "trade" => Some(Self::Trade),
            _ => None,
        }
    }

    /// The audit action of making one.
    fn action(self) -> &'static str {
        match self {
            Self::Ban => "account.ban",
            Self::Mute => "account.mute",
            Self::Kick => "session.kick",
            Self::Trade => "account.trade_block",
        }
    }

    /// The audit action of lifting one.
    fn lift_action(self) -> &'static str {
        match self {
            Self::Mute => "account.unmute",
            Self::Trade => "account.trade_unblock",
            Self::Ban | Self::Kick => "account.unban",
        }
    }
}

impl fmt::Display for SanctionKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The one kind of chat a mute covers ([`NewSanction::channel`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MuteChannel {
    /// The world's local channel.
    Say,
    /// The world's channel.
    World,
    /// The global channels.
    Global,
    /// The clubs' channels.
    Club,
    Whisper,
}

impl MuteChannel {
    /// Every kind, in order.
    pub const ALL: [Self; 5] = [
        Self::Say,
        Self::World,
        Self::Global,
        Self::Club,
        Self::Whisper,
    ];

    /// Its name, as the row and the admin protocol keep it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Say => "say",
            Self::World => "world",
            Self::Global => "global",
            Self::Club => "club",
            Self::Whisper => "whisper",
        }
    }

    /// The kind named `text`.
    #[must_use]
    pub fn of_str(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == text)
    }
}

/// A sanction to make ([`Moderation::sanction`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSanction<'a> {
    /// What it does.
    pub kind: SanctionKind,
    /// A mute's one kind of chat; `None` for every kind (and for a ban or a kick).
    pub channel: Option<MuteChannel>,
    /// Why, 1 to [`REASON_MAX`] characters without control characters.
    pub reason: &'a str,
    /// When a ban or a mute ends; `None` for good. A kick ignores it.
    pub ends_at: Option<OffsetDateTime>,
    /// What its player reads of why; `reason` is the admins' own.
    pub told: Option<&'a str>,
}

/// One sanction of an account's history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SanctionRow {
    pub id: i64,
    pub account: AccountId,
    /// What it does.
    pub kind: SanctionKind,
    /// A mute's one kind of chat.
    pub channel: Option<MuteChannel>,
    /// Why.
    pub reason: String,
    /// When it was made.
    pub created_at: OffsetDateTime,
    /// When it ends; `None` for good.
    pub ends_at: Option<OffsetDateTime>,
    /// When an admin lifted it.
    pub lifted_at: Option<OffsetDateTime>,
    /// Who made it (`uid 1000`, `account 3`, `admin Rick`), when known.
    pub author: Option<String>,
    /// What its player reads of why.
    pub told: Option<String>,
}

impl SanctionRow {
    /// Whether it holds at `now`: a ban or a mute not lifted and not past its end.
    #[must_use]
    pub fn in_force(&self, now: OffsetDateTime) -> bool {
        self.kind != SanctionKind::Kick
            && self.lifted_at.is_none()
            && self.ends_at.is_none_or(|end| end > now)
    }
}

/// One spam report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportRow {
    pub id: i64,
    /// Who reported.
    pub reporter: AccountId,
    /// Whom.
    pub reported: AccountId,
    /// When.
    pub created_at: OffsetDateTime,
    /// When an admin resolved it.
    pub resolved_at: Option<OffsetDateTime>,
    /// What the admin did, as it wrote it.
    pub outcome: Option<String>,
}

/// A note an admin or a moderator wrote on an account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteRow {
    pub id: i64,
    pub account: AccountId,
    /// Who wrote it (`uid 1000`, `account 3`).
    pub author: String,
    /// What it says.
    pub text: String,
    /// When.
    pub created_at: OffsetDateTime,
}

/// Another player who logged in from an address or on a PC that a player did ([`Moderation::alts`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AltRow {
    /// The other account; the first one of a player of the Network.
    pub account: AccountId,
    /// How many addresses the two share.
    pub shared: u32,
    /// How many PCs they share.
    pub pcs: u32,
    /// The other one's last login from one of them.
    pub last_seen: OffsetDateTime,
}

/// A network no connection is taken from ([`Moderation::deny`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddressBanRow {
    pub id: i64,
    /// The network, as `192.0.2.0/24` or one address.
    pub network: String,
    /// The account whose address it was, when it was made from one.
    pub account: Option<AccountId>,
    /// Why.
    pub reason: String,
    /// When it was made.
    pub created_at: OffsetDateTime,
    /// When it ends; `None` for good.
    pub ends_at: Option<OffsetDateTime>,
    /// When an admin lifted it.
    pub lifted_at: Option<OffsetDateTime>,
}

impl AddressBanRow {
    /// Whether it holds at `now`: not lifted and not past its end.
    #[must_use]
    pub fn in_force(&self, now: OffsetDateTime) -> bool {
        self.lifted_at.is_none() && self.ends_at.is_none_or(|end| end > now)
    }
}

/// The longest network text an address ban keeps: an IPv6 address with its prefix.
const NETWORK_MAX: usize = 49;

/// The longest [`SiteSetting::Notice`].
pub const NOTICE_MAX: usize = 500;

/// Most lines of a [`SiteSetting::Notice`].
pub const NOTICE_LINES_MAX: usize = 6;

/// The longest [`SiteSetting::Rules`], [`SiteSetting::Privacy`] and [`SiteSetting::Terms`].
pub const PAGE_MAX: usize = 15_000;

/// A setting of the account site an admin sets at run time, kept over a restart. Its table takes
/// any name: these are the ones there are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SiteSetting {
    /// The notice on the sign-in and sign-up pages.
    Notice,
    /// The address of the launcher's banner picture.
    Banner,
    /// The page that the launcher's banner opens.
    BannerLink,
    /// The mail server that sends the site's codes, as trvd writes it.
    MailServer,
    /// `"1"` once an admin typed back the code of a test mail sent through that server.
    MailProven,
    /// The site key of the sign-up page's human check.
    CaptchaKey,
    /// Whether the account page signs up, `"1"` or `"0"`, over trvd.yaml's `auth.web_signup`.
    WebSignup,
    /// Whether the HTTP API answers, `"1"` or `"0"`, over trvd.yaml's `api.enabled`.
    Api,
    /// The names of the HTTP API's parts that are off, or `none`, over trvd.yaml's `api.off`.
    ApiOff,
    /// The features an admin switched, as trvd writes them, over trvd.yaml's `features`.
    Features,
    /// `"1"` while accounts may ask for a code after their password.
    TwoFactor,
    /// The text of the rules page.
    Rules,
    /// The text of the privacy page.
    Privacy,
    /// The text of the terms page.
    Terms,
    /// The theme of the account site and the launcher; without it, the event's or the season's.
    Theme,
    /// The id of the Discord application that the launcher's status is shown under.
    DiscordApp,
    /// The build that launchers may download ahead, by its name on the file host.
    NextBuild,
    /// The sites whose addresses players may write in chat, with spaces between them.
    ChatLinks,
    /// The banned mods, as trvd writes them ([`Moderation::set_banned_mods`]).
    BannedMods,
    /// `"1"` while the gravest actions wait for a second admin ([`crate::Admins::ask_second`],
    /// which alone may set it).
    SecondAdmin,
    /// What a player gets for a friend its invite link brought, as trvd writes it.
    InviteReward,
    /// The launcher's two colours, as `#rrggbb #rrggbb`.
    LauncherColours,
    /// How the server is shown on the Network's list, as trvd writes it.
    Network,
    /// The texts of the game's Welcome screen, as trvd writes them.
    Welcome,
}

/// A secret of the site settings. No list, log or export holds its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SiteSecret {
    /// The password at the mail server.
    MailPassword,
    /// The secret key of the human check.
    CaptchaSecret,
    /// The keys that sign players in on other websites, as JSON.
    OpenIdKeys,
    /// The key that shows the Network who this server is.
    NetworkKey,
}

impl SiteSecret {
    fn name(self) -> &'static str {
        match self {
            Self::MailPassword => "mail_password",
            Self::CaptchaSecret => "captcha_secret",
            Self::OpenIdKeys => "openid_keys",
            Self::NetworkKey => "network_key",
        }
    }
}

/// The longest [`SiteSetting::BannedMods`]: launchers before 2026.12.12a read 64 KiB of
/// `launcher.json`, and it is a part of that.
pub const BANNED_MODS_MAX: usize = 40_000;

/// The longest [`SiteSetting::InviteReward`].
const REWARD_MAX: usize = 6000;

/// The longest value of the other site settings.
const SITE_VALUE_MAX: usize = 2000;

/// The longest [`SiteSetting::Banner`] and [`SiteSetting::BannerLink`].
pub const ADDRESS_MAX: usize = 300;

impl SiteSetting {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Notice => "notice",
            Self::Banner => "banner",
            Self::BannerLink => "banner_link",
            Self::MailServer => "mail_server",
            Self::MailProven => "mail_proven",
            Self::CaptchaKey => "captcha_key",
            Self::WebSignup => "web_signup",
            Self::Api => "api",
            Self::ApiOff => "api_off",
            Self::Features => "features",
            Self::TwoFactor => "two_factor",
            Self::Rules => "rules",
            Self::Privacy => "privacy",
            Self::Terms => "terms",
            Self::Theme => "theme",
            Self::DiscordApp => "discord_app",
            Self::NextBuild => "next_build",
            Self::ChatLinks => "chat_links",
            Self::BannedMods => "banned_mods",
            Self::SecondAdmin => "second_admin",
            Self::InviteReward => "invite_reward",
            Self::LauncherColours => "launcher_colours",
            Self::Network => "network",
            Self::Welcome => "welcome",
        }
    }

    fn action(self) -> &'static str {
        match self {
            Self::Notice => "server.notice",
            Self::Banner | Self::BannerLink => "server.banner",
            Self::MailServer => "mail.set",
            Self::MailProven => "mail.confirm",
            Self::CaptchaKey => "captcha.set",
            Self::WebSignup => "auth.signup_web",
            Self::Api | Self::ApiOff => "api.set",
            Self::Features => "feature.set",
            Self::TwoFactor => "auth.two_factor",
            Self::Rules | Self::Privacy | Self::Terms => "site.page_set",
            Self::Theme => "site.theme",
            Self::DiscordApp => "site.discord_app",
            Self::NextBuild => "site.next_build",
            Self::ChatLinks => "site.chat_links",
            Self::BannedMods => "mods.ban",
            Self::SecondAdmin => "admins.second",
            Self::InviteReward => "invite.reward_set",
            Self::LauncherColours => "site.launcher_colours",
            Self::Network => "network.set",
            Self::Welcome => "server.welcome",
        }
    }

    fn check(self, value: &str) -> Result<()> {
        match self {
            Self::Notice => {
                if value.split('\n').count() > NOTICE_LINES_MAX {
                    return Err(StoreError::InvalidInput(format!(
                        "a notice must be at most {NOTICE_LINES_MAX} lines"
                    )));
                }
                check_text("a notice", &value.replace('\n', " "), NOTICE_MAX)
            }
            Self::Banner | Self::BannerLink => {
                if !value.starts_with("https://") {
                    let why = "a banner's address must start with https://";
                    return Err(StoreError::InvalidInput(why.to_owned()));
                }
                check_text("a banner's address", value, ADDRESS_MAX)
            }
            Self::Rules | Self::Privacy | Self::Terms => {
                check_text("a page", &value.replace('\n', " "), PAGE_MAX)
            }
            Self::BannedMods => check_text("the list of banned mods", value, BANNED_MODS_MAX),
            Self::InviteReward => check_text("a reward", value, REWARD_MAX),
            // Empty when no site is allowed.
            Self::ChatLinks if value.is_empty() => Ok(()),
            Self::ChatLinks
            | Self::MailServer
            | Self::MailProven
            | Self::CaptchaKey
            | Self::WebSignup
            | Self::Api
            | Self::ApiOff
            | Self::Features
            | Self::TwoFactor
            | Self::Theme
            | Self::DiscordApp
            | Self::NextBuild
            | Self::LauncherColours
            | Self::Network
            | Self::Welcome
            | Self::SecondAdmin => check_text("a site setting", value, SITE_VALUE_MAX),
        }
    }
}

/// A switch an admin sets at run time, kept over a restart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerSetting {
    /// Only staff log in: `"1"` while on.
    Locked,
    /// The line every player reads at login.
    Motd,
}

impl ServerSetting {
    fn name(self) -> &'static str {
        match self {
            Self::Locked => "locked",
            Self::Motd => "motd",
        }
    }

    fn action(self) -> &'static str {
        match self {
            Self::Locked => "server.lock",
            Self::Motd => "server.motd",
        }
    }
}

/// Checks a free text of at most `max` characters: not blank, no control characters.
pub(crate) fn check_text(what: &str, text: &str, max: usize) -> Result<()> {
    if text.trim().is_empty() || text.chars().count() > max || text.chars().any(char::is_control) {
        return Err(StoreError::InvalidInput(format!(
            "{what} must be 1 to {max} characters, not blank, without control characters"
        )));
    }
    Ok(())
}

pub(crate) const SANCTION_COLUMNS: &str =
    "id, account_id, kind, channel, reason, created_at, ends_at, lifted_at, author, told";

pub(crate) fn sanction_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SanctionRow> {
    let bad = |column: usize, text: &str| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            format!("unknown value {text:?}").into(),
        )
    };
    let kind: String = row.get(2)?;
    let channel: Option<String> = row.get(3)?;
    Ok(SanctionRow {
        id: row.get(0)?,
        account: AccountId(row.get(1)?),
        kind: SanctionKind::of_str(&kind).ok_or_else(|| bad(2, &kind))?,
        channel: match channel {
            Some(text) => Some(MuteChannel::of_str(&text).ok_or_else(|| bad(3, &text))?),
            None => None,
        },
        reason: row.get(4)?,
        created_at: row.get::<_, Ts>(5)?.0,
        ends_at: row.get::<_, Option<Ts>>(6)?.map(|ts| ts.0),
        lifted_at: row.get::<_, Option<Ts>>(7)?.map(|ts| ts.0),
        author: row.get(8)?,
        told: row.get(9)?,
    })
}

/// Sanction `id`.
pub(crate) fn sanction_of(conn: &Connection, id: i64) -> Result<SanctionRow> {
    let sql = format!("SELECT {SANCTION_COLUMNS} FROM sanctions WHERE id = ?1");
    let row = conn.query_row(&sql, [id], sanction_from_row).optional()?;
    row.ok_or(StoreError::SanctionNotFound(id))
}

/// Lifts `row` at `now`, audited, in the caller's transaction.
pub(crate) fn lift_row(
    conn: &Connection,
    actor: Actor,
    row: &SanctionRow,
    now: OffsetDateTime,
) -> Result<()> {
    conn.execute(
        "UPDATE sanctions SET lifted_at = ?2 WHERE id = ?1",
        params![row.id, Ts(now)],
    )?;
    let note = format!("sanction {} lifted", row.id);
    let target = row.account.audit_target();
    audit::note(conn, actor, row.kind.lift_action(), &target, &note)?;
    Ok(())
}

/// The bans (or mutes) of `account` in force at `now`, the one that ends last first.
pub(crate) fn in_force_of(
    conn: &Connection,
    account: AccountId,
    kind: SanctionKind,
    now: OffsetDateTime,
) -> Result<Vec<SanctionRow>> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {SANCTION_COLUMNS} FROM sanctions
         WHERE account_id = ?1 AND kind = ?2 AND lifted_at IS NULL
           AND (ends_at IS NULL OR ends_at > ?3)
         ORDER BY ends_at IS NOT NULL, ends_at DESC, id DESC"
    ))?;
    let rows = statement.query_map(params![account, kind.as_str(), Ts(now)], sanction_from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) const REPORT_COLUMNS: &str =
    "id, reporter_id, reported_id, created_at, resolved_at, outcome";

pub(crate) fn report_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ReportRow> {
    Ok(ReportRow {
        id: row.get(0)?,
        reporter: AccountId(row.get(1)?),
        reported: AccountId(row.get(2)?),
        created_at: row.get::<_, Ts>(3)?.0,
        resolved_at: row.get::<_, Option<Ts>>(4)?.map(|ts| ts.0),
        outcome: row.get(5)?,
    })
}

fn report(conn: &Connection, id: i64) -> Result<ReportRow> {
    conn.query_row(
        &format!("SELECT {REPORT_COLUMNS} FROM spam_reports WHERE id = ?1"),
        [id],
        report_from_row,
    )
    .optional()?
    .ok_or(StoreError::ReportNotFound(id))
}

pub(crate) const NOTE_COLUMNS: &str = "id, account_id, author, text, created_at";

pub(crate) fn note_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<NoteRow> {
    Ok(NoteRow {
        id: row.get(0)?,
        account: AccountId(row.get(1)?),
        author: row.get(2)?,
        text: row.get(3)?,
        created_at: row.get::<_, Ts>(4)?.0,
    })
}

const BAN_COLUMNS: &str = "id, network, account_id, reason, created_at, ends_at, lifted_at";

fn address_ban_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AddressBanRow> {
    Ok(AddressBanRow {
        id: row.get(0)?,
        network: row.get(1)?,
        account: row.get::<_, Option<i64>>(2)?.map(AccountId),
        reason: row.get(3)?,
        created_at: row.get::<_, Ts>(4)?.0,
        ends_at: row.get::<_, Option<Ts>>(5)?.map(|ts| ts.0),
        lifted_at: row.get::<_, Option<Ts>>(6)?.map(|ts| ts.0),
    })
}

fn address_ban(conn: &Connection, id: i64) -> Result<AddressBanRow> {
    conn.query_row(
        &format!("SELECT {BAN_COLUMNS} FROM address_bans WHERE id = ?1"),
        [id],
        address_ban_from_row,
    )
    .optional()?
    .ok_or(StoreError::AddressBanNotFound(id))
}

/// Checks a network's text: an address or an address with a prefix, as its caller parsed it.
fn check_network(network: &str) -> Result<()> {
    let fits = !network.is_empty()
        && network.len() <= NETWORK_MAX
        && network
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || matches!(byte, b'.' | b':' | b'/'));
    if fits {
        Ok(())
    } else {
        Err(StoreError::InvalidInput(format!(
            "a network must be an address, or an address and a prefix, of at most {NETWORK_MAX} \
             characters"
        )))
    }
}

/// The audit note of an address ban: its id and end, never the address.
fn ban_note(id: i64, ends_at: Option<OffsetDateTime>) -> String {
    match ends_at {
        Some(end) => format!(
            "address ban {id}; until {}",
            ts::format(end).unwrap_or_default()
        ),
        None => format!("address ban {id}; for good"),
    }
}

/// Writes one address ban and its audit row on `tx`.
/// An end as an event has it, null for none.
fn until(ends_at: Option<OffsetDateTime>) -> Option<String> {
    ends_at.and_then(|end| ts::format(end).ok())
}

fn insert_ban(
    tx: &Connection,
    actor: Actor,
    network: &str,
    account: Option<AccountId>,
    reason: &str,
    ends_at: Option<OffsetDateTime>,
) -> Result<AddressBanRow> {
    check_text("a reason", reason, REASON_MAX)?;
    check_network(network)?;
    let now = ts::now();
    if ends_at.is_some_and(|end| end <= now) {
        return Err(StoreError::InvalidInput("the end must be after now".into()));
    }
    tx.execute(
        "INSERT INTO address_bans (network, account_id, reason, created_at, ends_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![network, account, reason, Ts(now), ends_at.map(Ts)],
    )?;
    let id = tx.last_insert_rowid();
    let target = account.map_or_else(|| "server".to_owned(), AccountId::audit_target);
    audit::note(tx, actor, "access.deny", &target, &ban_note(id, ends_at))?;
    let details = json!({ "network": true, "until": until(ends_at) });
    events::record(tx, EventKind::Denied, account, &details)?;
    address_ban(tx, id)
}

/// Moderation operations; obtained from [`Store::moderation`].
pub struct Moderation<'s> {
    pub(crate) store: &'s mut Store,
}

impl Moderation<'_> {
    /// Makes a sanction of `account`, audited as `account.ban`, `account.mute` or
    /// `session.kick` with its id, end and channel (never its reason, which the row keeps).
    pub fn sanction(
        &mut self,
        actor: Actor,
        account: AccountId,
        new: &NewSanction<'_>,
    ) -> Result<SanctionRow> {
        self.sanction_by(actor, None, account, new)
    }

    /// [`Moderation::sanction`], its row naming `author` as who made it.
    pub fn sanction_by(
        &mut self,
        actor: Actor,
        author: Option<&str>,
        account: AccountId,
        new: &NewSanction<'_>,
    ) -> Result<SanctionRow> {
        check_text("a reason", new.reason, REASON_MAX)?;
        if let Some(told) = new.told {
            check_text("what the player reads", told, REASON_MAX)?;
        }
        let now = ts::now();
        let ends_at = match new.kind {
            SanctionKind::Kick => Some(now),
            SanctionKind::Ban | SanctionKind::Mute | SanctionKind::Trade => new.ends_at,
        };
        if new.kind != SanctionKind::Kick && ends_at.is_some_and(|end| end <= now) {
            return Err(StoreError::InvalidInput("the end must be after now".into()));
        }
        let channel = match new.kind {
            SanctionKind::Mute => new.channel,
            SanctionKind::Ban | SanctionKind::Kick | SanctionKind::Trade => None,
        };
        let tx = self.store.conn.transaction()?;
        tx.execute(
            "INSERT INTO sanctions (account_id, kind, channel, reason, created_at, ends_at, author, told)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                account,
                new.kind.as_str(),
                channel.map(MuteChannel::as_str),
                new.reason,
                Ts(now),
                ends_at.map(Ts),
                author,
                new.told
            ],
        )
        .map_err(|err| map_account_fk(err, account))?;
        let id = tx.last_insert_rowid();
        let end = match (new.kind, ends_at) {
            (SanctionKind::Kick, _) => String::new(),
            (_, Some(end)) => format!("; until {}", ts::format(end).unwrap_or_default()),
            (_, None) => "; for good".to_owned(),
        };
        let on = channel.map_or_else(String::new, |channel| {
            format!("; {} only", channel.as_str())
        });
        let note = format!("sanction {id}{end}{on}");
        audit::note(
            &tx,
            actor,
            new.kind.action(),
            &account.audit_target(),
            &note,
        )?;
        let kind = match new.kind {
            SanctionKind::Ban => Some(EventKind::Banned),
            SanctionKind::Mute => Some(EventKind::Muted),
            SanctionKind::Trade => Some(EventKind::TradeBlocked),
            SanctionKind::Kick => None,
        };
        if let Some(kind) = kind {
            let details = json!({ "until": until(ends_at) });
            events::record(&tx, kind, Some(account), &details)?;
        }
        let row = sanction_of(&tx, id)?;
        tx.commit()?;
        Ok(row)
    }

    /// Lifts every ban (or every mute, or trade block) of `account` that holds now, audited as
    /// `account.unban`, `account.unmute` or `account.trade_unblock`; returns how many it lifted
    /// (none: nothing written).
    pub fn lift(&mut self, actor: Actor, account: AccountId, kind: SanctionKind) -> Result<usize> {
        let now = ts::now();
        let tx = self.store.conn.transaction()?;
        let lifted = tx.execute(
            "UPDATE sanctions SET lifted_at = ?3
             WHERE account_id = ?1 AND kind = ?2 AND lifted_at IS NULL
               AND (ends_at IS NULL OR ends_at > ?3)",
            params![account, kind.as_str(), Ts(now)],
        )?;
        if lifted > 0 {
            let note = format!("{lifted} lifted");
            audit::note(
                &tx,
                actor,
                kind.lift_action(),
                &account.audit_target(),
                &note,
            )?;
            tx.commit()?;
        }
        Ok(lifted)
    }

    /// Lifts sanction `id` alone, audited as [`Moderation::lift`] is; refused when it does not hold
    /// now.
    pub fn lift_one(&mut self, actor: Actor, id: i64) -> Result<SanctionRow> {
        let now = ts::now();
        let tx = self.store.conn.transaction()?;
        let row = sanction_of(&tx, id)?;
        if !row.in_force(now) {
            return Err(StoreError::SanctionOver(id));
        }
        lift_row(&tx, actor, &row, now)?;
        tx.commit()?;
        Ok(SanctionRow {
            lifted_at: Some(now),
            ..row
        })
    }

    /// Every ban, mute and trade block in force at `now`, newest first.
    pub fn all_in_force(&mut self, now: OffsetDateTime) -> Result<Vec<SanctionRow>> {
        let mut statement = self.store.conn.prepare_cached(&format!(
            "SELECT {SANCTION_COLUMNS} FROM sanctions
             WHERE kind <> 'kick' AND lifted_at IS NULL AND (ends_at IS NULL OR ends_at > ?1)
             ORDER BY id DESC"
        ))?;
        let rows = statement.query_map([Ts(now)], sanction_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The bans (or mutes) of `account` in force at `now`, the one that ends last first.
    pub fn in_force(
        &mut self,
        account: AccountId,
        kind: SanctionKind,
        now: OffsetDateTime,
    ) -> Result<Vec<SanctionRow>> {
        in_force_of(&self.store.conn, account, kind, now)
    }

    /// Every sanction of `account`, newest first.
    pub fn history(&mut self, account: AccountId) -> Result<Vec<SanctionRow>> {
        let mut statement = self.store.conn.prepare_cached(&format!(
            "SELECT {SANCTION_COLUMNS} FROM sanctions WHERE account_id = ?1 ORDER BY id DESC"
        ))?;
        let rows = statement.query_map([account], sanction_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Files a spam report of `reported` by `reporter`, audited as `chat.report_spam` with the
    /// report's id and the reporter (never the line); returns the report.
    pub fn report(
        &mut self,
        actor: Actor,
        reporter: AccountId,
        reported: AccountId,
    ) -> Result<ReportRow> {
        let tx = self.store.conn.transaction()?;
        tx.execute(
            "INSERT INTO spam_reports (reporter_id, reported_id, created_at) VALUES (?1, ?2, ?3)",
            params![reporter, reported, Ts(ts::now())],
        )
        .map_err(|err| map_account_fk(err, reported))?;
        let id = tx.last_insert_rowid();
        let note = format!("report {id} by {}", reporter.audit_target());
        audit::note(
            &tx,
            actor,
            "chat.report_spam",
            &reported.audit_target(),
            &note,
        )?;
        let details = json!({ "report": id });
        events::record(&tx, EventKind::PlayerReport, Some(reported), &details)?;
        let row = report(&tx, id)?;
        tx.commit()?;
        Ok(row)
    }

    /// The spam reports, oldest first: those not resolved, or all with `all`.
    pub fn reports(&mut self, all: bool) -> Result<Vec<ReportRow>> {
        let mut statement = self.store.conn.prepare_cached(&format!(
            "SELECT {REPORT_COLUMNS} FROM spam_reports
             WHERE ?1 OR resolved_at IS NULL ORDER BY id"
        ))?;
        let rows = statement.query_map([all], report_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// How many spam reports name `account`: those not resolved, and all.
    pub fn reports_against(&mut self, account: AccountId) -> Result<(u32, u32)> {
        let counted = self.store.conn.query_row(
            "SELECT count(*) FILTER (WHERE resolved_at IS NULL), count(*)
             FROM spam_reports WHERE reported_id = ?1",
            [account],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(counted)
    }

    /// Resolves report `id` with `outcome` (what the admin did), audited as `reports.resolve`
    /// with the outcome.
    pub fn resolve(&mut self, actor: Actor, id: i64, outcome: &str) -> Result<ReportRow> {
        check_text("an outcome", outcome, OUTCOME_MAX)?;
        let tx = self.store.conn.transaction()?;
        let before = report(&tx, id)?;
        if before.resolved_at.is_some() {
            return Err(StoreError::ReportResolved(id));
        }
        tx.execute(
            "UPDATE spam_reports SET resolved_at = ?2, outcome = ?3 WHERE id = ?1",
            params![id, Ts(ts::now()), outcome],
        )?;
        let note = format!("report {id}: {outcome}");
        audit::note(
            &tx,
            actor,
            "reports.resolve",
            &before.reported.audit_target(),
            &note,
        )?;
        let row = report(&tx, id)?;
        tx.commit()?;
        Ok(row)
    }

    /// Writes a note on `account` by `author`, audited as `account.note` with its id (never its
    /// text).
    pub fn note(
        &mut self,
        actor: Actor,
        account: AccountId,
        author: &str,
        text: &str,
    ) -> Result<NoteRow> {
        check_text("a note", text, NOTE_MAX)?;
        let tx = self.store.conn.transaction()?;
        tx.execute(
            "INSERT INTO account_notes (account_id, author, text, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![account, author, text, Ts(ts::now())],
        )
        .map_err(|err| map_account_fk(err, account))?;
        let id = tx.last_insert_rowid();
        let note = format!("note {id}");
        audit::note(&tx, actor, "account.note", &account.audit_target(), &note)?;
        let row = tx.query_row(
            &format!("SELECT {NOTE_COLUMNS} FROM account_notes WHERE id = ?1"),
            [id],
            note_from_row,
        )?;
        tx.commit()?;
        Ok(row)
    }

    /// The notes on `account`, newest first.
    pub fn notes(&mut self, account: AccountId) -> Result<Vec<NoteRow>> {
        let mut statement = self.store.conn.prepare_cached(&format!(
            "SELECT {NOTE_COLUMNS} FROM account_notes WHERE account_id = ?1 ORDER BY id DESC"
        ))?;
        let rows = statement.query_map([account], note_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Keeps that `account` logged in from `address` at `now`. Not audited.
    pub fn logged_in_from(
        &mut self,
        account: AccountId,
        address: &str,
        now: OffsetDateTime,
    ) -> Result<()> {
        self.store
            .conn
            .prepare_cached(
                "INSERT INTO login_addresses (account_id, address, first_seen, last_seen)
                 VALUES (?1, ?2, ?3, ?3)
                 ON CONFLICT (account_id, address)
                 DO UPDATE SET last_seen = ?3, logins = logins + 1",
            )?
            .execute(params![account, address, Ts(now)])
            .map_err(|err| map_account_fk(err, account))?;
        Ok(())
    }

    /// Keeps that `account` logged in at `now` on the PC with the mark `pc`. Not audited.
    pub fn logged_in_on(
        &mut self,
        account: AccountId,
        pc: &str,
        now: OffsetDateTime,
    ) -> Result<()> {
        self.store
            .conn
            .prepare_cached(
                "INSERT INTO login_pcs (account_id, pc, last_seen) VALUES (?1, ?2, ?3)
                 ON CONFLICT (account_id, pc) DO UPDATE SET last_seen = ?3",
            )?
            .execute(params![account, pc, Ts(now)])
            .map_err(|err| map_account_fk(err, account))?;
        Ok(())
    }

    /// Deletes the addresses and the PCs last logged in from before `before`; returns how many. Not
    /// audited.
    pub fn forget_addresses(&mut self, before: OffsetDateTime) -> Result<usize> {
        let mut gone = 0;
        for table in ["login_addresses", "login_pcs"] {
            let sql = format!("DELETE FROM {table} WHERE last_seen < ?1");
            gone += self.store.conn.execute(&sql, [Ts(before)])?;
        }
        Ok(gone)
    }

    /// The addresses `account` logged in from, as kept, the latest first.
    pub fn addresses(&mut self, account: AccountId) -> Result<Vec<String>> {
        let mut statement = self.store.conn.prepare_cached(
            "SELECT address FROM login_addresses WHERE account_id = ?1 ORDER BY last_seen DESC",
        )?;
        let rows = statement.query_map([account], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The other players who logged in from an address or on a PC that the player of `account` did:
    /// those of a shared PC first, then the latest seen.
    pub fn alts(&mut self, account: AccountId) -> Result<Vec<AltRow>> {
        let sql = format!(
            "WITH {WHO},
             mine AS (SELECT account FROM who
                 WHERE player = (SELECT player FROM who WHERE account = ?1)),
             found AS (
                 SELECT other.account_id, other.address AS at, 0 AS pc, other.last_seen
                 FROM login_addresses own JOIN login_addresses other ON other.address = own.address
                 WHERE own.account_id IN mine AND other.account_id NOT IN mine
                 UNION ALL
                 SELECT other.account_id, other.pc, 1, other.last_seen
                 FROM login_pcs own JOIN login_pcs other ON other.pc = own.pc
                 WHERE own.account_id IN mine AND other.account_id NOT IN mine)
             SELECT who.player, count(DISTINCT iif(pc, NULL, at)),
                 count(DISTINCT iif(pc, at, NULL)), max(last_seen)
             FROM found JOIN who ON who.account = found.account_id
             GROUP BY 1 ORDER BY max(pc) DESC, 4 DESC, 1"
        );
        let mut statement = self.store.conn.prepare_cached(&sql)?;
        let rows = statement.query_map([account], |row| {
            Ok(AltRow {
                account: AccountId(row.get(0)?),
                shared: row.get(1)?,
                pcs: row.get(2)?,
                last_seen: row.get::<_, Ts>(3)?.0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Bans the address or network `network` (the caller parsed it), audited as `access.deny`
    /// with the ban's id and end (never the address).
    pub fn deny(
        &mut self,
        actor: Actor,
        network: &str,
        reason: &str,
        ends_at: Option<OffsetDateTime>,
    ) -> Result<AddressBanRow> {
        let tx = self.store.conn.transaction()?;
        let row = insert_ban(&tx, actor, network, None, reason, ends_at)?;
        tx.commit()?;
        Ok(row)
    }

    /// Bans every address `account` logged in from, as kept, each audited as [`Self::deny`]'s.
    pub fn deny_account(
        &mut self,
        actor: Actor,
        account: AccountId,
        reason: &str,
        ends_at: Option<OffsetDateTime>,
    ) -> Result<Vec<AddressBanRow>> {
        let addresses = self.addresses(account)?;
        if addresses.is_empty() {
            return Err(StoreError::InvalidInput(format!(
                "no address of account {} is kept",
                account.0
            )));
        }
        let tx = self.store.conn.transaction()?;
        let rows = addresses
            .iter()
            .map(|address| insert_ban(&tx, actor, address, Some(account), reason, ends_at))
            .collect::<Result<Vec<_>>>()?;
        tx.commit()?;
        Ok(rows)
    }

    /// Lifts address ban `id`, audited as `access.undeny`.
    pub fn undeny(&mut self, actor: Actor, id: i64) -> Result<AddressBanRow> {
        let now = ts::now();
        let tx = self.store.conn.transaction()?;
        let before = address_ban(&tx, id)?;
        if !before.in_force(now) {
            return Err(StoreError::InvalidInput(format!(
                "address ban {id} does not hold"
            )));
        }
        tx.execute(
            "UPDATE address_bans SET lifted_at = ?2 WHERE id = ?1",
            params![id, Ts(now)],
        )?;
        let target = before
            .account
            .map_or_else(|| "server".to_owned(), AccountId::audit_target);
        audit::note(
            &tx,
            actor,
            "access.undeny",
            &target,
            &format!("address ban {id} lifted"),
        )?;
        let row = address_ban(&tx, id)?;
        tx.commit()?;
        Ok(row)
    }

    /// The address bans, oldest first: those in force at `now`, or all with `all`.
    pub fn address_bans(&mut self, all: bool, now: OffsetDateTime) -> Result<Vec<AddressBanRow>> {
        let mut statement = self.store.conn.prepare_cached(&format!(
            "SELECT {BAN_COLUMNS} FROM address_bans
             WHERE ?1 OR (lifted_at IS NULL AND (ends_at IS NULL OR ends_at > ?2))
             ORDER BY id"
        ))?;
        let rows = statement.query_map(params![all, Ts(now)], address_ban_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A server switch's value; `None` when it was never set or was cleared.
    pub fn setting(&mut self, setting: ServerSetting) -> Result<Option<String>> {
        let value = self
            .store
            .conn
            .query_row(
                "SELECT value FROM server_settings WHERE name = ?1",
                [setting.name()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value)
    }

    /// Sets a server switch to `value`, or clears it with `None`, audited as `server.lock` or
    /// `server.motd` (the note says on or off, set or cleared, never the text).
    pub fn set_setting(
        &mut self,
        actor: Actor,
        setting: ServerSetting,
        value: Option<&str>,
    ) -> Result<()> {
        if let (ServerSetting::Motd, Some(text)) = (setting, value) {
            check_text("a message of the day", text, MOTD_MAX)?;
        }
        let tx = self.store.conn.transaction()?;
        match value {
            Some(value) => tx.execute(
                "INSERT INTO server_settings (name, value, set_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (name) DO UPDATE SET value = ?2, set_at = ?3",
                params![setting.name(), value, Ts(ts::now())],
            )?,
            None => tx.execute(
                "DELETE FROM server_settings WHERE name = ?1",
                [setting.name()],
            )?,
        };
        let note = match (setting, value) {
            (ServerSetting::Locked, Some(_)) => "on",
            (ServerSetting::Locked, None) => "off",
            (ServerSetting::Motd, Some(_)) => "set",
            (ServerSetting::Motd, None) => "cleared",
        };
        audit::note(&tx, actor, setting.action(), "server", note)?;
        tx.commit()?;
        Ok(())
    }

    /// A setting of the account site; `None` when it was never set or was cleared.
    pub fn site_setting(&mut self, setting: SiteSetting) -> Result<Option<String>> {
        let value = self
            .store
            .conn
            .query_row(
                "SELECT value FROM site_settings WHERE name = ?1",
                [setting.name()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value)
    }

    /// A secret of the site settings.
    pub fn site_secret(&mut self, secret: SiteSecret) -> Result<Option<Zeroizing<String>>> {
        let sql = "SELECT value FROM site_secrets WHERE name = ?1";
        let read = |row: &rusqlite::Row<'_>| Ok(Zeroizing::new(row.get(0)?));
        let conn = &self.store.conn;
        Ok(conn.query_row(sql, [secret.name()], read).optional()?)
    }

    /// Keeps `keys` as [`SiteSecret::OpenIdKeys`], with `note` in the audit log as `api.openid_key`.
    pub fn renew_openid_keys(&mut self, actor: Actor, keys: &str, note: &str) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        tx.execute(
            "INSERT INTO site_secrets (name, value, set_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (name) DO UPDATE SET value = ?2, set_at = ?3",
            params![SiteSecret::OpenIdKeys.name(), keys, Ts(ts::now())],
        )?;
        audit::note(&tx, actor, "api.openid_key", "server", note)?;
        tx.commit()?;
        Ok(())
    }

    /// Sets each of `settings` to its value, or clears it with `None`, all at once; audited once,
    /// as the first one's action (the note says set or cleared, never the text).
    pub fn set_site_settings(
        &mut self,
        actor: Actor,
        settings: &[(SiteSetting, Option<&str>)],
    ) -> Result<()> {
        self.set_site(actor, settings, &[])
    }

    /// Keeps the list of banned mods after `action`, with `note` in the audit log.
    pub fn set_banned_mods(
        &mut self,
        actor: Actor,
        action: &str,
        note: &str,
        list: Option<&str>,
    ) -> Result<()> {
        let setting = SiteSetting::BannedMods;
        list.map_or(Ok(()), |list| setting.check(list))?;
        let tx = self.store.conn.transaction()?;
        match list {
            Some(list) => tx.execute(
                "INSERT INTO site_settings (name, value, set_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (name) DO UPDATE SET value = ?2, set_at = ?3",
                params![setting.name(), list, Ts(ts::now())],
            )?,
            None => tx.execute(
                "DELETE FROM site_settings WHERE name = ?1",
                [setting.name()],
            )?,
        };
        audit::note(&tx, actor, action, "server", note)?;
        tx.commit()?;
        Ok(())
    }

    /// [`Moderation::set_site_settings`], with `secrets` in the same transaction.
    pub fn set_site(
        &mut self,
        actor: Actor,
        settings: &[(SiteSetting, Option<&str>)],
        secrets: &[(SiteSecret, Option<&str>)],
    ) -> Result<()> {
        for (setting, value) in settings {
            value.map_or(Ok(()), |value| setting.check(value))?;
        }
        let tx = self.store.conn.transaction()?;
        for (setting, value) in settings {
            match value {
                Some(value) => tx.execute(
                    "INSERT INTO site_settings (name, value, set_at) VALUES (?1, ?2, ?3)
                     ON CONFLICT (name) DO UPDATE SET value = ?2, set_at = ?3",
                    params![setting.name(), value, Ts(ts::now())],
                )?,
                None => tx.execute(
                    "DELETE FROM site_settings WHERE name = ?1",
                    [setting.name()],
                )?,
            };
        }
        for (secret, value) in secrets {
            match value {
                Some(value) => tx.execute(
                    "INSERT INTO site_secrets (name, value, set_at) VALUES (?1, ?2, ?3)
                     ON CONFLICT (name) DO UPDATE SET value = ?2, set_at = ?3",
                    params![secret.name(), value, Ts(ts::now())],
                )?,
                None => tx.execute("DELETE FROM site_secrets WHERE name = ?1", [secret.name()])?,
            };
        }
        if let Some((setting, value)) = settings.first() {
            let note = if value.is_some() { "set" } else { "cleared" };
            audit::note(&tx, actor, setting.action(), "server", note)?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_notice_is_checked_and_audited() {
        let mut store = Store::open_in_memory().unwrap();
        let admin = Actor::Admin { uid: 1, pid: 1 };
        let mut set = |value: Option<&str>| {
            let mut moderation = store.moderation();
            moderation.set_site_settings(admin, &[(SiteSetting::Notice, value)])
        };
        let most = ["zq"; NOTICE_LINES_MAX].join("\n");
        set(Some(&most)).unwrap();
        set(Some(&"z".repeat(NOTICE_MAX))).unwrap();
        for refused in [
            "",
            " \n ",
            "zq\ttab",
            "zq\r\nzq",
            &format!("{most}\nzq"),
            &"z".repeat(NOTICE_MAX + 1),
        ] {
            assert!(set(Some(refused)).is_err(), "{refused:?}");
        }
        set(Some("zq\nzq")).unwrap();
        let kept = |store: &mut Store| store.moderation().site_setting(SiteSetting::Notice);
        assert_eq!(kept(&mut store).unwrap().as_deref(), Some("zq\nzq"));
        let mut moderation = store.moderation();
        (moderation.set_site_settings(admin, &[(SiteSetting::Notice, None)])).unwrap();
        assert_eq!(kept(&mut store).unwrap(), None);
        let audit = store.audit().tail(9, Some("server.notice")).unwrap();
        let notes: Vec<_> = audit.iter().filter_map(|row| row.note.as_deref()).collect();
        assert_eq!(notes, ["set", "set", "set", "cleared"]);
    }

    #[test]
    fn site_pages_are_long_texts() {
        let mut store = Store::open_in_memory().unwrap();
        let mut set = |value: &str| {
            let mut moderation = store.moderation();
            moderation.set_site_settings(Actor::server(), &[(SiteSetting::Terms, Some(value))])
        };
        set(&"zq\n".repeat(PAGE_MAX / 3)).unwrap();
        for refused in ["", "\n", "zq\ttab", &"z".repeat(PAGE_MAX + 1)] {
            assert!(set(refused).is_err());
        }
    }

    /// Every sanction in force is listed with who made it, and one of two mutes is lifted alone.
    #[test]
    fn sanctions_are_listed_and_lifted_one_by_one() {
        let mut store = Store::open_in_memory().unwrap();
        let admin = Actor::Admin { uid: 7, pid: 1 };
        let account = (store.accounts().allow(admin, "900000000000001", None))
            .unwrap()
            .id;
        let mute = |channel| NewSanction {
            kind: SanctionKind::Mute,
            channel,
            reason: "spam",
            ends_at: None,
            told: None,
        };
        let mut moderation = store.moderation();
        let say = moderation
            .sanction_by(
                admin,
                Some("admin Alex"),
                account,
                &mute(Some(MuteChannel::Say)),
            )
            .unwrap();
        let all = moderation.sanction(admin, account, &mute(None)).unwrap();
        let kick = NewSanction {
            kind: SanctionKind::Kick,
            ..mute(None)
        };
        moderation.sanction(admin, account, &kick).unwrap();
        let held = moderation.all_in_force(ts::now()).unwrap();
        let ids: Vec<_> = held.iter().map(|row| row.id).collect();
        assert_eq!(ids, [all.id, say.id]);
        assert_eq!(held[1].author.as_deref(), Some("admin Alex"));
        assert_eq!(held[0].author, None);
        assert!(
            moderation
                .lift_one(admin, say.id)
                .unwrap()
                .lifted_at
                .is_some()
        );
        assert_eq!(moderation.all_in_force(ts::now()).unwrap(), [all]);
        assert!(matches!(
            moderation.lift_one(admin, say.id),
            Err(StoreError::SanctionOver(id)) if id == say.id
        ));
        assert!(matches!(
            moderation.lift_one(admin, 99),
            Err(StoreError::SanctionNotFound(99))
        ));
        let audit = store.audit().tail(9, Some("account.unmute")).unwrap();
        assert_eq!(audit.len(), 1);
    }

    /// Trade blocks join the sanctions; notes, shared addresses and address bans are kept, and
    /// only the bans in force are listed.
    #[test]
    fn trade_blocks_notes_and_bans() {
        let mut store = Store::open_in_memory().unwrap();
        let admin = Actor::Admin { uid: 1, pid: 1 };
        let mut allow = |glyph: &str| store.accounts().allow(admin, glyph, None).unwrap().id;
        let [alpha, beta, gamma] = ["zq-a", "zq-b", "zq-c"].map(&mut allow);
        let now = ts::now();

        let block = NewSanction {
            kind: SanctionKind::Trade,
            channel: None,
            reason: "scam",
            ends_at: None,
            told: None,
        };
        let row = store.moderation().sanction(admin, alpha, &block).unwrap();
        assert!(row.in_force(now) && row.kind == SanctionKind::Trade);
        let held = store.moderation().in_force(alpha, SanctionKind::Trade, now);
        assert_eq!(held.unwrap().len(), 1);
        assert_eq!(
            store
                .moderation()
                .lift(admin, alpha, SanctionKind::Trade)
                .unwrap(),
            1
        );

        let set = |store: &mut Store, value, password| {
            let settings = [(SiteSetting::MailServer, value)];
            let secrets = [(SiteSecret::MailPassword, password)];
            (store.moderation()).set_site(admin, &settings, &secrets)
        };
        set(&mut store, Some("{}"), Some("zq-secret")).unwrap();
        let kept = store.moderation().site_secret(SiteSecret::MailPassword);
        assert_eq!(kept.unwrap().unwrap().as_str(), "zq-secret");
        let row = &store.audit().tail(1, Some("mail.set")).unwrap()[0];
        assert_eq!(row.note.as_deref(), Some("set"));
        set(&mut store, None, None).unwrap();
        let kept = store.moderation().site_secret(SiteSecret::MailPassword);
        assert!(kept.unwrap().is_none());

        let note = store
            .moderation()
            .note(admin, alpha, "uid 1", "warned")
            .unwrap();
        assert_eq!(store.moderation().notes(alpha).unwrap(), [note]);
        assert!(store.moderation().note(admin, alpha, "uid 1", " ").is_err());

        let earlier = now - time::Duration::days(40);
        for (account, address, at) in [
            (alpha, "192.0.2.7", now),
            (beta, "192.0.2.7", now),
            (alpha, "198.51.100.1", earlier),
            (gamma, "198.51.100.1", earlier),
        ] {
            store
                .moderation()
                .logged_in_from(account, address, at)
                .unwrap();
        }
        let alts = store.moderation().alts(alpha).unwrap();
        let linked: Vec<AccountId> = alts.iter().map(|alt| alt.account).collect();
        assert_eq!(linked, [beta, gamma]);
        let before = now - time::Duration::days(30);
        assert_eq!(store.moderation().forget_addresses(before).unwrap(), 2);
        assert_eq!(store.moderation().alts(alpha).unwrap().len(), 1);

        let net = store
            .moderation()
            .deny(admin, "203.0.113.0/24", "abuse", None)
            .unwrap();
        let own = store.moderation().deny_account(admin, alpha, "alt", None);
        assert_eq!(own.unwrap()[0].network, "192.0.2.7");
        assert!(
            store
                .moderation()
                .deny_account(admin, gamma, "alt", None)
                .is_err()
        );
        store.moderation().undeny(admin, net.id).unwrap();
        assert!(store.moderation().undeny(admin, net.id).is_err());
        let held = store.moderation().address_bans(false, ts::now()).unwrap();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].account, Some(alpha));
        assert_eq!(
            store
                .moderation()
                .address_bans(true, ts::now())
                .unwrap()
                .len(),
            2
        );
    }
}
