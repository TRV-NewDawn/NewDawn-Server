//! Passwords that are guessed first: words of `common_passwords.txt` with a few digits, rows of
//! keys, few different characters, and what others know of the account.

/// The words most used in passwords, one per line, in small letters.
const WORDS: &str = include_str!("common_passwords.txt");

/// Digits and symbols before or after a word that do not make it a password of its own.
const AFFIX_MAX: usize = 4;

/// Different characters a password has at least.
const DIFFERENT_MIN: usize = 4;

/// Below this many characters, a password of digits alone is a date or a phone number.
const DIGITS_MIN: usize = 12;

/// Characters left of a password without the names others know, at least.
const LEFT_MIN: usize = 6;

/// Runs of characters that hands or heads go along; each counts backwards too.
const ROWS: [&str; 10] = [
    "12345678901234567890",
    "abcdefghijklmnopqrstuvwxyz",
    "qwertyuiop",
    "asdfghjkl",
    "zxcvbnm",
    "azertyuiop",
    "qwertzuiop",
    "1qaz2wsx3edc4rfv5tgb6yhn7ujm8ik9ol0p",
    "1q2w3e4r5t6y7u8i9o0p",
    "qazwsxedcrfvtgbyhnujmikolp",
];

/// Whether `password` is one of the most common ones or made as they are.
pub(super) fn is_common(password: &str) -> bool {
    let typed: Vec<char> = password
        .to_lowercase()
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '_' | '.'))
        .collect();
    let mut different = typed.clone();
    different.sort_unstable();
    different.dedup();
    let digits = typed.iter().all(char::is_ascii_digit);
    different.len() < DIFFERENT_MIN
        || digits && typed.len() < DIGITS_MIN
        || is_run(&typed)
        || is_word(&typed)
        || (1..=typed.len() / 2).any(|unit| repeats(&typed, unit))
}

/// Whether `typed` is a run or a word of `unit` characters, again and again.
fn repeats(typed: &[char], unit: usize) -> bool {
    let (first, rest) = typed.split_at(unit);
    let again = typed.len().is_multiple_of(unit) && rest.chunks(unit).all(|part| part == first);
    again && (unit <= AFFIX_MAX || is_word(first))
}

/// Whether `typed` is pieces of [`ROWS`] and of one character repeated, three characters or more
/// each, with two more at the end at most.
fn is_run(typed: &[char]) -> bool {
    let mut rest = typed;
    while rest.len() > 2 {
        let piece = (3..=rest.len())
            .rev()
            .find(|&len| is_piece(&rest[..len]))
            .unwrap_or_default();
        if piece == 0 {
            return false;
        }
        rest = &rest[piece..];
    }
    true
}

fn is_piece(part: &[char]) -> bool {
    let forth: String = part.iter().collect();
    let back: String = part.iter().rev().collect();
    let on_row = |row: &&str| row.contains(&forth) || row.contains(&back);
    part.iter().all(|c| *c == part[0]) || ROWS.iter().any(on_row)
}

/// Whether `typed` is a word of the list, symbols read as the letters they look like, with
/// [`AFFIX_MAX`] digits and symbols or a run around it at most.
fn is_word(typed: &[char]) -> bool {
    let start = typed.iter().position(|c| c.is_alphabetic());
    let end = typed.iter().rposition(|c| c.is_alphabetic());
    let bare = start.zip(end).and_then(|(start, end)| {
        let (before, after) = (&typed[..start], &typed[end + 1..]);
        let small = |affix: &[char]| affix.len() <= AFFIX_MAX || is_run(affix);
        (small(before) && small(after)).then(|| &typed[start..=end])
    });
    let mut forms = vec![typed.iter().collect::<String>()];
    for part in [Some(typed), bare].into_iter().flatten() {
        for one in ['i', 'l'] {
            forms.push(part.iter().map(|&c| letter(c, one)).collect());
        }
    }
    WORDS
        .lines()
        .any(|word| forms.iter().any(|form| form == word))
}

/// The letter that `c` stands for, `one` for a 1.
fn letter(c: char, one: char) -> char {
    match c {
        '@' | '4' => 'a',
        '3' => 'e',
        '0' => 'o',
        '5' | '$' => 's',
        '7' => 't',
        '1' | '!' => one,
        c => c,
    }
}

/// Whether little is left of `password` without `known`, the names and addresses others know.
pub(super) fn is_known(password: &str, known: &[&str]) -> bool {
    let typed = password.to_lowercase();
    let mut parts: Vec<String> = Vec::new();
    for name in known.iter().map(|name| name.to_lowercase()) {
        if let Some((mailbox, _)) = name.split_once('@') {
            parts.push(mailbox.to_owned());
        }
        parts.extend(name.split_whitespace().map(str::to_owned));
        parts.push(name);
    }
    parts.retain(|part| part.chars().count() >= 3);
    parts.sort_unstable_by_key(|part| std::cmp::Reverse(part.len()));
    let mut left = typed.clone();
    for part in &parts {
        left = left.replace(part.as_str(), " ");
    }
    let count = left.chars().filter(|c| c.is_alphanumeric()).count();
    left != typed && count < LEFT_MIN
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_small_sorted_and_once() {
        let words: Vec<_> = WORDS.lines().collect();
        assert!(words.is_sorted_by(|a, b| a < b));
        let small = |word: &&str| word.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9'));
        assert!(words.iter().all(small));
    }

    #[test]
    fn common_passwords_are_refused_and_others_not() {
        for common in [
            "password",
            "Password123!",
            "P@ssw0rd",
            "passwordpassword",
            "i love you",
            "Dragon2024",
            "dragon123456789",
            "letmein1",
            "trustno1",
            "TrustNo1",
            "12345678",
            "87654321",
            "24121990",
            "qwertyuiop",
            "qwerty123",
            "asdfqwer",
            "1qaz2wsx",
            "1q2w3e4r5t",
            "abcdefg!",
            "aaaaaaaa",
            "abababab",
            "ab12ab12ab12",
            "11223344",
        ] {
            assert!(is_common(common), "{common}");
        }
        for fine in [
            "correct horse",
            "old horse 1",
            "Zqnewword1",
            "vK3#pLm9",
            "kettle walks north",
            "4815162342108",
            "tarmac-dragon",
        ] {
            assert!(!is_common(fine), "{fine}");
        }
    }

    #[test]
    fn known_names_are_refused_with_little_beside_them() {
        let known = ["Newbie", "Zq_Hero", "someone@example.org", "Zq Server"];
        for close in [
            "newbie2024",
            "Zq_Hero!!",
            "someone@example.org",
            "SOMEONE99",
            "server12345",
            "newbienewbie",
        ] {
            assert!(is_known(close, &known), "{close}");
        }
        for fine in ["newbie walks north", "correct horse", "vK3#pLm9"] {
            assert!(!is_known(fine, &known), "{fine}");
        }
        assert!(!is_known("abXk39!q", &["ab"]), "too short a name to count");
    }
}
