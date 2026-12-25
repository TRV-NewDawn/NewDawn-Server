//! What a command answers: a sentence, or a card with a title and buttons to turn its pages.

use serde_json::{Value, json};

/// Discord takes this many characters of a title.
const TITLE_MAX: usize = 256;
/// Discord takes this many characters of a button's id.
const ID_MAX: usize = 100;

/// The gold of the server's icon.
const GOLD: u32 = 0x00E8_B33A;
const RED: u32 = 0x00C0_392B;

/// The ids of the buttons for the page before and the next; `None` where there is no page.
pub(crate) type Pages = (Option<String>, Option<String>);

#[derive(Clone, Debug, Default)]
pub(crate) struct Card {
    pub(crate) title: String,
    pub(crate) text: String,
    pub(crate) footer: String,
    /// Something is wrong.
    pub(crate) red: bool,
    pub(crate) pages: Option<Pages>,
}

#[derive(Clone, Debug)]
pub(crate) enum Reply {
    Said(String),
    Card(Card),
}

impl From<String> for Reply {
    fn from(text: String) -> Self {
        Self::Said(text)
    }
}

impl From<&str> for Reply {
    fn from(text: &str) -> Self {
        Self::Said(text.to_owned())
    }
}

impl Reply {
    /// The message, which mentions nobody.
    pub(crate) fn message(&self) -> Value {
        let card = match self {
            Self::Said(text) => return crate::discord::message(text),
            Self::Card(card) => card,
        };
        let title: String = card.title.chars().take(TITLE_MAX).collect();
        let mut embed = json!({
            "title": title,
            "description": card.text,
            "color": if card.red { RED } else { GOLD },
        });
        if !card.footer.is_empty() {
            embed["footer"] = json!({ "text": card.footer });
        }
        let button = |label: &str, id: &Option<String>| {
            // Two buttons may not share an id, so that of a page there is not is its label.
            let id = id.as_ref().filter(|id| id.chars().count() <= ID_MAX);
            json!({
                "type": 2, "style": 2, "label": label, "disabled": id.is_none(),
                "custom_id": id.map_or(label, String::as_str),
            })
        };
        let rows = card
            .pages
            .iter()
            .filter(|(before, next)| before.is_some() || next.is_some());
        let rows = rows.map(|(before, next)| {
            json!({ "type": 1, "components": [button("Previous", before), button("Next", next)] })
        });
        json!({
            "content": "",
            "embeds": [embed],
            "components": rows.collect::<Vec<_>>(),
            "allowed_mentions": { "parse": [] },
        })
    }
}

/// The buttons of page `page` of `total` things, `per_page` on each, and what the footer says of it.
pub(crate) fn pages(
    page: u64,
    per_page: u64,
    total: u64,
    id: impl Fn(u64) -> String,
) -> (Option<Pages>, String) {
    let last = total.div_ceil(per_page).max(1);
    let before = (page > 1).then(|| id((page - 1).min(last)));
    let next = (page < last).then(|| id(page + 1));
    let footer = if last > 1 {
        format!("Page {page} of {last}")
    } else {
        String::new()
    };
    (Some((before, next)), footer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_has_buttons_only_where_there_are_pages() {
        let id = |page: u64| format!("top:1:{page}");
        let card = |page, total| {
            let (pages, footer) = pages(page, 10, total, id);
            Reply::Card(Card {
                pages,
                footer,
                ..Card::default()
            })
            .message()
        };
        assert_eq!(card(1, 10)["components"], json!([]));
        let first = card(1, 11);
        let buttons = &first["components"][0]["components"];
        assert_eq!(buttons[0]["disabled"], true);
        assert_eq!(buttons[1]["custom_id"], "top:1:2");
        assert_eq!(first["embeds"][0]["footer"]["text"], "Page 1 of 2");
        assert_eq!(
            card(2, 11)["components"][0]["components"][1]["disabled"],
            true
        );
        assert_eq!(first["allowed_mentions"], json!({ "parse": [] }));
        // An embed is hidden by the flag that hides previews.
        assert!(first["flags"].is_null());
    }
}
