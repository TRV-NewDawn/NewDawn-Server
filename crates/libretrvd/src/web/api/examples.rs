//! The part of the API's page that sends a request and shows it in several languages. Without its script the examples
//! stay as they are.

use libretrv_admin::Feature;
use libretrv_admin::http::Response;
use serde_json::{Value, json};

use super::live;
use crate::server::Shared;
use crate::web::page::escape;

pub(super) const SCRIPT: &str = "/api/try.js";

/// The address in the examples until another is picked.
const FIRST: &str = "/api/v1/status";

const CURL: &str = "curl '{url}'";

const JAVASCRIPT: &str = "const answer = await fetch('{url}');
if (!answer.ok) throw new Error(`The answer is ${answer.status}`);
console.log(await answer.json());";

const PYTHON: &str = "import json
import urllib.request

with urllib.request.urlopen('{url}') as answer:
    print(json.load(answer))";

const CSHARP: &str = "using System.Net.Http.Json;
using System.Text.Json;

using var client = new HttpClient();
var data = await client.GetFromJsonAsync<JsonElement>(\"{url}\");
Console.WriteLine(data);";

const RUST: &str = "// cargo add ureq --features json
// cargo add serde_json
fn main() -> Result<(), ureq::Error> {
    let mut answer = ureq::get(\"{url}\").call()?;
    let data: serde_json::Value = answer.body_mut().read_json()?;
    println!(\"{data:#}\");
    Ok(())
}";

const LANGUAGES: [(&str, &str); 5] = [
    ("curl", CURL),
    ("JavaScript", JAVASCRIPT),
    ("Python", PYTHON),
    ("C#", CSHARP),
    ("Rust", RUST),
];

/// `GET /api/try.js`, while the feature is on.
pub(super) fn script(shared: &Shared) -> Option<Response> {
    let script = Response::new(
        200,
        "text/javascript; charset=utf-8",
        include_str!("try.js"),
    );
    shared.feature_on(Feature::ApiTry).then_some(script)
}

/// What the address `path` of the description `whole` takes, for the script.
fn fields(whole: &Value, path: &str) -> Value {
    let takes = whole["paths"][path]["get"]["parameters"].as_array();
    let takes = takes
        .into_iter()
        .flatten()
        .filter(|one| one["in"] != "header");
    let field = |one: &Value| {
        json!({
            "name": one["name"],
            "needed": one["required"] == true,
            "choices": one["schema"]["enum"],
            "about": one["description"],
        })
    };
    takes.map(field).collect()
}

/// The section, for the addresses `public` that anyone may read; empty while the feature is off.
pub(super) fn section<'p>(shared: &Shared, public: impl Iterator<Item = &'p str>) -> String {
    let site = shared.auth.public_url.as_deref();
    let Some(site) = site.filter(|_| shared.feature_on(Feature::ApiTry)) else {
        return String::new();
    };
    let site = site.trim_end_matches('/');
    let whole = super::docs::openapi(shared);
    // The live feed does not end, and so has no answer to show.
    let picks = public.filter(|path| *path != live::PATH).map(|path| {
        let picked = if path == FIRST { " selected" } else { "" };
        let fields = escape(&fields(&whole, path).to_string());
        format!("<option data-fields=\"{fields}\"{picked}>{path}</option>")
    });
    let examples = LANGUAGES.iter().map(|(language, text)| {
        let open = if *language == "curl" { " open" } else { "" };
        let text = escape(&text.replace("{url}", &format!("{site}{FIRST}")));
        format!(
            "<details name=\"language\"{open}><summary>{language}</summary>\
<pre tabindex=\"0\" data-example><code>{text}</code></pre></details>"
        )
    });
    format!(
        "<section id=\"try\"><h2>Try it</h2>\
<p>Pick an address that anyone may read, send it from this page, and take the same request into your program.</p>\
<form id=\"try-form\" data-base=\"{base}\" data-first=\"{FIRST}\" hidden>\
<div class=\"field\"><label for=\"try-path\">Address</label><select id=\"try-path\" name=\"path\">{}</select></div>\
<div id=\"try-fields\"></div><button>Send</button></form>\
<p id=\"try-line\" role=\"status\"></p><pre id=\"try-answer\" tabindex=\"0\" aria-label=\"The answer\" hidden></pre>\
<h3>In your program</h3><div class=\"examples\">{}</div>\
<script src=\"{SCRIPT}\" defer></script></section>",
        picks.collect::<String>(),
        examples.collect::<String>(),
        base = escape(site),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_finds_what_an_address_takes() {
        let whole: Value = serde_json::from_str(include_str!("openapi.json")).unwrap();
        let of = fields(&whole, "/api/v1/boards/{id}");
        assert_eq!(
            (&of[0]["name"], &of[0]["needed"]),
            (&json!("id"), &json!(true))
        );
        assert!(of[1]["choices"].is_array() && of[1]["needed"] == false);
        assert_eq!(fields(&whole, FIRST), json!([]));
        assert_eq!(fields(&whole, "/api/v1/live").as_array().unwrap().len(), 1);
    }

    #[test]
    fn every_example_has_the_address_once() {
        for (language, text) in LANGUAGES {
            assert_eq!(text.matches("{url}").count(), 1, "{language}");
        }
    }
}
