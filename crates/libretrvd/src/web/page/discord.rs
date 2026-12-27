//! The Discord account on the account page.

use libretrv_admin::http::Response;

use super::{Overview, escape, signed_out};
use crate::texts::t;

pub(super) fn section(view: &Overview, csrf: &str) -> String {
    let state = match &view.discord {
        Some(discord) => format!(
            "<p>{}</p><form method=\"post\" action=\"/discord/disconnect\">{csrf}<button class=\"quiet\">{t_disconnect}</button></form>",
            t!("discord.connected", name = discord.name.as_str()),
            t_disconnect = t!("discord.disconnect")
        ),
        None => format!(
            "<p><a class=\"button\" href=\"/discord/connect\">{t_connect}</a></p>",
            t_connect = t!("discord.connect")
        ),
    };
    format!(
        "<section id=\"discord\"><h2>{t_title}</h2><p>{t_about}</p>{state}</section>",
        t_title = t!("discord.title"),
        t_about = t!("discord.about")
    )
}

/// A page that leads on to `path` of this site by itself.
pub(in crate::web) fn hop(path: &str) -> Response {
    let main = format!(
        "<p><a href=\"{}\">{t_go_on}</a></p>",
        escape(path),
        t_go_on = t!("discord.go_on")
    );
    let title = t!("common.your_account");
    signed_out(title, title, &main, "", 200).with_header("Refresh", format!("0; url={path}"))
}
