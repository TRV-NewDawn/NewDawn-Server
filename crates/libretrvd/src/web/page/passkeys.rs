//! The passkeys on the account page, and the two pages whose script asks the browser for one.

use libretrv_admin::http::Response;
use libretrv_store::passkeys::{PASSKEY_NAME_MAX, PASSKEYS_MAX, PasskeyRow};

use super::{
    Field, FormName, LINK_POLICY, Notice, Overview, PASSWORD, Refusal, escape, notice_line, open,
    signed_out, unfolds, when,
};

const PASSKEY_NAME: &str =
    "type=\"text\" autocomplete=\"off\" maxlength=\"40\" placeholder=\"My phone\"";
const _: () = assert!(PASSKEY_NAME_MAX == 40);

const NOW: Field<'static> = Field {
    name: "password",
    label: "Password",
    hint: "",
    input: PASSWORD,
    value: None,
};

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
            "<tr><td data-label=\"Name\">{}</td><td data-label=\"Added\">{}</td><td data-label=\"Last used\">{}</td></tr>",
            escape(&key.name),
            when(key.created_at, view.now),
            used.unwrap_or_else(|| "Not yet".to_owned()),
        )
    };
    let list = match &view.passkeys[..] {
        [] => String::new(),
        keys => format!(
            "<table><thead><tr><th scope=\"col\">Name</th><th scope=\"col\">Added</th><th scope=\"col\">Last used</th></tr>\
</thead><tbody>{}</tbody></table>",
            keys.iter().map(row).collect::<String>()
        ),
    };
    let name = Field {
        name: "name",
        label: "Name for it",
        hint: "So that you know it again in this list.",
        input: PASSKEY_NAME,
        value: None,
    };
    let form = match view.passkeys.len() < PASSKEYS_MAX as usize {
        true => format!(
            "<details class=\"change\"{}>{}<form method=\"post\" action=\"/passkeys\">{csrf}{}{}\
<button>Add a passkey</button></form></details>",
            open(add),
            unfolds("Add a passkey"),
            name.html(FormName::Passkey, add),
            NOW.html(FormName::Passkey, add),
        ),
        false => {
            "<p class=\"hint\">You have as many passkeys as an account may have.</p>".to_owned()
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
<div class=\"field\"><label for=\"passkey-which\">Passkey</label><select id=\"passkey-which\" name=\"passkey\">{}\
</select></div>{}<button class=\"danger\">Remove it</button></form></details>",
                open(remove),
                unfolds("Remove a passkey"),
                options.collect::<String>(),
                NOW.html(FormName::PasskeyOff, remove),
            )
        }
    };
    format!(
        "<section id=\"passkeys\"><h2>Passkeys</h2>\
<p>A passkey signs you in on this site with your fingerprint, your face or your phone, without the password and the \
2FA code. The game still asks for your password.</p>{list}{form}{out}</section>"
    )
}

/// The form that `passkey.js` fills in, which `ask`s the browser to `how`.
fn form(ask: &str, how: &str, path: &str, csrf: &str, button: &str) -> String {
    format!(
        "<form id=\"passkey\" method=\"post\" action=\"{path}\" data-how=\"{how}\" data-ask=\"{}\">{csrf}\
<input type=\"hidden\" name=\"answer\"><p class=\"error\" id=\"passkey-line\" role=\"status\" hidden></p>\
<button>{button}</button></form><noscript><p class=\"error\">Turn on JavaScript for this page: a passkey needs it.</p>\
</noscript><script src=\"/passkey.js\" defer></script>",
        escape(ask)
    )
}

/// The page that makes a passkey.
pub(in crate::web) fn new_passkey_page(ask: &str, csrf: &str) -> Response {
    let csrf = format!("<input type=\"hidden\" name=\"csrf\" value=\"{csrf}\">");
    let main = format!(
        "<section><h2>Make your passkey</h2><p>Your browser asks where to keep it.</p>{}</section>\
<p><a href=\"/#passkeys\">Back to your account</a></p>",
        form(ask, "create", "/passkeys/new", &csrf, "Make the passkey"),
    );
    let title = "<!--server-->: make a passkey";
    signed_out(title, "Your account", &main, "", 200).with_policy(LINK_POLICY)
}

/// The page that signs in with a passkey.
pub(in crate::web) fn passkey_page(ask: &str, notice: &Notice) -> Response {
    let main = format!(
        "{}<section><h2>Sign in with a passkey</h2><p>Your browser asks for one that you added on your account page.</p>\
{}</section><p><a href=\"/signin\">Use my password</a></p>",
        notice_line(notice),
        form(ask, "get", "/signin/passkey", "", "Use a passkey"),
    );
    let title = "<!--server-->: sign in with a passkey";
    signed_out(title, "Your account", &main, "", notice.status()).with_policy(LINK_POLICY)
}
