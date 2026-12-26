//! The account page's redeem code and invite link.

use crate::texts::{Html, many, t};

use super::{CODE, Field, FormName, Overview, Refusal, escape};

/// The player's link, as the account page shows it.
#[derive(Debug)]
pub(in crate::web) struct Invites {
    /// The link's address, once there is one.
    pub(in crate::web) link: Option<String>,
    /// The friends who play too little yet, those rewarded, and those who share an address.
    pub(in crate::web) friends: [u32; 3],
    /// The minutes and the mastery rank a friend needs, and the most rewards, when there is a reward.
    pub(in crate::web) reward: Option<(u32, u32, u32)>,
    /// Whether a new player needs an admin's code too.
    pub(in crate::web) needs_code: bool,
}

pub(super) fn redeem(csrf: &str, refused: Option<&Refusal>) -> String {
    let code = Field {
        name: "code",
        label: t!("code.label"),
        hint: t!("redeem.hint"),
        input: CODE,
        value: None,
    };
    format!(
        "<section id=\"redeem\"><h2>{t_title}</h2>\
<p>{t_about}</p>\
<form method=\"post\" action=\"/redeem\">{csrf}{}<button>{t_redeem}</button></form></section>",
        code.html(FormName::Redeem, refused),
        t_title = t!("redeem.title"),
        t_about = t!("redeem.about"),
        t_redeem = t!("redeem.redeem")
    )
}

/// `minutes` as a player reads them.
fn played(minutes: u32) -> Html {
    match (minutes / 60, minutes % 60) {
        (0, minutes) => many!(minutes, "dates.minutes"),
        (hours, 0) => many!(hours, "dates.hours"),
        (hours, minutes) => t!(
            "common.and",
            first = many!(hours, "dates.hours"),
            last = many!(minutes, "dates.minutes")
        ),
    }
}

pub(super) fn section(view: &Overview, csrf: &str) -> String {
    let Some(invites) = &view.invites else {
        return String::new();
    };
    let reward = match invites.reward {
        Some((minutes, mastery, most)) => {
            let (played, most) = (played(minutes), i64::from(most));
            let told = match i64::from(mastery) {
                0 => t!("invites.gift", played, most),
                rank => t!("invites.gift_at_rank", played, rank, most),
            };
            format!("<p>{told}</p>")
        }
        None => format!("<p>{t_no_gift}</p>", t_no_gift = t!("invites.no_gift")),
    };
    let code = match invites.needs_code {
        true => format!(
            "<p class=\"hint\">{t_needs_code}</p>",
            t_needs_code = t!("invites.needs_code")
        ),
        false => String::new(),
    };
    let [open, paid, shared] = invites.friends;
    let friends = match open + paid + shared {
        0 => String::new(),
        _ => format!(
            "<dl class=\"facts\"><div><dt>{t_still_to_play}</dt><dd>{open}</dd></div>\
<div><dt>{t_rewarded}</dt><dd>{paid}</dd></div><div><dt>{t_same_connection}</dt><dd>{shared}</dd></div></dl>",
            t_still_to_play = t!("invites.still_to_play"),
            t_rewarded = t!("invites.rewarded"),
            t_same_connection = t!("invites.same_connection")
        ),
    };
    let link = match &invites.link {
        Some(link) => format!(
            "<div class=\"field\"><label for=\"invite-address\">{t_your_link}</label>\
<input id=\"invite-address\" type=\"text\" readonly value=\"{}\"></div>{friends}\
<form method=\"post\" action=\"/invite-link\">{csrf}<p class=\"hint\">{t_ends_this}</p>\
<button class=\"quiet\">{t_another}</button></form>",
            escape(link),
            t_your_link = t!("invites.your_link"),
            t_ends_this = t!("invites.ends_this"),
            t_another = t!("invites.another")
        ),
        None => format!(
            "{friends}<form method=\"post\" action=\"/invite-link\">{csrf}<button>{t_make}</button></form>",
            t_make = t!("invites.make")
        ),
    };
    format!(
        "<section id=\"invite\"><h2>{t_title}</h2>{reward}{code}{link}</section>",
        t_title = t!("invites.title")
    )
}
