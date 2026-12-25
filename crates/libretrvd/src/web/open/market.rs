//! `/market`: what the Marketplace asks for each item, and what it asked on the days before. Never who sells.

use std::fmt::Write;
use std::sync::Arc;
use std::time::Duration;

use libretrv_admin::http::Response;
use serde_json::Value;
use time::Date;
use time::macros::format_description;

use super::{Ask, Page, items, number, pager, text};
use crate::server::Shared;
use crate::web::form::percent_encoded;
use crate::web::page::{escape, grouped};

const PER_PAGE: usize = 50;

/// The size of a chart's drawing, which the page stretches.
const WIDTH: f64 = 600.0;
const HEIGHT: f64 = 160.0;
/// The room above the highest price and under the lowest.
const ROOM: f64 = 8.0;

/// How often the prices are looked at for their history.
const EVERY: Duration = Duration::from_secs(3600);

pub(super) fn serve(shared: &Arc<Shared>) {
    super::keep(shared, "/market", EVERY, |store, host| {
        host.keep_market_day(store)
    });
}

pub(super) async fn list(ask: &Ask<'_>) -> Result<Page, Response> {
    let name = ask.query.text("name").trim().to_owned();
    let query = format!(
        "name={}&per_page={PER_PAGE}&page={}",
        percent_encoded(&name),
        ask.page()?
    );
    // Without a name, items that have none are listed too.
    let query = match name.is_empty() {
        true => query.replacen("name=&", "", 1),
        false => query,
    };
    let found = ask.read(&["market"], &query).await?;
    Ok(list_view(&found, &name))
}

pub(super) fn list_view(found: &Value, name: &str) -> Page {
    let rows = items(found, "items").iter().map(|price| {
        format!(
            "<tr><td data-label=\"Item\"><a href=\"/market/item?item={}\">{}</a></td>\
<td class=\"end\" data-label=\"Lowest\">{} {}</td><td class=\"end\" data-label=\"Average\">{}</td>\
<td class=\"end\" data-label=\"For sale\">{}</td></tr>",
            percent_encoded(price["item"].as_str().unwrap_or_default()),
            called(price, "name", "item"),
            each(&price["lowest_each"]),
            called(price, "currency_name", "currency"),
            each(&price["average_each"]),
            number(&price["count"])
        )
    });
    let rows: String = rows.collect();
    let table = match (rows.is_empty(), name.is_empty()) {
        (true, true) => "<p>Nothing is for sale right now.</p>".to_owned(),
        (true, false) => "<p>Nothing for sale has that in its name.</p>".to_owned(),
        _ => format!(
            "<table><caption>Prices are for one piece.</caption><thead><tr><th scope=\"col\">Item</th>\
<th scope=\"col\" class=\"end\">Lowest</th><th scope=\"col\" class=\"end\">Average</th>\
<th scope=\"col\" class=\"end\">For sale</th></tr></thead><tbody>{rows}</tbody></table>"
        ),
    };
    let address = match name.is_empty() {
        true => "/market?page=".to_owned(),
        false => format!("/market?name={}&amp;page=", percent_encoded(name)),
    };
    Page {
        title: "Market".to_owned(),
        lead: "What players ask for items on the Marketplace now.".to_owned(),
        main: format!(
            "<section><form class=\"find\" action=\"/market\" role=\"search\"><div class=\"field\">\
<label for=\"name\">Item name</label><input id=\"name\" name=\"name\" type=\"search\" value=\"{}\" maxlength=\"60\" \
autocomplete=\"off\"></div><button>Find</button></form></section><section><h2>{}</h2>{table}{}</section>",
            escape(name),
            if name.is_empty() {
                "All items"
            } else {
                "Items found"
            },
            pager(&address, found)
        ),
    }
}

pub(super) async fn page(ask: &Ask<'_>) -> Result<Page, Response> {
    let query = format!("item={}", percent_encoded(ask.query.text("item")));
    let days = ask.read(&["market", "history"], &query).await?;
    let now = ask.read(&["market"], &query).await?;
    Ok(view(&days, &now))
}

/// The item of `days`, with the prices of `now`.
pub(super) fn view(days: &Value, now: &Value) -> Page {
    let rows = items(now, "items").iter().map(|price| {
        format!(
            "<tr><td data-label=\"Currency\">{}</td><td class=\"end\" data-label=\"Lowest\">{}</td>\
<td class=\"end\" data-label=\"Average\">{}</td><td class=\"end\" data-label=\"For sale\">{}</td>\
<td class=\"end\" data-label=\"Listings\">{}</td></tr>",
            called(price, "currency_name", "currency"),
            each(&price["lowest_each"]),
            each(&price["average_each"]),
            number(&price["count"]),
            number(&price["listings"])
        )
    });
    let rows: String = rows.collect();
    let now = match rows.is_empty() {
        true => "<p>Nobody sells this right now.</p>".to_owned(),
        false => format!(
            "<table><caption>Prices are for one piece.</caption><thead><tr><th scope=\"col\">Currency</th>\
<th scope=\"col\" class=\"end\">Lowest</th><th scope=\"col\" class=\"end\">Average</th>\
<th scope=\"col\" class=\"end\">For sale</th><th scope=\"col\" class=\"end\">Listings</th></tr></thead>\
<tbody>{rows}</tbody></table>"
        ),
    };
    let histories: String = items(days, "currencies").iter().map(history).collect();
    let histories = match histories.is_empty() {
        true => {
            "<section><h2>Before</h2><p>No earlier prices are kept yet.</p></section>".to_owned()
        }
        false => histories,
    };
    Page {
        title: called(days, "name", "item"),
        lead: "What players ask for this on the Marketplace.".to_owned(),
        main: format!(
            "<section><h2>Now</h2>{now}</section>{histories}<p><a href=\"/market\">All items</a></p>"
        ),
    }
}

/// The prices of a day.
struct Day<'a> {
    at: Date,
    shown: String,
    lowest: f64,
    row: &'a Value,
}

/// What was asked in one currency on each day kept.
fn history(currency: &Value) -> String {
    let days = items(currency, "days").iter().filter_map(|row| {
        let at = row["day"].as_str()?;
        let at = Date::parse(at, format_description!("[year]-[month]-[day]")).ok()?;
        let shown = at.format(format_description!(
            "[day padding:none] [month repr:short] [year]"
        ));
        Some(Day {
            at,
            shown: shown.ok()?,
            lowest: row["lowest_each"].as_f64()?,
            row,
        })
    });
    let days: Vec<Day<'_>> = days.collect();
    let name = called(currency, "currency_name", "currency");
    let rows = days.iter().rev().map(|day| {
        format!(
            "<tr><td data-label=\"Day\">{}</td><td class=\"end\" data-label=\"Lowest\">{}</td>\
<td class=\"end\" data-label=\"Average\">{}</td><td class=\"end\" data-label=\"For sale\">{}</td></tr>",
            day.shown,
            each(&day.row["lowest_each"]),
            each(&day.row["average_each"]),
            number(&day.row["count"])
        )
    });
    format!(
        "<section><h2>Before, in {name}</h2>{}<details class=\"change\"><summary>Show each day</summary><table>\
<caption>The most for sale at once, and the prices of one piece.</caption><thead><tr><th scope=\"col\">Day</th>\
<th scope=\"col\" class=\"end\">Lowest</th><th scope=\"col\" class=\"end\">Average</th>\
<th scope=\"col\" class=\"end\">For sale</th></tr></thead><tbody>{}</tbody></table></details></section>",
        chart(&days, &name),
        rows.collect::<String>()
    )
}

/// The lowest price of each day as a line, broken where nothing was for sale; nothing for a single day.
fn chart(days: &[Day<'_>], currency: &str) -> String {
    let (Some(first), Some(last)) = (days.first(), days.last()) else {
        return String::new();
    };
    let whole = (last.at - first.at).whole_days();
    if whole == 0 {
        return String::new();
    }
    let low = days
        .iter()
        .map(|day| day.lowest)
        .fold(f64::INFINITY, f64::min);
    let high = days.iter().map(|day| day.lowest).fold(0.0, f64::max);
    let step = WIDTH / (whole + 1) as f64;
    let x = |day: &Day<'_>| ((day.at - first.at).whole_days() as f64 + 0.5) * step;
    let y = |day: &Day<'_>| match high > low {
        true => ROOM + (high - day.lowest) / (high - low) * (HEIGHT - 2.0 * ROOM),
        false => HEIGHT / 2.0,
    };
    let (mut line, mut marks) = (String::new(), String::new());
    let runs = days.chunk_by(|one, next| (next.at - one.at).whole_days() == 1);
    for run in runs {
        for (at, day) in run.iter().enumerate() {
            let to = if at == 0 { 'M' } else { 'L' };
            let _ = write!(line, "{to}{:.1} {:.1}", x(day), y(day));
        }
        // A day between two without a price would draw nothing.
        if run.len() == 1 {
            line.push_str("h0");
        }
    }
    for day in days {
        let _ = write!(
            marks,
            "<rect x=\"{:.1}\" width=\"{step:.1}\" height=\"{HEIGHT}\"><title>{}: {} {currency}</title></rect>",
            x(day) - step / 2.0,
            day.shown,
            price(day.lowest)
        );
    }
    format!(
        "<figure class=\"chart\"><figcaption>The lowest price of one each day, from {} to {} {currency}</figcaption>\
<svg viewBox=\"0 0 {WIDTH} {HEIGHT}\" preserveAspectRatio=\"none\" role=\"img\" \
aria-label=\"The lowest price was {} {currency} on {} and {} {currency} on {}.\">\
<path class=\"grid\" d=\"M0 {ROOM}H{WIDTH}M0 {bottom}H{WIDTH}\"/><path class=\"line\" d=\"{line}\"/>\
<g class=\"marks\">{marks}</g></svg>\
<p class=\"ends\"><span>{}</span><span>{}</span></p></figure>",
        price(low),
        price(high),
        price(first.lowest),
        first.shown,
        price(last.lowest),
        last.shown,
        first.shown,
        last.shown,
        bottom = HEIGHT - ROOM,
    )
}

fn called(row: &Value, name: &str, path: &str) -> String {
    match row[name].as_str() {
        Some(_) => text(&row[name]),
        None => text(&row[path]),
    }
}

fn each(value: &Value) -> String {
    value.as_f64().map(price).unwrap_or_default()
}

/// A price of one piece: whole from 100, else with what is over.
fn price(value: f64) -> String {
    let hundredths = (value * 100.0).round() as i64;
    match (hundredths / 100, hundredths % 100) {
        (0, 0) => "Under 0.01".to_owned(),
        (whole, 0) => grouped(whole),
        (whole @ 0..100, rest) => format!("{whole}.{rest:02}"),
        _ => grouped(value.round() as i64),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn prices_read_plainly() {
        for (value, shown) in [
            (1_500.0, "1,500"),
            (1_500.4, "1,500"),
            (0.125, "0.13"),
            (99.5, "99.50"),
            (7.0, "7"),
            (0.001, "Under 0.01"),
        ] {
            assert_eq!(price(value), shown);
        }
    }

    #[test]
    fn a_history_breaks_where_nothing_was_for_sale() {
        let day = |day: &str, lowest: f64| json!({"day": day, "lowest_each": lowest, "average_each": lowest, "listings": 1, "count": 2});
        let days = [
            day("2026-12-01", 10.0),
            day("2026-12-02", 20.0),
            day("2026-12-05", 15.0),
        ];
        let found = json!({
            "item": "zq", "name": "<Zq>",
            "currencies": [{"currency": "flux", "currency_name": null, "days": days}],
        });
        let page = view(&found, &json!({"items": []}));
        assert_eq!(page.title, "&lt;Zq&gt;");
        assert!(
            page.main
                .contains("d=\"M60.0 152.0L180.0 8.0M540.0 80.0h0\""),
            "{}",
            page.main
        );
        assert_eq!(page.main.matches("<rect").count(), 3);
        assert!(page.main.contains("Nobody sells this right now."));
    }
}
