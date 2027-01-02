//! Admin RPC protocol shared by trvd and trvctl: newline-delimited JSON over a Unix socket.

#![warn(missing_docs)]

pub mod access;
pub mod api;
pub mod app_requests;
pub mod appeals;
pub mod bench;
pub mod brand;
pub mod client;
pub mod data_files;
pub mod feature;
pub mod goals;
pub mod grants;
pub mod history;
pub mod http;
pub mod invites;
pub mod links;
pub mod mailing;
pub mod money;
pub mod network;
pub mod operations;
pub mod request;
pub mod results;
pub mod schedule;
pub mod server;
pub mod showcase;
pub mod timeline;
pub mod types;
pub mod updates;
pub mod webhooks;
pub mod wire;
pub mod world_map;

pub use access::{
    Access, AccessPolicy, EVENT_HOST_METHODS, MODERATOR_METHODS, OWNER_METHODS, Person, PersonRole,
    READ_ONLY_METHODS, Role, needs_second,
};
pub use api::{
    APP_ABOUT_MAX, APP_DAYS_MAX, APP_NAME_MAX, APP_PER_MINUTE_MAX, APP_REDIRECTS_MAX,
    APP_SECRET_KEEP_MAX, ApiApp, ApiAppAddParams, ApiAppDay, ApiAppEditParams, ApiAppIssued,
    ApiAppLimitParams, ApiAppParams, ApiAppSecretParams, ApiAppSwitchParams, ApiAppUsage,
    ApiAppUsageParams, ApiOpenIdKey, ApiOpenIdKeyParams, ApiPart, ApiPartInfo, ApiScope,
    ApiSetParams, ApiStatus, REDIRECT_MAX, RedirectAddress,
};
pub use bench::{
    BENCH_MINUTES_MAX, BENCH_PLAYERS_MAX, BENCH_SECONDS_MAX, BenchActivity, BenchSetParams,
    BenchShowParams, BenchStatus, BenchVerdict, BenchWindow,
};
pub use client::{AdminClient, ClientError};
pub use feature::{Feature, FeatureInfo, FeatureList, FeatureNeed, FeatureSetParams, Need};
pub use grants::{
    GearType, GemAbility, GemElement, GemShorthand, GemSize, MAX_GEM_ABILITY_CHARS, RARITY_NAMES,
    StatGiven, StatName, parse_rarity,
};
pub use history::{HISTORY_DAYS_MAX, HistoryParams};
pub use request::NameStyleParams;
pub use request::{
    AUDIT_TAIL_MAX, AccountAllowParams, AccountCollectionsParams, AccountParams,
    AccountPrivilegeParams, AccountResetProfileParams, AllowPendingParams, AuditTailParams,
    CLASS_LEVEL_MAX, CORNERSTONE_SLOTS, CollectionListParams, CollectionParams, CollectionsMode,
    CornerstoneImportParams, CornerstonePocketParams, GEAR_LEVEL_MAX, GEM_LEVEL_MAX, GEM_TIER_MAX,
    GIVEN_STATS_MAX, GRANT_MAX, GearGrantParams, GearRestatParams, GemGrantParams, ITEM_SEARCH_MAX,
    ImportApplyParams, ImportSkipParams, InventoryGrantParams, InventoryRemoveParams,
    ItemSearchKind, ItemSearchParams, KIT_NAME_MAX, LevelSetParams, MASTERY_GRANT_MAX,
    MASTERY_LEVEL_MAX, METHODS, MOB_KILL_REACH, MOB_SPAWN_MAX, MasteryGrantParams,
    MasterySetParams, MasteryTrackName, MobKillParams, MobSpawnParams, MobTitanParams,
    PUPPET_ATTACK_MAX_SECONDS, PUPPET_ATTACK_MIN_SECONDS, PUPPET_COORDINATE_MAX, PUPPET_SPAWN_MAX,
    PUPPET_WANDER_MAX, PocketAction, PrivilegeName, ProgressionAction, ProgressionSetParams,
    PuppetActParams, PuppetAction, PuppetAddParams, PuppetParams, RARITY_MAX, Request,
    SubclassSetParams, TowerRunParams, TwoFactorParams, WORLD_TIER_MAX, WorldAssignParams,
    WorldCreateParams, WorldDungeonPlaceParams, WorldParams, WorldPlaceObjectParams,
    WorldProtectParams, WorldProtectionParams, WorldPvpParams, WorldRegenParams, WorldResetParams,
    WorldTpParams, WorldUnprotectParams, WorldZoneParams, XP_GRANT_MAX, XpGrantParams,
};
pub use request::{
    AdminAddParams, AdminParams, AdminSetParams, AdminsSecondParams, ApprovalParams,
    BackupOpenParams, BackupReadParams, HealthParams,
};
pub use request::{
    AdventureParams, BadgesGrantParams, BoardsClearParams, BoardsShowParams, ClaimsGrantParams,
    CurrencyName, MetricsSetParams, StoreGrantParams, WALLET_GRANT_MAX, WalletGrantParams,
};
pub use request::{
    AuthSessionsParams, AuthSignupParams, CODE_DAYS_MAX, CaptchaSetParams, INVITE_NOTE_MAX,
    INVITE_USES_MAX, InviteCreateParams, InviteRevokeParams, MailConfirmParams, MailSecurity,
    MailSetParams, MailTestParams, SetupCodeParams, SignupMode,
};
pub use request::{
    BanParams, BannerParams, BugParams, BugSetParams, BugStateName, BugsListParams,
    ChatLinksParams, DiscordAppParams, KickParams, KickTo, LauncherColoursParams, LockParams,
    ModAllowParams, ModBanParams, MotdParams, MuteChannelName, MuteParams, NewsDeleteParams,
    NewsSaveParams, NextBuildParams, NoticeParams, ReportResolveParams, ReportsListParams,
    SANCTION_MINUTES_MAX, SANCTION_REASON_MAX, SHUTDOWN_SECONDS_DEFAULT, SHUTDOWN_SECONDS_MAX,
    ServerSayParams, ShutdownParams, SitePageParams, SiteThemeParams, WELCOME_SUBTITLE_MAX,
    WELCOME_TEXT_MAX, WELCOME_TITLE_MAX, WelcomeParams,
};
pub use request::{CHALLENGE_MINUTES_MAX, ChallengeStartParams, GoldenThreadParams};
pub use request::{
    ClubChestRemoveParams, ClubIdParams, ClubImportParams, ClubParams, ClubRestoreParams,
    CraftingSkillParams, GARDEN_AGE_MAX, GardenAgeParams,
};
pub use request::{
    DAILY_FILLS_MAX, DAILY_STARS_MAX, DailySetParams, LOGIN_DAY_MAX, RESTED_MINUTES_MAX,
    RestedSetParams, TOME_CHARGE_MAX, TomeSetParams,
};
pub use request::{
    DeniedListParams, DenyParams, NOTE_TEXT_MAX, NoteParams, PlayerCommandParams,
    SanctionLiftParams, UndenyParams, check_network,
};
pub use request::{LISTING_ID_CHARS, ListingStateName, MarketCancelParams, MarketListParams};
pub use request::{NAME_COLOUR_DAYS_MAX, TitlesGrantParams};
pub use request::{NAME_QUERY_MAX, NAME_SEARCH_MAX, NameSearchKind, NameSearchParams};
pub use request::{PVP_KILLS_MAX, PVP_MINUTES_MAX, PvpOpenParams};
pub use request::{RECLAIM_DAYS_DEFAULT, RECLAIM_DAYS_MIN, ReclaimParams, RenameParams};
pub use request::{
    TelemetryExportParams, TelemetryReportParams, TelemetrySection, TelemetryWindow,
};
pub use request::{
    WATCH_DAYS_MAX, WATCH_GAINS_MAX, WATCH_NOTE_MAX, WatchGainsParams, WatchListParams,
    WatchReviewParams, WatchShowParams, WatchVerdict,
};
pub use server::{
    Actor, AdminBackend, DEFAULT_MOD_SOCKET_PATH, DEFAULT_SOCKET_PATH, SOCKET_MODE,
    bind_admin_socket, serve, to_result,
};
pub use types::{
    Aabb, AccountId, AccountRef, AreaId, ChatChannel, ChatText, ClassName, CollectableKey,
    CollectionKindName, ContainerName, DisplayName, Emote, EntityRef, GlyphAccountId, ImportState,
    InvalidValue, ItemQuery, MAX_CHAT_CHARS, MAX_CLASS_NAME_CHARS, MAX_COLLECTABLE_KEY_CHARS,
    MAX_ITEM_QUERY_CHARS, MAX_MOB_NAME_CHARS, MAX_PREFAB_CHARS, MAX_STYLE_CHARS, MergeMode,
    MobName, MobRole, NEWS_TITLE_MAX, NOTICE_LINES_MAX, NOTICE_MAX, NewsKind, NewsTitle,
    NoticeText, PAGE_MAX, PLAIN_WORD_MAX, PageText, PendingToken, PlainWord, PrefabPath,
    SECRET_MAX, Secret, SitePage, StyleName, THEMES, ThemeName, Timestamp, TowerDifficulty,
    WEB_ADDRESS_MAX, WebAddress, WorldId, WorldKind, WorldName, WorldRef,
};
pub use updates::{Update, UpdateLog, UpdatePart, UpdatesDeleteParams, UpdatesSaveParams};
pub use wire::{AdminError, MAX_LINE_BYTES, Response};
