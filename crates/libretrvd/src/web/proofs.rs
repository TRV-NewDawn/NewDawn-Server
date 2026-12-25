//! Codes mailed to an address and not typed back yet, which prove that whoever asked reads its
//! mail. In memory only: a restart forgets them.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Mutex;
use std::time::Duration;

use tokio::time::Instant;

use crate::net::lock;
use crate::token::{RandomError, Token, constant_time_eq};

/// How long a code works.
pub(crate) const LASTS: Duration = Duration::from_secs(15 * 60);

/// Codes typed for one address before it ends.
const TRIES: u32 = 5;

/// Codes sent for one address, and the wait between two.
const SENDS: u32 = 3;
const BETWEEN: Duration = Duration::from_secs(60);

/// Most addresses waited for at once.
const MOST: usize = 200;

/// The digits of a code.
const DIGITS: usize = 6;

type Code = [u8; DIGITS];

/// The addresses waited for: each with what its code allows, by the key of who asked.
pub(crate) struct Proofs<K, T>(Mutex<HashMap<K, Waiting<T>>>);

struct Waiting<T> {
    what: T,
    to: String,
    code: Code,
    sent: Instant,
    sends: u32,
    tries: u32,
}

impl<T> Waiting<T> {
    fn live(&self, now: Instant) -> bool {
        now.duration_since(self.sent) < LASTS && self.tries < TRIES
    }
}

/// What a code typed was.
pub(crate) enum Typed<T> {
    /// The right one, for this address; it is spent.
    Right(T, String),
    /// Another one; the tries left.
    Wrong(u32),
    /// None is waited for: it ended, or was never sent.
    Gone,
}

/// Why no code is sent again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotAgain {
    Gone,
    /// The last one is less than a minute old.
    Soon,
    /// All of them are sent.
    Spent,
}

impl<K, T> Default for Proofs<K, T> {
    fn default() -> Self {
        Self(Mutex::new(HashMap::new()))
    }
}

impl<K: Eq + Hash, T: Clone> Proofs<K, T> {
    /// Waits for the code of `to` for `key`, in place of one before; returns it, or `None` when
    /// too many are waited for.
    pub(crate) fn start(
        &self,
        key: K,
        what: T,
        to: &str,
        now: Instant,
    ) -> Result<Option<String>, RandomError> {
        let code = new_code()?;
        let mut waiting = lock(&self.0);
        waiting.retain(|_, one| one.live(now));
        if waiting.len() >= MOST && !waiting.contains_key(&key) {
            return Ok(None);
        }
        let one = Waiting {
            what,
            to: to.to_owned(),
            code,
            sent: now,
            sends: 1,
            tries: 0,
        };
        waiting.insert(key, one);
        Ok(Some(text(&code)))
    }

    /// The address waited for by `key`.
    pub(crate) fn address(&self, key: &K, now: Instant) -> Option<String> {
        let waiting = lock(&self.0);
        let one = waiting.get(key).filter(|one| one.live(now))?;
        Some(one.to.clone())
    }

    /// A new code for `key`'s address: what it allows, the address and the code.
    pub(crate) fn again(&self, key: &K, now: Instant) -> Result<(T, String, String), NotAgain> {
        let code = new_code().map_err(|_| NotAgain::Gone)?;
        let mut waiting = lock(&self.0);
        let one = waiting.get_mut(key).filter(|one| one.live(now));
        let one = one.ok_or(NotAgain::Gone)?;
        if one.sends >= SENDS {
            return Err(NotAgain::Spent);
        }
        if now.duration_since(one.sent) < BETWEEN {
            return Err(NotAgain::Soon);
        }
        one.code = code;
        one.sent = now;
        one.sends += 1;
        Ok((one.what.clone(), one.to.clone(), text(&code)))
    }

    /// Checks the code `typed` for `key`.
    pub(crate) fn typed(&self, key: &K, typed: &str, now: Instant) -> Typed<T> {
        let mut waiting = lock(&self.0);
        let Some(one) = waiting.get_mut(key).filter(|one| one.live(now)) else {
            waiting.remove(key);
            return Typed::Gone;
        };
        if read(typed).is_some_and(|code| constant_time_eq(&code, &one.code)) {
            return match waiting.remove(key) {
                Some(one) => Typed::Right(one.what, one.to),
                None => Typed::Gone,
            };
        }
        one.tries += 1;
        let left = TRIES - one.tries;
        if left == 0 {
            waiting.remove(key);
        }
        Typed::Wrong(left)
    }

    /// Stops waiting for `key`'s address.
    pub(crate) fn end(&self, key: &K) {
        lock(&self.0).remove(key);
    }
}

fn new_code() -> Result<Code, RandomError> {
    let mut left = Token::positive_i63()?.as_u64();
    let mut code = [0u8; DIGITS];
    for digit in &mut code {
        *digit = b'0' + u8::try_from(left % 10).unwrap_or_default();
        left /= 10;
    }
    Ok(code)
}

fn text(code: &Code) -> String {
    code.iter().map(|&digit| char::from(digit)).collect()
}

/// The code in `typed`, spaces and dashes aside.
fn read(typed: &str) -> Option<Code> {
    let digits = typed.bytes().filter(|b| !matches!(b, b' ' | b'-'));
    digits.collect::<Vec<u8>>().try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_code_works_once_and_within_its_tries() {
        let proofs = Proofs::<u8, &str>::default();
        let start = Instant::now();
        let code = proofs.start(1, "new", "a@example.org", start);
        let code = code.unwrap().unwrap();
        assert_eq!(code.len(), DIGITS);
        let spaced = format!("{} {}", &code[..3], &code[3..]);
        assert!(matches!(proofs.typed(&2, &code, start), Typed::Gone));
        assert!(matches!(proofs.typed(&1, "", start), Typed::Wrong(4)));
        let right = proofs.typed(&1, &spaced, start);
        assert!(matches!(right, Typed::Right("new", to) if to == "a@example.org"));
        assert!(matches!(proofs.typed(&1, &code, start), Typed::Gone));

        let code = proofs.start(1, "new", "a@example.org", start);
        let code = code.unwrap().unwrap();
        for left in (0..TRIES).rev() {
            let wrong = proofs.typed(&1, "abcdef", start);
            assert!(matches!(wrong, Typed::Wrong(tries) if tries == left));
        }
        assert!(matches!(proofs.typed(&1, &code, start), Typed::Gone));

        let code = proofs.start(1, "new", "a@example.org", start);
        let late = proofs.typed(&1, &code.unwrap().unwrap(), start + LASTS);
        assert!(matches!(late, Typed::Gone));
    }

    #[tokio::test]
    async fn a_code_is_sent_again_twice_a_minute_apart() {
        let proofs = Proofs::<u8, ()>::default();
        let start = Instant::now();
        let first = proofs.start(1, (), "a@example.org", start);
        let first = first.unwrap().unwrap();
        assert_eq!(proofs.again(&1, start).unwrap_err(), NotAgain::Soon);
        let mut now = start;
        let mut last = first;
        for _ in 1..SENDS {
            now += BETWEEN;
            last = proofs.again(&1, now).unwrap().2;
        }
        now += BETWEEN;
        assert_eq!(proofs.again(&1, now).unwrap_err(), NotAgain::Spent);
        assert_eq!(proofs.again(&2, now).unwrap_err(), NotAgain::Gone);
        assert!(matches!(proofs.typed(&1, &last, now), Typed::Right(..)));

        for key in 0..=u8::MAX {
            let sent = proofs.start(key, (), "a@example.org", now).unwrap();
            assert_eq!(sent.is_some(), usize::from(key) < MOST);
        }
    }
}
