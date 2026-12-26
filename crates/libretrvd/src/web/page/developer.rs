//! The developer page: a player's apps, and the form that asks for one.

use std::fmt::Write as _;

use libretrv_admin::http::Response;
use libretrv_admin::{APP_ABOUT_MAX, APP_NAME_MAX, APP_REDIRECTS_MAX, REDIRECT_MAX};
use libretrv_store::app_requests::{AppRequest, RequestState};
use libretrv_store::oauth::App;

use super::super::developer::{Developer, NEW_SECRET, PAGE, Typed};
use super::{
    Field, FormName, Notice, Refusal, document, escape, grouped, notice_line, scope_field,
    scope_text, when,
};
use crate::texts::t;

pub(in crate::web) fn developer_page(
    view: &Developer,
    csrf: &str,
    notice: &Notice,
    typed: &Typed,
) -> Response {
    let csrf = format!("<input type=\"hidden\" name=\"csrf\" value=\"{csrf}\">");
    let header = format!(
        "<h1>{t_title}</h1><p>{}</p>",
        t!("consent.signed_in_as", name = view.player),
        t_title = t!("developer.title")
    );
    let apps: String = view.apps.iter().map(|app| own(app, &csrf)).collect();
    let apps = match view.apps.len() {
        0 => String::new(),
        _ => format!(
            "<section id=\"yours\"><h2>{t_your_apps}</h2>{apps}</section>",
            t_your_apps = t!("developer.your_apps")
        ),
    };
    let last = view.last.as_ref().map(|request| last(view, request));
    let waits = (view.last.as_ref()).is_some_and(|request| request.state == RequestState::Open);
    let form = match (&view.scopes, waits) {
        (_, true) => String::new(),
        (None, false) => {
            format!(
                "<section id=\"ask\"><h2>{t_ask}</h2><p>{t_cannot_ask}</p></section>",
                t_cannot_ask = t!("developer.cannot_ask"),
                t_ask = t!("developer.ask")
            )
        }
        (Some(_), false) => ask(view, &csrf, notice.of(FormName::App), typed),
    };
    let main = format!(
        "{}{apps}{}{form}<section><p><a href=\"/api\">{t_what}</a></p>\
<p><a href=\"/\">{t_to_your_account}</a></p></section>",
        notice_line(notice),
        last.unwrap_or_default(),
        t_what = t!("developer.what"),
        t_to_your_account = t!("common.to_your_account")
    );
    document(t!("developer.page"), &header, &main, "", notice.status())
}

fn own(app: &App, csrf: &str) -> String {
    let state = match (app.disabled_at.is_none(), app.verified) {
        (true, true) => t!("developer.on_verified"),
        (true, false) => t!("developer.on"),
        (false, _) => t!("developer.off"),
    };
    let secret = match app.secret {
        Some(_) => format!(
            "<form method=\"post\" action=\"{NEW_SECRET}\">{csrf}\
<input type=\"hidden\" name=\"app\" value=\"{}\">\
<p class=\"hint\">{t_secret_hint}</p><button class=\"quiet\" aria-label=\"{}\">{t_new_secret}</button></form>",
            app.id,
            t!("developer.new_secret_for", app = app.name),
            t_secret_hint = t!("developer.secret_hint"),
            t_new_secret = t!("developer.new_secret")
        ),
        None => {
            format!(
                "<p class=\"hint\">{t_no_secret}</p>",
                t_no_secret = t!("developer.no_secret")
            )
        }
    };
    format!(
        "<h3>{}</h3><dl class=\"facts\"><div><dt>{t_state}</dt><dd>{state}</dd></div>\
<div><dt>client_id</dt><dd><code>{}</code></dd></div><div><dt>{t_may_ask_for}</dt><dd>{}</dd></div>\
<div><dt>{t_players}</dt><dd>{}</dd></div></dl>{secret}",
        escape(&app.name),
        escape(&app.client_id),
        escape(&app.scopes.join(", ")),
        grouped(app.players.into()),
        t_state = t!("developer.state"),
        t_may_ask_for = t!("developer.may_ask_for"),
        t_players = t!("developer.players")
    )
}

fn last(view: &Developer, request: &AppRequest) -> String {
    let answer = match request.state {
        RequestState::Open => t!("developer.not_answered"),
        RequestState::Approved => t!("developer.approved"),
        RequestState::Refused => t!("developer.refused"),
    };
    let reply = request
        .reply
        .as_deref()
        .map(|reply| format!("<p class=\"written\">{}</p>", escape(reply)));
    format!(
        "<section id=\"last\"><h2>{t_last}</h2><p>{} {answer}</p>{}</section>",
        t!(
            "developer.asked_for",
            app = request.name,
            at = when(request.created_at, view.now)
        ),
        reply.unwrap_or_default(),
        t_last = t!("developer.last")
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
        t!("developer.name"),
        t!("developer.name_hint"),
        &format!("type=\"text\" maxlength=\"{APP_NAME_MAX}\" autocomplete=\"off\""),
        &typed.name,
    );
    let about = text(
        "about",
        t!("developer.about"),
        t!("developer.about_hint"),
        &format!("type=\"text\" maxlength=\"{APP_ABOUT_MAX}\" autocomplete=\"off\""),
        &typed.about,
    );
    let page = text(
        "homepage",
        t!("developer.homepage"),
        t!("developer.homepage_hint"),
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
        "<div class=\"field\"><label for=\"app-redirects\">{t_redirects}</label>\
<textarea id=\"app-redirects\" name=\"redirects\" rows=\"3\" maxlength=\"{max}\" spellcheck=\"false\" \
{marks} required>\n{}</textarea>\
<p class=\"hint\" id=\"app-redirects-hint\">{t_redirects_hint}</p>{}</div>",
        escape(&typed.redirects),
        error.unwrap_or_default(),
        t_redirects = t!("developer.redirects"),
        t_redirects_hint = t!(
            "developer.redirects_hint",
            most = APP_REDIRECTS_MAX.to_string()
        )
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
            scope_text(*scope)
        );
    }
    let public = if typed.public { " checked" } else { "" };
    format!(
        "<section id=\"ask\"><h2>{t_ask}</h2>\
<p>{t_ask_about}</p>\
<form method=\"post\" action=\"{PAGE}\">{csrf}{name}{about}{page}{redirects}\
<fieldset class=\"scopes\" id=\"app-scopes\"><legend>{t_scopes}</legend>\
{}<ul>{scopes}</ul></fieldset>\
<ul class=\"scopes\"><li><input type=\"checkbox\" id=\"app-public\" name=\"public\" value=\"1\"{public}>\
<label for=\"app-public\">{t_public}</label></li></ul>\
<button>{t_send}</button></form></section>",
        why("scopes").unwrap_or_default(),
        t_ask = t!("developer.ask"),
        t_ask_about = t!("developer.ask_about"),
        t_scopes = t!("developer.scopes"),
        t_public = t!("developer.public"),
        t_send = t!("developer.send")
    )
}

/// The page that shows an app's secret, once.
pub(in crate::web) fn secret_page(app: &App, secret: &str) -> Response {
    let main = format!(
        "<section id=\"secret\"><h2>{}</h2>\
<p>{t_copy_now}</p>\
<dl class=\"facts\"><div><dt>client_id</dt><dd><code>{}</code></dd></div></dl>\
<h3>client_secret</h3><p class=\"key written\">{}</p>\
<p><a class=\"button\" href=\"{PAGE}\">{t_copied}</a></p></section>",
        t!("developer.secret_of", app = app.name),
        escape(&app.client_id),
        escape(secret),
        t_copy_now = t!("developer.copy_now"),
        t_copied = t!("developer.copied")
    );
    document(
        t!("developer.page"),
        &format!("<h1>{t_title}</h1>", t_title = t!("developer.title")),
        &main,
        "",
        200,
    )
}
