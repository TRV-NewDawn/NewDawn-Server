//! Text for Discord: what players wrote is shown as they wrote it and never as formatting, a link or a mention.

use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Characters of a message, a little under Discord's 2000.
pub const MESSAGE_MAX: usize = 1900;

/// Characters shown of one name.
const NAME_MAX: usize = 80;

/// `text` with every mark of Discord's escaped, on one line and cut.
#[must_use]
pub fn plain(text: &str) -> String {
    plain_to(text, NAME_MAX)
}

/// The same, cut after `most` characters.
#[must_use]
pub fn plain_to(text: &str, most: usize) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.chars().take(most) {
        match c {
            // Marks that turn the direction of what follows, or cannot be seen.
            '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}' => {}
            c if c.is_control() || c.is_whitespace() => shown.push(' '),
            c => {
                if c.is_ascii_punctuation() {
                    shown.push('\\');
                }
                shown.push(c);
            }
        }
    }
    shown
}

/// `lines` as messages, each no longer than Discord takes.
#[must_use]
pub fn messages(lines: &[String]) -> Vec<String> {
    let mut messages: Vec<String> = Vec::new();
    for line in lines {
        let line: String = line.chars().take(MESSAGE_MAX).collect();
        match messages.last_mut() {
            Some(last) if last.chars().count() + line.chars().count() < MESSAGE_MAX => {
                last.push('\n');
                last.push_str(&line);
            }
            _ => messages.push(line),
        }
    }
    messages
}

/// A time of the API as each reader's own clock has it.
#[must_use]
pub fn moment(at: &str) -> Option<String> {
    let at = OffsetDateTime::parse(at, &Rfc3339).ok()?;
    Some(format!("<t:{}:f>", at.unix_timestamp()))
}

/// Seconds as minutes and seconds, with hours when there are any.
#[must_use]
pub fn clock(seconds: f64) -> String {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a time in a dungeon is small"
    )]
    let seconds = seconds.round() as i64;
    let (minutes, seconds) = (seconds.div_euclid(60), seconds.rem_euclid(60));
    match minutes {
        0..60 => format!("{minutes}:{seconds:02}"),
        _ => format!("{}:{:02}:{seconds:02}", minutes / 60, minutes % 60),
    }
}

/// `number` with commas between its thousands, and two decimals only when it is not whole.
#[must_use]
pub fn number(number: f64) -> String {
    let whole = format!("{:.2}", number.abs());
    let (whole, part) = whole.split_once('.').unwrap_or((&whole, "00"));
    let mut shown = String::new();
    for (at, digit) in whole.chars().enumerate() {
        if at > 0 && (whole.len() - at).is_multiple_of(3) {
            shown.push(',');
        }
        shown.push(digit);
    }
    if part != "00" {
        shown.push('.');
        shown.push_str(part);
    }
    if number < 0.0 {
        shown.insert(0, '-');
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_players_write_is_no_formatting() {
        assert_eq!(plain("**Zq** @everyone"), "\\*\\*Zq\\*\\* \\@everyone");
        assert_eq!(
            plain("<@1> [x](https://a)"),
            "\\<\\@1\\> \\[x\\]\\(https\\:\\/\\/a\\)"
        );
        assert_eq!(plain("a\n# b\u{202e}c"), "a \\# bc");
        assert_eq!(plain(&"x".repeat(500)).len(), NAME_MAX);
    }

    #[test]
    fn long_lists_are_several_messages() {
        let lines = vec!["x".repeat(1000); 3];
        let sent = messages(&lines);
        assert_eq!(sent.len(), 3);
        assert_eq!(messages(&["a".into(), "b".into()]), ["a\nb"]);
        assert_eq!(messages(&["x".repeat(5000)])[0].len(), MESSAGE_MAX);
    }

    #[test]
    fn numbers_and_times_read_well() {
        assert_eq!(number(1_234_567.0), "1,234,567");
        assert_eq!(number(999.5), "999.50");
        assert_eq!(number(-1000.0), "-1,000");
        assert_eq!(moment("1970-01-01T00:01:00Z").as_deref(), Some("<t:60:f>"));
        assert_eq!(moment("soon"), None);
        assert_eq!(
            (clock(61.4), clock(3725.0)),
            ("1:01".into(), "1:02:05".into())
        );
    }
}
