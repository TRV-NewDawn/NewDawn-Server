//! trvctl: admin CLI for trvd, speaking the `libretrv-admin` protocol over trvd's admin socket.

pub mod cli;
mod render;

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64ct::{Base64, Encoding as _};
use clap::Parser;
use libretrv_admin::results::{
    AccountSummary, ApplyReport, AuditEntry, ClubSummary, DetachedClub, ItemMatch, ItemMatches,
    PendingLogin, ProtectedArea, PuppetStatus, WorldSummary,
};
use libretrv_admin::results::{
    AddressBanInfo, AdminInfo, AdminsReport, ApprovalInfo, CodeInfo, ListingReport, ReportInfo,
    SanctionInfo, TicketInfo, TradePostReport,
};
use libretrv_admin::webhooks::{
    HookAddress, HookFormat, WebhookParams, WebhookSaveParams, WebhookSwitchParams,
};
use libretrv_admin::world_map::{MapEndParams, MapLinkParams, WorldMapParams};
use libretrv_admin::{
    Aabb, AccountAllowParams, AccountParams, AccountRef, AccountResetProfileParams, AdminClient,
    AllowPendingParams, AuditTailParams, ClientError, CollectionListParams, CollectionParams,
    CornerstoneImportParams, GearGrantParams, GemAbility, GemElement, GemGrantParams, GemShorthand,
    ITEM_SEARCH_MAX, ImportApplyParams, ImportSkipParams, InventoryGrantParams,
    InventoryRemoveParams, ItemQuery, ItemSearchKind, ItemSearchParams, LevelSetParams,
    MAX_LINE_BYTES, MasteryGrantParams, MasterySetParams, NameSearchParams, PrefabPath,
    PuppetActParams, PuppetAction, PuppetAddParams, PuppetParams, Request, WorldAssignParams,
    WorldCreateParams, WorldDungeonPlaceParams, WorldKind, WorldParams, WorldPlaceObjectParams,
    WorldProtectParams, WorldProtectionParams, WorldPvpParams, WorldRegenParams, WorldResetParams,
    WorldTpParams, WorldUnprotectParams, WorldZoneParams, XpGrantParams,
};
use libretrv_admin::{
    AdventureParams, BadgesGrantParams, BoardsClearParams, BoardsShowParams, ChallengeStartParams,
    ClaimsGrantParams, ClubParams, CraftingSkillParams, DailySetParams, GardenAgeParams,
    GoldenThreadParams, MetricsSetParams, RestedSetParams, TomeSetParams,
};
use libretrv_admin::{BENCH_MINUTES_MAX, BenchSetParams, BenchShowParams, BenchStatus};
use libretrv_admin::{CurrencyName, PvpOpenParams, StoreGrantParams, WalletGrantParams};
use libretrv_admin::{ListingStateName, MarketCancelParams, MarketListParams};
use libretrv_admin::{TelemetryExportParams, TelemetryReportParams, TelemetrySection};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

pub use cli::Cli;
use cli::{
    AccountCommand, AdminCommand, AdventuresCommand, ApiCommand, AuditCommand, AuthCommand,
    BadgesCommand, BenchCommand, BoardsCommand, CaptchaCommand, ChallengeCommand, ClaimsCommand,
    ClubCommand, CollectionCommand, Command, CornerstoneCommand, CraftingCommand, DailyCommand,
    DataCommand, DungeonCommand, FeatureCommand, GardenCommand, GearCommand, GearSetArg,
    GemCommand, GoalCommand, GoldenThreadCommand, HookFormatArg, ImportCommand, IncludeArg,
    InviteCommand, ItemCommand, LevelCommand, ListingStateArg, MailCommand, MarketCommand,
    MasteryCommand, MetricsCommand, MobCommand, ModCommand, MuteChannelArg, OnOff, PuppetCommand,
    PvpCommand, RedeemCommand, RepeatArg, RestedCommand, RoleArg, ScheduleCommand, SecurityArg,
    ServerCommand, ShowcaseCommand, SignupArg, StoreCommand, TaskArg, TaskWhen, TelemetryCommand,
    TitlesCommand, TomeCommand, TradeCommand, WalletCommand, WebhookCommand, WorldCommand,
    WriteCommand, XpCommand,
};

/// Success.
pub const EXIT_OK: u8 = 0;
/// trvd answered with an error, the connection failed after connecting, or an
/// `import apply` was not confirmed or its dry run did not match the request.
pub const EXIT_ERROR: u8 = 1;
/// Invalid command line, or a required confirmation flag is missing.
pub const EXIT_USAGE: u8 = 2;
/// The admin socket could not be connected.
pub const EXIT_CONNECT: u8 = 3;

/// The streams [`run`] uses; tests substitute buffers.
pub struct Io<O, E, R> {
    /// Results: tables or JSON.
    pub out: O,
    /// Errors, warnings and the confirmation prompt.
    pub err: E,
    /// Answers to the confirmation prompt.
    pub input: R,
    /// Whether a person can answer the prompt.
    pub interactive: bool,
}

impl Io<io::Stdout, io::Stderr, io::StdinLock<'static>> {
    /// The process's standard streams; interactive when stdin and stderr are terminals.
    pub fn stdio() -> Self {
        let interactive = io::stdin().is_terminal() && io::stderr().is_terminal();
        Self {
            out: io::stdout(),
            err: io::stderr(),
            input: io::stdin().lock(),
            interactive,
        }
    }
}

/// Runs one trvctl invocation; `args` includes the program name. Returns the exit code
/// ([`EXIT_OK`], [`EXIT_ERROR`], [`EXIT_USAGE`] or [`EXIT_CONNECT`]).
pub async fn run<I, T, O, E, R>(args: I, io: &mut Io<O, E, R>) -> u8
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
    O: Write,
    E: Write,
    R: BufRead,
{
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error) => {
            let text = error.render().to_string();
            // Help and version go to stdout and succeed; everything else is a usage error.
            return if error.use_stderr() {
                let _ = io.err.write_all(text.as_bytes());
                EXIT_USAGE
            } else {
                let _ = io.out.write_all(text.as_bytes());
                EXIT_OK
            };
        }
    };
    let outcome = execute(cli, io).await;
    let flushed = io.out.flush();
    match outcome.and(flushed.map_err(Failure::Output)) {
        Ok(()) => EXIT_OK,
        Err(failure) => {
            // Whoever closed our stdout (e.g. `| head`) is not waiting for an explanation.
            let closed_pipe = matches!(&failure, Failure::Output(error) if error.kind() == io::ErrorKind::BrokenPipe);
            if !closed_pipe {
                let _ = writeln!(io.err, "trvctl: {failure}");
            }
            failure.exit_code()
        }
    }
}

/// What to send.
enum Plan {
    /// One request, one printed result.
    Call(Request),
    /// `import apply` without `--dry-run`: dry run, confirmation, then the real apply.
    Apply {
        params: ImportApplyParams,
        confirmed: bool,
    },
    /// A grant or an equip of an item named by words: the item found first (`item.search`, a
    /// choice when several match), then the request.
    Resolve { item: ItemQuery, wanted: Wanted },
    /// `telemetry export`: the request, and the file its JSON goes to instead of the output.
    Export {
        request: Request,
        output: Option<PathBuf>,
    },
    /// `auth ticket`: the request, and the file the ticket's text goes to.
    Ticket { request: Request, output: PathBuf },
    /// `showcase picture`: the request, and the new file the picture goes to.
    Picture { request: Request, output: PathBuf },
    /// `auth mail set` and `auth captcha set`: the request, its secret still to be read from the
    /// input.
    Secret { request: Request },
    /// `bench run`: the test at its first head count, all of them in turn, and the seconds
    /// measured at each.
    Bench {
        start: BenchSetParams,
        players: Vec<u32>,
        hold: u32,
    },
}

/// What a resolved item goes into.
enum Wanted {
    /// `item grant`.
    Item { account: AccountRef, count: u32 },
    /// `gear grant`: the request, the piece found its prefab.
    Gear(GearGrantParams),
    /// `gem grant`: the request, the gem found its prefab.
    Gem(GemGrantParams),
    /// `gem grant --ability`: the request, the empowered gem found its ability.
    Ability(GemGrantParams),
    /// `puppet act equip`.
    Equip { puppet: u32 },
}

impl Wanted {
    /// The items to look among.
    fn kind(&self) -> ItemSearchKind {
        match self {
            Self::Item { .. } => ItemSearchKind::Holdable,
            Self::Gear(_) => ItemSearchKind::Gear,
            Self::Gem(_) | Self::Ability(_) => ItemSearchKind::Gem,
            Self::Equip { .. } => ItemSearchKind::Equipment,
        }
    }
}

/// Why an invocation failed.
enum Failure {
    Usage(String),
    /// No item matches the words.
    NoMatch(String),
    /// Several items match and no one can choose: the words and the list.
    Ambiguous(String, String),
    /// The choice of an item was left empty.
    Cancelled,
    Connect(ClientError),
    Call {
        method: &'static str,
        error: ClientError,
    },
    /// The `import apply` preview was not a dry run of the requested apply.
    Preview(&'static str),
    Declined,
    /// The answer to the confirmation prompt could not be read.
    Input(io::Error),
    Output(io::Error),
    /// A file asked for (`-o`) could not be written.
    File(PathBuf, io::Error),
}

impl Failure {
    fn exit_code(&self) -> u8 {
        match self {
            Self::Usage(_) | Self::Ambiguous(..) => EXIT_USAGE,
            Self::Connect(_) => EXIT_CONNECT,
            Self::NoMatch(_) | Self::Cancelled => EXIT_ERROR,
            Self::Call { .. }
            | Self::Preview(_)
            | Self::Declined
            | Self::Input(_)
            | Self::Output(_)
            | Self::File(..) => EXIT_ERROR,
        }
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Output(error)
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(message) => f.write_str(message),
            Self::NoMatch(words) => write!(f, "no item matches {}", render::clean(words)),
            Self::Ambiguous(words, list) => write!(
                f,
                "several items match {}; give the prefab or more words:\n{list}",
                render::clean(words)
            ),
            Self::Cancelled => f.write_str("no item chosen; nothing was done"),
            Self::Connect(error) => {
                write!(f, "{error}")?;
                if let ClientError::Connect { source, .. } = error {
                    match source.kind() {
                        io::ErrorKind::PermissionDenied => {
                            f.write_str(" (is this user in the trvd-admin group?)")?;
                        }
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => {
                            f.write_str(" (is trvd running? see --socket)")?;
                        }
                        _ => {}
                    }
                }
                Ok(())
            }
            Self::Call { method, error } => {
                write!(f, "{method}: {}", render::clean(&error.to_string()))
            }
            Self::Preview(message) => write!(f, "import.apply: {message}"),
            Self::Declined => f.write_str("aborted; nothing was applied"),
            Self::Input(error) => {
                write!(f, "cannot read the answer ({error}); nothing was applied")
            }
            Self::Output(error) => write!(f, "cannot write output: {error}"),
            Self::File(path, error) => write!(
                f,
                "cannot write {}: {error}",
                render::clean(&path.display().to_string())
            ),
        }
    }
}

async fn execute<O, E, R>(cli: Cli, io: &mut Io<O, E, R>) -> Result<(), Failure>
where
    O: Write,
    E: Write,
    R: BufRead,
{
    let plan = plan(cli.command)?;
    let mut client = AdminClient::connect(&cli.socket)
        .await
        .map_err(Failure::Connect)?;
    match plan {
        Plan::Call(request) => {
            let value = call(&mut client, &request).await?;
            print_result(&mut io.out, &mut io.err, cli.json, &request, &value)?;
            Ok(())
        }
        Plan::Apply { params, confirmed } => {
            apply_import(&mut client, io, cli.json, params, confirmed).await
        }
        Plan::Resolve { item, wanted } => {
            let request = resolve(&mut client, io, &item, wanted).await?;
            request
                .validate()
                .map_err(|error| Failure::Usage(error.message))?;
            let value = call(&mut client, &request).await?;
            print_result(&mut io.out, &mut io.err, cli.json, &request, &value)?;
            Ok(())
        }
        Plan::Export { request, output } => {
            let value = call(&mut client, &request).await?;
            match output {
                None => print_result(&mut io.out, &mut io.err, cli.json, &request, &value)?,
                Some(path) => {
                    let bytes = write_private(&path, &value)
                        .map_err(|error| Failure::File(path.clone(), error))?;
                    let shown = render::clean(&path.display().to_string());
                    let what = request.method().replace('.', " ");
                    writeln!(io.out, "{what} written to {shown} ({bytes} bytes)")?;
                }
            }
            Ok(())
        }
        Plan::Secret { mut request } => {
            read_secret(io, &mut request)?;
            let value = call(&mut client, &request).await?;
            print_result(&mut io.out, &mut io.err, cli.json, &request, &value)?;
            Ok(())
        }
        Plan::Bench {
            start,
            players,
            hold,
        } => bench(&cli.socket, io, cli.json, start, (players, hold)).await,
        Plan::Ticket { request, output } => {
            let value = call(&mut client, &request).await?;
            let issued: libretrv_admin::results::IssuedTicket =
                serde_json::from_value(value).map_err(|error| Failure::Output(error.into()))?;
            write_private_text(&output, &issued.ticket)
                .map_err(|error| Failure::File(output.clone(), error))?;
            let shown = render::clean(&output.display().to_string());
            writeln!(
                io.out,
                "ticket for account {} written to {shown}; it logs in until {}",
                issued.account, issued.expires_at
            )?;
            Ok(())
        }
        Plan::Picture { request, output } => {
            let value = call(&mut client, &request).await?;
            let picture: libretrv_admin::showcase::ShowcasePicture =
                serde_json::from_value(value).map_err(|error| Failure::Output(error.into()))?;
            let png = Base64::decode_vec(&picture.png)
                .map_err(|error| Failure::Output(io::Error::other(error.to_string())))?;
            fs::File::create_new(&output)
                .and_then(|mut file| file.write_all(&png))
                .map_err(|error| Failure::File(output.clone(), error))?;
            let shown = render::clean(&output.display().to_string());
            writeln!(io.out, "picture of build {} written to {shown}", picture.id)?;
            Ok(())
        }
    }
}

/// The request of an `admin` verb.
fn admin_request(verb: AdminCommand) -> Request {
    use libretrv_admin::{
        AdminAddParams, AdminParams, AdminSetParams, AdminsSecondParams, ApprovalParams,
    };
    match verb {
        AdminCommand::List => Request::AdminsList,
        AdminCommand::Add { login, name, role } => Request::AdminsAdd(AdminAddParams {
            login,
            name,
            role: person_role(role),
        }),
        AdminCommand::Set { id, name, role } => Request::AdminsSet(AdminSetParams {
            id,
            name,
            role: role.map(person_role),
        }),
        AdminCommand::Remove { id } => Request::AdminsRemove(AdminParams { id }),
        AdminCommand::Second { state } => Request::AdminsSecond(AdminsSecondParams {
            on: state == OnOff::On,
        }),
        AdminCommand::Waiting => Request::ApprovalsList,
        AdminCommand::Refuse { id } => Request::ApprovalsRefuse(ApprovalParams { id }),
    }
}

fn person_role(role: RoleArg) -> libretrv_admin::PersonRole {
    use libretrv_admin::PersonRole;
    match role {
        RoleArg::Owner => PersonRole::Owner,
        RoleArg::Admin => PersonRole::Admin,
        RoleArg::Moderator => PersonRole::Moderator,
        RoleArg::EventHost => PersonRole::EventHost,
        RoleArg::ReadOnly => PersonRole::ReadOnly,
    }
}

/// The request of an `api` verb.
fn feature_request(verb: FeatureCommand) -> Request {
    let set = |on, features| Request::FeatureSet(libretrv_admin::FeatureSetParams { on, features });
    match verb {
        FeatureCommand::List => Request::FeatureList,
        FeatureCommand::On { features } => set(true, features),
        FeatureCommand::Off { features } => set(false, features),
    }
}

/// The request of a `mail` verb.
fn write_request(verb: WriteCommand) -> Request {
    use libretrv_admin::mailing::{MailPreviewParams, MailSendParams, MailStopParams};
    let (title, text, account, receivers, send) = match verb {
        WriteCommand::List => return Request::MailMailings,
        WriteCommand::Stop { id } => return Request::MailStop(MailStopParams { id }),
        WriteCommand::To {
            account,
            title,
            text,
            yes,
        } => (title, text, Some(account), None, yes),
        WriteCommand::News {
            title,
            text,
            receivers,
        } => (title, text, None, receivers, receivers.is_some()),
    };
    if send {
        Request::MailSend(MailSendParams {
            title,
            text,
            account,
            receivers,
        })
    } else {
        Request::MailPreview(MailPreviewParams {
            title,
            text,
            account,
        })
    }
}

/// The request of a `showcase` verb.
fn showcase_request(verb: ShowcaseCommand) -> Request {
    use libretrv_admin::showcase::{
        ShowcaseDecideParams, ShowcaseIdParams, ShowcaseListParams, ShowcaseOpenParams,
    };
    let decide = |id, reason: Option<String>| {
        let show = reason.is_none();
        Request::ShowcaseDecide(ShowcaseDecideParams { id, show, reason })
    };
    match verb {
        ShowcaseCommand::List { round } => Request::ShowcaseList(ShowcaseListParams { round }),
        ShowcaseCommand::Open {
            title,
            winners,
            minutes,
        } => Request::ShowcaseOpen(ShowcaseOpenParams {
            title,
            winners,
            minutes,
        }),
        ShowcaseCommand::Close { id } => Request::ShowcaseClose(ShowcaseIdParams { id }),
        ShowcaseCommand::Show { id } => decide(id, None),
        ShowcaseCommand::Refuse { id, reason } => decide(id, Some(reason)),
        ShowcaseCommand::Picture { id, .. } => Request::ShowcasePicture(ShowcaseIdParams { id }),
    }
}

/// The request of a `goal` verb.
fn goal_request(verb: GoalCommand) -> Result<Request, Failure> {
    use libretrv_admin::goals::{GoalDeleteParams, GoalGift, GoalSaveParams};
    let (id, goal) = match verb {
        GoalCommand::List => return Ok(Request::GoalsList),
        GoalCommand::Delete { id } => return Ok(Request::GoalsDelete(GoalDeleteParams { id })),
        GoalCommand::Add { goal } => (None, goal),
        GoalCommand::Edit { id, goal } => (Some(id), goal),
    };
    let items = goal.items.iter().map(|stack| stack_arg(stack));
    let items = items.collect::<Result<Vec<_>, _>>()?;
    if goal.everyone && items.is_empty() && goal.template.is_none() {
        return Err(Failure::Usage("--everyone needs a gift".to_owned()));
    }
    let gift = (!items.is_empty() || goal.template.is_some()).then_some(GoalGift {
        template: goal.template,
        items,
        text: goal.gift_text,
        everyone: goal.everyone,
    });
    Ok(Request::GoalsSave(GoalSaveParams {
        id,
        title: goal.title,
        text: goal.text,
        counts: goal.counts,
        target: goal.target,
        starts: goal.starts,
        ends: goal.ends,
        least: goal.least,
        gift,
    }))
}

/// The request of a `schedule` verb.
fn schedule_request(verb: ScheduleCommand) -> Result<Request, Failure> {
    use libretrv_admin::schedule::{ScheduleDeleteParams, SchedulePauseParams};
    Ok(match verb {
        ScheduleCommand::List => Request::ScheduleList,
        ScheduleCommand::Add { when, what } => task_request(None, when, what)?,
        ScheduleCommand::Edit { id, when, what } => task_request(Some(id), when, what)?,
        ScheduleCommand::Pause { id } => {
            Request::SchedulePause(SchedulePauseParams { id, paused: true })
        }
        ScheduleCommand::Resume { id } => {
            Request::SchedulePause(SchedulePauseParams { id, paused: false })
        }
        ScheduleCommand::Delete { id } => Request::ScheduleDelete(ScheduleDeleteParams { id }),
    })
}

fn task_request(id: Option<u64>, when: TaskWhen, what: TaskArg) -> Result<Request, Failure> {
    use libretrv_admin::schedule::{Repeat, ScheduleSaveParams};
    let request = match what {
        TaskArg::Say { text, world } => {
            Request::ServerSay(libretrv_admin::ServerSayParams { text, world })
        }
        TaskArg::Challenge { key, minutes } => {
            Request::ChallengeStart(libretrv_admin::ChallengeStartParams { key, minutes })
        }
        TaskArg::ChallengeStop => Request::ChallengeStop,
        TaskArg::Pvp {
            mode,
            map,
            kills,
            minutes,
        } => Request::PvpOpen(libretrv_admin::PvpOpenParams {
            mode,
            map,
            kills,
            minutes,
        }),
        TaskArg::WorldPvp { world, state } => Request::WorldPvp(libretrv_admin::WorldPvpParams {
            world,
            enabled: state == OnOff::On,
        }),
        TaskArg::Gift { items, text, days } => {
            Request::ClaimsGrantAll(libretrv_admin::operations::GrantAllParams {
                items: items
                    .iter()
                    .map(|stack| stack_arg(stack))
                    .collect::<Result<_, _>>()?,
                account: None,
                set: None,
                text,
                days,
            })
        }
        TaskArg::SignUp { mode } => Request::AuthSignup(libretrv_admin::AuthSignupParams {
            mode: Some(signup_mode(mode)),
            approval: None,
            web: None,
        }),
        TaskArg::Restart { seconds } => Request::ServerShutdown(libretrv_admin::ShutdownParams {
            seconds,
            restart: true,
            cancel: false,
        }),
    };
    let method = request.method().to_owned();
    let mut wire =
        serde_json::to_value(&request).map_err(|error| Failure::Usage(error.to_string()))?;
    Ok(Request::ScheduleSave(ScheduleSaveParams {
        id,
        name: when.name,
        at: when.at,
        zone: when.zone,
        repeat: match when.repeat {
            RepeatArg::Once => Repeat::Once,
            RepeatArg::Daily => Repeat::Daily,
            RepeatArg::Weekly => Repeat::Weekly,
        },
        method,
        params: wire.get_mut("params").map(serde_json::Value::take),
    }))
}

fn signup_mode(mode: SignupArg) -> libretrv_admin::SignupMode {
    match mode {
        SignupArg::Open => libretrv_admin::SignupMode::Open,
        SignupArg::Invite => libretrv_admin::SignupMode::Invite,
        SignupArg::Off => libretrv_admin::SignupMode::Off,
    }
}

fn api_request(verb: ApiCommand) -> Result<Request, Failure> {
    use libretrv_admin::app_requests::{
        ApiAppVerifyParams, ApiRequestAnswerParams, ApiRequestsParams,
    };
    use libretrv_admin::{
        ApiAppAddParams, ApiAppEditParams, ApiAppLimitParams, ApiAppParams, ApiAppSecretParams,
        ApiAppSwitchParams, ApiAppUsageParams, ApiOpenIdKeyParams, ApiSetParams,
    };
    Ok(match verb {
        ApiCommand::Status => Request::ApiStatus,
        ApiCommand::Requests { all } => Request::ApiRequests(ApiRequestsParams { all }),
        ApiCommand::Approve { id, text } => Request::ApiRequestAnswer(ApiRequestAnswerParams {
            id,
            approve: true,
            text,
        }),
        ApiCommand::Refuse { id, text } => Request::ApiRequestAnswer(ApiRequestAnswerParams {
            id,
            approve: false,
            text,
        }),
        ApiCommand::Verify { id, off } => {
            Request::ApiAppVerify(ApiAppVerifyParams { id, verified: !off })
        }
        ApiCommand::On { parts } => Request::ApiSet(ApiSetParams { on: true, parts }),
        ApiCommand::Off { parts } => Request::ApiSet(ApiSetParams { on: false, parts }),
        ApiCommand::Add {
            name,
            about,
            redirect,
            scopes,
            homepage,
            public,
        } => Request::ApiAppAdd(ApiAppAddParams {
            name,
            about,
            homepage,
            redirects: redirect,
            scopes,
            public,
        }),
        ApiCommand::Edit {
            id,
            name,
            about,
            redirect,
            scopes,
            homepage,
            no_homepage,
        } => Request::ApiAppEdit(ApiAppEditParams {
            id,
            name,
            about,
            homepage,
            no_homepage,
            redirects: (!redirect.is_empty()).then_some(redirect),
            scopes: (!scopes.is_empty()).then_some(scopes),
        }),
        ApiCommand::Enable { id } => Request::ApiAppSwitch(ApiAppSwitchParams { id, on: true }),
        ApiCommand::Disable { id } => Request::ApiAppSwitch(ApiAppSwitchParams { id, on: false }),
        ApiCommand::Limit { id, per_minute } => {
            Request::ApiAppLimit(ApiAppLimitParams { id, per_minute })
        }
        ApiCommand::Secret { id, keep } => Request::ApiAppSecret(ApiAppSecretParams {
            id,
            keep_hours: keep,
        }),
        ApiCommand::Usage { id, days } => Request::ApiAppUsage(ApiAppUsageParams { id, days }),
        ApiCommand::NewKey { drop_old } => Request::ApiOpenIdKey(ApiOpenIdKeyParams { drop_old }),
        ApiCommand::Remove { id, yes: true } => Request::ApiAppRemove(ApiAppParams { id }),
        ApiCommand::Remove { id, yes: false } => {
            return Err(Failure::Usage(format!(
                "api remove ends app {id} for every player who allowed it; re-run with --yes to \
                 confirm"
            )));
        }
    })
}

fn webhook_request(verb: WebhookCommand) -> Request {
    let save = |id, name, kinds, format| {
        Request::WebhookSave(WebhookSaveParams {
            id,
            name,
            url: None,
            format: match format {
                HookFormatArg::Json => HookFormat::Json,
                HookFormatArg::Discord => HookFormat::Discord,
            },
            kinds,
        })
    };
    match verb {
        WebhookCommand::List => Request::WebhookList,
        WebhookCommand::Add {
            name,
            kinds,
            format,
        } => save(None, name, kinds, format),
        WebhookCommand::Edit {
            id,
            name,
            kinds,
            format,
        } => save(Some(id), name, kinds, format),
        WebhookCommand::Secret { id } => Request::WebhookSecret(WebhookParams { id }),
        WebhookCommand::On { id } => Request::WebhookSwitch(WebhookSwitchParams { id, on: true }),
        WebhookCommand::Off { id } => Request::WebhookSwitch(WebhookSwitchParams { id, on: false }),
        WebhookCommand::Test { id } => Request::WebhookTest(WebhookParams { id }),
        WebhookCommand::Delete { id } => Request::WebhookDelete(WebhookParams { id }),
    }
}

/// Reads the secret of `request` as a line of the input; an empty one leaves it out.
fn read_secret<O, E: Write, R: BufRead>(
    io: &mut Io<O, E, R>,
    request: &mut Request,
) -> Result<(), Failure> {
    if let Request::WebhookSave(params) = request {
        if io.interactive {
            write!(io.err, "The address (it shows as you type): ")?;
            io.err.flush()?;
        }
        let mut line = String::new();
        io.input.read_line(&mut line).map_err(Failure::Input)?;
        let line = line.trim();
        if !line.is_empty() {
            params.url = Some(HookAddress(line.to_owned()));
        } else if params.id.is_none() {
            let why = "the webhook's address goes into the input";
            return Err(Failure::Usage(why.to_owned()));
        }
        return Ok(());
    }
    let (what, secret) = match request {
        Request::MailSet(params) => ("password", &mut params.password),
        Request::CaptchaSet(params) => ("secret key", &mut params.secret),
        _ => return Ok(()),
    };
    if io.interactive {
        write!(io.err, "The {what} (it shows as you type): ")?;
        io.err.flush()?;
    }
    let mut line = String::new();
    io.input.read_line(&mut line).map_err(Failure::Input)?;
    let line = line.trim_end_matches(['\r', '\n']);
    if !line.is_empty() {
        let typed = libretrv_admin::Secret::new(line);
        *secret = Some(typed.map_err(|error| Failure::Usage(error.to_string()))?);
    }
    Ok(())
}

/// How often `bench run` looks how many players are in.
const BENCH_POLL: Duration = Duration::from_millis(500);
/// The longest it waits for a step's players to be in: a world past its limit takes them ever
/// slower.
const BENCH_ENTER: Duration = Duration::from_secs(60);

/// `bench run`: each head count of `players` in turn, measured for `hold` seconds and printed. The
/// players leave at the end, on an error and on Ctrl-C.
async fn bench<O, E, R>(
    socket: &Path,
    io: &mut Io<O, E, R>,
    json: bool,
    start: BenchSetParams,
    (players, hold): (Vec<u32>, u32),
) -> Result<(), Failure>
where
    O: Write,
    E: Write,
    R: BufRead,
{
    let connect = || AdminClient::connect(socket);
    let mut client = connect().await.map_err(Failure::Connect)?;
    let running = call(&mut client, &Request::BenchShow(BenchShowParams::default())).await?;
    if !running["world"].is_null() {
        return Err(Failure::Usage(
            "a load test runs already; `trvctl bench stop` ends it".to_owned(),
        ));
    }
    call(&mut client, &Request::BenchSet(start)).await?;
    let mut results = Vec::new();
    let stepped = tokio::select! {
        stepped = bench_steps(&mut client, io, json, (&players, hold), &mut results) => stepped,
        _ = tokio::signal::ctrl_c() => {
            writeln!(io.err, "stopping: the players leave")?;
            Ok(())
        }
    };
    // A connection of its own: a call the interrupt cut short may still answer on the other.
    let mut client = connect().await.map_err(Failure::Connect)?;
    call(&mut client, &Request::BenchStop).await?;
    if json {
        serde_json::to_writer_pretty(&mut io.out, &results)
            .map_err(|error| Failure::Output(error.into()))?;
        writeln!(io.out)?;
    }
    stepped
}

async fn bench_status(
    client: &mut AdminClient,
    seconds: Option<u32>,
) -> Result<BenchStatus, Failure> {
    let value = call(client, &Request::BenchShow(BenchShowParams { seconds })).await?;
    serde_json::from_value(value).map_err(|error| Failure::Output(error.into()))
}

/// The test once it measured `hold` seconds of the players it has, or as far as it got when a world
/// past its limit takes longer than [`BENCH_ENTER`] over it.
async fn bench_measured(client: &mut AdminClient, hold: u32) -> Result<BenchStatus, Failure> {
    let over = Instant::now() + BENCH_ENTER + Duration::from_secs(u64::from(hold));
    loop {
        let now = bench_status(client, Some(hold)).await?;
        let seconds = now.window.as_ref().map_or(0.0, |window| window.seconds);
        // The readings are a second apart, give or take.
        if seconds > f64::from(hold) - 0.5 || Instant::now() >= over {
            return Ok(now);
        }
        tokio::time::sleep(BENCH_POLL).await;
    }
}

/// The test once it has `players`, no more can enter, or [`BENCH_ENTER`] is over.
async fn bench_entered(client: &mut AdminClient, players: u32) -> Result<BenchStatus, Failure> {
    let over = Instant::now() + BENCH_ENTER;
    loop {
        let now = bench_status(client, None).await?;
        if now.players == players || now.trouble.is_some() || Instant::now() >= over {
            return Ok(now);
        }
        tokio::time::sleep(BENCH_POLL).await;
    }
}

async fn bench_steps<O, E, R>(
    client: &mut AdminClient,
    io: &mut Io<O, E, R>,
    json: bool,
    (players, hold): (&[u32], u32),
    results: &mut Vec<BenchStatus>,
) -> Result<(), Failure>
where
    O: Write,
    E: Write,
    R: BufRead,
{
    if !json {
        render::bench_header(&mut io.out)?;
        io.out.flush()?;
    }
    for (step, &players) in players.iter().enumerate() {
        // The test started at the first.
        if step > 0 {
            let set = BenchSetParams {
                players,
                ..BenchSetParams::default()
            };
            call(client, &Request::BenchSet(set)).await?;
        }
        let now = bench_entered(client, players).await?;
        // Those that got in are measured, and the run ends with them.
        let short = (now.players != players && now.trouble.is_none()).then_some(now.players);
        if let Some(got) = short {
            let set = BenchSetParams {
                players: got.max(1),
                ..BenchSetParams::default()
            };
            call(client, &Request::BenchSet(set)).await?;
            bench_entered(client, got.max(1)).await?;
        }
        let done = bench_measured(client, hold).await?;
        if !json {
            render::bench_row(&mut io.out, &done)?;
            io.out.flush()?;
        }
        let trouble = done.trouble.as_deref().map(render::clean);
        let slow = short.map(|got| {
            let waited = BENCH_ENTER.as_secs();
            format!("{got} of {players} got in within {waited} s")
        });
        results.push(done);
        if let Some(why) = slow.or(trouble) {
            writeln!(io.err, "no more players can enter: {why}")?;
            break;
        }
    }
    Ok(())
}

/// Writes `text` into `path`, readable by its owner only (mode 0600, also when the file was
/// already there).
fn write_private_text(path: &Path, text: &str) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    file.write_all(text.as_bytes())
}

/// Writes `value` as JSON into `path`, readable by its owner only (mode 0600, also when the file
/// was already there); returns the bytes written.
fn write_private(path: &Path, value: &Value) -> io::Result<usize> {
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    file.write_all(text.as_bytes())?;
    Ok(text.len())
}

/// A `claims grant-all` stack, `PREFAB` or `PREFAB:COUNT`.
fn stack_arg(text: &str) -> Result<libretrv_admin::operations::Stack, Failure> {
    let (item, count) = match text.rsplit_once(':') {
        Some((item, count)) => {
            let count = count
                .parse()
                .map_err(|_| Failure::Usage(format!("{text}: the count is not a number")))?;
            (item, count)
        }
        None => (text, 1),
    };
    let item = PrefabPath::new(item).map_err(|error| Failure::Usage(format!("{text}: {error}")))?;
    Ok(libretrv_admin::operations::Stack { item, count })
}

/// An `auth mail` verb's plan: `set` with a user name reads its password from the input.
fn mail_plan(verb: MailCommand) -> Result<Plan, Failure> {
    use libretrv_admin::{MailConfirmParams, MailSecurity, MailSetParams, MailTestParams};
    let request = match verb {
        MailCommand::Set {
            host,
            from,
            port,
            security,
            username,
        } => Request::MailSet(MailSetParams {
            host: Some(host),
            port,
            security: Some(match security {
                SecurityArg::Starttls => MailSecurity::Starttls,
                SecurityArg::Tls => MailSecurity::Tls,
                SecurityArg::None => MailSecurity::None,
            }),
            username,
            password: None,
            from: Some(from),
        }),
        MailCommand::Clear => Request::MailSet(MailSetParams::default()),
        MailCommand::Test { address } => Request::MailTest(MailTestParams { to: address }),
        MailCommand::Confirm { code } => Request::MailConfirm(MailConfirmParams { code }),
    };
    request
        .validate()
        .map_err(|error| Failure::Usage(error.message))?;
    let signs_in = matches!(&request, Request::MailSet(params) if params.username.is_some());
    Ok(if signs_in {
        Plan::Secret { request }
    } else {
        Plan::Call(request)
    })
}

/// A `data` verb's request.
fn data_request(verb: DataCommand) -> Result<Request, Failure> {
    use libretrv_admin::data_files::{
        DataCheckParams, DataRestoreParams, DataSaveParams, DataShowParams, DataText,
    };
    Ok(match verb {
        DataCommand::List => Request::DataFiles,
        DataCommand::Show {
            file,
            builtin,
            before,
        } => Request::DataShow(DataShowParams {
            file,
            which: match (builtin, before) {
                (true, _) => DataText::Builtin,
                (_, true) => DataText::Before,
                _ => DataText::Current,
            },
        }),
        DataCommand::Check { file, from } => Request::DataCheck(DataCheckParams {
            file,
            text: text_of(&from)?,
        }),
        DataCommand::Save { file, from } => Request::DataSave(DataSaveParams {
            file,
            text: text_of(&from)?,
            hash: None,
        }),
        DataCommand::Restore { file, before } => Request::DataRestore(DataRestoreParams {
            file,
            to: match before {
                true => DataText::Before,
                false => DataText::Builtin,
            },
            hash: None,
        }),
    })
}

/// The text of the file `from`, or of the input for `-`.
fn text_of(from: &std::path::Path) -> Result<String, Failure> {
    let (mut text, limit) = (String::new(), MAX_LINE_BYTES as u64 + 1);
    let read = match from.as_os_str() == "-" {
        true => io::stdin().take(limit).read_to_string(&mut text),
        false => std::fs::File::open(from)
            .and_then(|opened| opened.take(limit).read_to_string(&mut text)),
    };
    read.map_err(|error| Failure::Usage(format!("{}: {error}", from.display())))?;
    Ok(text)
}

/// A `server` verb's request but `metrics`'s.
fn server_request(verb: ServerCommand) -> Result<Request, Failure> {
    use libretrv_admin::{
        BannerParams, LockParams, MotdParams, NoticeParams, ServerSayParams, ShutdownParams,
        SitePageParams,
    };
    Ok(match verb {
        ServerCommand::Metrics => Request::ServerMetrics,
        ServerCommand::Money { days } => {
            Request::EconomyWatch(libretrv_admin::money::MoneyWatchParams { days })
        }
        ServerCommand::History { days } => {
            Request::ServerHistory(libretrv_admin::HistoryParams { days })
        }
        ServerCommand::Reload => Request::ServerReload,
        ServerCommand::State => Request::ServerState,
        ServerCommand::Say { text, world } => Request::ServerSay(ServerSayParams { text, world }),
        ServerCommand::Motd { text, .. } => Request::ServerMotd(MotdParams { text }),
        ServerCommand::Welcome {
            title,
            text,
            subtitle,
            ..
        } => Request::ServerWelcome(libretrv_admin::WelcomeParams {
            title,
            subtitle,
            text,
        }),
        ServerCommand::Notice { text, .. } => Request::ServerNotice(NoticeParams { text }),
        ServerCommand::Pages => Request::SitePages,
        ServerCommand::Theme { theme, .. } => {
            Request::SiteTheme(libretrv_admin::SiteThemeParams { theme })
        }
        ServerCommand::DiscordApp { app, .. } => {
            Request::SiteDiscordApp(libretrv_admin::DiscordAppParams { app })
        }
        ServerCommand::NextBuild { build, .. } => {
            Request::SiteNextBuild(libretrv_admin::NextBuildParams { build })
        }
        ServerCommand::ChatLinks { sites, usual, .. } => {
            Request::SiteChatLinks(libretrv_admin::ChatLinksParams {
                sites: (!usual).then(|| sites.join(" ")),
            })
        }
        ServerCommand::LauncherColours { accent, main, .. } => {
            Request::SiteLauncherColours(libretrv_admin::LauncherColoursParams { accent, main })
        }
        ServerCommand::Network {
            network: Some(network),
            description,
            region: Some(region),
            language: Some(language),
            tags,
            room: Some(room),
            official,
            characters,
            one_at_a_time,
        } => Request::NetworkSet(libretrv_admin::network::NetworkCard {
            network,
            description,
            region,
            language,
            tags,
            room,
            files: match official {
                true => libretrv_admin::network::GameFiles::Official,
                false => libretrv_admin::network::GameFiles::Own,
            },
            characters,
            together: !one_at_a_time,
        }),
        ServerCommand::Network { .. } => Request::NetworkShow,
        ServerCommand::BannedMods => Request::ModsBanned,
        ServerCommand::BanMod {
            name,
            why,
            id,
            sha256,
            path,
        } => Request::ModsBan(libretrv_admin::ModBanParams {
            name,
            why,
            id,
            sha256,
            path,
        }),
        ServerCommand::AllowMod { number } => {
            Request::ModsAllow(libretrv_admin::ModAllowParams { number })
        }
        ServerCommand::News => Request::NewsList,
        ServerCommand::PostNews {
            title,
            text,
            patch,
            number,
        } => Request::NewsSave(libretrv_admin::NewsSaveParams {
            number,
            kind: match patch {
                true => libretrv_admin::NewsKind::PatchNotes,
                false => libretrv_admin::NewsKind::News,
            },
            title,
            text,
        }),
        ServerCommand::DeleteNews { number } => {
            Request::NewsDelete(libretrv_admin::NewsDeleteParams { number })
        }
        ServerCommand::Updates => Request::UpdatesList,
        ServerCommand::PostUpdates { file } => {
            let text = text_of(&file)?;
            let wrong = |why: String| Failure::Usage(format!("{}: {why}", file.display()));
            let updates = libretrv_admin::UpdatesSaveParams::read(&text);
            Request::UpdatesSave(updates.map_err(|error| wrong(error.to_string()))?)
        }
        ServerCommand::DeleteUpdate { of, version } => {
            let of = of.into();
            Request::UpdatesDelete(libretrv_admin::UpdatesDeleteParams { of, version })
        }
        ServerCommand::Page { page, text, .. } => Request::SitePageSet(SitePageParams {
            page: page.into(),
            text,
        }),
        ServerCommand::Banner { picture, link, .. } => {
            Request::ServerBanner(BannerParams { picture, link })
        }
        ServerCommand::Lock => Request::ServerLock(LockParams { on: true }),
        ServerCommand::Unlock => Request::ServerLock(LockParams { on: false }),
        ServerCommand::Shutdown { cancel: true, .. } => Request::ServerShutdown(ShutdownParams {
            seconds: None,
            restart: false,
            cancel: true,
        }),
        ServerCommand::Shutdown {
            seconds,
            restart,
            yes,
            ..
        } => {
            if !yes {
                return Err(Failure::Usage(format!(
                    "server shutdown stops trvd in {seconds} s for every player; re-run with \
                     --yes to confirm"
                )));
            }
            Request::ServerShutdown(ShutdownParams {
                seconds: Some(seconds),
                restart,
                cancel: false,
            })
        }
        ServerCommand::Backup => Request::ServerBackup,
        ServerCommand::Backups => Request::BackupsList,
        ServerCommand::Health { again } => {
            Request::ServerHealth(libretrv_admin::HealthParams { again })
        }
    })
}

/// A `mod` verb's request.
fn mod_request(verb: ModCommand) -> Request {
    use libretrv_admin::{
        BanParams, KickParams, KickTo, MuteChannelName, MuteParams, ReportResolveParams,
        ReportsListParams, WatchGainsParams, WatchListParams, WatchReviewParams, WatchShowParams,
        WatchVerdict,
    };
    match verb {
        ModCommand::Ban {
            account,
            reason,
            minutes,
            told,
        } => Request::AccountBan(BanParams {
            account,
            reason,
            minutes,
            told,
        }),
        ModCommand::Unban { account } => Request::AccountUnban(AccountParams { account }),
        ModCommand::Mute {
            account,
            reason,
            minutes,
            channel,
        } => Request::AccountMute(MuteParams {
            account,
            reason,
            minutes,
            channel: channel.map(|channel| match channel {
                MuteChannelArg::Say => MuteChannelName::Say,
                MuteChannelArg::World => MuteChannelName::World,
                MuteChannelArg::Global => MuteChannelName::Global,
                MuteChannelArg::Club => MuteChannelName::Club,
                MuteChannelArg::Whisper => MuteChannelName::Whisper,
            }),
        }),
        ModCommand::Unmute { account } => Request::AccountUnmute(AccountParams { account }),
        ModCommand::History { account } => Request::AccountSanctions(AccountParams { account }),
        ModCommand::Kick { account, hub, line } => Request::SessionKick(KickParams {
            account,
            to: if hub { KickTo::Hub } else { KickTo::Off },
            line,
        }),
        ModCommand::Reports { all } => Request::ReportsList(ReportsListParams { all }),
        ModCommand::Appeals { all } => {
            Request::AppealsList(libretrv_admin::appeals::AppealsListParams { all })
        }
        ModCommand::Answer { id, text, lift } => {
            Request::AppealsAnswer(libretrv_admin::appeals::AppealAnswerParams { id, text, lift })
        }
        ModCommand::Resolve { id, outcome } => {
            Request::ReportsResolve(ReportResolveParams { id, outcome })
        }
        ModCommand::Bugs { all } => Request::BugsList(libretrv_admin::BugsListParams { all }),
        ModCommand::Bug { id } => Request::BugsShow(libretrv_admin::BugParams { id }),
        ModCommand::BugSet { id, state, answer } => {
            Request::BugsSet(libretrv_admin::BugSetParams {
                id,
                state: match state {
                    cli::BugStateArg::Open => libretrv_admin::BugStateName::Open,
                    cli::BugStateArg::Fixed => libretrv_admin::BugStateName::Fixed,
                    cli::BugStateArg::Closed => libretrv_admin::BugStateName::Closed,
                },
                answer,
            })
        }
        ModCommand::BugDelete { id } => Request::BugsDelete(libretrv_admin::BugParams { id }),
        ModCommand::Watch { account, days, all } => match account {
            Some(account) => Request::WatchShow(WatchShowParams { account, days }),
            None => Request::WatchList(WatchListParams { days, all }),
        },
        ModCommand::Links { account } => {
            Request::WatchLinks(libretrv_admin::links::WatchLinksParams { account })
        }
        ModCommand::Gains { days, limit } => Request::WatchGains(WatchGainsParams { days, limit }),
        ModCommand::Review {
            account,
            verdict,
            note,
        } => Request::WatchReview(WatchReviewParams {
            account,
            verdict: match verdict {
                cli::WatchVerdictArg::Cheating => WatchVerdict::Cheating,
                cli::WatchVerdictArg::Harmless => WatchVerdict::Harmless,
            },
            note,
        }),
        ModCommand::TradeBlock {
            account,
            reason,
            minutes,
            told,
        } => Request::AccountTradeBlock(BanParams {
            account,
            reason,
            minutes,
            told,
        }),
        ModCommand::TradeUnblock { account } => {
            Request::AccountTradeUnblock(AccountParams { account })
        }
        ModCommand::Record { account } => Request::AccountRecord(AccountParams { account }),
        ModCommand::Note { account, text } => {
            Request::AccountNote(libretrv_admin::NoteParams { account, text })
        }
        ModCommand::Deny {
            network,
            account,
            reason,
            minutes,
        } => Request::AccessDeny(libretrv_admin::DenyParams {
            network,
            account,
            reason,
            minutes,
        }),
        ModCommand::InForce => Request::SanctionsList,
        ModCommand::Lift { id } => {
            Request::SanctionsLift(libretrv_admin::SanctionLiftParams { id })
        }
        ModCommand::Undeny { id } => Request::AccessUndeny(libretrv_admin::UndenyParams { id }),
        ModCommand::Denied { all } => {
            Request::AccessDenied(libretrv_admin::DeniedListParams { all })
        }
    }
}

/// Turns the command line into requests, refusing destructive verbs without their flag.
fn plan(command: Command) -> Result<Plan, Failure> {
    let request = match command {
        Command::Status => Request::Status,
        Command::Whoami => Request::AdminRole,
        Command::Command { account, line } => {
            Request::PlayerCommand(libretrv_admin::PlayerCommandParams { account, line })
        }
        Command::Server(ServerCommand::Metrics) => Request::ServerMetrics,
        Command::Server(verb) => server_request(verb)?,
        Command::Mod(verb) => mod_request(verb),
        Command::Net => Request::ServerNet,
        Command::Telemetry(verb) => {
            let (section, window, all, unanswered) = match verb {
                TelemetryCommand::Summary(arg) => (TelemetrySection::Summary, arg, false, false),
                TelemetryCommand::Calls {
                    window,
                    all,
                    unanswered,
                } => (TelemetrySection::Calls, window, all, unanswered),
                TelemetryCommand::Issues(arg) => (TelemetrySection::Issues, arg, false, false),
                TelemetryCommand::Usage(arg) => (TelemetrySection::Usage, arg, false, false),
                TelemetryCommand::Export { window, output } => {
                    let request = Request::TelemetryExport(TelemetryExportParams { window });
                    return Ok(Plan::Export { request, output });
                }
            };
            Request::TelemetryReport(TelemetryReportParams {
                section,
                window: window.window,
                all,
                unanswered,
            })
        }
        Command::Auth(AuthCommand::Ticket { account, output }) => {
            let request = Request::AuthTicket(AccountParams { account });
            return Ok(Plan::Ticket { request, output });
        }
        Command::Auth(AuthCommand::Revoke { account }) => {
            Request::AuthRevoke(AccountParams { account })
        }
        Command::Auth(AuthCommand::Status) => Request::AuthStatus,
        Command::Auth(AuthCommand::Signups) => Request::SignupsNumbers,
        Command::Auth(AuthCommand::Mail(verb)) => return mail_plan(verb),
        Command::Auth(AuthCommand::Captcha(CaptchaCommand::Set { site_key })) => {
            let request = Request::CaptchaSet(libretrv_admin::CaptchaSetParams {
                site_key: Some(site_key),
                secret: None,
            });
            return Ok(Plan::Secret { request });
        }
        Command::Auth(AuthCommand::Captcha(CaptchaCommand::Clear)) => {
            Request::CaptchaSet(libretrv_admin::CaptchaSetParams::default())
        }
        Command::Account(AccountCommand::Email { account }) => {
            Request::AccountEmail(AccountParams { account })
        }
        Command::Account(AccountCommand::TwoFactorOff { account }) => {
            Request::AccountTwoFactorOff(AccountParams { account })
        }
        Command::Auth(AuthCommand::TwoFactor { state }) => {
            Request::AuthTwoFactor(libretrv_admin::TwoFactorParams {
                on: state == OnOff::On,
            })
        }
        Command::Auth(AuthCommand::Signup {
            mode,
            approval,
            web,
        }) => Request::AuthSignup(libretrv_admin::AuthSignupParams {
            mode: Some(signup_mode(mode)),
            approval: approval.map(|state| state == OnOff::On),
            web: web.map(|state| state == OnOff::On),
        }),
        Command::Auth(AuthCommand::Sessions { account }) => {
            Request::AuthSessions(libretrv_admin::AuthSessionsParams { account })
        }
        Command::Admin(verb) => admin_request(verb),
        Command::Data(verb) => data_request(verb)?,
        Command::Feature(verb) => feature_request(verb),
        Command::Mail(verb) => write_request(verb),
        Command::Schedule(verb) => schedule_request(verb)?,
        Command::Goal(verb) => goal_request(verb)?,
        Command::Showcase(verb) => {
            let output = match &verb {
                ShowcaseCommand::Picture { file, .. } => Some(file.clone()),
                _ => None,
            };
            let request = showcase_request(verb);
            match output {
                Some(output) => return Ok(Plan::Picture { request, output }),
                None => request,
            }
        }
        Command::Webhook(verb) => match webhook_request(verb) {
            Request::WebhookSave(params) => {
                let request = Request::WebhookSave(params);
                request
                    .validate()
                    .map_err(|error| Failure::Usage(error.message))?;
                return Ok(Plan::Secret { request });
            }
            request => request,
        },
        Command::Api(verb) => api_request(verb)?,
        Command::Invite(InviteCommand::Create {
            uses,
            days,
            note,
            inviter,
        }) => Request::InviteCreate(libretrv_admin::InviteCreateParams {
            uses,
            days: (days > 0).then_some(days),
            note,
            inviter,
        }),
        Command::Invite(InviteCommand::List) | Command::Redeem(RedeemCommand::List) => {
            Request::InviteList
        }
        Command::Invite(InviteCommand::Reward { clear: true, .. }) => {
            Request::InviteRewardSet(libretrv_admin::invites::InviteRewardSetParams {
                reward: None,
            })
        }
        Command::Invite(InviteCommand::Reward {
            items,
            template: None,
            ..
        }) if items.is_empty() => Request::InviteReward,
        Command::Invite(InviteCommand::Reward {
            items,
            template,
            text,
            minutes,
            mastery,
            most,
            clear: false,
        }) => Request::InviteRewardSet(libretrv_admin::invites::InviteRewardSetParams {
            reward: Some(libretrv_admin::invites::InviteReward {
                template,
                items: items
                    .iter()
                    .map(|stack| stack_arg(stack))
                    .collect::<Result<_, _>>()?,
                text,
                minutes,
                mastery,
                most,
            }),
        }),
        Command::Invite(InviteCommand::Revoke { id })
        | Command::Redeem(RedeemCommand::Revoke { id }) => {
            Request::InviteRevoke(libretrv_admin::InviteRevokeParams { id })
        }
        Command::Redeem(RedeemCommand::Create {
            items,
            template,
            text,
            uses,
            days,
            code,
            note,
        }) => Request::RedeemCreate(libretrv_admin::operations::RedeemCreateParams {
            template,
            items: items
                .iter()
                .map(|stack| stack_arg(stack))
                .collect::<Result<_, _>>()?,
            text,
            uses,
            days: (days > 0).then_some(days),
            code,
            note,
        }),
        Command::Account(
            AccountCommand::SetupCode { account, days }
            | AccountCommand::PasswordReset { account, days },
        ) => Request::AccountSetupCode(libretrv_admin::SetupCodeParams {
            account,
            days: (days > 0).then_some(days),
        }),
        Command::Account(AccountCommand::List) => Request::AccountList,
        Command::Account(AccountCommand::Timeline {
            account,
            sign_ins: true,
            limit,
        }) => Request::AccountSignIns(libretrv_admin::timeline::SignInsParams {
            account,
            before: None,
            limit: Some(limit),
        }),
        Command::Account(AccountCommand::Timeline { account, limit, .. }) => {
            Request::AccountTimeline(libretrv_admin::timeline::TimelineParams {
                account,
                kinds: Vec::new(),
                before: None,
                limit: Some(limit),
            })
        }
        Command::Account(AccountCommand::About { account }) => {
            Request::AccountAbout(AccountParams { account })
        }
        Command::Account(AccountCommand::Allow {
            glyph_account_id,
            name,
        }) => Request::AccountAllow(AccountAllowParams {
            glyph_account_id,
            display_name: name,
        }),
        Command::Account(AccountCommand::Deny { account }) => {
            Request::AccountDeny(AccountParams { account })
        }
        Command::Account(AccountCommand::Rename {
            account,
            name,
            next_login,
        }) => Request::AccountRename(libretrv_admin::RenameParams {
            account,
            name,
            next_login,
        }),
        Command::Account(AccountCommand::ReclaimNames { days, apply }) => {
            Request::AccountReclaimNames(libretrv_admin::ReclaimParams {
                days: Some(days),
                apply,
            })
        }
        Command::Account(AccountCommand::Privilege { account, level }) => {
            Request::AccountPrivilege(libretrv_admin::AccountPrivilegeParams {
                account,
                level: match level {
                    cli::Privilege::Staff => libretrv_admin::PrivilegeName::Staff,
                    cli::Privilege::Player => libretrv_admin::PrivilegeName::Player,
                    cli::Privilege::Developer => libretrv_admin::PrivilegeName::Developer,
                },
            })
        }
        Command::Account(AccountCommand::Collections { account, mode }) => {
            Request::AccountCollections(libretrv_admin::AccountCollectionsParams {
                account,
                mode: match mode {
                    cli::CollectionsMode::All => libretrv_admin::CollectionsMode::All,
                    cli::CollectionsMode::Earned => libretrv_admin::CollectionsMode::Earned,
                },
            })
        }
        Command::Account(AccountCommand::Pending) => Request::AccountPending,
        Command::Account(AccountCommand::AllowPending { token, name }) => {
            Request::AccountAllowPending(AllowPendingParams {
                token,
                display_name: name,
            })
        }
        Command::Account(AccountCommand::ResetProfile { account, yes }) => {
            if !yes {
                return Err(Failure::Usage(format!(
                    "account reset-profile wipes the characters, inventory, collections and owned \
                     classes of account {account} (a snapshot is kept); re-run with --yes to \
                     confirm"
                )));
            }
            Request::AccountResetProfile(AccountResetProfileParams {
                account,
                confirm: true,
            })
        }
        Command::Account(AccountCommand::Snapshots { account }) => {
            Request::AccountSnapshots(AccountParams { account })
        }
        Command::Account(AccountCommand::Restore {
            account,
            snapshot,
            yes,
        }) => {
            if !yes {
                return Err(Failure::Usage(format!(
                    "account restore replaces the profile of account {account} with snapshot \
                     {snapshot} (the profile it replaces is snapshotted); re-run with --yes to \
                     confirm"
                )));
            }
            Request::AccountRestore(libretrv_admin::operations::RestoreParams {
                account,
                snapshot,
                confirm: true,
            })
        }
        Command::Account(AccountCommand::Export { account, output }) => {
            let request = Request::AccountExport(AccountParams { account });
            return Ok(Plan::Export { request, output });
        }
        Command::Account(AccountCommand::Delete { account, yes }) => {
            if !yes {
                return Err(Failure::Usage(format!(
                    "account delete erases account {account} for good: its profile, items, \
                     logins and name (the ledgers keep its bare id); re-run with --yes to confirm"
                )));
            }
            Request::AccountDelete(libretrv_admin::operations::DeleteParams {
                account,
                confirm: true,
            })
        }
        Command::Economy {
            account,
            item,
            limit,
        } => Request::EconomyFlow(libretrv_admin::operations::FlowParams {
            account,
            item,
            limit,
        }),
        Command::Import(ImportCommand::Status { account }) => {
            Request::ImportStatus(AccountParams { account })
        }
        Command::Import(ImportCommand::Arm { account }) => {
            Request::ImportArm(AccountParams { account })
        }
        Command::Import(ImportCommand::Cancel { account }) => {
            Request::ImportCancel(AccountParams { account })
        }
        Command::Import(ImportCommand::Skip { account, yes }) => {
            if !yes {
                return Err(Failure::Usage(format!(
                    "import skip marks account {account} as imported with an empty profile, so its \
                     first entrance is never imported from the official servers; re-run with --yes \
                     to confirm"
                )));
            }
            Request::ImportSkip(ImportSkipParams {
                account,
                confirm: true,
            })
        }
        Command::Import(ImportCommand::Apply {
            account,
            mode,
            include,
            dry_run,
            yes,
        }) => {
            let params = ImportApplyParams {
                account,
                mode: mode.into(),
                include_cornerstone: include.contains(&IncludeArg::Cornerstone),
                dry_run,
            };
            if !dry_run {
                return Ok(Plan::Apply {
                    params,
                    confirmed: yes,
                });
            }
            Request::ImportApply(params)
        }
        Command::World(WorldCommand::List) => Request::WorldList,
        Command::World(WorldCommand::Create {
            name,
            kind,
            seed,
            tier,
        }) => {
            let kind = kind.map_or(WorldKind::Adventure, WorldKind::from);
            if tier.is_some() && kind != WorldKind::Adventure {
                return Err(Failure::Usage(
                    "a world of a tier is an adventure world: leave --kind out or give adventure"
                        .to_owned(),
                ));
            }
            Request::WorldCreate(WorldCreateParams {
                name,
                kind,
                seed,
                tier,
            })
        }
        Command::World(WorldCommand::Assign { account, world }) => {
            Request::WorldAssign(WorldAssignParams { account, world })
        }
        Command::World(WorldCommand::Tp {
            account,
            world,
            x,
            y,
            z,
        }) => Request::WorldTp(WorldTpParams {
            account,
            world,
            position: match (x, y, z) {
                (Some(x), Some(y), Some(z)) => Some([x, y, z]),
                _ => None,
            },
        }),
        Command::World(WorldCommand::Zone { world, x, z }) => {
            Request::WorldZone(WorldZoneParams { world, x, z })
        }
        Command::World(WorldCommand::Map { world }) => Request::WorldMap(WorldMapParams {
            world,
            places_only: false,
        }),
        Command::World(WorldCommand::MapLinks) => Request::WorldMapLinks,
        Command::World(WorldCommand::MapLink { world, hours }) => {
            Request::WorldMapLink(MapLinkParams { world, hours })
        }
        Command::World(WorldCommand::MapEnd { id }) => Request::WorldMapEnd(MapEndParams { id }),
        Command::World(WorldCommand::Dungeon {
            command: DungeonCommand::List { world },
        }) => Request::WorldDungeons(WorldParams { world }),
        Command::World(WorldCommand::Dungeon {
            command: DungeonCommand::Place { world, kit, x, z },
        }) => Request::WorldDungeonPlace(WorldDungeonPlaceParams {
            world,
            kit,
            at: x.zip(z).map(|(x, z)| [x, z]),
        }),
        Command::World(WorldCommand::Place {
            world,
            prefab,
            x,
            y,
            z,
            rotation,
        }) => Request::WorldPlaceObject(WorldPlaceObjectParams {
            world,
            prefab: PrefabPath::new(prefab).map_err(|error| Failure::Usage(error.to_string()))?,
            at: [x, y, z],
            rotation: Some(rotation),
        }),
        Command::World(WorldCommand::Regen { world, seed, yes }) => {
            if !yes {
                return Err(Failure::Usage(format!(
                    "world regen makes world {world} anew and discards its block edits; re-run with --yes to confirm"
                )));
            }
            Request::WorldRegen(WorldRegenParams {
                world,
                seed,
                confirm: true,
            })
        }
        Command::World(WorldCommand::Reset { world, yes }) => {
            if !yes {
                return Err(Failure::Usage(format!(
                    "world reset discards every block edit in world {world}; re-run with --yes to confirm"
                )));
            }
            Request::WorldReset(WorldResetParams {
                world,
                confirm: true,
            })
        }
        Command::World(WorldCommand::Pvp { world, state }) => Request::WorldPvp(WorldPvpParams {
            world,
            enabled: state == OnOff::On,
        }),
        Command::World(WorldCommand::Protection { world, state }) => {
            Request::WorldProtection(WorldProtectionParams {
                world,
                enabled: state == OnOff::On,
            })
        }
        Command::World(WorldCommand::Protect {
            world,
            min,
            max,
            label,
        }) => {
            let aabb = Aabb::new(min, max)
                .map_err(|invalid| Failure::Usage(format!("--min/--max: {invalid}")))?;
            Request::WorldProtect(WorldProtectParams { world, aabb, label })
        }
        Command::World(WorldCommand::Unprotect { world, area_id }) => {
            Request::WorldUnprotect(WorldUnprotectParams { world, area_id })
        }
        Command::World(WorldCommand::Areas { world }) => Request::WorldAreas(WorldParams { world }),
        Command::Puppet(PuppetCommand::Add {
            account,
            world,
            name,
            visible,
        }) => Request::PuppetAdd(PuppetAddParams {
            account,
            world,
            name,
            visible,
        }),
        Command::Bench(verb) => match verb {
            BenchCommand::Run {
                world,
                players,
                hold,
                crowd,
            } => {
                // Long enough for every step, its players' way in and out included.
                let steps = u32::try_from(players.len()).unwrap_or(u32::MAX);
                let minutes = steps.saturating_mul(hold + 75) / 60 + 1;
                let start = BenchSetParams {
                    players: players[0],
                    world: Some(world),
                    activity: crowd.activity,
                    hidden: crowd.hidden,
                    minutes: Some(minutes.min(BENCH_MINUTES_MAX)),
                };
                return Ok(Plan::Bench {
                    start,
                    players,
                    hold,
                });
            }
            BenchCommand::Set {
                players,
                world,
                minutes,
                crowd,
            } => Request::BenchSet(BenchSetParams {
                players,
                world,
                activity: crowd.activity,
                hidden: crowd.hidden,
                minutes,
            }),
            BenchCommand::Show { seconds } => Request::BenchShow(BenchShowParams { seconds }),
            BenchCommand::Stop => Request::BenchStop,
        },
        Command::Puppet(PuppetCommand::List) => Request::PuppetList,
        Command::Puppet(PuppetCommand::Status { puppet }) => {
            Request::PuppetStatus(PuppetParams { puppet })
        }
        Command::Puppet(PuppetCommand::Act { puppet, action }) => match action.into_action() {
            Ok(action) => Request::PuppetAct(PuppetActParams { puppet, action }),
            Err(item) => match as_prefab(&item)? {
                Some(prefab) => Request::PuppetAct(PuppetActParams {
                    puppet,
                    action: PuppetAction::Equip { prefab },
                }),
                None => {
                    return Ok(Plan::Resolve {
                        item,
                        wanted: Wanted::Equip { puppet },
                    });
                }
            },
        },
        Command::Puppet(PuppetCommand::Remove { puppet }) => {
            Request::PuppetRemove(PuppetParams { puppet })
        }
        Command::Cornerstone(CornerstoneCommand::Import {
            account,
            file,
            slot,
        }) => {
            // Read here and sent as text: trvd never opens a path it is sent. A file longer than
            // an admin request takes is refused before it is sent (AdminClient::call).
            let (mut text, limit) = (String::new(), MAX_LINE_BYTES as u64 + 1);
            std::fs::File::open(&file)
                .and_then(|opened| opened.take(limit).read_to_string(&mut text))
                .map_err(|error| {
                    Failure::Usage(format!("cannot read {}: {error}", file.display()))
                })?;
            let name = file.file_name().unwrap_or_default();
            Request::CornerstoneImport(CornerstoneImportParams {
                account,
                name: name.to_string_lossy().into_owned(),
                text,
                slot,
            })
        }
        Command::Cornerstone(CornerstoneCommand::Pocket {
            account,
            action,
            slot,
            of,
        }) => Request::CornerstonePocket(libretrv_admin::CornerstonePocketParams {
            account,
            action: action.into(),
            slot,
            of,
        }),
        Command::Audit(AuditCommand::Tail { n, action }) => Request::AuditTail(AuditTailParams {
            n,
            action_prefix: action,
        }),
        Command::Item(ItemCommand::Grant {
            account,
            item,
            count,
        }) => match as_prefab(&item)? {
            Some(prefab) => Request::InventoryGrant(InventoryGrantParams {
                account,
                prefab,
                count,
            }),
            None => {
                return Ok(Plan::Resolve {
                    item,
                    wanted: Wanted::Item { account, count },
                });
            }
        },
        Command::Item(ItemCommand::Find { query, kind, limit }) => {
            Request::ItemSearch(ItemSearchParams {
                query,
                kind: kind.into(),
                limit: Some(limit),
            })
        }
        Command::Names {
            kind,
            query,
            within,
            limit,
        } => Request::NameSearch(NameSearchParams {
            kind,
            query,
            within,
            limit: Some(limit),
        }),
        Command::Item(ItemCommand::Remove {
            account,
            container,
            slot,
            count,
        }) => Request::InventoryRemove(InventoryRemoveParams {
            account,
            container,
            slot,
            count,
        }),
        Command::Xp(XpCommand::Grant {
            account,
            amount,
            class,
        }) => Request::XpGrant(XpGrantParams {
            account,
            amount,
            class,
        }),
        Command::Level(LevelCommand::Set {
            account,
            level,
            class,
        }) => Request::LevelSet(LevelSetParams {
            account,
            level,
            class,
        }),
        Command::Subclass(cli::SubclassCommand::Set {
            account,
            class,
            subclass,
        }) => Request::SubclassSet(libretrv_admin::SubclassSetParams {
            account,
            class,
            subclass: (subclass.as_str() != "none").then_some(subclass),
        }),
        Command::Progression(cli::ProgressionCommand::Show { account }) => {
            Request::ProgressionShow(AccountParams { account })
        }
        Command::Progression(cli::ProgressionCommand::Set {
            account,
            system,
            node,
            action,
        }) => Request::ProgressionSet(libretrv_admin::ProgressionSetParams {
            account,
            system,
            node,
            action: action.into(),
        }),
        Command::Mastery(MasteryCommand::Grant {
            account,
            amount,
            geode,
            battle,
        }) => Request::MasteryGrant(MasteryGrantParams {
            account,
            amount,
            track: mastery_track(geode, battle),
        }),
        Command::Mastery(MasteryCommand::Set {
            account,
            level,
            geode,
            battle,
        }) => Request::MasterySet(MasterySetParams {
            account,
            level,
            track: mastery_track(geode, battle),
        }),
        Command::Wallet(WalletCommand::Grant {
            account,
            currency,
            amount,
        }) => Request::WalletGrant(WalletGrantParams {
            account,
            currency: match currency {
                cli::Currency::Credits => CurrencyName::Credits,
                cli::Currency::Cubits => CurrencyName::Cubits,
            },
            amount,
        }),
        Command::Store(StoreCommand::Grant {
            account,
            product,
            entitlement,
        }) => Request::StoreGrant(StoreGrantParams {
            account,
            product,
            entitlement,
        }),
        Command::Collection(CollectionCommand::Grant {
            account,
            prefab,
            kind,
        }) => Request::CollectionGrant(CollectionParams {
            account,
            prefab,
            kind,
        }),
        Command::Collection(CollectionCommand::Remove {
            account,
            prefab,
            kind,
        }) => Request::CollectionRemove(CollectionParams {
            account,
            prefab,
            kind,
        }),
        Command::Collection(CollectionCommand::List { account, kind }) => {
            Request::CollectionList(CollectionListParams { account, kind })
        }
        Command::Item(ItemCommand::List { account }) => {
            Request::InventoryList(AccountParams { account })
        }
        Command::Badges(BadgesCommand::List { account }) => {
            Request::BadgesList(AccountParams { account })
        }
        Command::Badges(BadgesCommand::Grant {
            account,
            group,
            rank,
        }) => Request::BadgesGrant(BadgesGrantParams {
            account,
            group,
            rank,
        }),
        Command::Titles(TitlesCommand::List { account }) => {
            Request::TitlesList(AccountParams { account })
        }
        Command::Titles(TitlesCommand::Grant {
            account,
            title,
            colour,
            days,
            remove,
        }) => Request::TitlesGrant(libretrv_admin::TitlesGrantParams {
            account,
            title,
            colour,
            days,
            remove,
        }),
        Command::Adventures(AdventuresCommand::Show { account }) => {
            Request::AdventuresShow(AccountParams { account })
        }
        Command::Adventures(AdventuresCommand::Grant { account, id }) => {
            Request::AdventuresGrant(AdventureParams { account, id })
        }
        Command::Adventures(AdventuresCommand::Complete { account, id }) => {
            Request::AdventuresComplete(AdventureParams { account, id })
        }
        Command::GoldenThread(GoldenThreadCommand::Show { account }) => {
            Request::GoldenThreadShow(AccountParams { account })
        }
        Command::GoldenThread(GoldenThreadCommand::Set { account, step }) => {
            Request::GoldenThreadSet(GoldenThreadParams { account, step })
        }
        Command::GoldenThread(GoldenThreadCommand::Reset { account }) => {
            Request::GoldenThreadReset(AccountParams { account })
        }
        Command::Boards(BoardsCommand::Show { board, last }) => {
            Request::BoardsShow(BoardsShowParams { board, last })
        }
        Command::Boards(BoardsCommand::Clear { board, account }) => {
            Request::BoardsClear(BoardsClearParams { board, account })
        }
        Command::Metrics(MetricsCommand::Show { account }) => {
            Request::MetricsShow(AccountParams { account })
        }
        Command::Metrics(MetricsCommand::Set {
            account,
            metric,
            value,
        }) => Request::MetricsSet(MetricsSetParams {
            account,
            metric,
            value,
        }),
        Command::Mob(MobCommand::Kill {
            account,
            reach,
            bosses,
        }) => Request::MobKill(libretrv_admin::MobKillParams {
            account,
            reach,
            bosses,
        }),
        Command::Claims(ClaimsCommand::List { account }) => {
            Request::ClaimsList(AccountParams { account })
        }
        Command::Claims(ClaimsCommand::Grant {
            account,
            key,
            item,
            count,
            text,
        }) => Request::ClaimsGrant(ClaimsGrantParams {
            account,
            key,
            item,
            count,
            text,
        }),
        Command::Daily(DailyCommand::Set {
            account,
            stars,
            fills,
            new_day,
            login_day,
        }) => Request::DailySet(DailySetParams {
            account,
            stars,
            fills,
            new_day,
            login_day,
        }),
        Command::Tome(TomeCommand::Set {
            account,
            charge,
            auto,
            clear,
        }) => Request::TomeSet(TomeSetParams {
            account,
            charge,
            auto,
            clear,
        }),
        Command::Rested(RestedCommand::Show { account }) => Request::RestedSet(RestedSetParams {
            account,
            minutes: None,
        }),
        Command::Rested(RestedCommand::Set { account, minutes }) => {
            Request::RestedSet(RestedSetParams {
                account,
                minutes: Some(minutes),
            })
        }
        Command::Challenge(ChallengeCommand::Show) => Request::ChallengeShow,
        Command::Challenge(ChallengeCommand::Start { key, minutes }) => {
            Request::ChallengeStart(ChallengeStartParams { key, minutes })
        }
        Command::Challenge(ChallengeCommand::Stop) => Request::ChallengeStop,
        Command::Pvp(PvpCommand::Show) => Request::PvpShow,
        Command::Pvp(PvpCommand::Open {
            mode,
            map,
            kills,
            minutes,
        }) => Request::PvpOpen(PvpOpenParams {
            mode,
            map,
            kills,
            minutes,
        }),
        Command::Club(ClubCommand::List) => Request::ClubList,
        Command::Club(ClubCommand::Show { club }) => Request::ClubShow(ClubParams { club }),
        Command::Club(ClubCommand::Chests { club }) => Request::ClubChests(ClubParams { club }),
        Command::Club(ClubCommand::ChestRemove {
            club,
            slot,
            officer,
            count,
        }) => Request::ClubChestRemove(libretrv_admin::ClubChestRemoveParams {
            club,
            officer,
            slot,
            count,
        }),
        Command::Club(ClubCommand::Disband { club }) => Request::ClubDisband(ClubParams { club }),
        Command::Club(ClubCommand::Detached) => Request::ClubDetached,
        Command::Club(ClubCommand::Restore { club, master }) => {
            Request::ClubRestore(libretrv_admin::ClubRestoreParams { club, master })
        }
        Command::Club(ClubCommand::Purge { club }) => {
            Request::ClubPurge(libretrv_admin::ClubIdParams { club })
        }
        Command::Club(ClubCommand::Import {
            club,
            folder,
            replace,
        }) => Request::ClubImport(libretrv_admin::ClubImportParams {
            club,
            folder,
            replace,
        }),
        Command::Garden(GardenCommand::List { account }) => {
            Request::GardenList(AccountParams { account })
        }
        Command::Garden(GardenCommand::Age { account, hours }) => {
            Request::GardenAge(GardenAgeParams { account, hours })
        }
        Command::Crafting(CraftingCommand::Skill {
            account,
            profession,
            skill,
        }) => Request::CraftingSkill(CraftingSkillParams {
            account,
            profession,
            skill,
        }),
        Command::Trade(TradeCommand::List) => Request::TradeList,
        Command::Trade(TradeCommand::History { account, limit }) => {
            Request::TradeHistory(libretrv_admin::operations::TradeHistoryParams { account, limit })
        }
        Command::Claims(ClaimsCommand::GrantAll {
            items,
            only,
            set,
            text,
            days,
            yes,
        }) => {
            if !yes {
                return Err(Failure::Usage(
                    "claims grant-all gives every allowed account a claim; re-run with --yes to \
                     confirm"
                        .into(),
                ));
            }
            Request::ClaimsGrantAll(libretrv_admin::operations::GrantAllParams {
                items: items
                    .iter()
                    .map(|stack| stack_arg(stack))
                    .collect::<Result<_, _>>()?,
                account: only,
                set: set.map(|set| match set {
                    GearSetArg::Physical => libretrv_admin::operations::GearSet::Physical,
                    GearSetArg::Magic => libretrv_admin::operations::GearSet::Magic,
                }),
                text,
                days,
            })
        }
        Command::Market(MarketCommand::List { account, state }) => {
            let state = state.map(|state| match state {
                ListingStateArg::Open => ListingStateName::Open,
                ListingStateArg::Expired => ListingStateName::Expired,
                ListingStateArg::Sold => ListingStateName::Sold,
                ListingStateArg::Revoked => ListingStateName::Revoked,
            });
            Request::MarketList(MarketListParams { account, state })
        }
        Command::Market(MarketCommand::Cancel { listing }) => {
            Request::MarketCancel(MarketCancelParams { listing })
        }
        Command::Gear(GearCommand::Grant {
            account,
            item,
            random: _,
            item_type,
            rarity,
            level,
            stats,
            style,
            force,
        }) => {
            let params = GearGrantParams {
                account,
                prefab: None,
                item_type,
                rarity: rarity.map(|rarity| rarity.0),
                level,
                stats,
                style,
                unchecked: force,
            };
            // Without an item clap saw --random: trvd draws the piece.
            match item {
                None => Request::GearGrant(params),
                Some(item) => match as_prefab(&item)? {
                    Some(prefab) => Request::GearGrant(GearGrantParams {
                        prefab: Some(prefab),
                        ..params
                    }),
                    None => {
                        return Ok(Plan::Resolve {
                            item,
                            wanted: Wanted::Gear(params),
                        });
                    }
                },
            }
        }
        Command::Gear(GearCommand::Restat { apply }) => {
            Request::GearRestat(libretrv_admin::GearRestatParams { apply })
        }
        Command::Gem(GemCommand::Grant {
            account,
            gem,
            ability,
            tier,
            level,
            stats,
            force,
        }) => {
            let mut params = GemGrantParams {
                account,
                prefab: None,
                element: None,
                size: None,
                ability: None,
                tier,
                level,
                stats,
                unchecked: force,
            };
            let shorthand = gem
                .as_ref()
                .and_then(|gem| gem.as_str().parse::<GemShorthand>().ok());
            match (gem, shorthand) {
                (_, Some(shorthand)) => {
                    params.element = Some(shorthand.element);
                    params.size = shorthand.size;
                }
                (Some(_), None) if ability.is_some() => {
                    return Err(Failure::Usage(
                        "--ability goes with an ELEMENT or no GEM, not with a gem named".to_owned(),
                    ));
                }
                (Some(gem), None) => match as_prefab(&gem)? {
                    Some(prefab) => params.prefab = Some(prefab),
                    None => {
                        return Ok(Plan::Resolve {
                            item: gem,
                            wanted: Wanted::Gem(params),
                        });
                    }
                },
                (None, None) => {}
            }
            if let Some(ability) = ability {
                return Ok(Plan::Resolve {
                    item: ability,
                    wanted: Wanted::Ability(params),
                });
            }
            Request::GemGrant(params)
        }
    };
    request
        .validate()
        .map_err(|error| Failure::Usage(error.message))?;
    Ok(Plan::Call(request))
}

/// The prefab `item` is when it is a path (it has a `/`), as scripts give it; `None` for words.
fn as_prefab(item: &ItemQuery) -> Result<Option<PrefabPath>, Failure> {
    if !item.as_str().contains('/') {
        return Ok(None);
    }
    PrefabPath::new(item.as_str())
        .map(Some)
        .map_err(|invalid| Failure::Usage(format!("invalid ITEM: {invalid}")))
}

/// The request a grant or an equip of the item named by the words `item` makes
/// ([`Plan::Resolve`]): the item found, chosen from a list when several match.
async fn resolve<O, E, R>(
    client: &mut AdminClient,
    io: &mut Io<O, E, R>,
    item: &ItemQuery,
    wanted: Wanted,
) -> Result<Request, Failure>
where
    O: Write,
    E: Write,
    R: BufRead,
{
    let kind = wanted.kind();
    if let Wanted::Ability(mut params) = wanted {
        let ability = pick_ability(client, io, item, params.element).await?;
        params.ability = Some(ability);
        return Ok(Request::GemGrant(params));
    }
    let found = search(client, item, kind).await?;
    let chosen = pick(io, item.as_str(), found)?;
    announce(io, &chosen)?;
    let prefab = PrefabPath::new(chosen.prefab)
        .map_err(|invalid| Failure::Usage(format!("the item found: {invalid}")))?;
    Ok(match wanted {
        Wanted::Item { account, count } => Request::InventoryGrant(InventoryGrantParams {
            account,
            prefab,
            count,
        }),
        Wanted::Gear(params) => Request::GearGrant(GearGrantParams {
            prefab: Some(prefab),
            ..params
        }),
        Wanted::Gem(params) | Wanted::Ability(params) => Request::GemGrant(GemGrantParams {
            prefab: Some(prefab),
            ..params
        }),
        Wanted::Equip { puppet } => Request::PuppetAct(PuppetActParams {
            puppet,
            action: PuppetAction::Equip { prefab },
        }),
    })
}

/// Most items a numbered list offers; more words narrow the rest.
const CHOICES_MAX: usize = 30;

/// The one of `found` that the words name: the one match, or the one exact match. Else it is the
/// one chosen from a numbered list on a terminal, of the exact matches when there are several,
/// of the first [`CHOICES_MAX`] otherwise. Several without a terminal are an error that lists
/// them, so that a script never waits.
fn pick<O, E, R>(
    io: &mut Io<O, E, R>,
    words: &str,
    found: ItemMatches,
) -> Result<ItemMatch, Failure>
where
    E: Write,
    R: BufRead,
{
    let total = usize::try_from(found.total).unwrap_or(usize::MAX);
    let mut candidates = found.matches;
    let mut more = total > candidates.len();
    if candidates.iter().any(|found| found.exact) {
        candidates.retain(|found| found.exact);
        more = false;
    }
    if candidates.len() > CHOICES_MAX {
        candidates.truncate(CHOICES_MAX);
        more = true;
    }
    match candidates.len() {
        0 => Err(Failure::NoMatch(words.to_owned())),
        1 => Ok(candidates.remove(0)),
        _ => choose(io, words, candidates, more),
    }
}

/// `item.search` for `item` among `kind`, as many matches as it gives.
async fn search(
    client: &mut AdminClient,
    item: &ItemQuery,
    kind: ItemSearchKind,
) -> Result<ItemMatches, Failure> {
    let request = Request::ItemSearch(ItemSearchParams {
        query: item.clone(),
        kind,
        limit: Some(ITEM_SEARCH_MAX),
    });
    let value = call(client, &request).await?;
    ItemMatches::deserialize(&value).map_err(|error| Failure::Call {
        method: request.method(),
        error: ClientError::Protocol(error.to_string()),
    })
}

/// Says which item was found, on stderr.
fn announce<O, E, R>(io: &mut Io<O, E, R>, found: &ItemMatch) -> Result<(), Failure>
where
    E: Write,
{
    writeln!(
        io.err,
        "item: {} ({})",
        render::clean(found.name.as_deref().unwrap_or("unnamed")),
        render::clean(&found.prefab)
    )?;
    Ok(())
}

/// One of `candidates`, chosen by number at the prompt on a terminal (an empty answer cancels);
/// without a terminal, the error that lists them.
fn choose<O, E, R>(
    io: &mut Io<O, E, R>,
    words: &str,
    mut candidates: Vec<ItemMatch>,
    more: bool,
) -> Result<ItemMatch, Failure>
where
    E: Write,
    R: BufRead,
{
    let mut list = Vec::new();
    render::item_choices(&mut list, &candidates, more)?;
    let list = String::from_utf8_lossy(&list).into_owned();
    if !io.interactive {
        return Err(Failure::Ambiguous(words.to_owned(), list));
    }
    write!(io.err, "{list}")?;
    write!(
        io.err,
        "choose 1 to {} (Enter to cancel): ",
        candidates.len()
    )?;
    io.err.flush()?;
    let mut answer = String::new();
    io.input.read_line(&mut answer).map_err(Failure::Input)?;
    let answer = answer.trim();
    if answer.is_empty() {
        return Err(Failure::Cancelled);
    }
    let index = answer
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
        .filter(|&index| index < candidates.len())
        .ok_or_else(|| {
            Failure::Usage(format!(
                "{} is not one of the choices",
                render::clean(answer)
            ))
        })?;
    Ok(candidates.swap_remove(index))
}

/// The colours the gem prefabs are named by, by element.
fn gem_colour(element: GemElement) -> &'static str {
    match element {
        GemElement::Fire => "red",
        GemElement::Water => "blue",
        GemElement::Air => "yellow",
        GemElement::Cosmic => "opal",
    }
}

/// The colour and ability an empowered gem's prefab names, `item/gem/large/<colour>_<ability>_t<n>`.
fn gem_ability(prefab: &str) -> Option<(&str, &str)> {
    let stem = prefab.strip_prefix("item/gem/large/")?;
    let (rest, tier) = stem.rsplit_once("_t")?;
    if tier.is_empty() || !tier.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (colour, ability) = rest.split_once('_')?;
    ["red", "blue", "yellow", "opal"]
        .contains(&colour)
        .then_some((colour, ability))
}

/// The ability the words `item` name among the empowered gems (of `element` when given), as
/// [`pick`] picks: one gem of each ability, by its name.
async fn pick_ability<O, E, R>(
    client: &mut AdminClient,
    io: &mut Io<O, E, R>,
    item: &ItemQuery,
    element: Option<GemElement>,
) -> Result<GemAbility, Failure>
where
    E: Write,
    R: BufRead,
{
    let found = search(client, item, ItemSearchKind::Gem).await?;
    let mut seen: Vec<String> = Vec::new();
    let mut matches = Vec::new();
    for found in found.matches {
        let Some((colour, ability)) = gem_ability(&found.prefab) else {
            continue;
        };
        if element.is_some_and(|element| gem_colour(element) != colour)
            || seen.iter().any(|known| known == ability)
        {
            continue;
        }
        seen.push(ability.to_owned());
        matches.push(found);
    }
    let total = u32::try_from(matches.len()).unwrap_or(u32::MAX);
    let chosen = pick(io, item.as_str(), ItemMatches { matches, total })?;
    let (_, ability) = gem_ability(&chosen.prefab).unwrap_or_default();
    writeln!(
        io.err,
        "ability: {} ({})",
        render::clean(chosen.name.as_deref().unwrap_or("unnamed")),
        render::clean(ability)
    )?;
    GemAbility::new(ability).map_err(|invalid| Failure::Usage(invalid.message().to_owned()))
}

async fn call(client: &mut AdminClient, request: &Request) -> Result<Value, Failure> {
    client.call(request).await.map_err(|error| Failure::Call {
        method: request.method(),
        error,
    })
}

/// `import apply` without `--dry-run`: request and print a dry run, get confirmation (a prompt
/// on a terminal, or `--yes`), then apply.
async fn apply_import<O, E, R>(
    client: &mut AdminClient,
    io: &mut Io<O, E, R>,
    json: bool,
    params: ImportApplyParams,
    confirmed: bool,
) -> Result<(), Failure>
where
    O: Write,
    E: Write,
    R: BufRead,
{
    let preview_request = Request::ImportApply(ImportApplyParams {
        dry_run: true,
        ..params.clone()
    });
    let preview = call(client, &preview_request).await?;
    print_result(&mut io.out, &mut io.err, json, &preview_request, &preview)?;
    io.out.flush()?;
    let report = check_preview(&params, preview)?;

    if !confirmed {
        if !io.interactive {
            return Err(Failure::Usage(
                "not applied: confirming needs a terminal; review the dry run above and re-run \
                 with --yes"
                    .to_owned(),
            ));
        }
        write!(
            io.err,
            "Apply these changes to account {}? [y/N] ",
            render::clean(&report.account.to_string())
        )?;
        io.err.flush()?;
        let mut answer = String::new();
        io.input.read_line(&mut answer).map_err(Failure::Input)?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            return Err(Failure::Declined);
        }
    }

    // An account named by its display name is applied by the id the dry run answered for, so
    // that what was confirmed is what changes.
    let request = Request::ImportApply(ImportApplyParams {
        account: AccountRef::Id(report.account.id),
        ..params
    });
    let applied = call(client, &request).await?;
    if !json {
        writeln!(io.out)?;
    }
    print_result(&mut io.out, &mut io.err, json, &request, &applied)?;
    Ok(())
}

/// The confirmation is only worth what the preview showed, so the preview must be a dry run of
/// exactly the request about to be applied; otherwise nothing more is sent.
fn check_preview(params: &ImportApplyParams, preview: Value) -> Result<ApplyReport, Failure> {
    let report: ApplyReport = serde_json::from_value(preview).map_err(|_| {
        Failure::Preview(
            "not applied: the dry run did not return an apply report (are trvctl and trvd \
             the same version?)",
        )
    })?;
    if !report.dry_run {
        return Err(Failure::Preview(
            "trvd did not treat the preview as a dry run (it answered dry_run: false) and may \
             have applied it already; nothing more was sent, check `trvctl import status`",
        ));
    }
    if params
        .account
        .id()
        .is_some_and(|id| id != report.account.id)
        || report.mode != params.mode
        || report.include_cornerstone != params.include_cornerstone
    {
        return Err(Failure::Preview(
            "not applied: the dry run answered for a different account, mode or cornerstone \
             choice than the one requested",
        ));
    }
    Ok(report)
}

fn print_result(
    out: &mut dyn Write,
    err: &mut dyn Write,
    json: bool,
    request: &Request,
    value: &Value,
) -> io::Result<()> {
    if json {
        return print_json(out, value);
    }
    match request {
        Request::Status => show(out, err, value, render::status),
        Request::ServerMetrics => show(out, err, value, render::metrics),
        Request::ServerNet => show(out, err, value, render::net),
        Request::TelemetryReport(_) => show(out, err, value, render::telemetry),
        Request::AccountList => show(out, err, value, |out, list: &Vec<AccountSummary>| {
            render::accounts(out, list)
        }),
        Request::AccountAllow(_) | Request::AccountDeny(_) | Request::AccountAllowPending(_) => {
            show(out, err, value, render::account_change)
        }
        Request::AccountPending => show(out, err, value, |out, list: &Vec<PendingLogin>| {
            render::pending(out, list)
        }),
        Request::AccountResetProfile(_) => show(out, err, value, render::profile_reset),
        Request::ImportStatus(_)
        | Request::ImportArm(_)
        | Request::ImportCancel(_)
        | Request::ImportSkip(_) => show(out, err, value, render::import_status),
        Request::ImportApply(_) => show(out, err, value, render::apply_report),
        Request::CornerstoneImport(_) => show(out, err, value, render::cornerstone_imported),
        Request::CornerstonePocket(_) => show(out, err, value, render::cornerstone_pockets),
        // Not yet rendered as tables (the admin GUI's methods): the JSON.
        Request::MobList
        | Request::MobSpawn(_)
        | Request::MobTitan(_)
        | Request::MobDespawn(_)
        | Request::MobKill(_)
        | Request::TowerRun(_)
        | Request::PlayerWhere(_)
        | Request::ClaimsList(_)
        | Request::ClaimsGrant(_)
        | Request::ClaimsGrantAll(_)
        | Request::ServerReload
        | Request::DataCheck(_)
        | Request::DataSave(_)
        | Request::DataRestore(_)
        | Request::AccountSnapshots(_)
        | Request::AccountRestore(_)
        | Request::AccountExport(_)
        | Request::AccountDelete(_)
        | Request::EconomyFlow(_)
        | Request::TradeHistory(_)
        | Request::MetricsShow(_)
        | Request::MetricsSet(_)
        | Request::BadgesList(_)
        | Request::BadgesGrant(_)
        | Request::TitlesList(_)
        | Request::TitlesGrant(_)
        | Request::AdventuresShow(_)
        | Request::AdventuresGrant(_)
        | Request::AdventuresComplete(_)
        | Request::GoldenThreadShow(_)
        | Request::GoldenThreadSet(_)
        | Request::GoldenThreadReset(_)
        | Request::BoardsShow(_)
        | Request::BoardsClear(_)
        | Request::DailySet(_)
        | Request::TomeSet(_)
        | Request::RestedSet(_)
        | Request::ChallengeShow
        | Request::ChallengeStart(_)
        | Request::ChallengeStop
        | Request::PvpOpen(_)
        | Request::PvpShow
        | Request::GardenList(_)
        | Request::GardenAge(_)
        | Request::CraftingSkill(_)
        | Request::TelemetryExport(_) => print_json(out, value),
        Request::ClubList => show(out, err, value, |out, list: &Vec<ClubSummary>| {
            render::clubs(out, list)
        }),
        Request::ClubShow(_) => show(out, err, value, render::club),
        Request::ClubChests(_) => show(out, err, value, render::club_chests),
        Request::ClubChestRemove(_) => show(out, err, value, render::club_chest_taken),
        Request::ClubDisband(_) => show(out, err, value, render::club_disbanded),
        Request::ClubDetached => show(out, err, value, |out, list: &Vec<DetachedClub>| {
            render::detached_clubs(out, list)
        }),
        Request::ClubRestore(_) => show(out, err, value, render::club_restored),
        Request::ClubPurge(_) => show(out, err, value, render::club_purged),
        Request::ClubImport(_) => show(out, err, value, render::club_imported),
        Request::AuthRevoke(_) => show(out, err, value, render::tickets_revoked),
        Request::AccountBan(_) | Request::AccountMute(_) | Request::AccountTradeBlock(_) => {
            show(out, err, value, render::sanctioned)
        }
        Request::AccountUnban(_) | Request::AccountUnmute(_) | Request::AccountTradeUnblock(_) => {
            show(out, err, value, render::lifted)
        }
        Request::AdminRole => show(out, err, value, render::role),
        Request::AccountRecord(_) => show(out, err, value, render::record),
        Request::AccountNote(_) => show(out, err, value, render::noted),
        Request::AccessDeny(_) => show(out, err, value, render::denied_made),
        Request::AccessUndeny(_) => show(out, err, value, |out, ban: &AddressBanInfo| {
            render::address_bans(out, std::slice::from_ref(ban))
        }),
        Request::AccessDenied(_) => show(out, err, value, |out, list: &Vec<AddressBanInfo>| {
            render::address_bans(out, list)
        }),
        Request::PlayerCommand(_) => show(out, err, value, render::command_reply),
        Request::AccountSanctions(_) => show(out, err, value, render::sanctions),
        Request::AdminsList | Request::AdminsSecond(_) => {
            show(out, err, value, |out, report: &AdminsReport| {
                render::admins(out, &report.admins)?;
                let asked = if report.second {
                    "asked for"
                } else {
                    "not asked for"
                };
                writeln!(out, "a second admin: {asked}")
            })
        }
        Request::ApprovalsList => show(out, err, value, |out, list: &Vec<ApprovalInfo>| {
            render::approvals(out, list)
        }),
        Request::ApprovalsRefuse(_) => show(out, err, value, |out, info: &ApprovalInfo| {
            render::approvals(out, std::slice::from_ref(info))
        }),
        // No verb: nobody is named on the host, where the action itself runs at once.
        Request::ApprovalsAgree(_) => print_json(out, value),
        Request::AdminsAdd(_) | Request::AdminsSet(_) | Request::AdminsRemove(_) => {
            show(out, err, value, |out, admin: &AdminInfo| {
                render::admins(out, std::slice::from_ref(admin))
            })
        }
        Request::SanctionsList => show(out, err, value, |out, list: &Vec<SanctionInfo>| {
            render::sanctions_in_force(out, list)
        }),
        Request::SanctionsLift(_) => show(out, err, value, |out, info: &SanctionInfo| {
            render::sanctions_in_force(out, std::slice::from_ref(info))
        }),
        Request::SessionKick(_) => show(out, err, value, render::kicked),
        Request::ReportsList(_) => show(out, err, value, |out, list: &Vec<ReportInfo>| {
            render::reports(out, list)
        }),
        Request::AppealsList(_) => show(
            out,
            err,
            value,
            |out, list: &Vec<libretrv_admin::appeals::AppealInfo>| render::appeals(out, list),
        ),
        Request::AppealsAnswer(_) => show(out, err, value, render::appeal_answered),
        Request::ReportsResolve(_) => show(out, err, value, |out, report: &ReportInfo| {
            render::reports(out, std::slice::from_ref(report))
        }),
        Request::BugsList(_) | Request::BugsDelete(_) => show(
            out,
            err,
            value,
            |out, list: &Vec<libretrv_admin::results::BugReport>| render::bugs(out, list),
        ),
        Request::BugsShow(_) | Request::BugsSet(_) => show(out, err, value, render::bug),
        Request::WatchList(_) => show(out, err, value, render::watch_list),
        Request::WatchShow(_) => show(out, err, value, render::watch_show),
        Request::WatchLinks(_) => show(out, err, value, render::links),
        Request::WatchGains(_) => show(
            out,
            err,
            value,
            |out, gains: &Vec<libretrv_admin::results::WatchGain>| render::watch_gains(out, gains),
        ),
        Request::WatchReview(_) => show(out, err, value, render::watch_review),
        Request::ServerSay(_) => show(out, err, value, render::announced),
        Request::ServerMotd(_)
        | Request::ServerWelcome(_)
        | Request::ServerNotice(_)
        | Request::ServerBanner(_)
        | Request::SiteTheme(_)
        | Request::SiteDiscordApp(_)
        | Request::SiteNextBuild(_)
        | Request::SiteChatLinks(_)
        | Request::SiteLauncherColours(_)
        | Request::ServerLock(_)
        | Request::ServerShutdown(_)
        | Request::ServerState => show(out, err, value, render::server_state),
        Request::DataFiles => show(out, err, value, render::data_files),
        Request::DataShow(_) => show(out, err, value, render::data_file),
        Request::NetworkShow | Request::NetworkSet(_) => show(out, err, value, render::network),
        Request::SitePages | Request::SitePageSet(_) => show(out, err, value, render::site_pages),
        Request::ModsBanned | Request::ModsBan(_) | Request::ModsAllow(_) => {
            show(out, err, value, render::banned_mods)
        }
        Request::NewsList | Request::NewsSave(_) | Request::NewsDelete(_) => {
            show(out, err, value, render::news)
        }
        Request::UpdatesList | Request::UpdatesSave(_) | Request::UpdatesDelete(_) => {
            show(out, err, value, render::updates)
        }
        Request::ServerBackup => show(out, err, value, render::backup),
        Request::AccountTimeline(_) | Request::AccountSignIns(_) => {
            show(out, err, value, render::timeline)
        }
        Request::EconomyWatch(_) => show(out, err, value, render::money_watch),
        Request::ServerHistory(_) => show(out, err, value, render::history),
        Request::SignupsNumbers => show(out, err, value, render::sign_ups),
        Request::AccountAbout(_) => show(out, err, value, render::about),
        Request::ServerHealth(_) => show(out, err, value, render::health),
        Request::BackupsList => show(out, err, value, render::backups),
        // No verb: a look is written on the admin page, where it is seen.
        Request::AccountNameStyle(_)
        | Request::AccountNameStyleCheck(_)
        | Request::AccountNameStyleSet(_) => print_json(out, value),
        // No verb: the files are on this host.
        Request::BackupsOpen(_) | Request::BackupsRead(_) => print_json(out, value),
        Request::AccountRename(_) => show(out, err, value, render::renamed),
        Request::AccountReclaimNames(_) => show(out, err, value, render::reclaimed),
        Request::AuthStatus
        | Request::AuthSignup(_)
        | Request::MailSet(_)
        | Request::MailTest(_)
        | Request::MailConfirm(_)
        | Request::CaptchaSet(_)
        | Request::AuthTwoFactor(_) => show(out, err, value, render::auth_status),
        Request::AccountEmail(_) | Request::AccountTwoFactorOff(_) => {
            show(out, err, value, render::account_email)
        }
        Request::FeatureList | Request::FeatureSet(_) => show(out, err, value, render::features),
        Request::MailPreview(_) => show(out, err, value, render::mail_preview),
        Request::MailMailings | Request::MailSend(_) | Request::MailStop(_) => {
            show(out, err, value, render::mailings)
        }
        Request::WebhookList
        | Request::WebhookSave(_)
        | Request::WebhookSecret(_)
        | Request::WebhookSwitch(_)
        | Request::WebhookDelete(_) => show(out, err, value, render::webhooks),
        Request::WebhookTest(_) => show(out, err, value, render::webhook_tested),
        Request::GoalsList | Request::GoalsSave(_) | Request::GoalsDelete(_) => {
            show(out, err, value, render::goals)
        }
        Request::ShowcaseList(_)
        | Request::ShowcaseOpen(_)
        | Request::ShowcaseClose(_)
        | Request::ShowcaseDecide(_) => show(out, err, value, render::showcase),
        // `showcase picture` writes its file (Plan::Picture).
        Request::ShowcasePicture(_) => print_json(out, value),
        Request::ScheduleList
        | Request::ScheduleSave(_)
        | Request::SchedulePause(_)
        | Request::ScheduleDelete(_) => show(out, err, value, render::schedule),
        Request::ApiStatus | Request::ApiSet(_) => show(out, err, value, render::api_status),
        Request::ApiAppAdd(_) | Request::ApiAppSecret(_) => {
            show(out, err, value, render::api_app_issued)
        }
        Request::ApiRequests(_) => show(
            out,
            err,
            value,
            |out, list: &Vec<libretrv_admin::app_requests::AppRequestInfo>| {
                render::app_requests(out, list)
            },
        ),
        Request::ApiRequestAnswer(_) => show(
            out,
            err,
            value,
            |out, one: &libretrv_admin::app_requests::AppRequestInfo| {
                render::app_requests(out, std::slice::from_ref(one))
            },
        ),
        Request::ApiAppUsage(_) => show(out, err, value, render::api_app_usage),
        Request::ApiOpenIdKey(_) => show(out, err, value, render::api_openid_key),
        Request::ApiAppEdit(_)
        | Request::ApiAppSwitch(_)
        | Request::ApiAppLimit(_)
        | Request::ApiAppVerify(_)
        | Request::ApiAppRemove(_) => show(out, err, value, |out, app: &libretrv_admin::ApiApp| {
            render::api_apps(out, std::slice::from_ref(app))
        }),
        Request::AuthSessions(_) => show(out, err, value, |out, list: &Vec<TicketInfo>| {
            render::tickets(out, list)
        }),
        Request::InviteCreate(_) | Request::RedeemCreate(_) | Request::AccountSetupCode(_) => {
            show(out, err, value, render::code_issued)
        }
        Request::InviteReward | Request::InviteRewardSet(_) => {
            show(out, err, value, render::invite_reward)
        }
        Request::InviteList => show(out, err, value, |out, list: &Vec<CodeInfo>| {
            render::codes(out, list)
        }),
        Request::InviteRevoke(_) => show(out, err, value, |out, code: &CodeInfo| {
            render::codes(out, std::slice::from_ref(code))
        }),
        // `auth ticket` writes its file (Plan::Ticket); with --json, the JSON.
        Request::AuthTicket(_) => print_json(out, value),
        Request::WorldList => show(out, err, value, |out, list: &Vec<WorldSummary>| {
            render::worlds(out, list)
        }),
        Request::WorldCreate(_) => show(out, err, value, render::world_created),
        Request::WorldReset(_) => show(out, err, value, render::world_reset),
        Request::WorldPvp(_) => show(out, err, value, render::world_pvp),
        Request::WorldProtection(_) => show(out, err, value, render::world_protection),
        Request::WorldAssign(_) => show(out, err, value, render::world_assigned),
        Request::WorldTp(_) => show(out, err, value, render::world_travel),
        Request::WorldZone(_) => show(out, err, value, render::zone),
        Request::WorldMap(_) => show(out, err, value, render::world_map),
        Request::WorldMapLinks | Request::WorldMapLink(_) | Request::WorldMapEnd(_) => {
            show(out, err, value, render::map_links)
        }
        Request::WorldDungeons(_) => show(out, err, value, render::dungeons),
        Request::WorldDungeonPlace(_) => show(out, err, value, render::dungeon_placed),
        Request::WorldPlaceObject(_) => show(out, err, value, render::object_placed),
        Request::WorldRegen(_) => show(out, err, value, render::world_regen),
        Request::WorldProtect(_) => show(out, err, value, render::area_added),
        Request::WorldUnprotect(_) => show(out, err, value, render::area_removed),
        Request::WorldAreas(_) => show(out, err, value, |out, list: &Vec<ProtectedArea>| {
            render::areas(out, list)
        }),
        Request::PuppetAdd(_) | Request::PuppetStatus(_) | Request::PuppetAct(_) => {
            show(out, err, value, render::puppet)
        }
        Request::PuppetRemove(_) => show(out, err, value, render::puppet_removed),
        Request::BenchSet(_) | Request::BenchShow(_) | Request::BenchStop => {
            show(out, err, value, render::bench)
        }
        Request::PuppetList => show(out, err, value, |out, list: &Vec<PuppetStatus>| {
            render::puppets(out, list)
        }),
        Request::AuditTail(_) => show(out, err, value, |out, list: &Vec<AuditEntry>| {
            render::audit(out, list)
        }),
        Request::InventoryGrant(_)
        | Request::InventoryRemove(_)
        | Request::GearGrant(_)
        | Request::GemGrant(_) => show(out, err, value, render::items_changed),
        Request::InventoryList(_) => show(out, err, value, render::items_held),
        Request::GearRestat(_) => show(out, err, value, render::gear_restat),
        Request::XpGrant(_) | Request::LevelSet(_) => show(out, err, value, render::class_progress),
        Request::MasteryGrant(_) | Request::MasterySet(_) => show(out, err, value, render::mastery),
        Request::AccountPrivilege(_) => show(out, err, value, render::privilege),
        Request::SubclassSet(_) => show(out, err, value, render::subclass),
        Request::ProgressionShow(_) | Request::ProgressionSet(_) => {
            show(out, err, value, render::progression)
        }
        Request::AccountCollections(_) => show(out, err, value, render::collections_mode),
        Request::WalletGrant(_) => show(out, err, value, render::wallet),
        Request::StoreGrant(_) => show(out, err, value, render::store_grant),
        Request::CollectionGrant(_) | Request::CollectionRemove(_) => {
            show(out, err, value, render::collections_changed)
        }
        Request::CollectionList(_) => show(out, err, value, render::collections_held),
        Request::ItemSearch(_) => show(out, err, value, render::item_matches),
        Request::NameSearch(_) => show(out, err, value, render::name_matches),
        Request::TradeList => show(out, err, value, |out, posts: &Vec<TradePostReport>| {
            render::trades(out, posts)
        }),
        Request::MarketList(_) => show(out, err, value, |out, list: &Vec<ListingReport>| {
            render::listings(out, list)
        }),
        Request::MarketCancel(_) => show(out, err, value, render::listing_cancelled),
    }
}

fn print_json(out: &mut dyn Write, value: &Value) -> io::Result<()> {
    let text = serde_json::to_string_pretty(value)?;
    writeln!(out, "{}", render::terminal_safe_json(&text))
}

/// Renders `value` as a `T`; falls back to raw JSON (with a warning) when it has another shape,
/// e.g. after a version mismatch with trvd.
fn show<T, F>(out: &mut dyn Write, err: &mut dyn Write, value: &Value, render: F) -> io::Result<()>
where
    T: DeserializeOwned,
    F: FnOnce(&mut dyn Write, &T) -> io::Result<()>,
{
    match T::deserialize(value) {
        Ok(typed) => render(out, &typed),
        Err(error) => {
            writeln!(
                err,
                "trvctl: warning: unexpected result shape ({}); showing raw JSON",
                render::clean(&error.to_string())
            )?;
            print_json(out, value)
        }
    }
}

/// The mastery track of `--geode` or `--battle`.
fn mastery_track(geode: bool, battle: bool) -> libretrv_admin::MasteryTrackName {
    match (geode, battle) {
        (true, _) => libretrv_admin::MasteryTrackName::Geode,
        (_, true) => libretrv_admin::MasteryTrackName::Battle,
        _ => libretrv_admin::MasteryTrackName::Trv,
    }
}

#[cfg(test)]
mod tests {
    use libretrv_admin::results::{
        ImportStatus, ServerStatus, WorldProtectionReport, WorldResetReport,
    };
    use serde_json::json;

    use super::*;

    #[test]
    fn unexpected_shape_prints_json() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        print_result(
            &mut out,
            &mut err,
            false,
            &Request::Status,
            &json!({"odd": true}),
        )
        .unwrap();
        assert!(
            String::from_utf8(err)
                .unwrap()
                .contains("unexpected result shape")
        );
        let printed: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(printed, json!({"odd": true}));
    }

    #[test]
    fn net_shows_totals_and_budget() {
        use libretrv_admin::results::{AccountLabel, NetBudget, NetBytes, NetPlayer, NetReport};
        let bytes = |inbound, outbound| NetBytes { inbound, outbound };
        let report = NetReport {
            uptime_s: 90,
            players: vec![NetPlayer {
                account: AccountLabel {
                    id: libretrv_admin::AccountId(3),
                    label: Some("Rick".to_owned()),
                },
                world: Some("hub".to_owned()),
                connections: 3,
                bytes: bytes(2048, 3 << 20),
                rate: bytes(100, 4096),
                rtt_ms: Some(62.4),
                rttvar_ms: Some(8.0),
                retransmit_percent: Some(0.25),
            }],
            anonymous: 0,
            total: bytes(4096, 5 << 20),
            rate: bytes(100, 4096),
            day: "2026-11-28".to_owned(),
            today: bytes(8192, 7 << 20),
            budget: Some(NetBudget {
                bytes: 10 << 20,
                period: "day".to_owned(),
                used: (7 << 20) + 8192,
                projected: 9 << 20,
                ends: libretrv_admin::Timestamp::from_unix_seconds(1_764_374_400).unwrap(),
            }),
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let value = serde_json::to_value(&report).unwrap();
        print_result(&mut out, &mut err, false, &Request::ServerNet, &value).unwrap();
        let text = String::from_utf8(out).unwrap();
        for wanted in [
            "#3 (Rick)",
            "2.0 KiB / 3.0 MiB",
            "100 B/s / 4.0 KiB/s",
            "62 ±8 ms",
            "0.2 %",
            "today (2026-11-28 UTC): in / out 8.0 KiB / 7.0 MiB",
            "budget: 7.0 MiB of 10.0 MiB this day (70 %), projected 9.0 MiB (90 %)",
        ] {
            assert!(text.contains(wanted), "{wanted:?} in\n{text}");
        }
        assert!(err.is_empty());
    }

    #[test]
    fn typed_results_render_as_text() {
        let status = ServerStatus {
            version: "0.1.0".to_owned(),
            uptime_s: 3_725,
            build_profile: None,
            roles: vec!["as".to_owned(), "admin".to_owned()],
            sessions: vec![],
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let value = serde_json::to_value(&status).unwrap();
        print_result(&mut out, &mut err, false, &Request::Status, &value).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("up 1h 2m 5s"), "{text}");
        assert!(text.contains("roles: as, admin"), "{text}");
        assert!(text.contains("no players connected"), "{text}");
        assert!(err.is_empty());

        let report = WorldResetReport {
            world: WorldSummary {
                id: libretrv_admin::WorldId(2),
                name: "hub".to_owned(),
                kind: libretrv_admin::WorldKind::Hub,
                seed: 7,
                areas: 1,
                players: 0,
                pvp: false,
                protection: true,
                tier: None,
            },
            chunk_edits_removed: 12,
            objects_removed: 3,
        };
        let mut out = Vec::new();
        let value = serde_json::to_value(&report).unwrap();
        let request = Request::WorldReset(WorldResetParams {
            world: "hub".parse().unwrap(),
            confirm: true,
        });
        print_result(&mut out, &mut err, false, &request, &value).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "reset world #2 hub: 12 block edits and 3 placed objects discarded\n"
        );

        let mut switched = WorldProtectionReport {
            world: WorldSummary {
                protection: false,
                ..report.world.clone()
            },
            changed: true,
        };
        let request = Request::WorldProtection(WorldProtectionParams {
            world: "hub".parse().unwrap(),
            enabled: false,
        });
        let mut out = Vec::new();
        let value = serde_json::to_value(&switched).unwrap();
        print_result(&mut out, &mut err, false, &request, &value).unwrap();
        switched.changed = false;
        let value = serde_json::to_value(&switched).unwrap();
        print_result(&mut out, &mut err, false, &request, &value).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "protection off in world #2 hub: every block can be mined\n\
             protection off in world #2 hub: every block can be mined (unchanged)\n"
        );
        let mut out = Vec::new();
        let tiered = WorldSummary {
            id: libretrv_admin::WorldId(3),
            name: "master".to_owned(),
            kind: libretrv_admin::WorldKind::Adventure,
            tier: Some(3),
            ..report.world.clone()
        };
        let list = serde_json::to_value(vec![report.world.clone(), switched.world, tiered.clone()])
            .unwrap();
        print_result(&mut out, &mut err, false, &Request::WorldList, &list).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.lines().next().unwrap().ends_with("PVP  PROTECTION"),
            "{text}"
        );
        assert!(
            text.lines()
                .next()
                .unwrap()
                .contains("KIND       TIER  SEED"),
            "{text}"
        );
        assert!(text.lines().nth(1).unwrap().ends_with("off  on"), "{text}");
        assert!(text.lines().nth(2).unwrap().ends_with("off  off"), "{text}");
        assert!(
            text.lines()
                .nth(3)
                .unwrap()
                .contains("adventure     3     7"),
            "{text}"
        );
        // A world of a tier is created and an account assigned to it.
        let mut out = Vec::new();
        let value = serde_json::to_value(&tiered).unwrap();
        let create = Request::WorldCreate(WorldCreateParams {
            name: None,
            kind: libretrv_admin::WorldKind::Adventure,
            seed: None,
            tier: Some(3),
        });
        print_result(&mut out, &mut err, false, &create, &value).unwrap();
        let assignment = libretrv_admin::results::WorldAssignment {
            account: libretrv_admin::AccountId(4),
            world: Some(tiered),
        };
        let value = serde_json::to_value(&assignment).unwrap();
        let assign = Request::WorldAssign(WorldAssignParams {
            account: "4".parse().unwrap(),
            world: Some("master".parse().unwrap()),
        });
        print_result(&mut out, &mut err, false, &assign, &value).unwrap();
        let back = libretrv_admin::results::WorldAssignment {
            world: None,
            ..assignment
        };
        let value = serde_json::to_value(&back).unwrap();
        print_result(&mut out, &mut err, false, &assign, &value).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "created world #3 master (adventure of tier 3, seed 7)\n\
             account #4's next logins go to world #3 master\n\
             account #4's next logins go to the hub\n"
        );
        // A server that predates the switch leaves it out: on.
        let mut old = serde_json::to_value(&report.world).unwrap();
        old.as_object_mut().unwrap().remove("protection");
        assert!(
            serde_json::from_value::<WorldSummary>(old)
                .unwrap()
                .protection
        );
    }

    /// `line` split at spaces, a `'quoted part'` one word.
    fn words(line: &str) -> Vec<&str> {
        line.split('\'')
            .enumerate()
            .flat_map(|(i, part)| {
                if i % 2 == 1 {
                    vec![part]
                } else {
                    part.split_whitespace().collect()
                }
            })
            .collect()
    }

    /// What trvctl makes of `line`: the request it sends; for words, the search and the
    /// request the item found completes; or its usage refusal. Refused by the parser: the error.
    fn outcome(line: &str) -> Result<serde_json::Value, String> {
        let argv = std::iter::once("trvctl").chain(words(line));
        let command = Cli::try_parse_from(argv)
            .map_err(|error| error.render().to_string())?
            .command;
        Ok(match plan(command) {
            Ok(Plan::Call(request)) => serde_json::to_value(request).unwrap(),
            Ok(Plan::Secret { request }) => {
                let mut sent = serde_json::to_value(request).unwrap();
                sent["secret"] = true.into();
                sent
            }
            Ok(Plan::Resolve { item, wanted }) => {
                let kind = wanted.kind();
                let then = match wanted {
                    Wanted::Item { account, count } => json!({"account": account, "count": count}),
                    Wanted::Gear(params) => {
                        serde_json::to_value(Request::GearGrant(params)).unwrap()
                    }
                    Wanted::Gem(params) | Wanted::Ability(params) => {
                        serde_json::to_value(Request::GemGrant(params)).unwrap()
                    }
                    Wanted::Equip { puppet } => json!({"puppet": puppet}),
                };
                json!({"resolve": item.as_str(), "kind": kind, "then": then})
            }
            Err(Failure::Usage(message)) => json!({"usage": message}),
            _ => panic!("{line}: another plan"),
        })
    }

    fn plan_of(args: &[&str]) -> Result<Plan, Failure> {
        let argv = std::iter::once("trvctl").chain(args.iter().copied());
        plan(Cli::try_parse_from(argv).unwrap().command)
    }

    /// `line => json` rows, the JSON as `json!` takes it.
    macro_rules! rows {
        ($($line:literal => $want:tt),* $(,)?) => {
            [$(($line, json!($want))),*]
        };
    }

    /// Each verb form, through parse and plan: the request trvctl sends; for words, the search
    /// (`resolve`, `kind`) and the request the item found completes (`then`); or the usage
    /// refusal.
    #[test]
    fn each_verb_form_plans_its_request() {
        let rows = rows! {
            "world zone novice -300 45" =>
                {"method": "world.zone", "params": {"world": "novice", "x": -300, "z": 45}},
            "world dungeon list 2" => {"method": "world.dungeons", "params": {"world": 2}},
            "world dungeon place 2 lair 100 -40" => {"method": "world.dungeon_place",
                "params": {"at": [100, -40], "kit": "lair", "world": 2}},
            "world place hub placeable/chest_community 10 40 -3" =>
                {"method": "world.place_object", "params": {"at": [10, 40, -3],
                "prefab": "placeable/chest_community", "rotation": 0, "world": "hub"}},
            "world regen adept --seed 7 --yes" =>
                {"method": "world.regen", "params": {"confirm": true, "seed": 7, "world": "adept"}},
            "world create --tier 3 --seed 9" =>
                {"method": "world.create", "params": {"kind": "adventure", "seed": 9, "tier": 3}},
            "world create forest --kind hub" =>
                {"method": "world.create", "params": {"kind": "hub", "name": "forest"}},
            "world create --tier 0 --kind hub" => {"usage":
                "a world of a tier is an adventure world: leave --kind out or give adventure"},
            "world assign 4 master" =>
                {"method": "world.assign", "params": {"account": 4, "world": "master"}},
            "puppet add --account #3 --world hub --name Dummy --visible" =>
                {"method": "puppet.add", "params": {"account": 3, "name": "Dummy", "visible": true,
                "world": "hub"}},
            "puppet add --account 3" =>
                {"method": "puppet.add", "params": {"account": 3, "visible": false}},
            "puppet list" => {"method": "puppet.list"},
            "puppet status 4" => {"method": "puppet.status", "params": {"puppet": 4}},
            "puppet remove 4" => {"method": "puppet.remove", "params": {"puppet": 4}},
            "puppet act 7 equip 'zq party hat'" =>
                {"kind": "equipment", "resolve": "zq party hat", "then": {"puppet": 7}},
            "puppet act 2 goto -1.5 64 3" => {"method": "puppet.act",
                "params": {"action": {"kind": "goto", "x": -1.5, "y": 64.0, "z": 3.0},
                "puppet": 2}},
            "puppet status 2" => {"method": "puppet.status", "params": {"puppet": 2}},
            "puppet remove 2" => {"method": "puppet.remove", "params": {"puppet": 2}},
            "puppet act 2 spawn trex 5" => {"method": "puppet.act",
                "params": {"action": {"count": 5, "kind": "spawn", "mob": "trex"}, "puppet": 2}},
            "puppet act 1 equip 'zq party hat'" =>
                {"kind": "equipment", "resolve": "zq party hat", "then": {"puppet": 1}},
            "item find 'party hat' --kind gear --limit 5" => {"method": "item.search",
                "params": {"kind": "gear", "limit": 5, "query": "party hat"}},
            "mod watch" => {"method": "watch.list", "params": {"all": false, "days": 7}},
            "mod watch Rick --days 30" => {"method": "watch.show",
                "params": {"account": "Rick", "days": 30}},
            "mod gains --limit 5" => {"method": "watch.gains", "params": {"days": 7, "limit": 5}},
            "mod bugs --all" => {"method": "bugs.list", "params": {"all": true}},
            "mod bug 4" => {"method": "bugs.show", "params": {"id": 4}},
            "mod bug-set 4 fixed --answer Thanks" => {"method": "bugs.set",
                "params": {"id": 4, "state": "fixed", "answer": "Thanks"}},
            "mod bug-delete 4" => {"method": "bugs.delete", "params": {"id": 4}},
            "mod review 3 harmless --note lag" => {"method": "watch.review",
                "params": {"account": 3, "note": "lag", "verdict": "harmless"}},
            "server welcome Hello 'Have fun' --subtitle Hi" => {"method": "server.welcome",
                "params": {"title": "Hello", "subtitle": "Hi", "text": "Have fun"}},
            "server welcome --clear" => {"method": "server.welcome", "params": {}},
            "server notice 'Test phase'" => {"method": "server.notice",
                "params": {"text": "Test phase"}},
            "server notice --clear" => {"method": "server.notice", "params": {}},
            "server pages" => {"method": "site.pages"},
            "server page rules 'Be kind'" => {"method": "site.page_set",
                "params": {"page": "rules", "text": "Be kind"}},
            "server page terms --clear" => {"method": "site.page_set",
                "params": {"page": "terms"}},
            "server banner https://example.org/a.png --link https://example.org/news" =>
                {"method": "server.banner", "params": {
                    "picture": "https://example.org/a.png", "link": "https://example.org/news"}},
            "server theme lunar" => {"method": "site.theme", "params": {"theme": "lunar"}},
            "server discord-app 123456789012345678" => {"method": "site.discord_app", "params": {"app": "123456789012345678"}},
            "server next-build LIVE-1" => {"method": "site.next_build", "params": {"build": "LIVE-1"}},
            "server chat-links a.org b.org/x" => {"method": "site.chat_links", "params": {"sites": "a.org b.org/x"}},
            "server chat-links --none" => {"method": "site.chat_links", "params": {"sites": ""}},
            "server chat-links --usual" => {"method": "site.chat_links", "params": {}},
            "server next-build --clear" => {"method": "site.next_build", "params": {}},
            "server launcher-colours #ffc526 #4a1fa3" => {"method": "site.launcher_colours", "params": {"accent": "#ffc526", "main": "#4a1fa3"}},
            "server launcher-colours --clear" => {"method": "site.launcher_colours", "params": {}},
            "data list" => {"method": "data.files"},
            "data show delves/loot.yaml" => {"method": "data.show", "params": {"file": "delves/loot.yaml", "which": "current"}},
            "data show loot.yaml --before" => {"method": "data.show", "params": {"file": "loot.yaml", "which": "before"}},
            "data restore loot.yaml" => {"method": "data.restore", "params": {"file": "loot.yaml", "to": "builtin"}},
            "server network" => {"method": "network.show"},
            "server network https://network.example.org --region europe --language en --room 50 --tag PvE --official" =>
                {"method": "network.set", "params": {
                    "network": "https://network.example.org", "description": "", "region": "europe",
                    "language": "en", "tags": ["PvE"], "room": 50, "files": "official",
                    "characters": 6, "together": true}},
            "server network https://network.example.org --region asia --language ja --room 0 --characters 2 --one-at-a-time" =>
                {"method": "network.set", "params": {
                    "network": "https://network.example.org", "description": "", "region": "asia",
                    "language": "ja", "tags": [], "room": 0, "files": "own",
                    "characters": 2, "together": false}},
            "server banned-mods" => {"method": "mods.banned"},
            "server ban-mod Walls --mod amy/walls" => {"method": "mods.ban", "params": {"name": "Walls", "mod": "amy/walls"}},
            "server allow-mod 2" => {"method": "mods.allow", "params": {"number": 2}},
            "server news" => {"method": "news.list"},
            "server post-news 'Zq 1' 'Hello' --patch --number 2" => {"method": "news.save", "params": {"number": 2, "kind": "patch_notes", "title": "Zq 1", "text": "Hello"}},
            "server delete-news 2" => {"method": "news.delete", "params": {"number": 2}},
            "server updates" => {"method": "updates.list"},
            "server delete-update game 1.2" => {"method": "updates.delete", "params": {"of": "game", "version": "1.2"}},
            "server theme --auto" => {"method": "site.theme", "params": {}},
            "server banner --clear" => {"method": "server.banner", "params": {}},
            "auth signup open --web on" => {"method": "auth.signup",
                "params": {"mode": "open", "web": true}},
            "auth mail set mail.example.org --from trv@example.org --username trv" =>
                {"secret": true, "method": "mail.set", "params": {"host": "mail.example.org",
                "security": "starttls", "username": "trv", "from": "trv@example.org"}},
            "auth mail set 127.0.0.1 --from trv@example.org --port 25 --security none" =>
                {"method": "mail.set", "params": {"host": "127.0.0.1", "port": 25,
                "security": "none", "from": "trv@example.org"}},
            "auth mail clear" => {"method": "mail.set", "params": {}},
            "auth mail test me@example.org" => {"method": "mail.test",
                "params": {"to": "me@example.org"}},
            "auth mail confirm 012345" => {"method": "mail.confirm", "params": {"code": "012345"}},
            "auth captcha set 0xsite" => {"secret": true, "method": "captcha.set",
                "params": {"site_key": "0xsite"}},
            "auth two-factor on" => {"method": "auth.two_factor", "params": {"on": true}},
            "account two-factor-off Rick" => {"method": "account.two_factor_off",
                "params": {"account": "Rick"}},
            "auth captcha clear" => {"method": "captcha.set", "params": {}},
            "feature list" => {"method": "feature.list"},
            "feature off themes bug_reports" => {"method": "feature.set",
                "params": {"on": false, "features": ["themes", "bug_reports"]}},
            "api status" => {"method": "api.status"},
            "api on" => {"method": "api.set", "params": {"on": true}},
            "api off inventory boards" => {"method": "api.set",
                "params": {"on": false, "parts": ["inventory", "boards"]}},
            "api add 'zq app' --about 'Shows things.' --redirect https://app.example.org/back --scopes profile,claims" =>
                {"method": "api.app_add", "params": {"name": "zq app", "about": "Shows things.",
                "redirects": ["https://app.example.org/back"], "scopes": ["profile", "claims"],
                "public": false}},
            "api disable 2" => {"method": "api.app_switch", "params": {"id": 2, "on": false}},
            "api limit 2 600" => {"method": "api.app_limit", "params": {"id": 2, "per_minute": 600}},
            "api limit 2" => {"method": "api.app_limit", "params": {"id": 2}},
            "api edit 2 --about 'Shows more.' --scopes stats" => {"method": "api.app_edit",
                "params": {"id": 2, "about": "Shows more.", "scopes": ["stats"]}},
            "api secret 2 --keep 24" => {"method": "api.app_secret", "params": {"id": 2, "keep_hours": 24}},
            "api secret 2" => {"method": "api.app_secret", "params": {"id": 2}},
            "api usage 2 --days 7" => {"method": "api.app_usage", "params": {"id": 2, "days": 7}},
            "api remove 2" => {"usage": "api remove ends app 2 for every player who allowed it; re-run with --yes to confirm"},
            "api new-key" => {"method": "api.openid_key", "params": {"drop_old": false}},
            "api new-key --drop-old" => {"method": "api.openid_key", "params": {"drop_old": true}},
            "api remove 2 --yes" => {"method": "api.app_remove", "params": {"id": 2}},
            "account email Rick" => {"method": "account.email", "params": {"account": "Rick"}},
            "names title" => {"method": "name.search",
                "params": {"kind": "title", "limit": 30, "query": ""}},
            "names collectable 'zq wings' --within wings --limit 5" => {"method": "name.search",
                "params": {"kind": "collectable", "limit": 5, "query": "zq wings",
                "within": "wings"}},
            "item grant 3 placeable/block/primal/yellow 40" =>
                {"method": "inventory.grant", "params": {"account": 3, "count": 40,
                "prefab": "placeable/block/primal/yellow"}},
            "item grant Rick item/zq_potion" => {"method": "inventory.grant",
                "params": {"account": "Rick", "count": 1, "prefab": "item/zq_potion"}},
            "item remove 3 chest2 7 --count 2" => {"method": "inventory.remove",
                "params": {"account": 3, "container": "chest2", "count": 2, "slot": 7}},
            "club chests 7" => {"method": "club.chests", "params": {"club": "7"}},
            "club chest-remove 7 4" => {"method": "club.chest_remove",
                "params": {"club": "7", "officer": false, "slot": 4}},
            "club chest-remove 'Zq Crew' 4 --officer --count 2" => {"method": "club.chest_remove",
                "params": {"club": "Zq Crew", "count": 2, "officer": true, "slot": 4}},
            // Words are looked up first; a path that is no prefab is refused.
            "item grant 3 'zq potion'" =>
                {"kind": "holdable", "resolve": "zq potion", "then": {"account": 3, "count": 1}},
            "item grant 3 ../zq" =>
                {"usage": "invalid ITEM: a prefab path has no empty, '.' or '..' part"},
            "item list 3" => {"method": "inventory.list", "params": {"account": 3}},
            "item remove 3 bag 0" => {"method": "inventory.remove", "params": {"account": 3,
                "container": "bag", "slot": 0}},
            "gear grant 3 'pirate hat' --rarity crystal2 --level 4 --stat crit_damage=21 \
                --stat magic_find --style zq_hat_b.blueprint" =>
                {"kind": "gear", "resolve": "pirate hat", "then": {"method": "gear.grant",
                "params": {"account": 3, "level": 4, "rarity": 23, "stats": [{"amount": 21.0,
                "stat": "critical_damage"}, {"stat": "magic_find"}],
                "style": "zq_hat_b.blueprint"}}},
            "gear grant 3 --random --type sword --rarity 7" =>
                {"method": "gear.grant", "params": {"account": 3, "item_type": "melee",
                "rarity": 7}},
            "gear grant 3 equipment/zq_sword --rarity 7 --level 2" =>
                {"method": "gear.grant", "params": {"account": 3, "level": 2,
                "prefab": "equipment/zq_sword", "rarity": 7}},
            // --force asks trvd to skip the game's rules for what is given.
            "gear grant 3 equipment/zq_sword --force" => {"method": "gear.grant",
                "params": {"account": 3, "prefab": "equipment/zq_sword", "unchecked": true}},
            "gear grant 3 --random --type gun" =>
                {"method": "gear.grant", "params": {"account": 3, "item_type": "pistol"}},
            "gear grant 3 'zq party hat'" => {"kind": "gear", "resolve": "zq party hat",
                "then": {"method": "gear.grant", "params": {"account": 3}}},
            // A shorthand names the element and the size; trvd draws the gem.
            "gem grant 3 water_big --ability stunburst --tier 110 --level 5 --stat light" =>
                {"kind": "gem", "resolve": "stunburst", "then": {"method": "gem.grant",
                "params": {"account": 3, "element": "water", "level": 5, "size": "big",
                "stats": [{"stat": "light"}], "tier": 110}}},
            "gem grant 3" => {"method": "gem.grant", "params": {"account": 3}},
            "gem grant 3 water_big --force" => {"method": "gem.grant", "params": {"account": 3,
                "element": "water", "size": "big", "unchecked": true}},
            "gem grant 3 item/gem/zq" =>
                {"method": "gem.grant", "params": {"account": 3, "prefab": "item/gem/zq"}},
            "gem grant 3 water_big" => {"method": "gem.grant", "params": {"account": 3,
                "element": "water", "size": "big"}},
            "gem grant 3 'zq water gem'" => {"kind": "gem", "resolve": "zq water gem",
                "then": {"method": "gem.grant", "params": {"account": 3}}},
            "gem grant 3 cosmic --ability 'zq frenzy'" => {"kind": "gem", "resolve": "zq frenzy",
                "then": {"method": "gem.grant", "params": {"account": 3, "element": "cosmic"}}},
            // An ability goes with no gem named.
            "gem grant 3 'zq water gem' --ability 'zq frenzy'" =>
                {"usage": "--ability goes with an ELEMENT or no GEM, not with a gem named"},
            "gem grant 3 item/gem/zq --tier 110 --level 25" =>
                {"method": "gem.grant", "params": {"account": 3, "level": 25,
                "prefab": "item/gem/zq", "tier": 110}},
        };
        for (line, want) in rows {
            assert_eq!(outcome(line), Ok(want), "{line}");
        }
        // `puppet act 7 ...`: the action trvd is asked for.
        let actions = rows! {
            "goto -10.5 64 -3" => {"kind": "goto", "x": -10.5, "y": 64.0, "z": -3.0},
            "teleport 1 -2 3" => {"kind": "teleport", "x": 1.0, "y": -2.0, "z": 3.0},
            "face -90" => {"kind": "face", "yaw_degrees": -90.0},
            "attack" => {"kind": "attack", "seconds": 3.0},
            "attack 0.5" => {"kind": "attack", "seconds": 0.5},
            "follow 70001" => {"entity": 70001, "kind": "follow"},
            "follow Rick" => {"entity": "Rick", "kind": "follow"},
            "spawn tortoise_small" => {"count": 1, "kind": "spawn", "mob": "tortoise_small"},
            "spawn trex 5" => {"count": 5, "kind": "spawn", "mob": "trex"},
            "say 'hello there'" => {"channel": "say", "kind": "say", "text": "hello there"},
            "say --world hi" => {"channel": "world", "kind": "say", "text": "hi"},
            "emote wave" => {"emote": "wave", "kind": "emote"},
            "class icemage" => {"class": "icemage", "kind": "class"},
            "wander" => {"kind": "wander", "radius": 6.0},
            "equip equipment/zq_hat" => {"kind": "equip", "prefab": "equipment/zq_hat"},
            "world novice" => {"kind": "world", "world": "novice"},
            "style zq_hat_style.blueprint" => {"kind": "style", "style": "zq_hat_style.blueprint"},
            "unstyle zq_hat_style.blueprint" =>
                {"kind": "unstyle", "style": "zq_hat_style.blueprint"},
            "costume zq_pirate" => {"costume": "zq_pirate", "kind": "costume"},
            "uncostume zq_pirate" => {"costume": "zq_pirate", "kind": "uncostume"},
            "choose ally collections/pet/zq" =>
                {"collection": "ally", "kind": "choose", "prefab": "collections/pet/zq"},
            "jump" => {"kind": "jump"},
            "stop" => {"kind": "stop"},
            "ability" => {"kind": "ability"},
            "ability abilities/icemage/icicledrop --aim 1 -2.5 3" =>
                {"aim": [1.0, -2.5, 3.0], "kind": "ability",
                "path": "abilities/icemage/icicledrop"},
            "shoot" => {"kind": "shoot"},
            "fight" => {"kind": "fight"},
            "despawn" => {"kind": "despawn"},
        };
        for (line, action) in actions {
            let want = json!({"method": "puppet.act", "params": {"action": action, "puppet": 7}});
            assert_eq!(outcome(&format!("puppet act 7 {line}")), Ok(want), "{line}");
        }
        let refused: [(&[&str], &[&str]); 3] = [
            (
                &[],
                &[
                    "world dungeon place 2 lair 100",
                    "world place hub placeable/chest_community 1 2 3 --rotation 4",
                    "world create --tier 16",
                    "world create forest --tier 1",
                    "world create",
                    "puppet act 7 choose pets collections/pet/zq",
                    "puppet act 7 dance",
                    "puppet act 7 goto 1 2",
                    "puppet act 7 goto 1 2 z",
                    "puppet act 7 face",
                    "puppet act 7 follow -1",
                    "puppet act 7 spawn",
                    "puppet act 7 spawn T-Rex",
                    "puppet act 7 spawn trex 0",
                    "puppet act 7 spawn trex 6",
                    "puppet act 7 stop now",
                    "puppet act 7 ability abilities/icemage/icicledrop --aim 1 2",
                    "puppet act 7 ability --aim 1 2 3",
                    "puppet act 7 ability abilities/icemage/icicledrop --aim 1 2 3 --aim 4 5 6",
                    "item find hat --limit 0",
                    "item find '  '",
                    "item grant 3 item/zq 0",
                    "item grant 3 item/zq 1000001",
                    "item remove 3 chest7 0",
                    "item remove 3 bag 0 --count 0",
                    "gear grant 3",
                    "gear grant 3 hat --random",
                    "gear grant 3 hat --type hat",
                    "gear grant 3 hat --rarity mystic6",
                    "gear grant 3 hat --rarity 32",
                    "gear grant 3 hat --level 6",
                    "gear grant 3 hat --stat zq_power",
                    "gear grant 3 hat --stat light=bright",
                    "gear grant 3 --random --type ring",
                    "gear grant 3 equipment/zq --rarity 32",
                    "gear grant 3 equipment/zq --rarity 1 --level 6",
                    "gem grant 3 fire --level 0",
                    "gem grant 3 fire --tier 1000",
                    "gem grant 3 fire --stat x=1",
                    "gem grant 3 item/gem/zq --tier 1000",
                    "gem grant 3 item/gem/zq --level 0",
                ],
            ),
            (
                &["example.com"],
                &[
                    "puppet add",
                    "puppet add --account someone@example.com",
                    "puppet add --account 3 --name me@example.com",
                    "puppet status",
                    "puppet status -1",
                    "puppet remove #4",
                    "puppet act 4",
                ],
            ),
            (
                &["zq", "Zq"],
                &[
                    "puppet act 7 say '   '",
                    "puppet act 7 emote zqmoonwalk",
                    "puppet act 7 class ZqKnight",
                ],
            ),
        ];
        for (hidden, lines) in refused {
            for line in lines {
                let error = outcome(line).expect_err(line);
                assert!(!hidden.iter().any(|word| error.contains(word)), "{error}");
            }
        }
    }

    #[test]
    fn puppet_range_is_usage_error() {
        for (args, rule) in [
            (
                &["puppet", "act", "2", "goto", "2e6", "0", "0"][..],
                "x must be",
            ),
            (
                &["puppet", "act", "2", "teleport", "0", "inf", "0"],
                "y must be",
            ),
            (
                &["puppet", "act", "2", "teleport", "0", "0", "-1000001"],
                "z must be",
            ),
            (&["puppet", "act", "2", "face", "nan"], "finite angle"),
            (&["puppet", "act", "2", "attack", "0"], "seconds"),
            (&["puppet", "act", "2", "attack", "60.5"], "seconds"),
        ] {
            let Err(Failure::Usage(message)) = plan_of(args) else {
                panic!("{args:?} was not refused");
            };
            assert!(message.contains(rule), "{args:?}: {message}");
        }
    }

    #[test]
    fn import_status_lists_staged_rows() {
        let status = ImportStatus {
            account: libretrv_admin::results::AccountLabel {
                id: libretrv_admin::AccountId(3),
                label: Some("Rick".to_owned()),
            },
            state: libretrv_admin::ImportState::Staged,
            imported_at: None,
            imported_from_build: None,
            staged_rows: [("characters".to_owned(), 5), ("inventory".to_owned(), 10)]
                .into_iter()
                .collect(),
        };
        let mut out = Vec::new();
        render::import_status(&mut out, &status).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "account #3 (Rick): import staged\nstaged rows: characters 5, inventory 10\n"
        );
    }
}
