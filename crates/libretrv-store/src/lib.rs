//! SQLite persistence for trvd: the account allow-list, imported profiles and their local
//! progress, players' held items, the shop's wallets, player trades and the Marketplace,
//! cornerstones, worlds and protected areas, chunk edits, placed objects, and the append-only
//! audit log.

use std::fmt;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, TransactionBehavior};
use tracing::info;

/// Error returned when parsing one of the crate's text enums ([`ImportKind`], [`ApplyMode`],
/// [`WorldKind`], [`ProfileTable`]) from a string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseEnumError {
    what: &'static str,
    value: String,
    expected: &'static [&'static str],
}

impl fmt::Display for ParseEnumError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "unknown {} {:?}; expected one of: {}",
            self.what,
            self.value,
            self.expected.join(", ")
        )
    }
}

impl std::error::Error for ParseEnumError {}

/// Declares a fieldless enum stored as TEXT, with `as_str`, `ALL`, `Display`, `FromStr`, `ToSql`
/// and `FromSql`.
macro_rules! text_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident($what:literal) {
            $( $(#[$vmeta:meta])* $variant:ident => $text:literal ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $( $(#[$vmeta])* $variant ),+
        }

        impl $name {
            /// Every variant, in declaration order.
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            /// Text form, as stored in the database and accepted by `FromStr`.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $text),+
                }
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl ::std::str::FromStr for $name {
            type Err = $crate::ParseEnumError;

            fn from_str(text: &str) -> ::std::result::Result<Self, Self::Err> {
                match text {
                    $($text => Ok($name::$variant),)+
                    _ => Err($crate::ParseEnumError {
                        what: $what,
                        value: text.to_owned(),
                        expected: &[$($text),+],
                    }),
                }
            }
        }

        impl ::rusqlite::ToSql for $name {
            fn to_sql(&self) -> ::rusqlite::Result<::rusqlite::types::ToSqlOutput<'_>> {
                Ok(::rusqlite::types::ToSqlOutput::from(self.as_str()))
            }
        }

        impl ::rusqlite::types::FromSql for $name {
            fn column_result(
                value: ::rusqlite::types::ValueRef<'_>,
            ) -> ::rusqlite::types::FromSqlResult<Self> {
                value
                    .as_str()?
                    .parse()
                    .map_err(|err: $crate::ParseEnumError| ::rusqlite::types::FromSqlError::Other(Box::new(err)))
            }
        }
    };
}

pub mod accounts;
pub mod admins;
pub mod app_requests;
pub mod app_usage;
pub mod appeals;
pub mod audit;
pub mod auth;
pub mod backup;
pub mod bug_reports;
pub mod chunks;
pub mod claims;
pub mod club_fixtures;
pub mod clubs;
pub mod commons;
pub mod cornerstones;
pub mod devices;
pub mod discord_accounts;
mod encoding;
mod error;
pub mod events;
pub mod friends;
pub mod goals;
pub mod history;
mod ids;
pub mod import;
pub mod invites;
pub mod items;
pub mod known_devices;
pub mod ledger;
pub mod likes;
pub mod links;
pub mod mailings;
pub mod mails;
pub mod maps;
pub mod market;
pub mod metrics;
mod migrate;
pub mod moderation;
pub mod money_watch;
pub mod network_players;
pub mod news;
pub mod oauth;
pub mod objects;
pub mod operations;
pub mod overlays;
pub mod passkeys;
pub mod profile;
pub mod schedule;
pub mod shop;
pub mod showcase;
pub mod signals;
pub mod status;
pub mod timeline;
pub mod titles;
pub mod trades;
pub mod trusts;
mod ts;
pub mod two_factor;
pub mod updates;
pub mod visibility;
pub mod webhooks;
pub mod worlds;

pub use accounts::{Account, Accounts, CHOSEN_NAME_LEN, NameRefusal, RenameBy, mask_glyph_id};
pub use admins::{
    ADMIN_LOGIN_MAX, ADMIN_NAME_MAX, APPROVAL_LASTS, AdminRole, AdminRow, Admins, ApprovalRow,
};
pub use appeals::{APPEAL_MAX, Answer, AppealRow, Appeals};
pub use audit::{Actor, Audit, AuditEntry, AuditRecord};
pub use auth::{
    Admission, Auth, AuthRefusal, Awaiting, CodeKind, CodeRow, LIBRE_ID_BASE, Login, NewCode,
    Setting, SignUp, SignUpStep, SignUpWeek, SignedUp, TicketRow,
};
pub use bug_reports::{BUG_ANSWER_MAX, BUGS_KEPT_FOR, BUGS_MAX, BugReports, BugRow, BugState};
pub use chunks::{ChunkEdit, ChunkEdits};
pub use claims::{ClaimRow, ClaimWrite, Claims};
pub use club_fixtures::{ClubFixtureRows, FixtureChange, FixturePlace, FixtureRow};
pub use clubs::{
    CLUB_NAME_MAX, ClubAccount, ClubChange, ClubRecord, ClubRow, Clubs, DetachedClub, HeroRow,
    LogEntry, LogRow, MemberRow, NewClub, ProgressRow, Purged, RankRow, ZoneRow,
};
pub use commons::{Commons, CommonsSlot, CommonsTake};
pub use cornerstones::HeldLot;
pub use cornerstones::{
    Cornerstone, CornerstoneRevision, Cornerstones, SLOT_NAME_MAX, StagedCornerstone,
};
pub use error::{ErrorClass, Result, StoreError};
pub use events::{Event, EventKind, EventPage, Events};
pub use friends::{FriendRow, Friends, Relation, Removed};
pub use history::{DayNumbers, HISTORY_DAYS, History, LoadStep, MoneyDay};
pub use ids::{AccountId, AreaId, ClubId, ObjectId, WorldId};
pub use import::{
    ApplyMode, ApplyOptions, ApplyReport, Import, ImportAction, ImportKind, ImportState,
    ProfileTable, StagedRow, TableCounts,
};
pub use items::{
    ChestItems, ChestRow, ClubChestItems, ItemHolder, ItemRow, Items, MAX_ITEM_PREFAB, StoredData,
};
pub use ledger::{Flows, ItemFlow, ItemSource, Ledger, WalletFlow};
pub use likes::Likes;
pub use mails::{DueMail, MailOutcome, MailRow, Mails};
pub use market::{
    Expect, LISTING_SLOTS, ListFilter, Listing, ListingState, MARKET_CANCEL_ACTION, MARKET_REASON,
    MAX_LISTING_COUNT, MAX_LISTING_PRICE, Market, MarketError, PricedDay, Query, Reclaim,
};
pub use metrics::{Metrics, Ranked, Score, Standing};
pub use moderation::{
    AddressBanRow, AltRow, Moderation, MuteChannel, NOTE_MAX, NewSanction, NoteRow, ReportRow,
    SanctionKind, SanctionRow, ServerSetting, SiteSecret, SiteSetting,
};
pub use news::{NEWS_MAX, News, NewsKind, NewsPost};
pub use objects::{
    MAX_OBJECT_PATH, NewObject, OBJECT_ROTATIONS, OBJECT_TILTS, PlacedObject, PlacedObjects,
};
pub use operations::{
    ERASE_ACTION, EraseReport, Everyone, GIFT_ALL_ACTION, MIND_CHANGE, RESET_EVERYONE_ACTION,
    RESTORE_ACTION, RestoreReport,
};
pub use profile::{
    BADGE_COLLECTION, CLASS_COLLECTION, Character, CollectionEntry, InventoryItem, MarkerWork,
    Profile, ProfileMeta, ProfileSnapshot, Profiles, RECIPE_COLLECTION, RESET_ACTION, ResetReport,
    Tracked,
};
pub use shop::{
    BALANCE_MAX, CLAIM_REASON, Currency, ITEM_REASON, PURCHASE_REASON, Purchase,
    STORE_GRANT_ACTION, Timed, WALLET_GRANT_ACTION, Wallet, Wallets,
};
pub use signals::{Gain, REVIEW_NOTE_MAX, SignalReview, SignalRow, Signals};
pub use status::{PartStatus, Status, StatusDay, StatusPart, StatusState};
pub use timeline::{Moment, MomentKind};
pub use titles::{TitleRow, Titles, WORN_PREFIX, WORN_SUFFIX};
pub use trades::{
    ChestStorage, Held, HeldChest, HeldGround, HeldRows, MovedStack, TRADE_ACTION, TradeEntry,
    Trades,
};
pub use updates::{UPDATES_MAX, Update, UpdatePart, Updates};
pub use visibility::{Podium, Seen, Shows, Visibility};
pub use worlds::{
    Aabb, GardenRow, GroundColumn, ImportedGround, InvalidAabb, MAX_TIER, NewGround, NewWorld,
    PlacedDungeonRow, ProtectedArea, TerraformRow, TowerArrival, World, WorldKind, WorldReset,
    Worlds,
};

/// Tunables for [`Store::open_with`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StoreOptions {
    /// How long a statement waits for a lock held by another connection (for example a backup)
    /// before failing with `SQLITE_BUSY`. Default: 5 s.
    pub busy_timeout: Duration,
    /// Cornerstone revisions kept per account and slot after each gameplay save. Default: 20.
    pub cornerstone_revisions_kept: NonZeroU32,
}

/// Prepared statements a connection keeps: more than play uses, so that none is prepared anew.
const STATEMENTS_KEPT: usize = 256;

/// The bytes of WAL file kept for reuse once it starts anew; a longer one is cut to this.
const WAL_KEPT: i64 = 64 << 20;

/// How often one [`Store::checkpoint`] copies, at most.
const CHECKPOINT_PASSES: usize = 8;

const DEFAULT_CORNERSTONE_REVISIONS_KEPT: NonZeroU32 = NonZeroU32::new(20).unwrap();

impl Default for StoreOptions {
    fn default() -> Self {
        Self {
            busy_timeout: Duration::from_secs(5),
            cornerstone_revisions_kept: DEFAULT_CORNERSTONE_REVISIONS_KEPT,
        }
    }
}

/// The trvd database. See the crate docs for ownership and concurrency rules.
#[derive(Debug)]
pub struct Store {
    conn: Connection,
    options: StoreOptions,
    /// The highest id among the accounts of sign-ups dropped since the store was opened
    /// ([`auth`]), 0 before the first.
    last_dropped: i64,
    /// The `data_version` this connection last checkpointed at ([`Store::checkpoint`]): SQLite's
    /// count of the other connections' commits this one saw.
    checkpointed: Option<i64>,
}

impl Store {
    /// Opens (creating if needed, with mode 0600) the database at `path` with default options,
    /// enables WAL, `synchronous=NORMAL`, foreign keys and a busy timeout, and migrates the schema.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with(path, StoreOptions::default())
    }

    /// [`Store::open`] with explicit options.
    pub fn open_with(path: impl AsRef<Path>, options: StoreOptions) -> Result<Self> {
        let path = path.as_ref();
        create_private_file(path)?;
        let conn = Connection::open(path)?;
        // Before the first statement: switching to WAL can meet a lock held by a backup.
        conn.busy_timeout(options.busy_timeout)?;
        let journal_mode: String =
            conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
        if !journal_mode.eq_ignore_ascii_case("wal") {
            return Err(StoreError::WalUnavailable(journal_mode));
        }
        let store = Self::init(conn, options)?;
        info!(path = %path.display(), schema = migrate::latest_version(), "store opened");
        Ok(store)
    }

    /// A private in-memory database with the full schema, for tests and tools.
    pub fn open_in_memory() -> Result<Self> {
        Self::open_in_memory_with(StoreOptions::default())
    }

    /// [`Store::open_in_memory`] with explicit options.
    pub fn open_in_memory_with(options: StoreOptions) -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.busy_timeout(options.busy_timeout)?;
        Self::init(conn, options)
    }

    fn init(mut conn: Connection, options: StoreOptions) -> Result<Self> {
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        // A read-only container has no folder for the temporary files of a large delete.
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.pragma_update(None, "journal_size_limit", WAL_KEPT)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let foreign_keys: bool = conn.pragma_query_value(None, "foreign_keys", |row| row.get(0))?;
        if !foreign_keys {
            return Err(StoreError::ForeignKeysUnavailable);
        }
        conn.set_transaction_behavior(TransactionBehavior::Immediate);
        conn.set_prepared_statement_cache_capacity(STATEMENTS_KEPT);
        migrate::run(&mut conn)?;
        Ok(Self {
            conn,
            options,
            last_dropped: 0,
            checkpointed: None,
        })
    }

    /// The database file, `None` for an in-memory database: another [`Store::open`] of it is a
    /// second connection to the same data (WAL lets them read while one writes).
    pub fn path(&self) -> Option<PathBuf> {
        self.conn
            .path()
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
    }

    /// Stops this connection's automatic checkpoints, which a commit past 1,000 pages of WAL
    /// otherwise runs before it returns; another connection's [`Store::checkpoint`] does them
    /// instead. The connection keeps it until it closes.
    pub fn stop_auto_checkpoints(&self) -> Result<()> {
        self.conn.pragma_update(None, "wal_autocheckpoint", 0)?;
        Ok(())
    }

    /// A passive checkpoint: copies what the WAL holds into the database file as far as no
    /// reader needs the older pages, without waiting for any connection. Returns the WAL's frames
    /// and how many of them are now in the database file; `None`, with nothing done, when no other
    /// connection wrote since this one's last checkpoint.
    ///
    /// The first commit after a whole checkpoint starts the WAL anew and syncs its header to the
    /// disk before it returns, tens of milliseconds on a busy disk. This connection makes that
    /// commit itself, one that changes nothing, so that no world's thread waits for it.
    ///
    /// A commit made during the copy keeps the WAL from starting anew, and it would grow on until a
    /// checkpoint met none. So the few frames that came meanwhile are copied too, up to
    /// `CHECKPOINT_PASSES` times.
    pub fn checkpoint(&mut self) -> Result<Option<(i64, i64)>> {
        let mut version = data_version(&self.conn)?;
        if self.checkpointed == Some(version) {
            return Ok(None);
        }
        let mut copied = (0, 0);
        for _ in 0..CHECKPOINT_PASSES {
            copied = self
                .conn
                .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| {
                    Ok((row.get(1)?, row.get(2)?))
                })?;
            if copied.0 != copied.1 {
                break;
            }
            let tx = self.conn.transaction()?;
            let now = data_version(&tx)?;
            if now == version {
                tx.pragma_update(None, "user_version", migrate::current_version(&tx)?)?;
                tx.commit()?;
                self.checkpointed = Some(version);
                break;
            }
            version = now;
        }
        Ok(Some(copied))
    }

    /// Schema version of the open database (`PRAGMA user_version`).
    pub fn schema_version(&self) -> Result<u32> {
        migrate::current_version(&self.conn)
    }

    /// The options the store was opened with.
    pub fn options(&self) -> &StoreOptions {
        &self.options
    }

    /// Accounts and the allow-list.
    pub fn accounts(&mut self) -> Accounts<'_> {
        Accounts { store: self }
    }

    /// trvd's own logins, issued tickets, invite and setup codes ([`auth`]).
    pub fn auth(&mut self) -> Auth<'_> {
        Auth {
            store: self,
            from: None,
            invited: None,
        }
    }

    /// Profile reads and gameplay writes (`upsert_*_local`).
    pub fn profile(&mut self) -> Profiles<'_> {
        Profiles { store: self }
    }

    /// Players' held items.
    pub fn items(&mut self) -> Items<'_> {
        Items { store: self }
    }

    /// Each account's item and currency moves ([`ledger`]).
    pub fn ledger(&mut self) -> Ledger<'_> {
        Ledger { store: self }
    }

    /// The shop's wallets and their ledger.
    pub fn wallets(&mut self) -> Wallets<'_> {
        Wallets { store: self }
    }

    /// The accounts' claims ([`claims`]).
    pub fn claims(&mut self) -> Claims<'_> {
        Claims { store: self }
    }

    /// The accounts' counters ([`metrics`]).
    pub fn metrics(&mut self) -> Metrics<'_> {
        Metrics { store: self }
    }

    /// What placed objects hold in their own storage (community chests).
    pub fn chest_items(&mut self) -> ChestItems<'_> {
        ChestItems { store: self }
    }

    /// Finished player trades and the held item state they write ([`trades`]).
    pub fn trades(&mut self) -> Trades<'_> {
        Trades { store: self }
    }

    /// The Marketplace's listings ([`market`]).
    pub fn market(&mut self) -> Market<'_> {
        Market { store: self }
    }

    /// What happened on the server ([`events`]).
    pub fn events(&mut self) -> Events<'_> {
        Events { store: self }
    }

    /// The apps players asked for ([`app_requests`]).
    pub fn app_requests(&mut self) -> app_requests::AppRequests<'_> {
        app_requests::AppRequests { store: self }
    }

    /// The news that goes out by mail ([`mailings`]).
    pub fn mailings(&mut self) -> mailings::Mailings<'_> {
        mailings::Mailings { store: self }
    }

    /// The players' stream overlays ([`overlays`]).
    pub fn overlays(&mut self) -> overlays::Overlays<'_> {
        overlays::Overlays { store: self }
    }

    /// The public links to the maps of worlds ([`maps`]).
    pub fn maps(&mut self) -> maps::Maps<'_> {
        maps::Maps { store: self }
    }

    /// What all players work toward together ([`goals`]).
    pub fn goals(&mut self) -> goals::Goals<'_> {
        goals::Goals { store: self }
    }

    /// The builds players show and vote on ([`showcase`]).
    pub fn showcase(&mut self) -> showcase::Showcase<'_> {
        showcase::Showcase { store: self }
    }

    /// The addresses told of events ([`webhooks`]).
    pub fn webhooks(&mut self) -> webhooks::Webhooks<'_> {
        webhooks::Webhooks { store: self }
    }

    /// What admins planned for later ([`schedule`]).
    pub fn schedule(&mut self) -> schedule::Schedule<'_> {
        schedule::Schedule { store: self }
    }

    /// What banned players wrote about their bans ([`appeals`]).
    pub fn appeals(&mut self) -> Appeals<'_> {
        Appeals { store: self }
    }

    /// Numbers over time ([`history`]).
    pub fn history(&mut self) -> History<'_> {
        History { store: self }
    }

    /// What strangers see of players ([`visibility`]).
    pub fn visibility(&mut self) -> Visibility<'_> {
        Visibility { store: self }
    }

    /// The news on the website ([`news`]).
    pub fn news(&mut self) -> News<'_> {
        News { store: self }
    }

    /// The update log that launchers show ([`updates`]).
    pub fn updates(&mut self) -> Updates<'_> {
        Updates { store: self }
    }

    /// Whether the server's parts work ([`status`]).
    pub fn status(&mut self) -> Status<'_> {
        Status { store: self }
    }

    /// What clubs' chests hold ([`ClubChestItems`]).
    pub fn club_chest_items(&mut self) -> ClubChestItems<'_> {
        ClubChestItems { store: self }
    }

    /// What the hubs' Community Chest holds ([`Commons`]).
    pub fn commons(&mut self) -> Commons<'_> {
        Commons { store: self }
    }

    /// The import state machine.
    pub fn import(&mut self) -> Import<'_> {
        Import { store: self }
    }

    /// Cornerstone revisions.
    pub fn cornerstones(&mut self) -> Cornerstones<'_> {
        Cornerstones { store: self }
    }

    /// Worlds and protected areas.
    pub fn worlds(&mut self) -> Worlds<'_> {
        Worlds { store: self }
    }

    /// Clubs, their members, ranks and blocklists ([`clubs`]).
    pub fn clubs(&mut self) -> Clubs<'_> {
        Clubs { store: self }
    }

    /// Friends and ignores ([`friends`]).
    pub fn friends(&mut self) -> Friends<'_> {
        Friends { store: self }
    }

    /// Titles and name colours ([`titles`]).
    pub fn titles(&mut self) -> Titles<'_> {
        Titles { store: self }
    }

    /// The club worlds each account liked ([`likes`]).
    pub fn likes(&mut self) -> Likes<'_> {
        Likes { store: self }
    }

    /// Bans, mutes, kicks, spam reports and the server switches ([`moderation`]).
    pub fn moderation(&mut self) -> Moderation<'_> {
        Moderation { store: self }
    }

    /// The HTTP API's apps, what players allowed them and their tokens ([`oauth`]).
    pub fn oauth(&mut self) -> oauth::OAuth<'_> {
        oauth::OAuth { store: self }
    }

    /// What trvd saw of accounts that a fair player's client does not do ([`signals`]).
    pub fn signals(&mut self) -> Signals<'_> {
        Signals { store: self }
    }

    /// The bug reports that players sent from the launcher.
    pub fn bug_reports(&mut self) -> BugReports<'_> {
        BugReports { store: self }
    }

    /// Persisted chunk edits.
    pub fn chunk_edits(&mut self) -> ChunkEdits<'_> {
        ChunkEdits { store: self }
    }

    /// Placed objects.
    pub fn objects(&mut self) -> PlacedObjects<'_> {
        PlacedObjects { store: self }
    }

    /// The people who administer the server.
    pub fn admins(&mut self) -> Admins<'_> {
        Admins { store: self }
    }

    /// The audit log.
    pub fn audit(&mut self) -> Audit<'_> {
        Audit { store: self }
    }
}

/// SQLite's count of the other connections' commits that `conn` saw.
fn data_version(conn: &Connection) -> Result<i64> {
    Ok(conn.pragma_query_value(None, "data_version", |row| row.get(0))?)
}

/// Creates the database file with owner-only permissions if it does not exist yet; SQLite gives
/// the `-wal` and `-shm` files the same permissions. An existing file keeps its permissions, with
/// a warning when group or others can access it (for example a restored backup).
fn create_private_file(path: &Path) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(metadata) = std::fs::metadata(path) {
                    let mode = metadata.permissions().mode() & 0o777;
                    if mode & 0o077 != 0 {
                        tracing::warn!(
                            path = %path.display(),
                            mode = %format!("{mode:03o}"),
                            "database file is accessible by group or others; it holds Glyph account ids, restrict it to mode 600"
                        );
                    }
                }
            }
            Ok(())
        }
        Err(source) => Err(StoreError::CreateFile {
            path: path.to_owned(),
            source,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<Store>();
    }

    #[test]
    fn file_db_sets_pragmas() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("trvd.db")).unwrap();
        let pragma = |name: &str| -> String {
            store
                .conn
                .pragma_query_value(None, name, |row| row.get::<_, rusqlite::types::Value>(0))
                .map(|value| match value {
                    rusqlite::types::Value::Integer(n) => n.to_string(),
                    rusqlite::types::Value::Text(text) => text,
                    other => format!("{other:?}"),
                })
                .unwrap()
        };
        assert_eq!(pragma("journal_mode"), "wal");
        assert_eq!(pragma("synchronous"), "1", "NORMAL");
        assert_eq!(pragma("foreign_keys"), "1");
        assert_eq!(pragma("busy_timeout"), "5000");
        let path = store.path().unwrap();
        assert!(path.ends_with("trvd.db"));
        assert_eq!(Store::open_in_memory().unwrap().path(), None);
    }

    #[test]
    fn checkpoints_left_to_other_connection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trvd.db");
        let mut world = Store::open(&path).unwrap();
        world.stop_auto_checkpoints().unwrap();
        let pages: i64 = world
            .conn
            .pragma_query_value(None, "wal_autocheckpoint", |row| row.get(0))
            .unwrap();
        assert_eq!(pages, 0);
        // Past 1,000 pages of WAL, nothing is copied back until the other connection does it.
        let blob = vec![7u8; 4096];
        let actor = Actor::Server { pid: 1 };
        let id = (world
            .worlds()
            .create(actor, &NewWorld::new("w", WorldKind::Hub)))
        .unwrap()
        .id;
        for cy in 0..1_200 {
            world.chunk_edits().upsert(id, 0, cy, 0, &blob).unwrap();
        }
        let mut checkpointer = Store::open(&path).unwrap();
        let (log, done) = checkpointer.checkpoint().unwrap().unwrap();
        assert!(log > 1_000, "{log} frames");
        assert_eq!(done, log);
        // Nothing to copy until the world writes again, whose commit the restarted WAL holds.
        assert_eq!(checkpointer.checkpoint().unwrap(), None);
        world.chunk_edits().upsert(id, 0, 0, 0, &blob).unwrap();
        let (log, done) = checkpointer.checkpoint().unwrap().unwrap();
        assert!((2..100).contains(&log), "{log} frames");
        assert_eq!(done, log);
        assert_eq!(world.chunk_edits().load_all(id).unwrap().len(), 1_200);
    }

    #[test]
    fn in_memory_database_enforces_foreign_keys() {
        let store = Store::open_in_memory().unwrap();
        let err = store
            .conn
            .execute(
                "INSERT INTO characters (account_id, class_id, level, xp) VALUES (999, 1, 1, 0)",
                [],
            )
            .unwrap_err();
        assert!(encoding::is_foreign_key_violation(&err), "{err}");
    }

    #[test]
    fn parse_enum_error_lists_expected_values() {
        let err = "nope".parse::<WorldKind>().unwrap_err();
        assert_eq!(
            err.to_string(),
            r#"unknown world kind "nope"; expected one of: hub, adventure, cornerstone, run, tower_lobby, club, vault_club, sky_realm, minigame, geode_hub, tutorial, delve, geode_cave"#
        );
    }
}
