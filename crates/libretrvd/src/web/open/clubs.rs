//! `/clubs`: the clubs, and one with the members whose profile is for anyone.

use libretrv_admin::http::Response;
use serde_json::Value;

use crate::texts::t;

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
            "<tr><td data-label=\"{t_club}\"><a href=\"/clubs/{}\">{}</a></td>\
<td class=\"end\" data-label=\"{t_level}\">{}</td><td class=\"end\" data-label=\"{t_members}\">{}</td></tr>",
            club["id"],
            text(&club["name"]),
            number(&club["level"]),
            number(&club["members"]), t_club = t!("common.club"), t_level = t!("common.level"), t_members = t!("clubs.members"))
    });
    let rows: String = rows.collect();
    let table = match (rows.is_empty(), name.is_empty()) {
        (true, true) => format!("<p>{t_none}</p>", t_none = t!("clubs.none")),
        (true, false) => format!(
            "<p>{t_none_named}</p>",
            t_none_named = t!("clubs.none_named")
        ),
        _ => format!(
            "<table><thead><tr><th scope=\"col\">{t_club}</th><th scope=\"col\" class=\"end\">{t_level}</th>\
<th scope=\"col\" class=\"end\">{t_members}</th></tr></thead><tbody>{rows}</tbody></table>",
            t_club = t!("common.club"),
            t_level = t!("common.level"),
            t_members = t!("clubs.members")
        ),
    };
    let address = match name.is_empty() {
        true => "/clubs?page=".to_owned(),
        false => format!("/clubs?name={}&amp;page=", percent_encoded(name)),
    };
    Page {
        title: t!("open.clubs").to_owned(),
        lead: t!("clubs.lead").to_owned(),
        main: format!(
            "<section><form class=\"find\" action=\"/clubs\" role=\"search\"><div class=\"field\">\
<label for=\"name\">{t_name}</label><input id=\"name\" name=\"name\" type=\"search\" value=\"{}\" maxlength=\"60\" \
autocomplete=\"off\"></div><button>{t_find}</button></form></section><section><h2>{}</h2>{table}{}</section>",
            escape(name),
            if name.is_empty() {
                t!("clubs.all")
            } else {
                t!("clubs.found")
            },
            pager(&address, found),
            t_name = t!("clubs.name"),
            t_find = t!("common.find")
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
            "<tr><td data-label=\"{t_player}\">{}</td><td data-label=\"{t_rank}\">{}</td></tr>",
            player(member, &linked),
            text(&member["rank"]),
            t_player = t!("common.player"),
            t_rank = t!("clubs.rank")
        )
    });
    Ok(view(&club, &rows.collect::<String>(), ask.on("/players")))
}

/// The club `club` with the rows of its members, who are left out when players have no pages.
pub(super) fn view(club: &Value, rows: &str, players: bool) -> Page {
    let message = match club["message"].as_str() {
        None | Some("") => String::new(),
        Some(_) => format!(
            "<section><h2>{t_message}</h2><blockquote class=\"message\">{}</blockquote></section>",
            text(&club["message"]),
            t_message = t!("clubs.message")
        ),
    };
    let members = match (players, rows.is_empty()) {
        (false, _) => String::new(),
        (true, true) => {
            format!(
                "<section><h2>{t_members}</h2><p>{t_none_shows}</p></section>",
                t_none_shows = t!("clubs.none_shows"),
                t_members = t!("clubs.members")
            )
        }
        (true, false) => format!(
            "<section><h2>{t_members}</h2><p>{t_these_show}</p>\
<table><thead><tr><th scope=\"col\">{t_player}</th><th scope=\"col\">{t_rank}</th></tr></thead><tbody>{rows}</tbody></table>\
</section>",
            t_these_show = t!("clubs.these_show"),
            t_members = t!("clubs.members"),
            t_player = t!("common.player"),
            t_rank = t!("clubs.rank")
        ),
    };
    Page {
        title: text(&club["name"]).into(),
        lead: t!("clubs.lead_one").to_owned(),
        main: format!(
            "<section><h2>{t_overview}</h2><dl class=\"facts\"><div><dt>{t_level}</dt><dd>{}</dd></div>\
<div><dt>{t_members}</dt><dd>{}</dd></div></dl></section>{message}{members}\
<p><a href=\"/clubs\">{t_all}</a></p>",
            number(&club["level"]),
            number(&club["members"]),
            t_all = t!("clubs.all"),
            t_level = t!("common.level"),
            t_members = t!("clubs.members"),
            t_overview = t!("common.overview")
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
