//! The account page's bans: what the player is told of each, and its appeal with the reply.

use libretrv_store::{APPEAL_MAX, AppealRow, SanctionKind, SanctionRow};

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
        "Your appeals"
    } else {
        "Your ban"
    };
    format!("<section id=\"bans\"><h2>{heading}</h2>{facts}{form}{appeals}</section>")
}

fn fact(view: &Overview, ban: &SanctionRow) -> String {
    let until = match ban.ends_at {
        Some(at) => when(at, view.now),
        None => "No end set".to_owned(),
    };
    let why = match &ban.told {
        Some(told) => escape(told),
        None => "The admins gave no reason".to_owned(),
    };
    format!(
        "<dl class=\"facts\"><div><dt>Reason</dt><dd>{why}</dd></div><div><dt>Since</dt><dd>{}</dd></div>\
<div><dt>Until</dt><dd>{until}</dd></div></dl>",
        when(ban.created_at, view.now)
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
<div class=\"field\"><label for=\"appeal-text\">Your appeal</label>\
<textarea id=\"appeal-text\" name=\"text\" rows=\"6\" maxlength=\"{APPEAL_MAX}\" {marks} required>\n{}</textarea>\
<p class=\"hint\" id=\"appeal-text-hint\">The admins read it and reply here. You can send one, of at most \
{APPEAL_MAX} characters.</p>{error}</div><button>Send appeal</button></form>",
        escape(typed)
    )
}

fn sent(view: &Overview, row: &AppealRow) -> String {
    let reply = match &row.answer {
        Some(answer) => {
            let outcome = if answer.lifted {
                "The ban was lifted."
            } else {
                "The ban was kept."
            };
            format!(
                "<h3>Reply, {}</h3><p>{outcome}</p>{}",
                when(answer.at, view.now),
                written(&answer.text)
            )
        }
        None => "<p class=\"hint\">The admins have not replied yet.</p>".to_owned(),
    };
    format!(
        "<h3>Your appeal, {}</h3>{}{reply}",
        when(row.created_at, view.now),
        written(&row.text)
    )
}
