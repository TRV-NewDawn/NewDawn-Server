//! The account page's bans: what the player is told of each, and its appeal with the reply.

use libretrv_store::{APPEAL_MAX, AppealRow, SanctionKind, SanctionRow};

use crate::texts::t;

use super::{Overview, Refusal, escape, when};

/// `text` as its player or an admin wrote it, lines and all.
fn written(text: &str) -> String {
    format!("<p class=\"written\">{}</p>", escape(text))
}

/// The bans in force and the appeals; empty without any.
pub(super) fn section(view: &Overview, csrf: &str, refused: Option<&Refusal>) -> String {
    let of_ban = |row: &&SanctionRow| row.kind == SanctionKind::Ban;
    let bans: Vec<&SanctionRow> = view.sanctions.iter().filter(of_ban).collect();
    if bans.is_empty() && view.appeals.is_empty() {
        return String::new();
    }
    let facts: String = bans.iter().map(|ban| fact(view, ban)).collect();
    let appeals: String = view.appeals.iter().map(|row| sent(view, row)).collect();
    let appealed = |ban: &SanctionRow| view.appeals.iter().any(|row| row.sanction == ban.id);
    let form = match bans.first() {
        Some(ban) if !bans.iter().any(|ban| appealed(ban)) => form(ban.id, csrf, refused),
        _ => String::new(),
    };
    let heading = if bans.is_empty() {
        t!("bans.your_appeals")
    } else {
        t!("bans.title")
    };
    format!("<section id=\"bans\"><h2>{heading}</h2>{facts}{form}{appeals}</section>")
}

fn fact(view: &Overview, ban: &SanctionRow) -> String {
    let until = match ban.ends_at {
        Some(at) => when(at, view.now),
        None => t!("bans.no_end").into(),
    };
    let why = match &ban.told {
        Some(told) => escape(told),
        None => t!("bans.no_reason").into(),
    };
    format!(
        "<dl class=\"facts\"><div><dt>{t_reason}</dt><dd>{why}</dd></div><div><dt>{t_since}</dt><dd>{}</dd></div>\
<div><dt>{t_until}</dt><dd>{until}</dd></div></dl>",
        when(ban.created_at, view.now),
        t_reason = t!("bans.reason"),
        t_since = t!("bans.since"),
        t_until = t!("bans.until")
    )
}

fn form(ban: i64, csrf: &str, refused: Option<&Refusal>) -> String {
    let typed = refused.map_or("", |refusal| refusal.typed.as_str());
    let (error, marks) = match refused.filter(|refusal| refusal.field == Some("text")) {
        Some(refusal) => (
            format!(
                "<p class=\"error\" id=\"appeal-text-error\">{}</p>",
                escape(&refusal.why)
            ),
            "aria-describedby=\"appeal-text-hint appeal-text-error\" aria-invalid=\"true\" autofocus",
        ),
        None => (String::new(), "aria-describedby=\"appeal-text-hint\""),
    };
    format!(
        "<form method=\"post\" action=\"/appeal\">{csrf}<input type=\"hidden\" name=\"ban\" value=\"{ban}\">\
<div class=\"field\"><label for=\"appeal-text\">{t_your_appeal}</label>\
<textarea id=\"appeal-text\" name=\"text\" rows=\"6\" maxlength=\"{APPEAL_MAX}\" {marks} required>\n{}</textarea>\
<p class=\"hint\" id=\"appeal-text-hint\">{t_hint}</p>{error}</div><button>{t_send}</button></form>",
        escape(typed),
        t_hint = t!(
            "bans.hint",
            most = i64::try_from(APPEAL_MAX).unwrap_or(i64::MAX)
        ),
        t_send = t!("bans.send"),
        t_your_appeal = t!("bans.your_appeal")
    )
}

fn sent(view: &Overview, row: &AppealRow) -> String {
    let reply = match &row.answer {
        Some(answer) => {
            let outcome = if answer.lifted {
                t!("bans.lifted")
            } else {
                t!("bans.kept")
            };
            format!(
                "<h3>{}</h3><p>{outcome}</p>{}",
                t!("bans.reply", at = when(answer.at, view.now)),
                written(&answer.text)
            )
        }
        None => format!(
            "<p class=\"hint\">{t_no_reply}</p>",
            t_no_reply = t!("bans.no_reply")
        ),
    };
    format!(
        "<h3>{}</h3>{}{reply}",
        t!("bans.your_appeal_of", at = when(row.created_at, view.now)),
        written(&row.text)
    )
}
