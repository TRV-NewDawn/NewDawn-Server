//! The rules, privacy and terms pages, whose text an admin sets (`site.page_set`): plain text in
//! which `# ` and `## ` start headings, `- ` list items, and `[words](address)` and bare web
//! addresses are links. Nothing else in it is markup.

use std::sync::Arc;

use libretrv_admin::SitePage;
use libretrv_store::{Result, SiteSetting, Store};

use super::page::escape;
use crate::texts::t;

/// The texts there are.
#[derive(Clone, Debug, Default)]
pub(crate) struct SitePages {
    rules: Option<Arc<str>>,
    privacy: Option<Arc<str>>,
    terms: Option<Arc<str>>,
}

impl SitePages {
    pub(crate) fn load(store: &mut Store) -> Result<Self> {
        let mut pages = Self::default();
        for page in SitePage::ALL {
            let text = store.moderation().site_setting(setting_of(page))?;
            pages.set(page, text.map(Arc::from));
        }
        Ok(pages)
    }

    pub(crate) fn get(&self, page: SitePage) -> Option<&str> {
        match page {
            SitePage::Rules => self.rules.as_deref(),
            SitePage::Privacy => self.privacy.as_deref(),
            SitePage::Terms => self.terms.as_deref(),
        }
    }

    pub(crate) fn set(&mut self, page: SitePage, text: Option<Arc<str>>) {
        let slot = match page {
            SitePage::Rules => &mut self.rules,
            SitePage::Privacy => &mut self.privacy,
            SitePage::Terms => &mut self.terms,
        };
        *slot = text;
    }

    /// The pages that have text.
    pub(super) fn written(&self) -> Vec<SitePage> {
        let pages = SitePage::ALL.into_iter();
        pages.filter(|page| self.get(*page).is_some()).collect()
    }
}

/// The setting that keeps the text of `page`.
pub(crate) fn setting_of(page: SitePage) -> SiteSetting {
    match page {
        SitePage::Rules => SiteSetting::Rules,
        SitePage::Privacy => SiteSetting::Privacy,
        SitePage::Terms => SiteSetting::Terms,
    }
}

/// The page at `path`, if it is one of these.
pub(super) fn at(path: &str) -> Option<SitePage> {
    let pages = SitePage::ALL.into_iter();
    pages.into_iter().find(|page| path_of(*page) == path)
}

pub(super) fn path_of(page: SitePage) -> &'static str {
    match page {
        SitePage::Rules => "/rules",
        SitePage::Privacy => "/privacy",
        SitePage::Terms => "/terms",
    }
}

/// What a link to `page` reads, and its heading.
pub(super) fn title_of(page: SitePage) -> &'static str {
    match page {
        SitePage::Rules => t!("common.rules"),
        SitePage::Privacy => t!("common.privacy"),
        SitePage::Terms => t!("common.terms"),
    }
}

/// `text` as sections of a page.
pub(super) fn html(text: &str) -> String {
    let mut sections = Vec::new();
    let mut section = String::new();
    let (mut lines, mut items) = (Vec::new(), Vec::new());
    for line in text.lines().map(str::trim).chain([""]) {
        let item = line.strip_prefix("- ");
        let heading = line.strip_prefix("# ").map(|words| ("h2", words));
        let heading = heading.or_else(|| line.strip_prefix("## ").map(|words| ("h3", words)));
        let plain = item.is_none() && heading.is_none() && !line.is_empty();
        if !plain && !lines.is_empty() {
            section.push_str(&format!("<p>{}</p>", lines.join("<br>")));
            lines.clear();
        }
        if item.is_none() && !items.is_empty() {
            section.push_str(&format!("<ul><li>{}</li></ul>", items.join("</li><li>")));
            items.clear();
        }
        match (heading, item) {
            (Some((tag, words)), _) => {
                if tag == "h2" && !section.is_empty() {
                    sections.push(std::mem::take(&mut section));
                }
                section.push_str(&format!("<{tag}>{}</{tag}>", with_links(words.trim())));
            }
            (None, Some(words)) => items.push(with_links(words.trim())),
            (None, None) if plain => lines.push(with_links(line)),
            (None, None) => {}
        }
    }
    sections.push(section);
    let sections = sections
        .iter()
        .map(|section| format!("<section class=\"words\">{section}</section>"));
    sections.collect()
}

/// The first line of `text` that is no heading, as plain words and cut to about `most` characters.
pub(super) fn summary(text: &str, most: usize) -> String {
    let mut lines = text.lines().map(str::trim);
    let line =
        lines.find(|line| !line.is_empty() && !line.starts_with("# ") && !line.starts_with("## "));
    let line = line.unwrap_or_default();
    let mut rest = line.strip_prefix("- ").unwrap_or(line);
    let mut words = String::new();
    while let Some((before, link)) = next_link(rest) {
        words.push_str(before);
        words.push_str(link.words);
        rest = link.after;
    }
    words.push_str(rest);
    let Some((end, _)) = words.char_indices().nth(most) else {
        return words;
    };
    let cut = &words[..end];
    let cut = cut.rsplit_once(' ').map_or(cut, |(whole, _)| whole);
    format!("{}...", cut.trim_end_matches(['.', ',', ' ']))
}

/// `line` escaped, its links made ones.
fn with_links(line: &str) -> String {
    let (mut html, mut rest) = (String::new(), line);
    while let Some((before, link)) = next_link(rest) {
        html.push_str(&escape(before));
        html.push_str(&format!(
            "<a href=\"{}\">{}</a>",
            escape(link.address),
            escape(link.words)
        ));
        rest = link.after;
    }
    html + &escape(rest)
}

struct Link<'a> {
    words: &'a str,
    address: &'a str,
    after: &'a str,
}

/// The first link of `line` and what stands before it.
fn next_link(line: &str) -> Option<(&str, Link<'_>)> {
    line.char_indices().find_map(|(at, _)| {
        let (before, here) = line.split_at(at);
        let link = named(here).or_else(|| bare(here))?;
        Some((before, link))
    })
}

/// `[words](address)` at the start of `text`.
fn named(text: &str) -> Option<Link<'_>> {
    let (words, rest) = text.strip_prefix('[')?.split_once("](")?;
    let (address, after) = rest.split_once(')')?;
    let here = address.starts_with('/') && !address.starts_with("//");
    let fits = here || is_web(address);
    let whole = !words.is_empty() && !words.contains('[');
    (whole && fits && !address.contains([' ', '\\'])).then_some(Link {
        words,
        address,
        after,
    })
}

/// A web address at the start of `text`, without the punctuation of the sentence it ends.
fn bare(text: &str) -> Option<Link<'_>> {
    if !is_web(text) {
        return None;
    }
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    let address = text[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '"', '\'']);
    is_web(address).then(|| Link {
        words: address,
        address,
        after: &text[address.len()..],
    })
}

fn is_web(address: &str) -> bool {
    let rest = address
        .strip_prefix("https://")
        .or_else(|| address.strip_prefix("http://"));
    rest.is_some_and(|rest| rest.starts_with(|c: char| c.is_alphanumeric()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_reads_as_headings_lists_and_links() {
        let text = "Be kind.\nNo cheats.\n\n# One\n- a\n- [b](/join)\n## Two\nSee https://example.org/x?a=1&b=2.";
        assert_eq!(
            html(text),
            "<section class=\"words\"><p>Be kind.<br>No cheats.</p></section>\
<section class=\"words\"><h2>One</h2><ul><li>a</li><li><a href=\"/join\">b</a></li></ul>\
<h3>Two</h3><p>See <a href=\"https://example.org/x?a=1&amp;b=2\">https://example.org/x?a=1&amp;b=2</a>.\
</p></section>"
        );
    }

    #[test]
    fn a_summary_is_the_first_words() {
        let text = "# Zq\n\n- See [this](/join), one two three";
        assert_eq!(summary(text, 100), "See this, one two three");
        assert_eq!(summary(text, 12), "See this...");
        assert_eq!(summary("# Zq", 12), "");
    }

    #[test]
    fn nothing_else_is_markup() {
        for text in [
            "<script>alert(1)</script>",
            "[x](javascript:alert(1))",
            "[x](//example.org)",
            "[x](data:text/html,1)",
            "https://\" onclick=\"x",
            "#no heading",
        ] {
            let html = html(text);
            let inner = html.replace("<section class=\"words\"><p>", "");
            let inner = inner.replace("</p></section>", "");
            assert!(!inner.contains(['<', '>', '"']), "{html}");
        }
        let quoted = html("[a\"b](https://example.org/\"onclick=\"x)");
        assert!(quoted.contains("href=\"https://example.org/&quot;onclick=&quot;x\""));
    }
}
