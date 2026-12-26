//! `/leaderboards`: every leaderboard, and the places of one.

use std::collections::HashSet;

use libretrv_admin::http::Response;
use serde_json::Value;

use crate::texts::{Html, t};

use super::{Ask, Page, club, ids, items, moment, number, pager, player, text, time_in};

const PER_PAGE: usize = 50;

pub(super) async fn list(ask: &Ask<'_>) -> Result<Page, Response> {
    Ok(list_view(&ask.read(&["boards"], "").await?))
}

pub(super) fn list_view(found: &Value) -> Page {
    let boards = items(found, "boards");
    let group = |resets: &str, heading: &str, text: &str| {
        let links: String = boards
            .iter()
            .filter(|board| board["resets"] == resets)
            .map(|board| {
                format!(
                    "<li><a href=\"/leaderboards/{}\">{}</a></li>",
                    board["id"],
                    name(board)
                )
            })
            .collect();
        match links.is_empty() {
            true => links,
            false => format!(
                "<section><h2>{heading}</h2><p>{text}</p><ul class=\"names\">{links}</ul></section>"
            ),
        }
    };
    let main = [
        group("daily", t!("boards.daily"), t!("boards.daily_about")),
        group("weekly", t!("boards.weekly"), t!("boards.weekly_about")),
        group("never", t!("boards.all_time"), t!("boards.all_time_about")),
    ]
    .concat();
    Page {
        title: t!("open.leaderboards").to_owned(),
        lead: t!("boards.lead").to_owned(),
        main: match main.is_empty() {
            true => format!("<p>{t_none}</p>", t_none = t!("boards.none")),
            false => main,
        },
    }
}

pub(super) fn name(board: &Value) -> Html {
    match board["name"].as_str() {
        None | Some("") => t!("boards.numbered", number = board["id"].to_string()),
        Some(_) => text(&board["name"]),
    }
}

pub(super) async fn page(ask: &Ask<'_>, id: &str) -> Result<Page, Response> {
    let last = match ask.query.get("period") {
        None | Some("current") => false,
        Some("last") => true,
        Some(_) => return Err(Response::text(400, "period is current or last")),
    };
    let period = if last { "last" } else { "current" };
    let query = format!("period={period}&per_page={PER_PAGE}&page={}", ask.page()?);
    let found = ask.read(&["boards", id], &query).await?;
    let clubs = found["board"]["ranks"] == "clubs";
    let linked = ask.linked(ids(items(&found, "items")), clubs).await?;
    Ok(view(&found, last, &linked))
}

pub(super) fn view(found: &Value, last: bool, linked: &HashSet<i64>) -> Page {
    let board = &found["board"];
    let clubs = board["ranks"] == "clubs";
    let timed = board["lowest_first"] == true;
    let (who, what) = (
        if clubs {
            t!("common.club")
        } else {
            t!("common.player")
        },
        if timed {
            t!("common.time")
        } else {
            t!("common.score")
        },
    );
    let rows = items(found, "items").iter().map(|row| {
        let name = if clubs {
            club(row, linked)
        } else {
            player(row, linked)
        };
        let score = if timed {
            clock(&row["score"])
        } else {
            number(&row["score"])
        };
        format!(
            "<tr><td data-label=\"{t_place}\">{}</td><td data-label=\"{who}\">{name}</td>\
<td class=\"end\" data-label=\"{what}\">{score}</td></tr>",
            number(&row["rank"]),
            t_place = t!("common.place")
        )
    });
    let rows: String = rows.collect();
    let path = format!("/leaderboards/{}", board["id"]);
    let period = match board["resets"].as_str() {
        Some("daily") => Some((t!("boards.today"), t!("boards.yesterday"))),
        Some("weekly") => Some((t!("boards.this_week"), t!("boards.last_week"))),
        _ => None,
    };
    let periods = period.map(|(now, before)| {
        let link = |words: &str, query: &str, here: bool| {
            let here = if here { " aria-current=\"page\"" } else { "" };
            format!("<li><a href=\"{path}{query}\"{here}>{words}</a></li>")
        };
        format!(
            "<nav class=\"tabs\" aria-label=\"{t_period}\"><ul>{}{}</ul></nav>",
            link(now, "", !last),
            link(before, "?period=last", last),
            t_period = t!("boards.period")
        )
    });
    let ends = time_in(&found["period_ends_at"]).map(|at| {
        let said = match last {
            true => t!("boards.ended", when = moment(at)),
            false => t!("boards.starts_again", when = moment(at)),
        };
        format!("<p class=\"hint\">{said} <span class=\"zone\"></span></p>")
    });
    let table = match rows.is_empty() {
        true => format!("<p>{t_nobody}</p>", t_nobody = t!("boards.nobody")),
        false => format!(
            "<table><thead><tr><th scope=\"col\">{t_place}</th><th scope=\"col\">{who}</th>\
<th scope=\"col\" class=\"end\">{what}</th></tr></thead><tbody>{rows}</tbody></table>",
            t_place = t!("common.place")
        ),
    };
    let more = if last {
        "?period=last&amp;page="
    } else {
        "?page="
    };
    Page {
        title: name(board).into(),
        lead: match (timed, clubs) {
            (true, _) => t!("boards.quickest"),
            (false, true) => t!("boards.best_clubs"),
            (false, false) => t!("boards.best_players"),
        }
        .to_owned(),
        main: format!(
            "{}<section>{}{table}{}</section><p><a href=\"/leaderboards\">{t_all}</a></p>",
            periods.unwrap_or_default(),
            ends.unwrap_or_default(),
            pager(&format!("{path}{more}"), found),
            t_all = t!("boards.all")
        ),
    }
}

/// Seconds as minutes and seconds.
fn clock(seconds: &Value) -> String {
    let seconds = seconds.as_f64().unwrap_or_default().round() as i64;
    let (minutes, seconds) = (seconds.div_euclid(60), seconds.rem_euclid(60));
    match minutes {
        0..60 => format!("{minutes}:{seconds:02}"),
        _ => format!("{}:{:02}:{seconds:02}", minutes / 60, minutes % 60),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_board_reads_by_what_it_ranks() {
        let found = |ranks: &str, timed: bool, score: f64| {
            json!({
                "page": 1, "per_page": 50, "total": 1, "period_ends_at": "2026-12-28T11:00:00Z",
                "board": {"id": 7, "name": "<Zq>", "resets": "weekly", "ranks": ranks, "lowest_first": timed},
                "items": [{"position": 1, "rank": 1, "id": 4, "name": "Zq<b>", "score": score}],
            })
        };
        let linked = HashSet::from([4]);
        let page = view(&found("players", false, 12_345.9), false, &linked);
        assert_eq!(page.title, "&lt;Zq&gt;");
        assert!(
            page.main
                .contains("<a href=\"/players/Zq%3Cb%3E\">Zq&lt;b&gt;</a>")
        );
        assert!(page.main.contains(">12,345</td>"));
        let page = view(&found("players", true, 3_725.0), true, &HashSet::new());
        assert!(page.main.contains(">1:02:05</td>") && page.main.contains("Ended <time"));
        assert!(!page.main.contains("/players/"));
        let page = view(&found("clubs", false, 5.0), false, &linked);
        assert!(page.main.contains("<a href=\"/clubs/4\">"));
    }
}
