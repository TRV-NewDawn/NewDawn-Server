//! `/news`, each post at `/news/{id}` and all as RSS at `/news.rss`: what an admin wrote (`news.save`). They show
//! with the API off too.

use libretrv_admin::http::{Cache, Response};
use serde_json::Value;
use time::format_description::well_known::Rfc2822;

use super::{Ask, Page, items, moment, pager, text, time_in};
use crate::server::Shared;
use crate::texts::{self, say, t};
use crate::web::api::{news, post};
use crate::web::form::Form;
use crate::web::page::escape;
use crate::web::pages;

const PER_PAGE: usize = 20;

/// The posts of the feed.
const FEED: usize = 30;

/// What the head of these pages says of the feed.
pub(super) fn head() -> String {
    let title = t!("open.news");
    format!(
        "<link rel=\"alternate\" type=\"application/rss+xml\" title=\"{title}\" href=\"/news.rss\">"
    )
}

pub(super) fn list(ask: &Ask<'_>) -> Result<Page, Response> {
    let query = format!("per_page={PER_PAGE}&page={}", ask.page()?);
    let found = news(ask.shared, &Form::parse(query.as_bytes()))?;
    Ok(list_view(&found, ask.shared.auth.public_url.is_some()))
}

pub(super) fn list_view(found: &Value, feed: bool) -> Page {
    let posts = items(found, "items").iter().map(|post| {
        format!(
            "<li><h2><a href=\"/news/{}\">{}</a></h2><p class=\"kind\">{}</p><p>{}</p></li>",
            post["id"],
            text(&post["title"]),
            about(post),
            text(&post["summary"])
        )
    });
    let posts: String = posts.collect();
    let list = match posts.is_empty() {
        true => format!("<p>{t_none}</p>", t_none = t!("news.none")),
        false => format!("<ul class=\"news\">{posts}</ul>"),
    };
    let feed = match feed {
        true => format!("<p><a href=\"/news.rss\">{}</a></p>", t!("news.follow")),
        false => String::new(),
    };
    Page {
        title: t!("open.news").to_owned(),
        lead: t!("news.lead").to_owned(),
        main: format!(
            "<section>{list}{}</section>{feed}",
            pager("/news?page=", found)
        ),
    }
}

pub(super) fn page(ask: &Ask<'_>, id: &str) -> Result<Page, Response> {
    Ok(view(&post(ask.shared, id)?))
}

pub(super) fn view(post: &Value) -> Page {
    let changed = time_in(&post["changed_at"]);
    let changed = changed.map(|at| {
        format!(
            "<p class=\"hint\">{}</p>",
            t!("news.changed", when = moment(at))
        )
    });
    Page {
        title: text(&post["title"]).into(),
        lead: about(post),
        main: format!(
            "{}{}<p><a href=\"/news\">{t_all}</a></p>",
            pages::html(post["text"].as_str().unwrap_or_default()),
            changed.unwrap_or_default(),
            t_all = t!("news.all")
        ),
    }
}

fn about(post: &Value) -> String {
    let at = time_in(&post["posted_at"]).map(moment);
    let at = at.unwrap_or_default();
    match post["kind"].as_str() {
        Some("patch_notes") => t!("news.patch_notes_of", at),
        _ => t!("news.news_of", at),
    }
    .into()
}

/// `/news.rss`, for a site that knows its own address.
pub(super) fn feed(shared: &Shared) -> Response {
    let Some(site) = shared.auth.public_url.as_deref() else {
        return Response::text(
            404,
            "this server has no feed, as it does not know its own address",
        );
    };
    let posts = shared.moderation.site().news;
    let posts: Vec<Value> = posts
        .iter()
        .take(FEED)
        .map(|post| serde_json::to_value(post).unwrap_or_default())
        .collect();
    let feed = texts::speak(shared.own_language(), || {
        rss(site, &shared.auth.name, &posts)
    });
    Response::new(200, "application/rss+xml; charset=utf-8", feed).with_cache(Cache::Minute)
}

fn rss(site: &str, server: &str, posts: &[Value]) -> String {
    let posts: String = posts
        .iter()
        .map(|post| {
            let address = format!("{site}/news/{}", post["number"]);
            // An address of the site's own starts with a slash, and a quote in the text is escaped.
            let html = pages::html(post["text"].as_str().unwrap_or_default());
            let html = html.replace("href=\"/", &format!("href=\"{site}/"));
            let posted = time_in(&post["posted_at"]).and_then(|at| at.format(&Rfc2822).ok());
            format!(
                "<item><title>{}</title><link>{address}</link><guid>{address}</guid>\
<pubDate>{}</pubDate><description>{}</description></item>\n",
                xml(post["title"].as_str().unwrap_or_default()),
                posted.unwrap_or_default(),
                xml(&html)
            )
        })
        .collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\"><channel><title>{}</title>\
<link>{site}/news</link><description>{t_lead}</description>\n{posts}</channel></rss>\n",
        xml(&say!("news.feed", server = server)),
        t_lead = t!("news.lead")
    )
}

/// `text` for XML, which has no place for two characters that a post may hold.
fn xml(text: &str) -> String {
    escape(&text.replace(['\u{fffe}', '\u{ffff}'], "")).into()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_post_is_escaped_on_its_page_and_in_the_feed() {
        let post = json!({
            "id": 4, "number": 4, "kind": "patch_notes", "title": "<b>Zq</b>",
            "text": "# New\n[Join](/join) <i>now</i>\u{ffff}", "posted_at": "2026-12-25T10:00:00Z",
        });
        let page = view(&post);
        assert_eq!(page.title, "&lt;b&gt;Zq&lt;/b&gt;");
        assert!(page.lead.starts_with("Patch notes, <time"));
        assert!(
            page.main
                .contains("<a href=\"/join\">Join</a> &lt;i&gt;now")
        );
        let feed = rss("https://trv.example.org", "Zq & co", &[post]);
        for part in [
            "<title>Zq &amp; co: news</title>",
            "<title>&lt;b&gt;Zq&lt;/b&gt;</title>",
            "<link>https://trv.example.org/news/4</link>",
            "<pubDate>Fri, 25 Dec 2026 10:00:00 +0000</pubDate>",
            "&lt;a href=&quot;https://trv.example.org/join&quot;&gt;Join",
            "&amp;lt;i&amp;gt;now",
        ] {
            assert!(feed.contains(part), "{part} in {feed}");
        }
        assert!(!feed.contains('\u{ffff}'));
    }
}
