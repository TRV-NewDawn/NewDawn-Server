//! `/players`: finds the players who show their profile to anyone, and shows one.

use libretrv_admin::http::Response;
use serde_json::Value;

use crate::texts::{Html, many, t};

use super::{Ask, Page, items, name_or, number, text};
use crate::web::form::percent_encoded;
use crate::web::page::escape;

pub(super) async fn search(ask: &Ask<'_>) -> Result<Page, Response> {
    let Some(name) = ask.query.get("name") else {
        return Ok(search_view(None, ""));
    };
    let query = format!("name={}", percent_encoded(name));
    match ask.read(&["players"], &query).await {
        Ok(found) => Ok(search_view(Some(items(&found, "items")), name)),
        Err(refusal) if refusal.status == 400 => {
            let why = t!("players.needs_three");
            Err(Response::text(400, why))
        }
        Err(refusal) => Err(refusal),
    }
}

pub(super) fn search_view(found: Option<&[Value]>, name: &str) -> Page {
    let list = found.map(|found| {
        let links: String = found
            .iter()
            .map(|player| {
                let name = player["name"].as_str().unwrap_or_default();
                format!(
                    "<li><a href=\"/players/{}\">{}</a></li>",
                    percent_encoded(name),
                    escape(name)
                )
            })
            .collect();
        match links.is_empty() {
            true => format!(
                "<section><h2>{t_found}</h2><p>{t_none}</p>\
</section>",
                t_none = t!("players.none"),
                t_found = t!("players.found")
            ),
            false => {
                format!(
                    "<section><h2>{t_found}</h2><ul class=\"names\">{links}</ul></section>",
                    t_found = t!("players.found")
                )
            }
        }
    });
    Page {
        title: t!("open.players").to_owned(),
        lead: t!("players.lead").to_owned(),
        main: format!(
            "<section><form class=\"find\" action=\"/players\" role=\"search\"><div class=\"field\">\
<label for=\"name\">{t_in_game_name}</label>\
<input id=\"name\" name=\"name\" type=\"search\" value=\"{}\" required minlength=\"3\" maxlength=\"40\" \
autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\" aria-describedby=\"name-hint\">\
<p class=\"hint\" id=\"name-hint\">{t_hint}</p></div><button>{t_find}</button></form></section>{}",
            escape(name),
            list.unwrap_or_default(),
            t_in_game_name = t!("common.in_game_name"),
            t_hint = t!("players.hint"),
            t_find = t!("common.find")
        ),
    }
}

pub(super) async fn page(ask: &Ask<'_>, name: &str) -> Result<Page, Response> {
    let hidden = |refusal: Response| match refusal.status {
        404 => Response::text(404, "no player with a public profile has that name"),
        _ => refusal,
    };
    let player = ask.read(&["players", name], "").await.map_err(hidden)?;
    let places = match ask.on("/leaderboards") {
        true => {
            let read = ask.read(&["players", name, "boards"], "").await;
            Some(read.map_err(hidden)?)
        }
        false => None,
    };
    let club = player["club"]["id"].as_i64().into_iter().collect();
    let linked = !ask.linked(club, true).await?.is_empty();
    Ok(view(&player, places.as_ref(), linked))
}

/// The profile `player`; its club has a page when `linked`.
pub(super) fn view(player: &Value, places: Option<&Value>, linked: bool) -> Page {
    let fact = |name: &str, value: String| match value.is_empty() {
        true => value,
        false => format!("<div><dt>{name}</dt><dd>{value}</dd></div>"),
    };
    let (mastery, club) = (&player["mastery"], &player["club"]);
    let club = match linked {
        true => format!(
            "<a href=\"/clubs/{}\">{}</a>",
            club["id"],
            text(&club["name"])
        ),
        false => text(&club["name"]).into(),
    };
    let worn: Vec<String> = items(player, "titles")
        .iter()
        .filter(|title| title["worn"] == true)
        .map(|title| name_or(title, "title").into())
        .collect();
    let facts = [
        fact(t!("players.power_rank"), number(&player["power_rank"])),
        fact(t!("players.mastery"), number(&mastery["trv"])),
        fact(t!("players.geode_mastery"), number(&mastery["geode"])),
        fact(t!("players.battle_mastery"), number(&mastery["battle"])),
        fact(t!("common.club"), club),
        fact(t!("players.wears"), worn.join(", ")),
    ];
    let main = [
        format!(
            "<section><h2>{t_overview}</h2><dl class=\"facts\">{}</dl></section>",
            facts.concat(),
            t_overview = t!("common.overview")
        ),
        classes(items(player, "classes")),
        places
            .map(|found| ranks(items(found, "places")))
            .unwrap_or_default(),
        collections(items(player, "collections")),
        named(t!("players.badges"), items(player, "badges"), "badge"),
        named(t!("players.titles"), items(player, "titles"), "title"),
    ];
    Page {
        title: text(&player["name"]).into(),
        lead: t!("players.lead_one").to_owned(),
        main: main.concat(),
    }
}

fn classes(classes: &[Value]) -> String {
    if classes.is_empty() {
        return String::new();
    }
    let mut classes: Vec<&Value> = classes.iter().collect();
    classes.sort_by_key(|class| std::cmp::Reverse(class["power_rank"].as_i64()));
    let rows = classes.iter().map(|class| {
        let rank = number(&class["power_rank"]);
        let rank = if rank.is_empty() { t!("players.no_rank") } else { &rank };
        format!(
            "<tr><td data-label=\"{t_class}\">{}</td><td class=\"end\" data-label=\"{t_level}\">{}</td>\
<td class=\"end\" data-label=\"{t_paragon}\">{}</td><td class=\"end\" data-label=\"{t_power_rank}\">{rank}</td></tr>",
            name_or(class, "class"),
            number(&class["level"]),
            number(&class["paragon"]), t_power_rank = t!("players.power_rank"), t_class = t!("players.class"), t_level = t!("common.level"), t_paragon = t!("players.paragon"))
    });
    format!(
        "<section><h2>{t_classes}</h2><table><thead><tr><th scope=\"col\">{t_class}</th><th scope=\"col\" class=\"end\">{t_level}</th>\
<th scope=\"col\" class=\"end\">{t_paragon}</th><th scope=\"col\" class=\"end\">{t_power_rank}</th></tr></thead>\
<tbody>{}</tbody></table></section>",
        rows.collect::<String>(),
        t_power_rank = t!("players.power_rank"),
        t_classes = t!("players.classes"),
        t_class = t!("players.class"),
        t_level = t!("common.level"),
        t_paragon = t!("players.paragon")
    )
}

fn ranks(places: &[Value]) -> String {
    if places.is_empty() {
        return format!(
            "<section><h2>{t_leaderboards}</h2><p>{t_no_place}</p></section>",
            t_no_place = t!("players.no_place"),
            t_leaderboards = t!("open.leaderboards")
        );
    }
    let mut places: Vec<&Value> = places.iter().collect();
    places.sort_by_key(|place| place["rank"].as_i64());
    let rows = places.iter().map(|place| {
        let board = &place["board"];
        let board = Html::made(format!(
            "<a href=\"/leaderboards/{}\">{}</a>",
            board["id"],
            super::boards::name(board)
        ));
        let board = match place["board"]["resets"].as_str() {
            Some("daily") => t!("players.board_today", board),
            Some("weekly") => t!("players.board_this_week", board),
            _ => t!("players.board_all_time", board),
        };
        format!(
            "<tr><td data-label=\"{t_leaderboard}\"><span>{board}</span></td>\
<td class=\"end\" data-label=\"{t_place}\">{}</td></tr>",
            number(&place["rank"]),
            t_leaderboard = t!("players.leaderboard"),
            t_place = t!("common.place")
        )
    });
    format!(
        "<section><h2>{t_leaderboards}</h2><table><thead><tr><th scope=\"col\">{t_leaderboard}</th>\
<th scope=\"col\" class=\"end\">{t_place}</th></tr></thead><tbody>{}</tbody></table></section>",
        rows.collect::<String>(),
        t_leaderboards = t!("open.leaderboards"),
        t_leaderboard = t!("players.leaderboard"),
        t_place = t!("common.place")
    )
}

/// How much of each collection the player has; never what.
fn collections(kinds: &[Value]) -> String {
    if kinds.is_empty() {
        return String::new();
    }
    let rows = kinds.iter().filter_map(|kind| {
        let name = kind["kind"].as_str()?.parse().ok()?;
        Some(format!(
            "<tr><td data-label=\"{t_collection}\">{}</td><td class=\"end\" data-label=\"{t_has}\">{}</td></tr>",
            super::collections::called(name),
            t!(
                "common.of",
                have = number(&kind["owned"]),
                all = number(&kind["total"])
            ),
            t_has = t!("players.has"), t_collection = t!("collections.collection")))
    });
    format!(
        "<section><h2>{t_collections}</h2><table><thead><tr><th scope=\"col\">{t_collection}</th>\
<th scope=\"col\" class=\"end\">{t_has}</th></tr></thead><tbody>{}</tbody></table></section>",
        rows.collect::<String>(),
        t_has = t!("players.has"),
        t_collections = t!("open.collections"),
        t_collection = t!("collections.collection")
    )
}

/// `held` as a list folded under how many there are.
fn named(heading: &str, held: &[Value], key: &str) -> String {
    if held.is_empty() {
        return String::new();
    }
    let names = held
        .iter()
        .map(|one| format!("<li>{}</li>", name_or(one, key)));
    format!(
        "<section><h2>{heading}</h2><details class=\"change\"><summary>{}</summary><ul class=\"names\">{}</ul>\
</details></section>",
        many!(held.len(), "players.show_all"),
        names.collect::<String>()
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::spoken;
    use super::*;

    #[test]
    fn a_profile_escapes_what_it_holds() {
        let player = json!({
            "id": 4, "name": "Zq<b>", "power_rank": 12_345, "mastery": {"trv": 300, "geode": 1, "battle": 1},
            "club": {"id": 9, "name": "<i>Crew"},
            "classes": [{"class": "LunarLancer", "name": null, "level": 30, "paragon": 2, "power_rank": null}],
            "badges": [{"badge": "DAYS_BADGE", "rank": 1, "name": null}],
            "titles": [{"title": "zq", "name": "the <u>Bold", "worn": true}],
        });
        let places =
            json!({"places": [{"board": {"id": 7, "name": "<s>", "resets": "daily"}, "rank": 2}]});
        let page = view(&player, Some(&places), true);
        for tag in ["<b>", "<i>", "<u>", "<s>"] {
            assert!(
                !page.main.contains(tag) && !page.title.contains(tag),
                "{tag}"
            );
        }
        for part in [
            "<dd>12,345</dd>",
            "<a href=\"/clubs/9\">",
            "Lunar Lancer",
            ">None</td>",
            "Days badge",
            "<a href=\"/leaderboards/7\">&lt;s&gt;</a>, today",
        ] {
            assert!(page.main.contains(part), "{part} in {}", page.main);
        }
        let page = view(&player, None, false);
        assert!(!page.main.contains("/clubs/") && !page.main.contains("Leaderboards"));
        assert_eq!(&*spoken("fast_fishing"), "Fast fishing");
    }
}
