//! The account page's devices and security history, and the page of a new device's mail.

use libretrv_admin::Feature;
use libretrv_admin::http::Response;
use libretrv_store::{Event, EventKind};
use time::OffsetDateTime;

use super::super::devices::{Device, DeviceKind, shown};
use super::{Field, FormName, LINK_KEY, LINK_POLICY, Overview, escape, signed_out, when};
use crate::texts::{Plain, say, t};

/// Events of the history shown.
pub(in crate::web) const HISTORY: u32 = 30;

/// `text` with its first letter large.
fn capital(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().into_iter().flat_map(char::to_uppercase);
    first.chain(chars).collect()
}

/// What is signed in, each with its way out.
pub(super) fn devices(view: &Overview, csrf: &str) -> String {
    let row = |device: &Device| {
        let used = match (device.here, device.used) {
            (true, _) => t!("devices.now").into(),
            (false, Some(at)) => when(at, view.now),
            (false, None) => t!("apps.not_yet").into(),
        };
        let name = shown(&device.name);
        let what = escape(&capital(&name));
        let what = match device.ends {
            Some(at) => t!("devices.ends", device = what, at = when(at, view.now)),
            None => what,
        };
        let button = match device.kind {
            DeviceKind::Trusted => t!("devices.ask_for_the_code"),
            _ => t!("common.sign_out"),
        };
        let out = if device.here {
            t!("devices.this_one").to_owned()
        } else {
            format!(
                "<form method=\"post\" action=\"/devices/end\">{csrf}\
<input type=\"hidden\" name=\"device\" value=\"{}\">\
<button class=\"quiet\" aria-label=\"{button}: {}\">{button}</button></form>",
                escape(&device.id),
                escape(&name),
            )
        };
        format!(
            "<tr><td data-label=\"{t_what}\"><span>{}</span></td><td data-label=\"{t_address}\">{}</td>\
<td data-label=\"{t_signed_in}\">{}</td><td data-label=\"{t_last_used}\">{used}</td><td>{out}</td></tr>",
            what,
            escape(device.address.as_deref().unwrap_or(t!("devices.not_kept"))),
            when(device.since, view.now),
            t_what = t!("devices.what"),
            t_address = t!("devices.address"),
            t_signed_in = t!("devices.signed_in"),
            t_last_used = t!("apps.last_used")
        )
    };
    let list = match view.has(Feature::Devices) {
        true => format!(
            "<p>{t_about}</p>\
<table><thead><tr><th scope=\"col\">{t_what}</th><th scope=\"col\">{t_address}</th><th scope=\"col\">{t_signed_in}</th>\
<th scope=\"col\">{t_last_used}</th><th scope=\"col\">{t_sign_out}</th></tr></thead><tbody>{}</tbody></table>",
            view.devices.iter().map(row).collect::<String>(),
            t_sign_out = t!("common.sign_out"),
            t_what = t!("devices.what"),
            t_address = t!("devices.address"),
            t_about = t!("devices.about"),
            t_signed_in = t!("devices.signed_in"),
            t_last_used = t!("apps.last_used")
        ),
        false => String::new(),
    };
    format!(
        "<section id=\"devices\"><h2>{t_title}</h2>{list}\
<form method=\"post\" action=\"/signout-everywhere\">{csrf}\
<p class=\"hint\">{t_everywhere_hint}</p><button class=\"quiet\">{t_everywhere}</button></form></section>",
        t_everywhere = t!("devices.everywhere"),
        t_title = t!("devices.title"),
        t_everywhere_hint = t!("devices.everywhere_hint")
    )
}

/// What `event` tells its player, as a sentence.
pub(in crate::web) fn says(event: &Event) -> Plain {
    let word = |name: &str| event.details[name].as_str().unwrap_or_default();
    let until = word("until").parse::<Until>().ok().map(|Until(at)| at);
    match event.kind {
        EventKind::SignUp => t!("history.made").into(),
        EventKind::SignUpWaiting => t!("history.made_waiting").into(),
        EventKind::NewDevice => say!("history.new_device", device = shown(word("device"))),
        EventKind::SignedOut => match word("device") {
            "browser" => t!("history.browser_out").into(),
            "launcher" => t!("history.launcher_out").into(),
            "game" => t!("history.game_out").into(),
            _ => t!("history.all_out").into(),
        },
        EventKind::Disowned => t!("history.disowned").into(),
        EventKind::PasswordChanged => match word("how") {
            "link" => t!("history.password_link").into(),
            "code" => t!("history.password_code").into(),
            _ => t!("history.password_page").into(),
        },
        EventKind::EmailChanged => match word("how") {
            "back" => t!("history.email_back").into(),
            "removed" => t!("history.email_removed").into(),
            _ => t!("history.email_changed").into(),
        },
        EventKind::TwoFactorChanged => match word("now") {
            "app" => t!("history.twofa_app").into(),
            "email" => t!("history.twofa_email").into(),
            "trusted" => say!("history.trusted", device = shown(word("device"))),
            "untrusted" => t!("history.untrusted").into(),
            "codes" => t!("history.codes").into(),
            "no-codes" => t!("history.no_codes").into(),
            _ => t!("history.twofa_off").into(),
        },
        EventKind::PasskeyChanged => match word("now") {
            "added" => say!("history.passkey_added", name = word("name")),
            "removed" => say!("history.passkey_removed", name = word("name")),
            _ => t!("history.passkeys_ended").into(),
        },
        EventKind::AppAllowed => say!("history.app_allowed", app = word("name")),
        EventKind::AppWithdrawn => say!("history.app_withdrawn", app = word("name")),
        EventKind::Banned => match until {
            Some(until) => say!("history.banned_until", until),
            None => t!("history.banned").into(),
        },
        EventKind::Muted => match until {
            Some(until) => say!("history.muted_until", until),
            None => t!("history.muted").into(),
        },
        EventKind::TradeBlocked => match until {
            Some(until) => say!("history.trade_blocked_until", until),
            None => t!("history.trade_blocked").into(),
        },
        EventKind::Denied
        | EventKind::PlayerReport
        | EventKind::CheatSignal
        | EventKind::Appeal
        | EventKind::AppRequest
        | EventKind::RareDrop
        | EventKind::ContestWon
        | EventKind::BackupFailed
        | EventKind::ServerUp
        | EventKind::ServerDown => Plain::default(),
    }
}

/// An end as an event has it, as a date.
struct Until(String);

impl std::str::FromStr for Until {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let rfc = time::format_description::well_known::Rfc3339;
        let at = OffsetDateTime::parse(text, &rfc).map_err(|_| ())?;
        Ok(Self(crate::texts::moment(at)))
    }
}

pub(super) fn history(view: &Overview) -> String {
    let rows = view.history.iter().map(|event| {
        format!(
            "<tr><td data-label=\"{t_when}\">{}</td><td data-label=\"{t_what}\">{}</td></tr>",
            when(event.at, view.now),
            escape(&says(event)),
            t_what = t!("devices.what"),
            t_when = t!("history.when")
        )
    });
    let table = match view.history.len() {
        0 => format!("<p>{t_nothing}</p>", t_nothing = t!("history.nothing")),
        _ => format!(
            "<p>{t_last_year}</p>\
<table><thead><tr><th scope=\"col\">{t_when}</th><th scope=\"col\">{t_what}</th></tr></thead><tbody>{}</tbody></table>",
            rows.collect::<String>(),
            t_last_year = t!("history.last_year"),
            t_what = t!("devices.what"),
            t_when = t!("history.when")
        ),
    };
    format!(
        "<section id=\"history\"><h2>{t_title}</h2>{table}</section>",
        t_title = t!("history.title")
    )
}

/// `GET /not-me.js`: the script of [`disown_page`].
pub(in crate::web) fn disown_script() -> Response {
    let script = include_str!("../not-me.js");
    Response::new(200, "text/javascript; charset=utf-8", script)
}

/// The page that the link of a new device's mail opens.
pub(in crate::web) fn disown_page() -> Response {
    let token = Field {
        name: "token",
        label: t!("reset.key"),
        hint: t!("reset.key_hint"),
        input: LINK_KEY,
        value: None,
    };
    let main = format!(
        "<section id=\"not-me\"><h2>{t_title}</h2>\
<p>{t_about}</p>\
<form method=\"post\" action=\"/not-me\">{}<button class=\"danger\">{t_out}</button></form></section>\
<script src=\"/not-me.js\" defer></script>",
        token.html(FormName::Disown, None),
        t_title = t!("disown.title"),
        t_about = t!("disown.about"),
        t_out = t!("disown.out")
    );
    let title = t!("disown.page");
    signed_out(title, t!("disown.unknown"), &main, "", 200).with_policy(LINK_POLICY)
}
