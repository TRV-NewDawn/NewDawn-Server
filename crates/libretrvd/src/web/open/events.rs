//! `/events`: when the day and the week start again, what is on and what comes next.

use libretrv_admin::http::Response;
use libretrv_world::crafting::next_reset;
use serde_json::Value;
use time::OffsetDateTime;

use super::{Ask, Page, moment, pager, spoken, text, time_in};
use crate::texts::{many, named, span, t};
use crate::web::page::{escape, when};

/// How many days ahead the page looks.
const DAYS: usize = 60;
const PER_PAGE: usize = 50;

pub(super) async fn page(ask: &Ask<'_>) -> Result<Page, Response> {
    let query = format!("days={DAYS}&per_page={PER_PAGE}&page={}", ask.page()?);
    let found = ask.read(&["events"], &query).await?;
    Ok(view(&found, OffsetDateTime::now_utc()))
}

pub(super) fn view(found: &Value, now: OffsetDateTime) -> Page {
    let none = Vec::new();
    let events = found["items"].as_array().unwrap_or(&none);
    let (on, next): (Vec<&Value>, Vec<&Value>) =
        events.iter().partition(|event| event["on"] == true);
    let first = found["page"] == 1;
    let list = |heading: &str, events: &[&Value], nothing: &str| {
        let items: String = events.iter().map(|event| entry(event, now)).collect();
        match (items.is_empty(), nothing) {
            (true, "") => String::new(),
            (true, nothing) => format!("<section><h2>{heading}</h2><p>{nothing}</p></section>"),
            _ => format!("<section><h2>{heading}</h2><ul class=\"events\">{items}</ul></section>"),
        }
    };
    let main = format!(
        "{}{}{}{}",
        if first { resets(now) } else { String::new() },
        list(
            t!("events.on_now"),
            &on,
            if first { t!("events.nothing") } else { "" }
        ),
        list(
            t!("events.coming"),
            &next,
            &many!(DAYS, "events.nothing_else"),
        ),
        pager("/events?page=", found),
    );
    Page {
        title: t!("open.events").to_owned(),
        lead: many!(DAYS, "events.lead").into(),
        main,
    }
}

/// The next daily and weekly reset, which `times.js` counts down to.
fn resets(now: OffsetDateTime) -> String {
    let reset = |kind: i64, every: i64, name: &str, what: &str| {
        let next = next_reset(kind, now.unix_timestamp() * 1000)?;
        let next = OffsetDateTime::from_unix_timestamp(next.div_euclid(1000)).ok()?;
        let at = moment(next);
        let machine = next
            .format(&time::format_description::well_known::Rfc3339)
            .ok()?;
        Some(format!(
            "<li class=\"reset\"><h3>{name}</h3>\
<p><time class=\"left\" datetime=\"{machine}\" data-every=\"{every}\">{}</time></p>\
<p>{at}</p><p>{what}</p></li>",
            t!("dates.in_time", span = span(next - now))
        ))
    };
    let day = 86_400_000;
    let resets = [
        reset(1, day, t!("events.daily_reset"), t!("events.daily_what")),
        reset(
            2,
            7 * day,
            t!("events.weekly_reset"),
            t!("events.weekly_what"),
        ),
    ];
    format!(
        "<section><h2>{t_next_reset}</h2><ul class=\"resets\">{}</ul><p class=\"hint zone\">{t_in_utc}</p></section>",
        resets.into_iter().flatten().collect::<String>(),
        t_next_reset = t!("events.next_reset"),
        t_in_utc = t!("events.in_utc")
    )
}

fn entry(event: &Value, now: OffsetDateTime) -> String {
    let kind = event["kind"].as_str().unwrap_or_default();
    let label = match kind {
        "season" => t!("events.season"),
        "event" => t!("events.event"),
        "bonus" => t!("events.bonus"),
        "visit" => t!("events.merchant"),
        "sale" => t!("events.sale"),
        other => other,
    };
    let key = event["key"].as_str().unwrap_or_default();
    let name = match (event["name"].as_str(), kind) {
        (Some(name), _) => escape(name),
        (None, "season") if named(&format!("seasons.{key}")).is_some() => t!(
            "events.named_season",
            name = named(&format!("seasons.{key}")).unwrap_or_default()
        ),
        (None, "season") => t!("events.named_season", name = spoken(key)),
        (None, _) => spoken(key),
    };
    let on = event["on"] == true;
    let (starts, ends) = (time_in(&event["starts_at"]), time_in(&event["ends_at"]));
    let times = match (starts, ends) {
        (Some(_), Some(ends)) if on => t!("events.ends", span = when(ends, now), at = moment(ends)),
        (Some(starts), Some(ends)) => t!(
            "events.starts",
            span = when(starts, now),
            at = moment(starts),
            end = moment(ends)
        ),
        _ => t!("events.no_end").into(),
    };
    let percent = event["percent"].as_u64();
    let percent = percent
        .map(|percent| format!("<p>{}</p>", t!("events.off", percent = percent.to_string())));
    let description = match event["description"].as_str() {
        Some(_) => format!("<p>{}</p>", text(&event["description"])),
        None => String::new(),
    };
    format!(
        "<li><h3>{name}</h3><p class=\"kind\">{}</p>{description}{}<p class=\"hint\">{times}</p></li>",
        escape(label),
        percent.unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use time::macros::datetime;

    use super::*;

    #[test]
    fn events_read_as_on_or_coming() {
        let event = |kind: &str, key: &str, on: bool, window: Option<(&str, &str)>| {
            json!({
                "kind": kind, "key": key, "name": null, "description": null, "percent": null, "on": on,
                "starts_at": window.map(|(start, _)| start), "ends_at": window.map(|(_, end)| end),
            })
        };
        let mut sale = event(
            "sale",
            "block_friday",
            false,
            Some(("2026-11-27T11:00:00Z", "2026-12-01T11:00:00Z")),
        );
        sale["percent"] = json!(70);
        let mut named = event("bonus", "bonus_xp", true, None);
        named["name"] = json!("Double <XP>");
        let season = ("2026-09-01T11:00:00Z", "2026-12-01T11:00:00Z");
        let items = [named, event("season", "fall", true, Some(season)), sale];
        let found = json!({"page": 1, "per_page": 50, "total": 3, "items": items});
        let page = view(&found, datetime!(2026-11-25 10:00 UTC));
        for part in [
            "<h3>Double &lt;XP&gt;</h3>",
            "Has no set end",
            "<h3>Fall season</h3>",
            "<h3>Block friday</h3><p class=\"kind\">Sale</p><p>70% off.</p>",
            "datetime=\"2026-11-25T11:00:00Z\" data-every=\"86400000\">in 1 hour</time>",
            "datetime=\"2026-11-30T11:00:00Z\" data-every=\"604800000\">in 5 days</time>",
            "<time class=\"at\" datetime=\"2026-11-27T11:00:00Z\">27 November 2026, 11:00 UTC</time>",
        ] {
            assert!(page.main.contains(part), "{part} in {}", page.main);
        }
        let (on, next) = page.main.split_once("Coming up").unwrap();
        assert!(on.contains("Fall season") && !on.contains("Block friday"));
        assert!(next.contains("Block friday"));
    }
}
