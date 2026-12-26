//! `/players`: finds the players who show their profile to anyone, and shows one.

use libretrv_admin::http::Response;
use serde_json::Value;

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
            let why = "a search needs the first 3 letters of a name, or more";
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
            true => "<section><h2>Players found</h2><p>No player with a public profile has a name that starts so.</p>\
</section>"
                .to_owned(),
            false => {
                format!("<section><h2>Players found</h2><ul class=\"names\">{links}</ul></section>")
            }
        }
    });
    Page {
        title: "Players".to_owned(),
        lead: "Find a player who shows their profile to anyone.".to_owned(),
        main: format!(
            "<section><form class=\"find\" action=\"/players\" role=\"search\"><div class=\"field\">\
<label for=\"name\">In-Game Name</label>\
<input id=\"name\" name=\"name\" type=\"search\" value=\"{}\" required minlength=\"3\" maxlength=\"40\" \
autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\" aria-describedby=\"name-hint\">\
<p class=\"hint\" id=\"name-hint\">The first 3 letters or more.</p></div><button>Find</button></form></section>{}",
            escape(name),
            list.unwrap_or_default()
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
        false => text(&club["name"]),
    };
    let worn: Vec<String> = items(player, "titles")
        .iter()
        .filter(|title| title["worn"] == true)
        .map(|title| name_or(title, "title"))
        .collect();
    let facts = [
        fact("Power rank", number(&player["power_rank"])),
        fact("Mastery", number(&mastery["trv"])),
        fact("Geode mastery", number(&mastery["geode"])),
        fact("Battle mastery", number(&mastery["battle"])),
        fact("Club", club),
        fact("Wears the title", worn.join(", ")),
    ];
    let main = [
        format!(
            "<section><h2>Overview</h2><dl class=\"facts\">{}</dl></section>",
            facts.concat()
        ),
        classes(items(player, "classes")),
        places
            .map(|found| ranks(items(found, "places")))
            .unwrap_or_default(),
        collections(items(player, "collections")),
        named("Badges", items(player, "badges"), "badge"),
        named("Titles", items(player, "titles"), "title"),
    ];
    Page {
        title: text(&player["name"]),
        lead: "What this player shows to anyone.".to_owned(),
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
        let rank = if rank.is_empty() { "None" } else { &rank };
        format!(
            "<tr><td data-label=\"Class\">{}</td><td class=\"end\" data-label=\"Level\">{}</td>\
<td class=\"end\" data-label=\"Paragon\">{}</td><td class=\"end\" data-label=\"Power rank\">{rank}</td></tr>",
            name_or(class, "class"),
            number(&class["level"]),
            number(&class["paragon"])
        )
    });
    format!(
        "<section><h2>Classes</h2><table><thead><tr><th scope=\"col\">Class</th><th scope=\"col\" class=\"end\">Level</th>\
<th scope=\"col\" class=\"end\">Paragon</th><th scope=\"col\" class=\"end\">Power rank</th></tr></thead>\
<tbody>{}</tbody></table></section>",
        rows.collect::<String>()
    )
}

fn ranks(places: &[Value]) -> String {
    if places.is_empty() {
        return "<section><h2>Leaderboards</h2><p>This player has no place on the leaderboards here.</p></section>"
            .to_owned();
    }
    let mut places: Vec<&Value> = places.iter().collect();
    places.sort_by_key(|place| place["rank"].as_i64());
    let rows = places.iter().map(|place| {
        let board = &place["board"];
        let period = match board["resets"].as_str() {
            Some("daily") => "today",
            Some("weekly") => "this week",
            _ => "all time",
        };
        format!(
            "<tr><td data-label=\"Leaderboard\"><span><a href=\"/leaderboards/{}\">{}</a>, {period}</span></td>\
<td class=\"end\" data-label=\"Place\">{}</td></tr>",
            board["id"],
            super::boards::name(board),
            number(&place["rank"])
        )
    });
    format!(
        "<section><h2>Leaderboards</h2><table><thead><tr><th scope=\"col\">Leaderboard</th>\
<th scope=\"col\" class=\"end\">Place</th></tr></thead><tbody>{}</tbody></table></section>",
        rows.collect::<String>()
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
            "<tr><td data-label=\"Collection\">{}</td><td class=\"end\" data-label=\"Has\">{} of {}</td></tr>",
            super::collections::called(name),
            number(&kind["owned"]),
            number(&kind["total"])
        ))
    });
    format!(
        "<section><h2>Collections</h2><table><thead><tr><th scope=\"col\">Collection</th>\
<th scope=\"col\" class=\"end\">Has</th></tr></thead><tbody>{}</tbody></table></section>",
        rows.collect::<String>()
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
        "<section><h2>{heading}</h2><details class=\"change\"><summary>Show all {}</summary><ul class=\"names\">{}</ul>\
</details></section>",
        held.len(),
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
        assert_eq!(spoken("fast_fishing"), "Fast fishing");
    }
}
