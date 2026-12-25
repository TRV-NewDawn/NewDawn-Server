//! The developer page: a player's apps, and the form that asks for one.

use std::fmt::Write as _;

use libretrv_admin::http::Response;
use libretrv_admin::{APP_ABOUT_MAX, APP_NAME_MAX, APP_REDIRECTS_MAX, REDIRECT_MAX};
use libretrv_store::app_requests::{AppRequest, RequestState};
use libretrv_store::oauth::App;

use super::super::developer::{Developer, NEW_SECRET, PAGE, Typed};
use super::{Field, FormName, Notice, Refusal, document, escape, notice_line, scope_field, when};

const TITLE: &str = "<!--server-->: developers";

pub(in crate::web) fn developer_page(
    view: &Developer,
    csrf: &str,
    notice: &Notice,
    typed: &Typed,
) -> Response {
    let csrf = format!("<input type=\"hidden\" name=\"csrf\" value=\"{csrf}\">");
    let header = format!(
        "<h1>Developers</h1><p>You are signed in as {}.</p>",
        escape(&view.player)
    );
    let apps: String = view.apps.iter().map(|app| own(app, &csrf)).collect();
    let apps = match view.apps.len() {
        0 => String::new(),
        _ => format!("<section id=\"yours\"><h2>Your apps</h2>{apps}</section>"),
    };
    let last = view.last.as_ref().map(|request| last(view, request));
    let waits = (view.last.as_ref()).is_some_and(|request| request.state == RequestState::Open);
    let form = match (&view.scopes, waits) {
        (_, true) => String::new(),
        (None, false) => {
            "<section id=\"ask\"><h2>Ask for an app</h2><p>Apps cannot read this server now, so you \
cannot ask for one.</p></section>"
                .to_owned()
        }
        (Some(_), false) => ask(view, &csrf, notice.of(FormName::App), typed),
    };
    let main = format!(
        "{}{apps}{}{form}<section><p><a href=\"/api\">What an app can read</a></p>\
<p><a href=\"/\">To your account</a></p></section>",
        notice_line(notice),
        last.unwrap_or_default(),
    );
    document(TITLE, &header, &main, "", notice.status())
}

fn own(app: &App, csrf: &str) -> String {
    let state = match (app.disabled_at.is_none(), app.verified) {
        (true, true) => "On, verified by the admins",
        (true, false) => "On",
        (false, _) => "Turned off by the admins",
    };
    let secret = match app.secret {
        Some(_) => format!(
            "<form method=\"post\" action=\"{NEW_SECRET}\">{csrf}\
<input type=\"hidden\" name=\"app\" value=\"{}\">\
<p class=\"hint\">A new secret is shown once. The one before stops working, and players have to allow \
the app again.</p><button class=\"quiet\" aria-label=\"New secret for {}\">New secret</button></form>",
            app.id,
            escape(&app.name)
        ),
        None => {
            "<p class=\"hint\">It has no secret, as it runs on players&#39; devices.</p>".to_owned()
        }
    };
    format!(
        "<h3>{}</h3><dl class=\"facts\"><div><dt>State</dt><dd>{state}</dd></div>\
<div><dt>client_id</dt><dd><code>{}</code></dd></div><div><dt>May ask for</dt><dd>{}</dd></div>\
<div><dt>Players</dt><dd>{}</dd></div></dl>{secret}",
        escape(&app.name),
        escape(&app.client_id),
        escape(&app.scopes.join(", ")),
        app.players,
    )
}

fn last(view: &Developer, request: &AppRequest) -> String {
    let answer = match request.state {
        RequestState::Open => "The admins have not answered yet.",
        RequestState::Approved => "The admins approved it.",
        RequestState::Refused => "The admins refused it.",
    };
    let reply = request
        .reply
        .as_deref()
        .map(|reply| format!("<p class=\"written\">{}</p>", escape(reply)));
    format!(
        "<section id=\"last\"><h2>Your last request</h2><p>{}, asked for {}. {answer}</p>{}</section>",
        escape(&request.name),
        when(request.created_at, view.now),
        reply.unwrap_or_default()
    )
}

fn ask(view: &Developer, csrf: &str, refused: Option<&Refusal>, typed: &Typed) -> String {
    let text = |name, label, hint: &str, input: &str, value: &str| {
        let field = Field {
            name,
            label,
            hint,
            input,
            value: Some(value),
        };
        field.html(FormName::App, refused)
    };
    let name = text(
        "name",
        "Name",
        "Players see it.",
        &format!("type=\"text\" maxlength=\"{APP_NAME_MAX}\" autocomplete=\"off\""),
        &typed.name,
    );
    let about = text(
        "about",
        "What it is for",
        "One sentence. Players see it.",
        &format!("type=\"text\" maxlength=\"{APP_ABOUT_MAX}\" autocomplete=\"off\""),
        &typed.about,
    );
    let page = text(
        "homepage",
        "Its page (optional)",
        "It starts with https://.",
        "type=\"url\" autocomplete=\"off\"",
        &typed.homepage,
    );
    let page = page.replace(" required>", ">");
    let why = |name: &str| {
        let refusal = refused.filter(|refusal| refusal.field == Some(name))?;
        Some(format!(
            "<p class=\"error\" id=\"app-{name}-error\">{}</p>",
            escape(&refusal.why)
        ))
    };
    let error = why("redirects");
    let marks = if error.is_some() {
        "aria-describedby=\"app-redirects-hint app-redirects-error\" aria-invalid=\"true\" autofocus"
    } else {
        "aria-describedby=\"app-redirects-hint\""
    };
    let max = APP_REDIRECTS_MAX * (REDIRECT_MAX + 1);
    let redirects = format!(
        "<div class=\"field\"><label for=\"app-redirects\">Where players go back to</label>\
<textarea id=\"app-redirects\" name=\"redirects\" rows=\"3\" maxlength=\"{max}\" spellcheck=\"false\" \
{marks} required>\n{}</textarea>\
<p class=\"hint\" id=\"app-redirects-hint\">The app&#39;s redirect_uri, to the letter. Up to \
{APP_REDIRECTS_MAX}, one a line.</p>{}</div>",
        escape(&typed.redirects),
        error.unwrap_or_default()
    );
    let mut scopes = String::new();
    for scope in view.scopes.iter().flatten() {
        let field = scope_field(*scope);
        let checked = if typed.scopes.contains(scope) {
            " checked"
        } else {
            ""
        };
        let _ = write!(
            scopes,
            "<li><input type=\"checkbox\" id=\"{field}\" name=\"{field}\" value=\"1\"{checked}>\
<label for=\"{field}\">{}</label></li>",
            escape(scope.text())
        );
    }
    let public = if typed.public { " checked" } else { "" };
    format!(
        "<section id=\"ask\"><h2>Ask for an app</h2>\
<p>An app can read what a player lets it read. The admins look at each request.</p>\
<form method=\"post\" action=\"{PAGE}\">{csrf}{name}{about}{page}{redirects}\
<fieldset class=\"scopes\" id=\"app-scopes\"><legend>What it asks players for, as they read it</legend>\
{}<ul>{scopes}</ul></fieldset>\
<ul class=\"scopes\"><li><input type=\"checkbox\" id=\"app-public\" name=\"public\" value=\"1\"{public}>\
<label for=\"app-public\">It runs on players&#39; devices or in their browsers, so it can keep no \
secret</label></li></ul>\
<button>Send request</button></form></section>",
        why("scopes").unwrap_or_default()
    )
}

/// The page that shows an app's secret, once.
pub(in crate::web) fn secret_page(app: &App, secret: &str) -> Response {
    let main = format!(
        "<section id=\"secret\"><h2>The new secret of {}</h2>\
<p>Copy it now: this page shows it only once. Keep it on your server and out of the app&#39;s code.</p>\
<dl class=\"facts\"><div><dt>client_id</dt><dd><code>{}</code></dd></div></dl>\
<h3>client_secret</h3><p class=\"key written\">{}</p>\
<p><a class=\"button\" href=\"{PAGE}\">I have copied it</a></p></section>",
        escape(&app.name),
        escape(&app.client_id),
        escape(secret),
    );
    document(TITLE, "<h1>Developers</h1>", &main, "", 200)
}
