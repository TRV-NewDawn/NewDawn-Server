//! `/showcase`: builds that players show and vote on (`crate::showcase`), and `/showcase/send`, where a signed-in player
//! sends one.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::net::IpAddr;
use std::sync::Arc;

use libretrv_admin::Feature;
use libretrv_admin::http::{Cache, Request, Response};
use libretrv_admin::showcase::{BUILD_TEXT_MAX, BUILD_TITLE_MAX};
use libretrv_store::showcase::{Build, Entry, EntryState, Round, Submitted, Voted};
use libretrv_store::{AccountId, StoreError};
use serde_json::json;
use time::OffsetDateTime;
use tokio::time::Instant;

use super::{Ask, Page, moment, nav, pager, personal, shown};
use crate::schedule::now_ms;
use crate::server::Shared;
use crate::showcase::{Mine, Refused, belongs_to, builds_of, played, submit};
use crate::texts::{self, Html, many, say, t};
use crate::web::account::{Visitor, visitor};
use crate::web::form::{Form, percent_encoded};
use crate::web::page::{self, escape};
use crate::web::{Web, failed, sign_ups, to};

pub(in crate::web) const HOME: &str = "/showcase";
const SEND: &str = "/showcase/send";
const VOTE: &str = "/showcase/vote";
const WITHDRAW: &str = "/showcase/withdraw";
const PICTURE: &str = "/showcase/picture/";

/// Builds sent from one address in an hour.
pub(in crate::web) const SENT_PER_HOUR: usize = 10;
/// Votes from one address in an hour.
pub(in crate::web) const VOTES_PER_HOUR: usize = 60;
/// Pictures an address may open in a minute.
pub(in crate::web) const PICTURES_PER_MINUTE: usize = 300;

const PER_PAGE: usize = 24;
/// The past rounds that the page links.
const PAST: usize = 12;
/// The winners the front page shows.
const FEW: usize = 3;

fn at(ms: i64) -> Html {
    let at = OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000));
    at.map(moment).unwrap_or_default()
}

/// The picture at `path`, when it is one of these.
pub(super) async fn picture(
    shared: &Shared,
    web: &Web,
    client: IpAddr,
    request: &Request,
) -> Option<Response> {
    let id = request.path.strip_prefix(PICTURE)?.strip_suffix(".png")?;
    let none = || Response::text(404, "there is no such picture");
    let Ok(id) = id.parse::<i64>() else {
        return Some(none());
    };
    if !shown(shared, HOME) {
        return Some(none());
    }
    let taken = web
        .pictures
        .take(client, PICTURES_PER_MINUTE, Instant::now());
    if !taken.passed {
        return Some(super::api::past(taken));
    }
    let read = |of: Option<AccountId>| {
        shared
            .store
            .call(move |store| store.showcase().picture(id, of, false))
    };
    let answer = |png: Vec<u8>, cache| Response::new(200, "image/png", png).with_cache(cache);
    match read(None).await {
        Ok(Ok(Some(png))) => return Some(answer(png, Cache::Minute)),
        Ok(Ok(None)) => {}
        _ => return Some(failed()),
    }
    let own = match visitor(shared, request).await {
        Ok(Some(visitor)) => read(Some(visitor.login.account)).await,
        Ok(None) => return Some(none()),
        Err(answer) => return Some(answer),
    };
    Some(match own {
        Ok(Ok(Some(png))) => answer(png, Cache::Never),
        Ok(Ok(None)) => none(),
        _ => failed(),
    })
}

/// A page: `path` is what follows `/showcase`.
pub(super) async fn page(
    ask: &Ask<'_>,
    request: &Request,
    path: &str,
) -> Result<Response, Response> {
    let visitor = visitor(ask.shared, request).await?;
    let said = match ask.query.text("done") {
        "sent" => {
            t!("showcase.sent")
        }
        "voted" => t!("showcase.vote_counts"),
        "withdrawn" => t!("showcase.taken_back"),
        _ => "",
    };
    let said = Said::good(said);
    match path {
        "" => list(ask, visitor.as_ref(), &said).await,
        "/send" => match visitor {
            Some(visitor) => form(ask.shared, &visitor, &said, &Typed::default()).await,
            None => Ok(sign_in(ask.shared)),
        },
        _ => Err(Response::text(404, "there is no page at this address")),
    }
}

fn sign_in(shared: &Shared) -> Response {
    let notice = page::whole(401, t!("showcase.sign_in"));
    page::sign_in_page(&sign_ups(shared), &notice)
}

/// What a page says over the rest.
struct Said {
    status: u16,
    text: String,
}

impl Said {
    fn good(text: &str) -> Self {
        Self {
            status: 200,
            text: text.to_owned(),
        }
    }

    fn bad(status: u16, text: impl Into<String>) -> Self {
        Self {
            status,
            text: text.into(),
        }
    }

    fn html(&self) -> String {
        let (class, role) = match self.status {
            200 => ("notice done", "status"),
            _ => ("notice refused", "alert"),
        };
        match self.text.is_empty() {
            true => String::new(),
            false => format!(
                "<p class=\"{class}\" role=\"{role}\">{}</p>",
                escape(&self.text)
            ),
        }
    }
}

/// Whom the cards link and who looks at them.
struct Looks<'a> {
    players: HashSet<i64>,
    clubs: HashSet<i64>,
    visitor: Option<&'a Visitor>,
    /// The entry the visitor voted for.
    voted: Option<i64>,
    /// The entries that are the visitor's own or its club's.
    own: HashSet<i64>,
}

async fn list(ask: &Ask<'_>, visitor: Option<&Visitor>, said: &Said) -> Result<Response, Response> {
    let shared = ask.shared;
    let page = ask.page()?;
    let wanted = match ask.query.get("round") {
        None => None,
        Some(typed) => Some(
            typed
                .parse::<i64>()
                .map_err(|_| Response::text(400, "round is a number"))?,
        ),
    };
    let account = visitor.map(|visitor| visitor.login.account);
    let read = shared
        .store
        .call(move |store| {
            let showcase = store.showcase();
            let rounds = showcase.rounds()?;
            let round = rounds
                .iter()
                .find(|round| wanted.is_none_or(|wanted| round.id == wanted))
                .map(|round| round.id);
            let entries = match round {
                Some(round) => showcase.shown(round)?,
                None => Vec::new(),
            };
            let voted = match account {
                Some(account) => showcase.vote_of(account)?,
                None => None,
            };
            Ok::<_, StoreError>((rounds, round, entries, voted))
        })
        .await;
    let Ok(Ok((rounds, round, entries, voted))) = read else {
        return Err(failed());
    };
    let round = rounds.iter().find(|one| Some(one.id) == round);
    if wanted.is_some() && round.is_none() {
        return Err(Response::text(404, "there is no such round"));
    }
    let total = entries.len();
    let few = entries
        .iter()
        .skip((page - 1).saturating_mul(PER_PAGE))
        .take(PER_PAGE)
        .collect::<Vec<_>>();
    let looks = looks(ask, visitor, voted, &few).await?;
    let mut main = said.html();
    match round {
        None => main += &format!("<p>{t_no_round}</p>", t_no_round = t!("showcase.no_round")),
        Some(round) => {
            let _ = write!(
                main,
                "<section><h2>{}</h2>{}",
                escape(&round.title),
                stands(round)
            );
            let cards: String = few.iter().map(|entry| card(entry, round, &looks)).collect();
            main += &match cards.is_empty() {
                true => format!("<p>{t_no_build}</p>", t_no_build = t!("showcase.no_build")),
                false => format!("<ul class=\"builds\">{cards}</ul>"),
            };
            let found = json!({"page": page, "total": total, "per_page": PER_PAGE});
            main += &pager(&format!("{HOME}?round={}&amp;page=", round.id), &found);
            main += "</section>";
        }
    }
    let others: String = rounds
        .iter()
        .filter(|one| round.is_none_or(|round| round.id != one.id))
        .take(PAST)
        .map(|one| {
            format!(
                "<li><a href=\"{HOME}?round={}\">{}</a></li>",
                one.id,
                escape(&one.title)
            )
        })
        .collect();
    if !others.is_empty() {
        let _ = write!(
            main,
            "<section><h2>{t_others}</h2><ul class=\"names\">{others}</ul></section>",
            t_others = t!("showcase.others")
        );
    }
    let page = Page {
        title: t!("showcase.title").to_owned(),
        lead: t!("showcase.lead").to_owned(),
        main,
    };
    let nav = nav(shared, Some(HOME));
    Ok(personal(&nav, &page, said.status, visitor.is_some()))
}

/// How `round` stands, and the way to take part.
fn stands(round: &Round) -> String {
    let Some(closed) = round.closed_at else {
        let played = match round.minutes {
            0 => String::new(),
            minutes => format!(" {}", t!("showcase.needs_played", time = long(minutes))),
        };
        return format!(
            "<p>{}{played}</p>\
<p><a class=\"button\" href=\"{SEND}\">{t_show_yours}</a></p>",
            t!("showcase.open_since", when = at(round.opened_at)),
            t_show_yours = t!("showcase.show_yours")
        );
    };
    format!("<p>{}</p>", t!("showcase.closed", when = at(closed)))
}

/// `minutes` in words.
fn long(minutes: i64) -> Html {
    match minutes % 60 {
        0 => many!(minutes / 60, "dates.hours"),
        _ => many!(minutes, "dates.minutes"),
    }
}

async fn looks<'a>(
    ask: &Ask<'_>,
    visitor: Option<&'a Visitor>,
    voted: Option<i64>,
    entries: &[&Entry],
) -> Result<Looks<'a>, Response> {
    let players = entries.iter().map(|entry| entry.account.0).collect();
    let clubs = entries.iter().filter_map(|entry| match entry.build {
        Build::Club(club, _) => club.map(|club| club.0),
        Build::Cornerstone(_) => None,
    });
    let own = |entry: &&&Entry| {
        visitor.is_some_and(|visitor| {
            let account = visitor.login.account;
            entry.account == account || belongs_to(ask.shared, account, &entry.build)
        })
    };
    Ok(Looks {
        clubs: ask.linked(clubs.collect(), true).await?,
        players: ask.linked(players, false).await?,
        visitor,
        voted,
        own: entries.iter().filter(own).map(|entry| entry.id).collect(),
    })
}

/// The image of `entry`.
fn image(entry: &Entry) -> String {
    format!(
        "<img src=\"{PICTURE}{}.png\" alt=\"{}\" loading=\"lazy\">",
        entry.id,
        t!("showcase.picture", title = entry.title)
    )
}

/// What `entry` is and whose.
fn whose(entry: &Entry, players: &HashSet<i64>, clubs: &HashSet<i64>) -> Html {
    let name = escape(&entry.name);
    let player = match players.contains(&entry.account.0) {
        true => Html::made(format!(
            "<a href=\"/players/{}\">{name}</a>",
            percent_encoded(&entry.name)
        )),
        false => name,
    };
    match &entry.build {
        Build::Cornerstone(_) => t!("showcase.cornerstone_of", player),
        Build::Club(club, name) => {
            let name = escape(name);
            let club = match club {
                Some(id) if clubs.contains(&id.0) => {
                    Html::made(format!("<a href=\"/clubs/{}\">{name}</a>", id.0))
                }
                _ => name,
            };
            t!("showcase.club_world_by", club, player)
        }
    }
}

fn votes(entry: &Entry) -> Html {
    many!(entry.votes, "showcase.votes")
}

fn placed(entry: &Entry) -> String {
    let place = entry.place.map(|place| {
        format!(
            "<b class=\"rank\">{}</b> ",
            t!("showcase.place", place = place.to_string())
        )
    });
    place.unwrap_or_default()
}

fn card(entry: &Entry, round: &Round, looks: &Looks<'_>) -> String {
    let title = escape(&entry.title);
    let text = match entry.text.is_empty() {
        true => String::new(),
        false => format!("<p>{}</p>", escape(&entry.text)),
    };
    let vote = match (round.closed_at, looks.visitor) {
        (Some(_), _) => String::new(),
        (None, None) => format!(
            "<p><a href=\"/signin\">{t_sign_in_to_vote}</a></p>",
            t_sign_in_to_vote = t!("showcase.sign_in_to_vote")
        ),
        (None, Some(_)) if looks.own.contains(&entry.id) => {
            format!(
                "<p class=\"hint\">{t_yours}</p>",
                t_yours = t!("showcase.yours")
            )
        }
        (None, Some(_)) if looks.voted == Some(entry.id) => {
            format!(
                "<p class=\"hint\">{t_voted}</p>",
                t_voted = t!("showcase.voted")
            )
        }
        (None, Some(visitor)) => format!(
            "<form method=\"post\" action=\"{VOTE}\"><input type=\"hidden\" name=\"csrf\" value=\"{}\">\
<input type=\"hidden\" name=\"build\" value=\"{}\">\
<button class=\"quiet\" aria-label=\"{}\">{}</button></form>",
            visitor.session.csrf(),
            entry.id,
            t!("showcase.vote_for", title = entry.title),
            match looks.voted {
                Some(_) => t!("showcase.vote_instead"),
                None => t!("showcase.vote"),
            }
        ),
    };
    format!(
        "<li id=\"build-{}\">{}<h3>{title}</h3><p class=\"kind\">{}{}</p><p class=\"hint\">{}</p>{text}{vote}</li>",
        entry.id,
        image(entry),
        placed(entry),
        votes(entry),
        whose(entry, &looks.players, &looks.clubs),
    )
}

/// A build as it was typed.
#[derive(Default)]
struct Typed {
    build: String,
    title: String,
    text: String,
}

async fn form(
    shared: &Shared,
    visitor: &Visitor,
    said: &Said,
    typed: &Typed,
) -> Result<Response, Response> {
    let account = visitor.login.account;
    let read = shared
        .store
        .call(move |store| {
            let showcase = store.showcase();
            Ok::<_, StoreError>((showcase.of(account)?, showcase.rounds()?))
        })
        .await;
    let Ok(Ok((mine, rounds))) = read else {
        return Err(failed());
    };
    let csrf = format!(
        "<input type=\"hidden\" name=\"csrf\" value=\"{}\">",
        visitor.session.csrf()
    );
    let open = rounds.iter().find(|round| round.closed_at.is_none());
    let sent = open.is_some_and(|open| {
        mine.iter()
            .any(|entry| entry.round == open.id && entry.state != EntryState::Refused)
    });
    let mut main = said.html();
    main += &match open {
        None => format!(
            "<section><p>{t_no_open}</p></section>",
            t_no_open = t!("showcase.no_open")
        ),
        Some(_) if sent => String::new(),
        Some(round) => {
            let builds = builds_of(shared, account).await.ok_or_else(failed)?;
            fields(round, &builds, &csrf, typed)
        }
    };
    let titles = |round: i64| rounds.iter().find(|one| one.id == round);
    let own: String = mine
        .iter()
        .map(|entry| own(entry, titles(entry.round), &csrf))
        .collect();
    if !own.is_empty() {
        let _ = write!(
            main,
            "<section><h2>{t_you_sent}</h2><ul class=\"builds\">{own}</ul></section>",
            t_you_sent = t!("showcase.you_sent")
        );
    }
    let _ = write!(
        main,
        "<p><a href=\"{HOME}\">{t_back}</a></p>",
        t_back = t!("showcase.back")
    );
    let page = Page {
        title: t!("showcase.show_yours").to_owned(),
        lead: t!("showcase.send_lead").to_owned(),
        main,
    };
    Ok(personal(&nav(shared, Some(HOME)), &page, said.status, true))
}

fn fields(round: &Round, builds: &[Mine], csrf: &str, typed: &Typed) -> String {
    let title = escape(&round.title);
    if builds.is_empty() {
        return format!(
            "<section><h2>{title}</h2><p>{t_nothing_to_send}</p></section>",
            t_nothing_to_send = t!("showcase.nothing_to_send")
        );
    }
    let options: String = builds
        .iter()
        .map(|mine| {
            let picked = match mine.key == typed.build {
                true => " selected",
                false => "",
            };
            format!(
                "<option value=\"{}\"{picked}>{}</option>",
                mine.key,
                escape(&mine.name)
            )
        })
        .collect();
    format!(
        "<section><h2>{title}</h2>\
<form method=\"post\" action=\"{SEND}\">{csrf}\
<div class=\"field\"><label for=\"build\">{t_build}</label><select id=\"build\" name=\"build\" aria-describedby=\"build-hint\">{options}</select>\
<p class=\"hint\" id=\"build-hint\">{t_picture_hint}</p></div>\
<div class=\"field\"><label for=\"title\">{t_build_title}</label><input id=\"title\" name=\"title\" type=\"text\" maxlength=\"{BUILD_TITLE_MAX}\" autocomplete=\"off\" value=\"{}\" required></div>\
<div class=\"field\"><label for=\"text\">{t_about}</label><textarea id=\"text\" name=\"text\" rows=\"3\" maxlength=\"{BUILD_TEXT_MAX}\">\n{}</textarea></div>\
<ul class=\"scopes\"><li><input type=\"checkbox\" id=\"agree\" name=\"agree\" value=\"1\" required>\
<label for=\"agree\">{t_agree}</label></li></ul>\
<button>{t_send}</button></form></section>",
        escape(&typed.title),
        escape(&typed.text),
        t_picture_hint = t!("showcase.picture_hint"),
        t_build = t!("showcase.build"),
        t_build_title = t!("showcase.build_title"),
        t_about = t!("showcase.about"),
        t_agree = t!("showcase.agree"),
        t_send = t!("showcase.send")
    )
}

/// A build the player sent, with what came of it.
fn own(entry: &Entry, round: Option<&Round>, csrf: &str) -> String {
    let state = match (entry.state, &entry.reason) {
        (EntryState::Waiting, _) => t!("showcase.waiting").to_owned(),
        (EntryState::Shown, _) => format!("{} {}", t!("showcase.shown"), votes(entry)),
        (EntryState::Refused, Some(reason)) => t!("showcase.refused", reason).into(),
        (EntryState::Refused, None) => t!("showcase.refused_so").to_owned(),
    };
    let round = round.map(|round| escape(&round.title)).unwrap_or_default();
    format!(
        "<li>{}<h3>{}</h3><p class=\"kind\">{}{round}</p><p>{state}</p>\
<form method=\"post\" action=\"{WITHDRAW}\">{csrf}<input type=\"hidden\" name=\"build\" value=\"{}\">\
<button class=\"quiet\" aria-label=\"{}\">{t_take_back}</button></form></li>",
        image(entry),
        escape(&entry.title),
        placed(entry),
        entry.id,
        t!("showcase.take_back_named", title = entry.title),
        t_take_back = t!("showcase.take_back")
    )
}

/// Answers `POST` of the addresses under [`HOME`]; `None` for one that is not there.
pub(in crate::web) async fn act(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    request: &Request,
) -> Option<Response> {
    let path = request.path.as_str();
    if !matches!(path, SEND | VOTE | WITHDRAW) || !shared.feature_on(Feature::Showcase) {
        return None;
    }
    let visitor = match visitor(shared, request).await {
        Ok(Some(visitor)) => visitor,
        Ok(None) => return Some(sign_in(shared)),
        Err(answer) => return Some(answer),
    };
    let posted = Form::parse(&request.body);
    let typed = Typed {
        build: posted.text("build").to_owned(),
        title: posted.text("title").trim().to_owned(),
        text: posted
            .text("text")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    };
    let done = if !visitor.session.asked_by(posted.text("csrf")) {
        Err(Said::bad(403, t!("why.out_of_date")))
    } else {
        let account = visitor.login.account;
        match path {
            SEND => {
                let agrees = posted.get("agree").is_some();
                send(shared, web, client, account, &typed, agrees).await
            }
            VOTE => vote(shared, web, client, account, &typed.build).await,
            _ => withdraw(shared, account, &typed.build).await,
        }
    };
    let said = match done {
        Ok(place) => return Some(to(&place)),
        Err(said) => said,
    };
    let shown = if path == VOTE {
        let ask = Ask {
            shared,
            web,
            client,
            query: Form::parse(b""),
        };
        list(&ask, Some(&visitor), &said).await
    } else {
        form(shared, &visitor, &said, &typed).await
    };
    Some(shown.unwrap_or_else(|answer| answer))
}

async fn send(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    account: AccountId,
    typed: &Typed,
    agrees: bool,
) -> Result<String, Said> {
    let size = typed.title.chars().count();
    if !(1..=BUILD_TITLE_MAX).contains(&size) || typed.title.chars().any(char::is_control) {
        let why = say!("showcase.bad_title", most = texts::count(BUILD_TITLE_MAX));
        return Err(Said::bad(400, why));
    }
    if typed.text.chars().count() > BUILD_TEXT_MAX || typed.text.chars().any(char::is_control) {
        let why = say!("showcase.bad_text", most = texts::count(BUILD_TEXT_MAX));
        return Err(Said::bad(400, why));
    }
    if !agrees {
        let why = t!("showcase.must_agree");
        return Err(Said::bad(400, why));
    }
    let broke = || Said::bad(503, t!("why.server_failed"));
    let builds = builds_of(shared, account).await.ok_or_else(broke)?;
    let Some(mine) = builds.into_iter().find(|mine| mine.key == typed.build) else {
        return Err(Said::bad(400, t!("showcase.choose")));
    };
    let now = Instant::now();
    if web.builds.full(client, now) {
        let why = t!("showcase.too_many_builds");
        return Err(Said::bad(429, why));
    }
    web.builds.note(client, now);
    let sent = submit(
        shared,
        account,
        mine,
        typed.title.clone(),
        typed.text.clone(),
    )
    .await;
    match sent {
        Ok(_) => Ok(format!("{SEND}?done=sent")),
        Err(Refused::Failed) => Err(broke()),
        Err(Refused::Empty) => Err(Said::bad(400, t!("showcase.nothing_saved"))),
        Err(Refused::Store(refused)) => Err(match refused {
            Submitted::Closed => Said::bad(409, t!("showcase.no_open")),
            Submitted::Already => Said::bad(409, t!("showcase.already")),
            Submitted::ClubHasOne => Said::bad(409, t!("showcase.club_has_one")),
            Submitted::Full => Said::bad(503, t!("showcase.full")),
            Submitted::KeptOut | Submitted::Filed(_) => Said::bad(403, t!("showcase.kept_out")),
        }),
    }
}

/// The number of a build a form named.
fn number(typed: &str) -> Result<i64, Said> {
    let read = typed.parse();
    read.map_err(|_| Said::bad(400, t!("showcase.no_build_that")))
}

async fn vote(
    shared: &Shared,
    web: &Web,
    client: IpAddr,
    account: AccountId,
    typed: &str,
) -> Result<String, Said> {
    let id = number(typed)?;
    let now = Instant::now();
    if web.votes.full(client, now) {
        let why = t!("showcase.too_many_votes");
        return Err(Said::bad(429, why));
    }
    web.votes.note(client, now);
    let own = || Said::bad(403, t!("showcase.own"));
    let broke = || Said::bad(503, t!("why.server_failed"));
    let played = played().ok_or_else(broke)?;
    let entry = shared
        .store
        .call(move |store| store.showcase().shown_one(id))
        .await;
    let Ok(Ok(entry)) = entry else {
        return Err(broke());
    };
    if entry.is_some_and(|entry| belongs_to(shared, account, &entry.build)) {
        return Err(own());
    }
    let voted = shared
        .store
        .call(move |store| store.showcase().vote(account, id, played, now_ms()))
        .await;
    match voted {
        Ok(Ok(Voted::Cast)) => Ok(format!("{HOME}?done=voted")),
        Ok(Ok(Voted::Gone)) => Err(Said::bad(404, t!("showcase.cannot_vote_for"))),
        Ok(Ok(Voted::Own)) => Err(own()),
        Ok(Ok(Voted::TooNew(minutes))) => Err(Said::bad(
            403,
            say!("showcase.too_new", time = long(minutes)),
        )),
        Ok(Ok(Voted::KeptOut)) => Err(Said::bad(403, t!("showcase.no_vote"))),
        _ => Err(broke()),
    }
}

async fn withdraw(shared: &Shared, account: AccountId, typed: &str) -> Result<String, Said> {
    let id = number(typed)?;
    let gone = shared
        .store
        .call(move |store| store.showcase().withdraw(account, id))
        .await;
    match gone {
        Ok(Ok(true)) => Ok(format!("{SEND}?done=withdrawn")),
        Ok(Ok(false)) => Err(Said::bad(404, t!("showcase.gone"))),
        _ => Err(Said::bad(503, t!("why.server_failed"))),
    }
}

/// The front page's part with the winners of the last round that is over; empty without any.
pub(in crate::web) async fn front(shared: &Shared) -> String {
    if !shown(shared, HOME) {
        return String::new();
    }
    let read = shared
        .store
        .call(|store| {
            let showcase = store.showcase();
            let rounds = showcase.rounds()?;
            let Some(last) = rounds.into_iter().find(|round| round.closed_at.is_some()) else {
                return Ok::<_, StoreError>(None);
            };
            let entries = showcase.shown(last.id)?;
            Ok(Some((last, entries)))
        })
        .await;
    let Ok(Ok(Some((round, entries)))) = read else {
        return String::new();
    };
    let nobody = HashSet::new();
    let won: String = entries
        .iter()
        .filter(|entry| entry.place.is_some())
        .take(FEW)
        .map(|entry| {
            format!(
                "<li>{}<h3>{}</h3><p class=\"kind\">{}{}</p><p class=\"hint\">{}</p></li>",
                image(entry),
                escape(&entry.title),
                placed(entry),
                votes(entry),
                whose(entry, &nobody, &nobody)
            )
        })
        .collect();
    if won.is_empty() {
        return won;
    }
    format!(
        "<section id=\"showcase\"><h2><a href=\"{HOME}?round={}\">{}</a></h2>\
<ul class=\"builds\">{won}</ul></section>",
        round.id,
        t!("showcase.named", round = round.title)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> Entry {
        Entry {
            id: 4,
            round: 1,
            account: AccountId(9),
            name: "Zq_Ann".to_owned(),
            build: Build::Club(None, "Zq <i>".to_owned()),
            title: "Zq <b>".to_owned(),
            text: "a & b".to_owned(),
            state: EntryState::Shown,
            reason: None,
            submitted_at: 0,
            votes: 1,
            place: Some(2),
        }
    }

    #[test]
    fn what_players_wrote_is_no_html() {
        let round = Round {
            id: 1,
            title: "Zq".to_owned(),
            minutes: 300,
            winners: 3,
            opened_at: 0,
            closed_at: None,
            shown: 1,
            waiting: 0,
            votes: 1,
        };
        let looks = Looks {
            players: HashSet::from([9]),
            clubs: HashSet::new(),
            visitor: None,
            voted: None,
            own: HashSet::new(),
        };
        let shown = card(&entry(), &round, &looks);
        for part in [
            "Zq &lt;b&gt;",
            "a &amp; b",
            "Club world of Zq &lt;i&gt;, sent by <a href=\"/players/Zq_Ann\">",
            "Place 2",
            "1 vote<",
            "Sign in to vote",
        ] {
            assert!(shown.contains(part), "{part}: {shown}");
        }
        assert!(!shown.contains("<b>") && !shown.contains("<i>"));
        assert!(stands(&round).contains("played for 5 hours"));
        assert_eq!((long(60), long(90)), ("1 hour".into(), "90 minutes".into()));
    }
}
