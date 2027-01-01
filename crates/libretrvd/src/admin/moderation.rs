//! The admin methods of moderation and server operations (`crate::moderation`). They cover bans,
//! mutes, trade blocks and kicks of accounts and their history, notes and alt links
//! (`account.record`), and the address deny list (`access.*`). They also cover the spam reports,
//! announcements, the message of the day, the maintenance lock, the scheduled shutdown, backups,
//! and an online player's `!` command line (`player.command`). Each change is audited, by the
//! store with its row or here.

use std::sync::Arc;

use crate::world::host::WorldHost;
use libretrv_admin::results::{
    AboutAccount, AccountRecord, AccountSanctions, AddressBanInfo, AllowedApp, AltInfo, Announced,
    ClassLevel, CommandReply, Denied, Kicked, Lifted, NoteInfo, ReportInfo, SanctionInfo,
    SanctionKindName, Sanctioned, ServerState, ShutdownInfo,
};
use libretrv_admin::{
    AccountParams, AccountRef, AdminError, BannerParams, DeniedListParams, DenyParams, KickParams,
    KickTo, LockParams, MotdParams, MuteChannelName, NoteParams, NoticeParams, PlayerCommandParams,
    ReportResolveParams, ReportsListParams, SHUTDOWN_SECONDS_DEFAULT, SanctionLiftParams,
    ServerSayParams, ShutdownParams, SiteThemeParams, UndenyParams, to_result,
};
use libretrv_codec::RawMessage;
use libretrv_store::{
    AccountId, Actor, AddressBanRow, MuteChannel, NewSanction, NoteRow, ReportRow, SanctionKind,
    SanctionRow, ServerSetting, SiteSetting, Store,
};
use serde_json::Value;
use time::OffsetDateTime;

use super::{Backend, JobError, audit, existing, label, resolve_world, timestamp};
use crate::moderation::{self as moderation, muted_line};
use crate::protocol;
use crate::sessions::Session;
use crate::world::classes::CLASS_NUMBERS;

/// How long a kicked or banned player's client has to show why before its session ends.
const KICK_LINE_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

fn mute_channel(name: MuteChannelName) -> MuteChannel {
    match name {
        MuteChannelName::Say => MuteChannel::Say,
        MuteChannelName::World => MuteChannel::World,
        MuteChannelName::Global => MuteChannel::Global,
        MuteChannelName::Club => MuteChannel::Club,
        MuteChannelName::Whisper => MuteChannel::Whisper,
    }
}

fn channel_name(channel: MuteChannel) -> MuteChannelName {
    match channel {
        MuteChannel::Say => MuteChannelName::Say,
        MuteChannel::World => MuteChannelName::World,
        MuteChannel::Global => MuteChannelName::Global,
        MuteChannel::Club => MuteChannelName::Club,
        MuteChannel::Whisper => MuteChannelName::Whisper,
    }
}

fn kind_name(kind: SanctionKind) -> SanctionKindName {
    match kind {
        SanctionKind::Ban => SanctionKindName::Ban,
        SanctionKind::Mute => SanctionKindName::Mute,
        SanctionKind::Kick => SanctionKindName::Kick,
        SanctionKind::Trade => SanctionKindName::Trade,
    }
}

fn note_info(row: NoteRow) -> NoteInfo {
    NoteInfo {
        id: u64::try_from(row.id).unwrap_or(0),
        author: row.author,
        text: row.text,
        created_at: timestamp(row.created_at),
    }
}

fn ban_info(
    store: &mut Store,
    row: &AddressBanRow,
    now: OffsetDateTime,
) -> Result<AddressBanInfo, JobError> {
    let account = match row.account {
        Some(id) => Some(label_of(store, id)?),
        None => None,
    };
    Ok(AddressBanInfo {
        id: u64::try_from(row.id).unwrap_or(0),
        network: row.network.clone(),
        account,
        reason: row.reason.clone(),
        created_at: timestamp(row.created_at),
        ends_at: row.ends_at.map(timestamp),
        lifted_at: row.lifted_at.map(timestamp),
        in_force: row.in_force(now),
    })
}

/// A network as the deny list keeps it: `192.0.2.0/24` with its host bits cleared, or one
/// address, an IPv4-mapped one as IPv4 (`crate::net::canonical_ip`).
fn canonical_network(text: &str) -> Result<String, AdminError> {
    if let Ok(net) = text.parse::<ipnet::IpNet>() {
        return Ok(net.trunc().to_string());
    }
    let ip = text
        .parse::<std::net::IpAddr>()
        .map_err(|_| AdminError::invalid_params(format!("{text:?} is no address or network")))?;
    Ok(crate::net::canonical_ip(ip).to_string())
}

/// An account's label by id: its display name when it has one.
pub(super) fn label_of(
    store: &mut Store,
    id: AccountId,
) -> Result<libretrv_admin::results::AccountLabel, JobError> {
    Ok(label(&existing(store, id)?))
}

pub(super) fn sanction_info(
    store: &mut Store,
    row: &SanctionRow,
    now: OffsetDateTime,
) -> Result<SanctionInfo, JobError> {
    Ok(SanctionInfo {
        id: u64::try_from(row.id).unwrap_or(0),
        account: label_of(store, row.account)?,
        kind: kind_name(row.kind),
        channel: row.channel.map(channel_name),
        reason: row.reason.clone(),
        created_at: timestamp(row.created_at),
        ends_at: row.ends_at.map(timestamp),
        lifted_at: row.lifted_at.map(timestamp),
        in_force: row.in_force(now),
        author: row.author.clone(),
        told: row.told.clone(),
    })
}

fn report_info(store: &mut Store, row: &ReportRow) -> Result<ReportInfo, JobError> {
    let (against_open, _) = store.moderation().reports_against(row.reported)?;
    Ok(ReportInfo {
        id: u64::try_from(row.id).unwrap_or(0),
        reporter: label_of(store, row.reporter)?,
        reported: label_of(store, row.reported)?,
        created_at: timestamp(row.created_at),
        resolved_at: row.resolved_at.map(timestamp),
        outcome: row.outcome.clone(),
        against_open,
    })
}

impl Backend {
    /// `account.ban` and `account.mute`: the sanction kept, then a banned player online leaves
    /// and a muted one is told and refused its lines from now on.
    #[expect(clippy::too_many_arguments, reason = "the request's own fields")]
    pub(super) async fn sanction(
        &self,
        actor: Actor,
        kind: SanctionKind,
        account: AccountRef,
        reason: String,
        minutes: Option<u32>,
        told: Option<String>,
        channel: Option<MuteChannelName>,
    ) -> Result<Value, AdminError> {
        let id = self.account_id(account).await?;
        let now = OffsetDateTime::now_utc();
        let ends_at = minutes.map(|minutes| now + time::Duration::minutes(i64::from(minutes)));
        let channel = channel.map(mute_channel);
        let author = self.author(actor).await?;
        let (leave, sanction) = self
            .store(move |store| {
                let mut leave = vec![id];
                if kind == SanctionKind::Ban {
                    leave.extend(store.auth().other_characters(id)?);
                }
                let leave = leave.into_iter().map(|id| {
                    let glyph = existing(store, id)?.glyph_account_id().parse::<u64>().ok();
                    Ok((glyph, id))
                });
                let leave = leave.collect::<Result<Vec<_>, JobError>>()?;
                let new = NewSanction {
                    kind,
                    channel,
                    reason: &reason,
                    ends_at,
                    told: told.as_deref(),
                };
                let row = (store.moderation()).sanction_by(actor, Some(&author), id, &new)?;
                Ok((leave, sanction_info(store, &row, now)?))
            })
            .await?;
        let online = match kind {
            SanctionKind::Ban => {
                self.shared.network.something_changed();
                let mut online = false;
                for (glyph, id) in leave {
                    self.shared.registry.stop_login(glyph);
                    if let Some(session) = self.shared.registry.of_account(id) {
                        online = true;
                        session.post_line(self.banned_line(id).await);
                        self.end_soon(session, "an admin banned the account");
                    }
                }
                online
            }
            // Its trade or listing at a post ends, and its player is told
            // (`crate::world::host::trade`).
            SanctionKind::Trade => match self.shared.worlds.of_account(id) {
                Some((_, instance)) => {
                    let end =
                        move |_: &mut Store, host: &mut WorldHost| Ok(host.trade_block_made(id));
                    Self::run_on(instance.host.clone(), end).await?
                }
                None => false,
            },
            SanctionKind::Mute | SanctionKind::Kick => match self.shared.registry.of_account(id) {
                Some(session) => {
                    moderation::load_mutes(&self.shared, &session).await;
                    let line = muted_line(channel, ends_at);
                    session.post_line(protocol::system_line(session.id, &line));
                    true
                }
                None => false,
            },
        };
        to_result(&Sanctioned { sanction, online })
    }

    /// What tells a client in the game that `account` was just banned: the answer that a login
    /// of it gets, which New Dawn's client takes at any time.
    async fn banned_line(&self, account: AccountId) -> RawMessage {
        let why = moderation::ban_text(&self.shared, account).await;
        let constant = self.shared.resp2_constant.as_u64();
        protocol::auth_resp2_banned(protocol::RESP2_TOKEN_MIN, constant, &why)
    }

    /// Ends `session` once its client had [`KICK_LINE_WAIT`] to show why.
    fn end_soon(&self, session: Arc<Session>, why: &'static str) {
        let shared = Arc::clone(&self.shared);
        self.shared.tracker.spawn(async move {
            tokio::time::sleep(KICK_LINE_WAIT).await;
            shared.registry.end(&session, why);
        });
    }

    /// `account.unban` and `account.unmute`: every one in force lifted, a ban for all characters
    /// of a player of the Network; an unmuted player online is told.
    pub(super) async fn lift(
        &self,
        actor: Actor,
        kind: SanctionKind,
        params: AccountParams,
    ) -> Result<Value, AdminError> {
        let id = self.account_id(params.account).await?;
        let (account, lifted) = self
            .store(move |store| {
                let account = label_of(store, id)?;
                let mut lifted = store.moderation().lift(actor, id, kind)?;
                if kind == SanctionKind::Ban {
                    for other in store.auth().other_characters(id)? {
                        lifted += store.moderation().lift(actor, other, kind)?;
                    }
                }
                Ok((account, lifted))
            })
            .await?;
        if lifted > 0 {
            self.tell_lifted(id, kind).await;
        }
        to_result(&Lifted {
            account,
            lifted: u32::try_from(lifted).unwrap_or(u32::MAX),
        })
    }

    /// Puts a lifted mute or trade block of `id` in force on its session, and tells its player.
    async fn tell_lifted(&self, id: AccountId, kind: SanctionKind) {
        if kind == SanctionKind::Ban {
            self.shared.network.something_changed();
        }
        let line = match kind {
            SanctionKind::Mute => "An admin lifted your chat mute.",
            SanctionKind::Trade => "An admin lifted your trade block.",
            SanctionKind::Ban | SanctionKind::Kick => return,
        };
        let Some(session) = self.shared.registry.of_account(id) else {
            return;
        };
        if kind == SanctionKind::Mute {
            moderation::load_mutes(&self.shared, &session).await;
        }
        session.post_line(protocol::system_line(session.id, line));
    }

    /// `sanctions.list`.
    pub(super) async fn sanctions_in_force(&self) -> Result<Value, AdminError> {
        let now = OffsetDateTime::now_utc();
        let held = self
            .store(move |store| {
                let rows = store.moderation().all_in_force(now)?;
                let infos = rows.iter().map(|row| sanction_info(store, row, now));
                infos.collect::<Result<Vec<_>, _>>()
            })
            .await?;
        to_result(&held)
    }

    /// `sanctions.lift`.
    pub(super) async fn lift_one(
        &self,
        actor: Actor,
        params: SanctionLiftParams,
    ) -> Result<Value, AdminError> {
        let id = i64::try_from(params.id).unwrap_or(i64::MAX);
        let (row, info) = self
            .store(move |store| {
                let row = store.moderation().lift_one(actor, id)?;
                let info = sanction_info(store, &row, OffsetDateTime::now_utc())?;
                Ok((row, info))
            })
            .await?;
        self.tell_lifted(row.account, row.kind).await;
        to_result(&info)
    }

    /// `account.sanctions`.
    pub(super) async fn sanctions(&self, params: AccountParams) -> Result<Value, AdminError> {
        let id = self.account_id(params.account).await?;
        let now = OffsetDateTime::now_utc();
        let history = self
            .store(move |store| {
                let account = label_of(store, id)?;
                let rows = store.moderation().history(id)?;
                let (reports_open, reports_all) = store.moderation().reports_against(id)?;
                let sanctions = rows
                    .iter()
                    .map(|row| sanction_info(store, row, now))
                    .collect::<Result<_, _>>()?;
                Ok(AccountSanctions {
                    account,
                    sanctions,
                    reports_open,
                    reports_all,
                })
            })
            .await?;
        to_result(&history)
    }

    /// `account.record`: what moderation knows of an account in one answer.
    pub(super) async fn record(&self, params: AccountParams) -> Result<Value, AdminError> {
        let id = self.account_id(params.account).await?;
        let now = OffsetDateTime::now_utc();
        let world = (self.shared.registry.of_account(id)).map(|session| session.assignment().world);
        let address_days = self.shared.moderation.address_days;
        let record = self
            .store(move |store| {
                let row = existing(store, id)?;
                let rows = store.moderation().history(id)?;
                let sanctions = rows
                    .iter()
                    .map(|row| sanction_info(store, row, now))
                    .collect::<Result<_, _>>()?;
                let (reports_open, reports_all) = store.moderation().reports_against(id)?;
                let notes = store.moderation().notes(id)?;
                let alts = store.moderation().alts(id)?;
                let alts = alts
                    .into_iter()
                    .map(|alt| {
                        Ok(AltInfo {
                            account: label_of(store, alt.account)?,
                            shared: alt.shared,
                            pcs: alt.pcs,
                            last_seen: timestamp(alt.last_seen),
                        })
                    })
                    .collect::<Result<_, JobError>>()?;
                let online_in = match world {
                    Some(world) => store.worlds().get(world)?.map(|world| world.name),
                    None => None,
                };
                Ok(AccountRecord {
                    account: label(&row),
                    last_login: row.last_login.map(timestamp),
                    online_in,
                    sanctions,
                    reports_open,
                    reports_all,
                    notes: notes.into_iter().map(note_info).collect(),
                    alts,
                    address_days,
                })
            })
            .await?;
        to_result(&record)
    }

    /// `account.about`.
    pub(super) async fn about(&self, params: AccountParams) -> Result<Value, AdminError> {
        let id = self.account_id(params.account).await?;
        let about = self
            .store(move |store| {
                let row = existing(store, id)?;
                let inviter = store.auth().inviter_of(id)?;
                let inviter = inviter.map(|by| label_of(store, by)).transpose()?;
                let invited = store.auth().referrals_counted(id)?;
                let wallet = store.wallets().get(id)?;
                let mut classes: Vec<ClassLevel> = (store.profile().characters(id)?.into_iter())
                    .filter_map(|class| {
                        let number = i64::from(class.class_id);
                        let (_, name) = CLASS_NUMBERS.iter().find(|(wire, _)| *wire == number)?;
                        Some(ClassLevel {
                            class: (*name).to_owned(),
                            level: class.level,
                        })
                    })
                    .collect();
                classes.sort_by_key(|class| std::cmp::Reverse(class.level));
                let apps = store.oauth().grants_of(id)?.into_iter();
                let (launchers, launcher_used_at) = store.auth().kept_sign_ins(id)?;
                Ok(AboutAccount {
                    account: label(&row),
                    joined: timestamp(row.created_at),
                    inviter,
                    invited,
                    credits: wallet.credits,
                    cubits: wallet.cubits,
                    classes,
                    apps: apps
                        .map(|app| AllowedApp {
                            name: app.name,
                            granted_at: timestamp(app.granted_at),
                            used_at: app.used_at.map(timestamp),
                        })
                        .collect(),
                    launchers,
                    launcher_used_at: launcher_used_at.map(timestamp),
                })
            })
            .await?;
        to_result(&about)
    }

    /// `account.note`, by `author`.
    pub(super) async fn note(
        &self,
        actor: Actor,
        author: String,
        params: NoteParams,
    ) -> Result<Value, AdminError> {
        let id = self.account_id(params.account).await?;
        let note = self
            .store(move |store| {
                existing(store, id)?;
                let row = store.moderation().note(actor, id, &author, &params.text)?;
                Ok(note_info(row))
            })
            .await?;
        to_result(&note)
    }

    /// `access.deny`: a network, or every address an account logged in from; then the live
    /// list is read again and the players online from a denied address are logged off.
    pub(super) async fn deny(&self, actor: Actor, params: DenyParams) -> Result<Value, AdminError> {
        let now = OffsetDateTime::now_utc();
        let ends_at =
            (params.minutes).map(|minutes| now + time::Duration::minutes(i64::from(minutes)));
        let reason = params.reason;
        let rows = match (params.network, params.account) {
            (Some(network), None) => {
                let network = canonical_network(&network)?;
                self.store(move |store| {
                    Ok(vec![
                        store.moderation().deny(actor, &network, &reason, ends_at)?,
                    ])
                })
                .await?
            }
            (None, Some(account)) => {
                let id = self.account_id(account).await?;
                self.store(move |store| {
                    existing(store, id)?;
                    Ok(store
                        .moderation()
                        .deny_account(actor, id, &reason, ends_at)?)
                })
                .await?
            }
            _ => {
                return Err(AdminError::invalid_params(
                    "give a network or an account, one of them",
                ));
            }
        };
        let ended = self.reload_denied().await?;
        let bans = self
            .store(move |store| rows.iter().map(|row| ban_info(store, row, now)).collect())
            .await?;
        to_result(&Denied {
            bans,
            ended: u32::try_from(ended).unwrap_or(u32::MAX),
        })
    }

    /// `access.undeny`.
    pub(super) async fn undeny(
        &self,
        actor: Actor,
        params: UndenyParams,
    ) -> Result<Value, AdminError> {
        let id = i64::try_from(params.id).unwrap_or(i64::MAX);
        let now = OffsetDateTime::now_utc();
        let ban = self
            .store(move |store| {
                let row = store.moderation().undeny(actor, id)?;
                ban_info(store, &row, now)
            })
            .await?;
        self.reload_denied().await?;
        to_result(&ban)
    }

    /// `access.denied`: the bans in force, or all with `all`.
    pub(super) async fn denied(&self, params: DeniedListParams) -> Result<Value, AdminError> {
        let now = OffsetDateTime::now_utc();
        let bans = self
            .store(move |store| {
                let rows = store.moderation().address_bans(params.all, now)?;
                rows.iter()
                    .map(|row| ban_info(store, row, now))
                    .collect::<Result<Vec<_>, _>>()
            })
            .await?;
        to_result(&bans)
    }

    /// Reads the deny list into trvd again ([`moderation::load_denied`]); how many sessions
    /// it ended.
    async fn reload_denied(&self) -> Result<usize, AdminError> {
        moderation::load_denied(&self.shared)
            .await
            .map_err(AdminError::internal)
    }

    /// `player.command`: an online account's player runs a `!` line (`crate::chat`), as its
    /// admin would in chat; audited with the command's name.
    pub(super) async fn player_command(
        &self,
        actor: Actor,
        params: PlayerCommandParams,
    ) -> Result<Value, AdminError> {
        let id = self.account_id(params.account).await?;
        if self.shared.registry.of_account(id).is_none() {
            return Err(AdminError::invalid_state(format!(
                "account #{} is not online",
                id.0
            )));
        }
        let line = params.line.as_str().to_owned();
        let reply = crate::chat::run_line(&self.shared, id, &line).await;
        let command = line.split_whitespace().next().unwrap_or("!").to_owned();
        let account = self
            .store(move |store| {
                let account = label_of(store, id)?;
                let target = format!("account:{}", id.0);
                audit(store, actor, "player.command", &target, &command)?;
                Ok(account)
            })
            .await?;
        to_result(&CommandReply { account, reply })
    }

    /// `session.kick`: the line first, then the session ended a moment later or the player sent
    /// to the hub; kept in the account's history.
    pub(super) async fn kick(&self, actor: Actor, params: KickParams) -> Result<Value, AdminError> {
        let id = self.account_id(params.account).await?;
        let session =
            self.shared.registry.of_account(id).ok_or_else(|| {
                AdminError::invalid_state(format!("account #{} is not online", id.0))
            })?;
        let world = session.assignment().world;
        let custom = params.line.as_ref().map(|line| line.as_str().to_owned());
        let reason = custom.clone().unwrap_or_else(|| "kicked".to_owned());
        let author = self.author(actor).await?;
        let (account, row, world_name) = self
            .store(move |store| {
                let account = label_of(store, id)?;
                let new = NewSanction {
                    kind: SanctionKind::Kick,
                    channel: None,
                    reason: &reason,
                    ends_at: None,
                    told: None,
                };
                let row = (store.moderation()).sanction_by(actor, Some(&author), id, &new)?;
                let world = store.worlds().get(world)?;
                Ok((account, row, world.map(|world| world.name)))
            })
            .await?;
        let line = match custom {
            Some(text) => protocol::system_line(session.id, &text),
            None => protocol::keyed_system_line(
                session.id,
                "$SlashCommand_Kick_KickedFromWorld",
                &[world_name.unwrap_or_default()],
            ),
        };
        session.post_line(line);
        match params.to {
            KickTo::Off => {
                self.end_soon(Arc::clone(&session), "an admin kicked the player");
            }
            KickTo::Hub => {
                crate::travel::change_world(
                    &self.shared,
                    &session,
                    crate::travel::Destination::Hub,
                )
                .await
                .map_err(|code| {
                    AdminError::invalid_state(format!(
                        "the move to the hub was refused (NM_WORLD_INFO code {code})"
                    ))
                })?;
            }
        }
        to_result(&Kicked {
            account,
            to: params.to,
            sanction: u64::try_from(row.id).unwrap_or(0),
        })
    }

    /// `reports.list`, newest first.
    pub(super) async fn reports(&self, params: ReportsListParams) -> Result<Value, AdminError> {
        let reports = self
            .store(move |store| {
                let rows = store.moderation().reports(params.all)?;
                rows.iter()
                    .rev()
                    .map(|row| report_info(store, row))
                    .collect::<Result<Vec<_>, _>>()
            })
            .await?;
        to_result(&reports)
    }

    /// `reports.resolve`.
    pub(super) async fn resolve(
        &self,
        actor: Actor,
        params: ReportResolveParams,
    ) -> Result<Value, AdminError> {
        let id = i64::try_from(params.id).unwrap_or(i64::MAX);
        let report = self
            .store(move |store| {
                let row = store.moderation().resolve(actor, id, &params.outcome)?;
                report_info(store, &row)
            })
            .await?;
        to_result(&report)
    }

    /// `server.say`: a system line to every player, or to one world's.
    pub(super) async fn say(
        &self,
        actor: Actor,
        params: ServerSayParams,
    ) -> Result<Value, AdminError> {
        let world = match params.world {
            Some(world) => Some(
                self.store(move |store| Ok(resolve_world(store, &world)?.id))
                    .await?,
            ),
            None => None,
        };
        let text = params.text.as_str().to_owned();
        let players = moderation::announce(&self.shared, world, |session| {
            protocol::system_line(session.id, &text)
        });
        let target =
            world.map_or_else(|| "server".to_owned(), |world| format!("world:{}", world.0));
        let note = format!("{players} players");
        self.store(move |store| Ok(audit(store, actor, "server.say", &target, &note)?))
            .await?;
        to_result(&Announced { players })
    }

    /// `server.motd`.
    pub(super) async fn motd(&self, actor: Actor, params: MotdParams) -> Result<Value, AdminError> {
        let text = params.text.map(|text| text.as_str().to_owned());
        let kept = text.clone();
        self.store(move |store| {
            Ok(store
                .moderation()
                .set_setting(actor, ServerSetting::Motd, kept.as_deref())?)
        })
        .await?;
        self.shared.moderation.set_motd(text);
        to_result(&self.server_state().await?)
    }

    /// `server.welcome`.
    pub(super) async fn welcome(
        &self,
        actor: Actor,
        params: libretrv_admin::WelcomeParams,
    ) -> Result<Value, AdminError> {
        let texts = (params.texts()).map_err(|why| AdminError::invalid_params(why.to_string()))?;
        let kept = (texts.as_ref())
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| AdminError::internal(error.to_string()))?;
        self.store(move |store| {
            let settings = [(SiteSetting::Welcome, kept.as_deref())];
            Ok(store.moderation().set_site_settings(actor, &settings)?)
        })
        .await?;
        self.shared.moderation.welcome.set(texts);
        to_result(&self.server_state().await?)
    }

    /// `server.notice`.
    pub(super) async fn notice(
        &self,
        actor: Actor,
        params: NoticeParams,
    ) -> Result<Value, AdminError> {
        let text = params.text.map(|text| text.as_str().to_owned());
        let kept = text.clone();
        self.store(move |store| {
            Ok(store
                .moderation()
                .set_site_settings(actor, &[(SiteSetting::Notice, kept.as_deref())])?)
        })
        .await?;
        self.shared.moderation.set_site(|site| site.notice = text);
        to_result(&self.server_state().await?)
    }

    /// `server.banner`.
    pub(super) async fn banner(
        &self,
        actor: Actor,
        params: BannerParams,
    ) -> Result<Value, AdminError> {
        let picture = params.picture.map(String::from);
        let link = params.link.map(String::from);
        let kept = (picture.clone(), link.clone());
        self.store(move |store| {
            let settings = [
                (SiteSetting::Banner, kept.0.as_deref()),
                (SiteSetting::BannerLink, kept.1.as_deref()),
            ];
            Ok(store.moderation().set_site_settings(actor, &settings)?)
        })
        .await?;
        self.shared.moderation.set_site(|site| {
            site.banner = picture;
            site.banner_link = link;
        });
        to_result(&self.server_state().await?)
    }

    /// `site.theme`.
    pub(super) async fn site_theme(
        &self,
        actor: Actor,
        params: SiteThemeParams,
    ) -> Result<Value, AdminError> {
        let theme = params.theme.map(String::from);
        let kept = theme.clone();
        self.store(move |store| {
            let settings = [(SiteSetting::Theme, kept.as_deref())];
            Ok(store.moderation().set_site_settings(actor, &settings)?)
        })
        .await?;
        self.shared.moderation.set_site(|site| site.theme = theme);
        to_result(&self.server_state().await?)
    }

    /// `server.lock`.
    pub(super) async fn lock(&self, actor: Actor, params: LockParams) -> Result<Value, AdminError> {
        let value = params.on.then_some("1");
        self.store(move |store| {
            Ok(store
                .moderation()
                .set_setting(actor, ServerSetting::Locked, value)?)
        })
        .await?;
        self.shared.moderation.set_locked(params.on);
        tracing::info!(on = params.on, "the maintenance lock was switched");
        to_result(&self.server_state().await?)
    }

    /// `server.shutdown`: a countdown started (or called off), audited.
    pub(super) async fn shutdown(
        &self,
        actor: Actor,
        params: ShutdownParams,
    ) -> Result<Value, AdminError> {
        let note = if params.cancel {
            if !moderation::cancel_shutdown(&self.shared) {
                return Err(AdminError::invalid_state("no shutdown is counting down"));
            }
            "called off".to_owned()
        } else {
            let seconds = u64::from(params.seconds.unwrap_or(SHUTDOWN_SECONDS_DEFAULT));
            moderation::schedule_shutdown(&self.shared, seconds, params.restart);
            let restart = if params.restart { ", restart" } else { "" };
            format!("in {seconds} s{restart}")
        };
        self.store(move |store| Ok(audit(store, actor, "server.shutdown", "server", &note)?))
            .await?;
        to_result(&self.server_state().await?)
    }

    /// `server.state`.
    pub(super) async fn server_state(&self) -> Result<ServerState, AdminError> {
        let open_reports = self
            .store(|store| Ok(store.moderation().reports(false)?.len()))
            .await?;
        let moderation = &self.shared.moderation;
        let now = OffsetDateTime::now_utc();
        let site = moderation.site();
        Ok(ServerState {
            locked: moderation.locked(),
            motd: moderation.motd(),
            welcome: moderation.welcome.shown().as_ref().clone(),
            welcome_set: moderation.welcome.own().is_some(),
            notice: site.notice,
            banner: site.banner,
            banner_link: site.banner_link,
            theme: site.theme,
            discord_app: site.discord_app,
            next_build: site.next_build,
            chat_links: (site.chat_links).unwrap_or_else(crate::chat_links::usual_sites),
            launcher_colours: site.launcher_colours,
            shutdown: moderation.countdown().map(|(at, restart)| ShutdownInfo {
                at: timestamp(at),
                seconds_left: u64::try_from((at - now).whole_seconds().max(0)).unwrap_or(0),
                restart,
            }),
            backup_failure: moderation.backup_failure(),
            open_reports: u32::try_from(open_reports).unwrap_or(u32::MAX),
            max_players: (self.shared.queue.cap())
                .map(|cap| u32::try_from(cap).unwrap_or(u32::MAX)),
            login_queue: u32::try_from(self.shared.queue.waiting()).unwrap_or(u32::MAX),
        })
    }
}
