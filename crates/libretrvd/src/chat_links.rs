//! Which web addresses players may write in chat: those at the sites an admin lists (`site.chat_links`), and any for a
//! developer (`account.privilege`). The New Dawn client has the same rules in its `links.rs`, and gets the list and the
//! developers' names to know what it may open.

use std::sync::{Arc, Mutex, PoisonError};

use libretrv_codec::RawMessage;
use libretrv_store::{AccountId, Store, StoreError};

use crate::protocol;
use crate::world::host::{DEVELOPER_PRIVILEGE, PRIVILEGE_KEY};

/// Endings that make a name an address without `https://` before it.
const ENDINGS: [&str; 24] = [
    "com", "net", "org", "gg", "io", "dev", "app", "web", "xyz", "info", "link", "site", "online",
    "shop", "store", "top", "club", "live", "ru", "tv", "fr", "de", "pt", "br",
];
/// These are words too, and only count with a slash behind them.
const WORDS: [&str; 10] = ["me", "be", "co", "to", "us", "cc", "ly", "gl", "uk", "eu"];

fn is_part(c: char) -> bool {
    c.is_ascii_graphic()
        && !matches!(
            c,
            '"' | '\''
                | '<'
                | '>'
                | '\\'
                | '|'
                | '`'
                | '('
                | ')'
                | '{'
                | '}'
                | '['
                | ']'
                | '*'
                | '^'
        )
}

fn is_host(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '.'
}

/// The addresses in `text`, as they are written there.
pub(crate) fn find(text: &str) -> Vec<&str> {
    text.split(|c| !is_part(c)).filter_map(first).collect()
}

fn first(run: &str) -> Option<&str> {
    let run = run.trim_end_matches(['.', ',', '!', '?', ';', ':', '~', '_']);
    let scheme = run.find("://").map(|at| {
        let before = run[..at].trim_end_matches(|c: char| c.is_ascii_alphanumeric());
        before.len()
    });
    let mut at = 0;
    while at < scheme.unwrap_or(run.len()) {
        let rest = &run[at..];
        let host = &rest[..rest.find(|c| !is_host(c)).unwrap_or(rest.len())];
        if is_named(host, rest[host.len()..].starts_with('/')) {
            return Some(rest);
        }
        at += host.len() + 1;
    }
    scheme.map(|at| &run[at..])
}

fn is_named(host: &str, has_path: bool) -> bool {
    let host = host.to_ascii_lowercase();
    let Some((name, ending)) = host.trim_start_matches('.').rsplit_once('.') else {
        return false;
    };
    let is_ending = ENDINGS.contains(&ending) || has_path && WORDS.contains(&ending);
    !name.is_empty() && (is_ending || name.starts_with("www."))
}

/// The host in small letters, and what comes behind it. `None` for what no browser should get.
fn split(link: &str) -> Option<(String, &str)> {
    let (scheme, rest) = link.split_once("://").unwrap_or(("https", link));
    if !["http", "https"].contains(&scheme.to_ascii_lowercase().as_str()) || rest.contains("://") {
        return None;
    }
    let (place, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let (host, port) = place.split_once(':').unwrap_or((place, "443"));
    let is_plain = host.split('.').all(|part| !part.is_empty()) && host.contains('.');
    let is_port = !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit());
    (is_plain && is_port && host.chars().all(is_host)).then(|| (host.to_ascii_lowercase(), path))
}

/// Whether `link` is at one of `sites`, such as `example.org` with all below it, or `example.org/invite`.
pub(crate) fn is_at(link: &str, sites: &[String]) -> bool {
    let Some((host, path)) = split(link) else {
        return false;
    };
    sites.iter().any(|site| {
        let (name, folder) = site.split_once('/').unwrap_or((site, ""));
        let is_below = |host: &str| {
            host.strip_suffix(name)
                .is_some_and(|sub| sub.ends_with('.'))
        };
        let is_in = |path: &str| {
            path.strip_prefix(folder)
                .is_some_and(|rest| rest.starts_with('/'))
        };
        (host == name || is_below(&host))
            && (folder.is_empty() || path.strip_prefix('/').is_some_and(is_in))
    })
}

/// The sites of a list as an admin or the store writes it, or why it is none.
pub(crate) fn sites(text: &str) -> Result<Vec<String>, String> {
    let mut sites: Vec<String> = Vec::new();
    for site in text.split_whitespace() {
        let site = site.to_ascii_lowercase();
        let site = site.trim_end_matches('/');
        let plain = split(site).filter(|(host, _)| {
            !site.contains("://") && site.strip_prefix(host.as_str()).is_some_and(is_folder)
        });
        if plain.is_none() {
            return Err(format!(
                "{site:?} is no site: write them like example.org or example.org/folder"
            ));
        }
        if !sites.iter().any(|own| own == site) {
            sites.push(site.to_owned());
        }
    }
    Ok(sites)
}

fn is_folder(path: &str) -> bool {
    path.is_empty() || path.starts_with('/') && !path.contains(['?', '#'])
}

/// The sites until an admin sets others (data/chat_spam.yaml `links`).
pub(crate) fn usual_sites() -> Vec<String> {
    sites(&crate::chat_spam::data().links.sites.join(" ")).expect("data/chat_spam.yaml's sites")
}

/// The rules in force, while the feature is on.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Rules {
    pub(crate) sites: Vec<String>,
    pub(crate) developers: Vec<(AccountId, String)>,
}

/// The rules as `crate::features::serve_world` reads them anew.
#[derive(Debug, Default)]
pub(crate) struct ChatLinks(Mutex<Option<Arc<Rules>>>);

impl ChatLinks {
    /// The accounts of developers, with their names.
    pub(crate) fn developers(store: &mut Store) -> Result<Vec<(AccountId, String)>, StoreError> {
        let mut developers = Vec::new();
        for (account, kept) in store.profile().extras(PRIVILEGE_KEY)? {
            if kept
                .as_i64()
                .is_some_and(|rank| rank >= DEVELOPER_PRIVILEGE)
            {
                let known = store.accounts().get(account)?;
                let name = known.and_then(|account| account.display_name);
                developers.push((account, name.unwrap_or_default()));
            }
        }
        Ok(developers)
    }

    fn rules(&self) -> Option<Arc<Rules>> {
        (self.0.lock().unwrap_or_else(PoisonError::into_inner)).clone()
    }

    /// Takes in the rules, `None` while the feature is off. What clients are told when that is new.
    pub(crate) fn change(&self, now: Option<Rules>) -> Option<RawMessage> {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if held.as_deref() == now.as_ref() {
            return None;
        }
        *held = now.map(Arc::new);
        drop(held);
        Some(self.told())
    }

    /// The rules as clients get them; without any, only what the server itself says has links.
    pub(crate) fn told(&self) -> RawMessage {
        let rules = self.rules().unwrap_or_default();
        let names = rules.developers.iter().map(|(_, name)| name.as_str());
        let names: Vec<&str> = names.filter(|name| !name.is_empty()).collect();
        protocol::chat_links(&rules.sites.join(" "), &names.join(" "))
    }

    /// Whether `account` may not write `text`, for an address in it.
    pub(crate) fn refuses(&self, account: AccountId, text: &str) -> bool {
        self.rules().is_some_and(|rules| {
            !(rules.developers.iter()).any(|(developer, _)| *developer == account)
                && find(text).iter().any(|link| !is_at(link, &rules.sites))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_found_in_a_text() {
        for (text, found) in [
            (
                "see https://trovesaurus.com/a_b_c.",
                &["https://trovesaurus.com/a_b_c"][..],
            ),
            (
                "(discord.gg/abc), WWW.Example.org!",
                &["discord.gg/abc", "WWW.Example.org"],
            ),
            (
                "||https://soruden.fr|| **wolfkit.dev**",
                &["https://soruden.fr", "wolfkit.dev"],
            ),
            ("look:evil.com/x a,b,evil.com", &["evil.com/x", "evil.com"]),
            (
                "steam://run/1 javascript://x",
                &["steam://run/1", "javascript://x"],
            ),
            (
                "www.name.zz youtu.be/x hey.me yes...no 1.5 a.b",
                &["www.name.zz", "youtu.be/x"],
            ),
            (
                "evil.com,https://trovesaurus.com",
                &["evil.com,https://trovesaurus.com"],
            ),
            ("disc\u{43e}rd.gg/x", &["rd.gg/x"]),
            ("", &[]),
        ] {
            assert_eq!(find(text), found, "{text}");
        }
    }

    #[test]
    fn sites_are_told_apart() {
        let sites = [
            "trovesaurus.com",
            "trove.aallyn.net",
            "discord.gg",
            "discord.com/invite",
        ];
        let sites = sites.map(String::from);
        for (link, is) in [
            ("https://trovesaurus.com", true),
            ("HTTP://WWW.TroveSaurus.com:443/x?y#z", true),
            ("trove.aallyn.net/tools", true),
            ("aallyn.net", false),
            ("discord.gg/abc", true),
            ("https://discord.com/invite/abc", true),
            ("https://discord.com/invites", false),
            ("https://discord.com/channels/1", false),
            ("https://discord.com@evil.com/invite/x", false),
            ("https://trovesaurus.com.evil.com", false),
            ("https://eviltrovesaurus.com", false),
            ("https://evil.com/trovesaurus.com", false),
            ("https://trovesaurus.com/,https://evil.com", false),
            ("evil.com,https://trovesaurus.com", false),
            ("https://trovesaurus.com:x", false),
            ("ftp://trovesaurus.com", false),
            ("javascript://trovesaurus.com", false),
        ] {
            assert_eq!(is_at(link, &sites), is, "{link}");
        }
    }

    #[test]
    fn developers_write_any_address() {
        let links = ChatLinks::default();
        let (developer, player) = (AccountId(1), AccountId(2));
        let text = "see https://example.org";
        assert!(!links.refuses(player, text), "off");
        let rules = || {
            Some(Rules {
                sites: sites("a.org").unwrap(),
                developers: vec![(developer, "Dev".to_owned())],
            })
        };
        assert_eq!(
            links.change(rules()),
            Some(protocol::chat_links("a.org", "Dev"))
        );
        assert_eq!(links.change(rules()), None);
        assert!(links.refuses(player, text) && !links.refuses(developer, text));
        assert!(!links.refuses(player, "see a.org/x, nothing.else"));
        assert_eq!(links.change(None), Some(protocol::chat_links("", "")));
        assert!(!links.refuses(player, text));
    }

    #[test]
    fn a_list_of_sites_is_read() {
        let read = sites("Example.org\n discord.com/invite/ example.org").unwrap();
        assert_eq!(read, ["example.org", "discord.com/invite"]);
        assert_eq!(sites("").unwrap(), [""; 0]);
        for wrong in [
            "https://a.org",
            "a",
            "a b.org",
            "a.org?x",
            "a@b.org",
            "a.org:80",
        ] {
            assert!(sites(wrong).is_err(), "{wrong}");
        }
        assert!(!usual_sites().is_empty());
    }
}
