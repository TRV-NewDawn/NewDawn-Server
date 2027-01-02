//! How much of something a player does in a while, such as shots or blocks walked, held against how much
//! it can do. What it doesn't use it may catch up on later, up to a limit: a slow line brings what was
//! done apart together.

use std::time::Instant;

/// What is left to a player of what it can do.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pace {
    left: f32,
    /// When it last did some; before the first time all of it is left.
    at: Option<Instant>,
}

impl Pace {
    /// It does `amount` at `now`, of `rate` a second, and can save up `most`. Returns how much of it
    /// is too much.
    pub fn spend(&mut self, amount: f32, rate: f32, most: f32, now: Instant) -> f32 {
        let gained = self.at.map_or(most, |at| {
            rate * now.saturating_duration_since(at).as_secs_f32()
        });
        self.at = Some(self.at.map_or(now, |at| at.max(now)));
        let left = self.left + gained - amount;
        self.left = left.clamp(0.0, most);
        (-left).max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn only_what_goes_on_too_fast_is_too_much() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        // Ten a second, each of them on time, then what a stop of half a second saved up at once.
        let mut pace = Pace::default();
        for n in 0..100 {
            assert_eq!(pace.spend(1.0, 10.0, 5.0, at(n * 100)), 0.0, "{n}");
        }
        for _ in 0..5 {
            assert_eq!(pace.spend(1.0, 10.0, 5.0, at(10_500)), 0.0);
        }
        // Twice as fast: the savings last a while, then half of it is too much.
        let mut pace = Pace::default();
        let over: f32 = (0..100)
            .map(|n| pace.spend(1.0, 10.0, 5.0, at(n * 50)))
            .sum();
        assert!((over - 45.0).abs() < 1.0, "{over}");
        // A clock that goes back gives nothing.
        assert_eq!(pace.spend(1.0, 10.0, 5.0, at(0)), 1.0);
    }
}
