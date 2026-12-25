//! `/leaderboards`: every leaderboard, and the places of one.

use std::collections::HashSet;

use libretrv_admin::http::Response;
use serde_json::Value;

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
        group("daily", "Daily", "They start again every day."),
        group("weekly", "Weekly", "They start again every week."),
        group("never", "All time", "They never start again."),
    ]
    .concat();
    Page {
        title: "Leaderboards".to_owned(),
        lead: "Who leads in the game, without the players who asked to be left off.".to_owned(),
        main: match main.is_empty() {
            true => "<p>The game keeps no leaderboards right now.</p>".to_owned(),
            false => main,
        },
    }
}

pub(super) fn name(board: &Value) -> String {
    match board["name"].as_str() {
        None | Some("") => format!("Leaderboard {}", board["id"]),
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
        if clubs { "Club" } else { "Player" },
        if timed { "Time" } else { "Score" },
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
            "<tr><td data-label=\"Place\">{}</td><td data-label=\"{who}\">{name}</td>\
<td class=\"end\" data-label=\"{what}\">{score}</td></tr>",
            number(&row["rank"])
        )
    });
    let rows: String = rows.collect();
    let path = format!("/leaderboards/{}", board["id"]);
    let period = match board["resets"].as_str() {
        Some("daily") => Some(("Today", "Yesterday")),
        Some("weekly") => Some(("This week", "Last week")),
        _ => None,
    };
    let periods = period.map(|(now, before)| {
        let link = |words: &str, query: &str, here: bool| {
            let here = if here { " aria-current=\"page\"" } else { "" };
            format!("<li><a href=\"{path}{query}\"{here}>{words}</a></li>")
        };
        format!(
            "<nav class=\"tabs\" aria-label=\"Period\"><ul>{}{}</ul></nav>",
            link(now, "", !last),
            link(before, "?period=last", last)
        )
    });
    let ends = time_in(&found["period_ends_at"]).map(|at| {
        let word = if last { "Ended" } else { "Starts again" };
        format!(
            "<p class=\"hint\">{word} {}. <span class=\"zone\"></span></p>",
            moment(at)
        )
    });
    let table = match rows.is_empty() {
        true => "<p>Nobody has a place here.</p>".to_owned(),
        false => format!(
            "<table><thead><tr><th scope=\"col\">Place</th><th scope=\"col\">{who}</th>\
<th scope=\"col\" class=\"end\">{what}</th></tr></thead><tbody>{rows}</tbody></table>"
        ),
    };
    let more = if last {
        "?period=last&amp;page="
    } else {
        "?page="
    };
    Page {
        title: name(board),
        lead: match timed {
            true => "The quickest clears, the best first.".to_owned(),
            false => format!("The {}s with the best scores.", who.to_lowercase()),
        },
        main: format!(
            "{}<section>{}{table}{}</section><p><a href=\"/leaderboards\">All leaderboards</a></p>",
            periods.unwrap_or_default(),
            ends.unwrap_or_default(),
            pager(&format!("{path}{more}"), found)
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
