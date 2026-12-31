//! The bot against stand-ins of Discord and of trvd's API on 127.0.0.1.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use libretrv_discord::alerts::Alerts;
use libretrv_discord::arrivals::{Arrivals, departures};
use libretrv_discord::commands::Commands;
use libretrv_discord::config::Config;
use libretrv_discord::discord::Discord;
use libretrv_discord::gateway::{self, Fatal};
use libretrv_discord::guard::Guard;
use libretrv_discord::links::Links;
use libretrv_discord::members::Members;
use libretrv_discord::moderation::{self, Moderation};
use libretrv_discord::posts::Posts;
use libretrv_discord::publish::Publish;
use libretrv_discord::reporters::Reporters;
use libretrv_discord::state::{Link, State};
use libretrv_discord::tickets::Tickets;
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
        body: String::from_utf8_lossy(&body).into_owned(),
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
            "protected": ["99"],
            "pictures": discord.address,
        },
        "trove": {"address": trove.address, "app": "zqbot", "secret_file": file("secret")},
        "state": file("state.json"),
        "alerts": {"channel": "30", "kinds": ["player_report", "server_down", "rare_drop"]},
        "roles": roles,
    });
    let config = Config::parse(&config.to_string()).unwrap();
    let state = Arc::new(State::open(&config.state).unwrap());
    let discord = Arc::new(Discord::new(&config.discord).unwrap());
    let trove = Arc::new(Trove::new(config.trove.as_ref()).unwrap());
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

/// What a person reads in an answer: its sentence, or a card's title, text and footer.
fn reads(answer: &Value) -> String {
    let card = &answer["embeds"][0];
    if card.is_null() {
        return answer["content"].as_str().unwrap().to_owned();
    }
    let part = |part: &Value| part.as_str().unwrap_or_default().to_owned();
    let (title, text) = (part(&card["title"]), part(&card["description"]));
    format!("{title}\n{text}\n{}", part(&card["footer"]["text"]))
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
        "GET /api/v1/market?per_page=10&page=1&name=zq%20ore" => (
            200,
            json!({"total": 12, "items": [{
                "item": "zq/ore", "name": "Zq *Ore*", "currency": "flux", "currency_name": "Flux",
                "listings": 2, "count": 1500, "lowest_each": 2.5, "average_each": 3.0,
            }]}),
        ),
        "GET /api/v1/market?per_page=10&page=1&name=none" => {
            (200, json!({"total": 0, "items": []}))
        }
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
        "GET /api/v1/boards/1?per_page=10&page=1" => (
            200,
            json!({"board": {"name": "Zq Mastery"}, "total": 1, "items": [{"position": 1, "rank": 1, "id": 5, "name": "Zq_One", "score": 1234567.0}]}),
        ),
        "GET /api/v1/boards/3?per_page=10&page=1" => (
            200,
            json!({
                "board": {"name": "Zq Deeds", "lowest_first": true}, "total": 11,
                "period_ends_at": "1970-01-01T00:01:00Z",
                "items": [{"position": 1, "rank": 1, "id": 5, "name": "Zq_One", "score": 83.4}],
            }),
        ),
        _ => (404, json!({"error": "not_found", "message": "x"})),
    });
    let bot = bot(&discord, &trove, json!({}));
    let says = |name: &str, value: Option<&str>| {
        let answered = typed(&discord, &bot, name, value);
        assert!(!answered.headers.contains_key("authorization"));
        let answered = answered.json();
        assert_eq!(answered["allowed_mentions"], json!({"parse": []}));
        reads(&answered)
    };
    let shown = says("player", Some("Zq_One"));
    for part in [
        "Zq\\_One\n",
        "Mastery **250**, Geode mastery **9**",
        "Power rank **41,234**",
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
    assert!(price.contains("Page 1 of 2"));
    assert_eq!(says("price", Some("none")), "Nobody sells none right now.");
    assert_eq!(
        says("event", None),
        "Events\n## On now\n**Zq Fest**\nuntil <t:60:f>\n"
    );
    // A whole name wins over a part of others.
    assert!(says("top", Some("zq mastery")).contains("1\\. **Zq\\_One**: 1,234,567"));
    let deeds = says("top", Some("deeds"));
    assert!(deeds.starts_with("Zq Deeds\n1\\. **Zq\\_One**: 1:23\nStarts again <t:60:f>"));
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
        gateway::run(&bot.discord, &bot.commands, gateway::Watch::default()),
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

/// A Discord id made `seconds` after a moment of the test.
fn id_at(seconds: u64) -> String {
    ((400_000_000_000 + seconds * 1000) << 22).to_string()
}

/// The server as Discord tells of it: 1 is its owner, role 60 is of moderators and role 61 of nobody's.
fn server(asked: &Asked) -> (u16, Value) {
    if asked.line == "GET /guilds/20" {
        return (
            200,
            json!({"id": "20", "name": "Zq *Server*", "owner_id": "1", "roles": [
                {"id": "20", "position": 0, "permissions": "8"},
                {"id": "60", "position": 5, "permissions": (1_u64 << 40).to_string()},
                {"id": "61", "position": 2, "permissions": "0"},
            ]}),
        );
    }
    (200, json!({"id": "90"}))
}

fn guard(bot: &Bot, config: Value) -> Arc<Guard> {
    let config = serde_json::from_value(config).unwrap();
    Guard::start(Arc::clone(&bot.discord), Arc::clone(&bot.state), config)
}

fn wrote(user: &str, channel: &str, seconds: u64, roles: &Value) -> Value {
    json!({
        "id": id_at(seconds), "type": 0, "guild_id": "20", "channel_id": channel,
        "author": {"id": user, "username": "zq_spam"}, "member": {"roles": roles},
    })
}

/// The first message that the staff got with `part` in it.
fn staff_reads(discord: &StandIn, part: &str) -> String {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        for posted in discord.got("POST /channels/50/messages") {
            let text = posted.json()["content"].as_str().unwrap().to_owned();
            if text.contains(part) {
                return text;
            }
        }
        assert!(Instant::now() < until, "the staff read no {part}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn who_writes_in_the_trap_is_silenced_and_its_messages_go() {
    let discord = StandIn::start(server);
    let trove = StandIn::start(nothing);
    let bot = bot(&discord, &trove, json!({}));
    let guard = guard(
        &bot,
        json!({"channel": "50", "spare": ["61"], "honeypot": {"channel": "51"}}),
    );
    assert_eq!(guard.intents(), 1 << 9);
    let see = |message: &Value| guard.see("MESSAGE_CREATE", message);

    // One of the staff, one with a spared role, a bot, a notice of Discord's and another server.
    see(&wrote("70", "51", 0, &json!(["60"])));
    see(&wrote("71", "51", 0, &json!(["61"])));
    let mut of_bot = wrote("72", "51", 0, &json!([]));
    of_bot["author"]["bot"] = json!(true);
    see(&of_bot);
    let mut notice = wrote("73", "51", 0, &json!([]));
    notice["type"] = json!(7);
    see(&notice);
    let mut elsewhere = wrote("74", "51", 0, &json!([]));
    elsewhere["guild_id"] = json!("21");
    see(&elsewhere);
    assert!(staff_reads(&discord, "(70)").contains("left alone"));
    assert!(staff_reads(&discord, "(71)").contains("left alone"));

    see(&wrote("77", "52", 10, &json!([])));
    see(&wrote("77", "51", 11, &json!([])));
    see(&wrote("77", "53", 12, &json!([])));
    assert!(staff_reads(&discord, "(77)").contains("was timed out until"));
    discord.wait_for(&format!("DELETE /channels/53/messages/{}", id_at(12)));
    for (channel, at) in [("52", 10), ("51", 11)] {
        let line = format!("DELETE /channels/{channel}/messages/{}", id_at(at));
        assert_eq!(discord.got(&line).len(), 1, "{line}");
    }
    let silenced = discord.got("PATCH /guilds/20/members/");
    assert_eq!(silenced.len(), 1);
    assert_eq!(silenced[0].line, "PATCH /guilds/20/members/77");
    assert!(silenced[0].headers.contains_key("x-audit-log-reason"));
    assert_eq!(bot.state.read().cases[&77].len(), 1);
}

#[test]
fn a_kick_out_of_the_trap_is_a_ban_that_ends() {
    let discord = StandIn::start(server);
    let trove = StandIn::start(nothing);
    let bot = bot(&discord, &trove, json!({}));
    let guard = guard(
        &bot,
        json!({"channel": "50", "honeypot": {"channel": "51", "punish": "kick", "delete_hours": 2}}),
    );
    guard.see("MESSAGE_CREATE", &wrote("77", "51", 0, &json!([])));
    assert!(staff_reads(&discord, "(77)").contains("was removed from the server"));
    let ban = &discord.got("PUT /guilds/20/bans/77")[0];
    assert_eq!(ban.json(), json!({"delete_message_seconds": 7200}));
    assert_eq!(discord.got("DELETE /guilds/20/bans/77").len(), 1);

    discord.answer_with(|asked| match asked.line.as_str() {
        "PUT /guilds/20/bans/78" => (403, json!({"code": 50013})),
        _ => server(asked),
    });
    guard.see("MESSAGE_CREATE", &wrote("78", "51", 0, &json!([])));
    assert!(staff_reads(&discord, "(78)").contains("could **not** be"));
}

#[test]
fn writing_in_many_channels_at_once_is_spam_and_talking_is_not() {
    let discord = StandIn::start(server);
    let trove = StandIn::start(nothing);
    let bot = bot(&discord, &trove, json!({}));
    let guard = guard(
        &bot,
        json!({"channel": "50", "spam": {"channels": 3, "seconds": 10, "timeout_minutes": 5}}),
    );
    let see = |user: &str, channel: &str, at: u64| {
        guard.see("MESSAGE_CREATE", &wrote(user, channel, at, &json!([])));
    };
    for at in 0..20 {
        see("70", "52", at);
    }
    for (channel, at) in [("52", 0), ("53", 9), ("54", 18), ("55", 27)] {
        see("71", channel, at);
    }
    for channel in ["52", "53", "54"] {
        see("77", channel, 30);
    }
    staff_reads(&discord, "(77)");
    let silenced = discord.got("PATCH /guilds/20/members/");
    assert_eq!(silenced.len(), 1, "{silenced:?}");
    assert_eq!(discord.got("DELETE /channels/").len(), 3);
}

fn joins(user: u64, second: u64) -> Value {
    json!({
        "guild_id": "20", "joined_at": format!("2026-01-01T00:00:{second:02}.250000+00:00"),
        "user": {"id": user.to_string(), "username": "zq_new"},
    })
}

#[test]
fn who_arrives_is_told_with_a_picture_and_bots_are_not() {
    let discord = StandIn::start(|asked| {
        if asked.line == "GET /guilds/20?with_counts=true" {
            return (
                200,
                json!({"id": "20", "name": "Zq *Server*", "approximate_member_count": 19}),
            );
        }
        if asked.line == "GET /users/78" {
            return (200, json!({"id": "78", "username": "zq_shown"}));
        }
        server(asked)
    });
    let trove = StandIn::start(nothing);
    let bot = bot(&discord, &trove, json!({}));
    let arrivals = || {
        let config = json!({"channel": "55", "text": "{user} came to {server}."});
        let config = serde_json::from_value(config).unwrap();
        Arrivals::new(Arc::clone(&bot.discord), config).unwrap()
    };
    let door = arrivals().open();
    let mut robot = joins(76, 0);
    robot["user"]["bot"] = json!(true);
    door.see("GUILD_MEMBER_ADD", &robot);
    let mut elsewhere = joins(75, 0);
    elsewhere["guild_id"] = json!("21");
    door.see("GUILD_MEMBER_ADD", &elsewhere);
    let mut new = joins(USER, 1);
    new["user"]["avatar"] = json!("a_zq");
    door.see("GUILD_MEMBER_ADD", &new);
    let told = discord.wait_for("POST /channels/55/messages");
    assert!(told.headers["content-type"].starts_with("multipart/form-data; boundary="));
    assert!(
        told.body.contains(r"<@77> came to Zq \\*Server\\*."),
        "{}",
        told.body
    );
    assert!(told.body.contains(r#""allowed_mentions":{"parse":[]}"#));
    assert!(told.body.contains("PNG\r\n"));
    assert_eq!(discord.got("GET /avatars/77/a_zq.png?size=256").len(), 1);

    arrivals().show("78".parse().unwrap()).unwrap();
    assert_eq!(discord.got("GET /embed/avatars/0.png").len(), 1);
    assert_eq!(discord.got("POST /channels/55/messages").len(), 2);
}

#[test]
fn the_staff_is_told_who_left() {
    let discord = StandIn::start(server);
    let trove = StandIn::start(nothing);
    let bot = bot(&discord, &trove, json!({}));
    let config = serde_json::from_value(json!({"channel": "50"})).unwrap();
    let door = departures(Arc::clone(&bot.discord), &config);
    let mut gone = joins(USER, 0);
    door.see("GUILD_MEMBER_ADD", &gone);
    door.see("GUILD_MEMBER_REMOVE", &gone);
    gone["user"]["global_name"] = json!("Zq *New*");
    door.see("GUILD_MEMBER_REMOVE", &gone);
    let said = staff_reads(&discord, "Zq");
    assert_eq!(
        said,
        r"**Zq \*New\*** (77), zq\_new, is no longer in the server."
    );
    assert_eq!(
        staff_reads(&discord, "(77) is"),
        r"**zq\_new** (77) is no longer in the server."
    );
    assert_eq!(discord.got("POST /channels/50/messages").len(), 2);
}

#[test]
fn nothing_is_done_to_who_is_protected() {
    let discord = StandIn::start(|asked| {
        if asked.line == "GET /channels/52/messages?limit=100" {
            let made = std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() - 1_420_070_401_000;
            let id = (made << 22).to_string();
            return (200, json!([{"id": id, "author": {"id": "99"}}]));
        }
        server(asked)
    });
    let trove = StandIn::start(nothing);
    let mut bot = bot(&discord, &trove, json!({}));
    let guard = guard(
        &bot,
        json!({"channel": "50", "honeypot": {"channel": "40", "punish": "ban"},
            "raid": {"joins": 3, "seconds": 10}}),
    );
    let names = ["warn", "timeout", "kick", "ban", "purge", "raid"];
    moderated(&mut bot, Some(&guard), &names);
    guard.see("MESSAGE_CREATE", &wrote("99", "40", 0, &json!([])));
    staff_reads(&discord, "left alone, as one who is protected");
    for (user, second) in [(99, 1), (98, 2), (97, 3)] {
        guard.see("GUILD_MEMBER_ADD", &joins(user, second));
    }
    staff_reads(&discord, "2 of them are timed out");
    let everything = u64::MAX >> 1;
    let at = json!([
        {"name": "user", "value": "99"},
        {"name": "length", "value": 5},
        {"name": "reason", "value": "zq"},
    ]);
    for name in ["warn", "timeout", "kick", "ban"] {
        let said = staff_types(&discord, &bot, name, everything, &at);
        assert_eq!(
            said, "The bot's configuration protects that user.",
            "{name}"
        );
    }
    let all = json!([{"name": "count", "value": 100}]);
    let said = staff_types(&discord, &bot, "purge", everything, &all);
    assert!(said.contains("nothing to remove"), "{said}");
    let ban = json!([{"name": "do", "value": "ban"}]);
    staff_types(&discord, &bot, "raid", everything, &ban);
    let banned = discord.got("POST /guilds/20/bulk-ban")[0].json();
    assert_eq!(banned["user_ids"], json!(["98", "97"]));
    for line in [
        "PATCH /guilds/20/members/99",
        "DELETE /",
        "PUT /guilds/20/bans",
    ] {
        assert!(discord.got(line).is_empty(), "{line}");
    }
}

#[test]
fn a_raid_stops_new_members_until_the_staff_ends_it() {
    let discord = StandIn::start(server);
    let trove = StandIn::start(nothing);
    let mut bot = bot(&discord, &trove, json!({}));
    let guard = guard(
        &bot,
        json!({"channel": "50", "raid": {"joins": 3, "seconds": 10}, "young": {"days": 7}}),
    );
    assert_eq!(guard.intents(), 1 << 1);
    moderated(&mut bot, Some(&guard), &["raid"]);
    let see = |user: u64, second: u64| guard.see("GUILD_MEMBER_ADD", &joins(user, second));
    // One who comes and goes, and others far apart.
    for second in 0..5 {
        see(70, second);
    }
    see(71, 9);
    see(72, 20);
    assert!(discord.got("PUT /guilds/20/incident-actions").is_empty());
    let mut young = joins(0, 21);
    let made = 1_767_139_200_000_u64 - 1_420_070_400_000;
    young["user"]["id"] = json!((made << 22).to_string());
    guard.see("GUILD_MEMBER_ADD", &young);
    staff_reads(&discord, "new Discord account");

    see(80, 40);
    see(81, 41);
    see(82, 42);
    see(83, 43);
    staff_reads(&discord, "(83) joined during the raid");
    assert!(staff_reads(&discord, "Raid").contains("3 accounts joined at once. Nobody can join"));
    let paused = &discord.got("PUT /guilds/20/incident-actions")[0].json();
    assert!(paused["invites_disabled_until"].is_string());
    let held = |asked: Asked| {
        (
            asked.line.clone(),
            asked.json()["communication_disabled_until"].is_null(),
        )
    };
    let silenced = || -> Vec<(String, bool)> {
        let asked = discord.got("PATCH /guilds/20/members/");
        asked.into_iter().map(held).collect()
    };
    assert_eq!(silenced().len(), 4);
    assert!(silenced().iter().all(|(_, freed)| !freed));

    // Banning takes more than ending it.
    let may = 1_u64 << 5;
    let ban = json!([{"name": "do", "value": "ban"}]);
    assert_eq!(
        staff_types(&discord, &bot, "raid", may, &ban),
        "You may not ban."
    );
    let end = json!([{"name": "do", "value": "end"}]);
    let said = staff_types(&discord, &bot, "raid", may, &end);
    assert!(said.contains("4 held members are released"), "{said}");
    let paused = discord.got("PUT /guilds/20/incident-actions");
    assert!(paused[1].json()["invites_disabled_until"].is_null());
    assert_eq!(silenced().iter().filter(|(_, freed)| *freed).count(), 4);
}

fn moderated(bot: &mut Bot, guard: Option<&Arc<Guard>>, commands: &[&str]) {
    let config = json!({"channel": "50", "commands": commands, "tell_user": true});
    let moderation = Moderation::new(
        Arc::clone(&bot.discord),
        Arc::clone(&bot.state),
        guard.cloned(),
        serde_json::from_value(config).unwrap(),
    );
    let commands = Commands::new(
        Arc::clone(&bot.discord),
        Arc::clone(&bot.trove),
        Arc::clone(&bot.links),
    );
    bot.commands = Arc::new(commands.with_moderation(Some(moderation)));
}

/// Types a command as a moderator who may do `may`, about user 88 when an option names it; returns the answer.
fn staff_types(discord: &StandIn, bot: &Bot, name: &str, may: u64, options: &Value) -> String {
    let key = format!("key{}", discord.asked.lock().unwrap().len());
    bot.commands.take(json!({
        "id": "40", "type": 2, "token": key, "guild_id": "20", "channel_id": "52",
        "member": {
            "user": {"id": "70", "username": "zq_mod"}, "roles": ["60"], "permissions": may.to_string(),
        },
        "data": {"name": name, "options": options, "resolved": {
            "users": {
                "88": {"id": "88", "username": "zq_user"}, "89": {"id": "89", "username": "zq_peer"},
                "87": {"id": "87", "username": "zq_gone"}, "1": {"id": "1", "username": "zq_owner"},
                "99": {"id": "99", "username": "zq_kept"},
            },
            "members": {"88": {"roles": ["61"]}, "89": {"roles": ["60"]}, "1": {"roles": []},
                "99": {"roles": []}},
        }},
    }));
    let answer = discord.wait_for(&format!("PATCH /webhooks/10/{key}/messages/@original"));
    answer.json()["content"].as_str().unwrap().to_owned()
}

#[test]
fn the_staffs_commands_give_nobody_more_than_discord_does() {
    let discord = StandIn::start(server);
    let trove = StandIn::start(nothing);
    let mut bot = bot(&discord, &trove, json!({}));
    moderated(&mut bot, None, &["warn", "timeout", "history", "ban"]);
    let bot = bot;
    let says =
        |name: &str, may: u64, options: Value| staff_types(&discord, &bot, name, may, &options);
    let time_out = 1_u64 << 40;
    let about = |user: &str| json!([{"name": "user", "value": user}, {"name": "reason", "value": "zq *why*"}]);

    assert_eq!(says("warn", 1 << 13, about("88")), "You may not do that.");
    assert_eq!(says("ban", time_out, about("88")), "You may not do that.");
    assert_eq!(says("purge", u64::MAX, json!([])), "This command is gone.");
    for user in ["89", "1"] {
        assert!(says("warn", time_out, about(user)).contains("above theirs"));
    }
    assert_eq!(says("warn", time_out, about("70")), "That is you.");
    assert!(says("warn", time_out, about("87")).contains("not in the server"));
    assert!(bot.state.read().cases.is_empty());
    assert!(discord.got("POST /channels/").is_empty());

    assert_eq!(
        says("warn", time_out, about("88")),
        "**zq\\_user** (88) was warned."
    );
    let told = discord.got("POST /channels/90/messages")[0].json();
    assert_eq!(
        told["content"],
        "You were warned in **Zq \\*Server\\***: zq \\*why\\*"
    );
    assert!(staff_reads(&discord, "warned by").contains("(70): zq \\*why\\*"));

    let mut options = about("88");
    options
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "length", "value": 60}));
    assert!(says("timeout", time_out, options).contains("timed out until"));
    let asked = &discord.got("PATCH /guilds/20/members/88")[0];
    assert!(asked.json()["communication_disabled_until"].is_string());
    assert!(asked.headers["x-audit-log-reason"].starts_with("zq_mod%20%2870%29"));
    let history = says("history", time_out, about("88"));
    assert_eq!(history.lines().count(), 3, "{history}");

    // One who left can be banned.
    assert!(says("ban", 1 << 2, about("87")).contains("was banned"));
    assert_eq!(discord.got("PUT /guilds/20/bans/87").len(), 1);
    discord.answer_with(|asked| {
        let ban = asked.line.starts_with("PUT /guilds/20/bans");
        if ban {
            (403, json!({"code": 50013}))
        } else {
            server(asked)
        }
    });
    assert!(says("ban", 1 << 2, about("88")).contains("lacks the permission"));
}

#[test]
fn a_channel_is_closed_opened_as_it_was_and_cleaned() {
    let rule = Arc::new(Mutex::new((1_u64 << 11 | 1 << 10, 1_u64 << 6)));
    let kept = Arc::clone(&rule);
    let discord = StandIn::start(move |asked| {
        let mut rule = kept.lock().unwrap();
        match asked.line.as_str() {
            "GET /channels/52" => (
                200,
                json!({"permission_overwrites": [
                    {"id": "60", "allow": "1", "deny": "0"},
                    {"id": "20", "allow": rule.0.to_string(), "deny": rule.1.to_string()},
                ]}),
            ),
            "PUT /channels/52/permissions/20" => {
                let bits = |name: &str| asked.json()[name].as_str().unwrap().parse().unwrap();
                *rule = (bits("allow"), bits("deny"));
                (204, json!({}))
            }
            "GET /channels/52/messages?limit=100" => {
                let made = std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() - 1_420_070_400_000;
                let id = |ago: u128| ((made - ago) << 22).to_string();
                (
                    200,
                    json!([
                        {"id": id(1000), "author": {"id": "88"}},
                        {"id": id(2000), "author": {"id": "89"}},
                        {"id": id(3000), "author": {"id": "88"}, "pinned": true},
                        {"id": id(4000), "author": {"id": "88"}},
                        {"id": id(15 * 86_400_000), "author": {"id": "88"}},
                    ]),
                )
            }
            _ => server(asked),
        }
    });
    let trove = StandIn::start(nothing);
    let mut bot = bot(&discord, &trove, json!({}));
    moderated(&mut bot, None, &["lock", "unlock", "purge", "slowmode"]);
    let bot = bot;
    let says = |name: &str, options: Value| staff_types(&discord, &bot, name, 1 << 3, &options);
    let before = *rule.lock().unwrap();
    assert!(says("unlock", json!([])).contains("did not close"));
    assert!(says("lock", json!([])).contains("is closed"));
    let closed = *rule.lock().unwrap();
    assert_eq!(closed, (1 << 10, 1 << 6 | 1 << 11 | 1 << 38));
    assert!(says("lock", json!([])).contains("already"));
    assert!(says("unlock", json!([])).contains("open again"));
    assert_eq!(*rule.lock().unwrap(), before);

    let of = json!([{"name": "count", "value": 100}, {"name": "user", "value": "88"}]);
    assert_eq!(says("purge", of), "2 messages are removed.");
    let removed = &discord.got("POST /channels/52/messages/bulk-delete")[0];
    assert_eq!(removed.json()["messages"].as_array().unwrap().len(), 2);
    says("slowmode", json!([{"name": "seconds", "value": 30}]));
    let slow = &discord.got("PATCH /channels/52")[0];
    assert_eq!(slow.json(), json!({"rate_limit_per_user": 30}));
}

#[test]
fn each_command_of_the_staff_asks_discord_for_its_permission() {
    let all = moderation::described(&moderation::NAMES.map(str::to_owned));
    assert_eq!(all.len(), moderation::NAMES.len());
    for command in &all {
        let needs = command["default_member_permissions"].as_str().unwrap();
        assert!(needs.parse::<u64>().unwrap().is_power_of_two());
        assert!(command["description"].as_str().unwrap().len() <= 100);
        for option in command["options"].as_array().unwrap() {
            assert!(option["description"].as_str().unwrap().len() <= 100);
        }
    }
    assert!(moderation::described(&[]).is_empty());
}

/// Sends an interaction of the kind `kind`; returns what the bot called back with.
fn acts(discord: &StandIn, bot: &Bot, kind: u64, data: &Value) -> (String, Value) {
    let key = format!("key{}", discord.asked.lock().unwrap().len());
    bot.commands.take(json!({
        "id": "40", "type": kind, "token": key, "guild_id": "20",
        "member": {"user": {"id": USER.to_string()}}, "data": data,
    }));
    let called = discord.wait_for(&format!("POST /interactions/40/{key}/callback"));
    (key, called.json())
}

#[test]
fn a_button_turns_the_page_and_a_made_up_one_does_nothing() {
    let discord = StandIn::start(nothing);
    let trove = StandIn::start(|asked| {
        let board = json!({"id": 3, "name": "Zq Deeds"});
        match asked.line.as_str() {
            "GET /api/v1/boards/3?per_page=10&page=2" => (
                200,
                json!({"board": board, "total": 21, "items": [
                    {"position": 11, "name": "Zq_Two", "score": 5.0},
                ]}),
            ),
            "GET /api/v1/market?per_page=10&page=2&name=a%3Ab" => (
                200,
                json!({"total": 11, "items": [{"name": "Zq", "currency": "flux"}]}),
            ),
            _ => (404, json!({"error": "not_found"})),
        }
    });
    let bot = bot(&discord, &trove, json!({}));
    let press = |id: &str| {
        let (key, called) = acts(&discord, &bot, 3, &json!({"custom_id": id}));
        assert_eq!(called, json!({"type": 6}));
        format!("PATCH /webhooks/10/{key}/messages/@original")
    };
    let turned = discord.wait_for(&press("top:2:3")).json();
    assert!(reads(&turned).contains("11\\. **Zq\\_Two**: 5"));
    let buttons = &turned["components"][0]["components"];
    assert_eq!(buttons[0]["custom_id"], "top:1:3");
    assert_eq!(buttons[1]["custom_id"], "top:3:3");
    let turned = discord.wait_for(&press("price:2:a:b")).json();
    assert_eq!(
        turned["components"][0]["components"][0]["custom_id"],
        "price:1:a:b"
    );

    let made_up = ["top:0:3", "top:2:../me", "me:1:3", "", "top:2:9"].map(press);
    std::thread::sleep(Duration::from_millis(300));
    for answer in made_up {
        assert!(discord.got(&answer).is_empty(), "{answer}");
    }
}

#[test]
fn what_is_typed_gets_suggestions_without_asking_the_server_each_time() {
    let discord = StandIn::start(nothing);
    let trove = StandIn::start(|asked| match asked.line.as_str() {
        "GET /api/v1/boards" => (
            200,
            json!({"boards": [{"name": "Old Zq"}, {"name": "Zq Deeds"}, {"name": "Other"}]}),
        ),
        "GET /api/v1/market?per_page=100&page=1" => (
            200,
            json!({"total": 2, "items": [{"name": "Zq Ore"}, {"name": "Zq Ore"}, {"name": null}]}),
        ),
        "GET /api/v1/players?name=zqo" => (
            200,
            json!({"items": [{"name": "ZqOne"}, {"name": "ZqOther"}]}),
        ),
        _ => (404, json!({"error": "not_found"})),
    });
    let bot = bot(&discord, &trove, json!({}));
    let suggests = |name: &str, typed: &str| {
        let options = json!([{"name": "x", "value": typed, "focused": true}]);
        let data = json!({"name": name, "options": options});
        let (_, called) = acts(&discord, &bot, 4, &data);
        assert_eq!(called["type"], 8);
        let choices = called["data"]["choices"].as_array().unwrap().clone();
        let names = choices
            .iter()
            .map(|choice| choice["value"].as_str().unwrap().to_owned());
        names.collect::<Vec<_>>()
    };
    for typed in ["z", "zq"] {
        assert_eq!(suggests("top", typed), ["Zq Deeds", "Old Zq"]);
    }
    assert_eq!(suggests("price", "ore"), ["Zq Ore"]);
    assert!(suggests("player", "zq").is_empty());
    assert_eq!(suggests("player", "zqo"), ["ZqOne", "ZqOther"]);
    assert_eq!(suggests("player", "zqon"), ["ZqOne"]);
    assert!(suggests("player", "@@@").is_empty());
    assert_eq!(trove.got("GET /api/v1/boards").len(), 1);
    assert_eq!(trove.got("GET /api/v1/players").len(), 2);
}

#[test]
fn the_status_tells_what_works() {
    let discord = StandIn::start(nothing);
    let trove = StandIn::start(|asked| match asked.line.as_str() {
        "GET /api/v1/status" => (
            200,
            json!({"name": "Zq", "build": "zq-1", "players_online": 3, "started_at": "1970-01-01T00:01:00Z"}),
        ),
        "GET /api/v1/status/parts" => (
            200,
            json!({"parts": [
                {"part": "game", "state": "up", "since": null},
                {"part": "downloads", "state": "down", "since": "1970-01-01T00:01:00Z"},
                {"part": "mail", "state": "unknown", "since": null},
            ]}),
        ),
        _ => (404, json!({})),
    });
    let mut bot = bot(&discord, &trove, json!({}));
    let said = reads(&typed(&discord, &bot, "status", None).json());
    for part in [
        "Something is wrong with Zq",
        "The game works",
        "Downloading does not work since <t:60:f>",
        "Mail could not be checked",
        "Players online: **3**",
        "Build zq-1",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }

    // Without the part that is down all is well.
    let mut config = bot.config.discord.clone();
    config.status_parts = vec!["game".to_owned()];
    bot.discord = Arc::new(Discord::new(&config).unwrap());
    bot.commands = Arc::new(Commands::new(
        Arc::clone(&bot.discord),
        Arc::clone(&bot.trove),
        Arc::clone(&bot.links),
    ));
    let said = reads(&typed(&discord, &bot, "status", None).json());
    assert!(
        said.starts_with("Zq is up") && !said.contains("Downloading"),
        "{said}"
    );

    let trove = StandIn::start(|_| (500, json!({})));
    let gone = self::bot(&discord, &trove, json!({}));
    let said = reads(&typed(&discord, &gone, "status", None).json());
    assert!(said.starts_with("The server does not answer"));
}

/// Sends what somebody pressed or filled in; returns the key it came with.
fn sends(bot: &Arc<Commands>, key: &str, kind: u8, by: (u64, &str), channel: &str, data: &Value) {
    bot.take(json!({
        "id": "41", "type": kind, "token": key, "guild_id": "20", "channel_id": channel,
        "member": {"user": {"id": by.0.to_string()}, "permissions": by.1},
        "data": data,
    }));
}

#[test]
fn a_ticket_is_a_private_thread_that_its_user_or_the_staff_closes() {
    let locked = Arc::new(Mutex::new(false));
    let is_locked = Arc::clone(&locked);
    let discord = StandIn::start(move |asked| match asked.line.as_str() {
        "POST /channels/50/threads" => (201, json!({"id": "500"})),
        "GET /channels/500" => (
            200,
            json!({"thread_metadata": {"locked": *is_locked.lock().unwrap()}}),
        ),
        _ => (200, json!({})),
    });
    let trove = StandIn::start(nothing);
    let bot = bot(&discord, &trove, json!({}));
    let config = serde_json::from_value(json!({
        "channel": "50", "alerts": "51", "ping": ["52"], "text": "Ask the staff.",
        "kinds": ["Question", "Appeal"], "each": 1,
    }));
    let config = config.unwrap();
    Tickets::show(&bot.discord, &config).unwrap();
    let shown = discord.wait_for("POST /channels/50/messages").json();
    let buttons = &shown["components"][0]["components"];
    assert_eq!(shown["content"], "Ask the staff.");
    assert_eq!(buttons[1]["label"], "Appeal");

    let tickets = Tickets::new(Arc::clone(&bot.discord), Arc::clone(&bot.state), config);
    let commands = Commands::new(
        Arc::clone(&bot.discord),
        Arc::clone(&bot.trove),
        Arc::clone(&bot.links),
    );
    let commands = Arc::new(commands.with_tickets(Some(tickets)));
    let user = (USER, "0");
    let pressed = json!({"custom_id": buttons[1]["custom_id"]});
    sends(&commands, "k1", 3, user, "50", &pressed);
    let form = discord.wait_for("POST /interactions/41/k1/callback").json();
    assert_eq!(
        (&form["type"], &form["data"]["title"]),
        (&json!(9), &json!("Appeal"))
    );

    let filled = json!({"custom_id": form["data"]["custom_id"], "components": [
        {"type": 18, "component": {"type": 4, "custom_id": "subject", "value": "My *ban*"}},
        {"type": 18, "component": {"type": 4, "custom_id": "text", "value": "One\n@everyone two"}},
    ]});
    let answer = |key: &str| {
        let line = format!("PATCH /webhooks/10/{key}/messages/@original");
        discord.wait_for(&line).json()["content"].clone()
    };
    sends(&commands, "k2", 5, user, "50", &filled);
    assert_eq!(answer("k2"), "Your ticket is open: <#500>");
    let held = discord.got("POST /interactions/41/k2/callback")[0].json();
    assert_eq!(held["data"]["flags"], 64, "only its user sees the answer");
    let thread = discord.got("POST /channels/50/threads")[0].json();
    assert_eq!(
        (&thread["type"], &thread["invitable"]),
        (&json!(12), &json!(false))
    );
    let first = discord.got("POST /channels/500/messages")[0].json();
    assert_eq!(first["embeds"][0]["title"], "My \\*ban\\*");
    assert_eq!(first["embeds"][0]["description"], "One\n\\@everyone two");
    assert_eq!(first["allowed_mentions"], json!({"parse": []}));
    assert_eq!(discord.got("PUT /channels/500/thread-members/77").len(), 1);
    let told = discord.got("POST /channels/51/messages")[0].json();
    assert_eq!(told["content"], "<@&52> <@77> opened <#500> (Appeal).");
    assert_eq!(
        told["allowed_mentions"],
        json!({"parse": [], "roles": ["52"]})
    );

    sends(&commands, "k3", 5, user, "50", &filled);
    assert!(answer("k3").as_str().unwrap().contains("close one first"));
    let close = json!({"custom_id": "ticket:close"});
    sends(&commands, "k4", 3, (78, "2048"), "500", &close);
    discord.wait_for("POST /interactions/41/k4/callback");
    std::thread::sleep(Duration::from_millis(200));
    assert!(discord.got("PATCH /channels/500").is_empty(), "a stranger");
    let manage_threads = (78, "17179869184");
    sends(&commands, "k5", 3, manage_threads, "500", &close);
    let shut = discord.wait_for("PATCH /channels/500").json();
    assert_eq!(shut, json!({"archived": true, "locked": true}));
    let until = Instant::now() + Duration::from_secs(20);
    while !bot.state.read().tickets.is_empty() {
        assert!(Instant::now() < until, "the ticket is still kept");
        std::thread::sleep(Duration::from_millis(20));
    }

    // One that the staff locked by hand counts no more.
    sends(&commands, "k6", 5, user, "50", &filled);
    assert_eq!(answer("k6"), "Your ticket is open: <#500>");
    *locked.lock().unwrap() = true;
    sends(&commands, "k7", 5, user, "50", &filled);
    assert_eq!(answer("k7"), "Your ticket is open: <#500>");
}

#[test]
fn the_program_runs_without_a_game_server() {
    let discord = StandIn::start(nothing);
    let folder = tempfile::tempdir().unwrap();
    let file = |name: &str| folder.path().join(name);
    std::fs::write(file("token"), "zq.token\n").unwrap();
    let config = json!({
        "discord": {
            "application": "10", "guild": "20", "token_file": file("token"), "commands": [],
            "page": "https://trv.example.org", "api": discord.address, "pictures": discord.address,
        },
        "state": file("state.json"),
        "arrivals": {"channel": "50"},
        "departures": {"channel": "51"},
        "guard": {"channel": "51", "honeypot": {"channel": "52"}},
        "moderation": {"channel": "51", "commands": ["warn", "ban"]},
    });
    std::fs::write(file("bot.yaml"), config.to_string()).unwrap();
    let mut program = std::process::Command::new(env!("CARGO_BIN_EXE_trv-discord"));
    let mut program = program.arg(file("bot.yaml")).spawn().unwrap();
    let set = discord.wait_for("PUT /applications/10/guilds/20/commands");
    discord.wait_for("GET /gateway/bot");
    let still = program.try_wait().unwrap();
    program.kill().unwrap();
    program.wait().unwrap();
    assert!(still.is_none(), "it stopped");
    let names: Vec<_> = set
        .json()
        .as_array()
        .unwrap()
        .iter()
        .map(|one| one["name"].clone())
        .collect();
    assert_eq!(names, ["warn", "ban"]);
}

fn destroys(user: &str, action: u64, second: u64) -> Value {
    json!({"id": id_at(second), "guild_id": "20", "user_id": user, "target_id": "5", "action_type": action})
}

#[test]
fn one_who_takes_the_server_apart_loses_the_staffs_roles() {
    let discord = StandIn::start(|asked| {
        let member = |id: &str, bot: bool, roles: Value| {
            let user = json!({"id": id, "username": "zq_nuker", "bot": bot});
            (200, json!({"user": user, "roles": roles}))
        };
        match asked.line.as_str() {
            "GET /guilds/20/members/1" => member("1", false, json!([])),
            "GET /guilds/20/members/70" => member("70", false, json!(["61", "60"])),
            "GET /guilds/20/members/71" => member("71", true, json!(["60"])),
            "GET /guilds/20/members/99" => member("99", false, json!(["60"])),
            _ => server(asked),
        }
    });
    let trove = StandIn::start(nothing);
    let bot = bot(&discord, &trove, json!({}));
    let config = json!({"channel": "50", "spare": ["60"], "nuke": {"actions": 3, "seconds": 30}});
    let guard = guard(&bot, config);
    assert_eq!(guard.intents(), 1 << 2);
    let see = |entry: &Value| guard.see("GUILD_AUDIT_LOG_ENTRY_CREATE", entry);

    // Too slow, harmless, the bot itself and another server.
    for second in [0, 20, 40, 60] {
        see(&destroys("72", 12, second));
    }
    for second in 0..5 {
        see(&destroys("73", 10, second));
        see(&destroys("10", 22, second));
        let mut elsewhere = destroys("74", 12, second);
        elsewhere["guild_id"] = json!("21");
        see(&elsewhere);
    }

    for (action, second) in [(12, 100), (32, 101), (22, 102)] {
        see(&destroys("70", action, second));
    }
    let said = staff_reads(&discord, "(70)");
    assert!(
        said.contains("stripped of the staff's roles: <@&60>"),
        "{said}"
    );
    let mut prune = destroys("71", 21, 110);
    prune["options"] = json!({"members_removed": "40"});
    see(&prune);
    assert!(staff_reads(&discord, "(71)").contains("was kicked"));
    for user in ["1", "99"] {
        for second in 120..123 {
            see(&destroys(user, 20, second));
        }
        assert!(staff_reads(&discord, &format!("({user})")).contains("left alone"));
    }

    let changed = discord.got("PATCH /guilds/20/members/");
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].line, "PATCH /guilds/20/members/70");
    assert_eq!(changed[0].json(), json!({"roles": ["61"]}));
    let kicked = discord.got("DELETE /guilds/20/members/");
    assert_eq!(kicked.len(), 1);
    assert_eq!(kicked[0].line, "DELETE /guilds/20/members/71");
    let told = discord.got("POST /channels/50/messages").len();
    assert_eq!(told, 4);
}

#[test]
fn a_player_connected_on_the_website_needs_no_link() {
    let discord = StandIn::start(nothing);
    let trove = StandIn::start(|asked| match asked.line.as_str() {
        "GET /api/v1/app/discord?user=77" => (200, json!({"id": 5})),
        "GET /api/v1/players/by-id/5" => (200, player()),
        _ => (404, json!({"error": "not_found"})),
    });
    let bot = bot(&discord, &trove, json!({}));
    let said = reads(&typed(&discord, &bot, "player", None).json());
    assert!(said.contains("Mastery **250**"), "{said}");
    let asked = &trove.got("GET /api/v1/app/discord")[0];
    assert!(asked.headers["authorization"].starts_with("Basic "));

    trove.answer_with(|_| (403, json!({"error": "forbidden"})));
    let said = reads(&typed(&discord, &bot, "player", None).json());
    assert!(said.contains("link your own player with /link"), "{said}");
}

#[test]
fn a_post_is_closed_once_for_its_tag() {
    let open = |tags: Value| {
        move |asked: &Asked| match asked.line.as_str() {
            "GET /guilds/20/threads/active" => (
                200,
                json!({"threads": [
                    {"id": "61", "applied_tags": tags},
                    {"id": "62", "applied_tags": ["8"]},
                    {"id": "63"},
                ]}),
            ),
            _ => (200, json!({})),
        }
    };
    let discord = StandIn::start(|_| (500, json!({})));
    let trove = StandIn::start(nothing);
    let bot = bot(&discord, &trove, json!({}));
    let config = json!({
        "discord": {"application": "10", "guild": "20", "token_file": "t", "page": "https://trv.example.org", "commands": []},
        "state": "s",
        "posts": {"close": ["9"]},
    });
    let config = Config::parse(&config.to_string()).unwrap().posts.unwrap();
    let posts = Posts::new(Arc::clone(&bot.discord), Arc::clone(&bot.state), config);
    let closed = || discord.got("PATCH /channels/").len();

    discord.answer_with(open(json!(["8", "9"])));
    posts.turn();
    let asked = &discord.got("PATCH /channels/")[0];
    assert_eq!(asked.line, "PATCH /channels/61");
    assert_eq!(asked.json(), json!({"archived": true}));

    // Someone opened it again: it stays open until it gets the tag anew.
    posts.turn();
    assert_eq!(closed(), 1);
    discord.answer_with(open(json!(["8"])));
    posts.turn();
    assert_eq!(closed(), 1);
    discord.answer_with(open(json!(["9"])));
    posts.turn();
    assert_eq!(closed(), 2);
    assert_eq!(bot.state.read().posts, [61].into());
}

#[test]
fn new_announcements_are_published_once() {
    let holds = |messages: Value| {
        move |asked: &Asked| match asked.line.as_str() {
            "GET /channels/70/messages?limit=100" => (200, messages.clone()),
            "POST /channels/70/messages/103/crosspost" => (400, json!({"code": 40033})),
            _ => (200, json!({})),
        }
    };
    let discord = StandIn::start(holds(json!([{"id": "100", "type": 0, "flags": 0}])));
    let trove = StandIn::start(nothing);
    let bot = bot(&discord, &trove, json!({}));
    let config = json!({
        "discord": {"application": "10", "guild": "20", "token_file": "t", "page": "https://trv.example.org", "commands": []},
        "state": "s",
        "publish": {"channels": ["70"]},
    });
    let config = Config::parse(&config.to_string()).unwrap().publish.unwrap();
    let publish = Publish::new(Arc::clone(&bot.discord), Arc::clone(&bot.state), config);
    let published = || -> Vec<String> {
        let asked = discord.got("POST /channels/70/messages/");
        let mut lines: Vec<_> = asked.into_iter().map(|asked| asked.line).collect();
        // A stand-in's connection may break after it got the request, and the bot then asks again.
        lines.dedup();
        lines
    };
    let turns = || (0..3).for_each(|_| publish.turn());
    turns();
    assert!(published().is_empty(), "what stood there before stays");

    // A pin's notice, one published by hand and one from a followed channel are left alone.
    discord.answer_with(holds(json!([
        {"id": "106", "type": 0, "flags": 2},
        {"id": "105", "type": 0, "flags": 4},
        {"id": "104", "type": 0, "flags": 1},
        {"id": "103", "type": 0},
        {"id": "102", "type": 6},
        {"id": "101", "type": 0, "flags": 0},
        {"id": "100", "type": 0, "flags": 0},
    ])));
    turns();
    let line = |id: u64| format!("POST /channels/70/messages/{id}/crosspost");
    assert_eq!(published(), [line(101), line(103), line(105)]);

    // One that Discord does not take now is tried again.
    discord.answer_with(|asked| match asked.line.as_str() {
        "GET /channels/70/messages?limit=100" => (200, json!([{"id": "107", "type": 0}])),
        _ => (500, json!({})),
    });
    turns();
    assert_eq!(bot.state.read().published[&70], 106);
    discord.answer_with(holds(json!([{"id": "107", "type": 0}])));
    turns();
    assert_eq!(published().last(), Some(&line(107)));
    assert_eq!(bot.state.read().published[&70], 107);
}

#[test]
fn everyone_gets_the_members_role_once() {
    let one = |id: u64, roles: Value| json!({"user": {"id": id.to_string()}, "roles": roles});
    let first: Vec<Value> = (1000..2000)
        .map(|id| one(id, json!(["60", "65"])))
        .collect();
    let mut bot_user = one(2002, json!([]));
    bot_user["user"]["bot"] = json!(true);
    let mut waits = one(2003, json!([]));
    waits["pending"] = json!(true);
    let rest = [
        one(2000, json!([])),
        one(2001, json!(["65"])),
        bot_user,
        waits,
    ]
    .into_iter()
    .chain([2004, 99, 2005].map(|id| one(id, json!(["60"]))))
    .collect::<Vec<_>>();
    let discord = StandIn::start(move |asked| match asked.line.as_str() {
        "GET /guilds/20/members?limit=1000&after=0" => (200, json!(first)),
        "GET /guilds/20/members?limit=1000&after=1999" => (200, json!(rest)),
        "PUT /guilds/20/members/2004/roles/65" => (404, json!({"code": 10007})),
        _ => (200, json!({})),
    });
    let config = json!({
        "discord": {"application": "10", "guild": "20", "token_file": "t", "page": "https://trv.example.org", "commands": []},
        "state": "s",
        "members": {"role": "65"},
    });
    let config = Config::parse(&config.to_string()).unwrap().members.unwrap();
    let trove = StandIn::start(nothing);
    let bot = bot(&discord, &trove, json!({}));
    let members = Members::new(Arc::clone(&bot.discord), config);
    // A stand-in's connection may break, and the next turn then does the rest.
    (0..3).for_each(|_| members.turn());
    let given = discord.got("PUT /guilds/20/members/");
    let mut given: Vec<_> = given.into_iter().map(|asked| asked.line).collect();
    given.sort();
    given.dedup();
    let line = |id: u64| format!("PUT /guilds/20/members/{id}/roles/65");
    assert_eq!(given, [line(2000), line(2004), line(2005)]);
}

#[test]
fn who_reported_enough_gets_a_role_and_stands_on_the_board() {
    let post = |id: u64, by: u64, tags: Value| {
        json!({
            "id": id.to_string(), "parent_id": "80", "owner_id": by.to_string(), "applied_tags": tags,
            "thread_metadata": {"archive_timestamp": "2026-01-02T03:04:05+00:00"},
        })
    };
    let mut elsewhere = post(9, 71, json!(["8"]));
    elsewhere["parent_id"] = json!("81");
    let open = json!([
        post(1, 70, json!(["8"])),
        post(2, 71, json!(["8", "9"])),
        post(3, 72, json!(["8"])),
        post(4, 99, json!(["8"])),
        post(5, 73, json!(["8"])),
        elsewhere,
    ]);
    // The first is in both lists, as one that closed in between.
    let closed = json!([
        post(2, 71, json!(["8", "9"])),
        post(6, 70, json!(["7", "9"])),
        post(7, 72, json!(["7"])),
    ]);
    let older = json!([
        post(8, 99, json!(["8"])),
        post(10, 73, json!(["8"])),
        post(11, 74, json!(["8"])),
        post(12, 74, json!(["8"])),
    ]);
    let archived = "GET /channels/80/threads/archived/public?limit=100";
    let next = format!("{archived}&before=2026-01-02T03:04:05%2B00:00");
    // 71 and 72 have one post each, and 74 is not in the server.
    let one = |id: u64, roles: Value| json!({"user": {"id": id.to_string()}, "roles": roles});
    let members = json!([
        one(70, json!([])),
        one(71, json!([])),
        one(72, json!([])),
        one(73, json!(["65"])),
        one(99, json!([])),
    ]);
    let messages = Arc::new(Mutex::new(json!([])));
    let shown = Arc::clone(&messages);
    let discord = StandIn::start(move |asked| match asked.line.as_str() {
        "GET /guilds/20/threads/active" => (200, json!({"threads": open})),
        line if line == archived => (200, json!({"threads": closed, "has_more": true})),
        line if line == next => (200, json!({"threads": older, "has_more": false})),
        "GET /guilds/20/members?limit=1000&after=0" => (200, members.clone()),
        "GET /channels/82/messages?limit=100" => (200, shown.lock().unwrap().clone()),
        _ => (200, json!({})),
    });
    let config = json!({
        "discord": {"application": "10", "guild": "20", "token_file": "t", "page": "https://trv.example.org", "commands": []},
        "state": "s",
        "reporters": {
            "role": "65", "forum": "80", "tags": ["8", "9"], "posts": 2,
            "board": {"channel": "82", "title": "Zq", "text": "Fixed.", "places": 4},
            "exploits": {"70": 4, "72": 3, "75": 9},
        },
    });
    let config = Config::parse(&config.to_string())
        .unwrap()
        .reporters
        .unwrap();
    let trove = StandIn::start(nothing);
    let bot = bot(&discord, &trove, json!({}));
    let reporters = Reporters::new(Arc::clone(&bot.discord), config);
    // A stand-in's connection may break, and the next turn then does the rest.
    (0..3).for_each(|_| reporters.turn());
    let mut given: Vec<_> = discord.got("PUT /").into_iter().map(|a| a.line).collect();
    given.dedup();
    let role = |user: u64| format!("PUT /guilds/20/members/{user}/roles/65");
    assert_eq!(given[..2], [role(70), role(72)]);
    assert!(given.iter().all(|line| [role(70), role(72)].contains(line)));
    let board = discord.got("POST /channels/82/messages")[0].json();
    // 72 has enough only with its exploits, and 75 is not in the server.
    let text = "Fixed.\n\n\u{1f947} <@70> **2** | **4** \u{2b50}\n\u{1f948} <@72> **1** | **3** \u{2b50}\n\
                \u{1f949} <@73> **2**\n\u{1f949} <@99> **2**";
    assert_eq!(board["embeds"][0]["description"], text);
    assert_eq!(board["allowed_mentions"], json!({"parse": []}));

    // Its message is changed only when the board did.
    let mut own = json!({"id": "500", "author": {"id": "10"}, "embeds": board["embeds"]});
    let others = json!({"id": "501", "author": {"id": "70"}, "embeds": []});
    *messages.lock().unwrap() = json!([others, own]);
    let posted = discord.got("POST /channels/82/messages").len();
    (0..3).for_each(|_| reporters.turn());
    assert!(discord.got("PATCH /channels/82/messages/").is_empty());
    own["embeds"][0]["description"] = json!("old");
    *messages.lock().unwrap() = json!([others, own]);
    (0..3).for_each(|_| reporters.turn());
    let changed = &discord.got("PATCH /channels/82/messages/")[0];
    assert_eq!(changed.line, "PATCH /channels/82/messages/500");
    assert_eq!(changed.json()["embeds"][0]["description"], text);
    assert_eq!(discord.got("POST /channels/82/messages").len(), posted);
}

#[test]
fn invites_to_other_servers_are_removed() {
    let discord = StandIn::start(|asked| match asked.line.as_str() {
        "GET /invites/ours" => (200, json!({"guild": {"id": "20", "name": "Zq"}})),
        "GET /invites/friends" => (200, json!({"guild": {"id": "21", "name": "Friends"}})),
        "GET /invites/other" => (200, json!({"guild": {"id": "22", "name": "Zq *Other*"}})),
        "GET /invites/old" => (404, json!({"code": 10006})),
        "GET /invites/broken" => (403, json!({"code": 1})),
        "GET /guilds/20/members/84" => (200, json!({"roles": ["60"]})),
        "DELETE /channels/40/messages/6" => (404, json!({"code": 10008})),
        _ => server(asked),
    });
    let trove = StandIn::start(nothing);
    let bot = bot(&discord, &trove, json!({}));
    let guard = guard(
        &bot,
        json!({"channel": "50", "spare": ["61"], "invites": {"allow": ["21"]}}),
    );
    assert_eq!(guard.intents(), 1 << 9 | 1 << 15);
    let says = |id: &str, user: &str, roles: &Value, text: &str| {
        json!({
            "id": id, "type": 0, "guild_id": "20", "channel_id": "40", "content": text,
            "author": {"id": user, "username": "zq"}, "member": {"roles": roles},
        })
    };
    let none = json!([]);
    let other = "look https://discord.gg/other";
    let ours = "discord.gg/ours https://discord.com/invite/friends";
    guard.see("MESSAGE_CREATE", &says("1", "77", &none, ours));
    guard.see("MESSAGE_CREATE", &says("2", "99", &none, other));
    guard.see("MESSAGE_CREATE", &says("3", "82", &json!(["60"]), other));
    guard.see("MESSAGE_CREATE", &says("4", "83", &json!(["61"]), other));
    let mut edited = says("5", "84", &none, other);
    edited["member"] = Value::Null;
    guard.see("MESSAGE_UPDATE", &edited);
    guard.see("MESSAGE_CREATE", &says("6", "77", &none, other));
    guard.see(
        "MESSAGE_CREATE",
        &says("7", "77", &none, &format!("{ours} {other}")),
    );
    guard.see("MESSAGE_UPDATE", &says("8", "78", &none, "discord.gg/old"));
    guard.see(
        "MESSAGE_CREATE",
        &says("9", "79", &none, "discord.gg/broken"),
    );

    staff_reads(&discord, "(79) posted an invite in <#40>. Nothing was done");
    staff_reads(
        &discord,
        "(77) posted an invite to **Zq \\*Other\\*** in <#40>",
    );
    staff_reads(
        &discord,
        "(78) posted an invite that leads nowhere in <#40>",
    );
    let mut gone: Vec<_> = discord
        .got("DELETE ")
        .into_iter()
        .map(|asked| asked.line)
        .collect();
    gone.dedup();
    let line = |id: u64| format!("DELETE /channels/40/messages/{id}");
    assert_eq!(gone, [line(6), line(7), line(8)]);
}
