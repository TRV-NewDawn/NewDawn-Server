//! The `trvd` binary. `trvd [--config PATH]` runs the server, `trvd check-config` checks a
//! configuration, `trvd content-pack --out DIR` writes a content pack of the install, and `trvd
//! auth init` writes the keys for local accounts. The `libretrvd` library does the work.

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use clap::Parser;
use libretrvd::cli::{AuthCommand, Cli, Command};
use libretrvd::notify::StartGrace;
use libretrvd::{Config, Notifier, ServerBuilder, SystemdNotifier, logging, startup};
use tracing::{error, info, warn};

/// Configuration or command-line problem.
const EXIT_CONFIG: u8 = 2;
/// Startup or runtime failure.
const EXIT_FAILURE: u8 = 1;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let mut stdout = std::io::stdout();
    let done = match &cli.command {
        Some(Command::CheckConfig) => startup::check_config(&cli.config, &mut stdout),
        Some(Command::ContentPack { out }) => {
            libretrvd::content_pack::write_content_pack(&cli.config, out, &mut stdout)
        }
        Some(Command::UpdateAssets) => return update_assets(&cli.config),
        Some(Command::ResetPlayers { yes }) => {
            let config = match load(&cli.config) {
                Ok(config) => config,
                Err(code) => return code,
            };
            let done = libretrvd::reset_players::reset_players(&config, *yes, &mut stdout);
            if let Err(error) = &done {
                eprintln!("trvd: {error}");
            }
            done.is_ok()
        }
        Some(Command::Auth(command)) => {
            let config = match load(&cli.config) {
                Ok(config) => config,
                Err(code) => return code,
            };
            match command {
                AuthCommand::Init { force } => {
                    libretrvd::identity_init(&config.auth.secrets_dir, *force, &mut stdout)
                }
                AuthCommand::Kit { out } => libretrvd::write_launch_kit(&config, out, &mut stdout),
            }
        }
        None => return run(&cli),
    };
    if done {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(EXIT_FAILURE)
    }
}

fn load(path: &Path) -> Result<Config, ExitCode> {
    Config::load(path).map_err(|error| {
        eprintln!("trvd: {error}");
        ExitCode::from(EXIT_CONFIG)
    })
}

fn update_assets(path: &Path) -> ExitCode {
    let config = match load(path) {
        Ok(config) => config,
        Err(code) => return code,
    };
    let Some(assets) = &config.assets else {
        eprintln!("trvd: the configuration has no assets section");
        return ExitCode::from(EXIT_CONFIG);
    };
    match libretrvd::assets::update(assets, &mut std::io::stdout()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("trvd: {error}");
            ExitCode::from(EXIT_FAILURE)
        }
    }
}

fn run(cli: &Cli) -> ExitCode {
    let config = match load(&cli.config) {
        Ok(config) => config,
        Err(code) => return code,
    };
    if let Err(error) = libretrvd::data_files::give(config.world.data_dir.as_deref()) {
        eprintln!("trvd: world.data_dir: {error}");
        return ExitCode::from(EXIT_CONFIG);
    }
    let exemptions = logging::Exemptions::from_config(&cli.config, &config);
    let telemetry = config.telemetry.enabled;
    if let Err(error) = logging::init_with(
        &config.logging.level,
        config.logging.format,
        exemptions,
        telemetry,
    ) {
        eprintln!("trvd: {error}");
        return ExitCode::from(EXIT_CONFIG);
    }
    if telemetry {
        libretrvd::telemetry::install_panic_hook();
    }
    for warning in config.warnings() {
        warn!(key = %warning.key, "{}", warning.message);
    }
    match startup::raise_open_files() {
        Ok(Some(open_files)) => info!(open_files, "open-file limit"),
        Ok(None) => info!("open-file limit: unlimited"),
        Err(error) => warn!(%error, "the open-file limit could not be raised to the hard limit"),
    }
    let notifier: Arc<dyn Notifier> = Arc::new(SystemdNotifier);
    notifier.status("starting: checking the install and the protocol profile");
    // Extend the start timeout until every listener is bound: a cold start on a small machine is
    // slow.
    let grace = StartGrace::start(Arc::clone(&notifier));
    if let Some(assets) = &config.assets {
        libretrvd::assets::fetch_missing(assets);
    }
    // Load the hub entry that trvd builds players into. The placeholder content builds no
    // players, so it is refused here.
    let loaded = startup::prepare(&config)
        .and_then(|prepared| prepared.world_entry().map(|entry| (prepared, entry)));
    let (prepared, entry) = match loaded {
        Ok(loaded) => loaded,
        Err(error) => {
            error!("{error}");
            notifier.status(&format!("failed: {error}"));
            return ExitCode::from(EXIT_FAILURE);
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("trvd")
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            error!(%error, "cannot start the async runtime");
            return ExitCode::from(EXIT_FAILURE);
        }
    };
    let version_check = prepared.profile.version_check.value.clone();
    let build = prepared.profile.build.clone();
    let source = libretrvd::reload::ConfigSource {
        path: cli.config.clone(),
        config: config.clone(),
        build: libretrvd::reload::Build::of(&prepared.fingerprint, &build),
    };
    let outcome = runtime.block_on(async move {
        let mut builder =
            ServerBuilder::from_config(&config, prepared.keys, version_check, Some(build))?
                .reload_from(source)
                .auth(prepared.auth)
                .world_content(prepared.content)
                .hub_entry(entry)
                .notifier(Arc::clone(&notifier));
        if let Some(mobs) = prepared.mobs {
            builder = builder.mobs(mobs);
        }
        if let Some(decorations) = prepared.decorations {
            builder = builder.decorations(decorations);
        }
        if let Some(dungeons) = prepared.dungeons {
            builder = builder.dungeons(dungeons);
        }
        if let Some(arrival) = prepared.sky_arrival {
            builder = builder.sky_arrival(arrival);
        }
        if let Some(plaza) = prepared.hub_plaza {
            builder = builder.hub_plaza(plaza);
        }
        if let Some(marker) = prepared.sky_marker {
            builder = builder.sky_marker(marker);
        }
        if let Some(pads) = prepared.spawn_shrines {
            builder = builder.spawn_shrines(pads);
        }
        if let Some(rooms) = prepared.delve_rooms {
            builder = builder.delve_rooms(rooms);
        }
        builder = builder.geode_caves(config.world.geode_caves);
        builder = builder
            .everdark(config.world.everdark)
            .drowned(config.world.drowned)
            .skylands(config.world.skylands)
            .topside(config.world.topside)
            .igneous(config.world.igneous);
        if let Some(kits) = prepared.cave_kits {
            builder = builder.cave_kits(kits);
        }
        if let Some(tower) = prepared.tower {
            builder = builder.tower(tower);
        }
        if let Some(data) = prepared.store {
            builder = builder.store_data(data);
        }
        if let Some(columns) = prepared.map_columns {
            builder = builder.map_columns(columns);
        }
        if let Some(geode) = prepared.geode_hub {
            builder = builder.geode_hub(geode);
        }
        let shutdown = shutdown_signal();
        let server = builder.start().await?;
        drop(grace);
        let restart = server.restart_flag();
        let stopped = server.run_until(shutdown).await;
        Ok::<_, libretrvd::StartError>(stopped.map(|()| restart.load(Ordering::Relaxed)))
    });
    match outcome {
        Ok(Ok(true)) => {
            info!("trvd stopped for a restart");
            ExitCode::from(libretrvd::EXIT_RESTART)
        }
        Ok(Ok(false)) => ExitCode::SUCCESS,
        Ok(Err(stopped)) => {
            error!("trvd stopped on its own: {stopped}");
            ExitCode::from(EXIT_FAILURE)
        }
        Err(error) => {
            error!("{error}");
            ExitCode::from(EXIT_FAILURE)
        }
    }
}

/// Completes at SIGTERM or SIGINT; a SIGTERM counts from the call on, before the first poll.
fn shutdown_signal() -> impl Future<Output = ()> {
    use tokio::signal::unix::{SignalKind, signal};
    let terminate = signal(SignalKind::terminate());
    async move {
        match terminate {
            Ok(mut terminate) => {
                tokio::select! {
                    _ = terminate.recv() => info!("SIGTERM received"),
                    result = tokio::signal::ctrl_c() => match result {
                        Ok(()) => info!("SIGINT received"),
                        Err(error) => error!(%error, "cannot wait for SIGINT"),
                    },
                }
            }
            Err(error) => {
                error!(%error, "cannot listen for SIGTERM; only SIGINT stops trvd");
                if let Err(error) = tokio::signal::ctrl_c().await {
                    error!(%error, "cannot wait for SIGINT either");
                    std::future::pending::<()>().await;
                }
            }
        }
    }
}
