//! The Network account on the account page.

use super::{FormName, Overview, Refusal, password_field};
use crate::texts::t;

pub(super) fn section(view: &Overview, csrf: &str, refused: Option<&Refusal>) -> String {
    let state = match view.on_network {
        true => format!(
            "<p>{}</p><form method=\"post\" action=\"/network/disconnect\">{csrf}{}<p class=\"hint\">{}</p>\
<button class=\"quiet\">{}</button></form>",
            t!("network.connected"),
            password_field().html(FormName::NetworkOff, refused),
            t!("network.own_password"),
            t!("network.disconnect")
        ),
        false => format!("<p>{}</p>", t!("network.how")),
    };
    format!(
        "<section id=\"network\"><h2>{}</h2><p>{}</p>{state}</section>",
        t!("network.title"),
        t!("network.about")
    )
}
