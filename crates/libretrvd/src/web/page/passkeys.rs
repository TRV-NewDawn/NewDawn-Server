//! The passkeys on the account page, and the two pages whose script asks the browser for one.

use libretrv_admin::http::Response;
use libretrv_store::passkeys::{PASSKEY_NAME_MAX, PASSKEYS_MAX, PasskeyRow};

use super::{
    Field, FormName, LINK_POLICY, Notice, Overview, Refusal, escape, notice_line, open,
    password_field, signed_out, unfolds, when,
};
use crate::texts::{for_script, t};

const _: () = assert!(PASSKEY_NAME_MAX == 40);

/// `GET /passkey.js`.
pub(in crate::web) fn passkey_script() -> Response {
    let script = include_str!("../passkey.js");
    Response::new(200, "text/javascript; charset=utf-8", script)
}

pub(super) fn section(
    view: &Overview,
    csrf: &str,
    (add, remove): (Option<&Refusal>, Option<&Refusal>),
) -> String {
    let row = |key: &PasskeyRow| {
        let used = key.used_at.map(|at| when(at, view.now));
        format!(
            "<tr><td data-label=\"{t_name}\">{}</td><td data-label=\"{t_added}\">{}</td><td data-label=\"{t_last_used}\">{}</td></tr>",
            escape(&key.name),
            when(key.created_at, view.now),
            used.unwrap_or_else(|| t!("apps.not_yet").into()),
            t_name = t!("passkeys.name"),
            t_added = t!("passkeys.added"),
            t_last_used = t!("apps.last_used")
        )
    };
    let list = match &view.passkeys[..] {
        [] => String::new(),
        keys => format!(
            "<table><thead><tr><th scope=\"col\">{t_name}</th><th scope=\"col\">{t_added}</th><th scope=\"col\">{t_last_used}</th></tr>\
</thead><tbody>{}</tbody></table>",
            keys.iter().map(row).collect::<String>(),
            t_name = t!("passkeys.name"),
            t_added = t!("passkeys.added"),
            t_last_used = t!("apps.last_used")
        ),
    };
    let input = format!(
        "type=\"text\" autocomplete=\"off\" maxlength=\"40\" placeholder=\"{}\"",
        t!("passkeys.example")
    );
    let name = Field {
        name: "name",
        label: t!("passkeys.name_for_it"),
        hint: t!("passkeys.name_hint"),
        input: &input,
        value: None,
    };
    let form = match view.passkeys.len() < PASSKEYS_MAX as usize {
        true => format!(
            "<details class=\"change\"{}>{}<form method=\"post\" action=\"/passkeys\">{csrf}{}{}\
<button>{t_add}</button></form></details>",
            open(add),
            unfolds(t!("passkeys.add")),
            name.html(FormName::Passkey, add),
            password_field().html(FormName::Passkey, add),
            t_add = t!("passkeys.add")
        ),
        false => {
            format!(
                "<p class=\"hint\">{t_most}</p>",
                t_most = t!("passkeys.most")
            )
        }
    };
    let out = match &view.passkeys[..] {
        [] => String::new(),
        keys => {
            let options = keys.iter();
            let options = options.map(|key| {
                format!(
                    "<option value=\"{}\">{}</option>",
                    key.id,
                    escape(&key.name)
                )
            });
            format!(
                "<details class=\"change\"{}>{}<form method=\"post\" action=\"/passkeys/remove\">{csrf}\
<div class=\"field\"><label for=\"passkey-which\">{t_passkey}</label><select id=\"passkey-which\" name=\"passkey\">{}\
</select></div>{}<button class=\"danger\">{t_remove_it}</button></form></details>",
                open(remove),
                unfolds(t!("passkeys.remove")),
                options.collect::<String>(),
                password_field().html(FormName::PasskeyOff, remove),
                t_passkey = t!("passkeys.passkey"),
                t_remove_it = t!("passkeys.remove_it")
            )
        }
    };
    format!(
        "<section id=\"passkeys\"><h2>{t_title}</h2>\
<p>{t_about}</p>{list}{form}{out}</section>",
        t_title = t!("passkeys.title"),
        t_about = t!("passkeys.about")
    )
}

/// The form that `passkey.js` fills in, which `ask`s the browser to `how`.
fn form(ask: &str, how: &str, path: &str, csrf: &str, button: &str) -> String {
    format!(
        "<form id=\"passkey\"{words} method=\"post\" action=\"{path}\" data-how=\"{how}\" data-ask=\"{}\">{csrf}\
<input type=\"hidden\" name=\"answer\"><p class=\"error\" id=\"passkey-line\" role=\"status\" hidden></p>\
<button>{button}</button></form><noscript><p class=\"error\">{t_needs_javascript}</p>\
</noscript><script src=\"/passkey.js\" defer></script>",
        escape(ask),
        words = for_script(&[
            ("cannot", t!("passkeys.cannot")),
            ("have_it", t!("passkeys.have_it")),
            ("again", t!("passkeys.again"))
        ]),
        t_needs_javascript = t!("passkeys.needs_javascript")
    )
}

/// The page that makes a passkey.
pub(in crate::web) fn new_passkey_page(ask: &str, csrf: &str) -> Response {
    let csrf = format!("<input type=\"hidden\" name=\"csrf\" value=\"{csrf}\">");
    let main = format!(
        "<section><h2>{t_make_your}</h2><p>{t_where}</p>{}</section>\
<p><a href=\"/#passkeys\">{t_back}</a></p>",
        form(ask, "create", "/passkeys/new", &csrf, t!("passkeys.make")),
        t_make_your = t!("passkeys.make_your"),
        t_where = t!("passkeys.where"),
        t_back = t!("passkeys.back")
    );
    let title = t!("passkeys.page_make");
    signed_out(title, t!("common.your_account"), &main, "", 200).with_policy(LINK_POLICY)
}

/// The page that signs in with a passkey.
pub(in crate::web) fn passkey_page(ask: &str, notice: &Notice) -> Response {
    let main = format!(
        "{}<section><h2>{t_with_passkey}</h2><p>{t_asks}</p>\
{}</section><p><a href=\"/signin\">{t_use_password}</a></p>",
        notice_line(notice),
        form(ask, "get", "/signin/passkey", "", t!("passkeys.use")),
        t_with_passkey = t!("signin.with_passkey"),
        t_asks = t!("passkeys.asks"),
        t_use_password = t!("passkeys.use_password")
    );
    let title = t!("passkeys.page_sign_in");
    signed_out(title, t!("common.your_account"), &main, "", notice.status())
        .with_policy(LINK_POLICY)
}
