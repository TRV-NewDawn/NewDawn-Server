//! The bot against stand-ins of Discord and of trvd's API on 127.0.0.1.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use libretrv_discord::alerts::Alerts;
use libretrv_discord::commands::Commands;
use libretrv_discord::config::Config;
use libretrv_discord::discord::Discord;
use libretrv_discord::gateway::{self, Fatal};
use libretrv_discord::links::Links;
use libretrv_discord::state::{Link, State};
use libretrv_discord::trove::Trove;
use serde_json::{Value, json};
use tungstenite::protocol::CloseFrame;
use tungstenite::{Message, WebSocket};

const USER: u64 = 77;

/// A request that a stand-in got.
#[derive(Clone, Debug)]
struct Asked {
    line: String,
    headers: BTreeMap<String, String>,
    body: String,
}

impl Asked {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

type Answers = dyn Fn(&Asked) -> (u16, Value) + Send + Sync;

/// An HTTP server that answers with a function and keeps what it was asked.
struct StandIn {
    address: String,
    asked: Arc<Mutex<Vec<Asked>>>,
    answers: Arc<Mutex<Arc<Answers>>>,
}

impl StandIn {
    fn start(answers: impl Fn(&Asked) -> (u16, Value) + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stand_in = Self {
            address: format!("http://{}", listener.local_addr().unwrap()),
            asked: Arc::default(),
            answers: Arc::new(Mutex::new(Arc::new(answers))),
        };
        let (asked, answers) = (Arc::clone(&stand_in.asked), Arc::clone(&stand_in.answers));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (asked, answers) = (Arc::clone(&asked), Arc::clone(&answers));
                std::thread::spawn(move || serve(stream, &asked, &answers));
            }
        });
        stand_in
    }

    fn answer_with(&self, answers: impl Fn(&Asked) -> (u16, Value) + Send + Sync + 'static) {
        *self.answers.lock().unwrap() = Arc::new(answers);
    }

    /// The requests so far whose first line starts with `line`.
    fn got(&self, line: &str) -> Vec<Asked> {
        let asked = self.asked.lock().unwrap();
        let of = asked.iter().filter(|asked| asked.line.starts_with(line));
        of.cloned().collect()
    }

    /// The first request whose line starts with `line`, once it came.
    fn wait_for(&self, line: &str) -> Asked {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(asked) = self.got(line).into_iter().next() {
                return asked;
            }
            assert!(
                Instant::now() < until,
                "no {line}: {:?}",
                self.asked.lock().unwrap()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn serve(stream: TcpStream, asked: &Mutex<Vec<Asked>>, answers: &Mutex<Arc<Answers>>) {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or_default() == 0 {
        return;
    }
    let mut headers = BTreeMap::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        let Some((name, value)) = header.trim().split_once(':') else {
            break;
        };
        headers.insert(name.to_lowercase(), value.trim().to_owned());
    }
    let length = headers
        .get("content-length")
        .map_or(0, |length| length.parse().unwrap());
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let request = Asked {
        line: line.trim().trim_end_matches(" HTTP/1.1").to_owned(),
        headers,
        body: String::from_utf8(body).unwrap(),
    };
    asked.lock().unwrap().push(request.clone());
    let answers = Arc::clone(&answers.lock().unwrap());
    let (status, body) = answers(&request);
    let body = if status == 204 {
        String::new()
    } else {
        body.to_string()
    };
    let answer = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = reader.get_mut().write_all(answer.as_bytes());
}

struct Bot {
    state: Arc<State>,
    discord: Arc<Discord>,
    trove: Arc<Trove>,
    links: Arc<Links>,
    commands: Arc<Commands>,
    config: Config,
    _folder: tempfile::TempDir,
}

fn bot(discord: &StandIn, trove: &StandIn, roles: Value) -> Bot {
    let folder = tempfile::tempdir().unwrap();
    let file = |name: &str| folder.path().join(name);
    std::fs::write(file("token"), "zq.token\n").unwrap();
    std::fs::write(file("secret"), "zqsecret\n").unwrap();
    let config = json!({
        "discord": {
            "application": "10",
            "guild": "20",
            "token_file": file("token"),
            "page": "https://trv.example.org",
            "api": discord.address,
        },
        "trove": {"address": trove.address, "app": "zqbot", "secret_file": file("secret")},
        "state": file("state.json"),
        "alerts": {"channel": "30", "kinds": ["player_report", "server_down", "rare_drop"]},
        "roles": roles,
    });
    let config = Config::parse(&config.to_string()).unwrap();
    let state = Arc::new(State::open(&config.state).unwrap());
    let discord = Arc::new(Discord::new(&config.discord).unwrap());
    let trove = Arc::new(Trove::new(&config.trove).unwrap());
    let links = Arc::new(Links::new(
        Arc::clone(&discord),
        Arc::clone(&trove),
        Arc::clone(&state),
        config.roles.clone(),
    ));
    let commands = Arc::new(Commands::new(
        Arc::clone(&discord),
        Arc::clone(&trove),
        Arc::clone(&links),
    ));
    Bot {
        state,
        discord,
        trove,
        links,
        commands,
        config,
        _folder: folder,
    }
}

impl Bot {
    fn alerts(&self) -> Alerts {
        Alerts::new(
            Arc::clone(&self.discord),
            Arc::clone(&self.trove),
            Arc::clone(&self.state),
            self.config.alerts.clone().unwrap(),
        )
    }
}

fn nothing(_: &Asked) -> (u16, Value) {
    (200, json!({}))
}

/// What the player of a test is, for the public address and its own.
fn player() -> Value {
    json!({
        "id": 5,
        "name": "Zq_One",
        "mastery": {"trv": 250, "geode": 9, "battle": 3},
        "power_rank": 41234,
        "classes": [
            {"class": "Knight", "level": 30, "paragon": 0, "power_rank": 41234},
            {"class": "Bard", "level": 12, "paragon": 0, "power_rank": null},
        ],
        "club": {"id": 12, "name": "**Zq** @everyone <@1>"},
    })
}

/// Types the command `name` over a gateway of the test's own; returns what the bot answered.
fn typed(discord: &StandIn, bot: &Bot, name: &str, value: Option<&str>) -> Asked {
    let options: Vec<Value> = value
        .map(|value| json!({"type": 3, "name": "x", "value": value}))
        .into_iter()
        .collect();
    let key = format!("key{}", discord.asked.lock().unwrap().len());
    let interaction = json!({
        "id": "40",
        "type": 2,
        "token": key,
        "guild_id": "20",
        "member": {"user": {"id": USER.to_string()}},
        "data": {"name": name, "options": options},
    });
    bot.commands.take(interaction);
    discord.wait_for(&format!("PATCH /webhooks/10/{key}/messages/@original"))
}

#[test]
fn commands_answer_without_formatting_or_mentions_of_players() {
    let discord = StandIn::start(nothing);
    let trove = StandIn::start(|asked| match asked.line.as_str() {
        "GET /api/v1/players/Zq%5FOne" | "GET /api/v1/players/Zq_One" => (200, player()),
        "GET /api/v1/market?per_page=10&name=zq%20ore" => (
            200,
            json!({"total": 12, "items": [{
                "item": "zq/ore", "name": "Zq *Ore*", "currency": "flux", "currency_name": "Flux",
                "listings": 2, "count": 1500, "lowest_each": 2.5, "average_each": 3.0,
            }]}),
        ),
        "GET /api/v1/market?per_page=10&name=none" => (200, json!({"total": 0, "items": []})),
        "GET /api/v1/events?days=7&per_page=20" => (
            200,
            json!({"items": [
                {"name": "Zq Fest", "on": true, "starts_at": null, "ends_at": "1970-01-01T00:01:00Z"},
                {"name": null, "on": true, "starts_at": null, "ends_at": null},
            ]}),
        ),
        "GET /api/v1/boards" => (
            200,
            json!({"boards": [
                {"id": 1, "name": "Zq Mastery"},
                {"id": 2, "name": "Zq Mastery Points"},
                {"id": 3, "name": "Zq Deeds"},
            ]}),
        ),
        "GET /api/v1/boards/1?per_page=10" | "GET /api/v1/boards/3?per_page=10" => (
            200,
            json!({"items": [{"position": 1, "rank": 1, "id": 5, "name": "Zq_One", "score": 1234567.0}]}),
        ),
        _ => (404, json!({"error": "not_found", "message": "x"})),
    });
    let bot = bot(&discord, &trove, json!({}));
    let says = |name: &str, value: Option<&str>| {
        let answered = typed(&discord, &bot, name, value);
        assert!(!answered.headers.contains_key("authorization"));
        let answered = answered.json();
        assert_eq!(answered["allowed_mentions"], json!({"parse": []}));
        answered["content"].as_str().unwrap().to_owned()
    };
    let shown = says("player", Some("Zq_One"));
    for part in [
        "**Zq\\_One**",
        "Mastery 250, Geode mastery 9",
        "Power rank 41,234",
        "Club: \\*\\*Zq\\*\\* \\@everyone \\<\\@1\\>",
        "- Knight level 30",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    assert_eq!(
        says("player", Some("../me")),
        "There is no player \\.\\.\\/me with a public profile."
    );
    assert!(trove.got("GET /api/v1/players/%2E%2E%2Fme").len() == 1);
    assert!(says("player", None).contains("/link"));
    let price = says("price", Some("zq ore"));
    assert!(price.contains("**Zq \\*Ore\\***: from 2.50 Flux each, 3 on average, 1,500 for sale"));
    assert!(price.contains("and 11 more"));
    assert_eq!(says("price", Some("none")), "Nobody sells none right now.");
    assert_eq!(says("event", None), "**Zq Fest** is on until <t:60:f>");
    // A whole name wins over a part of others.
    assert!(says("top", Some("zq mastery")).ends_with("1\\. Zq\\_One: 1,234,567"));
    assert!(says("top", Some("deeds")).starts_with("**Zq Deeds**"));
    assert!(says("top", None).starts_with("Which one? Zq Mastery, "));
}

#[test]
fn commands_say_when_the_server_does_not_answer_and_users_have_a_limit() {
    let discord = StandIn::start(nothing);
    let trove = StandIn::start(|asked| match asked.line.as_str() {
        "GET /api/v1/boards" => (404, json!({"error": "off", "message": "x"})),
        "GET /api/v1/events?days=7&per_page=20" => (500, json!("x")),
        _ => (429, json!({"error": "too_many_requests", "message": "x"})),
    });
    let bot = bot(&discord, &trove, json!({}));
    let says = |name: &str, value: Option<&str>| {
        let said = typed(&discord, &bot, name, value).json();
        said["content"].as_str().unwrap().to_owned()
    };
    assert!(says("top", None).contains("API off"));
    assert!(says("event", None).contains("does not answer"));
    assert!(says("player", Some("zq")).contains("Too many people"));
    for _ in 0..7 {
        says("unlink", None);
    }
    assert!(says("unlink", None).contains("many times"));
}

#[test]
fn only_the_servers_own_commands_are_answered() {
    let discord = StandIn::start(nothing);
    let trove = StandIn::start(nothing);
    let bot = bot(&discord, &trove, json!({}));
    let user = json!({"user": {"id": "77"}});
    for (guild, key) in [("21", "key"), ("20", "../../x")] {
        bot.commands.take(json!({
            "id": "40", "type": 2, "token": key, "guild_id": guild, "member": user, "data": {"name": "top"},
        }));
    }
    std::thread::sleep(Duration::from_millis(300));
    assert!(discord.got("").is_empty());
    bot.commands.take(json!({
        "id": "40", "type": 2, "token": "a.B-c_d=", "guild_id": "20", "member": user, "data": {"name": "top"},
    }));
    discord.wait_for("PATCH /webhooks/10/a.B-c_d=/messages/@original");
}

#[test]
fn roles_that_discord_refuses_are_not_asked_about_at_once() {
    let discord = StandIn::start(|asked| match asked.line.as_str() {
        line if line.contains("/roles/") => (403, json!({"code": 50013})),
        line if line.starts_with("GET /guilds") => (200, json!({"roles": []})),
        _ => (200, json!({})),
    });
    let trove = StandIn::start(signing_in());
    let roles = json!({"mastery": [{"level": 100, "role": "101"}]});
    let bot = bot(&discord, &trove, roles);
    link(&discord, &bot);
    bot.links.sync_due();
    assert_eq!(discord.got("PUT /guilds").len(), 1);
    assert_eq!(
        bot.state.read().links[&USER].refresh.as_deref(),
        Some("refresh1")
    );
}

#[test]
fn a_limit_of_discords_is_waited_for() {
    let times = Mutex::new(0);
    let discord = StandIn::start(move |_| {
        let mut times = times.lock().unwrap();
        *times += 1;
        match *times {
            1 => (429, json!({"retry_after": 0.4, "global": false})),
            _ => (200, json!({})),
        }
    });
    let trove = StandIn::start(nothing);
    let bot = bot(&discord, &trove, json!({}));
    let began = Instant::now();
    bot.discord.post("30".parse().unwrap(), "x").unwrap();
    assert!(began.elapsed() >= Duration::from_millis(400));
    let sent = discord.got("POST /channels/30/messages");
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].headers["authorization"], "Bot zq.token");
}

fn event(id: i64, kind: &str, details: Value) -> Value {
    json!({"id": id, "kind": kind, "at": "x", "player": {"id": 5, "name": "Zq_One"}, "details": details})
}

#[test]
fn alerts_tell_the_kinds_chosen_once_and_from_where_they_stood() {
    let discord = StandIn::start(nothing);
    let trove = StandIn::start(|asked| match asked.line.as_str() {
        "GET /api/v1/app/events" => (200, json!({"events": [], "next": 7, "newest": 7})),
        "GET /api/v1/app/events?after=7" => (
            200,
            json!({"events": [
                event(8, "player_report", json!({"report": 3})),
                event(9, "sign_up", json!({})),
                event(10, "rare_drop", json!({"item": "zq/x", "item_name": "Zq *Sword*"})),
            ], "next": 11, "newest": 11}),
        ),
        "GET /api/v1/app/events?after=11" => (200, json!({"events": [], "next": 11, "newest": 11})),
        _ => (400, json!({"error": "bad_request", "message": "x"})),
    });
    let bot = bot(&discord, &trove, json!({}));
    let mut alerts = bot.alerts();
    alerts.turn();
    assert_eq!(bot.state.read().cursor, Some(7));
    assert!(discord.got("").is_empty(), "what was before is not told");

    // What Discord does not take is told later, and once.
    discord.answer_with(|_| (500, json!({})));
    alerts.turn();
    assert_eq!(bot.state.read().cursor, Some(7));
    discord.answer_with(nothing);
    alerts.turn();
    alerts.turn();
    let told = discord.got("POST /channels/30/messages");
    assert_eq!(told.len(), 2);
    let told = told[1].json();
    let text = "**Zq\\_One** (account 5) was reported (report 3).\n**Zq\\_One** (account 5) got Zq \\*Sword\\*.";
    assert_eq!(told["content"], text);
    assert_eq!(told["allowed_mentions"], json!({"parse": []}));
    assert_eq!(bot.state.read().cursor, Some(11));
    let basic = &trove.got("GET /api/v1/app/events")[0].headers["authorization"];
    assert!(basic.starts_with("Basic "));

    // Another database: its events start again.
    trove.answer_with(|_| (200, json!({"events": [], "next": 11, "newest": 2})));
    alerts.turn();
    assert_eq!(bot.state.read().cursor, Some(2));

    trove.answer_with(|_| (502, json!("x")));
    for _ in 0..5 {
        alerts.turn();
    }
    trove.answer_with(|_| (200, json!({"events": [], "next": 2, "newest": 2})));
    alerts.turn();
    alerts.turn();
    let told: Vec<Value> = (discord.got("POST").iter().skip(2))
        .map(|asked| asked.json()["content"].clone())
        .collect();
    assert_eq!(
        told,
        ["The server does not answer.", "The server answers again."]
    );
}

/// trvd's side of the device sign-in: the player answers at the second question.
fn signing_in() -> impl Fn(&Asked) -> (u16, Value) + Send + Sync {
    let polls = Mutex::new(0);
    move |asked| match asked.line.as_str() {
        "POST /oauth/device_authorization" => (
            200,
            json!({
                "device_code": "zqdevice", "user_code": "BCDF-GHJK", "expires_in": 600, "interval": 0,
                "verification_uri": "https://trv.example.org/oauth/device",
            }),
        ),
        "POST /oauth/token" if asked.body.contains("device_code=zqdevice") => {
            let mut polls = polls.lock().unwrap();
            *polls += 1;
            if *polls < 2 {
                return (400, json!({"error": "authorization_pending"}));
            }
            (
                200,
                json!({"access_token": "access1", "refresh_token": "refresh1"}),
            )
        }
        "POST /oauth/token" if asked.body.contains("refresh_token=refresh1") => (
            200,
            json!({"access_token": "access2", "refresh_token": "refresh2"}),
        ),
        "POST /oauth/token" => (400, json!({"error": "invalid_grant"})),
        "GET /api/v1/me" => (200, player()),
        "GET /api/v1/me/clubs" => (200, json!({"clubs": [{"id": 12, "name": "Zq"}]})),
        _ => (200, json!({})),
    }
}

/// Types /link and waits until it is done; returns the two answers.
fn link(discord: &StandIn, bot: &Bot) -> Vec<String> {
    let first = typed(discord, bot, "link", None);
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let said = discord.got(&first.line);
        if said.len() > 1 {
            return said
                .iter()
                .map(|asked| asked.json()["content"].as_str().unwrap().to_owned())
                .collect();
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_link_without_roles_keeps_no_sign_in() {
    let discord = StandIn::start(nothing);
    let trove = StandIn::start(signing_in());
    let bot = bot(&discord, &trove, json!({}));
    let said = link(&discord, &bot);
    assert!(
        said.iter()
            .any(|said| said == "You are linked to Zq\\_One."),
        "{said:?}"
    );
    assert!(
        said.iter().any(|said| said.contains("**BCDF-GHJK**")),
        "{said:?}"
    );
    let held = &discord.got("POST /interactions/40/")[0].json();
    assert_eq!(held["data"]["flags"], 64, "for its user alone");
    let kept = Link {
        account: 5,
        refresh: None,
    };
    assert_eq!(bot.state.read().links[&USER], kept);
    assert_eq!(trove.got("POST /oauth/revoke")[0].body, "token=refresh1");
    assert!(discord.got("GET /guilds").is_empty());

    typed(&discord, &bot, "player", None);
    assert_eq!(trove.got("GET /api/v1/players/by-id/5").len(), 1);
    typed(&discord, &bot, "unlink", None);
    assert!(bot.state.read().links.is_empty());
}

#[test]
fn roles_follow_the_player_and_end_with_the_sign_in() {
    let member = |roles: Value| {
        move |asked: &Asked| match asked.line.as_str() {
            "GET /guilds/20/members/77" => (200, json!({"roles": roles})),
            line if line.contains("/roles/") => (204, Value::Null),
            _ => (200, json!({})),
        }
    };
    let discord = StandIn::start(member(json!(["1", "101"])));
    let trove = StandIn::start(signing_in());
    let roles = json!({
        "mastery": [{"level": 100, "role": "101"}, {"level": 200, "role": "102"}, {"level": 300, "role": "103"}],
        "clubs": [{"club": 12, "role": "112"}, {"club": 13, "role": "113"}],
    });
    let bot = bot(&discord, &trove, roles);
    link(&discord, &bot);
    let changes = || {
        let mut lines: Vec<String> = ["PUT /guilds", "DELETE /guilds"]
            .iter()
            .flat_map(|line| discord.got(line))
            .map(|asked| asked.line.replace("/guilds/20/members/77/roles/", ""))
            .collect();
        lines.sort();
        discord.asked.lock().unwrap().clear();
        lines
    };
    assert_eq!(changes(), ["DELETE 101", "PUT 102", "PUT 112"]);
    assert_eq!(
        bot.state.read().links[&USER].refresh.as_deref(),
        Some("refresh1")
    );

    // Looked at a moment ago: not again. A bot that starts looks at once.
    bot.links.sync_due();
    assert!(changes().is_empty());
    let again = Links::new(
        Arc::clone(&bot.discord),
        Arc::clone(&bot.trove),
        Arc::clone(&bot.state),
        bot.config.roles.clone(),
    );
    discord.answer_with(member(json!(["1", "102", "112"])));
    again.sync_due();
    assert!(changes().is_empty(), "it has what it earned");
    assert_eq!(
        bot.state.read().links[&USER].refresh.as_deref(),
        Some("refresh2")
    );

    // The next renewal is refused: the player withdrew the bot. Discord takes the roles back at the second try.
    let last = Links::new(
        Arc::clone(&bot.discord),
        Arc::clone(&bot.trove),
        Arc::clone(&bot.state),
        bot.config.roles.clone(),
    );
    discord.answer_with(|_| (500, json!({})));
    last.sync_due();
    assert!(bot.state.read().links.is_empty());
    assert!(bot.state.read().owing.contains(&USER));
    changes();
    discord.answer_with(member(json!(["1", "102", "112"])));
    last.sync_due();
    assert_eq!(changes(), ["DELETE 102", "DELETE 112"]);
    assert!(bot.state.read().owing.is_empty());
}

fn told(socket: &mut WebSocket<TcpStream>) -> Value {
    loop {
        if let Message::Text(text) = socket.read().unwrap() {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

fn tell(socket: &mut WebSocket<TcpStream>, message: &Value) {
    socket.send(Message::text(message.to_string())).unwrap();
}

#[test]
fn the_gateway_beats_resumes_and_stops_at_a_refused_token() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("ws://{}", listener.local_addr().unwrap());
    let place = address.clone();
    let discord = StandIn::start(move |asked| match asked.line.as_str() {
        "GET /gateway/bot" => (
            200,
            json!({"url": place, "session_start_limit": {"remaining": 1, "reset_after": 0}}),
        ),
        _ => (200, json!({})),
    });
    let trove = StandIn::start(|_| (200, json!({"boards": []})));
    let bot = bot(&discord, &trove, json!({}));
    let server = std::thread::spawn(move || {
        let hello = json!({"op": 10, "d": {"heartbeat_interval": 400}});
        let (stream, _) = listener.accept().unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        tell(&mut socket, &hello);
        let identify = told(&mut socket);
        assert_eq!(
            (&identify["op"], &identify["d"]["intents"]),
            (&json!(2), &json!(0))
        );
        assert_eq!(identify["d"]["token"], "zq.token");
        let ready = json!({"session_id": "zqsession", "resume_gateway_url": address});
        tell(
            &mut socket,
            &json!({"op": 0, "s": 1, "t": "READY", "d": ready}),
        );
        let interaction = json!({
            "id": "40", "type": 2, "token": "zqkey", "guild_id": "20",
            "member": {"user": {"id": "77"}}, "data": {"name": "top"},
        });
        tell(
            &mut socket,
            &json!({"op": 0, "s": 2, "t": "INTERACTION_CREATE", "d": interaction}),
        );
        let mut beats = 0;
        while beats < 3 {
            let beat = told(&mut socket);
            assert_eq!(beat["op"], 1);
            tell(&mut socket, &json!({"op": 11}));
            beats += usize::from(beat["d"] == 2);
        }
        tell(&mut socket, &json!({"op": 7}));

        let (stream, _) = listener.accept().unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        tell(&mut socket, &hello);
        let resume = told(&mut socket);
        assert_eq!(resume["op"], 6);
        assert_eq!(
            (&resume["d"]["session_id"], &resume["d"]["seq"]),
            (&json!("zqsession"), &json!(2))
        );
        let refused = CloseFrame {
            code: 4004.into(),
            reason: "".into(),
        };
        socket.close(Some(refused)).unwrap();
        while socket.read().is_ok() {}
    });
    assert!(matches!(
        gateway::run(&bot.discord, &bot.commands),
        Fatal::Token
    ));
    server.join().unwrap();
    let answered = discord
        .wait_for("PATCH /webhooks/10/zqkey/messages/@original")
        .json();
    assert_eq!(answered["content"], "There are no leaderboards.");
}

#[test]
fn the_commands_are_set_for_the_one_server() {
    let discord = StandIn::start(nothing);
    let trove = StandIn::start(nothing);
    let bot = bot(&discord, &trove, json!({}));
    let commands = libretrv_discord::commands::described(
        &libretrv_discord::commands::NAMES.map(str::to_owned),
    );
    bot.discord.set_commands(&commands).unwrap();
    let set = &discord.got("PUT /applications/10/guilds/20/commands")[0];
    for command in set.json().as_array().unwrap() {
        let about = command["description"].as_str().unwrap();
        assert!(about.len() <= 100, "{about}");
    }
}
