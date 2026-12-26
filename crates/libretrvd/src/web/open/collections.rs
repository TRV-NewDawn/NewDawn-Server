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
use crate::texts::{self, Html, many, t};
use crate::web::account::visitor;
use crate::web::form::{Form, percent_encoded};
use crate::web::page::{self, escape};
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
        CollectionKindName::Recipe => t!("kinds.recipe"),
        CollectionKindName::Mount => t!("kinds.mount"),
        CollectionKindName::Ally => t!("kinds.ally"),
        CollectionKindName::Magrider => t!("kinds.magrider"),
        CollectionKindName::Flask => t!("kinds.flask"),
        CollectionKindName::Wings => t!("kinds.wings"),
        CollectionKindName::Tome => t!("kinds.tome"),
        CollectionKindName::Boat => t!("kinds.boat"),
        CollectionKindName::Sail => t!("kinds.sail"),
        CollectionKindName::FishingPole => t!("kinds.fishing_pole"),
        CollectionKindName::Fish => t!("kinds.fish"),
        CollectionKindName::Emblem => t!("kinds.emblem"),
        CollectionKindName::Badge => t!("kinds.badge"),
        CollectionKindName::Aura => t!("kinds.aura"),
        CollectionKindName::Style => t!("kinds.style"),
        CollectionKindName::Costume => t!("kinds.costume"),
        CollectionKindName::SecondarySkin => t!("kinds.secondary_skin"),
        CollectionKindName::GeodeCompanion => t!("kinds.geode_companion"),
        CollectionKindName::Memento => t!("kinds.memento"),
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
        let notice = page::whole(401, t!("collections.sign_in"));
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
        let _ = write!(
            main,
            "<p><a href=\"{HOME}\">{t_all}</a></p>",
            t_all = t!("collections.all")
        );
    }
    Page {
        title: match filter.kind {
            Some(kind) => called(kind).to_owned(),
            None => t!("collections.yours").to_owned(),
        },
        lead: t!("collections.lead").to_owned(),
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
    let have = [
        ("yes", t!("collections.i_have"), true),
        ("no", t!("collections.i_lack"), false),
    ];
    let have = have.map(|(value, words, have)| option(value, words, filter.have == Some(have)));
    format!(
        "<section><form class=\"sieve\" action=\"{HOME}\" role=\"search\">\
<div class=\"field\"><label for=\"name\">{t_name}</label><input id=\"name\" name=\"name\" type=\"search\" value=\"{}\" maxlength=\"{NAME_MAX}\" autocomplete=\"off\"></div>\
<div class=\"field\"><label for=\"kind\">{t_collection}</label><select id=\"kind\" name=\"kind\">{}{}</select></div>\
<div class=\"field\"><label for=\"have\">{t_show}</label><select id=\"have\" name=\"have\">{}{}</select></div>\
<div class=\"field\"><label for=\"from\">{t_comes_from}</label><select id=\"from\" name=\"from\">{}{}{}</select></div>\
<button>{t_find}</button></form></section>",
        escape(&filter.name),
        option("", t!("collections.all_of_them"), filter.kind.is_none()),
        kinds.collect::<String>(),
        option("", t!("collections.all_of_them"), filter.have.is_none()),
        have.concat(),
        option("", t!("collections.anywhere"), filter.from.is_none()),
        ways.collect::<String>(),
        option(
            UNKNOWN,
            t!("collections.not_known"),
            filter.from == Some(Origin::Unknown)
        ),
        t_name = t!("common.name"),
        t_collection = t!("collections.collection"),
        t_show = t!("collections.show"),
        t_comes_from = t!("collections.comes_from"),
        t_find = t!("common.find")
    )
}

fn count(have: usize, all: usize) -> Html {
    t!(
        "common.of",
        have = texts::count(have),
        all = texts::count(all)
    )
}

fn overview(book: &Book, held: &Held) -> String {
    let rows = book.kinds.iter().map(|kind| {
        let (have, all) = whole(kind, held);
        format!(
            "<tr><td data-label=\"{t_collection}\"><a href=\"{HOME}?kind={}\">{}</a></td><td class=\"end\" data-label=\"{t_you_have}\">{}</td></tr>",
            kind.kind,
            called(kind.kind),
            count(have, all),
            t_you_have = t!("collections.you_have"), t_collection = t!("collections.collection"))
    });
    format!(
        "<section><h2>{t_all}</h2><table><thead><tr><th scope=\"col\">{t_collection}</th>\
<th scope=\"col\" class=\"end\">{t_you_have}</th></tr></thead><tbody>{}</tbody></table></section>",
        rows.collect::<String>(),
        t_all = t!("collections.all"),
        t_you_have = t!("collections.you_have"),
        t_collection = t!("collections.collection")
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
    let shown = shown.map(|name| t!("collections.showing", group = group_name(name)));
    format!(
        "<section><h2>{}</h2><p>{}</p><details class=\"change\"><summary>{}</summary><ul class=\"names\">{}</ul></details></section>",
        t!("collections.groups"),
        t!("collections.you_have_of", count = count(have, all)),
        match shown {
            None => many!(kind.groups.len(), "collections.group_count"),
            Some(shown) => t!(
                "collections.groups_showing",
                groups = many!(kind.groups.len(), "collections.group_count"),
                shown
            ),
        },
        rows.collect::<String>()
    )
}

/// Where an entry comes from, in words.
fn places(row: &Row<'_>, now: i64) -> String {
    let named: Vec<String> = row
        .sources(now)
        .map(|source| match source.place() {
            None => source.way.label().to_owned(),
            Some(from) => format!("{}: {from}", source.way.label()),
        })
        .collect();
    let mut shown = named.iter().take(PLACES).cloned().collect::<Vec<_>>();
    match named.len() {
        0 => return t!("collections.not_known").to_owned(),
        all if all > PLACES => shown.push(many!(all - PLACES, "collections.more").into()),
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
                None => format!("<td data-label=\"{t_collection}\">{}</td>", called(row.kind.kind), t_collection = t!("collections.collection")),
            };
            format!(
                "<tr><td data-label=\"{t_name}\">{}</td>{kind}<td data-label=\"{t_group}\">{}</td><td data-label=\"{t_you_have_it}\">{}</td>\
<td data-label=\"{t_comes_from}\"><span>{}</span></td></tr>",
                escape(&row.entry.name),
                escape(&group_name(row.group())),
                if row.have { t!("common.yes") } else { t!("common.no") },
                places(row, now), t_comes_from = t!("collections.comes_from"), t_you_have_it = t!("collections.you_have_it"), t_name = t!("common.name"), t_group = t!("collections.group"))
        })
        .collect();
    let table = match cells.is_empty() {
        true => format!("<p>{t_nothing}</p>", t_nothing = t!("collections.nothing")),
        false => format!(
            "<table><thead><tr><th scope=\"col\">{t_name}</th>{}<th scope=\"col\">{t_group}</th><th scope=\"col\">{t_you_have_it}</th>\
<th scope=\"col\">{t_comes_from}</th></tr></thead><tbody>{cells}</tbody></table>",
            match filter.kind {
                Some(_) => String::new(),
                None => format!(
                    "<th scope=\"col\">{t_collection}</th>",
                    t_collection = t!("collections.collection")
                ),
            },
            t_comes_from = t!("collections.comes_from"),
            t_you_have_it = t!("collections.you_have_it"),
            t_name = t!("common.name"),
            t_group = t!("collections.group")
        ),
    };
    let found = json!({"page": number, "total": rows.len(), "per_page": PER_PAGE});
    format!(
        "<section><h2>{}</h2>{table}{}</section>",
        many!(rows.len(), "collections.found"),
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
