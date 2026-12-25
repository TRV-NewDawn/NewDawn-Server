//! `/clubs`: the clubs, and one with the members whose profile is for anyone.

use libretrv_admin::ApiPart;
use libretrv_admin::http::Response;
use serde_json::Value;

use super::{Ask, Page, ids, items, number, pager, player, text};
use crate::web::form::percent_encoded;
use crate::web::page::escape;

const PER_PAGE: usize = 50;

pub(super) async fn list(ask: &Ask<'_>) -> Result<Page, Response> {
    let name = ask.query.text("name").trim().to_owned();
    let query = format!(
        "name={}&per_page={PER_PAGE}&page={}",
        percent_encoded(&name),
        ask.page()?
    );
    let found = ask.read(&["clubs"], &query).await?;
    Ok(list_view(&found, &name))
}

pub(super) fn list_view(found: &Value, name: &str) -> Page {
    let rows = items(found, "items").iter().map(|club| {
        format!(
            "<tr><td data-label=\"Club\"><a href=\"/clubs/{}\">{}</a></td>\
<td class=\"end\" data-label=\"Level\">{}</td><td class=\"end\" data-label=\"Members\">{}</td></tr>",
            club["id"],
            text(&club["name"]),
            number(&club["level"]),
            number(&club["members"])
        )
    });
    let rows: String = rows.collect();
    let table = match (rows.is_empty(), name.is_empty()) {
        (true, true) => "<p>There are no clubs to show here.</p>".to_owned(),
        (true, false) => "<p>No club has that in its name.</p>".to_owned(),
        _ => format!(
            "<table><thead><tr><th scope=\"col\">Club</th><th scope=\"col\" class=\"end\">Level</th>\
<th scope=\"col\" class=\"end\">Members</th></tr></thead><tbody>{rows}</tbody></table>"
        ),
    };
    let address = match name.is_empty() {
        true => "/clubs?page=".to_owned(),
        false => format!("/clubs?name={}&amp;page=", percent_encoded(name)),
    };
    Page {
        title: "Clubs".to_owned(),
        lead: "The clubs with a world of their own, the highest level first.".to_owned(),
        main: format!(
            "<section><form class=\"find\" action=\"/clubs\" role=\"search\"><div class=\"field\">\
<label for=\"name\">Club name</label><input id=\"name\" name=\"name\" type=\"search\" value=\"{}\" maxlength=\"60\" \
autocomplete=\"off\"></div><button>Find</button></form></section><section><h2>{}</h2>{table}{}</section>",
            escape(name),
            if name.is_empty() {
                "All clubs"
            } else {
                "Clubs found"
            },
            pager(&address, found)
        ),
    }
}

pub(super) async fn page(ask: &Ask<'_>, id: &str) -> Result<Page, Response> {
    let club = ask.read(&["clubs", id], "").await?;
    let linked = ask
        .linked(ids(items(&club, "public_members")), false)
        .await?;
    let members = items(&club, "public_members").iter();
    let rows = members.map(|member| {
        format!(
            "<tr><td data-label=\"Player\">{}</td><td data-label=\"Rank\">{}</td></tr>",
            player(member, &linked),
            text(&member["rank"])
        )
    });
    Ok(view(
        &club,
        &rows.collect::<String>(),
        ask.on(ApiPart::Players),
    ))
}

/// The club `club` with the rows of its members, who are left out when players have no pages.
pub(super) fn view(club: &Value, rows: &str, players: bool) -> Page {
    let message = match club["message"].as_str() {
        None | Some("") => String::new(),
        Some(_) => format!(
            "<section><h2>Message</h2><blockquote class=\"message\">{}</blockquote></section>",
            text(&club["message"])
        ),
    };
    let members = match (players, rows.is_empty()) {
        (false, _) => String::new(),
        (true, true) => {
            "<section><h2>Members</h2><p>No member shows their profile to anyone.</p></section>"
                .to_owned()
        }
        (true, false) => format!(
            "<section><h2>Members</h2><p>These members show their profile to anyone.</p>\
<table><thead><tr><th scope=\"col\">Player</th><th scope=\"col\">Rank</th></tr></thead><tbody>{rows}</tbody></table>\
</section>"
        ),
    };
    Page {
        title: text(&club["name"]),
        lead: "A club in the game.".to_owned(),
        main: format!(
            "<section><h2>Overview</h2><dl class=\"facts\"><div><dt>Level</dt><dd>{}</dd></div>\
<div><dt>Members</dt><dd>{}</dd></div></dl></section>{message}{members}\
<p><a href=\"/clubs\">All clubs</a></p>",
            number(&club["level"]),
            number(&club["members"])
        ),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_club_shows_its_message_as_text() {
        let club = json!({"id": 9, "name": "<b>Crew", "level": 12, "members": 3, "message": "<script>x</script>"});
        let page = view(&club, "", true);
        assert!(page.main.contains("&lt;script&gt;x") && !page.main.contains("<script"));
        assert_eq!(page.title, "&lt;b&gt;Crew");
        assert!(!view(&club, "", false).main.contains("Members</h2>"));
    }
}
