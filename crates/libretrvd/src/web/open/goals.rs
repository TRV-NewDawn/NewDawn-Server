//! `/goals`: what all players work toward together (`crate::goals`). It shows with the API off too.

use libretrv_admin::goals::GoalState;
use libretrv_store::goals::Goal;
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::{Ask, Page, moment};
use crate::goals::{percent, state, unit};
use crate::schedule::now_ms;
use crate::server::Shared;
use crate::web::page::{escape, grouped};

/// The goals that are over which the page shows.
const PAST: usize = 20;
/// The goals the launcher and the front page show.
const FEW: usize = 3;

fn time_at(ms: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000)).ok()
}

/// `goal` for the API.
pub(in crate::web) fn told(goal: &Goal, now: i64) -> Value {
    let of = &goal.goal;
    let at = |ms: i64| time_at(ms).and_then(|at| at.format(&Rfc3339).ok());
    let gift = of.gift.as_ref().map(|_| match of.for_all {
        true => "everyone",
        false => "participants",
    });
    json!({
        "id": goal.id,
        "title": of.title,
        "text": of.text,
        "counts": of.counts,
        "unit": unit(goal),
        "target": of.target,
        "counted": goal.counted,
        "percent": percent(goal),
        "state": state(goal, now),
        "starts_at": at(of.starts_at),
        "ends_at": at(of.ends_at),
        "reached_at": goal.reached_at.and_then(at),
        "players": goal.players,
        "gift": gift,
        "least": of.least,
    })
}

/// The goals that run, the one that ends first first.
fn running(shared: &Shared, now: i64) -> Vec<Goal> {
    let goals = shared.goals.all();
    let mut running: Vec<Goal> = goals
        .iter()
        .filter(|goal| state(goal, now) == GoalState::Running)
        .cloned()
        .collect();
    running.sort_by_key(|goal| (goal.goal.ends_at, goal.id));
    running
}

/// What `/launcher.json` tells of the goals that run; `site` is this site's address.
pub(in crate::web) fn for_launcher(shared: &Shared, site: &str) -> Vec<Value> {
    if !super::shown(shared, "/goals") {
        return Vec::new();
    }
    let now = now_ms();
    let few = running(shared, now).into_iter().take(FEW);
    few.map(|goal| {
        let told = told(&goal, now);
        json!({
            "title": told["title"],
            "unit": told["unit"],
            "target": told["target"],
            "counted": told["counted"],
            "percent": told["percent"],
            "ends_at": told["ends_at"],
            "url": format!("{site}/goals"),
        })
    })
    .collect()
}

/// The front page's part with the goals that run; empty when none does.
pub(in crate::web) fn front(shared: &Shared) -> String {
    if !super::shown(shared, "/goals") {
        return String::new();
    }
    let now = now_ms();
    let few: String = running(shared, now)
        .iter()
        .take(FEW)
        .map(|goal| card(goal, now))
        .collect();
    if few.is_empty() {
        return few;
    }
    format!(
        "<section id=\"goals\"><h2><a href=\"/goals\">Community goals</a></h2><ul class=\"goals\">{few}</ul></section>"
    )
}

fn card(goal: &Goal, now: i64) -> String {
    let of = &goal.goal;
    let (title, percent) = (escape(&of.title), percent(goal));
    let when = |ms: i64| time_at(ms).map(moment).unwrap_or_default();
    let stands = match (state(goal, now), goal.reached_at) {
        (GoalState::Planned, _) => format!("Begins {}", when(of.starts_at)),
        (GoalState::Running, _) => format!("Ends {}", when(of.ends_at)),
        (GoalState::Reached, at) => format!("Reached {}", at.map(when).unwrap_or_default()),
        (GoalState::Ended, _) => format!("Not reached; ended {}", when(of.ends_at)),
    };
    let players = match goal.players {
        0 => String::new(),
        1 => "1 player took part. ".to_owned(),
        n => format!("{} players took part. ", grouped(n)),
    };
    let text = match of.text.is_empty() {
        true => String::new(),
        false => format!("<p>{}</p>", escape(&of.text)),
    };
    let gift = match (&of.gift, of.for_all) {
        (None, _) => String::new(),
        (Some(_), true) => "<p>Every player gets a gift when it is reached.</p>".to_owned(),
        (Some(_), false) => format!(
            "<p>Every player who adds {} or more gets a gift when it is reached.</p>",
            grouped(of.least)
        ),
    };
    format!(
        "<li id=\"goal-{}\"><h3>{title}</h3>{text}\
<div class=\"bar\" role=\"progressbar\" aria-label=\"{title}\" aria-valuemin=\"0\" aria-valuemax=\"100\" aria-valuenow=\"{percent}\">\
<div style=\"width:{percent}%\"></div></div>\
<p class=\"sum\"><b>{}</b> of {} {} ({percent}%)</p>{gift}<p class=\"hint\">{players}{stands}</p></li>",
        goal.id,
        grouped(goal.counted),
        grouped(of.target),
        unit(goal),
    )
}

pub(super) fn page(ask: &Ask<'_>) -> Page {
    view(&ask.shared.goals.all(), now_ms())
}

fn view(goals: &[Goal], now: i64) -> Page {
    let part = |title: &str, states: &[GoalState], most: usize| {
        let mut of: Vec<&Goal> = goals
            .iter()
            .filter(|goal| states.contains(&state(goal, now)))
            .collect();
        if states.contains(&GoalState::Running) || states.contains(&GoalState::Planned) {
            of.sort_by_key(|goal| (goal.goal.ends_at, goal.id));
        }
        let of: String = of
            .into_iter()
            .take(most)
            .map(|goal| card(goal, now))
            .collect();
        match of.is_empty() {
            true => of,
            false => format!("<section><h2>{title}</h2><ul class=\"goals\">{of}</ul></section>"),
        }
    };
    let mut main = part("Now", &[GoalState::Running], usize::MAX);
    main += &part("Next", &[GoalState::Planned], usize::MAX);
    main += &part("Past", &[GoalState::Reached, GoalState::Ended], PAST);
    if main.is_empty() {
        main = "<p>There is no goal yet.</p>".to_owned();
    }
    Page {
        title: "Community goals".to_owned(),
        lead: "What all players of this server work toward together.".to_owned(),
        main,
    }
}

#[cfg(test)]
mod tests {
    use libretrv_store::goals::NewGoal;

    use super::*;

    #[test]
    fn a_goal_shows_how_far_it_is_and_nothing_an_admin_wrote_as_html() {
        let mut goal = Goal {
            id: 3,
            goal: NewGoal {
                title: "Zq <b>".to_owned(),
                text: "a & b".to_owned(),
                counts: "ore".to_owned(),
                metrics: Vec::new(),
                target: 10_000_000,
                starts_at: 1_000,
                ends_at: 9_000,
                least: 5,
                gift: Some("{}".to_owned()),
                for_all: false,
            },
            counted: 2_599_999,
            players: 2,
            gifts: 0,
            reached_at: None,
            paid_at: None,
        };
        let shown = card(&goal, 2_000);
        for part in [
            "Zq &lt;b&gt;",
            "a &amp; b",
            "aria-valuenow=\"25\"",
            "<b>2,599,999</b> of 10,000,000 ore mined (25%)",
            "adds 5 or more",
            "Ends ",
        ] {
            assert!(shown.contains(part), "{part}: {shown}");
        }
        assert!(card(&goal, 9_000).contains("Not reached"));
        goal.reached_at = Some(5_000);
        goal.counted = 20_000_000;
        assert!(card(&goal, 9_000).contains("width:100%"));
        assert!(view(&[], 0).main.contains("no goal yet"));
    }
}
