//! The API's own page (`/api`) and its OpenAPI description.

use libretrv_admin::http::Response;
use libretrv_admin::{ApiPart, ApiScope};
use serde_json::Value;

use super::{
    AUTHORIZE, DEVICE, METADATA, PRIVATE_PER_MINUTE, PUBLIC_PER_MINUTE, REVOKE,
    SEARCHES_PER_MINUTE, TOKEN, device, examples, live, openid,
};
use crate::server::Shared;
use crate::texts::t;
use crate::web::page::{self, escape};

/// What anyone may read.
const PUBLIC: [(&str, &str); 24] = [
    (
        "/api/v1/status",
        "The server's name, build and players online",
    ),
    (
        "/api/v1/status/parts",
        "Whether the game, signing in, downloads and mail work, now and on each of the last 90 days",
    ),
    ("/api/v1/boards", "The leaderboards"),
    (
        "/api/v1/boards/{id}",
        "A leaderboard's places; takes period (current or last), page and per_page (at most 100)",
    ),
    (
        "/api/v1/players/{name}",
        "The classes, mastery, power rank, badges, titles and club of a player whose profile is public",
    ),
    ("/api/v1/players/by-id/{id}", "The same, by account number"),
    (
        "/api/v1/players/{name}/boards",
        "That player's places on the leaderboards",
    ),
    (
        "/api/v1/players/by-id/{id}/boards",
        "The same, by account number",
    ),
    (
        "/api/v1/players",
        "The players with a public profile whose name starts with name, at least 3 letters; 20 at most",
    ),
    (
        "/api/v1/market",
        "What the Marketplace asks for each item; takes item, name, page and per_page",
    ),
    (
        "/api/v1/market/history",
        "What the Marketplace asked for the item that item names on each of the last 90 days",
    ),
    (
        "/api/v1/clubs",
        "The clubs, the highest level first; takes name, page and per_page",
    ),
    (
        "/api/v1/clubs/{id}",
        "A club, with its message and the members whose profile is public",
    ),
    (
        "/api/v1/winners",
        "The contests that ended last and their first three",
    ),
    (
        "/api/v1/winners/{board}",
        "All winners of one of those contests; takes page and per_page",
    ),
    (
        "/api/v1/winners/past",
        "The first three of every contest that ended, the last one first; takes page and per_page",
    ),
    (
        "/api/v1/winners/hall",
        "How often each player came first, second and third in those; takes page and per_page",
    ),
    (
        "/api/v1/events",
        "What the event calendar has on and what comes next; takes days (30, at most 90), page and per_page",
    ),
    (
        "/api/v1/news",
        "The news and patch notes, the newest first; takes page and per_page",
    ),
    ("/api/v1/news/{id}", "One of those with its whole text"),
    (
        "/api/v1/goals",
        "What all players work toward together and how far they are, the newest first",
    ),
    (
        live::PATH,
        "Rare drops, contests won and the server's state as they happen, as server-sent events; takes kinds",
    ),
    ("/api/v1/scopes", "What an app may ask a player for"),
    ("/api/v1/openapi.json", "All of this as OpenAPI"),
];

/// Where an app's developer reads its numbers.
const USAGE: &str = "/api/v1/app/usage";

/// Where the server's own bot reads what happened; the page does not tell of it, as no other app may.
#[cfg(test)]
const FEED: &str = "/api/v1/app/events";

/// What each collection holds, for the scope of the collections.
const ENTRIES: &str = "/api/v1/me/collections/entries";

/// The address that `scope` reads.
fn address(scope: ApiScope) -> String {
    match scope {
        ApiScope::Openid => openid::USERINFO.to_owned(),
        ApiScope::Profile => "/api/v1/me".to_owned(),
        _ => format!("/api/v1/me/{scope}"),
    }
}

/// The OpenAPI description, with this server's addresses in it.
pub(super) fn openapi(shared: &Shared) -> Value {
    let site = shared.auth.public_url.as_deref().unwrap_or_default();
    let text = include_str!("openapi.json").replace("{site}", site);
    let mut whole: Value = serde_json::from_str(&text).unwrap_or_default();
    if let Some(paths) = whole["paths"].as_object_mut() {
        paths.retain(|path, _| on(shared, path));
    }
    if !openid::on(shared) {
        without_openid(&mut whole);
    }
    whole
}

/// Takes from the description what [`openid`] adds to the addresses of plain OAuth.
fn without_openid(whole: &mut Value) {
    let own = ["nonce", "prompt", "max_age"];
    if let Some(asked) = whole["paths"][AUTHORIZE]["get"]["parameters"].as_array_mut() {
        asked.retain(|one| !own.iter().any(|name| one["name"] == *name));
    }
    let flow = &mut whole["components"]["securitySchemes"]["player"]["flows"]["authorizationCode"];
    if let Some(scopes) = flow["scopes"].as_object_mut() {
        scopes.remove(ApiScope::Openid.name());
    }
    let tokens = &mut whole["components"]["schemas"]["Tokens"]["properties"];
    if let Some(tokens) = tokens.as_object_mut() {
        tokens.remove("id_token");
    }
}

/// Whether what the documented address `path` needs is on.
fn on(shared: &Shared, path: &str) -> bool {
    let needs = |part: ApiPart| match part {
        ApiPart::Status => path.starts_with("/api/v1/status"),
        ApiPart::Boards => path.contains("/boards"),
        ApiPart::Players => path.starts_with("/api/v1/players"),
        ApiPart::Market => path.starts_with("/api/v1/market"),
        ApiPart::ClubList => path.starts_with("/api/v1/clubs"),
        ApiPart::Winners => path.starts_with("/api/v1/winners"),
        ApiPart::Events => path == "/api/v1/events",
        ApiPart::Own(ApiScope::Openid) => {
            [openid::CONFIG, openid::KEYS, openid::USERINFO].contains(&path)
        }
        ApiPart::Own(ApiScope::Collections) => path.starts_with("/api/v1/me/collections"),
        ApiPart::Own(scope) => path == address(scope),
    };
    if path.starts_with("/api/v1/news") && !crate::web::open::shown(shared, "/news") {
        return false;
    }
    if path == "/api/v1/goals" && !crate::web::open::shown(shared, "/goals") {
        return false;
    }
    if path == ENTRIES && !crate::web::open::shown(shared, crate::web::open::collections::HOME) {
        return false;
    }
    if path == live::PATH && !live::on(shared) {
        return false;
    }
    ApiPart::all().all(|part| !needs(part) || shared.api_part_on(part))
}

/// `GET /api`.
pub(super) fn page(shared: &Shared) -> Response {
    let public = || PUBLIC.iter().filter(|(path, _)| on(shared, path));
    let tries = examples::section(shared, public().map(|(path, _)| *path));
    let rows = public().map(|(path, what)| {
        format!("<tr><td data-label=\"{t_address}\"><code>{path}</code></td><td data-label=\"{t_what}\">{what}</td></tr>", t_address = t!("api.address"), t_what = t!("api.what"))
    });
    let scopes = shared.api_scopes();
    let entries = scopes.iter().find(|scope| **scope == ApiScope::Collections);
    let entries = entries.filter(|_| on(shared, ENTRIES)).map(|scope| {
        let what = "What each collection holds, whether the player has it and where it comes from";
        (*scope, ENTRIES.to_owned(), what)
    });
    let scopes = scopes
        .iter()
        .map(|scope| (*scope, address(*scope), scope.text()));
    let scopes = scopes.chain(entries).map(|(scope, address, what)| {
        format!(
            "<tr><td data-label=\"{t_scope}\"><code>{scope}</code></td>\
<td data-label=\"{t_address}\"><code>{address}</code></td><td data-label=\"{t_what}\">{}</td></tr>",
            escape(what),
            t_address = t!("api.address"),
            t_what = t!("api.what"),
            t_scope = t!("api.scope")
        )
    });
    let sign_in = match openid::on(shared) {
        true => format!(
            "<section id=\"openid\"><h2>{title}</h2>\
<p lang=\"en\">A website lets players sign in with their account here by OpenID Connect. <code>{config}</code> has the addresses; \
most libraries need only that, the client_id and the client_secret.</p>\
<ol lang=\"en\"><li>Ask for the scope openid, with others if you need them, and a nonce of your own.</li>\
<li>The answer of <code>{TOKEN}</code> has an id_token beside the other tokens, signed with RS256 by a key of \
<code>{keys}</code>. It counts for 10 minutes.</li>\
<li>Its sub is the account number, which never changes. Its name and preferred_username are the In-Game Name, which \
can change, and are not there while the player has none.</li></ol>\
<p lang=\"en\"><code>{user}</code> gives the same to the access token. No login name or email address is ever given.</p></section>",
            title = t!("api.sign_in_with", name = shared.auth.name),
            config = openid::CONFIG,
            keys = openid::KEYS,
            user = openid::USERINFO,
        ),
        false => String::new(),
    };
    let main = format!(
        "<section id=\"public\"><h2>{t_for_everyone}</h2>\
<p>{t_no_key}</p>\
<table><thead><tr><th scope=\"col\">{t_address}</th><th scope=\"col\">{t_gives}</th></tr></thead>\
<tbody lang=\"en\">{}</tbody></table></section>{tries}\
<section id=\"private\"><h2>{t_consent}</h2>\
<p lang=\"en\">An app that the admin registered sends the player to <code>{AUTHORIZE}</code>. The player picks what the app may \
see, and the app gets a token that reads only that. Send it as <code>Authorization: Bearer</code>.</p>\
<table><thead><tr><th scope=\"col\">{t_scope}</th><th scope=\"col\">{t_address}</th><th scope=\"col\">{t_gives}</th>\
</tr></thead><tbody lang=\"en\">{}</tbody></table></section>\
<section id=\"oauth\"><h2>OAuth</h2>\
<p lang=\"en\">It is OAuth 2.0 with the authorization code flow and PKCE (S256). <code>{METADATA}</code> has the addresses.</p>\
<ol lang=\"en\"><li>Send the player to <code>{AUTHORIZE}</code> with response_type=code, client_id, redirect_uri, scope, state, \
code_challenge and code_challenge_method=S256.</li>\
<li>The player comes back to redirect_uri with a code that works once, for 60 seconds.</li>\
<li>Post grant_type=authorization_code, code, redirect_uri and code_verifier to <code>{TOKEN}</code>.</li>\
<li>The access token works for 15 minutes. Post grant_type=refresh_token and refresh_token for a new pair; the refresh \
token before it stops working.</li>\
<li>Post a token to <code>{REVOKE}</code> to end it.</li></ol>\
<p lang=\"en\">A player can withdraw an app at any time on the account page.</p></section>{sign_in}\
<section id=\"devices\"><h2>{t_no_browser}</h2>\
<ol lang=\"en\"><li>Post client_id and scope to <code>{start}</code>. You get device_code, user_code and verification_uri.</li>\
<li>Show the player user_code and <code>{DEVICE}</code> on this site, where they type it and allow the app.</li>\
<li>Meanwhile post grant_type=<code>{grant}</code> and device_code to <code>{TOKEN}</code> every interval seconds. \
authorization_pending means wait, and slow_down means wait 5 seconds longer each time from then on.</li></ol>\
<p lang=\"en\">A code works for 10 minutes and once.</p></section>\
<section id=\"limits\"><h2>{t_limits}</h2>\
<p lang=\"en\">An address may ask {PUBLIC_PER_MINUTE} times a minute, {SEARCHES_PER_MINUTE} of them searches for players, and an app {PRIVATE_PER_MINUTE} times a minute for each \
player, unless the admin gave it another limit. Past that the answer is 429 with Retry-After. An app reads how it \
stands in RateLimit-Limit, RateLimit-Remaining and RateLimit-Reset, the seconds until it gets a request back. Public \
answers may be a minute old and have these only past the limit.</p>\
<p lang=\"en\"><code>{USAGE}</code> tells an app with a secret what it asked on each of the last days (30, or days, at most 90): \
its requests, its errors and how often it was past its limit. Send client_id and client_secret as HTTP Basic.</p>\
<p lang=\"en\">An error is JSON with error, a word, and message, a sentence.</p></section>",
        rows.collect::<String>(),
        scopes.collect::<String>(),
        t_consent = t!("api.with_consent"),
        start = device::START,
        grant = device::GRANT,
        t_for_everyone = t!("api.for_everyone"),
        t_no_key = t!("api.no_key"),
        t_address = t!("api.address"),
        t_gives = t!("api.gives"),
        t_scope = t!("api.scope"),
        t_no_browser = t!("api.no_browser"),
        t_limits = t!("api.limits")
    );
    page::api_page(&shared.auth.name, &main, !tries.is_empty())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn the_description_has_every_address() {
        let described: Value = serde_json::from_str(include_str!("openapi.json")).unwrap();
        let described: BTreeSet<&str> = described["paths"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        let private = ApiScope::ALL.map(address);
        let served = PUBLIC.iter().map(|(path, _)| *path);
        let served: BTreeSet<&str> = served
            .chain(private.iter().map(String::as_str))
            .chain([
                AUTHORIZE,
                TOKEN,
                REVOKE,
                METADATA,
                USAGE,
                ENTRIES,
                FEED,
                DEVICE,
                device::START,
                openid::CONFIG,
                openid::KEYS,
            ])
            .collect();
        assert_eq!(described, served);
    }

    #[test]
    fn the_description_has_every_scope() {
        let described: Value = serde_json::from_str(include_str!("openapi.json")).unwrap();
        let flow =
            &described["components"]["securitySchemes"]["player"]["flows"]["authorizationCode"];
        for scope in ApiScope::ALL {
            assert_eq!(flow["scopes"][scope.name()], scope.text());
            let asked = &described["paths"][address(scope)]["get"]["security"][0]["player"][0];
            assert_eq!(asked, scope.name());
        }
    }
}
