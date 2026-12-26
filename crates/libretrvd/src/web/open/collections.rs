//! `/collections`: what the signed-in player has of each collection, what it lacks and where that comes from
//! (`crate::collection_tracker`). Nobody else sees it.

use std::fmt::Write as _;
use std::sync::Arc;

use libretrv_admin::CollectionKindName;
use libretrv_admin::http::{Request, Response};
use libretrv_store::AccountId;
use serde_json::json;

use super::{Ask, Page, nav, pager, personal, unfolded};
use crate::admin::Backend;
use crate::collection_tracker::{Book, Filter, Held, Kind, Origin, Row, Tracker, UNKNOWN, Way};
use crate::schedule::now_ms;
use crate::server::Shared;
use crate::web::account::visitor;
use crate::web::form::{Form, percent_encoded};
use crate::web::page::{self, escape, grouped};
use crate::web::{failed, sign_ups};

pub(in crate::web) const HOME: &str = "/collections";
pub(in crate::web) const PER_PAGE: usize = 50;
/// The longest name a search takes, in characters.
pub(in crate::web) const NAME_MAX: usize = 60;
/// The places an entry names; more are counted.
const PLACES: usize = 4;

/// What `account` has, with the book it is held against; `None` when either cannot be read.
pub(in crate::web) async fn read(
    shared: &Arc<Shared>,
    account: AccountId,
    only: Option<CollectionKindName>,
) -> Option<(Arc<Book>, Held)> {
    let book = Tracker::book(shared).await?;
    let backend = Backend::new(Arc::clone(shared));
    let held = backend.for_account(account, move |store, host| {
        Ok(host.held_of(store, account, only))
    });
    Some((book, held.await.ok()?))
}

/// The filter that `query` asks for, `book` naming the groups; else what is wrong with it.
pub(in crate::web) fn filter_of(query: &Form, book: &Book) -> Result<Filter, String> {
    let typed = |name: &str| query.get(name).filter(|typed| !typed.is_empty());
    let kind = typed("kind")
        .map(str::parse::<CollectionKindName>)
        .transpose();
    let kind = kind.map_err(|_| "kind is no collection".to_owned())?;
    let group = typed("group").map(str::parse::<usize>).transpose();
    let group = group.map_err(|_| "group is a number".to_owned())?;
    if let Some(group) = group {
        let of = kind.and_then(|kind| book.kind(kind));
        if of.is_none_or(|kind| group >= kind.groups.len()) {
            return Err("there is no such group in this collection".to_owned());
        }
    }
    let have = match typed("have") {
        None => None,
        Some("yes") => Some(true),
        Some("no") => Some(false),
        Some(_) => return Err("have is yes or no".to_owned()),
    };
    let name = query.text("name").trim().to_owned();
    if name.chars().count() > NAME_MAX {
        return Err(format!("a name has at most {NAME_MAX} characters"));
    }
    let from = typed("from").map(str::parse::<Origin>).transpose()?;
    Ok(Filter {
        kind,
        group,
        name,
        have,
        from,
    })
}

/// The collections as a player calls them.
pub(in crate::web) fn called(kind: CollectionKindName) -> &'static str {
    match kind {
        CollectionKindName::Recipe => "Recipes",
        CollectionKindName::Mount => "Mounts",
        CollectionKindName::Ally => "Allies",
        CollectionKindName::Magrider => "Mag riders",
        CollectionKindName::Flask => "Flasks",
        CollectionKindName::Wings => "Wings",
        CollectionKindName::Tome => "Tomes",
        CollectionKindName::Boat => "Boats",
        CollectionKindName::Sail => "Sails",
        CollectionKindName::FishingPole => "Fishing poles",
        CollectionKindName::Fish => "Fish",
        CollectionKindName::Emblem => "Emblems",
        CollectionKindName::Badge => "Badges",
        CollectionKindName::Aura => "Auras",
        CollectionKindName::Style => "Styles",
        CollectionKindName::Costume => "Costumes",
        CollectionKindName::SecondarySkin => "Secondary skins",
        CollectionKindName::GeodeCompanion => "Geode companions",
        CollectionKindName::Memento => "Mementos",
    }
}

pub(super) async fn page(
    ask: &Ask<'_>,
    request: &Request,
    path: &str,
) -> Result<Response, Response> {
    if !path.is_empty() {
        return Err(Response::text(404, "there is no page at this address"));
    }
    let Some(visitor) = visitor(ask.shared, request).await? else {
        let notice = page::whole(401, "Sign in first, then open your collections again.");
        return Ok(page::sign_in_page(&sign_ups(ask.shared), &notice));
    };
    let book = Tracker::book(ask.shared).await.ok_or_else(failed)?;
    let filter = filter_of(&ask.query, &book).map_err(|why| Response::text(400, why))?;
    let number = ask.page()?;
    let account = visitor.login.account;
    let (book, held) = read(ask.shared, account, filter.kind)
        .await
        .ok_or_else(failed)?;
    let page = view(&book, &held, &filter, number, now_ms());
    Ok(personal(&nav(ask.shared, Some(HOME)), &page, 200, true))
}

fn view(book: &Book, held: &Held, filter: &Filter, number: usize, now: i64) -> Page {
    let whole = *filter == Filter::default();
    let mut main = form(book, filter);
    if whole {
        main += &overview(book, held);
    } else {
        if let Some(kind) = filter.kind.and_then(|kind| book.kind(kind)) {
            main += &groups(kind, held, filter);
        }
        main += &list(&book.rows(held, filter, now), filter, number, now);
        let _ = write!(main, "<p><a href=\"{HOME}\">All collections</a></p>");
    }
    Page {
        title: match filter.kind {
            Some(kind) => called(kind).to_owned(),
            None => "Your collections".to_owned(),
        },
        lead: "What you have of each collection, what you lack and where it comes from. Only you see this page.".to_owned(),
        main,
    }
}

fn option(value: &str, words: &str, picked: bool) -> String {
    let picked = if picked { " selected" } else { "" };
    format!("<option value=\"{value}\"{picked}>{words}</option>")
}

fn form(book: &Book, filter: &Filter) -> String {
    let kinds = book.kinds.iter().map(|kind| {
        let picked = filter.kind == Some(kind.kind);
        option(kind.kind.as_str(), called(kind.kind), picked)
    });
    let ways = Way::ALL.into_iter().map(|way| {
        option(
            way.as_str(),
            way.label(),
            filter.from == Some(Origin::Way(way)),
        )
    });
    let have = [("yes", "What I have", true), ("no", "What I lack", false)];
    let have = have.map(|(value, words, have)| option(value, words, filter.have == Some(have)));
    format!(
        "<section><form class=\"sieve\" action=\"{HOME}\" role=\"search\">\
<div class=\"field\"><label for=\"name\">Name</label><input id=\"name\" name=\"name\" type=\"search\" value=\"{}\" maxlength=\"{NAME_MAX}\" autocomplete=\"off\"></div>\
<div class=\"field\"><label for=\"kind\">Collection</label><select id=\"kind\" name=\"kind\">{}{}</select></div>\
<div class=\"field\"><label for=\"have\">Show</label><select id=\"have\" name=\"have\">{}{}</select></div>\
<div class=\"field\"><label for=\"from\">Comes from</label><select id=\"from\" name=\"from\">{}{}{}</select></div>\
<button>Find</button></form></section>",
        escape(&filter.name),
        option("", "All", filter.kind.is_none()),
        kinds.collect::<String>(),
        option("", "All", filter.have.is_none()),
        have.concat(),
        option("", "Anywhere", filter.from.is_none()),
        ways.collect::<String>(),
        option(UNKNOWN, "Not known", filter.from == Some(Origin::Unknown)),
    )
}

fn count(have: usize, all: usize) -> String {
    let shown = |n: usize| grouped(i64::try_from(n).unwrap_or(i64::MAX));
    format!("{} of {}", shown(have), shown(all))
}

fn overview(book: &Book, held: &Held) -> String {
    let rows = book.kinds.iter().map(|kind| {
        let (have, all) = whole(kind, held);
        format!(
            "<tr><td data-label=\"Collection\"><a href=\"{HOME}?kind={}\">{}</a></td><td class=\"end\" data-label=\"You have\">{}</td></tr>",
            kind.kind,
            called(kind.kind),
            count(have, all)
        )
    });
    format!(
        "<section><h2>All collections</h2><table><thead><tr><th scope=\"col\">Collection</th>\
<th scope=\"col\" class=\"end\">You have</th></tr></thead><tbody>{}</tbody></table></section>",
        rows.collect::<String>()
    )
}

/// How many `held` has of `kind`, and how many there are.
pub(in crate::web) fn whole(kind: &Kind, held: &Held) -> (usize, usize) {
    let counts = kind.counts(held).into_iter();
    counts.fold((0, 0), |(have, all), one| (have + one.0, all + one.1))
}

/// A group's name in words: the game's files spell some as `DelveCreature`.
pub(in crate::web) fn group_name(name: &str) -> String {
    match name.contains(' ') {
        true => name.to_owned(),
        false => unfolded(name),
    }
}

fn groups(kind: &Kind, held: &Held, filter: &Filter) -> String {
    let rows = kind.groups.iter().zip(kind.counts(held)).enumerate();
    let rows = rows.map(|(at, (name, (have, all)))| {
        let current = match filter.group == Some(at) {
            true => " aria-current=\"true\"",
            false => "",
        };
        format!(
            "<li><a href=\"{HOME}?kind={}&amp;group={at}\"{current}>{}</a> <span class=\"kind\">{}</span></li>",
            kind.kind,
            escape(&group_name(name)),
            count(have, all)
        )
    });
    let (have, all) = whole(kind, held);
    let shown = filter.group.and_then(|at| kind.groups.get(at));
    let shown = shown.map(|name| format!(", showing {}", escape(&group_name(name))));
    format!(
        "<section><h2>Groups</h2><p>You have {}.</p><details class=\"change\"><summary>{} groups{}</summary><ul class=\"names\">{}</ul></details></section>",
        count(have, all),
        kind.groups.len(),
        shown.unwrap_or_default(),
        rows.collect::<String>()
    )
}

/// Where an entry comes from, in words.
fn places(row: &Row<'_>, now: i64) -> String {
    let named: Vec<String> = row
        .sources(now)
        .map(|source| match &source.from {
            None => source.way.label().to_owned(),
            Some(from) => format!("{}: {}", source.way.label(), escape(from)),
        })
        .collect();
    let mut shown = named.iter().take(PLACES).cloned().collect::<Vec<_>>();
    match named.len() {
        0 => return "Not known".to_owned(),
        all if all > PLACES => shown.push(format!("and {} more", all - PLACES)),
        _ => {}
    }
    shown.join("<br>")
}

fn list(rows: &[Row<'_>], filter: &Filter, number: usize, now: i64) -> String {
    let few = rows
        .iter()
        .skip((number - 1).saturating_mul(PER_PAGE))
        .take(PER_PAGE);
    let cells: String = few
        .map(|row| {
            let kind = match filter.kind {
                Some(_) => String::new(),
                None => format!("<td data-label=\"Collection\">{}</td>", called(row.kind.kind)),
            };
            format!(
                "<tr><td data-label=\"Name\">{}</td>{kind}<td data-label=\"Group\">{}</td><td data-label=\"You have it\">{}</td>\
<td data-label=\"Comes from\"><span>{}</span></td></tr>",
                escape(&row.entry.name),
                escape(&group_name(row.group())),
                if row.have { "Yes" } else { "No" },
                places(row, now)
            )
        })
        .collect();
    let table = match cells.is_empty() {
        true => "<p>Nothing fits this.</p>".to_owned(),
        false => format!(
            "<table><thead><tr><th scope=\"col\">Name</th>{}<th scope=\"col\">Group</th><th scope=\"col\">You have it</th>\
<th scope=\"col\">Comes from</th></tr></thead><tbody>{cells}</tbody></table>",
            match filter.kind {
                Some(_) => "",
                None => "<th scope=\"col\">Collection</th>",
            }
        ),
    };
    let found = json!({"page": number, "total": rows.len(), "per_page": PER_PAGE});
    format!(
        "<section><h2>{} found</h2>{table}{}</section>",
        grouped(i64::try_from(rows.len()).unwrap_or(i64::MAX)),
        pager(&address(filter), &found)
    )
}

/// The address of `filter`'s pages, up to the page's number.
fn address(filter: &Filter) -> String {
    let mut address = format!("{HOME}?");
    if let Some(kind) = filter.kind {
        let _ = write!(address, "kind={kind}&amp;");
    }
    if let Some(group) = filter.group {
        let _ = write!(address, "group={group}&amp;");
    }
    if !filter.name.is_empty() {
        let _ = write!(address, "name={}&amp;", percent_encoded(&filter.name));
    }
    if let Some(have) = filter.have {
        let _ = write!(address, "have={}&amp;", if have { "yes" } else { "no" });
    }
    match filter.from {
        Some(Origin::Way(way)) => {
            let _ = write!(address, "from={}&amp;", way.as_str());
        }
        Some(Origin::Unknown) => {
            let _ = write!(address, "from={UNKNOWN}&amp;");
        }
        None => {}
    }
    address + "page="
}
