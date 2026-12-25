//! The account page's devices and security history, and the page of a new device's mail.

use libretrv_admin::Feature;
use libretrv_admin::http::Response;
use libretrv_store::{Event, EventKind};
use time::OffsetDateTime;

use super::super::devices::{Device, DeviceKind};
use super::{Field, FormName, LINK_KEY, LINK_POLICY, Overview, escape, signed_out, when};

/// Events of the history shown.
pub(in crate::web) const HISTORY: u32 = 30;

/// `text` with its first letter large.
fn capital(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(|c| c.to_ascii_uppercase());
    first.into_iter().chain(chars).collect()
}

/// What is signed in, each with its way out.
pub(super) fn devices(view: &Overview, csrf: &str) -> String {
    let row = |device: &Device| {
        let used = match (device.here, device.used) {
            (true, _) => "Now".to_owned(),
            (false, Some(at)) => when(at, view.now),
            (false, None) => "Not yet".to_owned(),
        };
        let ends = (device.ends).map(|at| format!(", ends {}", when(at, view.now)));
        let button = match device.kind {
            DeviceKind::Trusted => "Ask for the code",
            _ => "Sign out",
        };
        let out = if device.here {
            "This one".to_owned()
        } else {
            format!(
                "<form method=\"post\" action=\"/devices/end\">{csrf}\
<input type=\"hidden\" name=\"device\" value=\"{}\">\
<button class=\"quiet\" aria-label=\"{button}: {}\">{button}</button></form>",
                escape(&device.id),
                escape(&device.name),
            )
        };
        format!(
            "<tr><td data-label=\"What\"><span>{}</span></td><td data-label=\"Address\">{}</td>\
<td data-label=\"Signed in\">{}</td><td data-label=\"Last used\">{used}</td><td>{out}</td></tr>",
            escape(&capital(&device.name)) + &ends.unwrap_or_default(),
            escape(device.address.as_deref().unwrap_or("Not kept")),
            when(device.since, view.now),
        )
    };
    let list = match view.has(Feature::Devices) {
        true => format!(
            "<p>These are signed in to your account. Signing out the game also ends it where it runs.</p>\
<table><thead><tr><th scope=\"col\">What</th><th scope=\"col\">Address</th><th scope=\"col\">Signed in</th>\
<th scope=\"col\">Last used</th><th scope=\"col\">Sign out</th></tr></thead><tbody>{}</tbody></table>",
            view.devices.iter().map(row).collect::<String>()
        ),
        false => String::new(),
    };
    format!(
        "<section id=\"devices\"><h2>Your devices</h2>{list}\
<form method=\"post\" action=\"/signout-everywhere\">{csrf}\
<p class=\"hint\">Signing out everywhere logs you out of the game and every other browser, withdraws \
your apps, and keeps this browser signed in.</p><button class=\"quiet\">Sign out everywhere</button></form></section>"
    )
}

/// What `event` tells its player, as a sentence.
pub(in crate::web) fn says(event: &Event) -> String {
    let word = |name: &str| event.details[name].as_str().unwrap_or_default();
    let held = |what: &str| {
        let until = word("until").parse::<Until>();
        match until {
            Ok(Until(until)) => format!("{what} until {until}."),
            Err(()) => format!("{what} with no end set."),
        }
    };
    match event.kind {
        EventKind::SignUp => "Your account was made.".to_owned(),
        EventKind::SignUpWaiting => "Your account was made and waited for the admin.".to_owned(),
        EventKind::NewDevice => format!("A new device signed in: {}.", word("device")),
        EventKind::SignedOut => match word("device") {
            "browser" => "A browser was signed out.".to_owned(),
            "launcher" => "A launcher was signed out.".to_owned(),
            "game" => "A game was signed out.".to_owned(),
            _ => "Everything was signed out.".to_owned(),
        },
        EventKind::Disowned => {
            "You said that a sign-in was not yours, and everyone was signed out.".to_owned()
        }
        EventKind::PasswordChanged => match word("how") {
            "link" => "Your password was changed with a mailed link.".to_owned(),
            "code" => "Your password was changed with a code from an admin.".to_owned(),
            _ => "Your password was changed on the account page.".to_owned(),
        },
        EventKind::EmailChanged => match word("how") {
            "back" => "Your email address from before that sign-in was put back.".to_owned(),
            "removed" => {
                "Your email address was removed; the one before belongs to another account now."
                    .to_owned()
            }
            _ => "Your email address was changed.".to_owned(),
        },
        EventKind::TwoFactorChanged => match word("now") {
            "app" => "2FA was turned on with an authenticator app.".to_owned(),
            "email" => "2FA was turned on with codes by mail.".to_owned(),
            "trusted" => format!("{} skips the 2FA code for 30 days.", word("device")),
            "untrusted" => "A browser is asked for the 2FA code again.".to_owned(),
            "codes" => "New recovery codes were made.".to_owned(),
            "no-codes" => "Recovery codes made after that sign-in were ended.".to_owned(),
            _ => "2FA was turned off.".to_owned(),
        },
        EventKind::PasskeyChanged => match word("now") {
            "added" => format!("You added the passkey {}.", word("name")),
            "removed" => format!("You removed the passkey {}.", word("name")),
            _ => "Your passkeys were ended with your old password.".to_owned(),
        },
        EventKind::AppAllowed => format!("You let {} read your data.", word("name")),
        EventKind::AppWithdrawn => format!("You withdrew {}.", word("name")),
        EventKind::Banned => held("You were banned"),
        EventKind::Muted => held("You were muted"),
        EventKind::TradeBlocked => held("You were kept from trading"),
        EventKind::Denied
        | EventKind::PlayerReport
        | EventKind::CheatSignal
        | EventKind::Appeal
        | EventKind::AppRequest
        | EventKind::RareDrop
        | EventKind::ContestWon
        | EventKind::BackupFailed
        | EventKind::ServerUp
        | EventKind::ServerDown => String::new(),
    }
}

/// An end as an event has it, as a date.
struct Until(String);

impl std::str::FromStr for Until {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let rfc = time::format_description::well_known::Rfc3339;
        let at = OffsetDateTime::parse(text, &rfc).map_err(|_| ())?;
        Ok(Self(crate::post::time_text(at)))
    }
}

pub(super) fn history(view: &Overview) -> String {
    let rows = view.history.iter().map(|event| {
        format!(
            "<tr><td data-label=\"When\">{}</td><td data-label=\"What\">{}</td></tr>",
            when(event.at, view.now),
            escape(&says(event))
        )
    });
    let table = match view.history.len() {
        0 => "<p>Nothing has happened to your account yet.</p>".to_owned(),
        _ => format!(
            "<p>What happened to your account in the last year.</p>\
<table><thead><tr><th scope=\"col\">When</th><th scope=\"col\">What</th></tr></thead><tbody>{}</tbody></table>",
            rows.collect::<String>()
        ),
    };
    format!("<section id=\"history\"><h2>Security history</h2>{table}</section>")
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
        label: "Key of the link",
        hint: "What comes after the # in the address of the link we mailed you.",
        input: LINK_KEY,
        value: None,
    };
    let main = format!(
        "<section id=\"not-me\"><h2>This wasn&#39;t me</h2>\
<p>This signs everyone out of your account, withdraws your apps, puts back the email address and 2FA from before \
that sign-in, and asks you for a new password.</p>\
<form method=\"post\" action=\"/not-me\">{}<button class=\"danger\">Sign everyone out</button></form></section>\
<script src=\"/not-me.js\" defer></script>",
        token.html(FormName::Disown, None),
    );
    let title = "<!--server-->: this wasn't me";
    signed_out(title, "A sign-in you do not know", &main, "", 200).with_policy(LINK_POLICY)
}
