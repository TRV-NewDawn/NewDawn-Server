//! The log of what the page changed: one line per call on stdout, whoever runs the GUI stamps and
//! keeps it. Only the method, whom or what it was for and how it ended: never a text, a code or a
//! Glyph id from the call.

use libretrv_admin::Request;
use serde_json::Value;

/// The parameters that say whom or what a call was for.
const TARGETS: [&str; 6] = ["account", "world", "club", "puppet", "listing", "id"];

/// Longest name taken from a header or a parameter.
const NAME_MAX: usize = 64;

/// The line for `request` of `user`, `done` or refused with a category.
pub(crate) fn line(user: Option<&str>, request: &Request, done: Result<(), &str>) -> String {
    let mut line = format!(
        "admin={} method={}",
        user.map_or_else(|| "-".to_owned(), plain),
        request.method()
    );
    let call = serde_json::to_value(request).unwrap_or_default();
    for name in TARGETS {
        match call.get("params").and_then(|params| params.get(name)) {
            Some(Value::Number(id)) => line.push_str(&format!(" {name}={id}")),
            Some(Value::String(text)) => line.push_str(&format!(" {name}={}", plain(text))),
            _ => {}
        }
    }
    match done {
        Ok(()) => line.push_str(" done"),
        Err(why) => line.push_str(&format!(" refused=\"{why}\"")),
    }
    line
}

/// `text` as one word of a line: a break or a space in it cannot fake another field.
fn plain(text: &str) -> String {
    text.chars()
        .take(NAME_MAX)
        .map(|c| {
            if c.is_alphanumeric() || "-_.@".contains(c) {
                c
            } else {
                '?'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn request(method: &str, params: Value) -> Request {
        Request::from_method_params(method, Some(params)).unwrap()
    }

    #[test]
    fn line_names_target_and_outcome() {
        let ban = request(
            "account.ban",
            json!({"account": 3, "reason": "selling items"}),
        );
        assert_eq!(
            line(Some("aallyn"), &ban, Ok(())),
            "admin=aallyn method=account.ban account=3 done"
        );
        assert_eq!(
            line(None, &ban, Err("not found")),
            "admin=- method=account.ban account=3 refused=\"not found\""
        );
    }

    #[test]
    fn line_keeps_texts_out_and_stays_one_line() {
        let say = request("server.say", json!({"text": "a secret"}));
        assert_eq!(
            line(Some("a\nadmin=b done"), &say, Ok(())),
            "admin=a?admin?b?done method=server.say done"
        );
        let allow = request("account.allow", json!({"glyph_account_id": "123456789"}));
        assert!(!line(None, &allow, Ok(())).contains("123456789"));
    }
}
