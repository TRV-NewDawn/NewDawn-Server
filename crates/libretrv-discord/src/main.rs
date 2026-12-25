//! `trv-discord CONFIG`: runs the bot until Discord refuses it.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use libretrv_discord::alerts::Alerts;
use libretrv_discord::commands::Commands;
use libretrv_discord::config::Config;
use libretrv_discord::discord::Discord;
use libretrv_discord::gateway;
use libretrv_discord::guard::Guard;
use libretrv_discord::links::Links;
use libretrv_discord::moderation::{self, Moderation};
use libretrv_discord::state::State;
use libretrv_discord::trove::Trove;
use tracing::{error, info};

/// How often the links look whether one is due.
const LINKS_EVERY: Duration = Duration::from_secs(60);

fn main() -> ExitCode {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            error!(%error, "the bot stopped");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args_os().skip(1);
    let (Some(path), None) = (arguments.next(), arguments.next()) else {
        return Err("usage: trv-discord CONFIG".into());
    };
    let config = Config::load(&PathBuf::from(path))?;
    let state = Arc::new(State::open(&config.state)?);
    let discord = Arc::new(Discord::new(&config.discord)?);
    let trove = Arc::new(Trove::new(&config.trove)?);
    let links = Arc::new(Links::new(
        Arc::clone(&discord),
        Arc::clone(&trove),
        Arc::clone(&state),
        config.roles,
    ));
    let guard = config
        .guard
        .map(|guard| Guard::start(Arc::clone(&discord), Arc::clone(&state), guard));
    let mut described = libretrv_discord::commands::described(&config.discord.commands);
    if let (Some(all), Some(staff)) = (described.as_array_mut(), &config.moderation) {
        all.extend(moderation::described(&staff.commands));
    }
    let moderation = config.moderation.map(|config| {
        Moderation::new(
            Arc::clone(&discord),
            Arc::clone(&state),
            guard.clone(),
            config,
        )
    });
    let commands = Commands::new(Arc::clone(&discord), Arc::clone(&trove), Arc::clone(&links));
    let commands = Arc::new(commands.with_moderation(moderation));
    discord.set_commands(&described)?;
    info!("the slash commands are set");

    if let Some(alerts) = config.alerts {
        let mut alerts = Alerts::new(Arc::clone(&discord), trove, state, alerts);
        std::thread::spawn(move || {
            loop {
                alerts.turn();
                std::thread::sleep(alerts.every());
            }
        });
    }
    std::thread::spawn(move || {
        links.end_unused();
        loop {
            links.sync_due();
            std::thread::sleep(LINKS_EVERY);
        }
    });
    Err(gateway::run(&discord, &commands, guard.as_deref()).into())
}
