//! trvd's own accounts (`auth.mode: libre`): logins with a password hash, the tickets trvd issued,
//! the invite and setup codes an admin gives out, and the sign-up settings an admin switched.

use std::fmt;

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use tracing::info;

use crate::Store;
use crate::accounts;
use crate::audit::{self, Actor};
use crate::claims::{self, ClaimRow};
use crate::error::{Result, StoreError};
use crate::events::{self, EventKind, PasswordHow};
use crate::ids::AccountId;
use crate::import::ImportKind;
use crate::invites;
use crate::known_devices;
use crate::ts::{self, Ts};

/// The client account id of the account a sign-up made: this plus its local id.
pub const LIBRE_ID_BASE: u64 = 1 << 52;

/// Shortest login name.
pub const LOGIN_NAME_MIN: usize = 3;

/// Longest login name.
pub const LOGIN_NAME_MAX: usize = 24;

/// Longest note on a code.
pub const CODE_NOTE_MAX: usize = 200;

/// The SHA-256 of `text`: how a ticket's token and a code are stored and looked up.
#[must_use]
pub fn digest(text: &str) -> [u8; 32] {
    Sha256::digest(text.as_bytes()).into()
}

/// The client account id of a signed-up account ([`LIBRE_ID_BASE`] + `account`).
#[must_use]
pub fn libre_wire_id(account: AccountId) -> u64 {
    LIBRE_ID_BASE + account.0.unsigned_abs()
}

/// Whether `name` is a login name trvd takes: [`LOGIN_NAME_MIN`] to [`LOGIN_NAME_MAX`] ASCII
/// letters, digits, `_`, `-` and `.`, starting with a letter or a digit. So it is never an email
/// (the client keeps it as the ticket's `email` and prefills the login window with it).
#[must_use]
pub fn is_login_name(name: &str) -> bool {
    (LOGIN_NAME_MIN..=LOGIN_NAME_MAX).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn check_login_name(name: &str) -> Result<()> {
    if is_login_name(name) {
        Ok(())
    } else {
        Err(StoreError::InvalidInput(format!(
            "a login name is {LOGIN_NAME_MIN} to {LOGIN_NAME_MAX} letters, digits, '_', '-' or \
             '.', starting with a letter or a digit"
        )))
    }
}

fn check_password_hash(hash: &str) -> Result<()> {
    if hash.starts_with("$argon2id$") {
        Ok(())
    } else {
        Err(StoreError::InvalidInput(
            "a password hash must be an argon2id PHC string".into(),
        ))
    }
}

/// Longest email address trvd takes.
pub const EMAIL_MAX: usize = 254;

/// Whether `text` is an email address trvd takes: one mailbox in ASCII, at a domain with a dot.
#[must_use]
pub fn is_email(text: &str) -> bool {
    let Some((name, domain)) = text.rsplit_once('@') else {
        return false;
    };
    let word = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+/=?^_`{|}~-".contains(c);
    let label = |label: &str| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    text.len() <= EMAIL_MAX
        && name.len() <= 64
        && (name.split('.')).all(|part| !part.is_empty() && part.chars().all(word))
        && domain.contains('.')
        && domain.split('.').all(label)
}

/// The account whose proven address `email` is.
fn email_owner(conn: &Connection, email: &str) -> Result<Option<AccountId>> {
    let sql = "SELECT account_id FROM account_emails WHERE email = ?1";
    Ok(conn.query_row(sql, [email], |row| row.get(0)).optional()?)
}

/// Makes `email` the proven address of `account`.
pub(crate) fn write_email(
    conn: &Connection,
    account: AccountId,
    email: &str,
    now: OffsetDateTime,
) -> Result<()> {
    if !is_email(email) {
        let why = "an email address is one mailbox at a domain";
        return Err(StoreError::InvalidInput(why.into()));
    }
    if email_owner(conn, email)?.is_some_and(|owner| owner != account) {
        return Err(StoreError::Auth(AuthRefusal::EmailTaken));
    }
    conn.execute(
        "INSERT INTO account_emails (account_id, email, proven_at) VALUES (?1, ?2, ?3)
         ON CONFLICT (account_id) DO UPDATE SET email = ?2, proven_at = ?3, set_from = NULL",
        params![account, email, Ts(now)],
    )?;
    Ok(())
}

/// Why a sign-up or a code was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AuthRefusal {
    /// Another account has the login name (names are unique without regard to case).
    #[error("the login name is taken")]
    NameTaken,
    /// The name for the game was refused.
    #[error("{0}")]
    PlayerName(crate::NameRefusal),
    /// Another account has the email address (unique without regard to case).
    #[error("another account has this email address")]
    EmailTaken,
    /// Sign-up is by invite and no code came.
    #[error("sign-up needs an invite code")]
    CodeRequired,
    /// The code is unknown, spent, expired or revoked, or not one this sign-up takes.
    #[error("the code is not valid")]
    CodeRefused,
    /// The provisional login was not completed in time and is gone.
    #[error("the sign-up was not finished in time")]
    Lapsed,
    /// The account redeemed the code before.
    #[error("the code was redeemed by this account before")]
    Redeemed,
}

text_enum! {
    /// What a code is for.
    pub enum CodeKind("code kind") {
        /// Lets its holders sign up, as often as its uses allow.
        Invite => "invite",
        /// Sets the login of the one account it names (one use).
        Setup => "setup",
        /// Drops its claim in the Claims window of each account that redeems it, once an account,
        /// as many accounts as its uses allow.
        Redeem => "redeem",
    }
}

/// An account's login, with what the login check needs of its account.
#[derive(Clone, PartialEq, Eq)]
pub struct Login {
    pub account: AccountId,
    /// The login name as it was chosen.
    pub login_name: String,
    /// The argon2id PHC string of the password.
    pub password_hash: String,
    /// False while the sign-up waits for an admin's approval.
    pub approved: bool,
    /// Failed password checks since the last right one or lock.
    pub failures: u32,
    /// Until when password checks are refused.
    pub locked_until: Option<OffsetDateTime>,
    /// The account's `allowed` (false once an admin denied it).
    pub allowed: bool,
    /// The client account id its tickets carry.
    pub wire_id: u64,
    /// When the login was made.
    pub created_at: OffsetDateTime,
    /// Until when a provisional login waits for its code or name; `None` once complete.
    pub provisional_until: Option<OffsetDateTime>,
}

impl Login {
    /// Whether the login is a sign-up not yet completed.
    #[must_use]
    pub fn is_provisional(&self) -> bool {
        self.provisional_until.is_some()
    }
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Login")
            .field("account", &self.account)
            .field("login_name", &"<private>")
            .field("password_hash", &"<hash>")
            .field("approved", &self.approved)
            .field("failures", &self.failures)
            .field("locked_until", &self.locked_until)
            .field("allowed", &self.allowed)
            .field("provisional_until", &self.provisional_until)
            .finish_non_exhaustive()
    }
}

/// The sign-up rules in force, as the store applies them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Admission {
    /// Anyone may sign up without a code (`auth.signup: open`).
    pub open: bool,
    /// An invite signs up (`auth.signup` is not `off`).
    pub invites: bool,
    /// A new account waits for an admin's approval (`auth.approval`).
    pub approval: bool,
}

/// A sign-up: a login name, its password's hash, the code typed (by its digest) and the
/// settings in force.
#[derive(Clone, Copy, Debug)]
pub struct SignUp<'a> {
    /// The login name ([`is_login_name`]).
    pub login_name: &'a str,
    /// The name others see in game, for a new account; without one the game asks for it.
    pub player_name: Option<&'a str>,
    /// The argon2id PHC string of the password.
    pub password_hash: &'a str,
    /// The [`digest`] of the code typed, if any.
    pub code: Option<[u8; 32]>,
    /// The email address its owner proved; a new account made with one takes no setup code.
    pub email: Option<&'a str>,
    /// The rules in force.
    pub admission: Admission,
}

/// What a sign-up did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignedUp {
    /// A new account, approved or waiting for an admin.
    Created {
        /// The new account.
        account: AccountId,
        /// False while it waits for approval.
        approved: bool,
    },
    /// A setup code set the login of an existing account (and revoked its tickets).
    SetUp { account: AccountId },
}

impl SignedUp {
    /// The account signed up or set up.
    #[must_use]
    pub fn account(self) -> AccountId {
        match self {
            Self::Created { account, .. } | Self::SetUp { account } => account,
        }
    }
}

/// A ticket trvd issued.
#[derive(Clone, PartialEq, Eq)]
pub struct TicketRow {
    /// The SHA-256 of its token.
    pub token_hash: [u8; 32],
    pub account: AccountId,
    /// The address it was asked from; its AS login must come from there.
    pub address: Option<String>,
    /// When it was issued.
    pub issued_at: OffsetDateTime,
    /// When it stops working.
    pub expires_at: OffsetDateTime,
    /// Its first AS login.
    pub first_used_at: Option<OffsetDateTime>,
    /// When it was revoked.
    pub revoked_at: Option<OffsetDateTime>,
    /// Whether it was asked with a new password for a reset: its AS login waits for the
    /// account's setup code ([`Auth::reset_password`]).
    pub resets: bool,
    /// Whether its AS login waits for the account's second step.
    pub needs_code: bool,
}

impl TicketRow {
    /// Whether it still logs in at `now`: not revoked, not expired.
    #[must_use]
    pub fn is_live(&self, now: OffsetDateTime) -> bool {
        self.revoked_at.is_none() && now < self.expires_at
    }

    /// The first 8 hex digits of its token's digest: enough to tell tickets apart in a list.
    #[must_use]
    pub fn short_id(&self) -> String {
        hex::encode(&self.token_hash[..4])
    }
}

impl fmt::Debug for TicketRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TicketRow")
            .field("id", &self.short_id())
            .field("account", &self.account)
            .field("issued_at", &self.issued_at)
            .field("expires_at", &self.expires_at)
            .field("first_used_at", &self.first_used_at)
            .field("revoked_at", &self.revoked_at)
            .field("resets", &self.resets)
            .finish_non_exhaustive()
    }
}

/// A code as an admin made it ([`Auth::create_code`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewCode<'a> {
    /// What it is for.
    pub kind: CodeKind,
    /// The [`digest`] of the code.
    pub code: [u8; 32],
    /// The account a setup code sets up; `None` for the others.
    pub account: Option<AccountId>,
    /// How many sign-ups or redemptions it takes (1 for a setup code).
    pub uses: u32,
    /// When it stops working; `None` for never.
    pub expires_at: Option<OffsetDateTime>,
    /// The admin's note (who it is for), at most [`CODE_NOTE_MAX`] characters.
    pub note: Option<&'a str>,
    /// The account that invited an invite's holders: each it signs up is its referral.
    pub inviter: Option<AccountId>,
    /// What a redeem code gives, as trvd's JSON; `None` for the others.
    pub claim: Option<&'a str>,
}

/// A code, without the code itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeRow {
    /// Its id, for `trvctl invite revoke`.
    pub id: i64,
    /// What it is for.
    pub kind: CodeKind,
    /// The account of a setup code.
    pub account: Option<AccountId>,
    /// Sign-ups it still takes.
    pub uses_left: u32,
    /// Sign-ups it took.
    pub uses: u32,
    /// When it stops working.
    pub expires_at: Option<OffsetDateTime>,
    /// When it was made.
    pub created_at: OffsetDateTime,
    /// When an admin revoked it.
    pub revoked_at: Option<OffsetDateTime>,
    /// The admin's note.
    pub note: Option<String>,
    /// The inviter of an invite's holders.
    pub inviter: Option<AccountId>,
    /// What a redeem code gives, as trvd's JSON.
    pub claim: Option<String>,
}

impl CodeRow {
    /// Whether it still takes a sign-up, or a redemption, at `now`.
    #[must_use]
    pub fn is_live(&self, now: OffsetDateTime) -> bool {
        self.revoked_at.is_none()
            && self.uses_left > 0
            && self.expires_at.is_none_or(|end| now < end)
    }
}

/// A sign-up waiting for an admin's approval.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Awaiting {
    pub account: AccountId,
    /// Its login name (shown to admins only).
    pub login_name: String,
    /// When it signed up.
    pub created_at: OffsetDateTime,
}

/// A sign-up setting an admin switched ([`Auth::set_setting`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setting {
    /// `signup` or `approval`.
    pub name: String,
    /// Its value as the admin set it.
    pub value: String,
    /// When.
    pub set_at: OffsetDateTime,
}

const LOGIN_COLUMNS: &str = "l.account_id, l.login_name, l.password_hash, l.approved, l.failures, \
     l.locked_until, a.allowed, a.glyph_account_id, l.created_at, l.provisional_until";

fn login_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Login> {
    let glyph: String = row.get(7)?;
    let wire_id = glyph.parse::<u64>().map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            7,
            rusqlite::types::Type::Text,
            "an account with a login has a non-numeric client account id".into(),
        )
    })?;
    Ok(Login {
        account: row.get(0)?,
        login_name: row.get(1)?,
        password_hash: row.get(2)?,
        approved: row.get(3)?,
        failures: row.get(4)?,
        locked_until: row.get::<_, Option<Ts>>(5)?.map(|ts| ts.0),
        allowed: row.get(6)?,
        wire_id,
        created_at: row.get::<_, Ts>(8)?.0,
        provisional_until: row.get::<_, Option<Ts>>(9)?.map(|ts| ts.0),
    })
}

pub(crate) const TICKET_COLUMNS: &str = "token_hash, account_id, address, issued_at, expires_at, \
     first_used_at, revoked_at, pending_password IS NOT NULL, needs_code";

pub(crate) fn ticket_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TicketRow> {
    Ok(TicketRow {
        token_hash: row.get(0)?,
        account: row.get(1)?,
        address: row.get(2)?,
        issued_at: row.get::<_, Ts>(3)?.0,
        expires_at: row.get::<_, Ts>(4)?.0,
        first_used_at: row.get::<_, Option<Ts>>(5)?.map(|ts| ts.0),
        revoked_at: row.get::<_, Option<Ts>>(6)?.map(|ts| ts.0),
        resets: row.get(7)?,
        needs_code: row.get(8)?,
    })
}

const CODE_COLUMNS: &str = "id, kind, account_id, uses_left, uses, expires_at, created_at, \
     revoked_at, note, inviter_id, claim";

fn code_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CodeRow> {
    Ok(CodeRow {
        id: row.get(0)?,
        kind: row.get(1)?,
        account: row.get(2)?,
        uses_left: row.get(3)?,
        uses: row.get(4)?,
        expires_at: row.get::<_, Option<Ts>>(5)?.map(|ts| ts.0),
        created_at: row.get::<_, Ts>(6)?.0,
        revoked_at: row.get::<_, Option<Ts>>(7)?.map(|ts| ts.0),
        note: row.get(8)?,
        inviter: row.get(9)?,
        claim: row.get(10)?,
    })
}

pub(crate) fn login_of(conn: &Connection, account: AccountId) -> Result<Option<Login>> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {LOGIN_COLUMNS} FROM account_logins l JOIN accounts a ON a.id = l.account_id
                 WHERE l.account_id = ?1"
            ),
            [account],
            login_from_row,
        )
        .optional()?)
}

fn reset_of(
    conn: &Connection,
    token_hash: &[u8; 32],
    now: OffsetDateTime,
) -> Result<Option<Login>> {
    let sql = "SELECT account_id FROM password_resets WHERE token_hash = ?1 AND expires_at > ?2";
    let account = conn
        .query_row(sql, params![&token_hash[..], Ts(now)], |row| row.get(0))
        .optional()?;
    let login = account.map_or(Ok(None), |account| login_of(conn, account))?;
    Ok(login.filter(|login| login.allowed && !login.is_provisional()))
}

fn name_owner(conn: &Connection, login_name: &str) -> Result<Option<AccountId>> {
    Ok(conn
        .query_row(
            "SELECT account_id FROM account_logins WHERE login_name = ?1",
            [login_name],
            |row| row.get(0),
        )
        .optional()?)
}

fn code_by_digest(conn: &Connection, code: &[u8; 32]) -> Result<Option<CodeRow>> {
    Ok(conn
        .query_row(
            &format!("SELECT {CODE_COLUMNS} FROM auth_codes WHERE code_hash = ?1"),
            [&code[..]],
            code_from_row,
        )
        .optional()?)
}

fn code_by_id(conn: &Connection, id: i64) -> Result<Option<CodeRow>> {
    Ok(conn
        .query_row(
            &format!("SELECT {CODE_COLUMNS} FROM auth_codes WHERE id = ?1"),
            [id],
            code_from_row,
        )
        .optional()?)
}

/// Takes a use of `code`. A setup code also frees its account from the Network's player.
fn spend(conn: &Connection, code: &CodeRow, now: OffsetDateTime) -> Result<()> {
    conn.execute(
        "UPDATE auth_codes SET uses_left = uses_left - 1, uses = uses + 1 WHERE id = ?1",
        [code.id],
    )?;
    match code.account {
        Some(account) => crate::network_players::release(conn, account, now),
        None => Ok(()),
    }
}

/// A new account for a sign-up: allowed, its first import skipped (nothing to import), with the
/// client account id [`libre_wire_id`]. Its id is past `last_dropped`'s: a login or a session of
/// a dropped sign-up may still go by that one. The first account of all is account 1 all the same
/// (deploy/INSTALL.md).
fn new_account(conn: &Connection, last_dropped: i64, now: OffsetDateTime) -> Result<AccountId> {
    let last: Option<i64> = conn.query_row("SELECT max(id) FROM accounts", [], |row| row.get(0))?;
    let account = AccountId(last.map_or(1, |last| last.max(last_dropped) + 1));
    conn.execute(
        "INSERT INTO accounts (id, glyph_account_id, allowed, import_state, import_kind,
             imported_at, created_at)
         VALUES (?1, ?2, 1, 'imported', ?3, ?4, ?4)",
        params![
            account,
            libre_wire_id(account).to_string(),
            ImportKind::First,
            Ts(now)
        ],
    )?;
    Ok(account)
}

/// The live code of digest `code` that `admission` takes: any setup code, an invite unless
/// sign-up is off; never a redeem code.
fn live_code(
    conn: &Connection,
    code: &[u8; 32],
    admission: Admission,
    now: OffsetDateTime,
) -> Result<CodeRow> {
    code_by_digest(conn, code)?
        .filter(|code| code.is_live(now))
        .filter(|code| match code.kind {
            CodeKind::Setup => true,
            CodeKind::Invite => admission.invites,
            CodeKind::Redeem => false,
        })
        .ok_or(StoreError::Auth(AuthRefusal::CodeRefused))
}

/// The redeem code of digest `code` that `account` may redeem at `now` ([`Auth::redeemable`]).
fn redeemable(
    conn: &Connection,
    account: AccountId,
    code: &[u8; 32],
    now: OffsetDateTime,
) -> Result<CodeRow> {
    let row = code_by_digest(conn, code)?
        .filter(|code| code.kind == CodeKind::Redeem)
        .ok_or(StoreError::Auth(AuthRefusal::CodeRefused))?;
    // The account's own redemption first: the player who spent the last use hears that it did.
    let redeemed: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM code_redemptions WHERE code_id = ?1 AND account_id = ?2)",
        params![row.id, account],
        |row| row.get(0),
    )?;
    if redeemed {
        return Err(StoreError::Auth(AuthRefusal::Redeemed));
    }
    if !row.is_live(now) {
        return Err(StoreError::Auth(AuthRefusal::CodeRefused));
    }
    Ok(row)
}

/// Records `account`, signed up by `code`, as the referral of the code's inviter, if it names
/// one; the audit note's words for it.
fn refer(
    conn: &Connection,
    account: AccountId,
    code: &CodeRow,
    now: OffsetDateTime,
) -> Result<String> {
    let Some(inviter) = code.inviter else {
        return Ok(String::new());
    };
    conn.execute(
        "INSERT INTO referrals (account_id, inviter_id, signed_up_at) VALUES (?1, ?2, ?3)",
        params![account, inviter, Ts(now)],
    )?;
    Ok(format!(", referred by account {inviter}"))
}

/// The provisional login of `account`, live at `now`, for the holder of the ticket of digest
/// `ticket`. A lapsed sign-up's tickets went with it, so its player cannot complete the sign-up of
/// another who has the account id since.
fn provisional(
    conn: &Connection,
    account: AccountId,
    ticket: &[u8; 32],
    now: OffsetDateTime,
) -> Result<Login> {
    let holds: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM auth_tickets
             WHERE token_hash = ?1 AND account_id = ?2 AND revoked_at IS NULL)",
        params![&ticket[..], account],
        |row| row.get(0),
    )?;
    login_of(conn, account)?
        .filter(|login| holds && login.provisional_until.is_some_and(|until| now < until))
        .ok_or(StoreError::Auth(AuthRefusal::Lapsed))
}

/// Deletes `account`'s login and tickets and, unless a row elsewhere refers to it, the account,
/// whose id `last_dropped` then keeps from the next sign-up ([`new_account`]).
fn drop_account(conn: &Connection, last_dropped: &mut i64, account: AccountId) -> Result<()> {
    *last_dropped = (*last_dropped).max(account.0);
    conn.execute("DELETE FROM auth_tickets WHERE account_id = ?1", [account])?;
    conn.execute(
        "DELETE FROM account_logins WHERE account_id = ?1",
        [account],
    )?;
    // A provisional account holds nothing; should a row refer to it all the same, the foreign key
    // keeps the account row (it has no login left, so nothing logs in as it).
    match conn.execute("DELETE FROM accounts WHERE id = ?1", [account]) {
        Ok(_) => Ok(()),
        Err(rusqlite::Error::SqliteFailure(error, _))
            if error.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            tracing::warn!(%account, "a dropped sign-up's account is referred to; its row is kept");
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

/// Ends the mailed links that set `account`'s password.
fn end_links(conn: &Connection, account: AccountId) -> Result<()> {
    let sql = "DELETE FROM password_resets WHERE account_id = ?1";
    conn.execute(sql, [account])?;
    Ok(())
}

/// Sets `account`'s password hash, clears its failed checks and ends what signed in with the one
/// before; `how` is for the audit. Returns the tickets revoked.
pub(crate) fn write_password(
    conn: &Connection,
    actor: Actor,
    account: AccountId,
    password_hash: &str,
    how: PasswordHow,
) -> Result<usize> {
    check_password_hash(password_hash)?;
    let now = ts::now();
    let changed = conn.execute(
        "UPDATE account_logins SET password_hash = ?2, failures = 0, locked_until = NULL,
             changed_at = ?3 WHERE account_id = ?1",
        params![account, password_hash, Ts(now)],
    )?;
    if changed == 0 {
        return Err(StoreError::AccountNotFound(account));
    }
    let revoked = revoke_all(conn, account, now)?;
    let note = format!("password {}; {revoked} ticket(s) revoked", how.audited());
    audit::note(conn, actor, "auth.password", &account.audit_target(), &note)?;
    events::password_changed(conn, account, how)?;
    Ok(revoked)
}

pub(crate) fn revoke_all(
    conn: &Connection,
    account: AccountId,
    now: OffsetDateTime,
) -> Result<usize> {
    conn.execute("DELETE FROM kept_sign_ins WHERE account_id = ?1", [account])?;
    crate::trusts::end_trusts(conn, account)?;
    end_links(conn, account)?;
    crate::oauth::withdraw_all(conn, account)?;
    Ok(conn.execute(
        "UPDATE auth_tickets SET revoked_at = ?2
         WHERE account_id = ?1 AND revoked_at IS NULL AND expires_at > ?2",
        params![account, Ts(now)],
    )?)
}

/// How long a kept sign-in lasts from its last use.
pub const KEPT_FOR: time::Duration = time::Duration::days(30);

/// Most sign-ins kept of one account.
const KEPT_SIGN_INS: i64 = 8;

/// Login, ticket, code and setting operations; obtained from [`Store::auth`].
pub struct Auth<'s> {
    pub(crate) store: &'s mut Store,
    /// When the device was first seen that makes the changes ([`Auth::by_device`]).
    pub(crate) from: Option<OffsetDateTime>,
    /// Whose invite link brought the sign-up, and the addresses it was made from ([`Auth::invited_by`]).
    pub(crate) invited: Option<(AccountId, Vec<std::net::IpAddr>)>,
}

/// How far a sign-up on the web page came.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignUpStep {
    /// Its code was mailed.
    Started,
    /// Its code was typed back.
    Proven,
}

impl SignUpStep {
    fn as_str(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::Proven => "proven",
        }
    }
}

/// Seven days of sign-ups ([`Auth::sign_up_weeks`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignUpWeek {
    /// Its first day, as `2026-01-31`.
    pub from: String,
    /// The codes mailed.
    pub started: u32,
    /// The codes typed back.
    pub proven: u32,
    /// The accounts made with a login.
    pub joined: u32,
    /// Those that logged in to the game.
    pub played: u32,
    /// Those that did seven days or more after they joined.
    pub stayed: u32,
}

/// The day of `at` in UTC, as `2026-01-31`.
fn day(at: OffsetDateTime) -> String {
    at.to_offset(time::UtcOffset::UTC).date().to_string()
}

impl Auth<'_> {
    /// Signs up. With an invite (or none while `open`), it makes a new account with the login,
    /// the client account id [`LIBRE_ID_BASE`] + its id. Its first import is skipped (nothing to
    /// import), and it is approved unless `approval`. With a setup code, it is the login of the
    /// code's account, whose tickets are then revoked.
    pub fn sign_up(&mut self, actor: Actor, sign_up: &SignUp<'_>) -> Result<SignedUp> {
        check_login_name(sign_up.login_name)?;
        check_password_hash(sign_up.password_hash)?;
        let now = ts::now();
        let tx = self.store.conn.transaction()?;
        let admission = sign_up.admission;
        let code = match sign_up.code {
            Some(digest) => Some(live_code(&tx, &digest, admission, now)?),
            None if admission.open => None,
            None => return Err(StoreError::Auth(AuthRefusal::CodeRequired)),
        };
        let sets_up = code.as_ref().is_some_and(|code| code.account.is_some());
        if sets_up && sign_up.email.is_some() {
            return Err(StoreError::Auth(AuthRefusal::CodeRefused));
        }
        let owner = name_owner(&tx, sign_up.login_name)?;
        let done = match code.as_ref().and_then(|code| code.account) {
            Some(account) => {
                if owner.is_some_and(|owner| owner != account) {
                    return Err(StoreError::Auth(AuthRefusal::NameTaken));
                }
                accounts::ensure_exists(&tx, account)?;
                tx.execute(
                    "INSERT INTO account_logins (account_id, login_name, password_hash, approved,
                         created_at, changed_at)
                     VALUES (?1, ?2, ?3, 1, ?4, ?4)
                     ON CONFLICT (account_id) DO UPDATE SET login_name = ?2, password_hash = ?3,
                         approved = 1, failures = 0, locked_until = NULL, changed_at = ?4",
                    params![account, sign_up.login_name, sign_up.password_hash, Ts(now)],
                )?;
                let revoked = revoke_all(&tx, account, now)?;
                let note = format!(
                    "login set by a setup code on the account page; {revoked} ticket(s) revoked"
                );
                audit::note(&tx, actor, "auth.setup", &account.audit_target(), &note)?;
                events::password_changed(&tx, account, PasswordHow::Code)?;
                SignedUp::SetUp { account }
            }
            None => {
                if owner.is_some() {
                    return Err(StoreError::Auth(AuthRefusal::NameTaken));
                }
                let account = new_account(&tx, self.store.last_dropped, now)?;
                let approved = !admission.approval;
                tx.execute(
                    "INSERT INTO account_logins (account_id, login_name, password_hash, approved,
                         created_at, changed_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                    params![
                        account,
                        sign_up.login_name,
                        sign_up.password_hash,
                        approved,
                        Ts(now)
                    ],
                )?;
                if let Some(name) = sign_up.player_name {
                    accounts::choose_name_in(&tx, actor, account, name, "named at its sign-up")?
                        .map_err(|refusal| StoreError::Auth(AuthRefusal::PlayerName(refusal)))?;
                }
                if let Some(email) = sign_up.email {
                    write_email(&tx, account, email, now)?;
                }
                let mut how = match &code {
                    Some(code) => format!("invite {}{}", code.id, refer(&tx, account, code, now)?),
                    None => "open sign-up".to_owned(),
                };
                // A code that names its own inviter goes before the link.
                let named = code.as_ref().is_some_and(|code| code.inviter.is_some());
                if let Some((inviter, addresses)) = self.invited.take().filter(|_| !named) {
                    how += &invites::refer_by_link(&tx, account, inviter, &addresses, now)?;
                }
                let wait = if approved { "" } else { "; waits for approval" };
                let note = format!("signed up on the account page by {how}{wait}");
                audit::note(&tx, actor, "auth.signup", &account.audit_target(), &note)?;
                events::signed_up(&tx, account, approved)?;
                SignedUp::Created { account, approved }
            }
        };
        if let Some(code) = &code {
            spend(&tx, code, now)?;
        }
        tx.commit()?;
        info!(account = %done.account(), %actor, outcome = ?done, "signed up");
        Ok(done)
    }

    /// Begins a sign-up by first login: a new account (as [`Auth::sign_up`] makes one) whose
    /// login is provisional until `until`, after the expired ones are dropped
    /// ([`Auth::purge_provisional`]). Not audited until it completes; logged by account id.
    pub fn begin_sign_up(
        &mut self,
        login_name: &str,
        password_hash: &str,
        until: OffsetDateTime,
    ) -> Result<Login> {
        check_login_name(login_name)?;
        check_password_hash(password_hash)?;
        let now = ts::now();
        self.purge_provisional(now)?;
        let tx = self.store.conn.transaction()?;
        if name_owner(&tx, login_name)?.is_some() {
            return Err(StoreError::Auth(AuthRefusal::NameTaken));
        }
        let account = new_account(&tx, self.store.last_dropped, now)?;
        tx.execute(
            "INSERT INTO account_logins (account_id, login_name, password_hash, approved,
                 created_at, changed_at, provisional_until)
             VALUES (?1, ?2, ?3, 1, ?4, ?4, ?5)",
            params![account, login_name, password_hash, Ts(now), Ts(until)],
        )?;
        let login = login_of(&tx, account)?
            .ok_or_else(|| StoreError::Corrupt("a new login vanished".into()))?;
        tx.commit()?;
        info!(%account, "a sign-up by first login began");
        Ok(login)
    }

    /// Drops every provisional login past its time at `now`, with its tickets and its account
    /// (`drop_account`): its name is free again. Returns how many.
    pub fn purge_provisional(&mut self, now: OffsetDateTime) -> Result<usize> {
        let tx = self.store.conn.transaction()?;
        let lapsed = {
            let mut stmt = tx.prepare(
                "SELECT account_id FROM account_logins
                 WHERE provisional_until IS NOT NULL AND provisional_until <= ?1",
            )?;
            stmt.query_map([Ts(now)], |row| row.get::<_, AccountId>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for account in &lapsed {
            drop_account(&tx, &mut self.store.last_dropped, *account)?;
        }
        tx.commit()?;
        if !lapsed.is_empty() {
            info!(
                count = lapsed.len(),
                "provisional logins lapsed; their names are free"
            );
        }
        Ok(lapsed.len())
    }

    /// Moves the end of `account`'s provisional login, held under the ticket of digest `ticket`,
    /// to `until`.
    pub fn extend_sign_up(
        &mut self,
        account: AccountId,
        ticket: &[u8; 32],
        now: OffsetDateTime,
        until: OffsetDateTime,
    ) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        provisional(&tx, account, ticket, now)?;
        tx.execute(
            "UPDATE account_logins SET provisional_until = ?2 WHERE account_id = ?1",
            params![account, Ts(until)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Completes `account`'s provisional login, held under the ticket of digest `ticket`, with the
    /// code typed in the name box (its [`digest`]), or without one in open sign-up.
    pub fn complete_sign_up(
        &mut self,
        actor: Actor,
        account: AccountId,
        ticket: &[u8; 32],
        code: Option<[u8; 32]>,
        admission: Admission,
        now: OffsetDateTime,
    ) -> Result<SignedUp> {
        let tx = self.store.conn.transaction()?;
        provisional(&tx, account, ticket, now)?;
        let code = match code {
            Some(digest) => Some(live_code(&tx, &digest, admission, now)?),
            None if admission.open => None,
            None => return Err(StoreError::Auth(AuthRefusal::CodeRequired)),
        };
        let done = match code.as_ref().and_then(|code| code.account) {
            Some(target) => {
                accounts::ensure_exists(&tx, target)?;
                tx.execute("DELETE FROM account_logins WHERE account_id = ?1", [target])?;
                tx.execute(
                    "UPDATE account_logins SET account_id = ?2, provisional_until = NULL,
                         approved = 1, failures = 0, locked_until = NULL, changed_at = ?3
                     WHERE account_id = ?1",
                    params![account, target, Ts(now)],
                )?;
                let revoked = revoke_all(&tx, target, now)?;
                drop_account(&tx, &mut self.store.last_dropped, account)?;
                let note = format!(
                    "login set by a setup code in game; {revoked} ticket(s) revoked; sign-up {account} dropped"
                );
                audit::note(&tx, actor, "auth.setup", &target.audit_target(), &note)?;
                events::password_changed(&tx, target, PasswordHow::Code)?;
                SignedUp::SetUp { account: target }
            }
            None => {
                let approved = !admission.approval;
                tx.execute(
                    "UPDATE account_logins SET provisional_until = NULL, approved = ?2,
                         changed_at = ?3
                     WHERE account_id = ?1",
                    params![account, approved, Ts(now)],
                )?;
                let how = match &code {
                    Some(code) => format!("invite {}{}", code.id, refer(&tx, account, code, now)?),
                    None => "open sign-up".to_owned(),
                };
                let wait = if approved { "" } else { "; waits for approval" };
                let note = format!("signed up in game by {how}{wait}");
                audit::note(&tx, actor, "auth.signup", &account.audit_target(), &note)?;
                events::signed_up(&tx, account, approved)?;
                SignedUp::Created { account, approved }
            }
        };
        if let Some(code) = &code {
            spend(&tx, code, now)?;
        }
        tx.commit()?;
        info!(account = %done.account(), %actor, outcome = ?done, "a sign-up by first login completed");
        Ok(done)
    }

    /// Completes `account`'s provisional login, held under the ticket of digest `ticket`, in open
    /// sign-up with the name its player chose in the name box
    /// ([`crate::Accounts::choose_name`]'s rules), in one step: named and whole, or neither. The inner `Err` is the name's refusal. Returns whether the account is approved.
    pub fn name_open_sign_up(
        &mut self,
        actor: Actor,
        account: AccountId,
        ticket: &[u8; 32],
        name: &str,
        admission: Admission,
        now: OffsetDateTime,
    ) -> Result<std::result::Result<bool, crate::NameRefusal>> {
        if !admission.open {
            return Err(StoreError::Auth(AuthRefusal::CodeRequired));
        }
        let tx = self.store.conn.transaction()?;
        provisional(&tx, account, ticket, now)?;
        if let Err(refusal) = accounts::choose_name_in(&tx, actor, account, name, "named in game")?
        {
            return Ok(Err(refusal));
        }
        let approved = !admission.approval;
        tx.execute(
            "UPDATE account_logins SET provisional_until = NULL, approved = ?2, changed_at = ?3
             WHERE account_id = ?1",
            params![account, approved, Ts(now)],
        )?;
        let wait = if approved { "" } else { "; waits for approval" };
        let note = format!("signed up in game by open sign-up{wait}");
        audit::note(&tx, actor, "auth.signup", &account.audit_target(), &note)?;
        events::signed_up(&tx, account, approved)?;
        tx.commit()?;
        info!(%account, %actor, approved, "a sign-up by first login completed with its name");
        Ok(Ok(approved))
    }

    /// Resets `account`'s password with the setup code typed in the name box: the password its
    /// reset ticket (`token_hash`, [`Auth::issue_ticket`]) was asked with becomes its own, its
    /// failed checks clear, its other tickets are revoked and the code is spent.
    pub fn reset_password(
        &mut self,
        actor: Actor,
        account: AccountId,
        token_hash: &[u8; 32],
        code: &[u8; 32],
        now: OffsetDateTime,
    ) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        let code = code_by_digest(&tx, code)?
            .filter(|code| code.is_live(now) && code.account == Some(account))
            .ok_or(StoreError::Auth(AuthRefusal::CodeRefused))?;
        let pending: Option<String> = tx
            .query_row(
                "SELECT pending_password FROM auth_tickets
                 WHERE token_hash = ?1 AND account_id = ?2 AND revoked_at IS NULL
                     AND expires_at > ?3",
                params![&token_hash[..], account, Ts(now)],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        let hash = pending.ok_or(StoreError::Auth(AuthRefusal::Lapsed))?;
        let changed = tx.execute(
            "UPDATE account_logins SET password_hash = ?2, failures = 0, locked_until = NULL,
                 changed_at = ?3 WHERE account_id = ?1",
            params![account, hash, Ts(now)],
        )?;
        if changed == 0 {
            return Err(StoreError::AccountNotFound(account));
        }
        let revoked = tx.execute(
            "UPDATE auth_tickets SET revoked_at = ?3
             WHERE account_id = ?1 AND token_hash != ?2 AND revoked_at IS NULL AND expires_at > ?3",
            params![account, &token_hash[..], Ts(now)],
        )?;
        tx.execute(
            "UPDATE auth_tickets SET pending_password = NULL WHERE token_hash = ?1",
            [&token_hash[..]],
        )?;
        spend(&tx, &code, now)?;
        end_links(&tx, account)?;
        crate::trusts::end_trusts(&tx, account)?;
        let note = format!("password reset by a setup code in game; {revoked} ticket(s) revoked");
        audit::note(&tx, actor, "auth.password", &account.audit_target(), &note)?;
        events::password_changed(&tx, account, PasswordHow::Code)?;
        tx.commit()?;
        info!(%account, %actor, "a password was reset in game");
        Ok(())
    }

    /// Whether a setup code is live at `now`: of `account`, or of any account.
    pub fn has_setup_code(&self, account: Option<AccountId>, now: OffsetDateTime) -> Result<bool> {
        Ok(self.store.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM auth_codes
                 WHERE kind = 'setup' AND revoked_at IS NULL AND uses_left > 0
                     AND (expires_at IS NULL OR expires_at > ?1)
                     AND (?2 IS NULL OR account_id = ?2))",
            params![Ts(now), account],
            |row| row.get(0),
        )?)
    }

    /// The login named `login_name` (without regard to case), if any.
    pub fn login(&self, login_name: &str) -> Result<Option<Login>> {
        Ok(self
            .store
            .conn
            .query_row(
                &format!(
                    "SELECT {LOGIN_COLUMNS} FROM account_logins l
                     JOIN accounts a ON a.id = l.account_id WHERE l.login_name = ?1"
                ),
                [login_name],
                login_from_row,
            )
            .optional()?)
    }

    /// `account`'s login, if it has one.
    pub fn login_of(&self, account: AccountId) -> Result<Option<Login>> {
        login_of(&self.store.conn, account)
    }

    /// The proven email address of `account`.
    pub fn email(&self, account: AccountId) -> Result<Option<String>> {
        let sql = "SELECT email FROM account_emails WHERE account_id = ?1";
        let conn = &self.store.conn;
        Ok(conn
            .query_row(sql, [account], |row| row.get(0))
            .optional()?)
    }

    /// The language that `account` reads the website in, as a tag such as `pt-PT`.
    pub fn language(&self, account: AccountId) -> Result<Option<String>> {
        let sql = "SELECT language FROM account_languages WHERE account_id = ?1";
        let conn = &self.store.conn;
        Ok(conn
            .query_row(sql, [account], |row| row.get(0))
            .optional()?)
    }

    /// Keeps `language` as the one of `account`; unless it is `picked`, one that is kept stays.
    pub fn set_language(&mut self, account: AccountId, language: &str, picked: bool) -> Result<()> {
        self.store.conn.execute(
            "INSERT INTO account_languages (account_id, language) VALUES (?1, ?2)
             ON CONFLICT (account_id) DO UPDATE SET language = ?2 WHERE ?3",
            params![account, language, picked],
        )?;
        Ok(())
    }

    /// The account whose proven email address `email` is.
    pub fn email_owner(&self, email: &str) -> Result<Option<AccountId>> {
        email_owner(&self.store.conn, email)
    }

    /// Makes `email`, which its owner proved, the address of `account`; returns the one before.
    pub fn set_email(
        &mut self,
        actor: Actor,
        account: AccountId,
        email: &str,
    ) -> Result<Option<String>> {
        let before = self.email(account)?;
        let tx = self.store.conn.transaction()?;
        write_email(&tx, account, email, ts::now())?;
        known_devices::moved(&tx, account, email, self.from)?;
        end_links(&tx, account)?;
        let note = if before.is_some() { "changed" } else { "set" };
        audit::note(&tx, actor, "auth.email", &account.audit_target(), note)?;
        events::record(
            &tx,
            EventKind::EmailChanged,
            Some(account),
            &json!({ "how": note }),
        )?;
        tx.commit()?;
        Ok(before)
    }

    /// Whether `code` is the [`digest`] of an invite that signs up at `now`.
    pub fn is_live_invite(&self, code: &[u8; 32], now: OffsetDateTime) -> Result<bool> {
        let code = code_by_digest(&self.store.conn, code)?;
        Ok(code.is_some_and(|code| code.kind == CodeKind::Invite && code.is_live(now)))
    }

    /// Every login, by account id.
    pub fn logins(&self) -> Result<Vec<Login>> {
        let mut stmt = self.store.conn.prepare(&format!(
            "SELECT {LOGIN_COLUMNS} FROM account_logins l JOIN accounts a ON a.id = l.account_id
             ORDER BY l.account_id"
        ))?;
        Ok(stmt
            .query_map([], login_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Counts a failed password check of `account`; at `max` failures the login locks until
    /// `now + lock_for` and the count starts again. Returns whether it is now locked.
    pub fn record_failure(
        &mut self,
        account: AccountId,
        now: OffsetDateTime,
        max: u32,
        lock_for: time::Duration,
    ) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        let failures: u32 = tx.query_row(
            "UPDATE account_logins SET failures = failures + 1 WHERE account_id = ?1
             RETURNING failures",
            [account],
            |row| row.get(0),
        )?;
        let locked = failures >= max;
        if locked {
            tx.execute(
                "UPDATE account_logins SET failures = 0, locked_until = ?2 WHERE account_id = ?1",
                params![account, Ts(now.saturating_add(lock_for))],
            )?;
            audit::note(
                &tx,
                Actor::server(),
                "auth.lock",
                &account.audit_target(),
                &format!("{max} failed password checks; locked"),
            )?;
        }
        tx.commit()?;
        Ok(locked)
    }

    /// Clears `account`'s failed checks and lock after a right password.
    pub fn record_success(&mut self, account: AccountId) -> Result<()> {
        self.store.conn.execute(
            "UPDATE account_logins SET failures = 0, locked_until = NULL
             WHERE account_id = ?1 AND (failures > 0 OR locked_until IS NOT NULL)",
            [account],
        )?;
        Ok(())
    }

    /// Sets `account`'s password hash, clears its failed checks and revokes its tickets. Audited
    /// as `auth.password`. Returns the tickets revoked.
    pub fn set_password(
        &mut self,
        actor: Actor,
        account: AccountId,
        password_hash: &str,
    ) -> Result<usize> {
        let tx = self.store.conn.transaction()?;
        let revoked = write_password(&tx, actor, account, password_hash, PasswordHow::Page)?;
        tx.commit()?;
        Ok(revoked)
    }

    /// Keeps `token_hash`, of a link mailed to `account`'s player that sets its password until
    /// `until`; links past their time at `now` go.
    pub fn start_reset(
        &mut self,
        account: AccountId,
        token_hash: &[u8; 32],
        now: OffsetDateTime,
        until: OffsetDateTime,
    ) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        tx.execute(
            "DELETE FROM password_resets WHERE expires_at <= ?1",
            [Ts(now)],
        )?;
        tx.execute(
            "INSERT INTO password_resets (token_hash, account_id, expires_at) VALUES (?1, ?2, ?3)",
            params![&token_hash[..], account, Ts(until)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The login whose password the link of `token_hash` sets at `now`; none for a denied one.
    pub fn reset_of(&self, token_hash: &[u8; 32], now: OffsetDateTime) -> Result<Option<Login>> {
        reset_of(&self.store.conn, token_hash, now)
    }

    /// Sets the password of the account whose link `token_hash` is ([`Auth::reset_of`]), as
    /// [`Auth::set_password`] does, and spends its links. `None` when the link does not work.
    pub fn reset_by_link(
        &mut self,
        actor: Actor,
        token_hash: &[u8; 32],
        password_hash: &str,
        now: OffsetDateTime,
    ) -> Result<Option<AccountId>> {
        let tx = self.store.conn.transaction()?;
        let Some(login) = reset_of(&tx, token_hash, now)? else {
            return Ok(None);
        };
        write_password(&tx, actor, login.account, password_hash, PasswordHow::Link)?;
        tx.commit()?;
        Ok(Some(login.account))
    }

    /// Approves a sign-up that waits ([`Auth::awaiting`]). Audited as `auth.approve`. Returns
    /// false when it was approved already.
    pub fn approve(&mut self, actor: Actor, account: AccountId) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        let login = login_of(&tx, account)?.ok_or(StoreError::AccountNotFound(account))?;
        if login.approved {
            return Ok(false);
        }
        tx.execute(
            "UPDATE account_logins SET approved = 1 WHERE account_id = ?1",
            [account],
        )?;
        audit::note(
            &tx,
            actor,
            "auth.approve",
            &account.audit_target(),
            "approved",
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// The sign-ups waiting for approval, of accounts not denied, oldest first.
    pub fn awaiting(&self) -> Result<Vec<Awaiting>> {
        let mut stmt = self.store.conn.prepare(
            "SELECT l.account_id, l.login_name, l.created_at FROM account_logins l
             JOIN accounts a ON a.id = l.account_id
             WHERE l.approved = 0 AND a.allowed = 1 ORDER BY l.created_at, l.account_id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Awaiting {
                account: row.get(0)?,
                login_name: row.get(1)?,
                created_at: row.get::<_, Ts>(2)?.0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Records a ticket issued to `account`, asked from `address`, and drops the rows of tickets
    /// that expired a day before `issued`. A reset ticket carries the hash of the new password
    /// typed (`pending_password`), which [`Auth::reset_password`] sets.
    #[expect(clippy::too_many_arguments, reason = "the row's columns")]
    pub fn issue_ticket(
        &mut self,
        account: AccountId,
        token_hash: &[u8; 32],
        address: Option<&str>,
        issued: OffsetDateTime,
        expires: OffsetDateTime,
        pending_password: Option<&str>,
        needs_code: bool,
    ) -> Result<()> {
        if let Some(hash) = pending_password {
            check_password_hash(hash)?;
        }
        let tx = self.store.conn.transaction()?;
        accounts::ensure_exists(&tx, account)?;
        tx.execute(
            "DELETE FROM auth_tickets WHERE expires_at < ?1",
            [Ts(issued.saturating_sub(time::Duration::DAY))],
        )?;
        tx.execute(
            "INSERT INTO auth_tickets (token_hash, account_id, address, issued_at, expires_at,
                 pending_password, needs_code)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                &token_hash[..],
                account,
                address,
                Ts(issued),
                Ts(expires),
                pending_password,
                needs_code
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The ticket whose token has digest `token_hash`, if trvd issued it.
    pub fn ticket(&self, token_hash: &[u8; 32]) -> Result<Option<TicketRow>> {
        Ok(self
            .store
            .conn
            .query_row(
                &format!("SELECT {TICKET_COLUMNS} FROM auth_tickets WHERE token_hash = ?1"),
                [&token_hash[..]],
                ticket_from_row,
            )
            .optional()?)
    }

    /// Notes a ticket's first AS login at `now` (later ones keep the first).
    pub fn mark_used(&mut self, token_hash: &[u8; 32], now: OffsetDateTime) -> Result<()> {
        self.store.conn.execute(
            "UPDATE auth_tickets SET first_used_at = ?2 WHERE token_hash = ?1 AND first_used_at IS NULL",
            params![&token_hash[..], Ts(now)],
        )?;
        Ok(())
    }

    /// Keeps a sign-in of `account` under its token's digest, in place of its oldest past
    /// [`KEPT_SIGN_INS`].
    pub fn keep_sign_in(
        &mut self,
        account: AccountId,
        token_hash: &[u8; 32],
        now: OffsetDateTime,
    ) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        accounts::ensure_exists(&tx, account)?;
        tx.execute(
            "DELETE FROM kept_sign_ins WHERE used_at <= ?1",
            [Ts(now.saturating_sub(KEPT_FOR))],
        )?;
        tx.execute(
            "DELETE FROM kept_sign_ins WHERE token_hash IN (
                 SELECT token_hash FROM kept_sign_ins WHERE account_id = ?1
                 ORDER BY used_at DESC LIMIT -1 OFFSET ?2)",
            params![account, KEPT_SIGN_INS - 1],
        )?;
        tx.execute(
            "INSERT INTO kept_sign_ins (token_hash, account_id, created_at, used_at)
             VALUES (?1, ?2, ?3, ?3)",
            params![&token_hash[..], account, Ts(now)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The account of the sign-in kept under `token_hash`, which lasts [`KEPT_FOR`] from `now` on;
    /// `None` once it has ended.
    pub fn kept_sign_in(
        &mut self,
        token_hash: &[u8; 32],
        now: OffsetDateTime,
    ) -> Result<Option<AccountId>> {
        Ok(self
            .store
            .conn
            .query_row(
                "UPDATE kept_sign_ins SET used_at = ?2 WHERE token_hash = ?1 AND used_at > ?3
                 RETURNING account_id",
                params![&token_hash[..], Ts(now), Ts(now.saturating_sub(KEPT_FOR))],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Ends the sign-in kept under `token_hash`.
    pub fn end_kept_sign_in(&mut self, token_hash: &[u8; 32]) -> Result<()> {
        self.store.conn.execute(
            "DELETE FROM kept_sign_ins WHERE token_hash = ?1",
            [&token_hash[..]],
        )?;
        Ok(())
    }

    /// The tickets that still log in at `now`, of `account` or of all, newest first.
    pub fn live_tickets(
        &self,
        account: Option<AccountId>,
        now: OffsetDateTime,
    ) -> Result<Vec<TicketRow>> {
        let mut stmt = self.store.conn.prepare(&format!(
            "SELECT {TICKET_COLUMNS} FROM auth_tickets
             WHERE revoked_at IS NULL AND expires_at > ?1 AND (?2 IS NULL OR account_id = ?2)
             ORDER BY issued_at DESC"
        ))?;
        let rows = stmt.query_map(params![Ts(now), account], ticket_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Revokes every live ticket of `account`. Audited as `auth.revoke`. Returns how many.
    pub fn revoke_tickets(&mut self, actor: Actor, account: AccountId) -> Result<usize> {
        self.revoke(actor, account, "")
    }

    /// Revokes every live ticket of `account` as [`Auth::revoke_tickets`] does, as its player
    /// signed out everywhere on the account page (the audit row says so).
    pub fn sign_out_everywhere(&mut self, account: AccountId) -> Result<usize> {
        let by = "signed out everywhere by its player on the account page; ";
        self.revoke(Actor::server(), account, by)
    }

    fn revoke(&mut self, actor: Actor, account: AccountId, by: &str) -> Result<usize> {
        let tx = self.store.conn.transaction()?;
        accounts::ensure_exists(&tx, account)?;
        let revoked = revoke_all(&tx, account, ts::now())?;
        let note = format!("{by}{revoked} ticket(s) revoked");
        audit::note(&tx, actor, "auth.revoke", &account.audit_target(), &note)?;
        let everywhere = json!({ "device": "all" });
        events::record(&tx, EventKind::SignedOut, Some(account), &everywhere)?;
        tx.commit()?;
        Ok(revoked)
    }

    /// Makes a code. Audited as `invite.create`, `account.setup_code` or `redeem.create`.
    pub fn create_code(&mut self, actor: Actor, code: &NewCode<'_>) -> Result<CodeRow> {
        match (code.kind, code.account) {
            (CodeKind::Invite | CodeKind::Redeem, None) | (CodeKind::Setup, Some(_)) => {}
            _ => {
                return Err(StoreError::InvalidInput(
                    "a setup code names its account, an invite or a redeem code none".into(),
                ));
            }
        }
        if code.inviter.is_some() && code.kind != CodeKind::Invite {
            return Err(StoreError::InvalidInput(
                "only an invite names an inviter".into(),
            ));
        }
        let claim_fits = match (code.kind, code.claim) {
            (CodeKind::Redeem, Some(claim)) => {
                serde_json::from_str::<serde_json::Value>(claim).is_ok()
            }
            (kind, claim) => kind != CodeKind::Redeem && claim.is_none(),
        };
        if !claim_fits {
            return Err(StoreError::InvalidInput(
                "a redeem code holds its claim as JSON, the others none".into(),
            ));
        }
        if code.uses == 0 || (code.kind == CodeKind::Setup && code.uses != 1) {
            return Err(StoreError::InvalidInput(
                "an invite takes at least one use, a setup code exactly one".into(),
            ));
        }
        if code.note.is_some_and(|note| {
            note.chars().count() > CODE_NOTE_MAX || note.chars().any(char::is_control)
        }) {
            return Err(StoreError::InvalidInput(format!(
                "a note is at most {CODE_NOTE_MAX} characters, without control characters"
            )));
        }
        let tx = self.store.conn.transaction()?;
        for account in code.account.iter().chain(&code.inviter) {
            accounts::ensure_exists(&tx, *account)?;
        }
        if code_by_digest(&tx, &code.code)?.is_some() {
            return Err(StoreError::InvalidInput("that code is taken".into()));
        }
        tx.execute(
            "INSERT INTO auth_codes (code_hash, kind, account_id, uses_left, expires_at, created_at,
                 note, inviter_id, claim)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                &code.code[..],
                code.kind,
                code.account,
                code.uses,
                code.expires_at.map(Ts),
                Ts(ts::now()),
                code.note,
                code.inviter,
                code.claim
            ],
        )?;
        let id = tx.last_insert_rowid();
        let (action, target) = match (code.kind, code.account) {
            (_, Some(account)) => ("account.setup_code", account.audit_target()),
            (CodeKind::Redeem, None) => ("redeem.create", format!("redeem:{id}")),
            (_, None) => ("invite.create", format!("invite:{id}")),
        };
        let end = code
            .expires_at
            .and_then(|end| ts::format(end).ok())
            .unwrap_or_else(|| "never".to_owned());
        let by = code
            .inviter
            .map(|inviter| format!(", inviter account {inviter}"))
            .unwrap_or_default();
        let note = format!("code {id}: {} use(s), ends {end}{by}", code.uses);
        audit::note(&tx, actor, action, &target, &note)?;
        let row =
            code_by_id(&tx, id)?.ok_or_else(|| StoreError::Corrupt("code vanished".into()))?;
        tx.commit()?;
        Ok(row)
    }

    /// Every code, newest first.
    pub fn codes(&self) -> Result<Vec<CodeRow>> {
        let mut stmt = self.store.conn.prepare(&format!(
            "SELECT {CODE_COLUMNS} FROM auth_codes ORDER BY id DESC"
        ))?;
        Ok(stmt
            .query_map([], code_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Revokes code `id`. Audited as `invite.revoke`.
    pub fn revoke_code(&mut self, actor: Actor, id: i64) -> Result<CodeRow> {
        let tx = self.store.conn.transaction()?;
        let before = code_by_id(&tx, id)?
            .ok_or_else(|| StoreError::InvalidInput(format!("no code has id {id}")))?;
        if before.revoked_at.is_none() {
            tx.execute(
                "UPDATE auth_codes SET revoked_at = ?2 WHERE id = ?1",
                params![id, Ts(ts::now())],
            )?;
            let target = match before.kind {
                CodeKind::Redeem => format!("redeem:{id}"),
                _ => format!("invite:{id}"),
            };
            audit::note(&tx, actor, "invite.revoke", &target, "revoked")?;
        }
        let row =
            code_by_id(&tx, id)?.ok_or_else(|| StoreError::Corrupt("code vanished".into()))?;
        tx.commit()?;
        Ok(row)
    }

    /// The redeem code of digest `code` that `account` may redeem at `now`: live and not
    /// redeemed by it before.
    pub fn redeemable(
        &self,
        account: AccountId,
        code: &[u8; 32],
        now: OffsetDateTime,
    ) -> Result<CodeRow> {
        redeemable(&self.store.conn, account, code, now)
    }

    /// Redeems the code of digest `code` for `account` at `now` in one transaction: a use spent,
    /// the redemption kept, and `claim` stored in its Claims window as [`crate::Claims::add`]
    /// stores it. Audited as `redeem.use`, by the account's id. Returns the claim's `seq`.
    pub fn redeem(
        &mut self,
        actor: Actor,
        account: AccountId,
        code: &[u8; 32],
        claim: &ClaimRow,
        now: OffsetDateTime,
    ) -> Result<i64> {
        let tx = self.store.conn.transaction()?;
        let row = redeemable(&tx, account, code, now)?;
        spend(&tx, &row, now)?;
        tx.execute(
            "INSERT INTO code_redemptions (code_id, account_id, redeemed_at) VALUES (?1, ?2, ?3)",
            params![row.id, account, Ts(now)],
        )?;
        let seq = claims::insert(&tx, account, claim)?;
        let note = format!("redeem code {}", row.id);
        audit::note(&tx, actor, "redeem.use", &account.audit_target(), &note)?;
        tx.commit()?;
        info!(%account, code = row.id, "a code was redeemed");
        Ok(seq)
    }

    /// Counts `account` toward its inviter's referrals from `now` on, once: returns the inviter
    /// when this counted it, `None` when it has no inviter or counted before.
    pub fn count_referral(
        &mut self,
        account: AccountId,
        now: OffsetDateTime,
    ) -> Result<Option<AccountId>> {
        if !invites::may_count(&self.store.conn, account)? {
            return Ok(None);
        }
        let inviter = self
            .store
            .conn
            .prepare_cached(
                "UPDATE referrals SET counted_at = ?2
                 WHERE account_id = ?1 AND counted_at IS NULL RETURNING inviter_id",
            )?
            .query_row(params![account, Ts(now)], |row| row.get(0))
            .optional()?;
        if let Some(inviter) = inviter {
            info!(%account, %inviter, "a referral counts");
        }
        Ok(inviter)
    }

    /// Who invited `account`, when it signed up with a player's code.
    pub fn inviter_of(&self, account: AccountId) -> Result<Option<AccountId>> {
        Ok((self.store.conn)
            .prepare_cached("SELECT inviter_id FROM referrals WHERE account_id = ?1")?
            .query_row([account], |row| row.get(0))
            .optional()?)
    }

    /// How many sign-ins `account` has kept, and when one was last used.
    pub fn kept_sign_ins(&self, account: AccountId) -> Result<(u32, Option<OffsetDateTime>)> {
        Ok((self.store.conn)
            .prepare_cached(
                "SELECT count(*), max(used_at) FROM kept_sign_ins WHERE account_id = ?1",
            )?
            .query_row([account], |row| {
                Ok((row.get(0)?, row.get::<_, Option<Ts>>(1)?.map(|ts| ts.0)))
            })?)
    }

    /// Counts a sign-up on the web page that reached `step` at `now`.
    pub fn count_sign_up(&mut self, step: SignUpStep, now: OffsetDateTime) -> Result<()> {
        self.store.conn.execute(
            "INSERT INTO sign_up_counts (day, step, count) VALUES (?1, ?2, 1)
             ON CONFLICT (day, step) DO UPDATE SET count = count + 1",
            params![day(now), step.as_str()],
        )?;
        Ok(())
    }

    /// The sign-ups of the last `weeks` weeks at `now`, each of seven days, the one that ends
    /// today first; and the first day a step was counted.
    pub fn sign_up_weeks(
        &self,
        weeks: u32,
        now: OffsetDateTime,
    ) -> Result<(Option<String>, Vec<SignUpWeek>)> {
        let conn = &self.store.conn;
        let since = conn.query_row("SELECT min(day) FROM sign_up_counts", [], |row| row.get(0))?;
        let mut steps = conn.prepare(
            "SELECT coalesce(sum(count) FILTER (WHERE step = 'started'), 0),
                    coalesce(sum(count) FILTER (WHERE step = 'proven'), 0)
             FROM sign_up_counts WHERE day BETWEEN ?1 AND ?2",
        )?;
        let mut accounts = conn.prepare(
            "SELECT count(*), count(a.last_login),
                    count(*) FILTER (WHERE julianday(a.last_login) >= julianday(l.created_at) + 7)
             FROM account_logins l JOIN accounts a ON a.id = l.account_id
             WHERE l.provisional_until IS NULL AND substr(l.created_at, 1, 10) BETWEEN ?1 AND ?2",
        )?;
        let mut all = Vec::new();
        for week in 0..weeks {
            let last = now - time::Duration::weeks(i64::from(week));
            let (from, until) = (day(last - time::Duration::days(6)), day(last));
            let (started, proven) =
                steps.query_row([&from, &until], |row| Ok((row.get(0)?, row.get(1)?)))?;
            let (joined, played, stayed) = accounts.query_row([&from, &until], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
            all.push(SignUpWeek {
                from,
                started,
                proven,
                joined,
                played,
                stayed,
            });
        }
        Ok((since, all))
    }

    /// How many of `inviter`'s referrals count ([`Auth::count_referral`]).
    pub fn referrals_counted(&self, inviter: AccountId) -> Result<u32> {
        Ok((self.store.conn)
            .prepare_cached(
                "SELECT count(*) FROM referrals WHERE inviter_id = ?1 AND counted_at IS NOT NULL",
            )?
            .query_row([inviter], |row| row.get(0))?)
    }

    /// The sign-up settings an admin switched.
    pub fn settings(&self) -> Result<Vec<Setting>> {
        let mut stmt = self
            .store
            .conn
            .prepare("SELECT name, value, set_at FROM auth_settings ORDER BY name")?;
        let rows = stmt.query_map([], |row| {
            Ok(Setting {
                name: row.get(0)?,
                value: row.get(1)?,
                set_at: row.get::<_, Ts>(2)?.0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Switches sign-up setting `name` (`signup` or `approval`) to `value`. Audited as
    /// `auth.signup_mode`.
    pub fn set_setting(&mut self, actor: Actor, name: &str, value: &str) -> Result<()> {
        if !matches!(name, "signup" | "approval") {
            return Err(StoreError::InvalidInput(format!(
                "no sign-up setting {name:?}"
            )));
        }
        let tx = self.store.conn.transaction()?;
        tx.execute(
            "INSERT INTO auth_settings (name, value, set_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (name) DO UPDATE SET value = ?2, set_at = ?3",
            params![name, value, Ts(ts::now())],
        )?;
        let note = format!("{name} = {value}");
        audit::note(&tx, actor, "auth.signup_mode", "server", &note)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaGhhc2hoYXNoaGFzaA";

    fn admin() -> Actor {
        Actor::Admin { uid: 1000, pid: 1 }
    }

    #[test]
    fn login_name_rejects_email_blank() {
        for good in [
            "abc",
            "Rick_Stead",
            "a.b-c",
            "9lives",
            &"x".repeat(LOGIN_NAME_MAX),
        ] {
            assert!(is_login_name(good), "{good:?}");
        }
        for bad in [
            "ab",
            "",
            "_rick",
            "rick@example.com",
            "rick stead",
            "ríck",
            &"x".repeat(25),
        ] {
            assert!(!is_login_name(bad), "{bad:?}");
        }
    }

    /// Each week counts its own days, today's first; who logged in a week after joining stayed.
    #[test]
    fn sign_ups_are_counted_by_week() {
        let mut store = Store::open_in_memory().unwrap();
        let now = ts::now();
        let day = time::Duration::DAY;
        let mut auth = store.auth();
        for at in [now, now - 6 * day, now - 7 * day] {
            auth.count_sign_up(SignUpStep::Started, at).unwrap();
        }
        auth.count_sign_up(SignUpStep::Proven, now).unwrap();
        for (id, joined, seen) in [
            (1, now, None),
            (2, now - 8 * day, Some(now - 8 * day)),
            (3, now - 8 * day, Some(now)),
        ] {
            let conn = &store.conn;
            conn.execute(
                "INSERT INTO accounts (id, glyph_account_id, created_at, last_login)
                 VALUES (?1, ?1 || 'x', ?2, ?3)",
                params![id, Ts(joined), seen.map(Ts)],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO account_logins (account_id, login_name, password_hash, created_at,
                     changed_at)
                 VALUES (?1, 'zq_' || ?1, '$argon2id$x', ?2, ?2)",
                params![id, Ts(joined)],
            )
            .unwrap();
        }
        let (since, weeks) = store.auth().sign_up_weeks(3, now).unwrap();
        assert_eq!(since, Some(super::day(now - 7 * day)));
        let counts: Vec<_> = (weeks.iter())
            .map(|week| {
                let accounts = [week.joined, week.played, week.stayed];
                (week.started, week.proven, accounts)
            })
            .collect();
        assert_eq!(
            counts,
            [(2, 1, [1, 0, 0]), (1, 0, [2, 2, 1]), (0, 0, [0, 0, 0])]
        );
        assert_eq!(weeks[0].from, super::day(now - 6 * day));
    }

    #[test]
    fn kept_sign_ins_end_unused_and_past_eight() {
        let mut store = Store::open_in_memory().unwrap();
        let mine = store.accounts().allow(admin(), "123456789", None).unwrap();
        let start = OffsetDateTime::now_utc();
        let day = |days| start + time::Duration::days(days);
        let mut auth = store.auth();
        for number in 0..9u8 {
            let at = start + time::Duration::seconds(number.into());
            auth.keep_sign_in(mine.id, &[number; 32], at).unwrap();
        }
        assert_eq!(auth.kept_sign_in(&[0; 32], day(1)).unwrap(), None);
        assert_eq!(auth.kept_sign_in(&[1; 32], day(1)).unwrap(), Some(mine.id));
        assert_eq!(auth.kept_sign_in(&[1; 32], day(30)).unwrap(), Some(mine.id));
        assert_eq!(auth.kept_sign_in(&[2; 32], day(31)).unwrap(), None);
        auth.end_kept_sign_in(&[1; 32]).unwrap();
        assert_eq!(auth.kept_sign_in(&[1; 32], day(31)).unwrap(), None);
    }

    #[test]
    fn setup_code_sets_existing_login() {
        let mut store = Store::open_in_memory().unwrap();
        let glyph = store.accounts().allow(admin(), "123456789", None).unwrap();
        let setup = NewCode {
            kind: CodeKind::Setup,
            code: digest("SETUP"),
            account: Some(glyph.id),
            uses: 1,
            expires_at: None,
            note: None,
            inviter: None,
            claim: None,
        };
        store.auth().create_code(admin(), &setup).unwrap();
        let set_up = store
            .auth()
            .sign_up(
                Actor::server(),
                &SignUp {
                    player_name: None,
                    login_name: "Glyphy",
                    password_hash: HASH,
                    code: Some(digest("SETUP")),
                    email: None,
                    admission: Admission {
                        open: false,
                        invites: true,
                        approval: true,
                    },
                },
            )
            .unwrap();
        assert_eq!(set_up, SignedUp::SetUp { account: glyph.id });
        let login = store.auth().login("glyphy").unwrap().unwrap();
        assert_eq!(
            login.wire_id, 123_456_789,
            "a converted account keeps its Glyph id"
        );
        assert!(login.approved, "a setup code needs no approval");

        let invite = NewCode {
            kind: CodeKind::Invite,
            code: digest("INVITE"),
            account: None,
            uses: 1,
            expires_at: None,
            note: Some("for a friend"),
            inviter: None,
            claim: None,
        };
        store.auth().create_code(admin(), &invite).unwrap();
        let sign_up = |name| SignUp {
            player_name: None,
            login_name: name,
            password_hash: HASH,
            code: Some(digest("INVITE")),
            email: None,
            admission: Admission {
                open: false,
                invites: true,
                approval: false,
            },
        };
        let taken = store.auth().sign_up(Actor::server(), &sign_up("GLYPHY"));
        assert!(matches!(
            taken,
            Err(StoreError::Auth(AuthRefusal::NameTaken))
        ));
        let made = store
            .auth()
            .sign_up(Actor::server(), &sign_up("newbie"))
            .unwrap();
        let SignedUp::Created { account, approved } = made else {
            panic!("{made:?}")
        };
        assert!(approved);
        let login = store.auth().login("newbie").unwrap().unwrap();
        assert_eq!(login.wire_id, LIBRE_ID_BASE + account.0.unsigned_abs());
        let spent = store.auth().sign_up(Actor::server(), &sign_up("another"));
        assert!(matches!(
            spent,
            Err(StoreError::Auth(AuthRefusal::CodeRefused))
        ));
        let codes = store.auth().codes().unwrap();
        assert_eq!((codes[0].uses, codes[0].uses_left), (1, 0));
    }

    /// A player who came back with a setup code plays on under its sign-up's client id, so the next
    /// sign-up must not get that one.
    #[test]
    fn dropped_sign_up_id_not_reused() {
        let mut store = Store::open_in_memory().unwrap();
        let old = store.accounts().allow(admin(), "123456789", None).unwrap();
        let setup = NewCode {
            kind: CodeKind::Setup,
            code: digest("SETUP"),
            account: Some(old.id),
            uses: 1,
            expires_at: None,
            note: None,
            inviter: None,
            claim: None,
        };
        store.auth().create_code(admin(), &setup).unwrap();
        let admission = Admission {
            open: false,
            invites: true,
            approval: false,
        };
        let now = ts::now();
        let until = now + time::Duration::minutes(15);
        let begun = store.auth().begin_sign_up("back", HASH, until).unwrap();
        let ticket = digest("ticket");
        let issued =
            (store.auth()).issue_ticket(begun.account, &ticket, None, now, until, None, false);
        issued.unwrap();
        let done = store.auth().complete_sign_up(
            Actor::server(),
            begun.account,
            &ticket,
            Some(digest("SETUP")),
            admission,
            now,
        );
        assert_eq!(done.unwrap(), SignedUp::SetUp { account: old.id });
        assert_eq!(store.accounts().get(begun.account).unwrap(), None);
        let next = store.auth().begin_sign_up("newbie", HASH, until).unwrap();
        assert_ne!(next.wire_id, begun.wire_id);
    }

    /// On a new server the second sign-up gets the lapsed first one's account id: the first
    /// player's late invite must neither complete it nor be spent.
    #[test]
    fn late_code_completes_no_other_sign_up() {
        let mut store = Store::open_in_memory().unwrap();
        let invite = NewCode {
            kind: CodeKind::Invite,
            code: digest("INVITE"),
            account: None,
            uses: 1,
            expires_at: None,
            note: None,
            inviter: None,
            claim: None,
        };
        store.auth().create_code(admin(), &invite).unwrap();
        let now = ts::now();
        let later = now + time::Duration::hours(1);
        let mut begin = |name: &str, until| {
            let begun = store.auth().begin_sign_up(name, HASH, until).unwrap();
            let ticket = digest(name);
            let issued =
                store
                    .auth()
                    .issue_ticket(begun.account, &ticket, None, now, later, None, false);
            issued.unwrap();
            (begun.account, ticket)
        };
        let (late, late_ticket) = begin("late", now);
        let (account, ticket) = begin("newbie", later);
        assert_eq!(late, account);
        let admission = Admission {
            open: false,
            invites: true,
            approval: false,
        };
        let mut complete = |ticket| {
            let code = Some(digest("INVITE"));
            (store.auth()).complete_sign_up(Actor::server(), account, ticket, code, admission, now)
        };
        let refused = complete(&late_ticket);
        assert!(matches!(
            refused,
            Err(StoreError::Auth(AuthRefusal::Lapsed))
        ));
        assert!(matches!(complete(&ticket), Ok(SignedUp::Created { .. })));
    }

    #[test]
    fn an_email_address_is_one_accounts() {
        for good in ["a@example.org", "First.Last+tag@mail.example.org"] {
            assert!(is_email(good), "{good}");
        }
        for bad in [
            "",
            "example.org",
            "a@example",
            "@example.org",
            "a@b@example.org",
            "a..b@example.org",
            "a@example.org\r\nBcc: b@example.org",
            "a@example.org,b@example.org",
            "a b@example.org",
            "A <a@example.org>",
            "a@-example.org",
        ] {
            assert!(!is_email(bad), "{bad}");
        }

        let mut store = Store::open_in_memory().unwrap();
        let sign_up = |name, email, code| SignUp {
            player_name: None,
            login_name: name,
            password_hash: HASH,
            code,
            email: Some(email),
            admission: Admission {
                open: true,
                invites: true,
                approval: false,
            },
        };
        let mut join = |sign_up| store.auth().sign_up(Actor::server(), &sign_up);
        let first = join(SignUp {
            player_name: Some("Hero"),
            ..sign_up("first", "One@example.org", None)
        })
        .unwrap()
        .account();
        let same_name = join(SignUp {
            player_name: Some("hERO"),
            ..sign_up("second", "two@example.org", None)
        });
        assert!(matches!(
            same_name,
            Err(StoreError::Auth(AuthRefusal::PlayerName(
                crate::NameRefusal::Taken
            )))
        ));
        let taken = join(sign_up("second", "one@EXAMPLE.org", None));
        assert!(matches!(
            taken,
            Err(StoreError::Auth(AuthRefusal::EmailTaken))
        ));
        let second = join(sign_up("second", "two@example.org", None))
            .unwrap()
            .account();
        let mut auth = store.auth();
        assert_eq!(auth.email_owner("ONE@example.org").unwrap(), Some(first));
        assert!(auth.set_email(admin(), second, "one@example.org").is_err());
        let before = auth.set_email(admin(), second, "three@example.org");
        assert_eq!(before.unwrap().as_deref(), Some("two@example.org"));
        assert_eq!(auth.email_owner("two@example.org").unwrap(), None);

        // A setup code is for an account that is there already, so no new one is made with it.
        let setup = NewCode {
            kind: CodeKind::Setup,
            code: digest("SETUP"),
            account: Some(first),
            uses: 1,
            expires_at: None,
            note: None,
            inviter: None,
            claim: None,
        };
        store.auth().create_code(admin(), &setup).unwrap();
        let by_setup = sign_up("third", "four@example.org", Some(digest("SETUP")));
        assert!(store.auth().sign_up(Actor::server(), &by_setup).is_err());
        let live = store.auth().is_live_invite(&digest("SETUP"), ts::now());
        assert!(!live.unwrap());

        let data = store.export_for_player(second).unwrap().to_string();
        assert!(data.contains("three@example.org"));
        store.erase_account(admin(), second).unwrap();
        assert_eq!(store.auth().email(second).unwrap(), None);
    }

    #[test]
    fn a_mailed_link_sets_one_password() {
        let mut store = Store::open_in_memory().unwrap();
        let account = store
            .accounts()
            .allow(admin(), "123456789", None)
            .unwrap()
            .id;
        let now = ts::now();
        let until = now + time::Duration::minutes(30);
        let mut auth = store.auth();
        let link = |auth: &mut Auth<'_>, n: u8| auth.start_reset(account, &[n; 32], now, until);
        link(&mut auth, 1).unwrap();
        assert!(auth.reset_of(&[1; 32], now).unwrap().is_none(), "no login");
        let setup = NewCode {
            kind: CodeKind::Setup,
            code: digest("SETUP"),
            account: Some(account),
            uses: 1,
            expires_at: None,
            note: None,
            inviter: None,
            claim: None,
        };
        auth.create_code(admin(), &setup).unwrap();
        let sign_up = SignUp {
            player_name: None,
            login_name: "first",
            password_hash: HASH,
            code: Some(digest("SETUP")),
            email: None,
            admission: Admission {
                open: false,
                invites: false,
                approval: false,
            },
        };
        auth.sign_up(Actor::server(), &sign_up).unwrap();
        assert!(auth.reset_of(&[1; 32], now).unwrap().is_none(), "ended");

        link(&mut auth, 2).unwrap();
        link(&mut auth, 3).unwrap();
        auth.keep_sign_in(account, &[9; 32], now).unwrap();
        assert!(auth.reset_of(&[2; 32], until).unwrap().is_none(), "late");
        let set = |auth: &mut Auth<'_>, n: u8| {
            auth.reset_by_link(Actor::server(), &[n; 32], HASH, now)
                .unwrap()
        };
        assert_eq!(set(&mut auth, 4), None);
        assert_eq!(set(&mut auth, 2), Some(account));
        assert_eq!(auth.kept_sign_in(&[9; 32], now).unwrap(), None);
        for spent in [2, 3] {
            assert_eq!(set(&mut auth, spent), None);
        }

        link(&mut auth, 5).unwrap();
        auth.set_email(admin(), account, "one@example.org").unwrap();
        assert_eq!(set(&mut auth, 5), None, "its address changed");
        link(&mut auth, 6).unwrap();
        store.accounts().deny(admin(), account).unwrap();
        assert_eq!(set(&mut store.auth(), 6), None, "denied");
    }

    #[test]
    fn redeem_code_pays_account_once() {
        let mut store = Store::open_in_memory().unwrap();
        let admission = Admission {
            open: false,
            invites: true,
            approval: false,
        };
        let code = |kind, text, inviter, claim| NewCode {
            kind,
            code: digest(text),
            account: None,
            uses: 2,
            expires_at: None,
            note: None,
            inviter,
            claim,
        };
        let gift = r#"{"template":"tome_flux"}"#;
        let refused = store
            .auth()
            .create_code(admin(), &code(CodeKind::Redeem, "GIFT", None, None));
        assert!(matches!(refused, Err(StoreError::InvalidInput(_))));
        store
            .auth()
            .create_code(admin(), &code(CodeKind::Redeem, "GIFT", None, Some(gift)))
            .unwrap();
        // A redeem code signs nobody up.
        let sign_up = |name, text| SignUp {
            player_name: None,
            login_name: name,
            password_hash: HASH,
            code: Some(digest(text)),
            email: None,
            admission,
        };
        let by_gift = store
            .auth()
            .sign_up(Actor::server(), &sign_up("gifted", "GIFT"));
        assert!(matches!(
            by_gift,
            Err(StoreError::Auth(AuthRefusal::CodeRefused))
        ));
        let open = code(CodeKind::Invite, "OPEN", None, None);
        store.auth().create_code(admin(), &open).unwrap();
        let inviter = store
            .auth()
            .sign_up(Actor::server(), &sign_up("inviter", "OPEN"))
            .unwrap()
            .account();
        let invite = code(CodeKind::Invite, "FRIEND", Some(inviter), None);
        store.auth().create_code(admin(), &invite).unwrap();
        let friend = store
            .auth()
            .sign_up(Actor::server(), &sign_up("friend", "FRIEND"))
            .unwrap()
            .account();
        // Once an account, as many accounts as its uses.
        let now = ts::now();
        let row = ClaimRow {
            id: "00000000-0000-4000-8000-000000000001".into(),
            template: Some("tome_flux".into()),
            ..ClaimRow::default()
        };
        let seq = store
            .auth()
            .redeem(Actor::server(), friend, &digest("GIFT"), &row, now);
        assert_eq!(seq.unwrap(), 1);
        let again = store
            .auth()
            .redeem(Actor::server(), friend, &digest("GIFT"), &row, now);
        assert!(matches!(
            again,
            Err(StoreError::Auth(AuthRefusal::Redeemed))
        ));
        let row = ClaimRow {
            id: "00000000-0000-4000-8000-000000000002".into(),
            ..row
        };
        store
            .auth()
            .redeem(Actor::server(), inviter, &digest("GIFT"), &row, now)
            .unwrap();
        let spent = store.auth().redeemable(AccountId(99), &digest("GIFT"), now);
        assert!(matches!(
            spent,
            Err(StoreError::Auth(AuthRefusal::CodeRefused))
        ));
        assert_eq!(store.claims().list(friend).unwrap().len(), 1);
        // The invited account counts for its inviter once.
        assert_eq!(store.auth().referrals_counted(inviter).unwrap(), 0);
        assert_eq!(store.auth().count_referral(inviter, now).unwrap(), None);
        assert_eq!(
            store.auth().count_referral(friend, now).unwrap(),
            Some(inviter)
        );
        assert_eq!(store.auth().count_referral(friend, now).unwrap(), None);
        assert_eq!(store.auth().referrals_counted(inviter).unwrap(), 1);

        // The inviter erased: its invite stays the admin's, live, naming no inviter.
        let invites = |store: &mut Store| {
            let codes = store.auth().codes().unwrap().into_iter();
            codes
                .filter(|code| code.kind == CodeKind::Invite)
                .collect::<Vec<_>>()
        };
        let before = invites(&mut store);
        assert!(before.iter().any(|code| code.inviter == Some(inviter)));
        store.erase_account(admin(), inviter).unwrap();
        let after = invites(&mut store);
        assert_eq!(after.len(), before.len());
        let kept = |code: &CodeRow| code.is_live(now) && code.inviter.is_none();
        assert!(after.iter().all(kept), "{after:?}");
        let later = store
            .auth()
            .sign_up(Actor::server(), &sign_up("later", "FRIEND"));
        assert!(matches!(later, Ok(SignedUp::Created { .. })), "{later:?}");
    }
}
