//! Admin requests: one [`Request`] variant per method, with typed parameters.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::access::PersonRole;
use crate::api::{
    ApiAppAddParams, ApiAppEditParams, ApiAppLimitParams, ApiAppParams, ApiAppSecretParams,
    ApiAppSwitchParams, ApiAppUsageParams, ApiOpenIdKeyParams, ApiSetParams,
};
use crate::grants::{GearType, GemAbility, GemElement, GemSize, StatGiven};
use crate::types::{
    Aabb, AccountRef, AreaId, ChatChannel, ChatText, ClassName, CollectableKey, CollectionKindName,
    ContainerName, DisplayName, Emote, EntityRef, GlyphAccountId, InvalidValue, ItemQuery,
    MergeMode, MobName, MobRole, NewsKind, NewsTitle, NoticeText, PageText, PendingToken,
    PlainWord, PrefabPath, Secret, SitePage, StyleName, ThemeName, TowerDifficulty, WebAddress,
    WorldKind, WorldName, WorldRef, check_free_text,
};
use crate::wire::AdminError;

/// Largest `n` accepted by `audit.tail`.
pub const AUDIT_TAIL_MAX: u32 = 10_000;

/// Most matches `item.search` returns.
pub const ITEM_SEARCH_MAX: u32 = 500;

/// Most names `name.search` returns.
pub const NAME_SEARCH_MAX: u32 = 50;

/// Longest query of `name.search`, in characters.
pub const NAME_QUERY_MAX: usize = 64;

/// Largest distance from 0, in blocks, of a point in `puppet.act` (`goto`, `teleport`).
pub const PUPPET_COORDINATE_MAX: f32 = 1.0e6;

/// Shortest basic-attack hold of `puppet.act` `attack`, in seconds.
pub const PUPPET_ATTACK_MIN_SECONDS: f32 = 0.1;

/// Longest basic-attack hold of `puppet.act` `attack`, in seconds.
pub const PUPPET_ATTACK_MAX_SECONDS: f32 = 60.0;

/// Most mobs one `puppet.act` `spawn` places, as an admin's `!spawn`.
pub const PUPPET_SPAWN_MAX: u32 = 5;

/// Most mobs one `mob.spawn` brings, as `!spawn` (one per spawn offset beside the player).
pub const MOB_SPAWN_MAX: u32 = 5;

/// Largest radius of `puppet.act` `wander`, in blocks.
pub const PUPPET_WANDER_MAX: f32 = 32.0;

/// Most items one `inventory.grant` gives.
pub const GRANT_MAX: u32 = 1_000_000;

/// The cornerstone slots an account has (`libretrv_world::SLOTS`).
pub const CORNERSTONE_SLOTS: u8 = 5;

/// The highest rarity `gear.grant` takes: 31, Mystic5, the last of the exe's `KItemRarity`.
pub const RARITY_MAX: u32 = 31;

/// The highest level `gear.grant` takes: 5, the last a piece's upgrades reach.
pub const GEAR_LEVEL_MAX: u32 = 5;

/// The highest tier `gem.grant` takes: 999, the empowered slots' top (the install's
/// `gem_gemuserinfo`). trvd takes only the tiers the
/// game has, 27 in 103-457.
pub const GEM_TIER_MAX: u32 = 999;

/// The highest level `gem.grant` takes. trvd takes only up to the tier's highest, 3 to 35
/// in 103-457 (the install's `gem_upgradedata`).
pub const GEM_LEVEL_MAX: u32 = 100;

/// Most stats one `gear.grant` or `gem.grant` gives: a piece's primary, light and three
/// secondaries.
pub const GIVEN_STATS_MAX: usize = 5;

/// Most experience one `xp.grant` gives: more than takes a class from level 1 to the top
/// (12,119,650 in 103-457, libretrv-world's progress table).
pub const XP_GRANT_MAX: u32 = 100_000_000;

/// The highest class level `level.set` takes: 30, the game's (the client's experience
/// table, libretrv-world's `progress::MAX_LEVEL`).
pub const CLASS_LEVEL_MAX: u32 = 30;

/// Most mastery experience one `mastery.grant` gives.
pub const MASTERY_GRANT_MAX: u32 = 100_000_000;

/// The highest mastery level `mastery.set` takes: 1,000, the last of the 103-457 install's TRV
/// mastery track (`prefabs/meta/meta.binfab`); trvd takes only up to its track's.
pub const MASTERY_LEVEL_MAX: u32 = 1_000;

/// Most of a currency one `wallet.grant` gives or takes: a balance's top, the client's int that
/// holds it (the 0xA6 fields; libretrv-store's `BALANCE_MAX`).
pub const WALLET_GRANT_MAX: i64 = 2_147_483_647;

/// Most hours `garden.age` moves a garden back: a year.
pub const GARDEN_AGE_MAX: u32 = 8_760;

/// The stars and fills `daily.set` takes at most: the bar's goal, 0x148 f2's default, and the
/// day's five fills (the client and `prefabs/quest/questhistory`).
pub const DAILY_STARS_MAX: u32 = 50;
/// See [`DAILY_STARS_MAX`].
pub const DAILY_FILLS_MAX: u32 = 5;
/// The New Player day `daily.set` takes at most: the schedule's seven
/// (`prefabs/dailylogin/newplayer`).
pub const LOGIN_DAY_MAX: u32 = 7;

/// The charge `tome.set` takes at most: the largest tome's fill (the Nekonomicon's 0x284).
pub const TOME_CHARGE_MAX: u32 = 100_000;

/// The minutes `rested.set` takes at most; trvd holds a pool to its full size.
pub const RESTED_MINUTES_MAX: u32 = 1_440;

/// The minutes a `challenge.start` run lasts at most: two hours; trvd refuses more.
pub const CHALLENGE_MINUTES_MAX: u32 = 120;

/// The most kills a `pvp.open` match is played to.
pub const PVP_KILLS_MAX: u32 = 500;

/// The longest play of a `pvp.open` match, in minutes.
pub const PVP_MINUTES_MAX: u32 = 60;

/// Every method name, as it appears on the wire.
pub const METHODS: [&str; 263] = [
    "status",
    "server.metrics",
    "server.net",
    "telemetry.report",
    "telemetry.export",
    "account.list",
    "account.allow",
    "account.deny",
    "account.pending",
    "account.allow_pending",
    "account.reset_profile",
    "import.status",
    "import.arm",
    "import.cancel",
    "import.apply",
    "import.skip",
    "world.list",
    "world.create",
    "world.reset",
    "world.protect",
    "world.unprotect",
    "world.areas",
    "world.pvp",
    "world.protection",
    "world.assign",
    "world.tp",
    "world.zone",
    "world.dungeons",
    "world.dungeon_place",
    "world.place_object",
    "world.regen",
    "puppet.add",
    "puppet.list",
    "puppet.status",
    "puppet.act",
    "puppet.remove",
    "bench.set",
    "bench.show",
    "bench.stop",
    "inventory.grant",
    "inventory.remove",
    "inventory.list",
    "gear.grant",
    "gear.restat",
    "gem.grant",
    "xp.grant",
    "level.set",
    "subclass.set",
    "progression.show",
    "progression.set",
    "mastery.grant",
    "mastery.set",
    "account.privilege",
    "account.name_style",
    "account.name_style_check",
    "account.name_style_set",
    "account.collections",
    "wallet.grant",
    "store.grant",
    "claims.list",
    "claims.grant",
    "metrics.show",
    "metrics.set",
    "badges.list",
    "badges.grant",
    "titles.list",
    "titles.grant",
    "adventures.show",
    "adventures.grant",
    "adventures.complete",
    "goldenthread.show",
    "goldenthread.set",
    "goldenthread.reset",
    "boards.show",
    "boards.clear",
    "daily.set",
    "tome.set",
    "rested.set",
    "challenge.show",
    "challenge.start",
    "challenge.stop",
    "pvp.open",
    "pvp.show",
    "collection.grant",
    "collection.remove",
    "collection.list",
    "item.search",
    "name.search",
    "audit.tail",
    "mob.list",
    "mob.spawn",
    "mob.titan",
    "mob.despawn",
    "mob.kill",
    "tower.run",
    "player.where",
    "cornerstone.import",
    "cornerstone.pocket",
    "garden.list",
    "garden.age",
    "crafting.skill",
    "trade.list",
    "market.list",
    "market.cancel",
    "server.reload",
    "account.snapshots",
    "account.restore",
    "account.export",
    "account.delete",
    "economy.flow",
    "trade.history",
    "claims.grant_all",
    "club.list",
    "club.show",
    "club.chests",
    "club.chest_remove",
    "club.disband",
    "club.detached",
    "club.restore",
    "club.purge",
    "club.import",
    "auth.ticket",
    "auth.revoke",
    "auth.status",
    "auth.signup",
    "mail.set",
    "mail.test",
    "mail.confirm",
    "captcha.set",
    "account.email",
    "auth.two_factor",
    "account.two_factor_off",
    "api.status",
    "api.set",
    "api.app_add",
    "api.app_edit",
    "api.app_switch",
    "api.app_limit",
    "api.app_secret",
    "api.app_remove",
    "api.app_usage",
    "feature.list",
    "feature.set",
    "auth.sessions",
    "invite.create",
    "invite.list",
    "invite.revoke",
    "redeem.create",
    "account.setup_code",
    "account.ban",
    "account.unban",
    "account.mute",
    "account.unmute",
    "account.sanctions",
    "session.kick",
    "reports.list",
    "reports.resolve",
    "bugs.list",
    "bugs.show",
    "bugs.set",
    "bugs.delete",
    "watch.list",
    "watch.show",
    "watch.gains",
    "watch.review",
    "server.say",
    "server.motd",
    "server.welcome",
    "server.notice",
    "server.banner",
    "site.pages",
    "site.page_set",
    "site.theme",
    "site.discord_app",
    "site.next_build",
    "site.chat_links",
    "site.launcher_colours",
    "network.show",
    "network.set",
    "data.files",
    "data.show",
    "data.check",
    "data.save",
    "data.restore",
    "mods.banned",
    "mods.ban",
    "mods.allow",
    "news.list",
    "news.save",
    "news.delete",
    "updates.list",
    "updates.save",
    "updates.delete",
    "server.lock",
    "server.shutdown",
    "server.state",
    "server.backup",
    "account.rename",
    "account.reclaim_names",
    "admin.role",
    "account.record",
    "account.note",
    "account.trade_block",
    "account.trade_unblock",
    "access.deny",
    "access.undeny",
    "access.denied",
    "player.command",
    "sanctions.list",
    "sanctions.lift",
    "admins.list",
    "admins.add",
    "admins.set",
    "admins.remove",
    "admins.second",
    "approvals.list",
    "approvals.agree",
    "approvals.refuse",
    "backups.list",
    "backups.open",
    "backups.read",
    "server.health",
    "account.about",
    "signups.numbers",
    "server.history",
    "account.timeline",
    "account.sign_ins",
    "appeals.list",
    "appeals.answer",
    "economy.watch",
    "api.requests",
    "api.request_answer",
    "api.app_verify",
    "api.openid_key",
    "invite.reward",
    "invite.reward_set",
    "schedule.list",
    "schedule.save",
    "schedule.pause",
    "schedule.delete",
    "mail.preview",
    "mail.send",
    "mail.mailings",
    "mail.stop",
    "watch.links",
    "webhook.list",
    "webhook.save",
    "webhook.secret",
    "webhook.switch",
    "webhook.test",
    "webhook.delete",
    "world.map",
    "world.map_links",
    "world.map_link",
    "world.map_end",
    "goals.list",
    "goals.save",
    "goals.delete",
    "showcase.list",
    "showcase.picture",
    "showcase.open",
    "showcase.close",
    "showcase.decide",
];

/// Methods without parameters: `params` may be absent, `null` or `{}`.
const PARAMLESS: [&str; 40] = [
    "data.files",
    "invite.reward",
    "feature.list",
    "mods.banned",
    "signups.numbers",
    "backups.list",
    "approvals.list",
    "admins.list",
    "sanctions.list",
    "status",
    "api.status",
    "auth.status",
    "invite.list",
    "club.list",
    "club.detached",
    "server.metrics",
    "server.net",
    "mob.list",
    "server.reload",
    "account.list",
    "account.pending",
    "world.list",
    "puppet.list",
    "bench.stop",
    "challenge.show",
    "challenge.stop",
    "pvp.show",
    "trade.list",
    "server.state",
    "site.pages",
    "network.show",
    "news.list",
    "updates.list",
    "server.backup",
    "admin.role",
    "schedule.list",
    "mail.mailings",
    "webhook.list",
    "world.map_links",
    "goals.list",
];

/// One admin request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params")]
pub enum Request {
    /// `status`: version, uptime, roles and connected players; returns
    /// [`ServerStatus`](crate::results::ServerStatus).
    #[serde(rename = "status")]
    Status,
    /// `server.metrics`: read trvd's measurements of its own work, without queueing any work;
    /// returns [`Metrics`](crate::results::Metrics).
    #[serde(rename = "server.metrics")]
    ServerMetrics,
    /// `server.net`: read the bytes trvd's connections moved, per player and in total, the round
    /// trips and the budget; read-only. Returns [`NetReport`](crate::results::NetReport).
    #[serde(rename = "server.net")]
    ServerNet,
    /// `telemetry.report`: read trvd's telemetry over a time window (client calls trvd left
    /// unanswered, potential issues, use counts); read-only. Returns
    /// [`TelemetryReport`](crate::results::TelemetryReport).
    #[serde(rename = "telemetry.report")]
    TelemetryReport(TelemetryReportParams),
    /// `telemetry.export`: export all telemetry of a time window as one JSON document that can
    /// be shared, with times rounded to the hour and runs numbered; read-only. Returns
    /// [`TelemetryExport`](crate::results::TelemetryExport).
    #[serde(rename = "telemetry.export")]
    TelemetryExport(TelemetryExportParams),
    /// `account.list`: every known account; returns a list of
    /// [`AccountSummary`](crate::results::AccountSummary).
    #[serde(rename = "account.list")]
    AccountList,
    /// `account.allow`: allow a Glyph account to log in, creating its local account (import state
    /// `never`) when it is new; returns [`AccountSummary`](crate::results::AccountSummary).
    #[serde(rename = "account.allow")]
    AccountAllow(AccountAllowParams),
    /// `account.deny`: take an account off the allow-list, keeping its local data; returns
    /// [`AccountSummary`](crate::results::AccountSummary).
    #[serde(rename = "account.deny")]
    AccountDeny(AccountParams),
    /// `account.pending`: logins refused because the account is unknown (kept in trvd's memory
    /// only); returns a list of [`PendingLogin`](crate::results::PendingLogin).
    #[serde(rename = "account.pending")]
    AccountPending,
    /// `account.allow_pending`: allow the account behind a pending login; returns
    /// [`AccountSummary`](crate::results::AccountSummary).
    #[serde(rename = "account.allow_pending")]
    AccountAllowPending(AllowPendingParams),
    /// `account.reset_profile`: wipe an account's profile (characters, inventory, collections
    /// with its owned classes, profile metadata, held items) after snapshotting it. Its next
    /// login then starts from the generic profile and the starter class. Requires `confirm:
    /// true`, and is refused while the account is online.
    #[serde(rename = "account.reset_profile")]
    AccountResetProfile(AccountResetProfileParams),
    /// `import.status`: an account's import state; returns
    /// [`ImportStatus`](crate::results::ImportStatus).
    #[serde(rename = "import.status")]
    ImportStatus(AccountParams),
    /// `import.arm`: relay the account's next login to the official servers and decode its
    /// profile into staging only. trvd has no relay and refuses it.
    #[serde(rename = "import.arm")]
    ImportArm(AccountParams),
    /// `import.cancel`: disarm an armed re-import or discard staged rows; returns
    /// [`ImportStatus`](crate::results::ImportStatus).
    #[serde(rename = "import.cancel")]
    ImportCancel(AccountParams),
    /// `import.apply`: merge staged rows into the account's local data (with `dry_run`, only
    /// report what would change); returns [`ApplyReport`](crate::results::ApplyReport).
    #[serde(rename = "import.apply")]
    ImportApply(ImportApplyParams),
    /// `import.skip`: mark an account that was never imported as imported, with an empty
    /// profile, so that its next login is local without the first-entrance import (requires
    /// `confirm: true`).
    #[serde(rename = "import.skip")]
    ImportSkip(ImportSkipParams),
    /// `world.list`: every world; returns a list of
    /// [`WorldSummary`](crate::results::WorldSummary).
    #[serde(rename = "world.list")]
    WorldList,
    /// `world.create`: add a world; returns [`WorldSummary`](crate::results::WorldSummary).
    #[serde(rename = "world.create")]
    WorldCreate(WorldCreateParams),
    /// `world.reset`: discard every block edit of a world (requires `confirm: true`); returns
    /// [`WorldResetReport`](crate::results::WorldResetReport).
    #[serde(rename = "world.reset")]
    WorldReset(WorldResetParams),
    /// `world.protect`: add a protected, non-editable box to a world; returns
    /// [`ProtectedArea`](crate::results::ProtectedArea).
    #[serde(rename = "world.protect")]
    WorldProtect(WorldProtectParams),
    /// `world.unprotect`: remove a protected area; returns the removed
    /// [`ProtectedArea`](crate::results::ProtectedArea).
    #[serde(rename = "world.unprotect")]
    WorldUnprotect(WorldUnprotectParams),
    /// `world.pvp`: turn PvP on or off in a world, so that every player there can damage every
    /// other; returns [`WorldPvpReport`](crate::results::WorldPvpReport).
    #[serde(rename = "world.pvp")]
    WorldPvp(WorldPvpParams),
    /// `world.protection`: turn a world's official protection on or off; off, trvd sends the
    /// world's map data opened, so that every block can be mined, and every player there gets its
    /// columns again; returns [`WorldProtectionReport`](crate::results::WorldProtectionReport).
    #[serde(rename = "world.protection")]
    WorldProtection(WorldProtectionParams),
    /// `world.areas`: a world's protected areas; returns a list of
    /// [`ProtectedArea`](crate::results::ProtectedArea).
    #[serde(rename = "world.areas")]
    WorldAreas(WorldParams),
    /// `world.assign`: send an account's next logins straight to a world, or back to the hub
    /// with no world, until trvd restarts; for tests. Returns
    /// [`WorldAssignment`](crate::results::WorldAssignment).
    #[serde(rename = "world.assign")]
    WorldAssign(WorldAssignParams),
    /// `world.tp`: move a player in a world to another world, as a world change, or within its
    /// world to a point; returns [`WorldTravel`](crate::results::WorldTravel).
    #[serde(rename = "world.tp")]
    WorldTp(WorldTpParams),
    /// `world.zone`: the zone, biome and level of an adventure world's column, its ground's
    /// height and the dungeon standing there; returns [`ZoneReport`](crate::results::ZoneReport).
    #[serde(rename = "world.zone")]
    WorldZone(WorldZoneParams),
    /// `world.dungeons`: the dungeons placed in an adventure world; returns
    /// [`DungeonList`](crate::results::DungeonList).
    #[serde(rename = "world.dungeons")]
    WorldDungeons(WorldParams),
    /// `world.dungeon_place`: place a dungeon kit in an adventure world at a column, or near its
    /// spawn; the ground is cut around it and the players there get its columns again. Returns
    /// [`DungeonPlaced`](crate::results::DungeonPlaced).
    #[serde(rename = "world.dungeon_place")]
    WorldDungeonPlace(WorldDungeonPlaceParams),
    /// `world.place_object`: place an object in a loaded world at a block cell, as the server's:
    /// a placeable item's object or the object itself, through the guard a stamp passes, audited
    /// (`world.place_objects`).
    #[serde(rename = "world.place_object")]
    WorldPlaceObject(WorldPlaceObjectParams),
    /// `world.regen`: make an adventure world's ground anew from its recipe, with another seed
    /// (requires `confirm: true`): its block edits and placed dungeons go, and the players there
    /// load it again. Returns [`WorldRegenReport`](crate::results::WorldRegenReport).
    #[serde(rename = "world.regen")]
    WorldRegen(WorldRegenParams),
    /// `puppet.add`: put a puppet, a player trvd runs itself for tests, into a world (the hub
    /// by default), playing an allowed local account that is not in a world; returns
    /// [`PuppetStatus`](crate::results::PuppetStatus). Puppets live in trvd's memory only.
    #[serde(rename = "puppet.add")]
    PuppetAdd(PuppetAddParams),
    /// `puppet.list`: every puppet, by id; returns a list of
    /// [`PuppetStatus`](crate::results::PuppetStatus).
    #[serde(rename = "puppet.list")]
    PuppetList,
    /// `puppet.status`: a puppet's state and what it received; returns
    /// [`PuppetStatus`](crate::results::PuppetStatus).
    #[serde(rename = "puppet.status")]
    PuppetStatus(PuppetParams),
    /// `puppet.act`: have a puppet do something ([`PuppetAction`]); returns its
    /// [`PuppetStatus`](crate::results::PuppetStatus).
    #[serde(rename = "puppet.act")]
    PuppetAct(PuppetActParams),
    /// `puppet.remove`: take a puppet out of its world; returns its
    /// [`PuppetStatus`](crate::results::PuppetStatus) as it was last.
    #[serde(rename = "puppet.remove")]
    PuppetRemove(PuppetParams),
    /// `bench.set`: put a crowd of players trvd runs itself into one world to see what it bears, or
    /// change how many they are; returns [`BenchStatus`](crate::bench::BenchStatus) at once, while
    /// they come or go. They play accounts of their own, wiped when the test stops.
    #[serde(rename = "bench.set")]
    BenchSet(crate::bench::BenchSetParams),
    /// `bench.show`: the test's players and what the world and trvd did over its last seconds;
    /// returns [`BenchStatus`](crate::bench::BenchStatus).
    #[serde(rename = "bench.show")]
    BenchShow(crate::bench::BenchShowParams),
    /// `bench.stop`: end the test once its players left; returns its last
    /// [`BenchStatus`](crate::bench::BenchStatus).
    #[serde(rename = "bench.stop")]
    BenchStop,
    /// `inventory.grant`: give an account's player `count` of the item `prefab`, into the
    /// container its category names and onto a stack of it first. It gives all of it or nothing.
    /// A player in a world sees it at once, and an account in no world finds it at its next
    /// login.
    #[serde(rename = "inventory.grant")]
    InventoryGrant(InventoryGrantParams),
    /// `inventory.remove`: take `count` of the item in a slot of an account's player away for
    /// good, its whole stack without `count`; returns the slot as an
    /// [`InventoryReport`](crate::results::InventoryReport).
    #[serde(rename = "inventory.remove")]
    InventoryRemove(InventoryRemoveParams),
    /// `inventory.list`: every item an account's player holds; returns an
    /// [`InventoryReport`](crate::results::InventoryReport).
    #[serde(rename = "inventory.list")]
    InventoryList(AccountParams),
    /// `gear.grant`: give an account's player one piece of the equipment `prefab`, or of a
    /// random loot piece (of `item_type` when given), as `inventory.grant` gives. Its rarity,
    /// level, stats and style are as given, and the rest is rolled by the game's rules. trvd
    /// checks what is given against those rules.
    #[serde(rename = "gear.grant")]
    GearGrant(GearGrantParams),
    /// `gear.restat`: every stored piece from Radiant up whose rolls lie below
    /// data/gear_values.yaml's rows, raised to them; a dry run unless `apply`, which is refused
    /// while a player is in a world; returns a [`GearRestatReport`](crate::results::GearRestatReport).
    #[serde(rename = "gear.restat")]
    GearRestat(GearRestatParams),
    /// `gem.grant`: give an account's player one gem, the `prefab` or the one of `element`,
    /// `size`, `ability` and `tier`, as `inventory.grant` gives. Its level and stats are as
    /// given, and the rest is rolled by the game's rules. trvd checks what is given against
    /// those rules.
    #[serde(rename = "gem.grant")]
    GemGrant(GemGrantParams),
    /// `xp.grant`: give a class of an account's player `amount` experience, its active class
    /// without `class`. Levels are gained as a kill's are. A player in a world sees it at once,
    /// as it sees a kill's experience and level up. An account in no world has it stored.
    #[serde(rename = "xp.grant")]
    XpGrant(XpGrantParams),
    /// `level.set`: set a class of an account's player (the active class when `class` is not
    /// given) to `level`, up or down, with no experience towards the next level; the player is
    /// notified and the change stored as for `xp.grant`.
    #[serde(rename = "level.set")]
    LevelSet(LevelSetParams),
    /// `subclass.set`: give a class of an account's player another class it owns as its subclass,
    /// or none. The only checks are that both are owned and the subclass is not the class itself.
    /// Nothing is paid. The change is stored, audited, and seen at once by a player in a world.
    #[serde(rename = "subclass.set")]
    SubclassSet(SubclassSetParams),
    /// `progression.show`: show an account's progression statuses (including the star chart's),
    /// and for each system the upgrades held, nodes unlocked and claims paid; returns a
    /// [`ProgressionReport`](crate::results::ProgressionReport).
    #[serde(rename = "progression.show")]
    ProgressionShow(AccountParams),
    /// `progression.set`: unlock, upgrade or clear one node of a system trvd serves (clearing
    /// also removes the upgrades held under it), creating the status with its root nodes first.
    #[serde(rename = "progression.set")]
    ProgressionSet(ProgressionSetParams),
    /// `mastery.grant`: give an account's player `amount` TRV mastery experience.
    #[serde(rename = "mastery.grant")]
    MasteryGrant(MasteryGrantParams),
    /// `mastery.set`: set the TRV mastery of an account's player to `level`, up or down, with no
    /// experience towards the next level (0 means no mastery); the player is notified and the
    /// change stored as for `xp.grant`. Returns a [`MasteryReport`](crate::results::MasteryReport).
    #[serde(rename = "mastery.set")]
    MasterySet(MasterySetParams),
    /// `account.privilege`: make an account's player staff (privilege 400, which the client needs
    /// to open a community chest) or a regular player again (100).
    #[serde(rename = "account.privilege")]
    AccountPrivilege(AccountPrivilegeParams),
    /// `account.name_style`: show the look of a player's name as it was written; returns
    /// [`NameStyleReport`](crate::results::NameStyleReport).
    #[serde(rename = "account.name_style")]
    AccountNameStyle(AccountParams),
    /// `account.name_style_check`: show how clients would draw a look, or why they would not;
    /// changes nothing. Returns [`NameStyleLook`](crate::results::NameStyleLook).
    #[serde(rename = "account.name_style_check")]
    AccountNameStyleCheck(NameStyleParams),
    /// `account.name_style_set`: give a player's name a look, or with both texts empty the plain
    /// one back; returns [`NameStyleSet`](crate::results::NameStyleSet).
    #[serde(rename = "account.name_style_set")]
    AccountNameStyleSet(NameStyleParams),
    /// `account.collections`: set an account's all-collections test switch.
    #[serde(rename = "account.collections")]
    AccountCollections(AccountCollectionsParams),
    /// `wallet.grant`: give an account `amount` credits or cubits, or take them back with an
    /// amount below 0, never past 0; kept in its wallet's ledger, audited, and shown at once to a
    /// player in a world.
    #[serde(rename = "wallet.grant")]
    WalletGrant(WalletGrantParams),
    /// `store.grant`: give an account a store product (including one no tab lists) or a named
    /// list, the way a purchase delivers it: the classes it lacks (without switching to them),
    /// the items and the credits.
    #[serde(rename = "store.grant")]
    StoreGrant(StoreGrantParams),
    /// `claims.list`: list an account's claims, each with its template key, state, whether it
    /// was seen and listed, and its times, but not its contents; returns
    /// [`ClaimsReport`](crate::results::ClaimsReport).
    #[serde(rename = "claims.list")]
    ClaimsList(AccountParams),
    /// `claims.grant`: add a claim to an account's Claims window, from a template key or an item,
    /// and notify a player in a world at once; returns
    /// [`ClaimGranted`](crate::results::ClaimGranted).
    #[serde(rename = "claims.grant")]
    ClaimsGrant(ClaimsGrantParams),
    /// `metrics.show`: show an account's non-zero counters by name; returns
    /// [`MetricsReport`](crate::results::MetricsReport).
    #[serde(rename = "metrics.show")]
    MetricsShow(AccountParams),
    /// `metrics.set`: set one of an account's counters, shown at once to a player in a world;
    /// returns [`MetricsReport`](crate::results::MetricsReport).
    #[serde(rename = "metrics.set")]
    MetricsSet(MetricsSetParams),
    /// `badges.list`: list an account's badge groups, with the tiers paid and the next goal;
    /// returns [`BadgesReport`](crate::results::BadgesReport).
    #[serde(rename = "badges.list")]
    BadgesList(AccountParams),
    /// `badges.grant`: pay out and mark one badge tier as play would. Refused when the tier is
    /// not the next one in its group. Returns [`BadgesReport`](crate::results::BadgesReport).
    #[serde(rename = "badges.grant")]
    BadgesGrant(BadgesGrantParams),
    /// `titles.list`: list the titles an account owns, where each is worn, and the account's
    /// name colours; returns [`TitlesReport`](crate::results::TitlesReport).
    #[serde(rename = "titles.list")]
    TitlesList(AccountParams),
    /// `titles.grant`: give or take a title from the world's `TitleService` (or `all` of them),
    /// or give a name colour for some days or take it away. Shown at once to a player in a
    /// world. Returns [`TitlesReport`](crate::results::TitlesReport).
    #[serde(rename = "titles.grant")]
    TitlesGrant(TitlesGrantParams),
    /// `adventures.show`: show an account's adventures, held and completed, and today's counts;
    /// returns [`AdventuresReport`](crate::results::AdventuresReport).
    #[serde(rename = "adventures.show")]
    AdventuresShow(AccountParams),
    /// `adventures.grant`: give an adventure to a player in a world as its giver would, bypassing
    /// the giver's offer but within the client's limits; returns
    /// [`AdventuresReport`](crate::results::AdventuresReport).
    #[serde(rename = "adventures.grant")]
    AdventuresGrant(AdventureParams),
    /// `adventures.complete`: complete and pay out an adventure held by a player in a world, as
    /// play would; returns [`AdventuresReport`](crate::results::AdventuresReport).
    #[serde(rename = "adventures.complete")]
    AdventuresComplete(AdventureParams),
    /// `goldenthread.show`: show an account's golden thread, with the current step and the
    /// completed ones; returns [`GoldenThreadReport`](crate::results::GoldenThreadReport).
    #[serde(rename = "goldenthread.show")]
    GoldenThreadShow(AccountParams),
    /// `goldenthread.set`: complete an account's golden thread up to a step and make the next
    /// step current, or complete all of it when the step is the last; returns
    /// [`GoldenThreadReport`](crate::results::GoldenThreadReport).
    #[serde(rename = "goldenthread.set")]
    GoldenThreadSet(GoldenThreadParams),
    /// `goldenthread.reset`: restart an account's golden thread from its first step, as a new
    /// account begins it; returns [`GoldenThreadReport`](crate::results::GoldenThreadReport).
    #[serde(rename = "goldenthread.reset")]
    GoldenThreadReset(AccountParams),
    /// `boards.show`: show a leaderboard's rows for the current period or the previous one;
    /// returns [`BoardReport`](crate::results::BoardReport).
    #[serde(rename = "boards.show")]
    BoardsShow(BoardsShowParams),
    /// `boards.clear`: remove a leaderboard's scores for the current period, for every account
    /// or for one; returns a [`BoardReport`](crate::results::BoardReport) of what is left.
    #[serde(rename = "boards.clear")]
    BoardsClear(BoardsClearParams),
    /// `daily.set`: change an account's Star Bar for today by setting its stars or fills or
    /// restarting the day, shown at once to a player in a world. With nothing to set it only
    /// shows the bar. Returns [`DailyReport`](crate::results::DailyReport).
    #[serde(rename = "daily.set")]
    DailySet(DailySetParams),
    /// `tome.set`: change an account's tome bars for this week by setting their charges or
    /// waking sleeping tomes, shown at once to a player in a world. With nothing to set it only
    /// shows the bars. Returns [`TomeReport`](crate::results::TomeReport).
    #[serde(rename = "tome.set")]
    TomeSet(TomeSetParams),
    /// `rested.set`: set the minutes in an account's rested pool, shown at once to a player in a
    /// world. With nothing to set it only shows the pool. Returns
    /// [`RestedReport`](crate::results::RestedReport).
    #[serde(rename = "rested.set")]
    RestedSet(RestedSetParams),
    /// `challenge.show`: show the hourly challenge runs in progress, the next scheduled start
    /// and the rotation; returns [`ChallengeReport`](crate::results::ChallengeReport).
    #[serde(rename = "challenge.show")]
    ChallengeShow,
    /// `challenge.start`: start a challenge from the rotation now, for its minutes, in every hub
    /// and adventure world, including worlds created later.
    #[serde(rename = "challenge.start")]
    ChallengeStart(ChallengeStartParams),
    /// `challenge.stop`: end the current run in every world. A scheduled run stays off until its
    /// scheduled end. Returns [`ChallengeReport`](crate::results::ChallengeReport).
    #[serde(rename = "challenge.stop")]
    ChallengeStop,
    /// `pvp.open`: open a PvP match of a mode (`pvp.modes` in data/minigames.yaml) in a dedicated
    /// world on a PvP map from the dungeon archive.
    #[serde(rename = "pvp.open")]
    PvpOpen(PvpOpenParams),
    /// `pvp.show`: list the current PvP matches; returns a list of
    /// [`PvpReport`](crate::results::PvpReport).
    #[serde(rename = "pvp.show")]
    PvpShow,
    /// `collection.grant`: give an account collectables as earned ones, either one by key or
    /// every collectable of a kind.
    #[serde(rename = "collection.grant")]
    CollectionGrant(CollectionParams),
    /// `collection.remove`: take collectables away from an account, named as for
    /// `collection.grant`. Removing one that is on the account's bar leaves that bar slot empty.
    /// Returns a [`CollectionReport`](crate::results::CollectionReport).
    #[serde(rename = "collection.remove")]
    CollectionRemove(CollectionParams),
    /// `collection.list`: show an account's all-collections switch and, for each kind or for one
    /// kind, how many collectables it owns and which ones it has earned, with the game's
    /// defaults marked.
    #[serde(rename = "collection.list")]
    CollectionList(CollectionListParams),
    /// `item.search`: find the items whose display name or prefab contains every word of
    /// `query`, ignoring case, with exact matches first and at most `limit` results; returns
    /// [`ItemMatches`](crate::results::ItemMatches).
    #[serde(rename = "item.search")]
    ItemSearch(ItemSearchParams),
    /// `name.search`: the names a setting method takes, of one kind, whose name or text holds
    /// every word of `query`, ignoring case, those that start with it first; returns
    /// [`NameMatches`](crate::results::NameMatches).
    #[serde(rename = "name.search")]
    NameSearch(NameSearchParams),
    /// `audit.tail`: the last `n` audit rows, oldest first; returns a list of
    /// [`AuditEntry`](crate::results::AuditEntry).
    #[serde(rename = "audit.tail")]
    AuditTail(AuditTailParams),
    /// `mob.list`: the mobs `mob.spawn` and `!spawn` know, by name; returns
    /// [`MobList`](crate::results::MobList).
    #[serde(rename = "mob.list")]
    MobList,
    /// `mob.spawn`: spawn `count` mobs of type `mob` next to an account's player in its world,
    /// as `!spawn <mob> <count>` would; returns
    /// [`MobSpawnReport`](crate::results::MobSpawnReport).
    #[serde(rename = "mob.spawn")]
    MobSpawn(MobSpawnParams),
    /// `mob.titan`: spawn the Titan of a Shadow Tower floor next to an account's player in its
    /// world, as `!titan <floor> <difficulty>` would; returns
    /// [`MobSpawnReport`](crate::results::MobSpawnReport).
    #[serde(rename = "mob.titan")]
    MobTitan(MobTitanParams),
    /// `mob.despawn`: remove every spawned mob from the world an account's player is in, as
    /// `!despawn` would; returns [`MobDespawnReport`](crate::results::MobDespawnReport).
    #[serde(rename = "mob.despawn")]
    MobDespawn(AccountParams),
    /// `mob.kill`: kill the live mobs near an account's player, or only a dungeon's bosses, each
    /// as if by a hit from the player, so the kills count as the player's; returns
    /// [`MobKillReport`](crate::results::MobKillReport).
    #[serde(rename = "mob.kill")]
    MobKill(MobKillParams),
    /// `tower.run`: take an account's player into a Shadow Tower run with one room of a kit and
    /// then the floor's Pinnacle, drawn from a seed as the dungeon sweep does; returns
    /// [`TowerRunReport`](crate::results::TowerRunReport) with each room's plan and checks.
    #[serde(rename = "tower.run")]
    TowerRun(TowerRunParams),
    /// `player.where`: report the world and position of an account's player, as `!where` shows
    /// them; returns [`PlayerWhereabouts`](crate::results::PlayerWhereabouts).
    #[serde(rename = "player.where")]
    PlayerWhere(AccountParams),
    /// `cornerstone.import`: trvd reads the text of a `trv-cornerstone/1` file and saves it as a new revision of an account's cornerstone slot, which is
    /// built the next time the slot is claimed.
    #[serde(rename = "cornerstone.import")]
    CornerstoneImport(CornerstoneImportParams),
    /// `cornerstone.pocket`: an account's other cornerstone slots stand in pockets of the world its
    /// cornerstone stands in, or are taken up, and a player is taken into one or out again; returns
    /// a [`crate::results::CornerstonePockets`].
    #[serde(rename = "cornerstone.pocket")]
    CornerstonePocket(CornerstonePocketParams),
    /// `garden.list`: count the plants of each kind and state in an account's garden, taken from
    /// the placed cornerstone or else from the selected slot; returns
    /// [`GardenReport`](crate::results::GardenReport).
    #[serde(rename = "garden.list")]
    GardenList(AccountParams),
    /// `garden.age`: move every timestamp of an account's placed garden back, so that it grows
    /// at once; returns [`GardenAged`](crate::results::GardenAged).
    #[serde(rename = "garden.age")]
    GardenAge(GardenAgeParams),
    /// `crafting.skill`: set an account's skill in one profession; returns
    /// [`SkillSet`](crate::results::SkillSet).
    #[serde(rename = "crafting.skill")]
    CraftingSkill(CraftingSkillParams),
    /// `trade.list`: list each trading post in use in a served world, with its listed players and
    /// its trades; returns a list of [`TradePostReport`](crate::results::TradePostReport).
    #[serde(rename = "trade.list")]
    TradeList,
    /// `market.list`: list the Marketplace listings, for one seller, in one state, or all,
    /// ordered by seller and then slot; returns a list of
    /// [`ListingReport`](crate::results::ListingReport).
    #[serde(rename = "market.list")]
    MarketList(MarketListParams),
    /// `market.cancel`: revoke an open listing, so that the seller can claim the stack and the
    /// fee back. Refused for a listing that is sold or already revoked. Returns a
    /// [`ListingCancelled`](crate::results::ListingCancelled).
    #[serde(rename = "market.cancel")]
    MarketCancel(MarketCancelParams),
    /// `server.reload`: read trvd.yaml again and apply the keys that may change live, read the
    /// data files of `world.data_dir` again for worlds created from now on, and accept a patched
    /// client build; returns [`ReloadReport`](crate::operations::ReloadReport).
    #[serde(rename = "server.reload")]
    ServerReload,
    /// `account.snapshots`: list the copies of an account's profile that the store took before
    /// an import, a reset or a restore; returns a list of
    /// [`SnapshotInfo`](crate::operations::SnapshotInfo).
    #[serde(rename = "account.snapshots")]
    AccountSnapshots(AccountParams),
    /// `account.restore`: restore an account's profile from a snapshot (requires `confirm:
    /// true`; refused while the account is online); returns
    /// [`RestoreResult`](crate::operations::RestoreResult).
    #[serde(rename = "account.restore")]
    AccountRestore(crate::operations::RestoreParams),
    /// `account.export`: export everything the store holds about an account as JSON, except its
    /// login secrets.
    #[serde(rename = "account.export")]
    AccountExport(AccountParams),
    /// `account.delete`: erase an account on request (requires `confirm: true`; refused while it
    /// is online).
    #[serde(rename = "account.delete")]
    AccountDelete(crate::operations::DeleteParams),
    /// `economy.flow`: list an account's most recent item and currency movements; returns
    /// [`EconomyFlow`](crate::operations::EconomyFlow).
    #[serde(rename = "economy.flow")]
    EconomyFlow(crate::operations::FlowParams),
    /// `trade.history`: list the most recent finished trades, for one account or all; returns a
    /// list of [`TradeHistoryRow`](crate::operations::TradeHistoryRow).
    #[serde(rename = "trade.history")]
    TradeHistory(crate::operations::TradeHistoryParams),
    /// `claims.grant_all`: give every allowed account an ad-hoc claim of several stacks, which
    /// expires after some days; returns [`GrantedAll`](crate::operations::GrantedAll).
    #[serde(rename = "claims.grant_all")]
    ClaimsGrantAll(crate::operations::GrantAllParams),
    /// `club.list`: list every live club; returns a list of
    /// [`ClubSummary`](crate::results::ClubSummary).
    #[serde(rename = "club.list")]
    ClubList,
    /// `club.show`: show a club's members by account and rank, and the permissions of each rank;
    /// returns a [`ClubReport`](crate::results::ClubReport).
    #[serde(rename = "club.show")]
    ClubShow(ClubParams),
    /// `club.chests`: every item in a club's club chest and officer chest; returns
    /// [`ClubChests`](crate::results::ClubChests).
    #[serde(rename = "club.chests")]
    ClubChests(ClubParams),
    /// `club.chest_remove`: take `count` of the item in a slot of a club's chest away for good,
    /// its whole stack without `count`. The club's log says so without a name. Returns what was
    /// taken as a [`ClubChestSlot`](crate::results::ClubChestSlot).
    #[serde(rename = "club.chest_remove")]
    ClubChestRemove(ClubChestRemoveParams),
    /// `club.disband`: disband a club as its Master would, notifying its members and keeping its
    /// rows and world in the store; returns the club's last
    /// [`ClubSummary`](crate::results::ClubSummary).
    #[serde(rename = "club.disband")]
    ClubDisband(ClubParams),
    /// `club.detached`: list every disbanded club the store keeps, with its world and the
    /// contents of its storage; returns a list of [`DetachedClub`](crate::results::DetachedClub).
    #[serde(rename = "club.detached")]
    ClubDetached,
    /// `club.restore`: bring a disbanded club back under a Master, with its world, chests and
    /// name as they were. Refused while a live club has the name. Returns the club's new
    /// [`ClubSummary`](crate::results::ClubSummary).
    #[serde(rename = "club.restore")]
    ClubRestore(ClubRestoreParams),
    /// `club.purge`: permanently delete a disbanded club and its world. Refused while the club's
    /// chests or any chest in its world hold an item, or while its world is loaded. Returns
    /// [`PurgedClub`](crate::results::PurgedClub).
    #[serde(rename = "club.purge")]
    ClubPurge(ClubIdParams),
    /// `club.import`: put a recorded club world, a folder of `club-worlds` beside the database, in
    /// place of a club's. Refused while the world is open, while a fixture of the club stands in it,
    /// and, without `replace`, when it holds a change or an object of its players. Returns
    /// [`ClubImported`](crate::results::ClubImported).
    #[serde(rename = "club.import")]
    ClubImport(ClubImportParams),
    /// `auth.ticket`: have trvd sign a ticket for an account, like the login endpoint issues but
    /// not bound to an address, for tests and the real client's `-T` file. Libre mode only.
    /// Returns [`IssuedTicket`](crate::results::IssuedTicket).
    #[serde(rename = "auth.ticket")]
    AuthTicket(AccountParams),
    /// `auth.revoke`: revoke every live ticket of an account and end its session, so that it has
    /// to log in again with its password; returns
    /// [`RevokedTickets`](crate::results::RevokedTickets).
    #[serde(rename = "auth.revoke")]
    AuthRevoke(AccountParams),
    /// `auth.status`: show the auth mode, the sign-up rules in force and where they come from,
    /// the key exchange, and counts of logins, waiting sign-ups and live tickets; returns
    /// [`AuthStatus`](crate::results::AuthStatus).
    #[serde(rename = "auth.status")]
    AuthStatus,
    /// `auth.signup`: switch sign-up between open and invite-only, and approval and the web page
    /// on or off. The setting is persisted and overrides `auth.signup`, `auth.approval` and
    /// `auth.web_signup` in trvd.yaml. Open sign-up is on the web page alone, so it needs a proven
    /// mail server (`mail.confirm`) and turns the page on. Returns
    /// [`AuthStatus`](crate::results::AuthStatus).
    #[serde(rename = "auth.signup")]
    AuthSignup(AuthSignupParams),
    /// `mail.set`: set the mail server that sends the web page's codes, or clear it when `host`
    /// is absent. It sends none before `mail.confirm`. Returns
    /// [`AuthStatus`](crate::results::AuthStatus).
    #[serde(rename = "mail.set")]
    MailSet(MailSetParams),
    /// `mail.test`: send a code to an address through that server; returns
    /// [`AuthStatus`](crate::results::AuthStatus).
    #[serde(rename = "mail.test")]
    MailTest(MailTestParams),
    /// `mail.confirm`: the code `mail.test` sent, which proves the server; returns
    /// [`AuthStatus`](crate::results::AuthStatus).
    #[serde(rename = "mail.confirm")]
    MailConfirm(MailConfirmParams),
    /// `captcha.set`: set the Cloudflare Turnstile keys of the web page's human check, once
    /// Cloudflare knows the secret one, or clear them when both are absent; returns
    /// [`AuthStatus`](crate::results::AuthStatus).
    #[serde(rename = "captcha.set")]
    CaptchaSet(CaptchaSetParams),
    /// `account.email`: the email address an account proved on the web page; returns
    /// [`AccountEmail`](crate::results::AccountEmail).
    #[serde(rename = "account.email")]
    AccountEmail(AccountParams),
    /// `auth.two_factor`: let accounts ask for a second code when they sign in, or stop asking;
    /// what they set is kept. Returns [`AuthStatus`](crate::results::AuthStatus).
    #[serde(rename = "auth.two_factor")]
    AuthTwoFactor(TwoFactorParams),
    /// `account.two_factor_off`: take an account's second step away, for a player who lost it;
    /// returns [`AccountEmail`](crate::results::AccountEmail).
    #[serde(rename = "account.two_factor_off")]
    AccountTwoFactorOff(AccountParams),
    /// `feature.list`: every feature, whether it is on and what it needs; returns
    /// [`FeatureList`](crate::FeatureList).
    #[serde(rename = "feature.list")]
    FeatureList,
    /// `feature.set`: switch features on or off, kept over trvd.yaml's `features`; returns
    /// [`FeatureList`](crate::FeatureList).
    #[serde(rename = "feature.set")]
    FeatureSet(crate::FeatureSetParams),
    /// `api.status`: whether the HTTP API answers, its scopes and the registered apps; returns
    /// [`ApiStatus`](crate::ApiStatus).
    #[serde(rename = "api.status")]
    ApiStatus,
    /// `api.set`: switch the HTTP API on or off. The switch is kept over trvd.yaml's `api.enabled`.
    /// Returns [`ApiStatus`](crate::ApiStatus).
    #[serde(rename = "api.set")]
    ApiSet(ApiSetParams),
    /// `api.app_add`: register an app that may ask players for their data. Its secret is shown only
    /// this once. Returns [`ApiAppIssued`](crate::ApiAppIssued).
    #[serde(rename = "api.app_add")]
    ApiAppAdd(ApiAppAddParams),
    /// `api.app_edit`: change what an app is called, is for, goes back to and may ask for; returns
    /// [`ApiApp`](crate::ApiApp).
    #[serde(rename = "api.app_edit")]
    ApiAppEdit(ApiAppEditParams),
    /// `api.app_switch`: switch an app on or off; off, its tokens end and it can ask nobody. Returns
    /// [`ApiApp`](crate::ApiApp).
    #[serde(rename = "api.app_switch")]
    ApiAppSwitch(ApiAppSwitchParams),
    /// `api.app_limit`: give an app a limit of its own; returns [`ApiApp`](crate::ApiApp).
    #[serde(rename = "api.app_limit")]
    ApiAppLimit(ApiAppLimitParams),
    /// `api.app_secret`: give an app another secret, which ends the one before and its tokens;
    /// returns [`ApiAppIssued`](crate::ApiAppIssued).
    #[serde(rename = "api.app_secret")]
    ApiAppSecret(ApiAppSecretParams),
    /// `api.app_remove`: remove an app with all that players allowed it; returns
    /// [`ApiApp`](crate::ApiApp).
    #[serde(rename = "api.app_remove")]
    ApiAppRemove(ApiAppParams),
    /// `api.app_usage`: what an app asked day by day; returns [`ApiAppUsage`](crate::ApiAppUsage).
    #[serde(rename = "api.app_usage")]
    ApiAppUsage(ApiAppUsageParams),
    /// `auth.sessions`: list the live tickets, for one account or all, newest first; returns a
    /// list of [`TicketInfo`](crate::results::TicketInfo).
    #[serde(rename = "auth.sessions")]
    AuthSessions(AuthSessionsParams),
    /// `invite.create`: create an invite code for `uses` sign-ups that expires after `days`
    /// (never when absent). The code is shown only this once. Returns
    /// [`CodeIssued`](crate::results::CodeIssued).
    #[serde(rename = "invite.create")]
    InviteCreate(InviteCreateParams),
    /// `invite.list`: list every invite and setup code, newest first, without the codes; returns a
    /// list of [`CodeInfo`](crate::results::CodeInfo).
    #[serde(rename = "invite.list")]
    InviteList,
    /// `invite.reward`: what players get for friends who came by their invite link; returns
    /// [`InviteRewardStatus`](crate::invites::InviteRewardStatus).
    #[serde(rename = "invite.reward")]
    InviteReward,
    /// `invite.reward_set`: set that reward, or none; returns
    /// [`InviteRewardStatus`](crate::invites::InviteRewardStatus).
    #[serde(rename = "invite.reward_set")]
    InviteRewardSet(crate::invites::InviteRewardSetParams),
    /// `invite.revoke`: revoke an invite or setup code so it stops working; returns
    /// [`CodeInfo`](crate::results::CodeInfo).
    #[serde(rename = "invite.revoke")]
    InviteRevoke(InviteRevokeParams),
    /// `redeem.create`: create a redeem code that up to `uses` accounts may each redeem once with
    /// `/redeem`, for a claim from a template or of items.
    #[serde(rename = "redeem.create")]
    RedeemCreate(crate::operations::RedeemCreateParams),
    /// `account.setup_code`: create a single-use code that sets an existing account's login name
    /// and password on the sign-up page (the first one for a Glyph-era account, or a new one
    /// after a forgotten password).
    #[serde(rename = "account.setup_code")]
    AccountSetupCode(SetupCodeParams),
    /// `account.ban`: stop the account from logging in until the ban ends (after `minutes`, or
    /// never when absent).
    #[serde(rename = "account.ban")]
    AccountBan(BanParams),
    /// `account.unban`: lift every active ban on the account; returns
    /// [`Lifted`](crate::results::Lifted).
    #[serde(rename = "account.unban")]
    AccountUnban(AccountParams),
    /// `account.mute`: let the account read chat but not speak, in every kind of chat or in one,
    /// until the mute ends (after `minutes`, or never when absent); returns
    /// [`Sanctioned`](crate::results::Sanctioned).
    #[serde(rename = "account.mute")]
    AccountMute(MuteParams),
    /// `account.unmute`: lift every active mute on the account; returns
    /// [`Lifted`](crate::results::Lifted).
    #[serde(rename = "account.unmute")]
    AccountUnmute(AccountParams),
    /// `account.sanctions`: list an account's bans, mutes and kicks, newest first, and the spam
    /// reports against it; returns [`AccountSanctions`](crate::results::AccountSanctions).
    #[serde(rename = "account.sanctions")]
    AccountSanctions(AccountParams),
    /// `session.kick`: send an online player a message, then log it off or send it to the hub.
    /// The player may come back at once. Returns [`Kicked`](crate::results::Kicked).
    #[serde(rename = "session.kick")]
    SessionKick(KickParams),
    /// `reports.list`: list the spam reports players filed, open ones or all, newest first;
    /// returns a list of [`ReportInfo`](crate::results::ReportInfo).
    #[serde(rename = "reports.list")]
    ReportsList(ReportsListParams),
    /// `reports.resolve`: close an open spam report with an outcome; returns
    /// [`ReportInfo`](crate::results::ReportInfo).
    #[serde(rename = "reports.resolve")]
    ReportsResolve(ReportResolveParams),
    /// `bugs.list`: list the bug reports that players sent from the launcher, open ones or all,
    /// newest first, each by its first words; returns a list of
    /// [`BugReport`](crate::results::BugReport).
    #[serde(rename = "bugs.list")]
    BugsList(BugsListParams),
    /// `bugs.show`: show a bug report with its log and details; returns
    /// [`BugReport`](crate::results::BugReport).
    #[serde(rename = "bugs.show")]
    BugsShow(BugParams),
    /// `bugs.set`: say how a bug report stands, which its player sees in the launcher; returns
    /// [`BugReport`](crate::results::BugReport).
    #[serde(rename = "bugs.set")]
    BugsSet(BugSetParams),
    /// `bugs.delete`: delete a bug report; returns the open ones as `bugs.list` does.
    #[serde(rename = "bugs.delete")]
    BugsDelete(BugParams),
    /// `watch.list`: list the accounts whose player's client did what a fair one does not, or
    /// that share an address with a banned account, the strongest signals first; returns
    /// [`WatchList`](crate::results::WatchList).
    #[serde(rename = "watch.list")]
    WatchList(WatchListParams),
    /// `watch.show`: show every signal of an account, newest first; returns
    /// [`WatchShow`](crate::results::WatchShow).
    #[serde(rename = "watch.show")]
    WatchShow(WatchShowParams),
    /// `watch.gains`: list the largest gains of an item from play, beside what the other
    /// accounts gained of it; returns a list of [`WatchGain`](crate::results::WatchGain).
    #[serde(rename = "watch.gains")]
    WatchGains(WatchGainsParams),
    /// `watch.review`: say what an account's signals so far were, which takes it off
    /// `watch.list` until a new one; returns [`WatchReview`](crate::results::WatchReview).
    #[serde(rename = "watch.review")]
    WatchReview(WatchReviewParams),
    /// `server.say`: post a line in every player's chat, or in one world's chat; returns
    /// [`Announced`](crate::results::Announced).
    #[serde(rename = "server.say")]
    ServerSay(ServerSayParams),
    /// `server.motd`: set the line every player sees at login, or clear it when `text` is
    /// absent; returns [`ServerState`](crate::results::ServerState).
    #[serde(rename = "server.motd")]
    ServerMotd(MotdParams),
    /// `server.welcome`: set the texts of the game's Welcome screen, or go back to the usual ones
    /// when all are absent; returns [`ServerState`](crate::results::ServerState).
    #[serde(rename = "server.welcome")]
    ServerWelcome(WelcomeParams),
    /// `server.notice`: set the notice on the account site's sign-in and sign-up pages, or clear
    /// it when `text` is absent; returns [`ServerState`](crate::results::ServerState).
    #[serde(rename = "server.notice")]
    ServerNotice(NoticeParams),
    /// `site.pages`: the texts of the account site's rules, privacy and terms pages; returns
    /// [`SitePages`](crate::results::SitePages).
    #[serde(rename = "site.pages")]
    SitePages,
    /// `site.page_set`: set the text of one of them, or clear it when `text` is absent; returns
    /// [`SitePages`](crate::results::SitePages).
    #[serde(rename = "site.page_set")]
    SitePageSet(SitePageParams),
    /// `site.theme`: set the theme of the account site and the launcher, or let it follow the
    /// running event and the season when `theme` is absent; returns
    /// [`ServerState`](crate::results::ServerState).
    #[serde(rename = "site.theme")]
    SiteTheme(SiteThemeParams),
    /// `site.discord_app`: set the Discord application under whose name players may show that they
    /// play here, or clear it; returns [`ServerState`](crate::results::ServerState).
    #[serde(rename = "site.discord_app")]
    SiteDiscordApp(DiscordAppParams),
    /// `site.next_build`: name the build that players may download ahead, or clear it; returns
    /// [`ServerState`](crate::results::ServerState).
    #[serde(rename = "site.next_build")]
    SiteNextBuild(NextBuildParams),
    /// `site.chat_links`: set the sites whose addresses players may write in chat, or the usual ones again; returns
    /// [`ServerState`](crate::results::ServerState).
    #[serde(rename = "site.chat_links")]
    SiteChatLinks(ChatLinksParams),
    /// `site.launcher_colours`: set the two colours that the launcher takes for this server, or clear
    /// them; returns [`ServerState`](crate::results::ServerState).
    #[serde(rename = "site.launcher_colours")]
    SiteLauncherColours(LauncherColoursParams),
    /// `network.show`: how the server is shown on the Network's list; returns
    /// [`NetworkState`](crate::network::NetworkState).
    #[serde(rename = "network.show")]
    NetworkShow,
    /// `network.set`: change that; returns [`NetworkState`](crate::network::NetworkState).
    #[serde(rename = "network.set")]
    NetworkSet(crate::network::NetworkCard),
    /// `data.files`: the server's data files; returns
    /// [`DataFiles`](crate::data_files::DataFiles).
    #[serde(rename = "data.files")]
    DataFiles,
    /// `data.show`: one of them with its text; returns [`DataFile`](crate::data_files::DataFile).
    #[serde(rename = "data.show")]
    DataShow(crate::data_files::DataShowParams),
    /// `data.check`: whether trvd could run with a text, which it does not keep; returns
    /// [`DataChecked`](crate::data_files::DataChecked).
    #[serde(rename = "data.check")]
    DataCheck(crate::data_files::DataCheckParams),
    /// `data.save`: give a file another text and run with it; returns
    /// [`ReloadReport`](crate::operations::ReloadReport).
    #[serde(rename = "data.save")]
    DataSave(crate::data_files::DataSaveParams),
    /// `data.restore`: give a file its built-in text or its last one again; returns
    /// [`ReloadReport`](crate::operations::ReloadReport).
    #[serde(rename = "data.restore")]
    DataRestore(crate::data_files::DataRestoreParams),
    /// `mods.banned`: the mods that the launcher keeps out of the game; returns
    /// [`BannedMods`](crate::results::BannedMods).
    #[serde(rename = "mods.banned")]
    ModsBanned,
    /// `mods.ban`: ban a mod, or a file inside any mod; returns
    /// [`BannedMods`](crate::results::BannedMods).
    #[serde(rename = "mods.ban")]
    ModsBan(ModBanParams),
    /// `mods.allow`: take a ban off the list; returns [`BannedMods`](crate::results::BannedMods).
    #[serde(rename = "mods.allow")]
    ModsAllow(ModAllowParams),
    /// `news.list`: the news and patch notes on the website; returns
    /// [`NewsPosts`](crate::results::NewsPosts).
    #[serde(rename = "news.list")]
    NewsList,
    /// `news.save`: post news or patch notes, or change a post; returns
    /// [`NewsPosts`](crate::results::NewsPosts).
    #[serde(rename = "news.save")]
    NewsSave(NewsSaveParams),
    /// `news.delete`: delete a post; returns [`NewsPosts`](crate::results::NewsPosts).
    #[serde(rename = "news.delete")]
    NewsDelete(NewsDeleteParams),
    /// `updates.list`: the update log that launchers show; returns
    /// [`UpdateLog`](crate::updates::UpdateLog).
    #[serde(rename = "updates.list")]
    UpdatesList,
    /// `updates.save`: add updates to it, or replace those of the same part and version; returns
    /// [`UpdateLog`](crate::updates::UpdateLog).
    #[serde(rename = "updates.save")]
    UpdatesSave(crate::updates::UpdatesSaveParams),
    /// `updates.delete`: take an update out of it; returns
    /// [`UpdateLog`](crate::updates::UpdateLog).
    #[serde(rename = "updates.delete")]
    UpdatesDelete(crate::updates::UpdatesDeleteParams),
    /// `server.banner`: set the picture that the launcher shows and the page it opens, or clear
    /// both when `picture` is absent; returns [`ServerState`](crate::results::ServerState).
    #[serde(rename = "server.banner")]
    ServerBanner(BannerParams),
    /// `server.lock`: restrict logins to staff and chat admins (on) or open them again (off).
    /// The setting survives a restart. Returns [`ServerState`](crate::results::ServerState).
    #[serde(rename = "server.lock")]
    ServerLock(LockParams),
    /// `server.shutdown`: run the official countdown in chat, lock logins in its last minute,
    /// then stop trvd (with `restart`, trvd exits so that its service starts it again). It can
    /// also cancel a countdown. Returns [`ServerState`](crate::results::ServerState).
    #[serde(rename = "server.shutdown")]
    ServerShutdown(ShutdownParams),
    /// `server.state`: show the lock, the message of the day, any countdown and the open spam
    /// reports; returns [`ServerState`](crate::results::ServerState).
    #[serde(rename = "server.state")]
    ServerState,
    /// `server.backup`: write and check a copy of the database while trvd runs, and remove the
    /// oldest copies beyond `store.backup_keep`; returns
    /// [`BackupReport`](crate::results::BackupReport).
    #[serde(rename = "server.backup")]
    ServerBackup,
    /// `account.rename`: set the account's in-game name to `name` under the game's name rules,
    /// or with `next_login` free the name so the player chooses a new one at the next login.
    #[serde(rename = "account.rename")]
    AccountRename(RenameParams),
    /// `account.reclaim_names`: list the names of accounts that have not logged in for `days`,
    /// and with `apply` free those names so the players choose again; returns
    /// [`Reclaimed`](crate::results::Reclaimed).
    #[serde(rename = "account.reclaim_names")]
    AccountReclaimNames(ReclaimParams),
    /// `admin.role`: report what this connection may do, answered by the endpoint itself; returns
    /// [`RoleInfo`](crate::results::RoleInfo).
    #[serde(rename = "admin.role")]
    AdminRole,
    /// `account.record`: show what moderation knows about an account. That is its last login,
    /// the world its player is in, its sanctions, the spam reports against it and the notes on
    /// it. It also lists the accounts that logged in from one of its addresses. Returns
    /// [`AccountRecord`](crate::results::AccountRecord).
    #[serde(rename = "account.record")]
    AccountRecord(AccountParams),
    /// `account.note`: add a note to an account's record; returns
    /// [`NoteInfo`](crate::results::NoteInfo).
    #[serde(rename = "account.note")]
    AccountNote(NoteParams),
    /// `account.trade_block`: stop the account from trading at a trading post or in the
    /// Marketplace until the block ends (after `minutes`, or never when absent).
    #[serde(rename = "account.trade_block")]
    AccountTradeBlock(BanParams),
    /// `account.trade_unblock`: lift every active trade block on the account; returns
    /// [`Lifted`](crate::results::Lifted).
    #[serde(rename = "account.trade_unblock")]
    AccountTradeUnblock(AccountParams),
    /// `access.deny`: refuse connections from an address or network (or from every recorded
    /// address an account logged in from) until the ban ends, and log off players online from
    /// there; returns [`Denied`](crate::results::Denied).
    #[serde(rename = "access.deny")]
    AccessDeny(DenyParams),
    /// `access.undeny`: lift an address ban; returns
    /// [`AddressBanInfo`](crate::results::AddressBanInfo).
    #[serde(rename = "access.undeny")]
    AccessUndeny(UndenyParams),
    /// `access.denied`: list the active address bans, or all of them, oldest first; returns a
    /// list of [`AddressBanInfo`](crate::results::AddressBanInfo).
    #[serde(rename = "access.denied")]
    AccessDenied(DeniedListParams),
    /// `player.command`: run a chat command (`!stamp`, `!drop`, `!pickup` ...) as an online
    /// account's player, as if the player typed the `!` line; returns
    /// [`CommandReply`](crate::results::CommandReply).
    #[serde(rename = "player.command")]
    PlayerCommand(PlayerCommandParams),
    /// `server.history`: players, sign-ups, money and load over time; returns
    /// [`ServerHistory`](crate::history::ServerHistory).
    #[serde(rename = "server.history")]
    ServerHistory(crate::history::HistoryParams),
    /// `account.timeline`: what happened to an account, by time: sanctions, notes, reports, audit rows, trades and
    /// events; returns [`Timeline`](crate::timeline::Timeline).
    #[serde(rename = "account.timeline")]
    AccountTimeline(crate::timeline::TimelineParams),
    /// `account.sign_ins`: where and how the player of an account signed in, and what it changed of its security, by time;
    /// returns [`Timeline`](crate::timeline::Timeline).
    #[serde(rename = "account.sign_ins")]
    AccountSignIns(crate::timeline::SignInsParams),
    /// `appeals.list`: what banned players wrote about their bans; returns a list of
    /// [`AppealInfo`](crate::appeals::AppealInfo).
    #[serde(rename = "appeals.list")]
    AppealsList(crate::appeals::AppealsListParams),
    /// `appeals.answer`: reply to an appeal, which its player reads on the account page and by mail, and lift the ban or keep it;
    /// returns [`AppealAnswered`](crate::appeals::AppealAnswered).
    #[serde(rename = "appeals.answer")]
    AppealsAnswer(crate::appeals::AppealAnswerParams),
    /// `economy.watch`: where credits, cubits and flux came from and went over the last days, and the days on which
    /// a source moved far more than usual; returns [`MoneyWatch`](crate::money::MoneyWatch).
    #[serde(rename = "economy.watch")]
    EconomyWatch(crate::money::MoneyWatchParams),
    /// `api.requests`: the apps players asked for; returns a list of
    /// [`AppRequestInfo`](crate::app_requests::AppRequestInfo).
    #[serde(rename = "api.requests")]
    ApiRequests(crate::app_requests::ApiRequestsParams),
    /// `api.request_answer`: register the app a player asked for, or refuse it; returns
    /// [`AppRequestInfo`](crate::app_requests::AppRequestInfo).
    #[serde(rename = "api.request_answer")]
    ApiRequestAnswer(crate::app_requests::ApiRequestAnswerParams),
    /// `api.app_verify`: mark an app as one whose maker the admins know, or not; returns
    /// [`ApiApp`](crate::ApiApp).
    #[serde(rename = "api.app_verify")]
    ApiAppVerify(crate::app_requests::ApiAppVerifyParams),
    /// `api.openid_key`: make another key that signs players in on other websites; returns
    /// [`ApiOpenIdKey`](crate::ApiOpenIdKey).
    #[serde(rename = "api.openid_key")]
    ApiOpenIdKey(ApiOpenIdKeyParams),
    /// `schedule.list`: what is planned for later, and the last runs; returns
    /// [`Schedule`](crate::schedule::Schedule).
    #[serde(rename = "schedule.list")]
    ScheduleList,
    /// `schedule.save`: plan another method for later, once or again and again, with the rights of who
    /// saves it; returns [`Schedule`](crate::schedule::Schedule).
    #[serde(rename = "schedule.save")]
    ScheduleSave(crate::schedule::ScheduleSaveParams),
    /// `schedule.pause`: let a planned task rest, or go on with its next time; returns
    /// [`Schedule`](crate::schedule::Schedule).
    #[serde(rename = "schedule.pause")]
    SchedulePause(crate::schedule::SchedulePauseParams),
    /// `schedule.delete`: forget a planned task; returns [`Schedule`](crate::schedule::Schedule).
    #[serde(rename = "schedule.delete")]
    ScheduleDelete(crate::schedule::ScheduleDeleteParams),
    /// `mail.preview`: what a mail to one player, or to all who agreed to news, says and how many get it;
    /// returns [`MailPreview`](crate::mailing::MailPreview).
    #[serde(rename = "mail.preview")]
    MailPreview(crate::mailing::MailPreviewParams),
    /// `mail.send`: mail one player, or start a mailing to all who agreed to news; returns
    /// [`Mailings`](crate::mailing::Mailings).
    #[serde(rename = "mail.send")]
    MailSend(crate::mailing::MailSendParams),
    /// `mail.mailings`: the mailings and how far each is; returns [`Mailings`](crate::mailing::Mailings).
    #[serde(rename = "mail.mailings")]
    MailMailings,
    /// `mail.stop`: send no more mails of a mailing; returns [`Mailings`](crate::mailing::Mailings).
    #[serde(rename = "mail.stop")]
    MailStop(crate::mailing::MailStopParams),
    /// `watch.links`: which accounts share an address, invited one another or trade one way; returns
    /// [`LinkMap`](crate::links::LinkMap).
    #[serde(rename = "watch.links")]
    WatchLinks(crate::links::WatchLinksParams),
    /// `webhook.list`: the addresses that are told of events, without the addresses themselves; returns
    /// [`Webhooks`](crate::webhooks::Webhooks).
    #[serde(rename = "webhook.list")]
    WebhookList,
    /// `webhook.save`: add a webhook, whose secret is shown only then, or change one; returns
    /// [`Webhooks`](crate::webhooks::Webhooks).
    #[serde(rename = "webhook.save")]
    WebhookSave(crate::webhooks::WebhookSaveParams),
    /// `webhook.secret`: give a webhook another secret, shown only now; returns
    /// [`Webhooks`](crate::webhooks::Webhooks).
    #[serde(rename = "webhook.secret")]
    WebhookSecret(crate::webhooks::WebhookParams),
    /// `webhook.switch`: switch a webhook on or off; returns [`Webhooks`](crate::webhooks::Webhooks).
    #[serde(rename = "webhook.switch")]
    WebhookSwitch(crate::webhooks::WebhookSwitchParams),
    /// `webhook.test`: send a webhook a test; returns [`WebhookTested`](crate::webhooks::WebhookTested).
    #[serde(rename = "webhook.test")]
    WebhookTest(crate::webhooks::WebhookParams),
    /// `webhook.delete`: forget a webhook; returns [`Webhooks`](crate::webhooks::Webhooks).
    #[serde(rename = "webhook.delete")]
    WebhookDelete(crate::webhooks::WebhookParams),
    /// `world.map`: the ground, dungeons and players of a world that is served now; returns
    /// [`WorldMap`](crate::world_map::WorldMap).
    #[serde(rename = "world.map")]
    WorldMap(crate::world_map::WorldMapParams),
    /// `world.map_links`: the public links to maps that work now; returns
    /// [`MapLinks`](crate::world_map::MapLinks).
    #[serde(rename = "world.map_links")]
    WorldMapLinks,
    /// `world.map_link`: make a public link to the map of a world; returns
    /// [`MapLinks`](crate::world_map::MapLinks).
    #[serde(rename = "world.map_link")]
    WorldMapLink(crate::world_map::MapLinkParams),
    /// `world.map_end`: end a public link to a map; returns [`MapLinks`](crate::world_map::MapLinks).
    #[serde(rename = "world.map_end")]
    WorldMapEnd(crate::world_map::MapEndParams),
    /// `goals.list`: what all players work toward together, and what can be counted; returns
    /// [`Goals`](crate::goals::Goals).
    #[serde(rename = "goals.list")]
    GoalsList,
    /// `goals.save`: set a goal or change one; returns [`Goals`](crate::goals::Goals).
    #[serde(rename = "goals.save")]
    GoalsSave(crate::goals::GoalSaveParams),
    /// `goals.delete`: forget a goal and who took part; returns [`Goals`](crate::goals::Goals).
    #[serde(rename = "goals.delete")]
    GoalsDelete(crate::goals::GoalDeleteParams),
    /// `showcase.list`: the rounds of the build showcase and the builds of one; returns
    /// [`Showcase`](crate::showcase::Showcase).
    #[serde(rename = "showcase.list")]
    ShowcaseList(crate::showcase::ShowcaseListParams),
    /// `showcase.picture`: the picture of a build; returns
    /// [`ShowcasePicture`](crate::showcase::ShowcasePicture).
    #[serde(rename = "showcase.picture")]
    ShowcasePicture(crate::showcase::ShowcaseIdParams),
    /// `showcase.open`: open a round; returns [`Showcase`](crate::showcase::Showcase).
    #[serde(rename = "showcase.open")]
    ShowcaseOpen(crate::showcase::ShowcaseOpenParams),
    /// `showcase.close`: close the round and give its places; returns
    /// [`Showcase`](crate::showcase::Showcase).
    #[serde(rename = "showcase.close")]
    ShowcaseClose(crate::showcase::ShowcaseIdParams),
    /// `showcase.decide`: let everyone see a build, or nobody; returns
    /// [`Showcase`](crate::showcase::Showcase).
    #[serde(rename = "showcase.decide")]
    ShowcaseDecide(crate::showcase::ShowcaseDecideParams),
    /// `signups.numbers`: how many people signed up in each of the last weeks and how far they came;
    /// returns [`SignupNumbers`](crate::results::SignupNumbers).
    #[serde(rename = "signups.numbers")]
    SignupsNumbers,
    /// `account.about`: an account beside its record: when it joined and by whom, its wallet, class
    /// levels, apps and launcher sign-ins; returns [`AboutAccount`](crate::results::AboutAccount).
    #[serde(rename = "account.about")]
    AccountAbout(AccountParams),
    /// `server.health`: what trvd checks of the services it stands on, each when it was last looked at;
    /// returns [`HealthReport`](crate::results::HealthReport).
    #[serde(rename = "server.health")]
    ServerHealth(HealthParams),
    /// `backups.read`: the next part of an open copy, for who opened it; returns
    /// [`BackupPart`](crate::results::BackupPart).
    #[serde(rename = "backups.read")]
    BackupsRead(BackupReadParams),
    /// `backups.open`: open a copy to download it, for an owner acting in their own name; returns
    /// [`BackupOpened`](crate::results::BackupOpened).
    #[serde(rename = "backups.open")]
    BackupsOpen(BackupOpenParams),
    /// `backups.list`: the copies of the database that trvd keeps, and the last one that failed; returns
    /// [`BackupsReport`](crate::results::BackupsReport).
    #[serde(rename = "backups.list")]
    BackupsList,
    /// `approvals.refuse`: call off an action that waits, another's or one's own; returns
    /// [`ApprovalInfo`](crate::results::ApprovalInfo).
    #[serde(rename = "approvals.refuse")]
    ApprovalsRefuse(ApprovalParams),
    /// `approvals.agree`: agree to another admin's action, which runs at once in their name; returns
    /// [`ApprovalRun`](crate::results::ApprovalRun).
    #[serde(rename = "approvals.agree")]
    ApprovalsAgree(ApprovalParams),
    /// `approvals.list`: the actions that wait for a second admin, newest first; returns a list of
    /// [`ApprovalInfo`](crate::results::ApprovalInfo).
    #[serde(rename = "approvals.list")]
    ApprovalsList,
    /// `admins.second`: whether the gravest actions of an admin wait until another agrees
    /// ([`needs_second`](crate::access::needs_second)); returns [`AdminsReport`](crate::results::AdminsReport).
    #[serde(rename = "admins.second")]
    AdminsSecond(AdminsSecondParams),
    /// `admins.remove`: take someone's way into the admin panel; returns
    /// [`AdminInfo`](crate::results::AdminInfo). There is always an owner.
    #[serde(rename = "admins.remove")]
    AdminsRemove(AdminParams),
    /// `admins.set`: change an admin's name or role; returns
    /// [`AdminInfo`](crate::results::AdminInfo). There is always an owner.
    #[serde(rename = "admins.set")]
    AdminsSet(AdminSetParams),
    /// `admins.add`: let someone use the admin panel in their own name; returns
    /// [`AdminInfo`](crate::results::AdminInfo). The first must be an owner.
    #[serde(rename = "admins.add")]
    AdminsAdd(AdminAddParams),
    /// `admins.list`: the people who may use the admin panel; returns
    /// [`AdminsReport`](crate::results::AdminsReport).
    #[serde(rename = "admins.list")]
    AdminsList,
    /// `sanctions.lift`: end one ban, mute or trade block; returns
    /// [`SanctionInfo`](crate::results::SanctionInfo).
    #[serde(rename = "sanctions.lift")]
    SanctionsLift(SanctionLiftParams),
    /// `sanctions.list`: list every ban, mute and trade block in force, newest first; returns a list of
    /// [`SanctionInfo`](crate::results::SanctionInfo).
    #[serde(rename = "sanctions.list")]
    SanctionsList,
}

/// The longest note on an account, in characters.
pub const NOTE_TEXT_MAX: usize = 500;

/// Parameters of `account.note`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoteParams {
    /// The account.
    pub account: AccountRef,
    /// The note, 1 to [`NOTE_TEXT_MAX`] characters.
    pub text: String,
}

/// Parameters of `access.deny`: a network or an account, one of the two.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DenyParams {
    /// An address (`192.0.2.7`) or a network with its prefix (`192.0.2.0/24`, `2001:db8::/32`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    /// Each address this account logged in from, as kept (`admin.address_days`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountRef>,
    /// Why, at most [`SANCTION_REASON_MAX`] characters.
    pub reason: String,
    /// Minutes it lasts, 1 to [`SANCTION_MINUTES_MAX`]; for good when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
}

/// Parameters of `admins.add`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminAddParams {
    /// The name the panel's proxy signs them in under.
    pub login: String,
    /// The name the audit log shows.
    pub name: String,
    /// What they may do.
    pub role: PersonRole,
}

/// Parameters of `admins.set`: what changes; at least one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminSetParams {
    /// The admin's id (`admins.list`).
    pub id: u64,
    /// The name the audit log shows; unchanged when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What they may do; unchanged when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<PersonRole>,
}

/// Parameters of `admins.remove`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminParams {
    /// The admin's id (`admins.list`).
    pub id: u64,
}

/// Parameters of `admins.second`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminsSecondParams {
    /// Whether they wait.
    pub on: bool,
}

/// Parameters of `approvals.agree` and `approvals.refuse`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalParams {
    /// The action's id (`approvals.list`).
    pub id: u64,
}

/// Parameters of `backups.open`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupOpenParams {
    /// The copy's file name (`backups.list`).
    pub name: String,
}

/// Parameters of `backups.read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupReadParams {
    /// What `backups.open` returned.
    pub handle: String,
    /// Where in the file the part starts.
    pub offset: u64,
}

/// Parameters of `server.health`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HealthParams {
    /// Whether to look again, unless trvd did in the last half minute; else what it saw in the
    /// last ten minutes does.
    pub again: bool,
}

/// Parameters of `sanctions.lift`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SanctionLiftParams {
    /// The sanction's id (`sanctions.list`).
    pub id: u64,
}

/// Parameters of `access.undeny`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UndenyParams {
    /// The ban's id (`access.denied`).
    pub id: u64,
}

/// Parameters of `access.denied`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeniedListParams {
    /// Lifted and ended bans too.
    #[serde(default)]
    pub all: bool,
}

/// Parameters of `player.command`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlayerCommandParams {
    /// The account, online.
    pub account: AccountRef,
    /// The command line, starting with `!` (`!help` lists them).
    pub line: ChatText,
}

/// Checks a network's text: an IPv4 or IPv6 address, with or without a prefix in its range.
pub fn check_network(text: &str) -> Result<(), InvalidValue> {
    let bad = || {
        InvalidValue::new("network must be an address, or an address and a prefix (192.0.2.0/24)")
    };
    let (address, prefix) = match text.split_once('/') {
        Some((address, prefix)) => (address, Some(prefix)),
        None => (text, None),
    };
    let address: std::net::IpAddr = address.parse().map_err(|_| bad())?;
    let most = if address.is_ipv4() { 32 } else { 128 };
    match prefix.map(str::parse::<u8>) {
        None => Ok(()),
        Some(Ok(prefix)) if prefix <= most => Ok(()),
        Some(_) => Err(bad()),
    }
}

/// The days an unused name is kept by `account.reclaim_names` when not given: a year (wiki,
/// "Name Reclaim", 2018-01: names unused for over a year were freed).
pub const RECLAIM_DAYS_DEFAULT: u32 = 365;

/// The fewest days `account.reclaim_names` takes (a month, so an active player's name
/// is never taken by a slip).
pub const RECLAIM_DAYS_MIN: u32 = 30;

/// Parameters of `account.rename`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameParams {
    /// The account.
    pub account: AccountRef,
    /// The new name, 3 to 19 letters, digits or '_' and free of letter case (the game's rules).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Free the name instead: the player chooses one at its next login.
    #[serde(default)]
    pub next_login: bool,
}

/// Parameters of `account.reclaim_names`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReclaimParams {
    /// Days without a login, [`RECLAIM_DAYS_MIN`] and up; [`RECLAIM_DAYS_DEFAULT`] when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<u32>,
    /// Free the names; without it the accounts are listed only.
    #[serde(default)]
    pub apply: bool,
}

/// The longest reason of a ban, a mute or a kick and outcome of a spam report, in characters.
pub const SANCTION_REASON_MAX: usize = 200;

/// The longest a timed ban or mute lasts, in minutes: a year; longer is for good.
pub const SANCTION_MINUTES_MAX: u32 = 525_600;

/// The latest a `server.shutdown` lands, in seconds: a day.
pub const SHUTDOWN_SECONDS_MAX: u32 = 86_400;

/// `server.shutdown`'s delay without `seconds`: five minutes.
pub const SHUTDOWN_SECONDS_DEFAULT: u32 = 300;

/// Parameters of `account.ban`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BanParams {
    /// The account.
    pub account: AccountRef,
    /// Why, for the history (admins only), at most [`SANCTION_REASON_MAX`] characters.
    pub reason: String,
    /// Minutes it lasts, 1 to [`SANCTION_MINUTES_MAX`]; for good when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
    /// What the player reads of why on the account page, at most [`SANCTION_REASON_MAX`] characters; it is told of no
    /// reason when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<String>,
}

/// A kind of chat a mute covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MuteChannelName {
    /// The say channel of the player's world.
    Say,
    /// The world channel.
    World,
    /// Global channels.
    Global,
    /// Club channels.
    Club,
    /// Whispers.
    Whisper,
}

impl MuteChannelName {
    /// Every kind, in the order of their names.
    pub const ALL: [Self; 5] = [
        Self::Say,
        Self::World,
        Self::Global,
        Self::Club,
        Self::Whisper,
    ];

    /// The name as written.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Say => "say",
            Self::World => "world",
            Self::Global => "global",
            Self::Club => "club",
            Self::Whisper => "whisper",
        }
    }
}

/// Parameters of `account.mute`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MuteParams {
    /// The account.
    pub account: AccountRef,
    /// Why, for the history and the player, at most [`SANCTION_REASON_MAX`] characters.
    pub reason: String,
    /// Minutes it lasts, 1 to [`SANCTION_MINUTES_MAX`]; for good when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
    /// The one kind of chat it covers; every kind when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<MuteChannelName>,
}

/// Where `session.kick` sends a player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KickTo {
    /// Logged off.
    #[default]
    Off,
    /// To the hub.
    Hub,
}

/// Parameters of `session.kick`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KickParams {
    /// The account, online.
    pub account: AccountRef,
    /// Off (the default) or to the hub.
    #[serde(default)]
    pub to: KickTo,
    /// The line the player reads first; the official "You have been kicked from world" line
    /// when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<ChatText>,
}

/// Parameters of `reports.list`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportsListParams {
    /// Resolved reports too.
    #[serde(default)]
    pub all: bool,
}

/// Parameters of `reports.resolve`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportResolveParams {
    /// The report's id (`reports.list`).
    pub id: u64,
    /// What came of it, at most [`SANCTION_REASON_MAX`] characters.
    pub outcome: String,
}

/// How a bug report stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BugStateName {
    /// Nobody dealt with it yet.
    Open,
    /// It is fixed.
    Fixed,
    /// Nothing will be done about it.
    Closed,
}

impl BugStateName {
    /// Its name, as written.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Fixed => "fixed",
            Self::Closed => "closed",
        }
    }
}

/// Parameters of `bugs.list`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BugsListParams {
    /// Fixed and closed ones too.
    #[serde(default)]
    pub all: bool,
}

/// Parameters of `bugs.show` and `bugs.delete`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BugParams {
    /// The report's id (`bugs.list`).
    pub id: u64,
}

/// Parameters of `bugs.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BugSetParams {
    /// The report's id (`bugs.list`).
    pub id: u64,
    /// How it stands now.
    pub state: BugStateName,
    /// What the player reads about it, at most 300 characters; absent, none, and an
    /// earlier answer goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

/// The most days a `watch` method looks back.
pub const WATCH_DAYS_MAX: u32 = 3650;

/// The longest note of `watch.review`, in characters.
pub const WATCH_NOTE_MAX: usize = 500;

/// The most rows `watch.gains` returns.
pub const WATCH_GAINS_MAX: u32 = 500;

fn week() -> u32 {
    7
}

fn fifty() -> u32 {
    50
}

/// Parameters of `watch.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchListParams {
    /// How far back, in days, 1 to [`WATCH_DAYS_MAX`]; 7 when absent.
    #[serde(default = "week")]
    pub days: u32,
    /// The accounts reviewed since their last signal too.
    #[serde(default)]
    pub all: bool,
}

/// Parameters of `watch.show`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchShowParams {
    /// The account.
    pub account: AccountRef,
    /// How far back, in days, 1 to [`WATCH_DAYS_MAX`]; 7 when absent.
    #[serde(default = "week")]
    pub days: u32,
}

/// Parameters of `watch.gains`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchGainsParams {
    /// How far back, in days, 1 to [`WATCH_DAYS_MAX`]; 7 when absent. The item ledger keeps
    /// `store.item_log_days`.
    #[serde(default = "week")]
    pub days: u32,
    /// The most rows, 1 to [`WATCH_GAINS_MAX`]; 50 when absent.
    #[serde(default = "fifty")]
    pub limit: u32,
}

/// What an admin finds an account's signals to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchVerdict {
    /// The player cheats.
    Cheating,
    /// Lag, a fault of trvd's or a slip.
    Harmless,
}

/// Parameters of `watch.review`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchReviewParams {
    /// The account.
    pub account: AccountRef,
    /// What its signals are.
    pub verdict: WatchVerdict,
    /// Why, at most [`WATCH_NOTE_MAX`] characters.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// Parameters of `server.say`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerSayParams {
    /// The line.
    pub text: ChatText,
    /// Only this world's players; everyone's when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world: Option<WorldRef>,
}

/// Parameters of `server.motd`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotdParams {
    /// The line; absent, the message of the day is cleared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<ChatText>,
}

/// Longest title `server.welcome` takes, in characters.
pub const WELCOME_TITLE_MAX: usize = 60;
/// Longest second line `server.welcome` takes, in characters.
pub const WELCOME_SUBTITLE_MAX: usize = 80;
/// Longest text `server.welcome` takes, in characters.
pub const WELCOME_TEXT_MAX: usize = 400;

/// Parameters of `server.welcome`: a title and a text, or nothing.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WelcomeParams {
    /// The title, 1 to [`WELCOME_TITLE_MAX`] characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The line under it, at most [`WELCOME_SUBTITLE_MAX`] characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// The text, 1 to [`WELCOME_TEXT_MAX`] characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl WelcomeParams {
    /// The texts, trimmed; `None` for the usual ones.
    pub fn texts(&self) -> Result<Option<crate::results::WelcomeTexts>, InvalidValue> {
        let one = |what: &str, text: &Option<String>, max: usize| {
            let text = text.as_deref().unwrap_or_default().trim();
            if text.chars().count() > max {
                return Err(InvalidValue::new(format!(
                    "the welcome screen's {what} is at most {max} characters"
                )));
            }
            if text.chars().any(char::is_control) {
                return Err(InvalidValue::new(format!(
                    "the welcome screen's {what} is on one line"
                )));
            }
            Ok(text.to_owned())
        };
        let title = one("title", &self.title, WELCOME_TITLE_MAX)?;
        let subtitle = one("second line", &self.subtitle, WELCOME_SUBTITLE_MAX)?;
        let text = one("text", &self.text, WELCOME_TEXT_MAX)?;
        match (title.is_empty(), text.is_empty()) {
            (true, true) if subtitle.is_empty() => Ok(None),
            (false, false) => Ok(Some(crate::results::WelcomeTexts {
                title,
                subtitle,
                text,
            })),
            _ => Err(InvalidValue::new(
                "the welcome screen takes a title and a text",
            )),
        }
    }
}

/// Parameters of `server.notice`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoticeParams {
    /// The notice; absent, it is cleared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<NoticeText>,
}

/// Parameters of `site.page_set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SitePageParams {
    /// Which page.
    pub page: SitePage,
    /// Its text; absent, the page is not shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<PageText>,
}

/// Parameters of `site.discord_app`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscordAppParams {
    /// The application's id, 15 to 20 digits; absent, the launcher offers no Discord status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
}

/// Parameters of `site.next_build`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NextBuildParams {
    /// The build's name on the file host; absent, launchers download nothing ahead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
}

/// Parameters of `site.chat_links`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatLinksParams {
    /// Like `example.org`, `example.org/folder` or, only for clubs, `club:example.org`, with spaces or lines between them; empty for none, absent for the
    /// usual ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sites: Option<String>,
}

/// Parameters of `site.launcher_colours`: both colours, or neither.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LauncherColoursParams {
    /// The colour of the Play button and other marks, `#rrggbb`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    /// The colour that the window takes its tones from, `#rrggbb`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main: Option<String>,
}

/// Parameters of `mods.ban`. At least one of `mod`, `sha256` and `path`; a mod is banned when it
/// fits all that are given.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModBanParams {
    /// What players read it is, 1 to 60 characters.
    pub name: String,
    /// Why, for players, at most 120 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// Its id on the Mods hub, `owner/name`.
    #[serde(default, rename = "mod", skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The SHA-256 of a whole mod file or of what a file inside a mod holds, in hexadecimal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// The game's file that a file inside a mod replaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// Parameters of `mods.allow`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModAllowParams {
    /// The ban's number in the list.
    pub number: u32,
}

/// Parameters of `news.save`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewsSaveParams {
    /// The post to change; absent, a new one is posted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<i64>,
    /// What it is about.
    #[serde(default)]
    pub kind: NewsKind,
    /// Its title.
    pub title: NewsTitle,
    /// Its text, with the marks of the site's own pages.
    pub text: PageText,
}

/// Parameters of `news.delete`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewsDeleteParams {
    /// The post's number.
    pub number: i64,
}

/// Parameters of `site.theme`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SiteThemeParams {
    /// The theme; absent, it follows the running event and the season.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<ThemeName>,
}

/// Parameters of `server.banner`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BannerParams {
    /// The picture's address; absent, the launcher shows the server's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<WebAddress>,
    /// The page a click on it opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<WebAddress>,
}

/// Parameters of `server.lock`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockParams {
    /// Locked (true) or open (false).
    pub on: bool,
}

/// Parameters of `server.shutdown`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShutdownParams {
    /// Seconds until trvd stops, 0 to [`SHUTDOWN_SECONDS_MAX`]; [`SHUTDOWN_SECONDS_DEFAULT`]
    /// when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u32>,
    /// Exit for the service manager to start trvd again (exit status 75).
    #[serde(default)]
    pub restart: bool,
    /// Call the countdown off instead.
    #[serde(default)]
    pub cancel: bool,
}

/// Parameters of `club.show`, `club.chests` and `club.disband`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClubParams {
    /// The club, by id or by name (case aside).
    pub club: String,
}

/// Parameters of `club.chest_remove`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClubChestRemoveParams {
    /// The club, by id or by name (case aside).
    pub club: String,
    /// Take it from the officer chest, not the club chest.
    #[serde(default)]
    pub officer: bool,
    /// The slot, from 0.
    pub slot: u32,
    /// How many; the whole stack when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
}

/// Parameters of `gear.restat`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GearRestatParams {
    /// Write the changes; without it, only report them.
    #[serde(default)]
    pub apply: bool,
}

/// Parameters of `club.purge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClubIdParams {
    /// The disbanded club's id (`club.detached`).
    pub club: u64,
}

/// Parameters of `club.import`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClubImportParams {
    /// The club's id (`club.list`).
    pub club: u64,
    /// The world's folder, a name of letters, digits, `-`, `_` and `.`.
    pub folder: String,
    /// Whether what its players built there may go.
    #[serde(default)]
    pub replace: bool,
}

/// Parameters of `club.restore`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClubRestoreParams {
    /// The disbanded club's id (`club.detached`).
    pub club: u64,
    /// Its Master: a member of rank 8, its primary club when it has none.
    pub master: AccountRef,
}

/// Most sign-ups one invite takes.
pub const INVITE_USES_MAX: u32 = 1_000;

/// Most days an invite or a setup code lives.
pub const CODE_DAYS_MAX: u32 = 365;

/// Longest note on an invite; libretrv-store's `CODE_NOTE_MAX`.
pub const INVITE_NOTE_MAX: usize = 200;

/// How players sign up (`auth.signup`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignupMode {
    /// Nobody signs up; setup codes still set existing accounts' logins.
    Off,
    /// A sign-up needs an invite code.
    Invite,
    /// Anyone may sign up.
    Open,
}

/// Parameters of `auth.signup`: what changes; at least one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthSignupParams {
    /// Off, by invite or open; unchanged when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<SignupMode>,
    /// Each new sign-up waits for an admin's approval; unchanged when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<bool>,
    /// Whether trvd's web page takes sign-ups; unchanged when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web: Option<bool>,
}

/// How trvd's connection to the mail server is kept private (`mail.set`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailSecurity {
    /// TLS after the greeting, required; port 587 as a rule.
    #[default]
    Starttls,
    /// TLS from the start; port 465 as a rule.
    Tls,
    /// None, for a mail server on this machine; it takes no password.
    None,
}

/// Parameters of `mail.set`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailSetParams {
    /// The mail server's host name; absent, the mail server is cleared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<PlainWord>,
    /// Its port; 465 with `tls`, else 587, when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// `starttls` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security: Option<MailSecurity>,
    /// The user name trvd signs in with; absent, it does not sign in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<PlainWord>,
    /// Its password; absent, the one kept stays while the host and the user name do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<Secret>,
    /// The address the mail is from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<PlainWord>,
}

impl MailSetParams {
    fn check(&self) -> Result<(), InvalidValue> {
        let why = if self.host.is_none() {
            if *self == Self::default() {
                return Ok(());
            }
            "mail.set needs a host"
        } else if self.from.is_none() {
            "mail.set needs a from address"
        } else if self.port == Some(0) {
            "a port is 1 to 65535"
        } else if self.password.is_some() && self.username.is_none() {
            "a password needs a user name"
        } else if self.username.is_some() && self.security == Some(MailSecurity::None) {
            "a password goes over starttls or tls alone"
        } else {
            return Ok(());
        };
        Err(InvalidValue::new(why))
    }
}

/// Parameters of `mail.test`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailTestParams {
    /// The address the code goes to.
    pub to: PlainWord,
}

/// Parameters of `mail.confirm`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailConfirmParams {
    /// The code from the test mail.
    pub code: PlainWord,
}

/// Parameters of `auth.two_factor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TwoFactorParams {
    /// On or off.
    pub on: bool,
}

/// Parameters of `captcha.set`: both keys, or neither.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptchaSetParams {
    /// The widget's site key, which the page shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site_key: Option<PlainWord>,
    /// The widget's secret key; absent, the one kept stays while the site key does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<Secret>,
}

/// Parameters of `auth.sessions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthSessionsParams {
    /// One account's tickets; all when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountRef>,
}

/// Parameters of `invite.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InviteCreateParams {
    /// Sign-ups it takes, 1 to [`INVITE_USES_MAX`].
    pub uses: u32,
    /// Days it lives, 1 to [`CODE_DAYS_MAX`]; never ends when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<u32>,
    /// Who it is for, at most [`INVITE_NOTE_MAX`] characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The account that invites: each account the invite signs up is its referral, counted for
    /// its Refer-A-Friend badge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inviter: Option<AccountRef>,
}

/// Parameters of `invite.revoke`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InviteRevokeParams {
    /// The code's id (`invite.list`).
    pub id: i64,
}

/// Parameters of `account.setup_code`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupCodeParams {
    /// The account.
    pub account: AccountRef,
    /// Days it lives, 1 to [`CODE_DAYS_MAX`]; never ends when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<u32>,
}

/// A listing's state as `market.list` shows it: the stored state, an open listing past its end
/// shown as expired.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListingStateName {
    /// Up for sale and not ended.
    Open,
    /// Open, but ended: its seller claims it back.
    Expired,
    /// Bought: its seller claims the pay.
    Sold,
    /// Cancelled by an admin: its seller claims it back with its fee.
    Revoked,
}

/// Parameters of `market.list`: either filter may be left out.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketListParams {
    /// Only this seller's listings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountRef>,
    /// Only listings in this state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<ListingStateName>,
}

/// Parameters of `market.cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketCancelParams {
    /// The listing's id, its 36 characters as `market.list` shows it.
    pub listing: String,
}

/// The length of a listing's id (the client's lowercase UUID form).
pub const LISTING_ID_CHARS: usize = 36;

/// Parameters of `garden.age`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GardenAgeParams {
    /// The account whose garden grows.
    pub account: AccountRef,
    /// How many hours its times move back, 1 to [`GARDEN_AGE_MAX`].
    pub hours: u32,
}

/// Parameters of `crafting.skill`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CraftingSkillParams {
    /// The account whose skill changes.
    pub account: AccountRef,
    /// The profession by the game's name, case and underscores aside (`gardening`).
    pub profession: String,
    /// The skill.
    pub skill: u32,
}

/// Parameters of `cornerstone.pocket`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CornerstonePocketParams {
    /// The account whose builds these are, or, to go into one of another's, whose player goes.
    pub account: AccountRef,
    /// What to do.
    pub action: PocketAction,
    /// The slot, 0 to 4; without it every other slot for `stand` and `close`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<u8>,
    /// Whose pocket `enter` goes into: the account's own without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<AccountRef>,
}

/// What `cornerstone.pocket` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PocketAction {
    /// Nothing: what stands is told.
    Show,
    /// The slot stands in a pocket.
    Stand,
    /// Its pocket is taken up and saved; who is in it is put out.
    Close,
    /// The player is taken into the slot's pocket, which stands up first if it is its own.
    Enter,
    /// The player is taken out of the pocket it is in, to where it went in.
    Leave,
}

/// Parameters of `cornerstone.import`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CornerstoneImportParams {
    /// The account whose slot takes the build.
    pub account: AccountRef,
    /// The file's name, for the audit.
    pub name: String,
    /// The file's text: the caller reads the file, so trvd never opens a path it is sent.
    pub text: String,
    /// The slot, 0 to 4; the account's selected slot without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<u8>,
}

/// Parameters of `mob.spawn`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MobSpawnParams {
    /// The account whose player the mobs spawn next to.
    pub account: AccountRef,
    /// The mob, by its `!spawn` name (`mob.list`).
    pub mob: MobName,
    /// How many, 1 to [`MOB_SPAWN_MAX`].
    pub count: u32,
    /// The role they are born as; [`MobRole::Normal`] when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<MobRole>,
}

/// The reach of `mob.kill` when its parameters name none, in blocks.
pub const MOB_KILL_REACH: f32 = 32.0;

/// Parameters of `mob.kill`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MobKillParams {
    /// The account whose player the mobs are near. The kills count as that player's.
    pub account: AccountRef,
    /// How near, in blocks; [`MOB_KILL_REACH`] when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach: Option<f32>,
    /// A dungeon's bosses alone.
    #[serde(default)]
    pub bosses: bool,
}

/// Parameters of `tower.run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TowerRunParams {
    /// The account whose player goes in.
    pub account: AccountRef,
    /// The room's kit, of the tower's pool.
    pub kit: String,
    /// The floor, from 1, whose Pinnacle follows the room.
    pub floor: u8,
    /// Normal when absent.
    #[serde(default)]
    pub difficulty: TowerDifficulty,
    /// The draw's seed; 0 when absent.
    #[serde(default)]
    pub seed: u64,
}

/// Parameters of `mob.titan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MobTitanParams {
    /// The account whose player the Titan spawns next to.
    pub account: AccountRef,
    /// The floor, from 1.
    pub floor: u8,
    /// Normal when absent.
    #[serde(default)]
    pub difficulty: TowerDifficulty,
}

/// Parameters of `account.allow`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountAllowParams {
    /// Glyph account id from the login ticket (masked in `Debug` and `Display`).
    pub glyph_account_id: GlyphAccountId,
    /// Name shown in tables and logs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<DisplayName>,
}

/// Parameters naming one account: `account.deny`, `import.status`, `import.arm`, `import.cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountParams {
    /// The account.
    pub account: AccountRef,
}

/// Parameters of `account.allow_pending`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllowPendingParams {
    /// Token from `account.pending`.
    pub token: PendingToken,
    /// Name shown in tables and logs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<DisplayName>,
}

/// Parameters of `account.reset_profile`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountResetProfileParams {
    /// The account whose profile is wiped.
    pub account: AccountRef,
    /// Must be `true`; a guard against wiping a profile by accident.
    pub confirm: bool,
}

/// Parameters of `import.apply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportApplyParams {
    /// The account whose staged rows are applied.
    pub account: AccountRef,
    /// How staged rows meet local rows.
    pub mode: MergeMode,
    /// Whether staged cornerstones take part; without it they are never touched.
    pub include_cornerstone: bool,
    /// Report what would change without changing anything.
    pub dry_run: bool,
}

/// Parameters of `import.skip`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportSkipParams {
    /// The account, which must be in import state `never`.
    pub account: AccountRef,
    /// Must be `true`; a guard against skipping an account's real first import by accident.
    pub confirm: bool,
}

/// The highest tier `world.create` takes: 15, the zone level of Uber 12 (the client's zone
/// levels).
pub const WORLD_TIER_MAX: u8 = 15;

/// Parameters of `world.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldCreateParams {
    /// Unique world name; absent for the adventure world of a tier, which takes its tier's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<WorldName>,
    /// Hub or adventure world.
    pub kind: WorldKind,
    /// Generation seed; trvd picks one when absent. A world of a tier takes 32 bits of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    /// The tier of an adventure world made from its tier's recipe, 0 to [`WORLD_TIER_MAX`]: one
    /// world per tier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<u8>,
}

/// Parameters of `world.assign`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldAssignParams {
    /// The account.
    pub account: AccountRef,
    /// The world its next logins go to; absent for the hub, as without an assignment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world: Option<WorldRef>,
}

/// Parameters of `world.tp`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldTpParams {
    /// The account whose player moves; it must be in a world.
    pub account: AccountRef,
    /// The world it goes to.
    pub world: WorldRef,
    /// Where in that world, x, y and z; its spawn when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f32; 3]>,
}

/// Parameters of `world.reset`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldResetParams {
    /// The world.
    pub world: WorldRef,
    /// Must be `true`; a guard against accidental resets.
    pub confirm: bool,
}

/// Longest dungeon kit name `world.dungeon_place` takes.
pub const KIT_NAME_MAX: usize = 64;

/// Parameters of `world.zone`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldZoneParams {
    /// The world.
    pub world: WorldRef,
    /// The column's x.
    pub x: i32,
    /// The column's z.
    pub z: i32,
}

/// Parameters of `world.dungeon_place`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldDungeonPlaceParams {
    /// The world.
    pub world: WorldRef,
    /// The kit: a kit's name, or `lair`, `recipe` or `dungeon` for one of that class in the
    /// biome's draw.
    pub kit: String,
    /// The column's x and z; near the world's spawn when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<[i32; 2]>,
}

/// Parameters of `world.place_object`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldPlaceObjectParams {
    /// The world.
    pub world: WorldRef,
    /// The placeable item (`placeable/chest_community`) or the object it places
    /// (`placeable/chest_community_interactive`).
    pub prefab: PrefabPath,
    /// The block cell, x, y and z.
    pub at: [i32; 3],
    /// Quarter turns, 0 to 3; 0 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<u8>,
}

/// Parameters of `world.regen`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldRegenParams {
    /// The world.
    pub world: WorldRef,
    /// The new seed; drawn by trvd when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    /// Must be `true`; a guard against an accidental regeneration.
    pub confirm: bool,
}

/// Parameters of `world.pvp`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldPvpParams {
    /// The world.
    pub world: WorldRef,
    /// PvP on (`true`) or off.
    pub enabled: bool,
}

/// Parameters of `world.protection`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldProtectionParams {
    /// The world.
    pub world: WorldRef,
    /// Protection on (`true`, the official state) or off.
    pub enabled: bool,
}

/// Parameters of `world.protect`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldProtectParams {
    /// The world.
    pub world: WorldRef,
    /// The protected box.
    pub aabb: Aabb,
    /// Free-text label (1 to 64 characters, no control characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Parameters of `world.unprotect`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldUnprotectParams {
    /// The world the area belongs to.
    pub world: WorldRef,
    /// The area to remove.
    pub area_id: AreaId,
}

/// Parameters naming one world: `world.areas`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldParams {
    /// The world.
    pub world: WorldRef,
}

/// Parameters of `puppet.add`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PuppetAddParams {
    /// The local account the puppet plays: allowed, and not in a world.
    pub account: AccountRef,
    /// The world it enters; the hub when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world: Option<WorldRef>,
    /// The name shown to the others when it is visible; the account's display name when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<DisplayName>,
    /// Whether the real players of its world see it; `false` when absent, and a hidden puppet is
    /// never shown to them.
    #[serde(default)]
    pub visible: bool,
}

/// Parameters naming one puppet: `puppet.status`, `puppet.remove`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PuppetParams {
    /// Puppet id, from `puppet.add` or `puppet.list`.
    pub puppet: u32,
}

/// Parameters of `inventory.grant`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryGrantParams {
    /// The account whose player gets the items.
    pub account: AccountRef,
    /// The item's prefab.
    pub prefab: PrefabPath,
    /// How many, 1 to [`GRANT_MAX`].
    pub count: u32,
}

/// Parameters of `inventory.remove`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryRemoveParams {
    /// The account whose player loses the items.
    pub account: AccountRef,
    /// The container.
    pub container: ContainerName,
    /// The slot, from 0.
    pub slot: u32,
    /// How many; the whole stack when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
}

/// Parameters of `gear.grant`. Each value left out is rolled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GearGrantParams {
    /// The account whose player gets the piece.
    pub account: AccountRef,
    /// The equipment prefab; a random loot piece when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefab: Option<PrefabPath>,
    /// The kind of the random piece, without a prefab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_type: Option<GearType>,
    /// The rarity, 0 (Common) to [`RARITY_MAX`] (Mystic5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rarity: Option<u32>,
    /// The level, 0 to [`GEAR_LEVEL_MAX`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<u32>,
    /// Stats, at most [`GIVEN_STATS_MAX`], each at most once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stats: Vec<StatGiven>,
    /// The style, one of the loot pools' of the piece's item type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<StyleName>,
    /// Skip the game's rules (an admin's override, `--force`): stats a piece or gem does not
    /// roll, amounts outside the ranges, a fixed piece's rarity, more stats than it holds and a
    /// style of another type are taken as given. Encoding bounds still hold.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unchecked: bool,
}

/// Parameters of `gem.grant`. Each value left out is rolled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GemGrantParams {
    /// The account whose player gets the gem.
    pub account: AccountRef,
    /// The gem prefab; else the gem is chosen by `element`, `size`, `ability` and `tier`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefab: Option<PrefabPath>,
    /// The element, without a prefab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element: Option<GemElement>,
    /// Plain or empowered, without a prefab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<GemSize>,
    /// An empowered gem's ability, without a prefab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ability: Option<GemAbility>,
    /// The tier, at most [`GEM_TIER_MAX`]: with a prefab, the tier the gem gets instead of the
    /// prefab's; without, the tier of the gem chosen (its 0x2D2 tier or the one its name gives).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<u32>,
    /// The level, 1 to [`GEM_LEVEL_MAX`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<u32>,
    /// Stats, at most [`GIVEN_STATS_MAX`], each at most once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stats: Vec<StatGiven>,
    /// Skip the game's rules (an admin's override, `--force`): stats a piece or gem does not
    /// roll, amounts outside the ranges, a fixed piece's rarity, more stats than it holds and a
    /// style of another type are taken as given. Encoding bounds still hold.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unchecked: bool,
}

/// Parameters of `xp.grant`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct XpGrantParams {
    /// The account whose player gets the experience.
    pub account: AccountRef,
    /// How much, 1 to [`XP_GRANT_MAX`].
    pub amount: u32,
    /// The class, by its file stem; the active class when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<ClassName>,
}

/// Parameters of `level.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LevelSetParams {
    /// The account whose player's class changes.
    pub account: AccountRef,
    /// The level, 1 to [`CLASS_LEVEL_MAX`].
    pub level: u32,
    /// The class, by its file stem; the active class when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<ClassName>,
}

/// Parameters of `subclass.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubclassSetParams {
    /// The account whose player's class changes.
    pub account: AccountRef,
    /// The class, by its file stem.
    pub class: ClassName,
    /// The subclass, by its file stem; none clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subclass: Option<ClassName>,
}

/// Parameters of `progression.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgressionSetParams {
    /// The account whose status changes.
    pub account: AccountRef,
    /// The system, by name (`standard` is the star chart).
    pub system: String,
    /// The node, by its id in the system's files.
    pub node: String,
    /// What to do with it.
    pub action: ProgressionAction,
}

/// What `progression.set` does with its node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProgressionAction {
    /// Unlocked, as its keys would unlock it.
    Unlock,
    /// Upgraded, as a sphere would light it, its effects worn; no gate is asked (its node need not
    /// be open nor its parent held).
    Upgrade,
    /// Neither, with the upgrades held under it; a root held from the status's creation is
    /// refused.
    Clear,
}

/// Parameters of `mastery.grant`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MasteryGrantParams {
    /// The account whose player gets the experience.
    pub account: AccountRef,
    /// How much, 1 to [`MASTERY_GRANT_MAX`].
    pub amount: u32,
    /// Which track; TRV mastery when left out.
    #[serde(default, skip_serializing_if = "MasteryTrackName::is_trv")]
    pub track: MasteryTrackName,
}

/// A mastery track an admin changes (`mastery.grant`, `mastery.set`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MasteryTrackName {
    /// TRV mastery.
    #[default]
    Trv,
    /// Geode mastery (levels 0 to 100).
    Geode,
    /// Battle Level, the PvP track (levels 0 to 50).
    Battle,
}

impl MasteryTrackName {
    /// Whether it is TRV mastery, which the wire leaves out.
    #[must_use]
    pub fn is_trv(&self) -> bool {
        *self == Self::Trv
    }
}

/// Parameters of `mastery.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MasterySetParams {
    /// The account whose player's mastery changes.
    pub account: AccountRef,
    /// The level, 0 to [`MASTERY_LEVEL_MAX`] (the track's highest at most).
    pub level: u32,
    /// Which track; TRV mastery when left out.
    #[serde(default, skip_serializing_if = "MasteryTrackName::is_trv")]
    pub track: MasteryTrackName,
}

/// Parameters of `account.privilege`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountPrivilegeParams {
    /// The account.
    pub account: AccountRef,
    /// A player, staff or a developer.
    pub level: PrivilegeName,
}

/// A privilege an admin gives an account (`account.privilege`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivilegeName {
    /// A player's, 100 (the official entry).
    Player,
    /// Staff, 400 (the client's gates).
    Staff,
    /// A developer, 1000: the client sends the extended `/club` commands (`setrankname`,
    /// `setzonerestricttype`, `setzonerestrictplayer`) only from 1000 up (`FUN_140485b90`).
    Developer,
}

/// Parameters of `account.name_style_check` and `account.name_style_set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameStyleParams {
    /// The account.
    pub account: AccountRef,
    /// The name in spans with classes; empty for the name as it is.
    #[serde(default)]
    pub markup: String,
    /// Rules for the classes, `.name` for the whole name.
    #[serde(default)]
    pub css: String,
}

/// Parameters of `account.collections`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountCollectionsParams {
    /// The account.
    pub account: AccountRef,
    /// The switch on (`all`) or off (`earned`).
    pub mode: CollectionsMode,
}

/// Whether an account owns every collectable, for testing, or what it earned
/// (`account.collections`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollectionsMode {
    /// What the game gives every player and what the account earned: every account's, unless
    /// an admin turned the switch on.
    #[default]
    Earned,
    /// Every collectable but the recipes and the badges play earns: an admin's test switch.
    All,
}

impl CollectionsMode {
    /// The name on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Earned => "earned",
            Self::All => "all",
        }
    }
}

/// Parameters of `wallet.grant`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WalletGrantParams {
    /// The account.
    pub account: AccountRef,
    /// Credits or cubits.
    pub currency: CurrencyName,
    /// How much, given above 0 and taken below it, at most [`WALLET_GRANT_MAX`] either way.
    pub amount: i64,
}

/// Parameters of `store.grant`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoreGrantParams {
    /// The account.
    pub account: AccountRef,
    /// The product's id (`TROVE_SOLARION_FLARE_PACK`), when not `entitlement`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<String>,
    /// The named list's id (`TROVE_PATRON`), when not `product`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entitlement: Option<String>,
}

/// Parameters of `claims.grant`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimsGrantParams {
    /// The account.
    pub account: AccountRef,
    /// The template's key (`tome_flux`), when not `item`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The item of an ad-hoc claim, when not `key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<PrefabPath>,
    /// How many of `item`, 1 to [`GRANT_MAX`]; 1 without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    /// The ad-hoc claim's text, an `$AdHocClaim_` text's end (`GiftFromTrove` without it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// Parameters of `daily.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DailySetParams {
    /// The account.
    pub account: AccountRef,
    /// Its stars, 0 to [`DAILY_STARS_MAX`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stars: Option<u32>,
    /// Its fills done today, 0 to [`DAILY_FILLS_MAX`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fills: Option<u32>,
    /// Whether its day starts anew first, as at 11:00 UTC.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub new_day: bool,
    /// Its New Player day, 1 to [`LOGIN_DAY_MAX`], unlocked and waiting; 0 starts the days anew.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_day: Option<u32>,
}

/// Parameters of `challenge.start`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChallengeStartParams {
    /// The challenge's key, one of the rotation's (`challenge.show`), e.g. `candy_quest`.
    pub key: String,
    /// How long it runs, 1 to [`CHALLENGE_MINUTES_MAX`]; a scheduled run's 20 without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
}

/// Parameters of `pvp.open`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PvpOpenParams {
    /// The mode's key, e.g. `teamdm_3v3`.
    pub mode: String,
    /// The PvP map, an archive file's stem (`e_g_pvp_arena[teekaym]`); the data's without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map: Option<String>,
    /// The points that win at once (kills in a deathmatch, those of flags in Capture the Flag), 1 to
    /// [`PVP_KILLS_MAX`]; the mode's without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kills: Option<u32>,
    /// The longest play, 1 to [`PVP_MINUTES_MAX`] minutes; the data's without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
}

/// Parameters of `tome.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TomeSetParams {
    /// The account.
    pub account: AccountRef,
    /// The charge of the tome on its bar, 0 to [`TOME_CHARGE_MAX`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub charge: Option<u32>,
    /// The auto-use item's charge, 0 to [`TOME_CHARGE_MAX`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<u32>,
    /// Whether every tome asleep wakes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clear: bool,
}

/// Parameters of `rested.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestedSetParams {
    /// The account.
    pub account: AccountRef,
    /// The minutes its pool holds, 0 to [`RESTED_MINUTES_MAX`], at most its full size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
}

/// Parameters of `adventures.grant` and `adventures.complete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdventureParams {
    /// The account.
    pub account: AccountRef,
    /// The adventure's id: `adv_geode_gabbro_interact_critter`.
    pub id: String,
}

/// Parameters of `goldenthread.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoldenThreadParams {
    /// The account.
    pub account: AccountRef,
    /// The last step done: its id (`golden_thread_09_metric`), or its number as the ids spell it
    /// (`09`, the thread's first step of that number).
    pub step: String,
}

/// Parameters of `badges.grant`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BadgesGrantParams {
    /// The account.
    pub account: AccountRef,
    /// The badge group: `boxesopened_badge`.
    pub group: String,
    /// The tier's rank, 0 Bronze to 6 Trovium.
    pub rank: i64,
}

/// The most days `titles.grant` gives a name colour for.
pub const NAME_COLOUR_DAYS_MAX: u32 = 3_650;

/// Parameters of `titles.grant`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TitlesGrantParams {
    /// The account.
    pub account: AccountRef,
    /// The title's id in the world's `TitleService` (`metric_enemykills_1`), or `all`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// A name colour, `KPlayerTitleColorType` 1 (Loyalty) to 9 (FishyBlue).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour: Option<i64>,
    /// How many days the name colour lasts, 1 to [`NAME_COLOUR_DAYS_MAX`]; 7 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<u32>,
    /// Whether the title and the colour are taken instead.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remove: bool,
}

/// Parameters of `boards.show`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardsShowParams {
    /// The board id from the install's leaderboards. Shadow Tower boards have negative ids.
    pub board: i64,
    /// Whether the period shown is the one that ended last.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub last: bool,
}

/// Parameters of `boards.clear`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardsClearParams {
    /// The board.
    pub board: i64,
    /// The account whose score goes; none for every account's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountRef>,
}

/// Parameters of `metrics.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricsSetParams {
    /// The account.
    pub account: AccountRef,
    /// The counter: its `KPlayerMetric` name or number, or `DragonSouls` and a dragon.
    pub metric: String,
    /// Its value.
    pub value: i64,
}

/// A currency of the store (`wallet.grant`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CurrencyName {
    /// Credits, the store's `TWC`.
    Credits,
    /// Cubits, the store's `TWP`.
    Cubits,
}

/// Parameters of `collection.grant` and `collection.remove`: a collectable by its prefab, or with
/// `kind` alone every one of that kind; both, the prefab, which must be of that kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollectionParams {
    /// The account whose collections change.
    pub account: AccountRef,
    /// The collectable, by its key: a prefab path (`collections/mount/...`, or `recipes/<id>` for
    /// a recipe), a style's blueprint name or a skin's stem.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefab: Option<CollectableKey>,
    /// The kind: every collectable of it without `prefab` (for recipes, every one that needs
    /// unlocking).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<CollectionKindName>,
}

/// Parameters of `collection.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollectionListParams {
    /// The account.
    pub account: AccountRef,
    /// One kind; every kind without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<CollectionKindName>,
}

impl GearGrantParams {
    fn check(&self) -> Result<(), InvalidValue> {
        if self.prefab.is_some() && self.item_type.is_some() {
            return Err(InvalidValue::new(
                "give a prefab or an item type for a random piece, not both",
            ));
        }
        if self.rarity.is_some_and(|rarity| rarity > RARITY_MAX) {
            return Err(InvalidValue::new(format!(
                "rarity must be between 0 and {RARITY_MAX}"
            )));
        }
        if self.level.is_some_and(|level| level > GEAR_LEVEL_MAX) {
            return Err(InvalidValue::new(format!(
                "level must be between 0 and {GEAR_LEVEL_MAX}"
            )));
        }
        check_stats(&self.stats)
    }
}

impl GemGrantParams {
    fn check(&self) -> Result<(), InvalidValue> {
        if self.prefab.is_some()
            && (self.element.is_some() || self.size.is_some() || self.ability.is_some())
        {
            return Err(InvalidValue::new(
                "give a prefab or an element, size and ability, not both",
            ));
        }
        if self.ability.is_some() && self.size == Some(GemSize::Small) {
            return Err(InvalidValue::new("only an empowered gem has an ability"));
        }
        if self.tier.is_some_and(|tier| tier > GEM_TIER_MAX)
            || self
                .level
                .is_some_and(|level| !(1..=GEM_LEVEL_MAX).contains(&level))
        {
            return Err(InvalidValue::new(format!(
                "tier must be at most {GEM_TIER_MAX} and level between 1 and {GEM_LEVEL_MAX}"
            )));
        }
        check_stats(&self.stats)
    }
}

/// At most [`GIVEN_STATS_MAX`] stats, none twice, each amount above 0.
fn check_stats(stats: &[StatGiven]) -> Result<(), InvalidValue> {
    if stats.len() > GIVEN_STATS_MAX {
        return Err(InvalidValue::new(format!(
            "at most {GIVEN_STATS_MAX} stats are given"
        )));
    }
    for (index, given) in stats.iter().enumerate() {
        given.check()?;
        if stats[..index].iter().any(|other| other.stat == given.stat) {
            return Err(InvalidValue::new(format!("{} is given twice", given.stat)));
        }
    }
    Ok(())
}

/// Which items `item.search` looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemSearchKind {
    /// Every item.
    #[default]
    Any,
    /// What `gear.grant` rolls (the items with gear stats).
    Gear,
    /// The gems.
    Gem,
    /// What a player equips.
    Equipment,
    /// What a player's containers hold, that `inventory.grant` gives (not the bar's
    /// collectables and abilities).
    Holdable,
    /// What `world.place_object` places.
    Placeable,
}

/// Parameters of `item.search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemSearchParams {
    /// The words to find.
    pub query: ItemQuery,
    /// Which items.
    #[serde(default)]
    pub kind: ItemSearchKind,
    /// At most this many matches, 1 to [`ITEM_SEARCH_MAX`]; 50 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// What `name.search` lists: each kind's names are those its setting method takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NameSearchKind {
    /// The nodes of the progression system `within` (`progression.set`).
    Star,
    /// The adventures (`adventures.grant`).
    Adventure,
    /// The story's steps, in its order (`goldenthread.set`).
    StoryStep,
    /// The counters (`metrics.set`).
    Counter,
    /// The badge groups (`badges.grant`).
    Badge,
    /// The titles (`titles.grant`).
    Title,
    /// The claim templates (`claims.grant` and `redeem.create`).
    Gift,
    /// The store's products (`store.grant`).
    Product,
    /// The store's named lists (`store.grant`).
    Entitlement,
    /// The dungeon kits (`world.dungeon_place`).
    Dungeon,
    /// The costumes (`puppet.act` `costume`, for a puppet of the costume's class whose account
    /// owns it).
    Costume,
    /// The `!` commands (`player.command`).
    Command,
    /// The collectables of the kind `within` (`collection.grant`).
    Collectable,
    /// The big gems' abilities (`gem.grant`).
    GemAbility,
    /// The PvP maps (`pvp.open`).
    PvpMap,
}

impl NameSearchKind {
    /// Every kind, in this order.
    pub const ALL: [Self; 15] = [
        Self::Star,
        Self::Adventure,
        Self::StoryStep,
        Self::Counter,
        Self::Badge,
        Self::Title,
        Self::Gift,
        Self::Product,
        Self::Entitlement,
        Self::Dungeon,
        Self::Costume,
        Self::Command,
        Self::Collectable,
        Self::GemAbility,
        Self::PvpMap,
    ];

    /// Its name as the wire and trvctl write it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Star => "star",
            Self::Adventure => "adventure",
            Self::StoryStep => "story_step",
            Self::Counter => "counter",
            Self::Badge => "badge",
            Self::Title => "title",
            Self::Gift => "gift",
            Self::Product => "product",
            Self::Entitlement => "entitlement",
            Self::Dungeon => "dungeon",
            Self::Costume => "costume",
            Self::Command => "command",
            Self::Collectable => "collectable",
            Self::GemAbility => "gem_ability",
            Self::PvpMap => "pvp_map",
        }
    }
}

impl std::str::FromStr for NameSearchKind {
    type Err = InvalidValue;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == text)
            .ok_or_else(|| InvalidValue::new("not a kind of names trvd lists"))
    }
}

/// Parameters of `name.search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameSearchParams {
    /// Which names.
    pub kind: NameSearchKind,
    /// The words to find, at most [`NAME_QUERY_MAX`] characters; empty lists the first names.
    #[serde(default)]
    pub query: String,
    /// The progression system of a `star` or the [`CollectionKindName`] of a `collectable`, which
    /// both need; no other kind takes one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<String>,
    /// At most this many names, 1 to [`NAME_SEARCH_MAX`]; 30 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

impl NameSearchParams {
    fn check(&self) -> Result<(), InvalidValue> {
        if self.query.chars().count() > NAME_QUERY_MAX {
            return Err(InvalidValue::new(format!(
                "a query is at most {NAME_QUERY_MAX} characters"
            )));
        }
        if self
            .limit
            .is_some_and(|limit| !(1..=NAME_SEARCH_MAX).contains(&limit))
        {
            return Err(InvalidValue::new(format!(
                "limit must be between 1 and {NAME_SEARCH_MAX}"
            )));
        }
        match (self.kind, self.within.as_deref()) {
            (NameSearchKind::Star, Some(system)) => check_free_text("within", system),
            (NameSearchKind::Collectable, Some(kind)) => {
                kind.parse::<CollectionKindName>().map(drop)
            }
            (NameSearchKind::Star, None) => {
                Err(InvalidValue::new("star needs within, a progression system"))
            }
            (NameSearchKind::Collectable, None) => Err(InvalidValue::new(
                "collectable needs within, a collection kind",
            )),
            (_, Some(_)) => Err(InvalidValue::new(
                "within goes with star and collectable alone",
            )),
            (_, None) => Ok(()),
        }
    }
}

/// Parameters of `puppet.act`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PuppetActParams {
    /// Puppet id.
    pub puppet: u32,
    /// What it does.
    pub action: PuppetAction,
}

/// An instruction for a puppet (`puppet.act`), tagged by `kind`: `{"kind": "goto", "x": 10.5,
/// "y": 0, "z": -3}`, `{"kind": "stop"}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", from = "ActionWire")]
pub enum PuppetAction {
    /// Walk to a point.
    Goto {
        /// East-west coordinate.
        x: f32,
        /// Height.
        y: f32,
        /// North-south coordinate.
        z: f32,
    },
    /// Stand at a point at once.
    Teleport {
        /// East-west coordinate.
        x: f32,
        /// Height.
        y: f32,
        /// North-south coordinate.
        z: f32,
    },
    /// Turn to a yaw.
    Face {
        /// The yaw, any finite angle.
        yaw_degrees: f32,
    },
    /// Stop walking, attacking and fighting.
    Stop,
    /// Hold the basic attack for a while, swinging where it faces.
    Attack {
        /// How long, [`PUPPET_ATTACK_MIN_SECONDS`] to [`PUPPET_ATTACK_MAX_SECONDS`].
        seconds: f32,
    },
    /// Use a class ability once: without a path, the bar's class ability, struck at once; with
    /// one, the inputs a real client sends for that ability of its bar.
    Ability {
        /// The ability's prefab path, as its bar names it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<PrefabPath>,
        /// Where it aims, `[x, y, z]`; ahead of it when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        aim: Option<[f32; 3]>,
    },
    /// Shoot once where it faces.
    Shoot,
    /// Find the nearest living mob the puppet has seen and fight it, then the next one, until
    /// stopped.
    Fight,
    /// Walk after an entity (a player or a mob), or a player by name.
    Follow {
        /// The entity's id in the puppet's world, or the name a player there is shown under.
        entity: EntityRef,
    },
    /// Spawn mobs beside it, as an admin's `!spawn <mob> <count>`.
    Spawn {
        /// The mob, by its `!spawn` name.
        mob: MobName,
        /// How many, 1 to [`PUPPET_SPAWN_MAX`].
        count: u32,
    },
    /// Remove the spawned mobs of its world, as `!despawn`.
    Despawn,
    /// Bring a floor's Titan beside it, as an admin's `!titan <floor> <difficulty>`.
    Titan {
        /// The floor, from 1.
        floor: u8,
        /// Normal when absent.
        difficulty: TowerDifficulty,
    },
    /// Say a chat line to the real players of its world.
    Say {
        /// The line. trvd never logs it.
        text: ChatText,
        /// The channel; `say` when absent.
        #[serde(default)]
        channel: ChatChannel,
    },
    /// Jump in place.
    Jump,
    /// Play an emote in place.
    Emote {
        /// The emote.
        emote: Emote,
    },
    /// Switch to a class, by its file stem, granting it to the puppet's account first when it
    /// does not own it.
    Class {
        /// The class.
        class: ClassName,
    },
    /// Walk around at random within a radius of the current position, until given another
    /// action.
    Wander {
        /// The radius, in blocks, above 0 and at most [`PUPPET_WANDER_MAX`].
        radius: f32,
    },
    /// Equip the first piece of a prefab it holds, as the client's `EquipItem` does.
    Equip {
        /// The piece's prefab.
        prefab: PrefabPath,
    },
    /// Go to another world, as a world change takes a player there: out of its world, into the
    /// other's at its spawn, keeping its id.
    World {
        /// The world, by id or name.
        world: WorldRef,
    },
    /// Put a style over its gear, at its class and the style's item type, as the collections
    /// window's `Equip (0, name)` does.
    Style {
        /// The style.
        style: StyleName,
    },
    /// Take a style off its gear, as `UnequipAppearanceServer` does.
    Unstyle {
        /// The style.
        style: StyleName,
    },
    /// Put a costume of its class or a secondary skin on, by the skin's stem, as `EquipSkin`
    /// does.
    Costume {
        /// The skin.
        costume: StyleName,
    },
    /// Take a costume or a secondary skin off, as `UnequipSkin` does.
    Uncostume {
        /// The skin.
        costume: StyleName,
    },
    /// Choose a collectable of a kind for its bar (an ally, a mount, ...), as the collections
    /// window's `Equip` does.
    Choose {
        /// The kind.
        collection: CollectionKindName,
        /// The collectable, by its prefab path.
        prefab: PrefabPath,
    },
    /// Take the kind's collectable off its bar, as the collections window's `Unequip` does.
    Unchoose {
        /// The kind.
        collection: CollectionKindName,
        /// The collectable, by its prefab path.
        prefab: PrefabPath,
    },
}

/// The wire form [`PuppetAction`] decodes from. Its actions without arguments are empty structs
/// rather than units because serde ignores the extra members of an internally tagged unit
/// variant: `{"kind": "stop", "x": 1}` is refused like an unknown field elsewhere.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ActionWire {
    Goto {
        x: f32,
        y: f32,
        z: f32,
    },
    Teleport {
        x: f32,
        y: f32,
        z: f32,
    },
    Face {
        yaw_degrees: f32,
    },
    Stop {},
    Attack {
        seconds: f32,
    },
    Ability {
        #[serde(default)]
        path: Option<PrefabPath>,
        #[serde(default)]
        aim: Option<[f32; 3]>,
    },
    Shoot {},
    Fight {},
    Follow {
        entity: EntityRef,
    },
    Spawn {
        mob: MobName,
        count: u32,
    },
    Despawn {},
    Titan {
        floor: u8,
        #[serde(default)]
        difficulty: TowerDifficulty,
    },
    Say {
        text: ChatText,
        #[serde(default)]
        channel: ChatChannel,
    },
    Jump {},
    Emote {
        emote: Emote,
    },
    Class {
        class: ClassName,
    },
    Wander {
        radius: f32,
    },
    Equip {
        prefab: PrefabPath,
    },
    World {
        world: WorldRef,
    },
    Style {
        style: StyleName,
    },
    Unstyle {
        style: StyleName,
    },
    Costume {
        costume: StyleName,
    },
    Uncostume {
        costume: StyleName,
    },
    Choose {
        collection: CollectionKindName,
        prefab: PrefabPath,
    },
    Unchoose {
        collection: CollectionKindName,
        prefab: PrefabPath,
    },
}

impl From<ActionWire> for PuppetAction {
    fn from(wire: ActionWire) -> Self {
        match wire {
            ActionWire::Goto { x, y, z } => Self::Goto { x, y, z },
            ActionWire::Teleport { x, y, z } => Self::Teleport { x, y, z },
            ActionWire::Face { yaw_degrees } => Self::Face { yaw_degrees },
            ActionWire::Stop {} => Self::Stop,
            ActionWire::Attack { seconds } => Self::Attack { seconds },
            ActionWire::Ability { path, aim } => Self::Ability { path, aim },
            ActionWire::Shoot {} => Self::Shoot,
            ActionWire::Fight {} => Self::Fight,
            ActionWire::Follow { entity } => Self::Follow { entity },
            ActionWire::Spawn { mob, count } => Self::Spawn { mob, count },
            ActionWire::Despawn {} => Self::Despawn,
            ActionWire::Titan { floor, difficulty } => Self::Titan { floor, difficulty },
            ActionWire::Say { text, channel } => Self::Say { text, channel },
            ActionWire::Jump {} => Self::Jump,
            ActionWire::Emote { emote } => Self::Emote { emote },
            ActionWire::Class { class } => Self::Class { class },
            ActionWire::Wander { radius } => Self::Wander { radius },
            ActionWire::Equip { prefab } => Self::Equip { prefab },
            ActionWire::World { world } => Self::World { world },
            ActionWire::Style { style } => Self::Style { style },
            ActionWire::Unstyle { style } => Self::Unstyle { style },
            ActionWire::Costume { costume } => Self::Costume { costume },
            ActionWire::Uncostume { costume } => Self::Uncostume { costume },
            ActionWire::Choose { collection, prefab } => Self::Choose { collection, prefab },
            ActionWire::Unchoose { collection, prefab } => Self::Unchoose { collection, prefab },
        }
    }
}

impl PuppetAction {
    /// The action's wire name (`goto`, `stop`, ...).
    pub fn name(&self) -> &'static str {
        match self {
            Self::Goto { .. } => "goto",
            Self::Teleport { .. } => "teleport",
            Self::Face { .. } => "face",
            Self::Stop => "stop",
            Self::Attack { .. } => "attack",
            Self::Ability { .. } => "ability",
            Self::Shoot => "shoot",
            Self::Fight => "fight",
            Self::Follow { .. } => "follow",
            Self::Spawn { .. } => "spawn",
            Self::Despawn => "despawn",
            Self::Titan { .. } => "titan",
            Self::Say { .. } => "say",
            Self::Jump => "jump",
            Self::Emote { .. } => "emote",
            Self::Class { .. } => "class",
            Self::Wander { .. } => "wander",
            Self::Equip { .. } => "equip",
            Self::World { .. } => "world",
            Self::Style { .. } => "style",
            Self::Unstyle { .. } => "unstyle",
            Self::Costume { .. } => "costume",
            Self::Uncostume { .. } => "uncostume",
            Self::Choose { .. } => "choose",
            Self::Unchoose { .. } => "unchoose",
        }
    }

    /// Checks the ranges the types cannot express. Coordinates are finite and within
    /// [`PUPPET_COORDINATE_MAX`] of 0, and the yaw is finite. An attack is
    /// [`PUPPET_ATTACK_MIN_SECONDS`] to [`PUPPET_ATTACK_MAX_SECONDS`], and a spawn is of 1 to
    /// [`PUPPET_SPAWN_MAX`] mobs. A Titan's floor counts from 1. A wander radius is above 0 and
    /// at most [`PUPPET_WANDER_MAX`]. An ability's aim comes only with its path.
    pub fn check(&self) -> Result<(), InvalidValue> {
        match self {
            Self::Ability {
                path: None,
                aim: Some(_),
            } => Err(InvalidValue::new("an aim goes with an ability's path")),
            Self::Goto { x, y, z }
            | Self::Teleport { x, y, z }
            | Self::Ability {
                aim: Some([x, y, z]),
                ..
            } => check_position(&[*x, *y, *z]),
            Self::Face { yaw_degrees } if !yaw_degrees.is_finite() => {
                Err(InvalidValue::new("yaw_degrees must be a finite angle"))
            }
            Self::Attack { seconds }
                if !(PUPPET_ATTACK_MIN_SECONDS..=PUPPET_ATTACK_MAX_SECONDS).contains(seconds) =>
            {
                Err(InvalidValue::new(format!(
                    "seconds must be between {PUPPET_ATTACK_MIN_SECONDS} and \
                     {PUPPET_ATTACK_MAX_SECONDS}"
                )))
            }
            Self::Spawn { count, .. } if !(1..=PUPPET_SPAWN_MAX).contains(count) => Err(
                InvalidValue::new(format!("count must be between 1 and {PUPPET_SPAWN_MAX}")),
            ),
            Self::Titan { floor: 0, .. } => Err(InvalidValue::new("floor must be at least 1")),
            Self::Wander { radius } if !(*radius > 0.0 && *radius <= PUPPET_WANDER_MAX) => {
                Err(InvalidValue::new(format!(
                    "radius must be above 0 and at most {PUPPET_WANDER_MAX}"
                )))
            }
            _ => Ok(()),
        }
    }
}

impl fmt::Display for PuppetAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Parameters of `telemetry.report`; each may be left out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct TelemetryReportParams {
    /// What to report beside the summary.
    pub section: TelemetrySection,
    /// How far back.
    pub window: TelemetryWindow,
    /// With `calls`, also the calls the client can send that the window never saw.
    pub all: bool,
    /// With `calls`, only the calls trvd left unanswered.
    pub unanswered: bool,
}

/// The part of `telemetry.report` asked for, beside its summary.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetrySection {
    /// The summary alone.
    #[default]
    Summary,
    /// Client calls and the requests the client waits on.
    Calls,
    /// Potential issues and their samples.
    Issues,
    /// Use counts and histograms.
    Usage,
}

impl TelemetrySection {
    /// Its name on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Self::Summary => "summary",
            Self::Calls => "calls",
            Self::Issues => "issues",
            Self::Usage => "usage",
        }
    }
}

/// How far back `telemetry.report` reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TelemetryWindow {
    /// The last hour.
    #[serde(rename = "1h")]
    Hour,
    /// The last day.
    #[default]
    #[serde(rename = "24h")]
    Day,
    /// The last week.
    #[serde(rename = "7d")]
    Week,
    /// The last 30 days.
    #[serde(rename = "30d")]
    Month,
    /// Everything kept.
    #[serde(rename = "all")]
    All,
}

impl TelemetryWindow {
    /// Its name on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Self::Hour => "1h",
            Self::Day => "24h",
            Self::Week => "7d",
            Self::Month => "30d",
            Self::All => "all",
        }
    }

    /// Its length in seconds; `None` for everything.
    pub fn seconds(self) -> Option<u64> {
        match self {
            Self::Hour => Some(3_600),
            Self::Day => Some(86_400),
            Self::Week => Some(7 * 86_400),
            Self::Month => Some(30 * 86_400),
            Self::All => None,
        }
    }
}

/// Parameters of `telemetry.export`; the window may be left out (the last week).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelemetryExportParams {
    /// How far back.
    #[serde(default = "TelemetryExportParams::default_window")]
    pub window: TelemetryWindow,
}

impl TelemetryExportParams {
    fn default_window() -> TelemetryWindow {
        TelemetryWindow::Week
    }
}

impl Default for TelemetryExportParams {
    fn default() -> Self {
        Self {
            window: Self::default_window(),
        }
    }
}

/// Parameters of `audit.tail`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditTailParams {
    /// Number of rows, 1 to [`AUDIT_TAIL_MAX`].
    pub n: u32,
    /// Only rows whose action starts with this prefix (e.g. `import.`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_prefix: Option<String>,
}

impl Request {
    /// The method name as it appears on the wire (one of [`METHODS`]).
    pub fn method(&self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::ServerMetrics => "server.metrics",
            Self::ServerNet => "server.net",
            Self::TelemetryReport(_) => "telemetry.report",
            Self::TelemetryExport(_) => "telemetry.export",
            Self::AccountList => "account.list",
            Self::AccountAllow(_) => "account.allow",
            Self::AccountDeny(_) => "account.deny",
            Self::AccountPending => "account.pending",
            Self::AccountAllowPending(_) => "account.allow_pending",
            Self::AccountResetProfile(_) => "account.reset_profile",
            Self::ImportStatus(_) => "import.status",
            Self::ImportArm(_) => "import.arm",
            Self::ImportCancel(_) => "import.cancel",
            Self::ImportApply(_) => "import.apply",
            Self::ImportSkip(_) => "import.skip",
            Self::WorldList => "world.list",
            Self::WorldCreate(_) => "world.create",
            Self::WorldReset(_) => "world.reset",
            Self::WorldProtect(_) => "world.protect",
            Self::WorldUnprotect(_) => "world.unprotect",
            Self::WorldAreas(_) => "world.areas",
            Self::WorldPvp(_) => "world.pvp",
            Self::WorldProtection(_) => "world.protection",
            Self::WorldAssign(_) => "world.assign",
            Self::WorldTp(_) => "world.tp",
            Self::WorldZone(_) => "world.zone",
            Self::WorldDungeons(_) => "world.dungeons",
            Self::WorldDungeonPlace(_) => "world.dungeon_place",
            Self::WorldPlaceObject(_) => "world.place_object",
            Self::WorldRegen(_) => "world.regen",
            Self::PuppetAdd(_) => "puppet.add",
            Self::PuppetList => "puppet.list",
            Self::PuppetStatus(_) => "puppet.status",
            Self::PuppetAct(_) => "puppet.act",
            Self::PuppetRemove(_) => "puppet.remove",
            Self::BenchSet(_) => "bench.set",
            Self::BenchShow(_) => "bench.show",
            Self::BenchStop => "bench.stop",
            Self::InventoryGrant(_) => "inventory.grant",
            Self::InventoryRemove(_) => "inventory.remove",
            Self::InventoryList(_) => "inventory.list",
            Self::GearGrant(_) => "gear.grant",
            Self::GearRestat(_) => "gear.restat",
            Self::GemGrant(_) => "gem.grant",
            Self::XpGrant(_) => "xp.grant",
            Self::LevelSet(_) => "level.set",
            Self::SubclassSet(_) => "subclass.set",
            Self::ProgressionShow(_) => "progression.show",
            Self::ProgressionSet(_) => "progression.set",
            Self::MasteryGrant(_) => "mastery.grant",
            Self::MasterySet(_) => "mastery.set",
            Self::AccountPrivilege(_) => "account.privilege",
            Self::AccountNameStyle(_) => "account.name_style",
            Self::AccountNameStyleCheck(_) => "account.name_style_check",
            Self::AccountNameStyleSet(_) => "account.name_style_set",
            Self::AccountCollections(_) => "account.collections",
            Self::WalletGrant(_) => "wallet.grant",
            Self::StoreGrant(_) => "store.grant",
            Self::ClaimsList(_) => "claims.list",
            Self::ClaimsGrant(_) => "claims.grant",
            Self::MetricsShow(_) => "metrics.show",
            Self::MetricsSet(_) => "metrics.set",
            Self::BadgesList(_) => "badges.list",
            Self::BadgesGrant(_) => "badges.grant",
            Self::TitlesList(_) => "titles.list",
            Self::TitlesGrant(_) => "titles.grant",
            Self::AdventuresShow(_) => "adventures.show",
            Self::AdventuresGrant(_) => "adventures.grant",
            Self::AdventuresComplete(_) => "adventures.complete",
            Self::GoldenThreadShow(_) => "goldenthread.show",
            Self::GoldenThreadSet(_) => "goldenthread.set",
            Self::GoldenThreadReset(_) => "goldenthread.reset",
            Self::BoardsShow(_) => "boards.show",
            Self::BoardsClear(_) => "boards.clear",
            Self::DailySet(_) => "daily.set",
            Self::TomeSet(_) => "tome.set",
            Self::RestedSet(_) => "rested.set",
            Self::ChallengeShow => "challenge.show",
            Self::ChallengeStart(_) => "challenge.start",
            Self::ChallengeStop => "challenge.stop",
            Self::PvpOpen(_) => "pvp.open",
            Self::PvpShow => "pvp.show",
            Self::CollectionGrant(_) => "collection.grant",
            Self::CollectionRemove(_) => "collection.remove",
            Self::CollectionList(_) => "collection.list",
            Self::ItemSearch(_) => "item.search",
            Self::NameSearch(_) => "name.search",
            Self::AuditTail(_) => "audit.tail",
            Self::MobList => "mob.list",
            Self::MobSpawn(_) => "mob.spawn",
            Self::MobTitan(_) => "mob.titan",
            Self::MobDespawn(_) => "mob.despawn",
            Self::MobKill(_) => "mob.kill",
            Self::TowerRun(_) => "tower.run",
            Self::PlayerWhere(_) => "player.where",
            Self::CornerstoneImport(_) => "cornerstone.import",
            Self::CornerstonePocket(_) => "cornerstone.pocket",
            Self::GardenList(_) => "garden.list",
            Self::GardenAge(_) => "garden.age",
            Self::CraftingSkill(_) => "crafting.skill",
            Self::TradeList => "trade.list",
            Self::MarketList(_) => "market.list",
            Self::MarketCancel(_) => "market.cancel",
            Self::ServerReload => "server.reload",
            Self::AccountSnapshots(_) => "account.snapshots",
            Self::AccountRestore(_) => "account.restore",
            Self::AccountExport(_) => "account.export",
            Self::AccountDelete(_) => "account.delete",
            Self::EconomyFlow(_) => "economy.flow",
            Self::TradeHistory(_) => "trade.history",
            Self::ClaimsGrantAll(_) => "claims.grant_all",
            Self::ClubList => "club.list",
            Self::ClubShow(_) => "club.show",
            Self::ClubChests(_) => "club.chests",
            Self::ClubChestRemove(_) => "club.chest_remove",
            Self::ClubDisband(_) => "club.disband",
            Self::ClubDetached => "club.detached",
            Self::ClubRestore(_) => "club.restore",
            Self::ClubPurge(_) => "club.purge",
            Self::ClubImport(_) => "club.import",
            Self::AuthTicket(_) => "auth.ticket",
            Self::AuthRevoke(_) => "auth.revoke",
            Self::AuthStatus => "auth.status",
            Self::AuthSignup(_) => "auth.signup",
            Self::MailSet(_) => "mail.set",
            Self::MailTest(_) => "mail.test",
            Self::MailConfirm(_) => "mail.confirm",
            Self::CaptchaSet(_) => "captcha.set",
            Self::AccountEmail(_) => "account.email",
            Self::AuthTwoFactor(_) => "auth.two_factor",
            Self::AccountTwoFactorOff(_) => "account.two_factor_off",
            Self::FeatureList => "feature.list",
            Self::FeatureSet(_) => "feature.set",
            Self::ApiStatus => "api.status",
            Self::ApiSet(_) => "api.set",
            Self::ApiAppAdd(_) => "api.app_add",
            Self::ApiAppEdit(_) => "api.app_edit",
            Self::ApiAppSwitch(_) => "api.app_switch",
            Self::ApiAppLimit(_) => "api.app_limit",
            Self::ApiAppSecret(_) => "api.app_secret",
            Self::ApiAppRemove(_) => "api.app_remove",
            Self::ApiAppUsage(_) => "api.app_usage",
            Self::AuthSessions(_) => "auth.sessions",
            Self::InviteCreate(_) => "invite.create",
            Self::InviteList => "invite.list",
            Self::InviteReward => "invite.reward",
            Self::InviteRewardSet(_) => "invite.reward_set",
            Self::InviteRevoke(_) => "invite.revoke",
            Self::RedeemCreate(_) => "redeem.create",
            Self::AccountSetupCode(_) => "account.setup_code",
            Self::AccountBan(_) => "account.ban",
            Self::AccountUnban(_) => "account.unban",
            Self::AccountMute(_) => "account.mute",
            Self::AccountUnmute(_) => "account.unmute",
            Self::AccountSanctions(_) => "account.sanctions",
            Self::SessionKick(_) => "session.kick",
            Self::ReportsList(_) => "reports.list",
            Self::ReportsResolve(_) => "reports.resolve",
            Self::BugsList(_) => "bugs.list",
            Self::BugsShow(_) => "bugs.show",
            Self::BugsSet(_) => "bugs.set",
            Self::BugsDelete(_) => "bugs.delete",
            Self::WatchList(_) => "watch.list",
            Self::WatchShow(_) => "watch.show",
            Self::WatchGains(_) => "watch.gains",
            Self::WatchReview(_) => "watch.review",
            Self::ServerSay(_) => "server.say",
            Self::ServerMotd(_) => "server.motd",
            Self::ServerWelcome(_) => "server.welcome",
            Self::ServerNotice(_) => "server.notice",
            Self::SitePages => "site.pages",
            Self::SitePageSet(_) => "site.page_set",
            Self::SiteTheme(_) => "site.theme",
            Self::SiteDiscordApp(_) => "site.discord_app",
            Self::SiteNextBuild(_) => "site.next_build",
            Self::SiteChatLinks(_) => "site.chat_links",
            Self::SiteLauncherColours(_) => "site.launcher_colours",
            Self::NetworkShow => "network.show",
            Self::NetworkSet(_) => "network.set",
            Self::DataFiles => "data.files",
            Self::DataShow(_) => "data.show",
            Self::DataCheck(_) => "data.check",
            Self::DataSave(_) => "data.save",
            Self::DataRestore(_) => "data.restore",
            Self::ModsBanned => "mods.banned",
            Self::ModsBan(_) => "mods.ban",
            Self::ModsAllow(_) => "mods.allow",
            Self::NewsList => "news.list",
            Self::NewsSave(_) => "news.save",
            Self::NewsDelete(_) => "news.delete",
            Self::UpdatesList => "updates.list",
            Self::UpdatesSave(_) => "updates.save",
            Self::UpdatesDelete(_) => "updates.delete",
            Self::ServerBanner(_) => "server.banner",
            Self::ServerLock(_) => "server.lock",
            Self::ServerShutdown(_) => "server.shutdown",
            Self::ServerState => "server.state",
            Self::ServerBackup => "server.backup",
            Self::AccountRename(_) => "account.rename",
            Self::AccountReclaimNames(_) => "account.reclaim_names",
            Self::AdminRole => "admin.role",
            Self::AccountRecord(_) => "account.record",
            Self::AccountNote(_) => "account.note",
            Self::AccountTradeBlock(_) => "account.trade_block",
            Self::AccountTradeUnblock(_) => "account.trade_unblock",
            Self::AccessDeny(_) => "access.deny",
            Self::AccessUndeny(_) => "access.undeny",
            Self::AccessDenied(_) => "access.denied",
            Self::PlayerCommand(_) => "player.command",
            Self::ServerHistory(_) => "server.history",
            Self::AccountTimeline(_) => "account.timeline",
            Self::AccountSignIns(_) => "account.sign_ins",
            Self::AppealsList(_) => "appeals.list",
            Self::AppealsAnswer(_) => "appeals.answer",
            Self::EconomyWatch(_) => "economy.watch",
            Self::ApiRequests(_) => "api.requests",
            Self::ApiRequestAnswer(_) => "api.request_answer",
            Self::ApiAppVerify(_) => "api.app_verify",
            Self::ApiOpenIdKey(_) => "api.openid_key",
            Self::ScheduleList => "schedule.list",
            Self::ScheduleSave(_) => "schedule.save",
            Self::SchedulePause(_) => "schedule.pause",
            Self::ScheduleDelete(_) => "schedule.delete",
            Self::MailPreview(_) => "mail.preview",
            Self::MailSend(_) => "mail.send",
            Self::MailMailings => "mail.mailings",
            Self::MailStop(_) => "mail.stop",
            Self::WatchLinks(_) => "watch.links",
            Self::WebhookList => "webhook.list",
            Self::WebhookSave(_) => "webhook.save",
            Self::WebhookSecret(_) => "webhook.secret",
            Self::WebhookSwitch(_) => "webhook.switch",
            Self::WebhookTest(_) => "webhook.test",
            Self::WebhookDelete(_) => "webhook.delete",
            Self::WorldMap(_) => "world.map",
            Self::WorldMapLinks => "world.map_links",
            Self::WorldMapLink(_) => "world.map_link",
            Self::WorldMapEnd(_) => "world.map_end",
            Self::GoalsList => "goals.list",
            Self::GoalsSave(_) => "goals.save",
            Self::GoalsDelete(_) => "goals.delete",
            Self::ShowcaseList(_) => "showcase.list",
            Self::ShowcasePicture(_) => "showcase.picture",
            Self::ShowcaseOpen(_) => "showcase.open",
            Self::ShowcaseClose(_) => "showcase.close",
            Self::ShowcaseDecide(_) => "showcase.decide",
            Self::SignupsNumbers => "signups.numbers",
            Self::AccountAbout(_) => "account.about",
            Self::ServerHealth(_) => "server.health",
            Self::BackupsRead(_) => "backups.read",
            Self::BackupsOpen(_) => "backups.open",
            Self::BackupsList => "backups.list",
            Self::ApprovalsRefuse(_) => "approvals.refuse",
            Self::ApprovalsAgree(_) => "approvals.agree",
            Self::ApprovalsList => "approvals.list",
            Self::AdminsSecond(_) => "admins.second",
            Self::AdminsRemove(_) => "admins.remove",
            Self::AdminsSet(_) => "admins.set",
            Self::AdminsAdd(_) => "admins.add",
            Self::AdminsList => "admins.list",
            Self::SanctionsLift(_) => "sanctions.lift",
            Self::SanctionsList => "sanctions.list",
        }
    }

    /// Whether the request changes state and must therefore be audited. A dry-run
    /// `import.apply` does not; the puppet methods other than `puppet.list` and `puppet.status`
    /// do, although puppets live in memory only, since they change what a live world holds.
    pub fn is_mutating(&self) -> bool {
        match self {
            Self::Status
            | Self::ServerMetrics
            | Self::ServerNet
            | Self::AdminRole
            | Self::AccountRecord(_)
            | Self::AccessDenied(_)
            | Self::AccountSanctions(_)
            | Self::ReportsList(_)
            | Self::BugsList(_)
            | Self::BugsShow(_)
            | Self::WatchList(_)
            | Self::WatchShow(_)
            | Self::WatchGains(_)
            | Self::ServerState
            | Self::SitePages
            | Self::ModsBanned
            | Self::NewsList
            | Self::UpdatesList
            | Self::TelemetryReport(_)
            | Self::TelemetryExport(_)
            | Self::AccountList
            | Self::AccountPending
            | Self::ImportStatus(_)
            | Self::WorldList
            | Self::WorldAreas(_)
            | Self::WorldZone(_)
            | Self::WorldDungeons(_)
            | Self::PuppetList
            | Self::PuppetStatus(_)
            | Self::BenchShow(_)
            | Self::InventoryList(_)
            | Self::CollectionList(_)
            | Self::ItemSearch(_)
            | Self::NameSearch(_)
            | Self::AuditTail(_)
            | Self::MobList
            | Self::PlayerWhere(_)
            | Self::GardenList(_)
            | Self::ClaimsList(_)
            | Self::ProgressionShow(_)
            | Self::MetricsShow(_)
            | Self::BadgesList(_)
            | Self::TitlesList(_)
            | Self::AdventuresShow(_)
            | Self::GoldenThreadShow(_)
            | Self::BoardsShow(_)
            | Self::ChallengeShow
            | Self::PvpShow
            | Self::TradeList
            | Self::MarketList(_)
            | Self::AccountSnapshots(_)
            | Self::AccountExport(_)
            | Self::EconomyFlow(_)
            | Self::TradeHistory(_)
            | Self::ClubList
            | Self::ClubShow(_)
            | Self::ClubChests(_)
            | Self::ClubDetached
            | Self::AuthStatus
            | Self::ApiStatus
            | Self::FeatureList
            | Self::ApiAppUsage(_)
            | Self::AccountEmail(_)
            | Self::AccountNameStyle(_)
            | Self::AccountNameStyleCheck(_)
            | Self::AuthSessions(_)
            | Self::SanctionsList
            | Self::AdminsList
            | Self::ApprovalsList
            | Self::BackupsList
            | Self::BackupsRead(_)
            | Self::ServerHealth(_)
            | Self::AccountAbout(_)
            | Self::ServerHistory(_)
            | Self::AccountTimeline(_)
            | Self::AccountSignIns(_)
            | Self::AppealsList(_)
            | Self::EconomyWatch(_)
            | Self::WebhookList
            | Self::NetworkShow
            | Self::DataFiles
            | Self::DataShow(_)
            | Self::DataCheck(_)
            | Self::WorldMap(_)
            | Self::WorldMapLinks
            | Self::GoalsList
            | Self::ShowcaseList(_)
            | Self::ShowcasePicture(_)
            | Self::WatchLinks(_)
            | Self::MailMailings
            | Self::MailPreview(_)
            | Self::ScheduleList
            | Self::ApiRequests(_)
            | Self::SignupsNumbers
            | Self::InviteReward
            | Self::InviteList => false,
            Self::ImportApply(params) => !params.dry_run,
            Self::GearRestat(params) => params.apply,
            Self::AccountAllow(_)
            | Self::AppealsAnswer(_)
            | Self::ApiRequestAnswer(_)
            | Self::ApiAppVerify(_)
            | Self::ApiOpenIdKey(_)
            | Self::GoalsSave(_)
            | Self::GoalsDelete(_)
            | Self::ShowcaseOpen(_)
            | Self::ShowcaseClose(_)
            | Self::ShowcaseDecide(_)
            | Self::WebhookDelete(_)
            | Self::WorldMapLink(_)
            | Self::WorldMapEnd(_)
            | Self::WebhookTest(_)
            | Self::WebhookSwitch(_)
            | Self::WebhookSecret(_)
            | Self::WebhookSave(_)
            | Self::MailStop(_)
            | Self::MailSend(_)
            | Self::ScheduleDelete(_)
            | Self::SchedulePause(_)
            | Self::ScheduleSave(_)
            | Self::AccountDeny(_)
            | Self::AccountAllowPending(_)
            | Self::AccountResetProfile(_)
            | Self::ImportArm(_)
            | Self::ImportCancel(_)
            | Self::ImportSkip(_)
            | Self::WorldCreate(_)
            | Self::WorldReset(_)
            | Self::WorldProtect(_)
            | Self::WorldUnprotect(_)
            | Self::WorldPvp(_)
            | Self::WorldProtection(_)
            | Self::WorldAssign(_)
            | Self::WorldTp(_)
            | Self::WorldDungeonPlace(_)
            | Self::WorldPlaceObject(_)
            | Self::WorldRegen(_)
            | Self::PuppetAdd(_)
            | Self::PuppetAct(_)
            | Self::PuppetRemove(_)
            | Self::BenchSet(_)
            | Self::BenchStop
            | Self::InventoryGrant(_)
            | Self::InventoryRemove(_)
            | Self::GearGrant(_)
            | Self::GemGrant(_)
            | Self::XpGrant(_)
            | Self::LevelSet(_)
            | Self::SubclassSet(_)
            | Self::ProgressionSet(_)
            | Self::MasteryGrant(_)
            | Self::MasterySet(_)
            | Self::AccountPrivilege(_)
            | Self::AccountCollections(_)
            | Self::AccountNameStyleSet(_)
            | Self::WalletGrant(_)
            | Self::StoreGrant(_)
            | Self::ClaimsGrant(_)
            | Self::ClaimsGrantAll(_)
            | Self::ServerReload
            | Self::AccountRestore(_)
            | Self::AccountDelete(_)
            | Self::MetricsSet(_)
            | Self::BadgesGrant(_)
            | Self::TitlesGrant(_)
            | Self::AdventuresGrant(_)
            | Self::AdventuresComplete(_)
            | Self::GoldenThreadSet(_)
            | Self::GoldenThreadReset(_)
            | Self::BoardsClear(_)
            | Self::DailySet(_)
            | Self::TomeSet(_)
            | Self::RestedSet(_)
            | Self::ChallengeStart(_)
            | Self::ChallengeStop
            | Self::PvpOpen(_)
            | Self::CollectionGrant(_)
            | Self::CollectionRemove(_)
            | Self::MobSpawn(_)
            | Self::MobTitan(_)
            | Self::MobDespawn(_)
            | Self::MobKill(_)
            | Self::TowerRun(_)
            | Self::CornerstoneImport(_)
            | Self::CornerstonePocket(_)
            | Self::GardenAge(_)
            | Self::CraftingSkill(_)
            | Self::MarketCancel(_)
            | Self::ClubDisband(_)
            | Self::ClubChestRemove(_)
            | Self::ClubRestore(_)
            | Self::ClubPurge(_)
            | Self::ClubImport(_)
            | Self::AuthTicket(_)
            | Self::AuthRevoke(_)
            | Self::AuthSignup(_)
            | Self::MailSet(_)
            | Self::MailTest(_)
            | Self::MailConfirm(_)
            | Self::CaptchaSet(_)
            | Self::AuthTwoFactor(_)
            | Self::AccountTwoFactorOff(_)
            | Self::ApiSet(_)
            | Self::FeatureSet(_)
            | Self::ApiAppAdd(_)
            | Self::ApiAppEdit(_)
            | Self::ApiAppSwitch(_)
            | Self::ApiAppLimit(_)
            | Self::ApiAppSecret(_)
            | Self::ApiAppRemove(_)
            | Self::InviteCreate(_)
            | Self::InviteRevoke(_)
            | Self::InviteRewardSet(_)
            | Self::RedeemCreate(_)
            | Self::AccountSetupCode(_)
            | Self::AccountBan(_)
            | Self::AccountUnban(_)
            | Self::AccountMute(_)
            | Self::AccountUnmute(_)
            | Self::SessionKick(_)
            | Self::ReportsResolve(_)
            | Self::BugsSet(_)
            | Self::BugsDelete(_)
            | Self::WatchReview(_)
            | Self::ServerSay(_)
            | Self::ServerMotd(_)
            | Self::ServerWelcome(_)
            | Self::ServerNotice(_)
            | Self::SitePageSet(_)
            | Self::SiteTheme(_)
            | Self::SiteDiscordApp(_)
            | Self::SiteNextBuild(_)
            | Self::SiteChatLinks(_)
            | Self::SiteLauncherColours(_)
            | Self::NetworkSet(_)
            | Self::DataSave(_)
            | Self::DataRestore(_)
            | Self::ModsBan(_)
            | Self::ModsAllow(_)
            | Self::NewsSave(_)
            | Self::NewsDelete(_)
            | Self::UpdatesSave(_)
            | Self::UpdatesDelete(_)
            | Self::ServerBanner(_)
            | Self::ServerLock(_)
            | Self::ServerShutdown(_)
            | Self::ServerBackup
            | Self::AccountRename(_)
            | Self::AccountReclaimNames(_)
            | Self::AccountNote(_)
            | Self::AccountTradeBlock(_)
            | Self::AccountTradeUnblock(_)
            | Self::AccessDeny(_)
            | Self::AccessUndeny(_)
            | Self::SanctionsLift(_)
            | Self::AdminsAdd(_)
            | Self::AdminsSet(_)
            | Self::AdminsRemove(_)
            | Self::AdminsSecond(_)
            | Self::ApprovalsAgree(_)
            | Self::ApprovalsRefuse(_)
            | Self::BackupsOpen(_)
            | Self::PlayerCommand(_) => true,
        }
    }

    /// Checks the rules the parameter types cannot express: the `confirm: true` guards, the
    /// ranges of counts, levels, tiers and amounts (the `*_MAX` constants), short printable
    /// labels, and [`PuppetAction::check`].
    pub fn validate(&self) -> Result<(), AdminError> {
        let checked = match self {
            Self::AccountRename(params) if params.name.is_some() == params.next_login => Err(
                InvalidValue::new("account.rename takes a name or next_login, one of the two"),
            ),
            Self::AccountReclaimNames(ReclaimParams {
                days: Some(days), ..
            }) if *days < RECLAIM_DAYS_MIN => Err(InvalidValue::new(format!(
                "days must be at least {RECLAIM_DAYS_MIN}"
            ))),
            Self::AccountBan(BanParams {
                told: Some(told), ..
            })
            | Self::AccountTradeBlock(BanParams {
                told: Some(told), ..
            }) if check_reason("told", told).is_err() => check_reason("told", told),
            Self::AppealsAnswer(params) => check_reply(&params.text),
            Self::ScheduleSave(params) => params.check(),
            Self::WebhookSave(params) => params.check(),
            Self::NetworkSet(card) => card.check(),
            Self::DataCheck(params) => crate::data_files::check_text(&params.text),
            Self::DataSave(params) => crate::data_files::check_text(&params.text),
            Self::DataRestore(params) if params.to == crate::data_files::DataText::Current => {
                Err(InvalidValue::new("to is builtin or before"))
            }
            Self::UpdatesSave(params) => params.check(),
            Self::WorldMapLink(params) => params.check(),
            Self::GoalsSave(params) => params.check(),
            Self::ShowcaseOpen(params) => params.check(),
            Self::ShowcaseDecide(params) => params.check(),
            Self::MailPreview(params) => params.check(),
            Self::MailSend(params) => params.check(),
            Self::ApiRequestAnswer(crate::app_requests::ApiRequestAnswerParams {
                text: Some(text),
                ..
            }) if text.trim().is_empty()
                || text.chars().count() > crate::app_requests::REQUEST_REPLY_MAX
                || text.chars().any(char::is_control) =>
            {
                Err(InvalidValue::new(format!(
                    "a reply is 1 to {} characters, on one line",
                    crate::app_requests::REQUEST_REPLY_MAX
                )))
            }
            Self::AccountBan(BanParams {
                reason, minutes, ..
            })
            | Self::AccountTradeBlock(BanParams {
                reason, minutes, ..
            })
            | Self::AccountMute(MuteParams {
                reason, minutes, ..
            }) => check_sanction(reason, *minutes),
            Self::AccountNote(params) => check_note(&params.text),
            Self::ServerWelcome(params) => params.texts().map(drop),
            Self::ServerBanner(params) if params.picture.is_none() && params.link.is_some() => Err(
                InvalidValue::new("server.banner takes a link only with a picture"),
            ),
            Self::AccessDeny(params) if params.network.is_some() == params.account.is_some() => {
                Err(InvalidValue::new(
                    "access.deny takes a network or an account, one of the two",
                ))
            }
            Self::AccessDeny(params) => params
                .network
                .as_deref()
                .map_or(Ok(()), check_network)
                .and_then(|()| check_sanction(&params.reason, params.minutes)),
            Self::PlayerCommand(params) if !params.line.as_str().starts_with('!') => Err(
                InvalidValue::new("a command line starts with '!' (!help lists them)"),
            ),
            Self::ReportsResolve(params) => check_reason("outcome", &params.outcome),
            Self::AccountTimeline(crate::timeline::TimelineParams {
                limit: Some(limit), ..
            })
            | Self::AccountSignIns(crate::timeline::SignInsParams {
                limit: Some(limit), ..
            }) if !(1..=crate::timeline::TIMELINE_MAX).contains(limit) => Err(InvalidValue::new(
                format!("limit must be 1 to {}", crate::timeline::TIMELINE_MAX),
            )),
            Self::EconomyWatch(params)
                if !(1..=crate::money::MONEY_DAYS_MAX).contains(&params.days) =>
            {
                Err(InvalidValue::new(format!(
                    "days must be 1 to {}",
                    crate::money::MONEY_DAYS_MAX
                )))
            }
            Self::ServerHistory(params)
                if !(1..=crate::HISTORY_DAYS_MAX).contains(&params.days) =>
            {
                Err(InvalidValue::new(format!(
                    "days must be 1 to {}",
                    crate::HISTORY_DAYS_MAX
                )))
            }
            Self::AdminsSet(params) if params.name.is_none() && params.role.is_none() => {
                Err(InvalidValue::new("admins.set takes a name or a role"))
            }
            Self::WatchList(WatchListParams { days, .. })
            | Self::WatchShow(WatchShowParams { days, .. })
            | Self::WatchGains(WatchGainsParams { days, .. })
                if !(1..=WATCH_DAYS_MAX).contains(days) =>
            {
                Err(InvalidValue::new(format!(
                    "days must be 1 to {WATCH_DAYS_MAX}"
                )))
            }
            Self::WatchGains(params) if !(1..=WATCH_GAINS_MAX).contains(&params.limit) => Err(
                InvalidValue::new(format!("limit must be 1 to {WATCH_GAINS_MAX}")),
            ),
            Self::WatchReview(params)
                if params.note.chars().count() > WATCH_NOTE_MAX
                    || params.note.chars().any(char::is_control) =>
            {
                Err(InvalidValue::new(format!(
                    "a note holds at most {WATCH_NOTE_MAX} characters, none of them control characters"
                )))
            }
            Self::ServerShutdown(params)
                if params.cancel && (params.seconds.is_some() || params.restart) =>
            {
                Err(InvalidValue::new(
                    "server.shutdown with cancel takes no seconds or restart",
                ))
            }
            Self::ServerShutdown(ShutdownParams {
                seconds: Some(seconds),
                ..
            }) if *seconds > SHUTDOWN_SECONDS_MAX => Err(InvalidValue::new(format!(
                "seconds must be 0 to {SHUTDOWN_SECONDS_MAX}"
            ))),
            Self::WorldReset(params) if !params.confirm => {
                Err(InvalidValue::new("world.reset requires \"confirm\": true"))
            }
            Self::WorldRegen(params) if !params.confirm => {
                Err(InvalidValue::new("world.regen requires \"confirm\": true"))
            }
            Self::WorldPlaceObject(params) if params.rotation.is_some_and(|r| r > 3) => {
                Err(InvalidValue::new("rotation must be 0 to 3 quarter turns"))
            }
            Self::CornerstoneImport(params)
                if params.slot.is_some_and(|slot| slot >= CORNERSTONE_SLOTS) =>
            {
                Err(InvalidValue::new("slot must be 0 to 4"))
            }
            Self::CornerstoneImport(params) => check_free_text("name", &params.name),
            Self::CornerstonePocket(params)
                if params.slot.is_some_and(|slot| slot >= CORNERSTONE_SLOTS) =>
            {
                Err(InvalidValue::new("slot must be 0 to 4"))
            }
            Self::CornerstonePocket(params)
                if params.action == PocketAction::Enter && params.slot.is_none() =>
            {
                Err(InvalidValue::new("enter names a slot"))
            }
            Self::TowerRun(params)
                if params.kit.is_empty()
                    || params.kit.len() > KIT_NAME_MAX
                    || !params
                        .kit
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_') =>
            {
                Err(InvalidValue::new(format!(
                    "kit must be 1 to {KIT_NAME_MAX} letters, digits or '_'"
                )))
            }
            Self::WorldDungeonPlace(params)
                if params.kit.len() > KIT_NAME_MAX
                    || !params
                        .kit
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-./".contains(&b))
                    || params
                        .kit
                        .split('/')
                        .any(|part| part.bytes().all(|b| b == b'.')) =>
            {
                Err(InvalidValue::new(format!(
                    "kit must be 1 to {KIT_NAME_MAX} letters, digits, '_', '-', '.' or '/' \
                     between names"
                )))
            }
            Self::InviteCreate(params) if !(1..=INVITE_USES_MAX).contains(&params.uses) => Err(
                InvalidValue::new(format!("uses must be 1 to {INVITE_USES_MAX}")),
            ),
            Self::InviteCreate(InviteCreateParams {
                days: Some(days), ..
            })
            | Self::AccountSetupCode(SetupCodeParams {
                days: Some(days), ..
            }) if !(1..=CODE_DAYS_MAX).contains(days) => Err(InvalidValue::new(format!(
                "days must be 1 to {CODE_DAYS_MAX}"
            ))),
            Self::InviteCreate(InviteCreateParams {
                note: Some(note), ..
            }) if note.chars().count() > INVITE_NOTE_MAX => Err(InvalidValue::new(format!(
                "a note is at most {INVITE_NOTE_MAX} characters"
            ))),
            Self::InviteCreate(InviteCreateParams {
                note: Some(note), ..
            }) => check_free_text("note", note),
            Self::AuthSignup(AuthSignupParams {
                mode: None,
                approval: None,
                web: None,
            }) => Err(InvalidValue::new(
                "auth.signup needs a mode, approval or web",
            )),
            Self::AuthSignup(AuthSignupParams {
                mode: Some(SignupMode::Open),
                web: Some(false),
                ..
            }) => Err(InvalidValue::new("open sign-up is on the web page alone")),
            Self::MailSet(params) => params.check(),
            Self::ApiAppAdd(params) => params.check(),
            Self::ApiAppEdit(params) => params.check(),
            Self::ApiAppLimit(params) => params.check(),
            Self::ApiAppSecret(params) => params.check(),
            Self::ApiAppUsage(params) => params.check(),
            Self::CaptchaSet(params) if params.site_key.is_none() && params.secret.is_some() => {
                Err(InvalidValue::new("captcha.set needs a site key"))
            }
            Self::ImportSkip(params) if !params.confirm => {
                Err(InvalidValue::new("import.skip requires \"confirm\": true"))
            }
            Self::AccountResetProfile(params) if !params.confirm => Err(InvalidValue::new(
                "account.reset_profile requires \"confirm\": true",
            )),
            Self::AccountRestore(params) if !params.confirm => Err(InvalidValue::new(
                "account.restore requires \"confirm\": true",
            )),
            Self::AccountDelete(params) if !params.confirm => Err(InvalidValue::new(
                "account.delete requires \"confirm\": true",
            )),
            Self::EconomyFlow(params) => params.check(),
            Self::BenchSet(params) => params.check(),
            Self::BenchShow(params) => params.check(),
            Self::TradeHistory(params) => params.check(),
            Self::ClaimsGrantAll(params) => params.check(),
            Self::RedeemCreate(params) => params.check(),
            Self::InviteRewardSet(params) => params.check(),
            Self::WorldCreate(params)
                if matches!(
                    params.kind,
                    WorldKind::Run
                        | WorldKind::TowerLobby
                        | WorldKind::Club
                        | WorldKind::SkyRealm
                        | WorldKind::GeodeHub
                        | WorldKind::Tutorial
                        | WorldKind::GeodeCave
                ) =>
            {
                Err(InvalidValue::new(
                    "run, tower_lobby, club, sky_realm, geode_hub, tutorial and geode_cave worlds are trvd's own",
                ))
            }
            Self::WorldCreate(params) => match (&params.name, params.tier) {
                (Some(_), None) => Ok(()),
                (None, Some(tier)) if tier > WORLD_TIER_MAX => Err(InvalidValue::new(format!(
                    "tier must be between 0 and {WORLD_TIER_MAX}"
                ))),
                (None, Some(_)) if params.kind != WorldKind::Adventure => {
                    Err(InvalidValue::new("a world of a tier is an adventure world"))
                }
                (None, Some(_)) => Ok(()),
                (Some(_), Some(_)) => Err(InvalidValue::new(
                    "a world of a tier takes its tier's name: give a name or a tier, not both",
                )),
                (None, None) => Err(InvalidValue::new("a world needs a name or a tier")),
            },
            Self::WorldProtect(WorldProtectParams {
                label: Some(label), ..
            }) => check_free_text("label", label),
            Self::PuppetAct(params) => params.action.check(),
            Self::WorldTp(WorldTpParams {
                position: Some(position),
                ..
            }) => check_position(position),
            Self::InventoryGrant(params) if !(1..=GRANT_MAX).contains(&params.count) => Err(
                InvalidValue::new(format!("count must be between 1 and {GRANT_MAX}")),
            ),
            Self::InventoryRemove(InventoryRemoveParams { count: Some(0), .. })
            | Self::ClubChestRemove(ClubChestRemoveParams { count: Some(0), .. }) => {
                Err(InvalidValue::new("count must be at least 1"))
            }
            Self::GearGrant(params) => params.check(),
            Self::GemGrant(params) => params.check(),
            Self::MobSpawn(params) if !(1..=MOB_SPAWN_MAX).contains(&params.count) => Err(
                InvalidValue::new(format!("count must be between 1 and {MOB_SPAWN_MAX}")),
            ),
            Self::GardenAge(params) if !(1..=GARDEN_AGE_MAX).contains(&params.hours) => Err(
                InvalidValue::new(format!("hours must be between 1 and {GARDEN_AGE_MAX}")),
            ),
            Self::CraftingSkill(params) => check_free_text("profession", &params.profession),
            Self::MarketCancel(params)
                if params.listing.len() != LISTING_ID_CHARS
                    || !(params.listing.bytes()).all(|b| b.is_ascii_hexdigit() || b == b'-') =>
            {
                Err(InvalidValue::new(format!(
                    "listing must be a listing's id, {LISTING_ID_CHARS} hex digits and dashes"
                )))
            }
            Self::ClubShow(params) | Self::ClubChests(params) | Self::ClubDisband(params) => {
                check_free_text("club", &params.club)
            }
            Self::ClubChestRemove(params) => check_free_text("club", &params.club),
            Self::ClubRestore(ClubRestoreParams { club: 0, .. })
            | Self::ClubPurge(ClubIdParams { club: 0 })
            | Self::ClubImport(ClubImportParams { club: 0, .. }) => {
                Err(InvalidValue::new("club must be a club's id, 1 or more"))
            }
            Self::ClubImport(params) => {
                let plain = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
                let name = &params.folder;
                let fits = (1..=128).contains(&name.len()) && !name.starts_with('.');
                if fits && name.chars().all(plain) {
                    Ok(())
                } else {
                    Err(InvalidValue::new(
                        "folder must be the name of a folder, without a path",
                    ))
                }
            }
            Self::ChallengeStart(params) => check_free_text("key", &params.key),
            Self::PvpOpen(PvpOpenParams {
                kills: Some(kills), ..
            }) if !(1..=PVP_KILLS_MAX).contains(kills) => Err(InvalidValue::new(format!(
                "kills must be between 1 and {PVP_KILLS_MAX}"
            ))),
            Self::PvpOpen(PvpOpenParams {
                minutes: Some(minutes),
                ..
            }) if !(1..=PVP_MINUTES_MAX).contains(minutes) => Err(InvalidValue::new(format!(
                "minutes must be between 1 and {PVP_MINUTES_MAX}"
            ))),
            Self::PvpOpen(params) => check_free_text("mode", &params.mode).and_then(|()| {
                params
                    .map
                    .as_ref()
                    .map_or(Ok(()), |map| check_free_text("map", map))
            }),
            Self::AdventuresGrant(params) | Self::AdventuresComplete(params) => {
                check_free_text("id", &params.id)
            }
            Self::GoldenThreadSet(params) => check_free_text("step", &params.step),
            Self::ProgressionSet(params) => check_free_text("system", &params.system)
                .and_then(|()| check_free_text("node", &params.node)),
            Self::MobTitan(MobTitanParams { floor: 0, .. }) => {
                Err(InvalidValue::new("floor must be at least 1"))
            }
            Self::XpGrant(params) if !(1..=XP_GRANT_MAX).contains(&params.amount) => Err(
                InvalidValue::new(format!("amount must be between 1 and {XP_GRANT_MAX}")),
            ),
            Self::LevelSet(params) if !(1..=CLASS_LEVEL_MAX).contains(&params.level) => Err(
                InvalidValue::new(format!("level must be between 1 and {CLASS_LEVEL_MAX}")),
            ),
            Self::MasteryGrant(params) if !(1..=MASTERY_GRANT_MAX).contains(&params.amount) => Err(
                InvalidValue::new(format!("amount must be between 1 and {MASTERY_GRANT_MAX}")),
            ),
            Self::TitlesGrant(params) if params.title.is_none() && params.colour.is_none() => {
                Err(InvalidValue::new("give a title, a colour or both"))
            }
            Self::TitlesGrant(params) if params.colour.is_some_and(|c| !(1..=9).contains(&c)) => {
                Err(InvalidValue::new("colour must be between 1 and 9"))
            }
            Self::TitlesGrant(params)
                if params
                    .days
                    .is_some_and(|days| !(1..=NAME_COLOUR_DAYS_MAX).contains(&days)) =>
            {
                Err(InvalidValue::new(format!(
                    "days must be between 1 and {NAME_COLOUR_DAYS_MAX}"
                )))
            }
            Self::MasterySet(params) if params.level > MASTERY_LEVEL_MAX => Err(InvalidValue::new(
                format!("level must be between 0 and {MASTERY_LEVEL_MAX}"),
            )),
            Self::WalletGrant(params)
                if params.amount == 0
                    || params.amount.unsigned_abs() > WALLET_GRANT_MAX.unsigned_abs() =>
            {
                Err(InvalidValue::new(format!(
                    "amount must be between 1 and {WALLET_GRANT_MAX} either way"
                )))
            }
            Self::StoreGrant(params)
                if params.product.is_some() == params.entitlement.is_some() =>
            {
                Err(InvalidValue::new(
                    "name a product or an entitlement, one of them",
                ))
            }
            Self::ClaimsGrant(params) if params.key.is_some() == params.item.is_some() => Err(
                InvalidValue::new("name a template's key or an item, one of them"),
            ),
            Self::ClaimsGrant(params)
                if params.key.is_some() && (params.count.is_some() || params.text.is_some()) =>
            {
                Err(InvalidValue::new(
                    "count and text go with an item, not a key",
                ))
            }
            Self::ClaimsGrant(params)
                if params.count.is_some_and(|n| !(1..=GRANT_MAX).contains(&n)) =>
            {
                Err(InvalidValue::new(format!(
                    "count must be between 1 and {GRANT_MAX}"
                )))
            }
            Self::DailySet(params)
                if params.stars.is_some_and(|n| n > DAILY_STARS_MAX)
                    || params.fills.is_some_and(|n| n > DAILY_FILLS_MAX)
                    || params.login_day.is_some_and(|n| n > LOGIN_DAY_MAX) =>
            {
                Err(InvalidValue::new(format!(
                    "stars go to {DAILY_STARS_MAX}, fills to {DAILY_FILLS_MAX} and the login day \
                     to {LOGIN_DAY_MAX}"
                )))
            }
            Self::MetricsSet(params) if params.value < 0 => {
                Err(InvalidValue::new("a counter is 0 or more"))
            }
            Self::TomeSet(params)
                if [params.charge, params.auto]
                    .iter()
                    .any(|n| n.is_some_and(|n| n > TOME_CHARGE_MAX)) =>
            {
                Err(InvalidValue::new(format!(
                    "a charge goes to {TOME_CHARGE_MAX}"
                )))
            }
            Self::RestedSet(params) if params.minutes.is_some_and(|n| n > RESTED_MINUTES_MAX) => {
                Err(InvalidValue::new(format!(
                    "minutes go to {RESTED_MINUTES_MAX}"
                )))
            }
            Self::CollectionGrant(params) | Self::CollectionRemove(params)
                if params.prefab.is_none() && params.kind.is_none() =>
            {
                Err(InvalidValue::new("name a collectable's prefab or a kind"))
            }
            Self::ItemSearch(params)
                if params
                    .limit
                    .is_some_and(|limit| !(1..=ITEM_SEARCH_MAX).contains(&limit)) =>
            {
                Err(InvalidValue::new(format!(
                    "limit must be between 1 and {ITEM_SEARCH_MAX}"
                )))
            }
            Self::NameSearch(params) => params.check(),
            Self::AuditTail(params) if !(1..=AUDIT_TAIL_MAX).contains(&params.n) => Err(
                InvalidValue::new(format!("n must be between 1 and {AUDIT_TAIL_MAX}")),
            ),
            Self::AuditTail(AuditTailParams {
                action_prefix: Some(prefix),
                ..
            }) => check_free_text("action prefix", prefix),
            _ => Ok(()),
        };
        checked.map_err(|invalid| AdminError::invalid_params(invalid.message()))
    }

    /// Builds a request from a method name and its raw `params`.
    pub fn from_method_params(method: &str, params: Option<Value>) -> Result<Self, AdminError> {
        if !METHODS.contains(&method) {
            return Err(AdminError::unknown_method(format!(
                "unknown method {}",
                quote_for_message(method)
            )));
        }
        let params = match params {
            Some(Value::Null) => None,
            Some(Value::Object(map)) if map.is_empty() && PARAMLESS.contains(&method) => None,
            other => other,
        };
        let mut object = Map::new();
        object.insert("method".to_owned(), Value::String(method.to_owned()));
        if let Some(params) = params {
            object.insert("params".to_owned(), params);
        }
        serde_json::from_value(Value::Object(object)).map_err(|error| {
            AdminError::invalid_params(format!(
                "invalid params for {method}: {}",
                redact_values(&error.to_string())
            ))
        })
    }
}

/// How a value that serde quotes in an error message ends.
#[derive(Clone, Copy)]
enum ValueEnd {
    /// At the next backtick: integers, floats, booleans.
    Backtick,
    /// After exactly one character and a backtick.
    OneChar,
    /// At the closing quote of a `Debug`-escaped string.
    DebugString,
    /// At the backtick before the list of expected variants.
    BeforeExpected,
}

/// Where serde repeats a caller-supplied value, as `(text before it, kind kept, end)`.
const ECHOED_VALUES: [(&str, &str, ValueEnd); 6] = [
    ("boolean `", "boolean", ValueEnd::Backtick),
    ("integer `", "integer", ValueEnd::Backtick),
    ("floating point `", "floating point", ValueEnd::Backtick),
    ("character `", "character", ValueEnd::OneChar),
    ("string \"", "string", ValueEnd::DebugString),
    (
        "unknown variant `",
        "unknown variant",
        ValueEnd::BeforeExpected,
    ),
];

/// Drops the values serde repeats in its messages ("invalid type: integer \`12345678\`, expected
/// a string") and keeps only their kind. The value may be a Glyph account id or an email sent
/// with the wrong JSON type, and error messages travel and get displayed.
fn redact_values(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    while let Some((at, (marker, kind, end))) = ECHOED_VALUES
        .iter()
        .filter_map(|echo| rest.find(echo.0).map(|at| (at, *echo)))
        .min_by_key(|(at, _)| *at)
    {
        out.push_str(&rest[..at]);
        out.push_str(kind);
        let value = &rest[at + marker.len()..];
        // When the end cannot be found the remainder is dropped rather than shown.
        rest = match end {
            ValueEnd::Backtick => value.find('`').map_or("", |end| &value[end + 1..]),
            ValueEnd::OneChar => {
                let mut chars = value.chars();
                chars.next();
                chars.as_str().strip_prefix('`').unwrap_or("")
            }
            ValueEnd::DebugString => {
                let mut chars = value.chars();
                loop {
                    match chars.next() {
                        Some('\\') => {
                            chars.next();
                        }
                        Some('"') => break chars.as_str(),
                        Some(_) => {}
                        None => break "",
                    }
                }
            }
            // The variant is not escaped, but the expected list never contains this text.
            ValueEnd::BeforeExpected => value
                .rfind("`, expected ")
                .or_else(|| value.rfind("`, there are no variants"))
                .map_or("", |end| &value[end + 1..]),
        };
    }
    out.push_str(rest);
    out
}

/// Checks a ban's or a mute's reason and minutes.
fn check_sanction(reason: &str, minutes: Option<u32>) -> Result<(), InvalidValue> {
    check_reason("reason", reason)?;
    match minutes {
        Some(minutes) if !(1..=SANCTION_MINUTES_MAX).contains(&minutes) => Err(InvalidValue::new(
            format!("minutes must be 1 to {SANCTION_MINUTES_MAX}"),
        )),
        _ => Ok(()),
    }
}

/// Checks a reply: 1 to [`APPEAL_REPLY_MAX`](crate::appeals::APPEAL_REPLY_MAX) characters on any number of lines.
fn check_reply(text: &str) -> Result<(), InvalidValue> {
    let max = crate::appeals::APPEAL_REPLY_MAX;
    let odd = |c: char| c.is_control() && !matches!(c, '\n' | '\r');
    if text.trim().is_empty() || text.chars().count() > max || text.chars().any(odd) {
        return Err(InvalidValue::new(format!(
            "a reply must be 1 to {max} characters, without control characters but line ends"
        )));
    }
    Ok(())
}

/// Checks a note: 1 to [`NOTE_TEXT_MAX`] characters, no control characters.
fn check_note(text: &str) -> Result<(), InvalidValue> {
    if text.trim().is_empty()
        || text.chars().count() > NOTE_TEXT_MAX
        || text.chars().any(char::is_control)
    {
        return Err(InvalidValue::new(format!(
            "a note must be 1 to {NOTE_TEXT_MAX} characters, without control characters"
        )));
    }
    Ok(())
}

/// Checks a reason or an outcome: 1 to [`SANCTION_REASON_MAX`] characters, no control
/// characters.
fn check_reason(what: &str, text: &str) -> Result<(), InvalidValue> {
    if text.trim().is_empty() {
        return Err(InvalidValue::new(format!("{what} is empty")));
    }
    if text.chars().count() > SANCTION_REASON_MAX {
        return Err(InvalidValue::new(format!(
            "{what} is longer than {SANCTION_REASON_MAX} characters"
        )));
    }
    if text.chars().any(char::is_control) {
        return Err(InvalidValue::new(format!(
            "{what} contains control characters"
        )));
    }
    Ok(())
}

/// Quotes caller-supplied text for an error message, cut to a short prefix.
pub(crate) fn quote_for_message(text: &str) -> String {
    const MAX: usize = 40;
    let mut quoted = String::from("\"");
    for c in text.chars().take(MAX) {
        quoted.extend(c.escape_debug());
    }
    if text.chars().nth(MAX).is_some() {
        quoted.push_str("...");
    }
    quoted.push('"');
    quoted
}

/// Checks a point of `world.tp` or `puppet.act`: three finite coordinates within
/// [`PUPPET_COORDINATE_MAX`] of 0.
fn check_position(position: &[f32; 3]) -> Result<(), InvalidValue> {
    for (axis, value) in ["x", "y", "z"].into_iter().zip(position) {
        if !(value.is_finite() && value.abs() <= PUPPET_COORDINATE_MAX) {
            return Err(InvalidValue::new(format!(
                "{axis} must be a finite coordinate between -{PUPPET_COORDINATE_MAX} and \
                 {PUPPET_COORDINATE_MAX}"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::json;

    use super::*;
    use crate::api::{ApiScope, RedirectAddress};
    use crate::grants::StatName;
    use crate::types::{AccountId, WorldId};
    use crate::wire::{decode_request, encode_request};

    fn account(id: u64) -> AccountParams {
        AccountParams {
            account: AccountRef::Id(AccountId(id)),
        }
    }

    fn world_name(name: &str) -> WorldName {
        WorldName::new(name).unwrap()
    }

    /// Every variant with the exact JSON it must produce.
    fn samples() -> Vec<(Request, Value)> {
        vec![
            (Request::Status, json!({"method": "status"})),
            (Request::ServerMetrics, json!({"method": "server.metrics"})),
            (Request::ServerNet, json!({"method": "server.net"})),
            (
                Request::TelemetryReport(TelemetryReportParams {
                    section: TelemetrySection::Calls,
                    window: TelemetryWindow::Week,
                    all: false,
                    unanswered: true,
                }),
                json!({"method": "telemetry.report",
                       "params": {"section": "calls", "window": "7d", "all": false,
                                  "unanswered": true}}),
            ),
            (
                Request::TelemetryExport(TelemetryExportParams {
                    window: TelemetryWindow::Month,
                }),
                json!({"method": "telemetry.export", "params": {"window": "30d"}}),
            ),
            (Request::AccountList, json!({"method": "account.list"})),
            (
                Request::AccountAllow(AccountAllowParams {
                    glyph_account_id: GlyphAccountId::new("12345678").unwrap(),
                    display_name: Some(DisplayName::new("Rick").unwrap()),
                }),
                json!({"method": "account.allow",
                       "params": {"glyph_account_id": "12345678", "display_name": "Rick"}}),
            ),
            (
                Request::AccountDeny(account(3)),
                json!({"method": "account.deny", "params": {"account": 3}}),
            ),
            (
                Request::AccountPending,
                json!({"method": "account.pending"}),
            ),
            (
                Request::AccountAllowPending(AllowPendingParams {
                    token: PendingToken::new("p-1a2b").unwrap(),
                    display_name: None,
                }),
                json!({"method": "account.allow_pending", "params": {"token": "p-1a2b"}}),
            ),
            (
                Request::AccountResetProfile(AccountResetProfileParams {
                    account: AccountRef::Id(AccountId(3)),
                    confirm: true,
                }),
                json!({"method": "account.reset_profile",
                       "params": {"account": 3, "confirm": true}}),
            ),
            (
                Request::ImportStatus(account(3)),
                json!({"method": "import.status", "params": {"account": 3}}),
            ),
            (
                Request::ImportArm(account(3)),
                json!({"method": "import.arm", "params": {"account": 3}}),
            ),
            (
                Request::ImportCancel(account(3)),
                json!({"method": "import.cancel", "params": {"account": 3}}),
            ),
            (
                Request::ImportApply(ImportApplyParams {
                    account: AccountRef::Id(AccountId(3)),
                    mode: MergeMode::RemoteWins,
                    include_cornerstone: true,
                    dry_run: false,
                }),
                json!({"method": "import.apply",
                       "params": {"account": 3, "mode": "remote_wins",
                                  "include_cornerstone": true, "dry_run": false}}),
            ),
            (
                Request::ImportSkip(ImportSkipParams {
                    account: AccountRef::Id(AccountId(4)),
                    confirm: true,
                }),
                json!({"method": "import.skip", "params": {"account": 4, "confirm": true}}),
            ),
            (Request::WorldList, json!({"method": "world.list"})),
            (
                Request::WorldCreate(WorldCreateParams {
                    name: Some(world_name("hub")),
                    kind: WorldKind::Hub,
                    seed: Some(42),
                    tier: None,
                }),
                json!({"method": "world.create",
                       "params": {"name": "hub", "kind": "hub", "seed": 42}}),
            ),
            (
                Request::WorldAssign(WorldAssignParams {
                    account: AccountRef::Id(AccountId(4)),
                    world: Some(WorldRef::Id(WorldId(2))),
                }),
                json!({"method": "world.assign", "params": {"account": 4, "world": 2}}),
            ),
            (
                Request::WorldTp(WorldTpParams {
                    account: AccountRef::Id(AccountId(4)),
                    world: WorldRef::Id(WorldId(2)),
                    position: Some([1.5, 90.0, -3.5]),
                }),
                json!({"method": "world.tp",
                       "params": {"account": 4, "world": 2, "position": [1.5, 90.0, -3.5]}}),
            ),
            (
                Request::WorldZone(WorldZoneParams {
                    world: WorldRef::Id(WorldId(2)),
                    x: -300,
                    z: 45,
                }),
                json!({"method": "world.zone", "params": {"world": 2, "x": -300, "z": 45}}),
            ),
            (
                Request::WorldDungeons(WorldParams {
                    world: WorldRef::Id(WorldId(2)),
                }),
                json!({"method": "world.dungeons", "params": {"world": 2}}),
            ),
            (
                Request::AccountPrivilege(AccountPrivilegeParams {
                    account: AccountRef::Id(AccountId(3)),
                    level: PrivilegeName::Staff,
                }),
                json!({"method": "account.privilege", "params": {"account": 3, "level": "staff"}}),
            ),
            (
                Request::AccountNameStyle(AccountParams {
                    account: AccountRef::Id(AccountId(3)),
                }),
                json!({"method": "account.name_style", "params": {"account": 3}}),
            ),
            (
                Request::AccountNameStyleCheck(NameStyleParams {
                    account: AccountRef::Id(AccountId(3)),
                    markup: "<b>Zq</b>".to_owned(),
                    css: String::new(),
                }),
                json!({"method": "account.name_style_check",
                       "params": {"account": 3, "markup": "<b>Zq</b>", "css": ""}}),
            ),
            (
                Request::AccountNameStyleSet(NameStyleParams {
                    account: AccountRef::Id(AccountId(3)),
                    markup: String::new(),
                    css: ".name { color: gold }".to_owned(),
                }),
                json!({"method": "account.name_style_set",
                       "params": {"account": 3, "markup": "", "css": ".name { color: gold }"}}),
            ),
            (
                Request::AccountCollections(AccountCollectionsParams {
                    account: AccountRef::Id(AccountId(3)),
                    mode: CollectionsMode::All,
                }),
                json!({"method": "account.collections", "params": {"account": 3, "mode": "all"}}),
            ),
            (
                Request::WalletGrant(WalletGrantParams {
                    account: AccountRef::Id(AccountId(3)),
                    currency: CurrencyName::Credits,
                    amount: -500,
                }),
                json!({"method": "wallet.grant",
                    "params": {"account": 3, "currency": "credits", "amount": -500}}),
            ),
            (
                Request::StoreGrant(StoreGrantParams {
                    account: AccountRef::Id(AccountId(3)),
                    product: Some("TROVE_BARD_PACK".into()),
                    entitlement: None,
                }),
                json!({"method": "store.grant",
                    "params": {"account": 3, "product": "TROVE_BARD_PACK"}}),
            ),
            (
                Request::WorldPlaceObject(WorldPlaceObjectParams {
                    world: WorldRef::Id(WorldId(1)),
                    prefab: PrefabPath::new("placeable/chest_community").unwrap(),
                    at: [10, 40, -3],
                    rotation: Some(2),
                }),
                json!({"method": "world.place_object", "params": {"world": 1,
                    "prefab": "placeable/chest_community", "at": [10, 40, -3], "rotation": 2}}),
            ),
            (
                Request::WorldDungeonPlace(WorldDungeonPlaceParams {
                    world: WorldRef::Id(WorldId(2)),
                    kit: "lair".into(),
                    at: Some([100, -40]),
                }),
                json!({"method": "world.dungeon_place",
                       "params": {"world": 2, "kit": "lair", "at": [100, -40]}}),
            ),
            (
                Request::WorldRegen(WorldRegenParams {
                    world: WorldRef::Id(WorldId(2)),
                    seed: Some(7),
                    confirm: true,
                }),
                json!({"method": "world.regen", "params": {"world": 2, "seed": 7, "confirm": true}}),
            ),
            (
                Request::WorldReset(WorldResetParams {
                    world: WorldRef::Id(WorldId(2)),
                    confirm: true,
                }),
                json!({"method": "world.reset", "params": {"world": 2, "confirm": true}}),
            ),
            (
                Request::WorldPvp(WorldPvpParams {
                    world: WorldRef::Id(WorldId(1)),
                    enabled: true,
                }),
                json!({"method": "world.pvp", "params": {"world": 1, "enabled": true}}),
            ),
            (
                Request::WorldProtection(WorldProtectionParams {
                    world: WorldRef::Name(world_name("hub")),
                    enabled: false,
                }),
                json!({"method": "world.protection", "params": {"world": "hub", "enabled": false}}),
            ),
            (
                Request::WorldProtect(WorldProtectParams {
                    world: WorldRef::Name(world_name("hub")),
                    aabb: Aabb::new([-8, 0, -8], [8, 64, 8]).unwrap(),
                    label: Some("centre".to_owned()),
                }),
                json!({"method": "world.protect",
                       "params": {"world": "hub",
                                  "aabb": {"min": [-8, 0, -8], "max": [8, 64, 8]},
                                  "label": "centre"}}),
            ),
            (
                Request::WorldUnprotect(WorldUnprotectParams {
                    world: WorldRef::Name(world_name("hub")),
                    area_id: AreaId(5),
                }),
                json!({"method": "world.unprotect", "params": {"world": "hub", "area_id": 5}}),
            ),
            (
                Request::WorldAreas(WorldParams {
                    world: WorldRef::Id(WorldId(1)),
                }),
                json!({"method": "world.areas", "params": {"world": 1}}),
            ),
            (
                Request::PuppetAdd(PuppetAddParams {
                    account: AccountRef::Id(AccountId(3)),
                    world: Some(WorldRef::Name(world_name("hub"))),
                    name: Some(DisplayName::new("Dummy").unwrap()),
                    visible: true,
                }),
                json!({"method": "puppet.add",
                       "params": {"account": 3, "world": "hub", "name": "Dummy",
                                  "visible": true}}),
            ),
            (Request::PuppetList, json!({"method": "puppet.list"})),
            (
                Request::PuppetStatus(PuppetParams { puppet: 1 }),
                json!({"method": "puppet.status", "params": {"puppet": 1}}),
            ),
            (
                Request::PuppetAct(PuppetActParams {
                    puppet: 1,
                    action: PuppetAction::Goto {
                        x: 10.5,
                        y: 0.0,
                        z: -3.25,
                    },
                }),
                json!({"method": "puppet.act",
                       "params": {"puppet": 1,
                                  "action": {"kind": "goto", "x": 10.5, "y": 0.0, "z": -3.25}}}),
            ),
            (
                Request::PuppetRemove(PuppetParams { puppet: 2 }),
                json!({"method": "puppet.remove", "params": {"puppet": 2}}),
            ),
            (
                Request::BenchSet(crate::bench::BenchSetParams {
                    players: 64,
                    world: Some(WorldRef::Id(WorldId(2))),
                    activity: Some(crate::bench::BenchActivity::Fight),
                    hidden: true,
                    minutes: Some(5),
                }),
                json!({"method": "bench.set", "params": {"players": 64, "world": 2,
                       "activity": "fight", "hidden": true, "minutes": 5}}),
            ),
            (
                Request::BenchShow(crate::bench::BenchShowParams { seconds: Some(20) }),
                json!({"method": "bench.show", "params": {"seconds": 20}}),
            ),
            (Request::BenchStop, json!({"method": "bench.stop"})),
            (
                Request::InventoryGrant(InventoryGrantParams {
                    account: AccountRef::Id(AccountId(3)),
                    prefab: PrefabPath::new("placeable/block/primal/yellow").unwrap(),
                    count: 40,
                }),
                json!({"method": "inventory.grant", "params": {"account": 3,
                       "prefab": "placeable/block/primal/yellow", "count": 40}}),
            ),
            (
                Request::InventoryRemove(InventoryRemoveParams {
                    account: AccountRef::Id(AccountId(3)),
                    container: ContainerName::Chest2,
                    slot: 7,
                    count: Some(2),
                }),
                json!({"method": "inventory.remove", "params": {"account": 3,
                       "container": "chest2", "slot": 7, "count": 2}}),
            ),
            (
                Request::InventoryList(AccountParams {
                    account: AccountRef::Id(AccountId(3)),
                }),
                json!({"method": "inventory.list", "params": {"account": 3}}),
            ),
            (
                Request::GearGrant(GearGrantParams {
                    account: AccountRef::Id(AccountId(3)),
                    prefab: Some(PrefabPath::new("equipment/zq_sword").unwrap()),
                    item_type: None,
                    rarity: Some(7),
                    level: Some(2),
                    stats: vec![StatGiven {
                        stat: StatName::CriticalDamage,
                        amount: Some(12.5),
                    }],
                    style: Some(StyleName::new("zq_sword_b.blueprint").unwrap()),
                    unchecked: false,
                }),
                json!({"method": "gear.grant", "params": {"account": 3,
                       "prefab": "equipment/zq_sword", "rarity": 7, "level": 2,
                       "stats": [{"stat": "critical_damage", "amount": 12.5}],
                       "style": "zq_sword_b.blueprint"}}),
            ),
            (
                Request::ItemSearch(ItemSearchParams {
                    query: ItemQuery::new("zq party hat").unwrap(),
                    kind: ItemSearchKind::Gear,
                    limit: Some(20),
                }),
                json!({"method": "item.search", "params": {"query": "zq party hat",
                       "kind": "gear", "limit": 20}}),
            ),
            (
                Request::NameSearch(NameSearchParams {
                    kind: NameSearchKind::Collectable,
                    query: "zq wings".to_owned(),
                    within: Some("wings".to_owned()),
                    limit: Some(10),
                }),
                json!({"method": "name.search", "params": {"kind": "collectable",
                       "query": "zq wings", "within": "wings", "limit": 10}}),
            ),
            (
                Request::GemGrant(GemGrantParams {
                    account: AccountRef::Id(AccountId(3)),
                    prefab: Some(PrefabPath::new("item/gem/zq_gem").unwrap()),
                    element: None,
                    size: None,
                    ability: None,
                    tier: Some(3),
                    level: Some(1),
                    stats: Vec::new(),
                    unchecked: false,
                }),
                json!({"method": "gem.grant", "params": {"account": 3,
                       "prefab": "item/gem/zq_gem", "tier": 3, "level": 1}}),
            ),
            (
                Request::XpGrant(XpGrantParams {
                    account: AccountRef::Id(AccountId(3)),
                    amount: 500,
                    class: None,
                }),
                json!({"method": "xp.grant", "params": {"account": 3, "amount": 500}}),
            ),
            (
                Request::LevelSet(LevelSetParams {
                    account: AccountRef::Id(AccountId(3)),
                    level: 20,
                    class: Some(ClassName::new("knight").unwrap()),
                }),
                json!({"method": "level.set", "params": {"account": 3, "level": 20,
                       "class": "knight"}}),
            ),
            (
                Request::SubclassSet(SubclassSetParams {
                    account: AccountRef::Id(AccountId(3)),
                    class: ClassName::new("knight").unwrap(),
                    subclass: Some(ClassName::new("solarion").unwrap()),
                }),
                json!({"method": "subclass.set", "params": {"account": 3, "class": "knight",
                       "subclass": "solarion"}}),
            ),
            (
                Request::ProgressionShow(account(3)),
                json!({"method": "progression.show", "params": {"account": 3}}),
            ),
            (
                Request::ProgressionSet(ProgressionSetParams {
                    account: AccountRef::Id(AccountId(3)),
                    system: "standard".into(),
                    node: "gl.pve.b.0".into(),
                    action: ProgressionAction::Unlock,
                }),
                json!({"method": "progression.set", "params": {"account": 3, "system": "standard",
                       "node": "gl.pve.b.0", "action": "unlock"}}),
            ),
            (
                Request::MasteryGrant(MasteryGrantParams {
                    account: AccountRef::Id(AccountId(3)),
                    amount: 250,
                    track: MasteryTrackName::Trv,
                }),
                json!({"method": "mastery.grant", "params": {"account": 3, "amount": 250}}),
            ),
            (
                Request::MasterySet(MasterySetParams {
                    account: AccountRef::Id(AccountId(3)),
                    level: 0,
                    track: MasteryTrackName::Geode,
                }),
                json!({"method": "mastery.set",
                       "params": {"account": 3, "level": 0, "track": "geode"}}),
            ),
            (
                Request::CollectionGrant(CollectionParams {
                    account: AccountRef::Id(AccountId(3)),
                    prefab: Some(CollectableKey::new("collections/mount/dragon_zq").unwrap()),
                    kind: None,
                }),
                json!({"method": "collection.grant", "params": {"account": 3,
                       "prefab": "collections/mount/dragon_zq"}}),
            ),
            (
                Request::CollectionRemove(CollectionParams {
                    account: AccountRef::Id(AccountId(3)),
                    prefab: None,
                    kind: Some(CollectionKindName::FishingPole),
                }),
                json!({"method": "collection.remove", "params": {"account": 3,
                       "kind": "fishing_pole"}}),
            ),
            (
                Request::CollectionList(CollectionListParams {
                    account: AccountRef::Id(AccountId(3)),
                    kind: None,
                }),
                json!({"method": "collection.list", "params": {"account": 3}}),
            ),
            (
                Request::AuditTail(AuditTailParams {
                    n: 20,
                    action_prefix: Some("import.".to_owned()),
                }),
                json!({"method": "audit.tail", "params": {"n": 20, "action_prefix": "import."}}),
            ),
            (Request::MobList, json!({"method": "mob.list"})),
            (
                Request::MobSpawn(MobSpawnParams {
                    account: AccountRef::Id(AccountId(3)),
                    mob: MobName::new("spider").unwrap(),
                    count: 2,
                    role: Some(MobRole::DungeonBoss),
                }),
                json!({"method": "mob.spawn",
                       "params": {"account": 3, "mob": "spider", "count": 2, "role": "dungeon_boss"}}),
            ),
            (
                Request::MobTitan(MobTitanParams {
                    account: AccountRef::Id(AccountId(3)),
                    floor: 1,
                    difficulty: TowerDifficulty::Hard,
                }),
                json!({"method": "mob.titan",
                       "params": {"account": 3, "floor": 1, "difficulty": "hard"}}),
            ),
            (
                Request::MobDespawn(account(3)),
                json!({"method": "mob.despawn", "params": {"account": 3}}),
            ),
            (
                Request::MobKill(MobKillParams {
                    account: AccountRef::Id(AccountId(3)),
                    reach: Some(40.0),
                    bosses: true,
                }),
                json!({"method": "mob.kill", "params": {"account": 3, "reach": 40.0, "bosses": true}}),
            ),
            (
                Request::TowerRun(TowerRunParams {
                    account: AccountRef::Id(AccountId(3)),
                    kit: "shadowdungeon_titan".to_owned(),
                    floor: 2,
                    difficulty: TowerDifficulty::Hard,
                    seed: 7,
                }),
                json!({"method": "tower.run", "params": {"account": 3, "kit": "shadowdungeon_titan", "floor": 2, "difficulty": "hard", "seed": 7}}),
            ),
            (
                Request::PlayerWhere(account(3)),
                json!({"method": "player.where", "params": {"account": 3}}),
            ),
            (
                Request::CornerstoneImport(CornerstoneImportParams {
                    account: AccountRef::Id(AccountId(3)),
                    name: "zq.cornerstone.jsonl".to_owned(),
                    text: "{}\n".to_owned(),
                    slot: Some(2),
                }),
                json!({"method": "cornerstone.import",
                       "params": {"account": 3, "name": "zq.cornerstone.jsonl", "text": "{}\n",
                                  "slot": 2}}),
            ),
            (
                Request::CornerstonePocket(CornerstonePocketParams {
                    account: AccountRef::Id(AccountId(3)),
                    action: PocketAction::Enter,
                    slot: Some(4),
                    of: Some(AccountRef::Id(AccountId(5))),
                }),
                json!({"method": "cornerstone.pocket",
                       "params": {"account": 3, "action": "enter", "slot": 4, "of": 5}}),
            ),
            (
                Request::GardenList(account(3)),
                json!({"method": "garden.list", "params": {"account": 3}}),
            ),
            (
                Request::ClaimsList(account(3)),
                json!({"method": "claims.list", "params": {"account": 3}}),
            ),
            (
                Request::MetricsShow(account(3)),
                json!({"method": "metrics.show", "params": {"account": 3}}),
            ),
            (
                Request::BadgesList(account(3)),
                json!({"method": "badges.list", "params": {"account": 3}}),
            ),
            (
                Request::BadgesGrant(BadgesGrantParams {
                    account: AccountRef::Id(AccountId(3)),
                    group: "boxesopened_badge".into(),
                    rank: 0,
                }),
                json!({"method": "badges.grant", "params":
                    {"account": 3, "group": "boxesopened_badge", "rank": 0}}),
            ),
            (
                Request::TitlesList(account(3)),
                json!({"method": "titles.list", "params": {"account": 3}}),
            ),
            (
                Request::TitlesGrant(TitlesGrantParams {
                    account: AccountRef::Id(AccountId(3)),
                    title: Some("metric_enemykills_1".into()),
                    colour: Some(9),
                    days: Some(7),
                    remove: false,
                }),
                json!({"method": "titles.grant", "params":
                    {"account": 3, "title": "metric_enemykills_1", "colour": 9, "days": 7}}),
            ),
            (
                Request::AdventuresShow(account(3)),
                json!({"method": "adventures.show", "params": {"account": 3}}),
            ),
            (
                Request::AdventuresGrant(AdventureParams {
                    account: AccountRef::Id(AccountId(3)),
                    id: "adv_geode_gabbro_interact_critter".into(),
                }),
                json!({"method": "adventures.grant", "params":
                    {"account": 3, "id": "adv_geode_gabbro_interact_critter"}}),
            ),
            (
                Request::AdventuresComplete(AdventureParams {
                    account: AccountRef::Id(AccountId(3)),
                    id: "adv_geode_gabbro_interact_critter".into(),
                }),
                json!({"method": "adventures.complete", "params":
                    {"account": 3, "id": "adv_geode_gabbro_interact_critter"}}),
            ),
            (
                Request::GoldenThreadShow(account(3)),
                json!({"method": "goldenthread.show", "params": {"account": 3}}),
            ),
            (
                Request::GoldenThreadSet(GoldenThreadParams {
                    account: AccountRef::Id(AccountId(3)),
                    step: "09".into(),
                }),
                json!({"method": "goldenthread.set", "params": {"account": 3, "step": "09"}}),
            ),
            (
                Request::GoldenThreadReset(account(3)),
                json!({"method": "goldenthread.reset", "params": {"account": 3}}),
            ),
            (
                Request::BoardsShow(BoardsShowParams {
                    board: -1,
                    last: true,
                }),
                json!({"method": "boards.show", "params": {"board": -1, "last": true}}),
            ),
            (
                Request::BoardsClear(BoardsClearParams {
                    board: 21003,
                    account: Some(AccountRef::Id(AccountId(3))),
                }),
                json!({"method": "boards.clear", "params": {"board": 21003, "account": 3}}),
            ),
            (
                Request::MetricsSet(MetricsSetParams {
                    account: AccountRef::Id(AccountId(3)),
                    metric: "BoxesOpened".into(),
                    value: 49,
                }),
                json!({"method": "metrics.set", "params":
                    {"account": 3, "metric": "BoxesOpened", "value": 49}}),
            ),
            (
                Request::ClaimsGrant(ClaimsGrantParams {
                    account: AccountRef::Id(AccountId(3)),
                    key: Some("tome_flux".into()),
                    item: None,
                    count: None,
                    text: None,
                }),
                json!({"method": "claims.grant", "params": {"account": 3, "key": "tome_flux"}}),
            ),
            (
                Request::DailySet(DailySetParams {
                    account: AccountRef::Id(AccountId(3)),
                    stars: Some(45),
                    fills: None,
                    new_day: false,
                    login_day: None,
                }),
                json!({"method": "daily.set", "params": {"account": 3, "stars": 45}}),
            ),
            (
                Request::TomeSet(TomeSetParams {
                    account: AccountRef::Id(AccountId(3)),
                    charge: Some(19_500),
                    auto: None,
                    clear: false,
                }),
                json!({"method": "tome.set", "params": {"account": 3, "charge": 19_500}}),
            ),
            (
                Request::RestedSet(RestedSetParams {
                    account: AccountRef::Id(AccountId(3)),
                    minutes: Some(30),
                }),
                json!({"method": "rested.set", "params": {"account": 3, "minutes": 30}}),
            ),
            (Request::ChallengeShow, json!({"method": "challenge.show"})),
            (
                Request::ChallengeStart(ChallengeStartParams {
                    key: "candy_quest".into(),
                    minutes: Some(5),
                }),
                json!({"method": "challenge.start",
                       "params": {"key": "candy_quest", "minutes": 5}}),
            ),
            (Request::ChallengeStop, json!({"method": "challenge.stop"})),
            (
                Request::PvpOpen(PvpOpenParams {
                    mode: "teamdm_3v3".into(),
                    map: None,
                    kills: Some(5),
                    minutes: None,
                }),
                json!({"method": "pvp.open", "params": {"mode": "teamdm_3v3", "kills": 5}}),
            ),
            (Request::PvpShow, json!({"method": "pvp.show"})),
            (
                Request::GardenAge(GardenAgeParams {
                    account: AccountRef::Id(AccountId(3)),
                    hours: 4,
                }),
                json!({"method": "garden.age", "params": {"account": 3, "hours": 4}}),
            ),
            (
                Request::CraftingSkill(CraftingSkillParams {
                    account: AccountRef::Id(AccountId(3)),
                    profession: "gardening".into(),
                    skill: 150,
                }),
                json!({"method": "crafting.skill",
                       "params": {"account": 3, "profession": "gardening", "skill": 150}}),
            ),
            (Request::TradeList, json!({"method": "trade.list"})),
            (
                Request::MarketList(MarketListParams {
                    account: Some(AccountRef::Id(AccountId(3))),
                    state: Some(ListingStateName::Expired),
                }),
                json!({"method": "market.list", "params": {"account": 3, "state": "expired"}}),
            ),
            (
                Request::MarketCancel(MarketCancelParams {
                    listing: "0f8fad5b-d9cb-469f-a165-70867728950e".into(),
                }),
                json!({"method": "market.cancel",
                       "params": {"listing": "0f8fad5b-d9cb-469f-a165-70867728950e"}}),
            ),
            (Request::ServerReload, json!({"method": "server.reload"})),
            (
                Request::AccountSnapshots(AccountParams {
                    account: AccountRef::Id(AccountId(3)),
                }),
                json!({"method": "account.snapshots", "params": {"account": 3}}),
            ),
            (
                Request::AccountRestore(crate::operations::RestoreParams {
                    account: AccountRef::Id(AccountId(3)),
                    snapshot: 7,
                    confirm: true,
                }),
                json!({"method": "account.restore",
                       "params": {"account": 3, "snapshot": 7, "confirm": true}}),
            ),
            (
                Request::AccountExport(AccountParams {
                    account: AccountRef::Id(AccountId(3)),
                }),
                json!({"method": "account.export", "params": {"account": 3}}),
            ),
            (
                Request::AccountDelete(crate::operations::DeleteParams {
                    account: AccountRef::Id(AccountId(3)),
                    confirm: true,
                }),
                json!({"method": "account.delete", "params": {"account": 3, "confirm": true}}),
            ),
            (
                Request::EconomyFlow(crate::operations::FlowParams {
                    account: AccountRef::Id(AccountId(3)),
                    item: Some(PrefabPath::new("item/crafting/flux").unwrap()),
                    limit: Some(20),
                }),
                json!({"method": "economy.flow",
                       "params": {"account": 3, "item": "item/crafting/flux", "limit": 20}}),
            ),
            (
                Request::TradeHistory(crate::operations::TradeHistoryParams {
                    account: None,
                    limit: None,
                }),
                json!({"method": "trade.history", "params": {}}),
            ),
            (
                Request::ClaimsGrantAll(crate::operations::GrantAllParams {
                    items: vec![crate::operations::Stack {
                        item: PrefabPath::new("item/crafting/flux").unwrap(),
                        count: 500,
                    }],
                    account: None,
                    set: None,
                    text: Some("ApologyForTheBugs".into()),
                    days: Some(7),
                }),
                json!({"method": "claims.grant_all",
                       "params": {"items": [{"item": "item/crafting/flux", "count": 500}],
                                  "text": "ApologyForTheBugs", "days": 7}}),
            ),
            (Request::ClubList, json!({"method": "club.list"})),
            (
                Request::ClubShow(ClubParams { club: "7".into() }),
                json!({"method": "club.show", "params": {"club": "7"}}),
            ),
            (
                Request::ClubChests(ClubParams { club: "7".into() }),
                json!({"method": "club.chests", "params": {"club": "7"}}),
            ),
            (
                Request::ClubChestRemove(ClubChestRemoveParams {
                    club: "7".into(),
                    officer: true,
                    slot: 4,
                    count: Some(2),
                }),
                json!({"method": "club.chest_remove",
                       "params": {"club": "7", "officer": true, "slot": 4, "count": 2}}),
            ),
            (
                Request::ClubDisband(ClubParams {
                    club: "Zq Crew".into(),
                }),
                json!({"method": "club.disband", "params": {"club": "Zq Crew"}}),
            ),
            (Request::ClubDetached, json!({"method": "club.detached"})),
            (
                Request::GearRestat(GearRestatParams { apply: true }),
                json!({"method": "gear.restat", "params": {"apply": true}}),
            ),
            (
                Request::ClubRestore(ClubRestoreParams {
                    club: 7,
                    master: AccountRef::Id(AccountId(3)),
                }),
                json!({"method": "club.restore", "params": {"club": 7, "master": 3}}),
            ),
            (
                Request::ClubPurge(ClubIdParams { club: 7 }),
                json!({"method": "club.purge", "params": {"club": 7}}),
            ),
            (
                Request::ClubImport(ClubImportParams {
                    club: 7,
                    folder: "a-club.1".into(),
                    replace: true,
                }),
                json!({"method": "club.import", "params": {"club": 7, "folder": "a-club.1", "replace": true}}),
            ),
            (
                Request::AuthTicket(AccountParams {
                    account: AccountRef::Id(AccountId(3)),
                }),
                json!({"method": "auth.ticket", "params": {"account": 3}}),
            ),
            (
                Request::AuthRevoke(AccountParams {
                    account: AccountRef::Id(AccountId(3)),
                }),
                json!({"method": "auth.revoke", "params": {"account": 3}}),
            ),
            (Request::AuthStatus, json!({"method": "auth.status"})),
            (
                Request::AuthSignup(AuthSignupParams {
                    mode: Some(SignupMode::Open),
                    approval: Some(true),
                    web: None,
                }),
                json!({"method": "auth.signup", "params": {"mode": "open", "approval": true}}),
            ),
            (
                Request::MailSet(MailSetParams {
                    host: Some(PlainWord::new("mail.example.org").unwrap()),
                    security: Some(MailSecurity::Tls),
                    username: Some(PlainWord::new("trv").unwrap()),
                    password: Some(Secret::new("zq secret").unwrap()),
                    from: Some(PlainWord::new("trv@example.org").unwrap()),
                    ..MailSetParams::default()
                }),
                json!({"method": "mail.set", "params": {
                    "host": "mail.example.org", "security": "tls", "username": "trv",
                    "password": "zq secret", "from": "trv@example.org"}}),
            ),
            (
                Request::MailTest(MailTestParams {
                    to: PlainWord::new("me@example.org").unwrap(),
                }),
                json!({"method": "mail.test", "params": {"to": "me@example.org"}}),
            ),
            (
                Request::MailConfirm(MailConfirmParams {
                    code: PlainWord::new("012345").unwrap(),
                }),
                json!({"method": "mail.confirm", "params": {"code": "012345"}}),
            ),
            (
                Request::CaptchaSet(CaptchaSetParams {
                    site_key: Some(PlainWord::new("0xsite").unwrap()),
                    secret: Some(Secret::new("0xsecret").unwrap()),
                }),
                json!({"method": "captcha.set", "params": {
                    "site_key": "0xsite", "secret": "0xsecret"}}),
            ),
            (
                Request::AccountEmail(AccountParams {
                    account: AccountRef::Id(AccountId(3)),
                }),
                json!({"method": "account.email", "params": {"account": 3}}),
            ),
            (
                Request::AuthTwoFactor(TwoFactorParams { on: true }),
                json!({"method": "auth.two_factor", "params": {"on": true}}),
            ),
            (
                Request::AccountTwoFactorOff(AccountParams {
                    account: AccountRef::Id(AccountId(3)),
                }),
                json!({"method": "account.two_factor_off", "params": {"account": 3}}),
            ),
            (Request::FeatureList, json!({"method": "feature.list"})),
            (
                Request::FeatureSet(crate::FeatureSetParams {
                    on: true,
                    features: vec![crate::Feature::Themes],
                }),
                json!({"method": "feature.set", "params": {"on": true, "features": ["themes"]}}),
            ),
            (Request::ApiStatus, json!({"method": "api.status"})),
            (
                Request::ApiSet(ApiSetParams {
                    on: true,
                    parts: Vec::new(),
                }),
                json!({"method": "api.set", "params": {"on": true}}),
            ),
            (
                Request::ApiAppAdd(ApiAppAddParams {
                    name: "Zq app".into(),
                    about: "Shows things.".into(),
                    homepage: None,
                    redirects: vec![RedirectAddress::new("https://app.example.org/back").unwrap()],
                    scopes: vec![ApiScope::Profile, ApiScope::Playtime],
                    public: false,
                }),
                json!({"method": "api.app_add", "params": {
                    "name": "Zq app", "about": "Shows things.",
                    "redirects": ["https://app.example.org/back"],
                    "scopes": ["profile", "playtime"], "public": false}}),
            ),
            (
                Request::ApiAppSwitch(ApiAppSwitchParams { id: 2, on: false }),
                json!({"method": "api.app_switch", "params": {"id": 2, "on": false}}),
            ),
            (
                Request::ApiAppLimit(ApiAppLimitParams {
                    id: 2,
                    per_minute: Some(600),
                }),
                json!({"method": "api.app_limit", "params": {"id": 2, "per_minute": 600}}),
            ),
            (
                Request::ApiAppEdit(ApiAppEditParams {
                    id: 2,
                    name: Some("Zq".to_owned()),
                    about: None,
                    homepage: None,
                    no_homepage: true,
                    redirects: None,
                    scopes: Some(vec![ApiScope::Stats]),
                }),
                json!({"method": "api.app_edit",
                       "params": {"id": 2, "name": "Zq", "no_homepage": true, "scopes": ["stats"]}}),
            ),
            (
                Request::ApiAppSecret(ApiAppSecretParams {
                    id: 2,
                    keep_hours: 48,
                }),
                json!({"method": "api.app_secret", "params": {"id": 2, "keep_hours": 48}}),
            ),
            (
                Request::ApiAppUsage(ApiAppUsageParams { id: 2, days: 30 }),
                json!({"method": "api.app_usage", "params": {"id": 2, "days": 30}}),
            ),
            (
                Request::ApiAppRemove(ApiAppParams { id: 2 }),
                json!({"method": "api.app_remove", "params": {"id": 2}}),
            ),
            (
                Request::AuthSessions(AuthSessionsParams { account: None }),
                json!({"method": "auth.sessions", "params": {}}),
            ),
            (
                Request::InviteCreate(InviteCreateParams {
                    uses: 5,
                    days: Some(7),
                    note: None,
                    inviter: Some(AccountRef::Id(AccountId(3))),
                }),
                json!({"method": "invite.create", "params": {"uses": 5, "days": 7, "inviter": 3}}),
            ),
            (
                Request::RedeemCreate(crate::operations::RedeemCreateParams {
                    template: None,
                    items: vec![crate::operations::Stack {
                        item: PrefabPath::new("item/crafting/flux").unwrap(),
                        count: 500,
                    }],
                    text: None,
                    uses: 100,
                    days: Some(14),
                    code: Some("WINTER2026".into()),
                    note: None,
                }),
                json!({"method": "redeem.create", "params": {"items": [{"item": "item/crafting/flux",
                       "count": 500}], "uses": 100, "days": 14, "code": "WINTER2026"}}),
            ),
            (Request::InviteList, json!({"method": "invite.list"})),
            (Request::InviteReward, json!({"method": "invite.reward"})),
            (
                Request::InviteRewardSet(crate::invites::InviteRewardSetParams {
                    reward: Some(crate::invites::InviteReward {
                        template: Some("tome_flux".to_owned()),
                        items: Vec::new(),
                        text: None,
                        minutes: 300,
                        mastery: 20,
                        most: 10,
                    }),
                }),
                json!({"method": "invite.reward_set", "params": {"reward": {"template": "tome_flux",
                       "minutes": 300, "mastery": 20, "most": 10}}}),
            ),
            (
                Request::InviteRevoke(InviteRevokeParams { id: 2 }),
                json!({"method": "invite.revoke", "params": {"id": 2}}),
            ),
            (
                Request::AccountSetupCode(SetupCodeParams {
                    account: AccountRef::Id(AccountId(3)),
                    days: None,
                }),
                json!({"method": "account.setup_code", "params": {"account": 3}}),
            ),
            (
                Request::AccountBan(BanParams {
                    account: AccountRef::Id(AccountId(3)),
                    reason: "spam".to_owned(),
                    minutes: Some(60),
                    told: Some("Play fair.".to_owned()),
                }),
                json!({"method": "account.ban", "params": {"account": 3, "reason": "spam", "minutes": 60,
                       "told": "Play fair."}}),
            ),
            (
                Request::AccountUnban(account(3)),
                json!({"method": "account.unban", "params": {"account": 3}}),
            ),
            (
                Request::AccountMute(MuteParams {
                    account: AccountRef::Id(AccountId(3)),
                    reason: "spam".to_owned(),
                    minutes: None,
                    channel: Some(MuteChannelName::Global),
                }),
                json!({"method": "account.mute",
                       "params": {"account": 3, "reason": "spam", "channel": "global"}}),
            ),
            (
                Request::AccountUnmute(account(3)),
                json!({"method": "account.unmute", "params": {"account": 3}}),
            ),
            (
                Request::AccountSanctions(account(3)),
                json!({"method": "account.sanctions", "params": {"account": 3}}),
            ),
            (
                Request::SessionKick(KickParams {
                    account: AccountRef::Id(AccountId(3)),
                    to: KickTo::Hub,
                    line: None,
                }),
                json!({"method": "session.kick", "params": {"account": 3, "to": "hub"}}),
            ),
            (
                Request::ReportsList(ReportsListParams { all: true }),
                json!({"method": "reports.list", "params": {"all": true}}),
            ),
            (
                Request::ReportsResolve(ReportResolveParams {
                    id: 4,
                    outcome: "muted".to_owned(),
                }),
                json!({"method": "reports.resolve", "params": {"id": 4, "outcome": "muted"}}),
            ),
            (
                Request::BugsList(BugsListParams { all: true }),
                json!({"method": "bugs.list", "params": {"all": true}}),
            ),
            (
                Request::BugsShow(BugParams { id: 4 }),
                json!({"method": "bugs.show", "params": {"id": 4}}),
            ),
            (
                Request::BugsSet(BugSetParams {
                    id: 4,
                    state: BugStateName::Fixed,
                    answer: Some("Thanks".to_owned()),
                }),
                json!({"method": "bugs.set",
                       "params": {"id": 4, "state": "fixed", "answer": "Thanks"}}),
            ),
            (
                Request::BugsDelete(BugParams { id: 4 }),
                json!({"method": "bugs.delete", "params": {"id": 4}}),
            ),
            (
                Request::WatchList(WatchListParams {
                    days: 7,
                    all: false,
                }),
                json!({"method": "watch.list", "params": {"days": 7, "all": false}}),
            ),
            (
                Request::WatchShow(WatchShowParams {
                    account: AccountRef::Id(AccountId(3)),
                    days: 30,
                }),
                json!({"method": "watch.show", "params": {"account": 3, "days": 30}}),
            ),
            (
                Request::WatchGains(WatchGainsParams { days: 1, limit: 50 }),
                json!({"method": "watch.gains", "params": {"days": 1, "limit": 50}}),
            ),
            (
                Request::WatchReview(WatchReviewParams {
                    account: AccountRef::Id(AccountId(3)),
                    verdict: WatchVerdict::Harmless,
                    note: "lag".to_owned(),
                }),
                json!({"method": "watch.review",
                       "params": {"account": 3, "verdict": "harmless", "note": "lag"}}),
            ),
            (
                Request::ServerSay(ServerSayParams {
                    text: ChatText::new("Back soon").unwrap(),
                    world: None,
                }),
                json!({"method": "server.say", "params": {"text": "Back soon"}}),
            ),
            (
                Request::ServerMotd(MotdParams { text: None }),
                json!({"method": "server.motd", "params": {}}),
            ),
            (
                Request::ServerWelcome(WelcomeParams {
                    title: Some("Hello".to_owned()),
                    subtitle: None,
                    text: Some("Have fun".to_owned()),
                }),
                json!({"method": "server.welcome",
                    "params": {"title": "Hello", "text": "Have fun"}}),
            ),
            (
                Request::ServerNotice(NoticeParams {
                    text: Some(NoticeText::new("Test phase\nMay be wiped").unwrap()),
                }),
                json!({"method": "server.notice", "params": {"text": "Test phase\nMay be wiped"}}),
            ),
            (Request::SitePages, json!({"method": "site.pages"})),
            (Request::ModsBanned, json!({"method": "mods.banned"})),
            (Request::NewsList, json!({"method": "news.list"})),
            (
                Request::NewsSave(NewsSaveParams {
                    number: Some(2),
                    kind: NewsKind::PatchNotes,
                    title: NewsTitle::new("Zq patch").unwrap(),
                    text: PageText::new("- One").unwrap(),
                }),
                json!({"method": "news.save", "params": {"number": 2, "kind": "patch_notes",
                       "title": "Zq patch", "text": "- One"}}),
            ),
            (
                Request::NewsDelete(NewsDeleteParams { number: 2 }),
                json!({"method": "news.delete", "params": {"number": 2}}),
            ),
            (Request::UpdatesList, json!({"method": "updates.list"})),
            (
                Request::UpdatesSave(crate::UpdatesSaveParams {
                    updates: vec![crate::Update {
                        of: crate::UpdatePart::Game,
                        version: "1.2".to_owned(),
                        title: "Winter".to_owned(),
                        at: None,
                        changes: [("Added".to_owned(), vec!["Snow".to_owned()])].into(),
                    }],
                }),
                json!({"method": "updates.save", "params": {"updates": [{"of": "game",
                    "version": "1.2", "title": "Winter", "changes": {"Added": ["Snow"]}}]}}),
            ),
            (
                Request::UpdatesDelete(crate::UpdatesDeleteParams {
                    of: crate::UpdatePart::Launcher,
                    version: "1.2".to_owned(),
                }),
                json!({"method": "updates.delete", "params": {"of": "launcher", "version": "1.2"}}),
            ),
            (
                Request::SiteDiscordApp(DiscordAppParams {
                    app: Some("123456789012345678".to_owned()),
                }),
                json!({"method": "site.discord_app", "params": {"app": "123456789012345678"}}),
            ),
            (
                Request::SiteNextBuild(NextBuildParams {
                    build: Some("LIVE-1".to_owned()),
                }),
                json!({"method": "site.next_build", "params": {"build": "LIVE-1"}}),
            ),
            (
                Request::SiteChatLinks(ChatLinksParams {
                    sites: Some("example.org".to_owned()),
                }),
                json!({"method": "site.chat_links", "params": {"sites": "example.org"}}),
            ),
            (
                Request::SiteLauncherColours(LauncherColoursParams {
                    accent: Some("#ffc526".to_owned()),
                    main: Some("#4a1fa3".to_owned()),
                }),
                json!({"method": "site.launcher_colours",
                    "params": {"accent": "#ffc526", "main": "#4a1fa3"}}),
            ),
            (Request::NetworkShow, json!({"method": "network.show"})),
            (Request::DataFiles, json!({"method": "data.files"})),
            (
                Request::DataShow(crate::data_files::DataShowParams {
                    file: "loot.yaml".to_owned(),
                    which: crate::data_files::DataText::Builtin,
                }),
                json!({"method": "data.show", "params": {"file": "loot.yaml", "which": "builtin"}}),
            ),
            (
                Request::DataCheck(crate::data_files::DataCheckParams {
                    file: "loot.yaml".to_owned(),
                    text: "a: 1".to_owned(),
                }),
                json!({"method": "data.check", "params": {"file": "loot.yaml", "text": "a: 1"}}),
            ),
            (
                Request::DataSave(crate::data_files::DataSaveParams {
                    file: "loot.yaml".to_owned(),
                    text: "a: 1".to_owned(),
                    hash: Some("00".to_owned()),
                }),
                json!({"method": "data.save",
                    "params": {"file": "loot.yaml", "text": "a: 1", "hash": "00"}}),
            ),
            (
                Request::DataRestore(crate::data_files::DataRestoreParams {
                    file: "loot.yaml".to_owned(),
                    to: crate::data_files::DataText::Before,
                    hash: None,
                }),
                json!({"method": "data.restore", "params": {"file": "loot.yaml", "to": "before"}}),
            ),
            (
                Request::NetworkSet(crate::network::NetworkCard {
                    network: "https://network.example.org".to_owned(),
                    description: "A calm place.".to_owned(),
                    region: "europe".to_owned(),
                    language: "en".to_owned(),
                    tags: vec!["PvE".to_owned()],
                    room: 50,
                    files: crate::network::GameFiles::Own,
                    characters: 3,
                    together: false,
                }),
                json!({"method": "network.set", "params": {
                    "network": "https://network.example.org", "description": "A calm place.",
                    "region": "europe", "language": "en", "tags": ["PvE"], "room": 50,
                    "files": "own", "characters": 3, "together": false}}),
            ),
            (
                Request::ModsBan(ModBanParams {
                    name: "Wall Hack".to_owned(),
                    id: Some("amy/walls".to_owned()),
                    ..ModBanParams::default()
                }),
                json!({"method": "mods.ban", "params": {"name": "Wall Hack", "mod": "amy/walls"}}),
            ),
            (
                Request::ModsAllow(ModAllowParams { number: 2 }),
                json!({"method": "mods.allow", "params": {"number": 2}}),
            ),
            (
                Request::SiteTheme(SiteThemeParams {
                    theme: Some("winter".parse().unwrap()),
                }),
                json!({"method": "site.theme", "params": {"theme": "winter"}}),
            ),
            (
                Request::SitePageSet(SitePageParams {
                    page: SitePage::Rules,
                    text: Some(PageText::new("# Rules\n- One").unwrap()),
                }),
                json!({"method": "site.page_set",
                       "params": {"page": "rules", "text": "# Rules\n- One"}}),
            ),
            (
                Request::ServerBanner(BannerParams {
                    picture: Some(WebAddress::new("https://example.org/a.png").unwrap()),
                    link: None,
                }),
                json!({"method": "server.banner", "params": {"picture": "https://example.org/a.png"}}),
            ),
            (
                Request::ServerLock(LockParams { on: true }),
                json!({"method": "server.lock", "params": {"on": true}}),
            ),
            (
                Request::ServerShutdown(ShutdownParams {
                    seconds: Some(600),
                    restart: true,
                    cancel: false,
                }),
                json!({"method": "server.shutdown",
                       "params": {"seconds": 600, "restart": true, "cancel": false}}),
            ),
            (Request::ServerState, json!({"method": "server.state"})),
            (Request::ServerBackup, json!({"method": "server.backup"})),
            (
                Request::AccountRename(RenameParams {
                    account: AccountRef::Id(AccountId(3)),
                    name: Some("Zqnew".to_owned()),
                    next_login: false,
                }),
                json!({"method": "account.rename", "params": {"account": 3, "name": "Zqnew", "next_login": false}}),
            ),
            (
                Request::AccountReclaimNames(ReclaimParams {
                    days: Some(365),
                    apply: true,
                }),
                json!({"method": "account.reclaim_names", "params": {"days": 365, "apply": true}}),
            ),
            (Request::AdminRole, json!({"method": "admin.role"})),
            (
                Request::AccountRecord(AccountParams {
                    account: AccountRef::Id(AccountId(3)),
                }),
                json!({"method": "account.record", "params": {"account": 3}}),
            ),
            (
                Request::AccountNote(NoteParams {
                    account: AccountRef::Id(AccountId(3)),
                    text: "warned twice".to_owned(),
                }),
                json!({"method": "account.note", "params": {"account": 3, "text": "warned twice"}}),
            ),
            (
                Request::AccountTradeBlock(BanParams {
                    account: AccountRef::Id(AccountId(3)),
                    reason: "scam".to_owned(),
                    minutes: None,
                    told: None,
                }),
                json!({"method": "account.trade_block", "params": {"account": 3, "reason": "scam"}}),
            ),
            (
                Request::AccountTradeUnblock(AccountParams {
                    account: AccountRef::Id(AccountId(3)),
                }),
                json!({"method": "account.trade_unblock", "params": {"account": 3}}),
            ),
            (
                Request::AccessDeny(DenyParams {
                    network: Some("192.0.2.0/24".to_owned()),
                    account: None,
                    reason: "abuse".to_owned(),
                    minutes: Some(60),
                }),
                json!({"method": "access.deny",
                       "params": {"network": "192.0.2.0/24", "reason": "abuse", "minutes": 60}}),
            ),
            (
                Request::AccessUndeny(UndenyParams { id: 4 }),
                json!({"method": "access.undeny", "params": {"id": 4}}),
            ),
            (
                Request::AccessDenied(DeniedListParams { all: true }),
                json!({"method": "access.denied", "params": {"all": true}}),
            ),
            (
                Request::PlayerCommand(PlayerCommandParams {
                    account: AccountRef::Id(AccountId(3)),
                    line: ChatText::new("!pickup").unwrap(),
                }),
                json!({"method": "player.command", "params": {"account": 3, "line": "!pickup"}}),
            ),
            (
                Request::ServerHistory(crate::history::HistoryParams { days: 30 }),
                json!({"method": "server.history", "params": {"days": 30}}),
            ),
            (
                Request::AccountTimeline(crate::timeline::TimelineParams {
                    account: AccountRef::Id(AccountId(3)),
                    kinds: vec![crate::timeline::TimelineKind::Note],
                    before: None,
                    limit: None,
                }),
                json!({"method": "account.timeline", "params": {"account": 3, "kinds": ["note"]}}),
            ),
            (
                Request::AccountSignIns(crate::timeline::SignInsParams {
                    account: AccountRef::Id(AccountId(3)),
                    before: None,
                    limit: Some(20),
                }),
                json!({"method": "account.sign_ins", "params": {"account": 3, "limit": 20}}),
            ),
            (
                Request::AppealsList(crate::appeals::AppealsListParams { all: true }),
                json!({"method": "appeals.list", "params": {"all": true}}),
            ),
            (
                Request::AppealsAnswer(crate::appeals::AppealAnswerParams {
                    id: 4,
                    text: "Play fair.".to_owned(),
                    lift: true,
                }),
                json!({"method": "appeals.answer", "params": {"id": 4, "text": "Play fair.", "lift": true}}),
            ),
            (
                Request::EconomyWatch(crate::money::MoneyWatchParams { days: 7 }),
                json!({"method": "economy.watch", "params": {"days": 7}}),
            ),
            (
                Request::ApiRequests(crate::app_requests::ApiRequestsParams { all: true }),
                json!({"method": "api.requests", "params": {"all": true}}),
            ),
            (
                Request::ApiRequestAnswer(crate::app_requests::ApiRequestAnswerParams {
                    id: 2,
                    approve: false,
                    text: Some("Say more.".to_owned()),
                }),
                json!({"method": "api.request_answer", "params": {"id": 2, "approve": false, "text": "Say more."}}),
            ),
            (
                Request::ApiAppVerify(crate::app_requests::ApiAppVerifyParams {
                    id: 1,
                    verified: true,
                }),
                json!({"method": "api.app_verify", "params": {"id": 1, "verified": true}}),
            ),
            (Request::ScheduleList, json!({"method": "schedule.list"})),
            (
                Request::ScheduleSave(crate::schedule::ScheduleSaveParams {
                    id: None,
                    name: "Evening".to_owned(),
                    at: "2027-01-15T18:00".to_owned(),
                    zone: "Europe/Lisbon".to_owned(),
                    repeat: crate::schedule::Repeat::Weekly,
                    method: "server.say".to_owned(),
                    params: Some(json!({"text": "Hello"})),
                }),
                json!({"method": "schedule.save", "params": {"name": "Evening", "at": "2027-01-15T18:00", "zone": "Europe/Lisbon", "repeat": "weekly", "method": "server.say", "params": {"text": "Hello"}}}),
            ),
            (
                Request::SchedulePause(crate::schedule::SchedulePauseParams {
                    id: 1,
                    paused: true,
                }),
                json!({"method": "schedule.pause", "params": {"id": 1, "paused": true}}),
            ),
            (
                Request::ScheduleDelete(crate::schedule::ScheduleDeleteParams { id: 1 }),
                json!({"method": "schedule.delete", "params": {"id": 1}}),
            ),
            (
                Request::MailPreview(crate::mailing::MailPreviewParams {
                    title: "Zq".to_owned(),
                    text: "Hello".to_owned(),
                    account: None,
                }),
                json!({"method": "mail.preview", "params": {"title": "Zq", "text": "Hello"}}),
            ),
            (
                Request::MailSend(crate::mailing::MailSendParams {
                    title: "Zq".to_owned(),
                    text: "Hello".to_owned(),
                    account: None,
                    receivers: Some(3),
                }),
                json!({"method": "mail.send", "params": {"title": "Zq", "text": "Hello", "receivers": 3}}),
            ),
            (Request::MailMailings, json!({"method": "mail.mailings"})),
            (
                Request::MailStop(crate::mailing::MailStopParams { id: 1 }),
                json!({"method": "mail.stop", "params": {"id": 1}}),
            ),
            (
                Request::WatchLinks(crate::links::WatchLinksParams { account: None }),
                json!({"method": "watch.links", "params": {}}),
            ),
            (Request::GoalsList, json!({"method": "goals.list"})),
            (
                Request::ShowcaseList(crate::showcase::ShowcaseListParams { round: Some(2) }),
                json!({"method": "showcase.list", "params": {"round": 2}}),
            ),
            (
                Request::ShowcasePicture(crate::showcase::ShowcaseIdParams { id: 1 }),
                json!({"method": "showcase.picture", "params": {"id": 1}}),
            ),
            (
                Request::ShowcaseOpen(crate::showcase::ShowcaseOpenParams {
                    title: "Zq".to_owned(),
                    winners: 3,
                    minutes: 300,
                }),
                json!({"method": "showcase.open", "params": {"title": "Zq", "winners": 3, "minutes": 300}}),
            ),
            (
                Request::ShowcaseClose(crate::showcase::ShowcaseIdParams { id: 1 }),
                json!({"method": "showcase.close", "params": {"id": 1}}),
            ),
            (
                Request::ShowcaseDecide(crate::showcase::ShowcaseDecideParams {
                    id: 1,
                    show: false,
                    reason: Some("Zq".to_owned()),
                }),
                json!({"method": "showcase.decide", "params": {"id": 1, "show": false, "reason": "Zq"}}),
            ),
            (
                Request::GoalsSave(
                    serde_json::from_value(json!({"title": "Zq", "counts": "ore", "target": 5, "least": 2, "ends": "2027-01-15T18:00:00Z", "gift": {"template": "tome_flux", "everyone": true}})).unwrap(),
                ),
                json!({"method": "goals.save", "params": {"title": "Zq", "counts": "ore", "target": 5, "least": 2, "ends": "2027-01-15T18:00:00Z", "gift": {"template": "tome_flux", "everyone": true}}}),
            ),
            (
                Request::GoalsDelete(crate::goals::GoalDeleteParams { id: 1 }),
                json!({"method": "goals.delete", "params": {"id": 1}}),
            ),
            (Request::WebhookList, json!({"method": "webhook.list"})),
            (
                Request::WebhookSave(crate::webhooks::WebhookSaveParams {
                    id: None,
                    name: "Zq".to_owned(),
                    url: Some(crate::webhooks::HookAddress(
                        "https://hooks.example.org/zq".to_owned(),
                    )),
                    format: crate::webhooks::HookFormat::Discord,
                    kinds: vec!["rare_drop".to_owned()],
                }),
                json!({"method": "webhook.save", "params": {"name": "Zq", "url": "https://hooks.example.org/zq", "format": "discord", "kinds": ["rare_drop"]}}),
            ),
            (
                Request::WebhookSecret(crate::webhooks::WebhookParams { id: 1 }),
                json!({"method": "webhook.secret", "params": {"id": 1}}),
            ),
            (
                Request::WebhookSwitch(crate::webhooks::WebhookSwitchParams { id: 1, on: true }),
                json!({"method": "webhook.switch", "params": {"id": 1, "on": true}}),
            ),
            (
                Request::WebhookTest(crate::webhooks::WebhookParams { id: 1 }),
                json!({"method": "webhook.test", "params": {"id": 1}}),
            ),
            (
                Request::WebhookDelete(crate::webhooks::WebhookParams { id: 1 }),
                json!({"method": "webhook.delete", "params": {"id": 1}}),
            ),
            (
                Request::WorldMap(crate::world_map::WorldMapParams {
                    world: WorldRef::Id(WorldId(2)),
                    places_only: true,
                }),
                json!({"method": "world.map", "params": {"world": 2, "places_only": true}}),
            ),
            (Request::WorldMapLinks, json!({"method": "world.map_links"})),
            (
                Request::WorldMapLink(crate::world_map::MapLinkParams {
                    world: WorldRef::Id(WorldId(2)),
                    hours: 3,
                }),
                json!({"method": "world.map_link", "params": {"world": 2, "hours": 3}}),
            ),
            (
                Request::WorldMapEnd(crate::world_map::MapEndParams { id: 1 }),
                json!({"method": "world.map_end", "params": {"id": 1}}),
            ),
            (
                Request::ApiOpenIdKey(ApiOpenIdKeyParams { drop_old: true }),
                json!({"method": "api.openid_key", "params": {"drop_old": true}}),
            ),
            (
                Request::SignupsNumbers,
                json!({"method": "signups.numbers"}),
            ),
            (
                Request::AccountAbout(AccountParams {
                    account: AccountRef::Id(AccountId(3)),
                }),
                json!({"method": "account.about", "params": {"account": 3}}),
            ),
            (
                Request::ServerHealth(HealthParams { again: true }),
                json!({"method": "server.health", "params": {"again": true}}),
            ),
            (
                Request::BackupsRead(BackupReadParams {
                    handle: "00".to_owned(),
                    offset: 4,
                }),
                json!({"method": "backups.read", "params": {"handle": "00", "offset": 4}}),
            ),
            (
                Request::BackupsOpen(BackupOpenParams {
                    name: "trvd-20260101T000000Z.db".to_owned(),
                }),
                json!({"method": "backups.open", "params": {"name": "trvd-20260101T000000Z.db"}}),
            ),
            (Request::BackupsList, json!({"method": "backups.list"})),
            (
                Request::ApprovalsRefuse(ApprovalParams { id: 4 }),
                json!({"method": "approvals.refuse", "params": {"id": 4}}),
            ),
            (
                Request::ApprovalsAgree(ApprovalParams { id: 4 }),
                json!({"method": "approvals.agree", "params": {"id": 4}}),
            ),
            (Request::ApprovalsList, json!({"method": "approvals.list"})),
            (
                Request::AdminsSecond(AdminsSecondParams { on: true }),
                json!({"method": "admins.second", "params": {"on": true}}),
            ),
            (
                Request::AdminsRemove(AdminParams { id: 2 }),
                json!({"method": "admins.remove", "params": {"id": 2}}),
            ),
            (
                Request::AdminsSet(AdminSetParams {
                    id: 2,
                    name: None,
                    role: Some(PersonRole::ReadOnly),
                }),
                json!({"method": "admins.set", "params": {"id": 2, "role": "read_only"}}),
            ),
            (
                Request::AdminsAdd(AdminAddParams {
                    login: "rick".to_owned(),
                    name: "Rick".to_owned(),
                    role: PersonRole::EventHost,
                }),
                json!({"method": "admins.add", "params": {"login": "rick", "name": "Rick", "role": "event_host"}}),
            ),
            (Request::AdminsList, json!({"method": "admins.list"})),
            (
                Request::SanctionsLift(SanctionLiftParams { id: 5 }),
                json!({"method": "sanctions.lift", "params": {"id": 5}}),
            ),
            (Request::SanctionsList, json!({"method": "sanctions.list"})),
        ]
    }

    #[test]
    fn variants_round_trip_method_strings() {
        let samples = samples();
        let mut seen = BTreeSet::new();
        for (request, expected) in &samples {
            let method = expected["method"].as_str().unwrap();
            assert_eq!(request.method(), method);
            assert_eq!(
                &serde_json::to_value(request).unwrap(),
                expected,
                "{method}"
            );
            assert_eq!(
                &serde_json::from_value::<Request>(expected.clone()).unwrap(),
                request,
                "{method}"
            );

            let line = encode_request(41, None, request).unwrap();
            assert!(line.ends_with(b"\n"));
            let mut on_wire: Value = serde_json::from_slice(&line).unwrap();
            assert_eq!(on_wire["id"], json!(41));
            on_wire.as_object_mut().unwrap().remove("id");
            assert_eq!(&on_wire, expected, "{method}");
            assert_eq!(decode_request(&line).unwrap(), (41, None, request.clone()));

            assert_eq!(
                expected.get("params").is_none(),
                PARAMLESS.contains(&method),
                "{method}: params presence"
            );
            assert!(seen.insert(method), "{method} sampled twice");
        }
        assert_eq!(
            seen,
            METHODS.into_iter().collect::<BTreeSet<_>>(),
            "samples must cover METHODS"
        );
        assert_eq!(samples.len(), METHODS.len());
    }

    #[test]
    fn omits_absent_world_fields() {
        let cases = [
            (
                Request::WorldCreate(WorldCreateParams {
                    name: None,
                    kind: WorldKind::Adventure,
                    seed: None,
                    tier: Some(3),
                }),
                json!({"method": "world.create", "params": {"kind": "adventure", "tier": 3}}),
            ),
            (
                Request::WorldAssign(WorldAssignParams {
                    account: AccountRef::Id(AccountId(4)),
                    world: None,
                }),
                json!({"method": "world.assign", "params": {"account": 4}}),
            ),
        ];
        for (request, expected) in cases {
            assert_eq!(serde_json::to_value(&request).unwrap(), expected);
            assert_eq!(
                serde_json::from_value::<Request>(expected).unwrap(),
                request
            );
        }
    }

    #[test]
    fn grants_without_a_prefab_round_trip() {
        let cases = [
            (
                Request::GearGrant(GearGrantParams {
                    account: AccountRef::Id(AccountId(3)),
                    prefab: None,
                    item_type: Some(GearType::Hat),
                    rarity: None,
                    level: None,
                    stats: Vec::new(),
                    style: None,
                    unchecked: false,
                }),
                json!({"method": "gear.grant", "params": {"account": 3, "item_type": "hat"}}),
            ),
            (
                Request::GemGrant(GemGrantParams {
                    account: AccountRef::Id(AccountId(3)),
                    prefab: None,
                    element: Some(GemElement::Water),
                    size: Some(GemSize::Big),
                    ability: Some(GemAbility::new("nova_stun").unwrap()),
                    tier: None,
                    level: None,
                    stats: vec![StatGiven {
                        stat: StatName::Light,
                        amount: None,
                    }],
                    unchecked: false,
                }),
                json!({"method": "gem.grant", "params": {"account": 3, "element": "water",
                       "size": "big", "ability": "nova_stun", "stats": [{"stat": "light"}]}}),
            ),
        ];
        for (request, expected) in cases {
            assert_eq!(serde_json::to_value(&request).unwrap(), expected);
            assert_eq!(
                serde_json::from_value::<Request>(expected).unwrap(),
                request
            );
        }
    }

    #[test]
    fn gem_grant_omits_missing_tier() {
        let request = Request::GemGrant(GemGrantParams {
            account: AccountRef::Id(AccountId(3)),
            prefab: Some(PrefabPath::new("item/gem/zq_gem").unwrap()),
            element: None,
            size: None,
            ability: None,
            tier: None,
            level: Some(2),
            stats: Vec::new(),
            unchecked: false,
        });
        let expected = json!({"method": "gem.grant", "params": {"account": 3,
                              "prefab": "item/gem/zq_gem", "level": 2}});
        assert_eq!(serde_json::to_value(&request).unwrap(), expected);
        assert_eq!(
            serde_json::from_value::<Request>(expected).unwrap(),
            request
        );
    }

    #[test]
    fn mutating_methods_are_flagged() {
        let mutating: BTreeSet<&str> = samples()
            .iter()
            .filter(|(request, _)| request.is_mutating())
            .map(|(request, _)| request.method())
            .collect();
        let expected: BTreeSet<&str> = [
            "feature.set",
            "account.allow",
            "account.deny",
            "account.allow_pending",
            "account.reset_profile",
            "import.arm",
            "import.cancel",
            "import.apply",
            "import.skip",
            "world.create",
            "world.reset",
            "world.protect",
            "world.unprotect",
            "world.pvp",
            "world.protection",
            "world.assign",
            "world.tp",
            "world.dungeon_place",
            "world.regen",
            "puppet.add",
            "puppet.act",
            "puppet.remove",
            "inventory.grant",
            "inventory.remove",
            "gear.grant",
            "gear.restat",
            "gem.grant",
            "xp.grant",
            "level.set",
            "subclass.set",
            "progression.set",
            "mastery.grant",
            "mastery.set",
            "collection.grant",
            "collection.remove",
            "world.place_object",
            "account.privilege",
            "account.collections",
            "account.name_style_set",
            "wallet.grant",
            "store.grant",
            "claims.grant",
            "claims.grant_all",
            "server.reload",
            "account.restore",
            "account.delete",
            "metrics.set",
            "badges.grant",
            "titles.grant",
            "adventures.grant",
            "adventures.complete",
            "goldenthread.set",
            "goldenthread.reset",
            "bench.set",
            "bench.stop",
            "boards.clear",
            "daily.set",
            "tome.set",
            "rested.set",
            "challenge.start",
            "challenge.stop",
            "pvp.open",
            "mob.spawn",
            "mob.titan",
            "mob.despawn",
            "mob.kill",
            "tower.run",
            "cornerstone.import",
            "cornerstone.pocket",
            "garden.age",
            "crafting.skill",
            "market.cancel",
            "club.disband",
            "club.chest_remove",
            "club.restore",
            "club.purge",
            "club.import",
            "auth.ticket",
            "auth.revoke",
            "auth.signup",
            "mail.set",
            "mail.test",
            "mail.confirm",
            "auth.two_factor",
            "account.two_factor_off",
            "captcha.set",
            "api.set",
            "api.app_add",
            "api.app_edit",
            "api.app_switch",
            "api.app_limit",
            "api.app_secret",
            "api.app_remove",
            "invite.create",
            "invite.revoke",
            "invite.reward_set",
            "redeem.create",
            "account.setup_code",
            "account.ban",
            "account.unban",
            "account.mute",
            "account.unmute",
            "session.kick",
            "reports.resolve",
            "bugs.set",
            "bugs.delete",
            "watch.review",
            "server.say",
            "server.motd",
            "server.welcome",
            "server.notice",
            "site.page_set",
            "site.theme",
            "site.discord_app",
            "site.next_build",
            "site.chat_links",
            "site.launcher_colours",
            "network.set",
            "data.save",
            "data.restore",
            "mods.ban",
            "mods.allow",
            "news.save",
            "news.delete",
            "updates.save",
            "updates.delete",
            "server.banner",
            "server.lock",
            "server.shutdown",
            "server.backup",
            "account.rename",
            "account.reclaim_names",
            "account.note",
            "account.trade_block",
            "account.trade_unblock",
            "access.deny",
            "access.undeny",
            "sanctions.lift",
            "appeals.answer",
            "api.request_answer",
            "schedule.save",
            "schedule.pause",
            "schedule.delete",
            "mail.send",
            "mail.stop",
            "goals.save",
            "goals.delete",
            "showcase.open",
            "showcase.close",
            "showcase.decide",
            "webhook.save",
            "webhook.secret",
            "webhook.switch",
            "webhook.test",
            "webhook.delete",
            "world.map_link",
            "world.map_end",
            "api.app_verify",
            "api.openid_key",
            "admins.add",
            "admins.set",
            "admins.remove",
            "admins.second",
            "approvals.agree",
            "approvals.refuse",
            "backups.open",
            "player.command",
        ]
        .into_iter()
        .collect();
        assert_eq!(mutating, expected);

        let dry_run = Request::ImportApply(ImportApplyParams {
            account: AccountRef::Id(AccountId(1)),
            mode: MergeMode::Merge,
            include_cornerstone: false,
            dry_run: true,
        });
        assert!(!dry_run.is_mutating());
    }

    #[test]
    fn paramless_methods_accept_empty_params() {
        for params in [None, Some(Value::Null), Some(json!({}))] {
            assert_eq!(
                Request::from_method_params("world.list", params).unwrap(),
                Request::WorldList
            );
        }
        let err =
            Request::from_method_params("status", Some(json!({"verbose": true}))).unwrap_err();
        assert_eq!(err.code, AdminError::INVALID_PARAMS);
    }

    #[test]
    fn params_reject_missing_or_unknown() {
        for params in [
            None,
            Some(Value::Null),
            Some(json!({})),
            Some(json!({"account": 3, "dry_run": true})),
            Some(json!({"account": "me@example.com"})),
        ] {
            let err = Request::from_method_params("account.deny", params.clone()).unwrap_err();
            assert_eq!(err.code, AdminError::INVALID_PARAMS, "{params:?}");
        }
        let err = Request::from_method_params(
            "import.apply",
            Some(json!({"account": 1, "mode": "merge", "include_cornerstone": false, "dryrun": true})),
        )
        .unwrap_err();
        assert_eq!(err.code, AdminError::INVALID_PARAMS);
    }

    /// Of the kinds of `name.search`, a star and a collectable alone name what they are of; the
    /// query and the limit keep to their bounds.
    #[test]
    fn name_search_checks_within_and_bounds() {
        let ask = |params: Value| {
            Request::from_method_params("name.search", Some(params)).and_then(|request| {
                request.validate()?;
                Ok(request)
            })
        };
        let refused = |params: Value| {
            let error = ask(params.clone()).expect_err(&params.to_string());
            assert_eq!(error.code, AdminError::INVALID_PARAMS, "{params}");
        };
        for kind in NameSearchKind::ALL {
            assert_eq!(serde_json::to_value(kind).unwrap(), json!(kind.as_str()));
            assert_eq!(kind.as_str().parse(), Ok(kind));
            let within = match kind {
                NameSearchKind::Star => "standard",
                NameSearchKind::Collectable => "wings",
                _ => {
                    ask(json!({"kind": kind, "query": ""})).unwrap();
                    refused(json!({"kind": kind, "query": "", "within": "wings"}));
                    continue;
                }
            };
            ask(json!({"kind": kind, "query": "", "within": within})).unwrap();
            refused(json!({"kind": kind, "query": ""}));
        }
        refused(json!({"kind": "collectable", "query": "", "within": "zq"}));
        refused(json!({"kind": "zq", "query": ""}));
        let title =
            |query: String, limit: u32| json!({"kind": "title", "query": query, "limit": limit});
        ask(title("\u{e9}".repeat(NAME_QUERY_MAX), NAME_SEARCH_MAX)).unwrap();
        ask(title(String::new(), 1)).unwrap();
        refused(title("a".repeat(NAME_QUERY_MAX + 1), 1));
        refused(title(String::new(), 0));
        refused(title(String::new(), NAME_SEARCH_MAX + 1));
    }

    #[test]
    fn unknown_method_short_quote() {
        let err = Request::from_method_params("world.nuke", None).unwrap_err();
        assert_eq!(err.code, AdminError::UNKNOWN_METHOD);
        assert!(err.message.contains("\"world.nuke\""));

        let long = "x".repeat(500);
        let err = Request::from_method_params(&long, None).unwrap_err();
        assert!(err.message.len() < 100, "{}", err.message);
    }

    #[test]
    fn validation_rules() {
        // A ban needs a reason and keeps to its minutes; a called-off shutdown takes no time.
        let ban = |reason: &str, minutes| {
            Request::AccountBan(BanParams {
                account: AccountRef::Id(AccountId(1)),
                reason: reason.to_owned(),
                minutes,
                told: None,
            })
            .validate()
        };
        assert!(ban("spam", None).is_ok());
        assert!(ban("spam", Some(SANCTION_MINUTES_MAX)).is_ok());
        let deny = |network: Option<&str>, account: Option<u64>| {
            Request::AccessDeny(DenyParams {
                network: network.map(str::to_owned),
                account: account.map(|id| AccountRef::Id(AccountId(id))),
                reason: "abuse".to_owned(),
                minutes: None,
            })
            .validate()
        };
        assert!(deny(Some("192.0.2.7"), None).is_ok());
        assert!(deny(Some("2001:db8::/32"), None).is_ok());
        assert!(deny(None, Some(3)).is_ok());
        assert!(deny(Some("192.0.2.0/33"), None).is_err());
        assert!(deny(Some("example.com"), None).is_err());
        assert!(deny(Some("192.0.2.7"), Some(3)).is_err());
        assert!(deny(None, None).is_err());
        let command = |line: &str| {
            Request::PlayerCommand(PlayerCommandParams {
                account: AccountRef::Id(AccountId(3)),
                line: ChatText::new(line).unwrap(),
            })
            .validate()
        };
        assert!(command("!pickup").is_ok() && command("pickup").is_err());
        assert!(ban(" ", None).is_err());
        assert!(ban("spam", Some(0)).is_err());
        assert!(ban(&"x".repeat(SANCTION_REASON_MAX + 1), None).is_err());
        let shutdown = |seconds, cancel| {
            Request::ServerShutdown(ShutdownParams {
                seconds,
                restart: false,
                cancel,
            })
            .validate()
        };
        assert!(shutdown(None, true).is_ok());
        assert!(shutdown(Some(60), true).is_err());
        assert!(shutdown(Some(SHUTDOWN_SECONDS_MAX + 1), false).is_err());
        // Experience and levels keep to their ranges.
        let xp = |amount| {
            Request::XpGrant(XpGrantParams {
                account: AccountRef::Id(AccountId(1)),
                amount,
                class: None,
            })
            .validate()
        };
        let level = |level| {
            Request::LevelSet(LevelSetParams {
                account: AccountRef::Id(AccountId(1)),
                level,
                class: None,
            })
            .validate()
        };
        // A regeneration needs its confirmation; a kit's name keeps to its characters.
        let regen = |confirm| {
            Request::WorldRegen(WorldRegenParams {
                world: WorldRef::Id(WorldId(1)),
                seed: None,
                confirm,
            })
            .validate()
        };
        assert!(regen(true).is_ok() && regen(false).is_err());
        // A listing is named by its whole id.
        let cancel = |listing: &str| {
            let listing = listing.to_owned();
            Request::MarketCancel(MarketCancelParams { listing }).validate()
        };
        assert!(cancel("0f8fad5b-d9cb-469f-a165-70867728950e").is_ok());
        assert!(cancel("0f8fad5b").is_err() && cancel(&"z".repeat(36)).is_err());
        let place = |kit: &str| {
            Request::WorldDungeonPlace(WorldDungeonPlaceParams {
                world: WorldRef::Id(WorldId(1)),
                kit: kit.into(),
                at: None,
            })
            .validate()
        };
        assert!(place("faesanctuary").is_ok() && place("lair").is_ok());
        assert!(place("lair/candy/cookie").is_ok() && place("lair//cookie").is_err());
        assert!(place("").is_err() && place("../x").is_err() && place(&"k".repeat(65)).is_err());
        // A cornerstone import names a slot of 0 to 4 and its file by printable text.
        let import = |name: &str, slot| {
            Request::CornerstoneImport(CornerstoneImportParams {
                account: AccountRef::Id(AccountId(1)),
                name: name.into(),
                text: String::new(),
                slot,
            })
            .validate()
        };
        assert!(import("hut.jsonl", Some(4)).is_ok() && import("hut.jsonl", None).is_ok());
        assert!(import("hut.jsonl", Some(5)).is_err() && import("", None).is_err());
        assert!(import("hut\n.jsonl", None).is_err());
        let pocket = |action, slot| {
            Request::CornerstonePocket(CornerstonePocketParams {
                account: AccountRef::Id(AccountId(1)),
                action,
                slot,
                of: None,
            })
            .validate()
        };
        assert!(pocket(PocketAction::Stand, None).is_ok());
        assert!(pocket(PocketAction::Enter, Some(4)).is_ok());
        assert!(pocket(PocketAction::Enter, None).is_err());
        assert!(pocket(PocketAction::Close, Some(5)).is_err());
        assert!(xp(1).is_ok() && xp(XP_GRANT_MAX).is_ok());
        assert!(level(1).is_ok() && level(CLASS_LEVEL_MAX).is_ok());
        for refused in [
            xp(0),
            xp(XP_GRANT_MAX + 1),
            level(0),
            level(CLASS_LEVEL_MAX + 1),
        ] {
            assert_eq!(refused.unwrap_err().code, AdminError::INVALID_PARAMS);
        }
        let mastery = |amount| {
            Request::MasteryGrant(MasteryGrantParams {
                account: AccountRef::Id(AccountId(1)),
                amount,
                track: MasteryTrackName::Trv,
            })
            .validate()
        };
        let mastery_level = |level| {
            Request::MasterySet(MasterySetParams {
                account: AccountRef::Id(AccountId(1)),
                level,
                track: MasteryTrackName::Trv,
            })
            .validate()
        };
        assert!(mastery(MASTERY_GRANT_MAX).is_ok() && mastery_level(0).is_ok());
        assert!(mastery_level(MASTERY_LEVEL_MAX).is_ok());
        for refused in [mastery(0), mastery_level(MASTERY_LEVEL_MAX + 1)] {
            assert_eq!(refused.unwrap_err().code, AdminError::INVALID_PARAMS);
        }
        // A wallet change moves a balance by 1 up to a balance's top, either way.
        let wallet = |amount| {
            Request::WalletGrant(WalletGrantParams {
                account: AccountRef::Id(AccountId(1)),
                currency: CurrencyName::Credits,
                amount,
            })
            .validate()
        };
        assert!(wallet(-WALLET_GRANT_MAX).is_ok() && wallet(WALLET_GRANT_MAX).is_ok());
        for amount in [0, WALLET_GRANT_MAX + 1, i64::MIN] {
            assert_eq!(wallet(amount).unwrap_err().code, AdminError::INVALID_PARAMS);
        }
        // A collection change names a prefab or a kind.
        let collection = |prefab: Option<&str>, kind| {
            Request::CollectionRemove(CollectionParams {
                account: AccountRef::Id(AccountId(1)),
                prefab: prefab.map(|p| CollectableKey::new(p).unwrap()),
                kind,
            })
            .validate()
        };
        assert!(collection(Some("collections/mount/zq"), None).is_ok());
        assert!(collection(None, Some(CollectionKindName::Mount)).is_ok());
        assert_eq!(
            collection(None, None).unwrap_err().code,
            AdminError::INVALID_PARAMS
        );
        // A store grant names a product or a named list.
        let store = |product: Option<&str>, entitlement: Option<&str>| {
            Request::StoreGrant(StoreGrantParams {
                account: AccountRef::Id(AccountId(1)),
                product: product.map(str::to_owned),
                entitlement: entitlement.map(str::to_owned),
            })
            .validate()
        };
        assert!(store(Some("ZQ"), None).is_ok() && store(None, Some("ZQ")).is_ok());
        for refused in [store(None, None), store(Some("ZQ"), Some("ZQ"))] {
            assert_eq!(refused.unwrap_err().code, AdminError::INVALID_PARAMS);
        }
        // A claim's count and text go with its item, not with a key.
        let claim = |key: Option<&str>, count| {
            Request::ClaimsGrant(ClaimsGrantParams {
                account: AccountRef::Id(AccountId(1)),
                key: key.map(str::to_owned),
                item: key.is_none().then(|| PrefabPath::new("item/zq").unwrap()),
                count,
                text: None,
            })
            .validate()
        };
        assert!(claim(Some("zq"), None).is_ok() && claim(None, Some(2)).is_ok());
        let refused = claim(Some("zq"), Some(2)).unwrap_err();
        assert_eq!(refused.code, AdminError::INVALID_PARAMS);
        // A world takes a name, or else the tier of an adventure world, at most 15.
        let create = |name: Option<&str>, kind, tier| {
            Request::WorldCreate(WorldCreateParams {
                name: name.map(world_name),
                kind,
                seed: None,
                tier,
            })
            .validate()
        };
        assert!(create(Some("forest"), WorldKind::Adventure, None).is_ok());
        assert!(create(None, WorldKind::Adventure, Some(WORLD_TIER_MAX)).is_ok());
        for refused in [
            create(None, WorldKind::Adventure, Some(WORLD_TIER_MAX + 1)),
            create(None, WorldKind::Hub, Some(0)),
            create(Some("forest"), WorldKind::Adventure, Some(0)),
            create(None, WorldKind::Adventure, None),
            create(Some("forest"), WorldKind::Run, None),
        ] {
            assert_eq!(refused.unwrap_err().code, AdminError::INVALID_PARAMS);
        }
        let reset = Request::WorldReset(WorldResetParams {
            world: WorldRef::Id(WorldId(1)),
            confirm: false,
        });
        assert_eq!(
            reset.validate().unwrap_err().code,
            AdminError::INVALID_PARAMS
        );
        let skip = |confirm| {
            Request::ImportSkip(ImportSkipParams {
                account: AccountRef::Id(AccountId(1)),
                confirm,
            })
        };
        let refused = skip(false).validate().unwrap_err();
        assert_eq!(refused.code, AdminError::INVALID_PARAMS);
        assert!(refused.message.contains("confirm"), "{refused}");
        assert!(skip(true).validate().is_ok());
        let reset_profile = |confirm| {
            Request::AccountResetProfile(AccountResetProfileParams {
                account: AccountRef::Id(AccountId(1)),
                confirm,
            })
        };
        let refused = reset_profile(false).validate().unwrap_err();
        assert_eq!(refused.code, AdminError::INVALID_PARAMS);
        assert!(refused.message.contains("confirm"), "{refused}");
        assert!(reset_profile(true).validate().is_ok());
        assert_eq!(
            Request::from_method_params("account.reset_profile", Some(json!({"account": 1})))
                .unwrap_err()
                .code,
            AdminError::INVALID_PARAMS,
            "confirm is required on the wire"
        );
        assert_eq!(
            Request::from_method_params("import.skip", Some(json!({"account": 1})))
                .unwrap_err()
                .code,
            AdminError::INVALID_PARAMS,
            "confirm is required on the wire"
        );

        let account = || AccountRef::Id(AccountId(3));
        let prefab = || PrefabPath::new("item/zq_potion").unwrap();
        for (count, ok) in [
            (0, false),
            (1, true),
            (GRANT_MAX, true),
            (GRANT_MAX + 1, false),
        ] {
            let grant = Request::InventoryGrant(InventoryGrantParams {
                account: account(),
                prefab: prefab(),
                count,
            });
            assert_eq!(grant.validate().is_ok(), ok, "count {count}");
        }
        let remove = |count| {
            Request::InventoryRemove(InventoryRemoveParams {
                account: account(),
                container: ContainerName::Bag,
                slot: 0,
                count,
            })
        };
        assert!(remove(None).validate().is_ok() && remove(Some(1)).validate().is_ok());
        assert!(remove(Some(0)).validate().is_err());
        let gear = |rarity, level, stats: Vec<StatGiven>| GearGrantParams {
            account: account(),
            prefab: Some(prefab()),
            item_type: None,
            rarity,
            level,
            stats,
            style: None,
            unchecked: false,
        };
        let stat = |stat, amount| StatGiven { stat, amount };
        let ok = |params: GearGrantParams| Request::GearGrant(params).validate().is_ok();
        assert!(ok(gear(Some(RARITY_MAX), Some(GEAR_LEVEL_MAX), Vec::new())));
        assert!(ok(gear(None, None, vec![stat(StatName::Jump, Some(1.0))])));
        assert!(!ok(gear(Some(RARITY_MAX + 1), None, Vec::new())));
        assert!(!ok(gear(None, Some(GEAR_LEVEL_MAX + 1), Vec::new())));
        assert!(!ok(gear(None, None, vec![stat(StatName::Jump, Some(0.0))])));
        assert!(!ok(gear(
            None,
            None,
            vec![stat(StatName::Jump, None), stat(StatName::Jump, Some(1.0))]
        )));
        assert!(!ok(gear(None, None, vec![stat(StatName::Jump, None); 6])));
        let both = GearGrantParams {
            item_type: Some(GearType::Hat),
            ..gear(None, None, Vec::new())
        };
        assert!(!ok(both));
        let gem = |tier, level| GemGrantParams {
            account: account(),
            prefab: Some(prefab()),
            element: None,
            size: None,
            ability: None,
            tier,
            level,
            stats: Vec::new(),
            unchecked: false,
        };
        let ok = |params: GemGrantParams| Request::GemGrant(params).validate().is_ok();
        assert!(ok(gem(Some(GEM_TIER_MAX), Some(GEM_LEVEL_MAX))));
        assert!(ok(gem(None, Some(1))) && ok(gem(None, None)));
        assert!(!ok(gem(Some(GEM_TIER_MAX + 1), Some(1))));
        assert!(!ok(gem(None, Some(0))));
        assert!(!ok(gem(None, Some(GEM_LEVEL_MAX + 1))));
        let element = GemGrantParams {
            element: Some(GemElement::Fire),
            ..gem(None, None)
        };
        assert!(!ok(element));
        let small_ability = GemGrantParams {
            prefab: None,
            size: Some(GemSize::Small),
            ability: Some(GemAbility::new("nova_stun").unwrap()),
            ..gem(None, None)
        };
        assert!(!ok(small_ability));

        for n in [0, AUDIT_TAIL_MAX + 1] {
            let tail = Request::AuditTail(AuditTailParams {
                n,
                action_prefix: None,
            });
            assert!(tail.validate().is_err(), "n = {n}");
        }
        let tail = Request::AuditTail(AuditTailParams {
            n: AUDIT_TAIL_MAX,
            action_prefix: Some("world.".to_owned()),
        });
        assert!(tail.validate().is_ok());
        let tail = Request::AuditTail(AuditTailParams {
            n: 5,
            action_prefix: Some(String::new()),
        });
        assert!(tail.validate().is_err());

        let protect = |label: &str| {
            Request::WorldProtect(WorldProtectParams {
                world: WorldRef::Id(WorldId(1)),
                aabb: Aabb::new([0, 0, 0], [1, 1, 1]).unwrap(),
                label: Some(label.to_owned()),
            })
        };
        assert!(protect("centre").validate().is_ok());
        assert!(protect("bad\u{1b}[0m").validate().is_err());
        assert!(protect(&"l".repeat(65)).validate().is_err());
    }

    fn act(action: PuppetAction) -> Request {
        Request::PuppetAct(PuppetActParams { puppet: 1, action })
    }

    /// Every action with the exact JSON it must produce.
    fn actions() -> Vec<(PuppetAction, Value)> {
        vec![
            (
                PuppetAction::Goto {
                    x: 1.0,
                    y: 2.0,
                    z: 3.0,
                },
                json!({"kind": "goto", "x": 1.0, "y": 2.0, "z": 3.0}),
            ),
            (
                PuppetAction::Teleport {
                    x: -1.5,
                    y: 64.0,
                    z: 0.0,
                },
                json!({"kind": "teleport", "x": -1.5, "y": 64.0, "z": 0.0}),
            ),
            (
                PuppetAction::Face { yaw_degrees: 90.0 },
                json!({"kind": "face", "yaw_degrees": 90.0}),
            ),
            (PuppetAction::Stop, json!({"kind": "stop"})),
            (
                PuppetAction::Attack { seconds: 3.0 },
                json!({"kind": "attack", "seconds": 3.0}),
            ),
            (
                PuppetAction::Ability {
                    path: Some(PrefabPath::new("abilities/icemage/icicledrop").unwrap()),
                    aim: Some([1.5, 64.0, -2.0]),
                },
                json!({"kind": "ability", "path": "abilities/icemage/icicledrop",
                       "aim": [1.5, 64.0, -2.0]}),
            ),
            (PuppetAction::Shoot, json!({"kind": "shoot"})),
            (PuppetAction::Fight, json!({"kind": "fight"})),
            (
                PuppetAction::Follow {
                    entity: EntityRef::Id(70_001),
                },
                json!({"kind": "follow", "entity": 70_001}),
            ),
            (
                PuppetAction::Spawn {
                    mob: MobName::new("tortoise_small").unwrap(),
                    count: 2,
                },
                json!({"kind": "spawn", "mob": "tortoise_small", "count": 2}),
            ),
            (PuppetAction::Despawn, json!({"kind": "despawn"})),
            (
                PuppetAction::Titan {
                    floor: 1,
                    difficulty: TowerDifficulty::Ultra,
                },
                json!({"kind": "titan", "floor": 1, "difficulty": "ultra"}),
            ),
            (
                PuppetAction::Say {
                    text: ChatText::new("hello there").unwrap(),
                    channel: ChatChannel::World,
                },
                json!({"kind": "say", "text": "hello there", "channel": "world"}),
            ),
            (PuppetAction::Jump, json!({"kind": "jump"})),
            (
                PuppetAction::Emote {
                    emote: Emote::Dance,
                },
                json!({"kind": "emote", "emote": "dance"}),
            ),
            (
                PuppetAction::Class {
                    class: ClassName::new("knight").unwrap(),
                },
                json!({"kind": "class", "class": "knight"}),
            ),
            (
                PuppetAction::Wander { radius: 6.0 },
                json!({"kind": "wander", "radius": 6.0}),
            ),
            (
                PuppetAction::Equip {
                    prefab: PrefabPath::new("equipment/zq_hat").unwrap(),
                },
                json!({"kind": "equip", "prefab": "equipment/zq_hat"}),
            ),
            (
                PuppetAction::World {
                    world: WorldRef::Id(WorldId(2)),
                },
                json!({"kind": "world", "world": 2}),
            ),
            (
                PuppetAction::Style {
                    style: StyleName::new("zq_hat_style.blueprint").unwrap(),
                },
                json!({"kind": "style", "style": "zq_hat_style.blueprint"}),
            ),
            (
                PuppetAction::Unstyle {
                    style: StyleName::new("zq_hat_style.blueprint").unwrap(),
                },
                json!({"kind": "unstyle", "style": "zq_hat_style.blueprint"}),
            ),
            (
                PuppetAction::Costume {
                    costume: StyleName::new("zq_pirate").unwrap(),
                },
                json!({"kind": "costume", "costume": "zq_pirate"}),
            ),
            (
                PuppetAction::Uncostume {
                    costume: StyleName::new("zq_pirate").unwrap(),
                },
                json!({"kind": "uncostume", "costume": "zq_pirate"}),
            ),
            (
                PuppetAction::Choose {
                    collection: CollectionKindName::Ally,
                    prefab: PrefabPath::new("collections/pet/zq").unwrap(),
                },
                json!({"kind": "choose", "collection": "ally", "prefab": "collections/pet/zq"}),
            ),
            (
                PuppetAction::Unchoose {
                    collection: CollectionKindName::Ally,
                    prefab: PrefabPath::new("collections/pet/zq").unwrap(),
                },
                json!({"kind": "unchoose", "collection": "ally", "prefab": "collections/pet/zq"}),
            ),
        ]
    }

    #[test]
    fn puppet_actions_round_trip() {
        let actions = actions();
        let mut names = BTreeSet::new();
        for (action, expected) in &actions {
            let kind = expected["kind"].as_str().unwrap();
            assert_eq!(action.name(), kind);
            assert_eq!(action.to_string(), kind);
            assert_eq!(&serde_json::to_value(action).unwrap(), expected, "{kind}");
            assert_eq!(
                &serde_json::from_value::<PuppetAction>(expected.clone()).unwrap(),
                action,
                "{kind}"
            );
            let request = act(action.clone());
            assert!(request.validate().is_ok(), "{kind}");
            let line = encode_request(7, None, &request).unwrap();
            assert_eq!(decode_request(&line).unwrap(), (7, None, request));
            assert!(names.insert(kind), "{kind} sampled twice");
        }
        assert_eq!(names.len(), 25, "every action is sampled");

        // An ability without a path or an aim is the bar's class ability.
        let bare = PuppetAction::Ability {
            path: None,
            aim: None,
        };
        assert_eq!(
            serde_json::to_value(&bare).unwrap(),
            json!({"kind": "ability"})
        );
        assert_eq!(
            serde_json::from_value::<PuppetAction>(json!({"kind": "ability"})).unwrap(),
            bare
        );

        // A player to follow by name.
        assert_eq!(
            serde_json::from_value::<PuppetAction>(json!({"kind": "follow", "entity": "Rick"}))
                .unwrap(),
            PuppetAction::Follow {
                entity: EntityRef::Name(DisplayName::new("Rick").unwrap())
            }
        );

        // A line goes on the say channel unless another is given, and Debug omits the text.
        let said =
            serde_json::from_value::<PuppetAction>(json!({"kind": "say", "text": " hi "})).unwrap();
        assert_eq!(
            said,
            PuppetAction::Say {
                text: ChatText::new("hi").unwrap(),
                channel: ChatChannel::Say,
            }
        );
        let text = format!("{said:?}");
        assert!(!text.contains("hi\""), "{text}");
        assert!(text.contains("2 chars"), "{text}");

        // Whole numbers are coordinates too.
        assert_eq!(
            serde_json::from_value::<PuppetAction>(
                json!({"kind": "goto", "x": 1, "y": 2, "z": -3})
            )
            .unwrap(),
            PuppetAction::Goto {
                x: 1.0,
                y: 2.0,
                z: -3.0
            }
        );
    }

    #[test]
    fn puppet_params_reject_bad_members() {
        for (method, params) in [
            ("puppet.add", json!({})),
            ("puppet.add", json!({"account": 3, "visble": true})),
            (
                "puppet.add",
                json!({"account": 3, "name": "me@example.com"}),
            ),
            ("puppet.add", json!({"account": 3, "world": "9lives"})),
            ("puppet.status", json!({})),
            ("puppet.status", json!({"puppet": -1})),
            ("puppet.status", json!({"puppet": 1, "verbose": true})),
            ("puppet.remove", json!({"puppet": "1"})),
            ("puppet.act", json!({"puppet": 1})),
            ("puppet.act", json!({"puppet": 1, "action": "stop"})),
            (
                "puppet.act",
                json!({"puppet": 1, "action": {"kind": "dance"}}),
            ),
            (
                "puppet.act",
                json!({"puppet": 1, "action": {"x": 1, "y": 2, "z": 3}}),
            ),
            (
                "puppet.act",
                json!({"puppet": 1, "action": {"kind": "goto", "x": 1, "y": 2}}),
            ),
            (
                "puppet.act",
                json!({"puppet": 1, "action": {"kind": "goto", "x": 1, "y": 2, "z": 3, "w": 4}}),
            ),
            // Unknown members of an action without arguments are refused as well.
            (
                "puppet.act",
                json!({"puppet": 1, "action": {"kind": "stop", "seconds": 3}}),
            ),
            (
                "puppet.act",
                json!({"puppet": 1, "action": {"kind": "despawn", "all": true}}),
            ),
            (
                "puppet.act",
                json!({"puppet": 1, "action": {"kind": "spawn", "mob": "Trex", "count": 1}}),
            ),
            (
                "puppet.act",
                json!({"puppet": 1, "action": {"kind": "spawn", "mob": "trex", "count": 1.5}}),
            ),
            (
                "puppet.act",
                json!({"puppet": 1, "action": {"kind": "follow", "entity": -2}}),
            ),
            (
                "puppet.act",
                json!({"puppet": 1, "action": {"kind": "say", "text": "   "}}),
            ),
            (
                "puppet.act",
                json!({"puppet": 1, "action": {"kind": "say", "text": "a\u{1b}b"}}),
            ),
            (
                "puppet.act",
                json!({"puppet": 1, "action": {"kind": "say", "text": "x".repeat(201)}}),
            ),
            (
                "puppet.act",
                json!({"puppet": 1, "action": {"kind": "say", "text": "hi", "channel": "global"}}),
            ),
            (
                "puppet.act",
                json!({"puppet": 1, "action": {"kind": "emote", "emote": "moonwalk"}}),
            ),
            (
                "puppet.act",
                json!({"puppet": 1, "action": {"kind": "class", "class": "Knight"}}),
            ),
            (
                "puppet.act",
                json!({"puppet": 1, "action": {"kind": "jump", "height": 3}}),
            ),
            ("puppet.list", json!({"all": true})),
        ] {
            let error = Request::from_method_params(method, Some(params.clone())).unwrap_err();
            assert_eq!(error.code, AdminError::INVALID_PARAMS, "{method} {params}");
        }

        // visible defaults to false; world and name may be left out.
        assert_eq!(
            Request::from_method_params("puppet.add", Some(json!({"account": "#3"}))).unwrap(),
            Request::PuppetAdd(PuppetAddParams {
                account: AccountRef::Id(AccountId(3)),
                world: None,
                name: None,
                visible: false,
            })
        );
        assert_eq!(
            Request::from_method_params("puppet.list", Some(json!({}))).unwrap(),
            Request::PuppetList
        );
    }

    #[test]
    fn object_rotation_counts_quarter_turns() {
        let request = |rotation| {
            Request::from_method_params(
                "world.place_object",
                Some(json!({"world": 1, "prefab": "placeable/chest_community",
                    "at": [0, 1, 2], "rotation": rotation})),
            )
        };
        assert!(request(3).unwrap().validate().is_ok());
        assert!(request(4).unwrap().validate().is_err());
    }

    #[test]
    fn puppet_actions_keep_to_their_ranges() {
        let goto = |x, y, z| act(PuppetAction::Goto { x, y, z });
        let teleport = |x, y, z| act(PuppetAction::Teleport { x, y, z });
        for ok in [
            goto(0.0, 0.0, 0.0),
            goto(PUPPET_COORDINATE_MAX, -PUPPET_COORDINATE_MAX, 12.5),
            teleport(-PUPPET_COORDINATE_MAX, 64.0, PUPPET_COORDINATE_MAX),
            act(PuppetAction::Face {
                yaw_degrees: -720.0,
            }),
            act(PuppetAction::Attack {
                seconds: PUPPET_ATTACK_MIN_SECONDS,
            }),
            act(PuppetAction::Attack {
                seconds: PUPPET_ATTACK_MAX_SECONDS,
            }),
            act(PuppetAction::Spawn {
                mob: MobName::new("trex").unwrap(),
                count: 1,
            }),
            act(PuppetAction::Spawn {
                mob: MobName::new("trex").unwrap(),
                count: PUPPET_SPAWN_MAX,
            }),
        ] {
            assert!(ok.validate().is_ok(), "{ok:?}");
        }

        for (bad, rule) in [
            (
                act(PuppetAction::Ability {
                    path: None,
                    aim: Some([0.0; 3]),
                }),
                "an aim goes with",
            ),
            (act(PuppetAction::Wander { radius: 0.0 }), "radius"),
            (act(PuppetAction::Wander { radius: 32.5 }), "radius"),
            (act(PuppetAction::Wander { radius: f32::NAN }), "radius"),
            (goto(f32::NAN, 0.0, 0.0), "x must be"),
            (goto(0.0, f32::INFINITY, 0.0), "y must be"),
            (goto(0.0, 0.0, 1.0e6 + 1.0), "z must be"),
            (teleport(-2.0e6, 0.0, 0.0), "x must be"),
            (teleport(0.0, 0.0, f32::NEG_INFINITY), "z must be"),
            (
                act(PuppetAction::Face {
                    yaw_degrees: f32::NAN,
                }),
                "finite angle",
            ),
            (act(PuppetAction::Attack { seconds: 0.05 }), "seconds"),
            (act(PuppetAction::Attack { seconds: 60.5 }), "seconds"),
            (act(PuppetAction::Attack { seconds: f32::NAN }), "seconds"),
            (
                act(PuppetAction::Spawn {
                    mob: MobName::new("trex").unwrap(),
                    count: 0,
                }),
                "count",
            ),
            (
                act(PuppetAction::Spawn {
                    mob: MobName::new("trex").unwrap(),
                    count: PUPPET_SPAWN_MAX + 1,
                }),
                "count",
            ),
        ] {
            let error = bad.validate().unwrap_err();
            assert_eq!(error.code, AdminError::INVALID_PARAMS, "{bad:?}");
            assert!(error.message.contains(rule), "{bad:?}: {error}");
        }

        // On the wire too: a value too large for f32 arrives as infinity and is refused.
        let line = br#"{"id": 1, "method": "puppet.act", "params": {"puppet": 1,
            "action": {"kind": "teleport", "x": 1e300, "y": 0, "z": 0}}}"#;
        let rejected = decode_request(line).unwrap_err();
        assert_eq!(rejected.id, Some(1));
        assert_eq!(rejected.error.code, AdminError::INVALID_PARAMS);
        let line = br#"{"id": 2, "method": "puppet.act", "params": {"puppet": 1,
            "action": {"kind": "spawn", "mob": "trex", "count": 6}}}"#;
        assert_eq!(
            decode_request(line).unwrap_err().error.code,
            AdminError::INVALID_PARAMS
        );
    }

    #[test]
    fn redaction_keeps_kind_drops_value() {
        for (message, expected) in [
            (
                "invalid type: integer `12345678`, expected a string",
                "invalid type: integer, expected a string",
            ),
            (
                "invalid value: integer `-5`, expected u64",
                "invalid value: integer, expected u64",
            ),
            (
                "invalid type: floating point `1.5`, expected u32",
                "invalid type: floating point, expected u32",
            ),
            (
                "invalid type: boolean `true`, expected a local id",
                "invalid type: boolean, expected a local id",
            ),
            (
                "invalid type: character ```, expected a string",
                "invalid type: character, expected a string",
            ),
            (
                r#"invalid type: string "a\"b`c, expected d", expected a boolean"#,
                "invalid type: string, expected a boolean",
            ),
            (
                "unknown variant `me@example.com`, expected `merge` or `remote_wins`",
                "unknown variant, expected `merge` or `remote_wins`",
            ),
            (
                "unknown variant `x`, expected y`, expected `hub` or `adventure`",
                "unknown variant, expected `hub` or `adventure`",
            ),
            // Nothing caller-supplied, or names rather than values: unchanged.
            ("missing field `account`", "missing field `account`"),
            (
                "unknown field `dryrun`, expected one of `account`, `mode`",
                "unknown field `dryrun`, expected one of `account`, `mode`",
            ),
            (
                "invalid length 2, expected an array of length 3",
                "invalid length 2, expected an array of length 3",
            ),
            // An unterminated value is dropped, not shown.
            ("invalid type: string \"12345678", "invalid type: string"),
        ] {
            assert_eq!(redact_values(message), expected, "{message}");
        }
    }

    #[test]
    fn invalid_params_never_echo_values() {
        for params in [
            json!({"glyph_account_id": 12_345_678}),
            json!({"glyph_account_id": "12345678", "display_name": 12_345_678}),
            json!({"glyph_account_id": "someone@example.com"}),
            json!({"glyph_account_id": "12345678", "display_name": "someone@example.com"}),
        ] {
            let error = Request::from_method_params("account.allow", Some(params)).unwrap_err();
            assert_eq!(error.code, AdminError::INVALID_PARAMS);
            for secret in ["12345678", "someone@example.com"] {
                assert!(!error.message.contains(secret), "{}", error.message);
                assert!(!error.to_string().contains(secret), "{error}");
            }
        }
        let error = Request::from_method_params(
            "import.apply",
            Some(json!({"account": 1, "mode": "someone@example.com",
                        "include_cornerstone": false, "dry_run": true})),
        )
        .unwrap_err();
        assert!(!error.message.contains("someone@example.com"), "{error}");
        assert!(error.message.contains("unknown variant"), "{error}");
    }

    #[test]
    fn quoting_escapes_and_truncates() {
        assert_eq!(quote_for_message("a\nb"), "\"a\\nb\"");
        assert_eq!(
            quote_for_message(&"y".repeat(41)),
            format!("\"{}...\"", "y".repeat(40))
        );
    }
}
