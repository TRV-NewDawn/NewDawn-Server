//! Finds the Discord invites in what somebody wrote.

use serde_json::Value;

/// What stands before an invite's code.
const BEFORE: [&str; 3] = ["discord.gg/", "discord.com/", "discordapp.com/"];

/// Invites that are looked up of one message; one with more is no better than its first ones.
const MOST: usize = 5;
const CODE_MAX: usize = 100;

/// The codes in a message and in those that it forwards.
pub(crate) fn of(message: &Value) -> Vec<String> {
    let mut found = Vec::new();
    codes(message["content"].as_str().unwrap_or_default(), &mut found);
    for forwarded in message["message_snapshots"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let text = forwarded["message"]["content"].as_str();
        codes(text.unwrap_or_default(), &mut found);
    }
    found
}

fn codes(text: &str, found: &mut Vec<String>) {
    // Characters that nobody sees do not hide an invite.
    let text: String = text
        .chars()
        .filter(|one| {
            !matches!(
                one,
                '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}'
            )
        })
        .map(|one| if one == '\\' { '/' } else { one })
        .collect();
    // As long as the text, byte for byte.
    let small = text.to_ascii_lowercase();
    for before in BEFORE {
        for (at, _) in small.match_indices(before) {
            let from = at + before.len();
            let slashes =
                |at: usize| at + small[at..].len() - small[at..].trim_start_matches('/').len();
            let mut from = slashes(from);
            if small[from..].starts_with("invite/") {
                from = slashes(from + "invite/".len());
            } else if before != "discord.gg/" {
                continue;
            }
            let code = text[from..]
                .chars()
                .take_while(|one| one.is_ascii_alphanumeric() || *one == '-')
                .take(CODE_MAX)
                .collect::<String>();
            if !code.is_empty() && !found.contains(&code) && found.len() < MOST {
                found.push(code);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invites_are_found_however_they_are_written() {
        let found = |text: &str| of(&serde_json::json!({ "content": text }));
        for text in [
            "discord.gg/Zq-1",
            "come <https://discord.gg/Zq-1>!",
            "[free](https://DISCORD.com/invite/Zq-1?event=5)",
            "https://discordapp.com/invite/Zq-1/",
            "https://ptb.discord.com//invite/Zq-1",
            "discord.gg\\Zq-1",
            "dis\u{200b}cord.gg/invite/Zq-1",
            "discord.gg/Zq-1 and discord.gg/Zq-1",
        ] {
            assert_eq!(found(text), ["Zq-1"], "{text}");
        }
        for text in [
            "",
            "discord.gg",
            "discord.gg/ hello",
            "https://discord.com/channels/20/30",
            "https://example.org/invite/Zq-1",
        ] {
            assert!(found(text).is_empty(), "{text}");
        }
        let forwarded = serde_json::json!({
            "content": "",
            "message_snapshots": [{"message": {"content": "\u{130} discord.gg/a"}}],
        });
        assert_eq!(of(&forwarded), ["a"]);
        let many: String = (0..9).map(|n| format!("discord.gg/a{n} ")).collect();
        assert_eq!(found(&many).len(), MOST);
    }
}
