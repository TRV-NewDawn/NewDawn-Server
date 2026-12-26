//! The connection over which Discord sends the slash commands and what the [`Guard`] looks at. Without a guard the bot
//! asks for no intents, so it hears nothing that is said in the server.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use serde_json::{Value, json};
use tracing::{debug, info, warn};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Error as WsError, Message, WebSocket};

use crate::arrivals::Door;
use crate::commands::Commands;
use crate::config::is_local;
use crate::discord::{Discord, DiscordError};
use crate::guard::Guard;

const CONNECT: Duration = Duration::from_secs(10);
/// How long a read waits, so that heartbeats go out in between.
const TICK: Duration = Duration::from_millis(250);
const MESSAGE_MAX: usize = 4 * 1024 * 1024;

/// Between two connections: at first, and at most.
const PAUSE: Duration = Duration::from_secs(2);
const PAUSE_MAX: Duration = Duration::from_secs(300);
/// A connection that lasted so long was a good one.
const GOOD: Duration = Duration::from_secs(60);

/// Discord takes the bot no more, and asking again does not help.
#[derive(Debug, thiserror::Error)]
pub enum Fatal {
    #[error("Discord refuses the bot's token")]
    Token,
    #[error("Discord closed the gateway for good with code {0}")]
    Closed(u16),
}

/// How a connection ended.
enum Ended {
    Fatal(Fatal),
    /// The session may go on over another connection.
    Resume(String),
    /// Another session has to start.
    Anew(String),
}

fn lost(error: impl std::fmt::Display) -> Ended {
    Ended::Resume(error.to_string())
}

/// Where a session goes on.
#[derive(Clone, Debug)]
struct Session {
    id: String,
    address: String,
}

trait Stream: Read + Write {}
impl<T: Read + Write> Stream for T {}
type Socket = WebSocket<Box<dyn Stream>>;

/// Those who look at what happens in the server.
#[derive(Clone, Copy, Default)]
pub struct Watch<'a> {
    pub guard: Option<&'a Guard>,
    pub doors: &'a [Door],
}

impl Watch<'_> {
    fn intents(self) -> u64 {
        self.guard.map_or(0, Guard::intents)
            | self.doors.iter().fold(0, |all, door| all | door.intents())
    }

    fn see(self, kind: &str, event: &Value) {
        if let Some(guard) = self.guard {
            guard.see(kind, event);
        }
        let raid = self.guard.is_some_and(Guard::in_raid);
        for door in self.doors {
            if !(raid && door.is_of_arrivals()) {
                door.see(kind, event);
            }
        }
    }
}

/// Hands the commands to `commands` until Discord refuses the bot.
pub fn run(discord: &Discord, commands: &Arc<Commands>, watch: Watch<'_>) -> Fatal {
    let mut session = None;
    let mut last = None;
    let mut pause = PAUSE;
    loop {
        let began = Instant::now();
        let ended = connection(discord, commands, watch, &mut session, &mut last);
        match ended {
            Ended::Fatal(fatal) => return fatal,
            Ended::Resume(why) => warn!(why, "the gateway's connection ended"),
            Ended::Anew(why) => {
                warn!(why, "the gateway's session ended");
                session = None;
                last = None;
            }
        }
        pause = if began.elapsed() > GOOD {
            PAUSE
        } else {
            (pause * 2).min(PAUSE_MAX)
        };
        std::thread::sleep(pause);
    }
}

/// The address to connect to for a new session. Discord allows a number of them in a day.
fn first_address(discord: &Discord) -> Result<String, Ended> {
    let told = match discord.gateway() {
        Ok(told) => told,
        Err(DiscordError::Refused(401, _)) => return Err(Ended::Fatal(Fatal::Token)),
        Err(error) => return Err(lost(error)),
    };
    let limit = &told["session_start_limit"];
    if limit["remaining"].as_u64() == Some(0) {
        let wait = Duration::from_millis(limit["reset_after"].as_u64().unwrap_or_default());
        warn!(seconds = wait.as_secs(), "Discord takes no new session yet");
        std::thread::sleep(wait);
    }
    let address = told["url"].as_str().map(str::to_owned);
    address.ok_or_else(|| lost("Discord names no gateway"))
}

fn open(discord: &Discord, address: &str) -> Result<Socket, String> {
    let said = |error: std::io::Error| error.to_string();
    let local = is_local(discord.api()) && is_local(address);
    let host = address.strip_prefix(if local { "ws://" } else { "wss://" });
    let host = host.ok_or("the gateway's address is not wss://")?;
    let host = host.split(['/', '?']).next().unwrap_or_default();
    let (name, port) = match host.split_once(':') {
        Some((name, port)) => (
            name,
            port.parse()
                .map_err(|_| "the gateway's port is no number")?,
        ),
        None => (host, 443),
    };
    let mut places = (name, port).to_socket_addrs().map_err(said)?;
    let place = places.next().ok_or("the gateway has no address")?;
    let tcp = TcpStream::connect_timeout(&place, CONNECT).map_err(said)?;
    tcp.set_read_timeout(Some(CONNECT)).map_err(said)?;
    tcp.set_write_timeout(Some(CONNECT)).map_err(said)?;
    let handle = tcp.try_clone().map_err(said)?;
    let stream: Box<dyn Stream> = if local {
        Box::new(tcp)
    } else {
        let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|error| error.to_string())?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let server = ServerName::try_from(name.to_owned()).map_err(|error| error.to_string())?;
        let tls = ClientConnection::new(Arc::new(config), server);
        Box::new(StreamOwned::new(
            tls.map_err(|error| error.to_string())?,
            tcp,
        ))
    };
    let scheme = if local { "ws" } else { "wss" };
    let asked = format!("{scheme}://{host}/?v=10&encoding=json");
    let limits = WebSocketConfig::default()
        .max_message_size(Some(MESSAGE_MAX))
        .max_frame_size(Some(MESSAGE_MAX));
    let opened = tungstenite::client::client_with_config(asked, stream, Some(limits));
    let (socket, _) = opened.map_err(|error| error.to_string())?;
    handle.set_read_timeout(Some(TICK)).map_err(said)?;
    Ok(socket)
}

fn send(socket: &mut Socket, message: &Value) -> Result<(), Ended> {
    socket
        .send(Message::text(message.to_string()))
        .map_err(lost)
}

/// The next message; `None` when none came within a [`TICK`].
fn next(socket: &mut Socket) -> Result<Option<Value>, Ended> {
    match socket.read() {
        Ok(Message::Text(text)) => {
            let read = serde_json::from_str(&text);
            read.map(Some).map_err(lost)
        }
        Ok(Message::Close(close)) => Err(closed(close.map(|close| u16::from(close.code)))),
        Ok(_) => Ok(None),
        Err(WsError::Io(error))
            if matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(lost(error)),
    }
}

fn closed(code: Option<u16>) -> Ended {
    match code {
        Some(4004) => Ended::Fatal(Fatal::Token),
        Some(code @ 4010..=4014) => Ended::Fatal(Fatal::Closed(code)),
        Some(code @ (1000 | 1001 | 4003 | 4007 | 4009)) => Ended::Anew(format!("code {code}")),
        code => lost(format!("closed with {code:?}")),
    }
}

/// One connection, from its start to its end.
fn connection(
    discord: &Discord,
    commands: &Arc<Commands>,
    watch: Watch<'_>,
    session: &mut Option<Session>,
    last: &mut Option<i64>,
) -> Ended {
    match serve(discord, commands, watch, session, last) {
        Ok(never) => match never {},
        Err(ended) => ended,
    }
}

fn serve(
    discord: &Discord,
    commands: &Arc<Commands>,
    watch: Watch<'_>,
    session: &mut Option<Session>,
    last: &mut Option<i64>,
) -> Result<std::convert::Infallible, Ended> {
    let address = match session {
        Some(session) => session.address.clone(),
        None => first_address(discord)?,
    };
    let mut socket = open(discord, &address).map_err(|why| match session {
        Some(_) => Ended::Anew(why),
        None => lost(why),
    })?;
    let began = Instant::now();
    let hello = loop {
        if let Some(hello) = next(&mut socket)? {
            break hello;
        }
        if began.elapsed() > CONNECT {
            return Err(lost("the gateway said nothing"));
        }
    };
    let every = hello["d"]["heartbeat_interval"]
        .as_u64()
        .filter(|_| hello["op"] == 10);
    let every = Duration::from_millis(every.ok_or_else(|| lost("the gateway did not say hello"))?);
    // The first beat comes early at random, so that not all bots beat at once after an outage.
    let part = f64::from(
        std::time::UNIX_EPOCH
            .elapsed()
            .unwrap_or_default()
            .subsec_millis(),
    ) / 1000.0;
    let mut beat = Instant::now() + every.mul_f64(part);
    let mut heard = true;

    let first = match session {
        Some(session) => json!({
            "op": 6,
            "d": { "token": discord.token(), "session_id": session.id, "seq": last },
        }),
        None => json!({
            "op": 2,
            "d": {
                "token": discord.token(),
                "intents": watch.intents(),
                "properties": { "os": std::env::consts::OS, "browser": "trv-discord", "device": "trv-discord" },
            },
        }),
    };
    send(&mut socket, &first)?;
    loop {
        if Instant::now() >= beat {
            if !heard {
                return Err(lost("the gateway answered no heartbeat"));
            }
            heard = false;
            send(&mut socket, &json!({ "op": 1, "d": last }))?;
            beat = Instant::now() + every;
        }
        let Some(message) = next(&mut socket)? else {
            continue;
        };
        if let Some(sequence) = message["s"].as_i64() {
            *last = Some(sequence);
        }
        match message["op"].as_u64() {
            Some(0) => dispatched(commands, watch, session, message),
            Some(1) => send(&mut socket, &json!({ "op": 1, "d": last }))?,
            Some(7) => return Err(lost("Discord asks for another connection")),
            Some(9) if message["d"] == true => return Err(lost("Discord asks to resume")),
            Some(9) => return Err(Ended::Anew("Discord knows it no more".to_owned())),
            Some(11) => heard = true,
            op => debug!(?op, "the gateway said something unknown"),
        }
    }
}

fn dispatched(
    commands: &Arc<Commands>,
    watch: Watch<'_>,
    session: &mut Option<Session>,
    mut message: Value,
) {
    match message["t"].as_str() {
        Some("READY") => {
            let of = |name: &str| message["d"][name].as_str().map(str::to_owned);
            let parts = of("session_id").zip(of("resume_gateway_url"));
            *session = parts.map(|(id, address)| Session { id, address });
            info!("the bot is connected");
        }
        Some("RESUMED") => info!("the bot is connected again"),
        Some("INTERACTION_CREATE") => commands.take(message["d"].take()),
        Some(kind) => {
            watch.see(kind, &message["d"]);
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_token_is_for_good_and_a_lost_connection_is_not() {
        assert!(matches!(closed(Some(4004)), Ended::Fatal(Fatal::Token)));
        assert!(matches!(
            closed(Some(4014)),
            Ended::Fatal(Fatal::Closed(4014))
        ));
        assert!(matches!(closed(Some(4009)), Ended::Anew(_)));
        assert!(matches!(closed(Some(4000)), Ended::Resume(_)));
        assert!(matches!(closed(None), Ended::Resume(_)));
    }
}
