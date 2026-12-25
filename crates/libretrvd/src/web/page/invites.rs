//! The account page's redeem code and invite link.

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
        label: "Code",
        hint: "Each code works once for you.",
        input: CODE,
        value: None,
    };
    format!(
        "<section id=\"redeem\"><h2>Redeem a code</h2>\
<p>The gift of a code waits in your Claims window in the game.</p>\
<form method=\"post\" action=\"/redeem\">{csrf}{}<button>Redeem</button></form></section>",
        code.html(FormName::Redeem, refused)
    )
}

/// `minutes` as a player reads them.
fn played(minutes: u32) -> String {
    let some = |n: u32, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    match (minutes / 60, minutes % 60) {
        (0, minutes) => some(minutes, "minute"),
        (hours, 0) => some(hours, "hour"),
        (hours, minutes) => format!("{} and {}", some(hours, "hour"), some(minutes, "minute")),
    }
}

pub(super) fn section(view: &Overview, csrf: &str) -> String {
    let Some(invites) = &view.invites else {
        return String::new();
    };
    let reward = match invites.reward {
        Some((minutes, mastery, most)) => {
            let rank = match mastery {
                0 => String::new(),
                rank => format!(" and reached mastery rank {rank}"),
            };
            format!(
                "<p>You get a gift in your Claims window for each friend who signs up with your link, once they have \
played for {}{rank}. At most {most} friends count, and nobody who shares an internet connection with you or \
with another of them.</p>",
                played(minutes)
            )
        }
        None => "<p>Friends who sign up with your link count as invited by you.</p>".to_owned(),
    };
    let code = match invites.needs_code {
        true => "<p class=\"hint\">New players also need an invite code from the admin now.</p>",
        false => "",
    };
    let [open, paid, shared] = invites.friends;
    let friends = match open + paid + shared {
        0 => String::new(),
        _ => format!(
            "<dl class=\"facts\"><div><dt>Still to play</dt><dd>{open}</dd></div>\
<div><dt>Rewarded</dt><dd>{paid}</dd></div><div><dt>Same connection</dt><dd>{shared}</dd></div></dl>"
        ),
    };
    let link = match &invites.link {
        Some(link) => format!(
            "<div class=\"field\"><label for=\"invite-address\">Your link</label>\
<input id=\"invite-address\" type=\"text\" readonly value=\"{}\"></div>{friends}\
<form method=\"post\" action=\"/invite-link\">{csrf}<p class=\"hint\">The link you have now stops working.</p>\
<button class=\"quiet\">Make another link</button></form>",
            escape(link)
        ),
        None => format!(
            "{friends}<form method=\"post\" action=\"/invite-link\">{csrf}<button>Make my link</button></form>"
        ),
    };
    format!("<section id=\"invite\"><h2>Invite friends</h2>{reward}{code}{link}</section>")
}
