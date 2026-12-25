//! The pages about the game that anyone may open. They show what the public API says ([`super::api::read`]), under
//! its switches and its rule of whom strangers see.

mod events;

use std::net::IpAddr;
use std::sync::Arc;

use libretrv_admin::ApiPart;
use libretrv_admin::http::{Cache, Method, Request, Response};
use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;
use tokio::time::Instant;

use super::form::Form;
use super::page::{HEAD, LINK_POLICY, SERVER, escape};
use super::{Web, api};
use crate::server::Shared;

/// Pages an address may open in a minute.
pub(super) const PER_MINUTE: usize = 60;

const STYLE: &str = concat!(include_str!("../page.css"), include_str!("open.css"));

/// The pages: the address each group starts at, its name, and the part of the API it shows.
const PAGES: [(&str, &str, ApiPart); 1] = [("/events", "Events", ApiPart::Events)];

/// A page, its text already HTML.
struct Page {
    title: String,
    /// The sentence under the title.
    lead: String,
    main: String,
}

/// A visitor's request for a page.
struct Ask<'a> {
    shared: &'a Arc<Shared>,
    web: &'a Web,
    client: IpAddr,
    query: Form,
}

impl Ask<'_> {
    async fn read(&self, parts: &[&str], query: &str) -> Result<Value, Response> {
        let query = Form::parse(query.as_bytes());
        api::read(self.shared, self.web, self.client, parts, &query).await
    }

    /// Which page of a list to show.
    fn page(&self) -> Result<usize, Response> {
        let read = match self.query.get("page") {
            None => Some(1),
            Some(typed) => typed.parse().ok().filter(|page| *page > 0),
        };
        read.ok_or_else(|| Response::text(400, "page is a number from 1"))
    }
}

/// The page at the path of `request`; `None` for a path that is not one of these.
pub(super) async fn route(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    request: &Request,
) -> Option<Response> {
    let path = request.path.as_str();
    if request.method != Method::Get {
        return None;
    }
    if path == "/times.js" {
        let script = Response::new(
            200,
            "text/javascript; charset=utf-8",
            include_str!("times.js"),
        );
        return Some(script.with_cache(Cache::Day));
    }
    let (home, _, _) = PAGES.into_iter().find(|(home, ..)| {
        let rest = path.strip_prefix(home);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })?;
    let taken = web.pages.take(client, PER_MINUTE, Instant::now());
    if !taken.passed {
        return Some(refused(shared, home, &api::past(taken)));
    }
    let ask = Ask {
        shared,
        web,
        client,
        query: Form::parse(request.query.as_deref().unwrap_or_default().as_bytes()),
    };
    let parts: Vec<&str> = path.split('/').skip(1).collect();
    let page = match parts[..] {
        ["events"] => events::page(&ask).await,
        _ => Err(Response::text(404, "there is no page at this address")),
    };
    Some(match page {
        Ok(page) => document(&nav(shared, Some(home)), &page, 200),
        Err(refusal) => refused(shared, home, &refusal),
    })
}

/// The links to the pages that are on, `here` marked; empty when none is.
pub(super) fn nav(shared: &Shared, here: Option<&str>) -> String {
    let on = |part: ApiPart| shared.api_on() && shared.api_part_on(part);
    let pages = PAGES.into_iter().filter(|(.., part)| on(*part));
    links(pages.map(|(path, name, _)| (path, name)), here)
}

fn links<'a>(pages: impl Iterator<Item = (&'a str, &'a str)>, here: Option<&str>) -> String {
    let links: String = pages
        .map(|(path, name)| {
            let current = match here {
                Some(here) if here == path => " aria-current=\"true\"",
                _ => "",
            };
            format!("<li><a href=\"{path}\"{current}>{name}</a></li>")
        })
        .collect();
    if links.is_empty() {
        return links;
    }
    format!("<nav class=\"pages\" aria-label=\"About the game\"><ul>{links}</ul></nav>")
}

fn document(nav: &str, page: &Page, status: u16) -> Response {
    let Page { title, lead, main } = page;
    let body = format!(
        "{HEAD}<title>{title}: {SERVER}</title><style>{STYLE}</style><script src=\"/times.js\" defer></script></head>\
<body class=\"open\"><a class=\"skip\" href=\"#main\">Skip to the page</a>\
<header class=\"board\"><div class=\"top\"><p class=\"brand\"><a href=\"/\">{SERVER}</a></p>\
<a href=\"/signin\">Sign in</a></div><h1>{title}</h1><p>{lead}</p></header>{nav}\
<main id=\"main\" tabindex=\"-1\">{main}</main></body></html>\n"
    );
    Response::new(status, "text/html; charset=utf-8", body).with_policy(LINK_POLICY)
}

/// The page in place of `refusal`, the API's or one in plain text.
fn refused(shared: &Shared, home: &str, refusal: &Response) -> Response {
    let read = serde_json::from_slice::<Value>(&refusal.body).ok();
    let read = read.and_then(|read| match read["error"].as_str() {
        Some("off") => Some("this server does not show this page".to_owned()),
        _ => read["message"].as_str().map(str::to_owned),
    });
    let why = read.unwrap_or_else(|| String::from_utf8_lossy(&refusal.body).into_owned());
    let title = match refusal.status {
        404 => "Page not found",
        500.. => "Something went wrong",
        _ => "That did not work",
    };
    let page = Page {
        title: title.to_owned(),
        lead: escape(&super::sentence(&why)),
        main: "<p><a href=\"/\">Go to the front page</a></p>".to_owned(),
    };
    let answer = document(&nav(shared, Some(home)), &page, refusal.status);
    let wait = refusal
        .headers
        .iter()
        .find(|(name, _)| *name == "Retry-After");
    match wait {
        Some((_, wait)) => answer.with_header("Retry-After", wait.clone()),
        None => answer,
    }
}

/// The text `value` holds, escaped; empty when it holds none.
fn text(value: &Value) -> String {
    escape(value.as_str().unwrap_or_default())
}

fn time_in(value: &Value) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(value.as_str()?, &Rfc3339).ok()
}

/// `at` in UTC, which `times.js` turns into the visitor's own time.
fn moment(at: OffsetDateTime) -> String {
    let at = at.to_offset(time::UtcOffset::UTC);
    let shown =
        format_description!("[day padding:none] [month repr:long] [year], [hour]:[minute] UTC");
    match (at.format(&Rfc3339), at.format(&shown)) {
        (Ok(machine), Ok(shown)) => {
            format!("<time class=\"at\" datetime=\"{machine}\">{shown}</time>")
        }
        _ => String::new(),
    }
}

/// The links to the pages of the list `found` before and after this one; `address` ends where the number goes.
fn pager(address: &str, found: &Value) -> String {
    let read = |name: &str| found[name].as_u64().unwrap_or_default();
    let (page, last) = (
        read("page"),
        read("total").div_ceil(read("per_page").max(1)).max(1),
    );
    if last == 1 && page == 1 {
        return String::new();
    }
    let link = |to: u64, rel: &str, words: &str| {
        format!("<a rel=\"{rel}\" href=\"{address}{to}\">{words}</a>")
    };
    let before = match page {
        0 | 1 => String::new(),
        page => link((page - 1).min(last), "prev", "Previous page"),
    };
    let after = match page < last {
        true => link(page + 1, "next", "Next page"),
        false => String::new(),
    };
    format!(
        "<nav class=\"pager\" aria-label=\"More of this list\">{before}<span>Page {page} of {last}</span>{after}</nav>"
    )
}
