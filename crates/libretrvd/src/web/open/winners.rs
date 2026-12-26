//! `/winners`: who won the contests on the leaderboards, and the hall of fame.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use libretrv_admin::http::Response;
use serde_json::Value;

use super::{Ask, Page, ids, items, moment, number, pager, player, text, time_in};
use crate::server::Shared;
use crate::texts::{many, t};

const CONTESTS: usize = 20;
const PER_PAGE: usize = 50;

/// The links between these pages, `here` marked.
fn tabs(here: &str) -> String {
    let link = |path: &str, words: &str| {
        let here = match path == here {
            true => " aria-current=\"page\"",
            false => "",
        };
        format!("<li><a href=\"{path}\"{here}>{words}</a></li>")
    };
    format!(
        "<nav class=\"tabs\" aria-label=\"{t_winners}\"><ul>{}{}</ul></nav>",
        link("/winners", t!("winners.contests")),
        link("/winners/hall", t!("winners.hall")),
        t_winners = t!("open.winners")
    )
}

/// How often the contests that ended are looked for.
const EVERY: Duration = Duration::from_secs(600);

pub(super) fn serve(shared: &Arc<Shared>) {
    super::keep(shared, "/winners", EVERY, |store, host| {
        host.keep_podiums(store);
        Ok(())
    });
}

/// Every ended contest with its first three.
pub(super) async fn past(ask: &Ask<'_>) -> Result<Page, Response> {
    let query = format!("per_page={CONTESTS}&page={}", ask.page()?);
    let found = ask.read(&["winners", "past"], &query).await?;
    let last = ask.read(&["winners"], "").await?;
    let contests = items(&found, "items").iter();
    let won = contests.flat_map(|contest| items(contest, "winners"));
    let linked = ask.linked(ids(won), false).await?;
    Ok(past_view(&found, &last, &linked))
}

/// The past contests of `found`, those of `last` with a link to all their winners.
pub(super) fn past_view(found: &Value, last: &Value, linked: &HashSet<i64>) -> Page {
    let whole = |contest: &Value| {
        let same = |one: &&Value| {
            one["board"] == contest["board"] && one["ended_at"] == contest["ended_at"]
        };
        let total = items(last, "contests").iter().find(same)?["total"].as_u64()?;
        let more = total > items(contest, "winners").len() as u64;
        more.then(|| {
            format!(
                "<p><a href=\"/winners/{}\">{}</a></p>",
                contest["board"],
                many!(total, "winners.all")
            )
        })
    };
    let contests = items(found, "items").iter().map(|contest| {
        let when = time_in(&contest["ended_at"])
            .map(moment)
            .unwrap_or_default();
        let ended = match contest["period"].as_str() {
            Some("daily") => t!("winners.daily_ended", when),
            _ => t!("winners.weekly_ended", when),
        };
        let won = items(contest, "winners").iter().map(|winner| {
            format!(
                "<li><span class=\"place\">{}</span> {} <span class=\"score\">{}</span></li>",
                place(&winner["rank"]),
                player(winner, linked),
                number(&winner["score"])
            )
        });
        format!(
            "<li><h3>{}</h3><p class=\"kind\">{ended}</p><ol class=\"podium\">{}</ol>{}</li>",
            text(&contest["name"]),
            won.collect::<String>(),
            whole(contest).unwrap_or_default()
        )
    });
    let contests: String = contests.collect();
    let list = match contests.is_empty() {
        true => format!("<p>{t_none}</p>", t_none = t!("winners.none")),
        false => format!("<ul class=\"contests\">{contests}</ul>"),
    };
    Page {
        title: t!("open.winners").to_owned(),
        lead: t!("winners.lead").to_owned(),
        main: format!(
            "{}<section><h2>{t_contests}</h2>{list}{}</section>",
            tabs("/winners"),
            pager("/winners?page=", found),
            t_contests = t!("winners.contests")
        ),
    }
}

/// How often each player came first, second and third.
pub(super) async fn hall(ask: &Ask<'_>) -> Result<Page, Response> {
    let query = format!("per_page={PER_PAGE}&page={}", ask.page()?);
    let found = ask.read(&["winners", "hall"], &query).await?;
    let linked = ask.linked(ids(items(&found, "items")), false).await?;
    Ok(hall_view(&found, &linked))
}

pub(super) fn hall_view(found: &Value, linked: &HashSet<i64>) -> Page {
    let rows = items(found, "items").iter().map(|row| {
        format!(
            "<tr><td data-label=\"{t_player}\">{}</td><td class=\"end\" data-label=\"{t_first}\">{}</td>\
<td class=\"end\" data-label=\"{t_second}\">{}</td><td class=\"end\" data-label=\"{t_third}\">{}</td></tr>",
            player(row, linked),
            number(&row["first"]),
            number(&row["second"]),
            number(&row["third"]), t_first = t!("winners.first"), t_second = t!("winners.second"), t_third = t!("winners.third"), t_player = t!("common.player"))
    });
    let rows: String = rows.collect();
    let since = time_in(&found["since"]);
    let since = since.map(|at| format!("<p>{}</p>", t!("winners.since", when = moment(at))));
    let table = match rows.is_empty() {
        true => format!("<p>{t_none}</p>", t_none = t!("winners.none")),
        false => format!(
            "{}<table><thead><tr><th scope=\"col\">{t_player}</th><th scope=\"col\" class=\"end\">{t_first}</th>\
<th scope=\"col\" class=\"end\">{t_second}</th><th scope=\"col\" class=\"end\">{t_third}</th></tr></thead>\
<tbody>{rows}</tbody></table>",
            since.unwrap_or_default(),
            t_first = t!("winners.first"),
            t_second = t!("winners.second"),
            t_third = t!("winners.third"),
            t_player = t!("common.player")
        ),
    };
    Page {
        title: t!("winners.hall").to_owned(),
        lead: t!("winners.hall_lead").to_owned(),
        main: format!(
            "{}<section><h2>{t_most}</h2>{table}{}</section>",
            tabs("/winners/hall"),
            pager("/winners/hall?page=", found),
            t_most = t!("winners.most")
        ),
    }
}

/// All winners of a contest that ended last.
pub(super) async fn page(ask: &Ask<'_>, board: &str) -> Result<Page, Response> {
    if board.parse::<i64>().is_err() {
        return Err(Response::text(404, "no such contest ended last"));
    }
    let query = format!("per_page={PER_PAGE}&page={}", ask.page()?);
    let found = ask.read(&["winners", board], &query).await?;
    let linked = ask.linked(ids(items(&found, "items")), false).await?;
    let contest = &found["contest"];
    let rows = items(&found, "items").iter().map(|row| {
        format!(
            "<tr><td data-label=\"{t_place}\">{}</td><td data-label=\"{t_player}\">{}</td>\
<td class=\"end\" data-label=\"{t_score}\">{}</td></tr>",
            number(&row["rank"]),
            player(row, &linked),
            number(&row["score"]),
            t_player = t!("common.player"),
            t_place = t!("common.place"),
            t_score = t!("common.score")
        )
    });
    let ended = time_in(&contest["ended_at"])
        .map(moment)
        .unwrap_or_default();
    Ok(Page {
        title: text(&contest["name"]).into(),
        lead: t!("winners.everyone", when = ended).into(),
        main: format!(
            "{}<section><table><thead><tr><th scope=\"col\">{t_place}</th><th scope=\"col\">{t_player}</th>\
<th scope=\"col\" class=\"end\">{t_score}</th></tr></thead><tbody>{}</tbody></table>{}</section>",
            tabs(""),
            rows.collect::<String>(),
            pager(&format!("/winners/{}?page=", contest["board"]), &found),
            t_player = t!("common.player"),
            t_place = t!("common.place"),
            t_score = t!("common.score")
        ),
    })
}

fn place(rank: &Value) -> &'static str {
    match rank.as_u64() {
        Some(1) => t!("winners.place_1"),
        Some(2) => t!("winners.place_2"),
        _ => t!("winners.place_3"),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn past_contests_link_to_all_winners_while_those_are_kept() {
        let winner = json!({"rank": 1, "id": 4, "name": "Zq", "score": 9.0});
        let contest = |ended: &str| json!({"board": 7, "name": "<Zq>", "period": "daily", "ended_at": ended, "winners": [winner]});
        let items = [
            contest("2026-12-25T11:00:00Z"),
            contest("2026-12-24T11:00:00Z"),
        ];
        let found = json!({"page": 1, "per_page": 20, "total": 2, "items": items});
        let last =
            json!({"contests": [{"board": 7, "ended_at": "2026-12-25T11:00:00Z", "total": 1200}]});
        let page = past_view(&found, &last, &HashSet::new());
        assert_eq!(page.main.matches("All 1,200 winners").count(), 1);
        assert_eq!(page.main.matches("&lt;Zq&gt;").count(), 2);
    }
}
