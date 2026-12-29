//! How the pages look: the theme of the day, or the one a visitor picked, the server's name and
//! icon in every head, and pages in place of a browser's bare refusals.

use libretrv_admin::http::{Cache, Method, Request, Response};
use libretrv_admin::{Feature, THEMES};
use time::{Duration, Month, OffsetDateTime};

use super::form::Form;
use super::page::{self, HEAD_MARK, SERVER, escape};
use super::session::{cookie, set_cookie};
use super::{language, overlay, to};
use crate::server::Shared;
use crate::texts::{self, Language, named, t};

/// The cookie of a visitor's own pick: a theme's name or [`NONE`].
const COOKIE: &str = "__Host-trv-look";
const NONE: &str = "none";
const YEAR_S: u32 = 31_536_000;

/// The pages that ask for a theme.
const ASKS: [&str; 16] = [
    "/",
    "/signin",
    "/join",
    "/forgot",
    "/rules",
    "/privacy",
    "/terms",
    "/events",
    "/leaderboards",
    "/players",
    "/clubs",
    "/market",
    "/news",
    "/status",
    "/winners",
    "/winners/hall",
];

/// The pages whose address ends in a key that the server does not get, and so could not lead back to.
const KEYS_AFTER: [&str; 2] = ["/reset", "/not-me"];

/// The board's colour, as `page.css` has it.
const BOARD: u32 = 0x1b_1b4b;

/// What falls over the board.
#[derive(Clone, Copy)]
enum Falls {
    Nothing,
    Snow,
    Petals,
    Leaves,
    Hearts,
}

const SNOWY: [u32; 3] = [0xb4_cfe0, 0xa3_c0d4, 0x8d_acc3];
const GRASS: [u32; 3] = [0x86_bd74, 0x6f_a55f, 0x9b_7f60];
const SAGE: [u32; 3] = [0xa5_ab7e, 0x8f_9268, 0x8a_6a4c];
const BEACH: [u32; 3] = [0xef_deb8, 0xdc_c398, 0xc7_ab7d];
const TEMPLE: [u32; 3] = [0xa9_b0a2, 0x8f_978b, 0x7a_8177];
const HIVE: [u32; 3] = [0x6b_4c50, 0x5d_4045, 0x53_383d];
const CLOVER: [u32; 3] = [0x69_b083, 0x55_9a6f, 0x47_855e];
const CURSED: [u32; 3] = [0x9d_92ab, 0x87_7b98, 0x5f_5470];
const HARVEST: [u32; 3] = [0xc9_9e66, 0xb0_8350, 0x94_683c];

/// The land and what falls in a season of the year, which keeps the brand's own colours.
fn plain_season(theme: &str) -> Option<([u32; 3], Falls)> {
    Some(match theme {
        "winter" => (SNOWY, Falls::Snow),
        "spring" => (GRASS, Falls::Petals),
        "summer" => (BEACH, Falls::Nothing),
        "autumn" => (SAGE, Falls::Leaves),
        _ => return None,
    })
}

/// An event's main button, board, blocks of land and what falls.
fn colours(theme: &str) -> Option<(u32, u32, [u32; 3], Falls)> {
    Some(match theme {
        "renewus" => (0xe2_b35e, 0x1d_3350, SNOWY, Falls::Snow),
        "lunar" => (0xf2_c14e, 0x5a_1a1c, TEMPLE, Falls::Petals),
        "hearts" => (0xf5_8ac9, 0x47_203c, HIVE, Falls::Hearts),
        "qubeslick" => (0x5f_cf7a, 0x14_452a, CLOVER, Falls::Nothing),
        "bunfest" => (0xc7_a5f0, 0x2f_3657, GRASS, Falls::Nothing),
        "splendid" => (0xff_9a5c, 0x1b_3b5c, BEACH, Falls::Nothing),
        "sunfest" => (0xff_cf3f, 0x5a_3510, BEACH, Falls::Nothing),
        "shadowseve" => (0xff_8a2b, 0x2e_1f45, CURSED, Falls::Leaves),
        "turkeytopia" => (0xe0_a13a, 0x4c_1f17, HARVEST, Falls::Leaves),
        "snowfest" => (0xf4_dfae, 0x17_402f, SNOWY, Falls::Snow),
        _ => return None,
    })
}

fn known(name: &str) -> Option<&'static str> {
    let mut names = THEMES.iter().map(|(key, _)| *key);
    names.find(|key| *key == name)
}

/// The season at `now`, by Trove's day, which starts at 11:00 UTC.
fn season(now: OffsetDateTime) -> &'static str {
    match now.saturating_sub(Duration::hours(11)).month() {
        Month::March | Month::April | Month::May => "spring",
        Month::June | Month::July | Month::August => "summer",
        Month::September | Month::October | Month::November => "autumn",
        Month::December | Month::January | Month::February => "winter",
    }
}

/// The theme of a running event, by the calendar's live events and its yearly ones.
fn event<'a>(mut names: impl Iterator<Item = &'a String>) -> Option<&'static str> {
    names.find_map(|name| match name.as_str() {
        "february" => Some("hearts"),
        "march" => Some("qubeslick"),
        name => known(name),
    })
}

/// The theme now: the one an admin set, else the running event's, else the season's.
pub(super) fn theme(shared: &Shared) -> &'static str {
    if let Some(set) = shared.moderation.site().theme.as_deref().and_then(known) {
        return set;
    }
    let today = shared.calendar.today(crate::tower::now_ms());
    event(today.live.iter().chain(&today.events))
        .unwrap_or_else(|| season(OffsetDateTime::now_utc()))
}

/// `POST /look`: keeps the visitor's pick, or forgets it for `auto`.
pub(super) fn pick(form: &Form) -> Response {
    let picked = form.text("theme");
    let kept = match known(picked) {
        Some(theme) => format!("{}; Max-Age={YEAR_S}", set_cookie(COOKIE, theme)),
        None if picked == NONE => format!("{}; Max-Age={YEAR_S}", set_cookie(COOKIE, NONE)),
        None => format!("{}; Max-Age=0", set_cookie(COOKIE, "")),
    };
    let back = form.text("back");
    let back = ASKS.iter().find(|path| **path == back).unwrap_or(&"/");
    to(back).with_header("Set-Cookie", kept)
}

/// The picture or font at `path` that the brand has.
pub(super) fn icon(path: &str) -> Option<Response> {
    let picture: &[u8] = match path {
        "/favicon.ico" | "/icon-32.png" => include_bytes!("icon/32.png"),
        "/apple-touch-icon.png" => include_bytes!("icon/180.png"),
        "/icon-512.png" => include_bytes!("icon/512.png"),
        "/banner.png" => include_bytes!("icon/banner.png"),
        "/share.png" => include_bytes!("icon/share.png"),
        _ => {
            let font = libretrv_admin::brand::font(path)?;
            return Some(Response::new(200, "font/woff2", font).with_cache(Cache::Day));
        }
    };
    Some(Response::new(200, "image/png", picture).with_cache(Cache::Day))
}

fn is_page(answer: &Response) -> bool {
    answer.content_type.starts_with("text/html")
}

/// `answer` as the browser of `request` gets it.
pub(super) fn dress(shared: &Shared, request: &Request, answer: Response) -> Response {
    let reads = request
        .header("accept")
        .is_some_and(|accept| accept.contains("text/html"));
    let bare = answer.status >= 400 && answer.content_type.starts_with("text/plain");
    let mut answer = match bare && reads && request.method == Method::Get {
        true => page::refusal_page(answer.status, &String::from_utf8_lossy(&answer.body)),
        false => answer,
    };
    if !is_page(&answer) {
        return answer;
    }
    let picked = cookie(request, COOKIE).filter(|name| *name == NONE || known(name).is_some());
    let themed = shared.feature_on(Feature::Themes);
    let theme = match themed {
        true => picked.unwrap_or_else(|| theme(shared)),
        false => NONE,
    };
    let chosen = picked.is_some() || shared.moderation.site().theme.is_some();
    let asks = themed && answer.status == 200 && request.method == Method::Get;
    let ask = ASKS.iter().find(|path| asks && **path == request.path);
    let html = String::from_utf8_lossy(&answer.body);
    let html = html
        .replacen(HEAD_MARK, &head(shared, theme, chosen), 1)
        .replace(SERVER, &escape(&shared.auth.name));
    let mut forms = String::new();
    if request.method == Method::Get
        && !KEYS_AFTER.contains(&request.path.as_str())
        && !request.path.starts_with(overlay::ROOT)
    {
        forms.push_str(&language::form(shared, request));
    }
    if let Some(path) = ask {
        forms.push_str(&form(path, picked));
    }
    let html = html.replacen("</body>", &format!("{forms}</body>"), 1);
    let html = html.replacen(PAGE_START, &start(texts::language()), 1);
    answer.body = html.into_bytes();
    match shared.feature_on(Feature::Languages) {
        true => answer.with_header("Vary", "Cookie, Accept-Language"),
        false => answer,
    }
}

fn head(shared: &Shared, theme: &str, picked: bool) -> String {
    let name = escape(&shared.auth.name);
    let picture = shared.auth.public_url.as_deref().map(|site| {
        let site = escape(site.trim_end_matches('/'));
        format!(
            "<meta property=\"og:image\" content=\"{site}/share.png\">\
<meta property=\"og:image:width\" content=\"960\"><meta property=\"og:image:height\" content=\"540\">\
<meta property=\"og:image:alt\" content=\"{name}\">\
<meta name=\"twitter:card\" content=\"summary_large_image\">"
        )
    });
    format!(
        "<link rel=\"icon\" type=\"image/png\" sizes=\"32x32\" href=\"/icon-32.png\">\
<link rel=\"icon\" type=\"image/png\" sizes=\"512x512\" href=\"/icon-512.png\">\
<link rel=\"apple-touch-icon\" href=\"/apple-touch-icon.png\">\
<meta property=\"og:type\" content=\"website\"><meta property=\"og:site_name\" content=\"{name}\">\
<meta property=\"og:description\" content=\"{t_about}\">{}{}",
        picture.unwrap_or_default(),
        style(theme, picked),
        t_about = t!("look.about")
    )
}

/// How a page of the site starts, before its language is known.
const PAGE_START: &str = "<!doctype html>\n<html lang=\"en\">";

fn start(language: Language) -> String {
    PAGE_START.replace("\"en\"", &format!("\"{}\"", language.tag()))
}

/// The page's other colours, made of the theme's two.
const REST: &str = "<style>:root:root{--board-2:color-mix(in srgb,var(--board),white 72%);--act:var(--board);\
--act-hover:color-mix(in srgb,var(--board),white 14%);--link:var(--board);--ring:var(--board);\
--ground:color-mix(in srgb,var(--board) 7%,#f3f3ef);--line:color-mix(in srgb,var(--board) 16%,#dcdcd6)}\
@media (prefers-color-scheme:dark){:root:root{--act:color-mix(in srgb,var(--board),white 18%);\
--act-hover:color-mix(in srgb,var(--board),white 26%);--link:color-mix(in srgb,var(--lamp),white 45%);\
--ring:var(--lamp);--ground:color-mix(in srgb,var(--board) 22%,#0d100f);\
--panel:color-mix(in srgb,var(--board) 24%,#171a19);--line:color-mix(in srgb,var(--board) 40%,#2c302e)}}</style>";

/// The colours of `theme`, where an event keeps the brand's own unless it was `picked`.
fn style(theme: &str, picked: bool) -> String {
    let event = colours(theme);
    let scene = event.map(|(_, _, land, falls)| (land, falls));
    let Some(([top, middle, low], falls)) = scene.or_else(|| plain_season(theme)) else {
        return format!("<meta name=\"theme-color\" content=\"#{BOARD:06x}\">");
    };
    let event = event.filter(|_| picked);
    let board = event.map_or(BOARD, |(_, board, ..)| board);
    let own = event.map(|(lamp, ..)| format!("--lamp:#{lamp:06x};--board:#{board:06x};"));
    let rest = if own.is_some() { REST } else { "" };
    let own = own.unwrap_or_default();
    let falls = match falls {
        Falls::Nothing => "",
        Falls::Snow => "--fall:#fff;--fall-size:2.5px;--fall-time:14s;",
        Falls::Petals => "--fall:#f0b4c8;--fall-size:3px;--fall-time:12s;",
        Falls::Leaves => "--fall:#cf6a35;--fall-size:3.5px;--fall-time:10s;",
        Falls::Hearts => "--fall:#f58ac9;--fall-size:3px;--fall-time:14s;",
    };
    format!(
        "<meta name=\"theme-color\" content=\"#{board:06x}\"><style>:root:root{{{own}\
--land-1:#{top:06x};--land-2:#{middle:06x};--land-3:#{low:06x};{falls}}}</style>{rest}"
    )
}

fn form(path: &str, picked: Option<&str>) -> String {
    let option = |key: &str, label: &str, on: bool| {
        let on = if on { " selected" } else { "" };
        format!("<option value=\"{key}\"{on}>{label}</option>")
    };
    let mut options = option("auto", t!("look.follows"), picked.is_none());
    options.push_str(&option(NONE, t!("look.plain"), picked == Some(NONE)));
    for (key, label) in THEMES {
        options.push_str(&option(
            key,
            named(&format!("seasons.{key}")).unwrap_or(label),
            picked == Some(key),
        ));
    }
    format!(
        "<form class=\"look\" method=\"post\" action=\"/look\"><input type=\"hidden\" name=\"back\" value=\"{path}\">\
<label for=\"look\">{t_theme}</label><select id=\"look\" name=\"theme\">{options}</select>\
<button>{t_use}</button></form>",
        t_theme = t!("look.theme"),
        t_use = t!("look.use")
    )
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    #[test]
    fn every_theme_has_colours() {
        for (key, _) in THEMES {
            let has = colours(key).is_some() || plain_season(key).is_some();
            assert!(has, "{key}");
        }
    }

    #[test]
    fn an_event_recolours_only_when_picked() {
        assert!(!style("snowfest", false).contains("--board:"));
        assert!(style("snowfest", false).contains("--fall:#fff"));
        assert!(style("snowfest", true).contains("--board:#17402f"));
    }

    #[test]
    fn a_season_starts_at_eleven() {
        assert_eq!(season(datetime!(2026-03-01 10:59 UTC)), "winter");
        assert_eq!(season(datetime!(2026-03-01 11:00 UTC)), "spring");
    }

    #[test]
    fn events_have_their_themes() {
        let calendar = crate::world::content::Calendar::new(
            crate::world::content::CalendarData::builtin(),
            true,
            Vec::new(),
            std::collections::BTreeSet::new(),
        );
        let at = |now: OffsetDateTime| {
            let today = calendar.today(now.unix_timestamp() * 1000);
            event(today.live.iter().chain(&today.events))
        };
        assert_eq!(at(datetime!(2026-12-25 12:00 UTC)), Some("snowfest"));
        assert_eq!(at(datetime!(2026-01-05 12:00 UTC)), Some("renewus"));
        assert_eq!(at(datetime!(2026-02-10 12:00 UTC)), Some("hearts"));
        assert_eq!(at(datetime!(2026-04-05 12:00 UTC)), Some("bunfest"));
        assert_eq!(at(datetime!(2026-05-02 12:00 UTC)), None);
    }
}
