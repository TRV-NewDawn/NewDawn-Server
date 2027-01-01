//! How many launchers are open. Each asks for `/launcher.json` about every two minutes, so those
//! that asked lately are open. A launcher tells a number that it makes up at each start, which
//! says nothing of its player, and all of this is in memory alone.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::Duration;

use libretrv_admin::http::Request;
use tokio::time::Instant;

use crate::net::{Counted, lock};

/// How long a launcher counts after it asked: one answer may get lost.
const STAYS: Duration = Duration::from_secs(5 * 60);

/// Launchers counted from one address at most, so that nobody makes up a crowd.
const PER_ADDRESS: usize = 6;

/// Launchers counted at most.
const MOST: usize = 50_000;

/// The header with the launcher's number, in hexadecimal digits.
const NUMBER: &str = "x-libretrv-launcher";

#[derive(Default)]
pub(super) struct Launchers {
    /// When each asked last, by its address and number.
    seen: Mutex<HashMap<(IpAddr, u64), Instant>>,
}

impl Launchers {
    /// Notes the launcher that sent `request` from `client` at `now`, and says how many are open;
    /// `None` when no launcher sent it.
    pub(super) fn note(&self, client: IpAddr, request: &Request, now: Instant) -> Option<usize> {
        let agent = request.header("user-agent")?;
        if !agent.starts_with("LibreTRV-Launcher/") {
            return None;
        }
        // An older launcher has no number: then its address counts once.
        let number = request.header(NUMBER);
        let number = number.and_then(|number| u64::from_str_radix(number, 16).ok());
        let one = (client.counted(), number.unwrap_or(0));
        let mut seen = lock(&self.seen);
        seen.retain(|_, at| now.duration_since(*at) < STAYS);
        let room = || seen.keys().filter(|(from, _)| *from == one.0).count() < PER_ADDRESS;
        if seen.contains_key(&one) || seen.len() < MOST && room() {
            seen.insert(one, now);
        }
        Some(seen.len())
    }
}

#[cfg(test)]
mod tests {
    use libretrv_admin::http::Method;

    use super::*;

    fn from(agent: &str, number: Option<&str>) -> Request {
        let mut headers = vec![("user-agent".to_owned(), agent.to_owned())];
        headers.extend(number.map(|number| (NUMBER.to_owned(), number.to_owned())));
        Request {
            method: Method::Get,
            head_only: false,
            path: "/launcher.json".into(),
            query: None,
            headers,
            body: Vec::new(),
        }
    }

    #[test]
    fn open_launchers_count_once_and_closed_ones_go() {
        let launchers = Launchers::default();
        let (one, two): (IpAddr, IpAddr) = ([192, 0, 2, 1].into(), [192, 0, 2, 2].into());
        let start = Instant::now();
        let own = |number| from("LibreTRV-Launcher/2026.12.31", number);
        let note = |ip, number, after| {
            launchers.note(ip, &own(number), start + Duration::from_secs(after))
        };
        assert_eq!(note(one, Some("a1"), 0), Some(1));
        assert_eq!(note(one, Some("a1"), 120), Some(1), "the same one again");
        assert_eq!(note(one, Some("b2"), 120), Some(2), "a second one there");
        assert_eq!(note(two, None, 130), Some(3), "an older one");
        assert_eq!(note(two, Some("no number"), 130), Some(3));
        let browser = from("Mozilla/5.0", Some("c3"));
        assert_eq!(launchers.note(one, &browser, start), None);
        assert_eq!(note(one, Some("a1"), 425), Some(2), "the second one closed");
        assert_eq!(note(one, Some("a1"), 1000), Some(1));
    }

    #[test]
    fn nobody_makes_up_a_crowd() {
        let launchers = Launchers::default();
        let now = Instant::now();
        for number in 0..100u64 {
            let ip: IpAddr = format!("2001:db8::{number:x}").parse().unwrap();
            let made_up = from("LibreTRV-Launcher/1", Some(&format!("{number:x}")));
            launchers.note(ip, &made_up, now);
        }
        let last = from("LibreTRV-Launcher/1", Some("0"));
        let ip = "2001:db8::1".parse().unwrap();
        assert_eq!(launchers.note(ip, &last, now), Some(PER_ADDRESS));
    }
}
