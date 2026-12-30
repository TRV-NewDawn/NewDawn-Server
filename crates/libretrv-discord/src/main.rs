//! `trv-discord CONFIG`: runs the bot until Discord refuses it. `trv-discord CONFIG arrival USER` tells once of a user
//! as if it joined now, and `trv-discord CONFIG tickets` posts the buttons that open tickets.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use libretrv_discord::alerts::Alerts;
use libretrv_discord::arrivals::{Arrivals, departures};
use libretrv_discord::commands::Commands;
use libretrv_discord::config::Config;
use libretrv_discord::discord::Discord;
use libretrv_discord::gateway::{self, Watch};
use libretrv_discord::guard::Guard;
use libretrv_discord::links::Links;
use libretrv_discord::members::Members;
use libretrv_discord::moderation::{self, Moderation};
use libretrv_discord::posts::Posts;
use libretrv_discord::publish::Publish;
use libretrv_discord::reporters::Reporters;
use libretrv_discord::state::State;
use libretrv_discord::tickets::Tickets;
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
    let usage = "usage: trv-discord CONFIG [arrival USER | tickets]";
    let path = arguments.next().ok_or(usage)?;
    let more: Vec<_> = arguments.collect();
    let config = Config::load(&PathBuf::from(path))?;
    let discord = Arc::new(Discord::new(&config.discord)?);
    let arrivals = config
        .arrivals
        .map(|config| Arrivals::new(Arc::clone(&discord), config))
        .transpose()?;
    match more.as_slice() {
        [] => {}
        [what, user] if what == "arrival" => {
            let user = user.to_str().and_then(|user| user.parse().ok());
            let arrivals = arrivals.ok_or("the configuration has no arrivals")?;
            return Ok(arrivals.show(user.ok_or(usage)?)?);
        }
        [what] if what == "tickets" => {
            let tickets = config.tickets.ok_or("the configuration has no tickets")?;
            return Ok(Tickets::show(&discord, &tickets)?);
        }
        _ => return Err(usage.into()),
    }
    let trove = Arc::new(Trove::new(config.trove.as_ref())?);
    let state = Arc::new(State::open(&config.state)?);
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
    let tickets = config
        .tickets
        .map(|config| Tickets::new(Arc::clone(&discord), Arc::clone(&state), config));
    let commands = Commands::new(Arc::clone(&discord), Arc::clone(&trove), Arc::clone(&links));
    let commands = Arc::new(commands.with_moderation(moderation).with_tickets(tickets));
    discord.set_commands(&described)?;
    info!("the slash commands are set");

    if let Some(posts) = config.posts {
        let posts = Posts::new(Arc::clone(&discord), Arc::clone(&state), posts);
        std::thread::spawn(move || {
            loop {
                posts.turn();
                std::thread::sleep(posts.every());
            }
        });
    }
    if let Some(publish) = config.publish {
        let publish = Publish::new(Arc::clone(&discord), Arc::clone(&state), publish);
        std::thread::spawn(move || {
            loop {
                publish.turn();
                std::thread::sleep(publish.every());
            }
        });
    }
    if let Some(members) = config.members {
        let members = Members::new(Arc::clone(&discord), members);
        std::thread::spawn(move || {
            loop {
                members.turn();
                std::thread::sleep(members.every());
            }
        });
    }
    if let Some(reporters) = config.reporters {
        let reporters = Reporters::new(Arc::clone(&discord), reporters);
        std::thread::spawn(move || {
            loop {
                reporters.turn();
                std::thread::sleep(reporters.every());
            }
        });
    }
    if let Some(alerts) = config.alerts {
        let mut alerts = Alerts::new(Arc::clone(&discord), trove, state, alerts);
        std::thread::spawn(move || {
            loop {
                alerts.turn();
                std::thread::sleep(alerts.every());
            }
        });
    }
    if config.trove.is_some() {
        std::thread::spawn(move || {
            links.end_unused();
            loop {
                links.sync_due();
                std::thread::sleep(LINKS_EVERY);
            }
        });
    }
    let left = config.departures;
    let left = left.map(|config| departures(Arc::clone(&discord), &config));
    let doors: Vec<_> = arrivals
        .map(Arrivals::open)
        .into_iter()
        .chain(left)
        .collect();
    let watch = Watch {
        guard: guard.as_deref(),
        doors: &doors,
    };
    Err(gateway::run(&discord, &commands, watch).into())
}
