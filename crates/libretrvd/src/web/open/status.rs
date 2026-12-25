//! `/status`: whether the server's parts work, now and on the days before. trvd looks itself and keeps only up or
//! down: why a part does not work is for the admin (`crate::health`).

use std::sync::Arc;
use std::time::Duration;

use libretrv_admin::http::Response;
use libretrv_admin::results::{HealthPart, HealthState};
use libretrv_store::{StatusPart, StatusState};
use serde_json::Value;
use time::macros::format_description;
use time::{Date, OffsetDateTime};
use tokio::time::Instant;
use tracing::warn;

use super::{Ask, Page, items, moment, number, time_in};
use crate::admin::Backend;
use crate::server::Shared;
use crate::web::page::when;

/// How often trvd looks at itself, and after how many of those looks at the services it uses.
const EVERY: Duration = Duration::from_secs(300);
const SERVICES_EVERY: u32 = 6;
/// How long the game may take to answer.
const ANSWERS: Duration = Duration::from_secs(10);

const DAYS: i64 = 90;

/// Looks at the parts while trvd runs. A time without looks at the game is one trvd did not run in.
pub(super) fn serve(shared: &Arc<Shared>) {
    let task = Arc::clone(shared);
    shared.tracker.spawn(async move {
        let mut looks = tokio::time::interval_at(Instant::now() + super::FIRST, EVERY);
        looks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut services = SERVICES_EVERY - 1;
        loop {
            tokio::select! {
                () = task.shutdown.cancelled() => return,
                _ = looks.tick() => {}
            }
            if !super::shown(&task, "/status") {
                // Time with the page off is no time without a server.
                forget(&task).await;
                services = SERVICES_EVERY - 1;
                continue;
            }
            let mut seen = own_parts(&task).await;
            services = (services + 1) % SERVICES_EVERY;
            if services == 1 {
                seen.extend(service_parts(&task).await);
            }
            keep(&task, seen).await;
        }
    });
}

type Look = (StatusPart, Option<StatusState>);

/// The game, whose worlds answer, and signing in, which reads the accounts.
async fn own_parts(shared: &Arc<Shared>) -> Vec<Look> {
    let backend = Backend::new(Arc::clone(shared));
    let state = |answers: bool| match answers {
        true => StatusState::Up,
        false => StatusState::Down,
    };
    let game = tokio::time::timeout(ANSWERS, backend.world(|_, host| Ok(host.api_boards()))).await;
    let read = backend.store(|store| Ok(store.auth().login_of(libretrv_store::AccountId(1))?));
    let accounts = tokio::time::timeout(ANSWERS, read).await;
    vec![
        (StatusPart::Game, Some(state(matches!(game, Ok(Ok(_)))))),
        (
            StatusPart::SignIn,
            Some(state(matches!(accounts, Ok(Ok(_))))),
        ),
    ]
}

async fn service_parts(shared: &Shared) -> Vec<Look> {
    let report = crate::health::report(shared, false).await;
    let looks = report.checks.iter();
    looks
        .filter_map(|check| look_of(check.part, check.state))
        .collect()
}

/// What a check of the server's health says here; `None` for one that players do not notice.
fn look_of(part: HealthPart, state: HealthState) -> Option<Look> {
    let part = match part {
        HealthPart::Mail => StatusPart::Mail,
        HealthPart::FileHost => StatusPart::Downloads,
        _ => return None,
    };
    let state = match state {
        HealthState::Off => None,
        HealthState::Good | HealthState::Soon => Some(StatusState::Up),
        HealthState::Bad => Some(StatusState::Down),
        // The server may be kept from the internet, which says nothing of the file host.
        HealthState::Unknown => Some(StatusState::Unknown),
    };
    Some((part, state))
}

async fn forget(shared: &Shared) {
    let forgot = shared.store.call(|store| store.status().forget());
    if let Ok(Err(error)) = forgot.await {
        warn!(%error, "the parts' states were not forgotten");
    }
}

async fn keep(shared: &Shared, seen: Vec<Look>) {
    let now = crate::tower::now_ms();
    let kept = shared.store.call(move |store| {
        let mut status = store.status();
        for (part, state) in seen {
            if matches!(part, StatusPart::Game | StatusPart::SignIn) {
                let every = i64::try_from(EVERY.as_millis()).unwrap_or(i64::MAX);
                status.missed(part, every, now)?;
            }
            status.look(part, state, now)?;
        }
        Ok::<_, libretrv_store::StoreError>(())
    });
    if let Ok(Err(error)) = kept.await {
        warn!(%error, "the parts' states were not kept");
    }
}

pub(super) async fn page(ask: &Ask<'_>) -> Result<Page, Response> {
    let now = ask.read(&["status"], "").await?;
    let parts = ask.read(&["status", "parts"], "").await?;
    Ok(view(&now, &parts, OffsetDateTime::now_utc()))
}

pub(super) fn view(status: &Value, found: &Value, now: OffsetDateTime) -> Page {
    let parts = items(found, "parts");
    let down = parts.iter().filter(|part| part["state"] == "down").count();
    let lead = match (parts.len(), down) {
        (0, _) => "The server has not looked at its parts yet.".to_owned(),
        (_, 0) => "Everything that could be checked works.".to_owned(),
        (_, 1) => "One part does not work right now.".to_owned(),
        (_, more) => format!("{more} parts do not work right now."),
    };
    let playing = status["players_online"].as_u64().unwrap_or_default();
    let started = time_in(&status["started_at"]);
    let started =
        started.map(|at| format!("<div><dt>Running since</dt><dd>{}</dd></div>", moment(at)));
    let rows: String = parts.iter().map(|part| part_view(part, now)).collect();
    let parts = match rows.is_empty() {
        true => rows,
        false => format!(
            "<section><h2>Parts</h2><ul class=\"parts\">{rows}</ul>\
<p class=\"hint\">Each bar is a day in UTC, the last {DAYS} at most. The server looks at itself every 5 minutes, so a \
shorter break may not show, and at mail and downloads every 30.</p></section>"
        ),
    };
    Page {
        title: "Status".to_owned(),
        lead,
        main: format!(
            "<section><h2>Now</h2><dl class=\"facts\"><div><dt>Players in the game</dt><dd>{}</dd></div>{}</dl></section>{parts}",
            number(&playing.into()),
            started.unwrap_or_default()
        ),
    }
}

fn part_view(part: &Value, now: OffsetDateTime) -> String {
    let name = match part["part"].as_str() {
        Some("game") => "Game server",
        Some("sign_in") => "Accounts and sign-in",
        Some("downloads") => "Downloads",
        _ => "Mail",
    };
    let (state, class) = match part["state"].as_str() {
        Some("up") => ("Works", "up"),
        Some("down") => ("Does not work", "down"),
        _ => ("Could not be checked", "unknown"),
    };
    let since = time_in(&part["since"]).map(|at| format!(", since {}", when(at, now)));
    let days = items(part, "days");
    let share = |down: i64, looks: i64| {
        // Never 100 when a look found it down.
        let hundredths = (looks - down) * 10_000 / looks.max(1);
        let (whole, rest) = (hundredths / 100, hundredths % 100);
        match rest {
            0 => whole.to_string(),
            rest => format!("{whole}.{rest:02}"),
        }
    };
    let read = |day: &Value, name: &str| day[name].as_i64().unwrap_or_default();
    let (looks, down) = days.iter().fold((0, 0), |(looks, down), day| {
        (looks + read(day, "looks"), down + read(day, "down"))
    });
    let today = now.date();
    let bars = days.iter().filter_map(|day| {
        let at = day["day"].as_str()?;
        let at = Date::parse(at, format_description!("[year]-[month]-[day]")).ok()?;
        let place = DAYS - 1 - (today - at).whole_days();
        if !(0..DAYS).contains(&place) {
            return None;
        }
        let (looks, down) = (read(day, "looks"), read(day, "down"));
        let class = match down {
            0 => "up",
            down if down * 20 < looks => "partly",
            _ => "down",
        };
        // A day with breaks is also shorter, for who does not tell the colours apart.
        let top = match class {
            "up" => 0,
            "partly" => 8,
            _ => 16,
        };
        let shown = at.format(format_description!("[day padding:none] [month repr:short] [year]"));
        Some(format!(
            "<rect class=\"{class}\" x=\"{}\" y=\"{top}\" width=\"3\" height=\"{}\"><title>{}: worked {}% of the time</title></rect>",
            place * 4,
            32 - top,
            shown.ok()?,
            share(down, looks)
        ))
    });
    let bars: String = bars.collect();
    let worked = share(down, looks);
    let strip = match looks {
        0 => String::new(),
        _ => {
            let over = match days.len() {
                1 => "1 day".to_owned(),
                more => format!("{more} days"),
            };
            format!(
                "<svg class=\"strip\" viewBox=\"0 0 {} 32\" preserveAspectRatio=\"none\" aria-hidden=\"true\">{bars}</svg>\
<p class=\"hint\">Worked {worked}% of the time over {over}.</p>",
                DAYS * 4 - 1
            )
        }
    };
    format!(
        "<li><h3>{name}</h3><p class=\"state {class}\">{state}{}</p>{strip}</li>",
        since.unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use time::macros::datetime;

    use super::*;

    #[test]
    fn a_file_host_that_does_not_answer_is_down() {
        let (files, mail) = (HealthPart::FileHost, HealthPart::Mail);
        let down = Some((StatusPart::Downloads, Some(StatusState::Down)));
        assert_eq!(look_of(files, HealthState::Bad), down);
        let unsure = Some((StatusPart::Downloads, Some(StatusState::Unknown)));
        assert_eq!(look_of(files, HealthState::Unknown), unsure);
        assert_eq!(
            look_of(files, HealthState::Off),
            Some((StatusPart::Downloads, None))
        );
        let unsure = Some((StatusPart::Mail, Some(StatusState::Unknown)));
        assert_eq!(look_of(mail, HealthState::Unknown), unsure);
        assert_eq!(look_of(HealthPart::Disk, HealthState::Bad), None);
    }

    #[test]
    fn a_part_reads_by_its_days() {
        let day = |day: &str, down: i64| json!({"day": day, "looks": 288, "down": down});
        let days = [
            day("2026-12-23", 288),
            day("2026-12-24", 1),
            day("2026-12-25", 0),
        ];
        let part = |name: &str, state: &str, days: &[Value]| json!({"part": name, "state": state, "since": "2026-12-25T10:00:00Z", "days": days});
        let parts = [part("game", "up", &days), part("mail", "down", &[])];
        let status = json!({"players_online": 3, "started_at": "2026-12-25T10:00:00Z"});
        let now = datetime!(2026-12-25 12:00 UTC);
        let page = view(&status, &json!({"parts": parts}), now);
        assert_eq!(page.lead, "One part does not work right now.");
        for part in [
            "class=\"down\" x=\"348\" y=\"16\"",
            "class=\"partly\" x=\"352\" y=\"8\"",
            "class=\"up\" x=\"356\" y=\"0\"",
            "24 Dec 2026: worked 99.65% of the time",
            "Worked 66.55% of the time over 3 days.",
            "Does not work, since",
        ] {
            assert!(page.main.contains(part), "{part} in {}", page.main);
        }
        let page = view(&status, &json!({"parts": []}), now);
        assert!(page.lead.contains("not looked") && !page.main.contains("Parts"));
    }
}
