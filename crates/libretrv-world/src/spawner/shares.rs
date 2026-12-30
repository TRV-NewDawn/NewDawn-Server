//! Who the open ground's next mobs are for. Room goes by player, not by world: each living player
//! may have `spawner.awake_per_player` (tuning.yaml) awake ones about them. A mob counts for every
//! player near it, so those who stand together share theirs, and one nobody is near counts for
//! none. A crowd in one place costs what one player there does, and empties no other place.

use std::collections::BTreeMap;

/// The living players, and how many awake mobs each has about them.
pub(crate) struct Shares {
    players: Vec<([f32; 3], usize)>,
    /// How near a mob counts, as far as it wakes.
    reach: f32,
    /// The most a player's own count wakes.
    most: usize,
}

/// How far apart two spots are.
fn away(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[2] - b[2]).hypot(a[1] - b[1])
}

impl Shares {
    pub(crate) fn new(players: &[[f32; 3]], reach: f32, most: usize) -> Self {
        Self {
            players: players.iter().map(|&at| (at, 0)).collect(),
            reach,
            most,
        }
    }

    /// Counts a mob awake at `mob` for each player near it.
    pub(crate) fn count(&mut self, mob: [f32; 3]) {
        for (at, held) in &mut self.players {
            *held += usize::from(away(*at, mob) <= self.reach);
        }
    }

    /// Whether a player near `home` has room for one more.
    pub(crate) fn wants(&self, home: [f32; 3]) -> bool {
        let mut near = self.players.iter();
        near.any(|&(at, held)| held < self.most && away(at, home) <= self.reach)
    }

    /// The sleeping `homes` that players are near, in the order they wake: whoever has the fewest
    /// mobs comes first, each player's nearest first. So a world near its most has some for all.
    pub(crate) fn turns<K: Ord + Copy>(&self, homes: &[(K, [f32; 3])]) -> Vec<(K, [f32; 3])> {
        let mut turns: BTreeMap<K, (usize, f32, [f32; 3])> = BTreeMap::new();
        for &(at, held) in &self.players {
            let near = homes.iter().map(|&(key, home)| (key, home, away(at, home)));
            let mut near: Vec<_> = near.filter(|&(.., far)| far <= self.reach).collect();
            near.sort_by(|a, b| a.2.total_cmp(&b.2));
            for (index, (key, home, far)) in near.into_iter().enumerate() {
                let turn = (held + index, far, home);
                let first = turns.entry(key).or_insert(turn);
                if (turn.0, turn.1) < (first.0, first.1) {
                    *first = turn;
                }
            }
        }
        let mut turns: Vec<_> = turns.into_iter().collect();
        turns.sort_by(|(_, a), (_, b)| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        turns
            .into_iter()
            .map(|(key, (.., home))| (key, home))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Homes along a line from `x`, a block apart, keyed from `first`.
    fn row(first: usize, count: usize, x: f32) -> Vec<(usize, [f32; 3])> {
        (0..count)
            .map(|i| (first + i, [x + i as f32, 0.0, 0.0]))
            .collect()
    }

    /// What wakes of `homes` with room for `room` in the world.
    fn woken(shares: &mut Shares, homes: &[(usize, [f32; 3])], room: usize) -> Vec<usize> {
        let mut woken = Vec::new();
        for (key, home) in shares.turns(homes) {
            if woken.len() < room && shares.wants(home) {
                shares.count(home);
                woken.push(key);
            }
        }
        woken
    }

    const ALL: usize = usize::MAX;

    #[test]
    fn players_together_share_and_apart_have_their_own() {
        let homes = [row(0, 40, 0.0), row(100, 40, 1000.0)].concat();
        let crowd = vec![[0.0; 3]; 30];
        assert_eq!(
            woken(&mut Shares::new(&crowd, 64.0, 24), &homes, ALL).len(),
            24
        );
        let apart = [crowd, vec![[1000.0, 0.0, 0.0]]].concat();
        let both = woken(&mut Shares::new(&apart, 64.0, 24), &homes, ALL);
        assert_eq!(both.iter().filter(|&&key| key < 100).count(), 24);
        assert_eq!(both.iter().filter(|&&key| key >= 100).count(), 24);
    }

    #[test]
    fn mobs_left_behind_take_no_room() {
        let homes = row(0, 40, 1000.0);
        let mut shares = Shares::new(&[[1000.0, 0.0, 0.0]], 64.0, 24);
        // Those of where the player came from.
        (0..24).for_each(|_| shares.count([0.0; 3]));
        assert_eq!(woken(&mut shares, &homes, ALL).len(), 24);
    }

    /// With room for ten in the world, a place with none gets them before a place with many.
    #[test]
    fn a_full_world_wakes_for_who_has_the_fewest() {
        let homes = [row(0, 40, 0.0), row(100, 40, 1000.0)].concat();
        let mut shares = Shares::new(&[[0.0; 3], [1000.0, 0.0, 0.0]], 64.0, 24);
        (0..12).for_each(|_| shares.count([0.0; 3]));
        assert_eq!(
            woken(&mut shares, &homes, 10),
            (100..110).collect::<Vec<_>>()
        );
        let mut shares = Shares::new(&[[0.0; 3], [1000.0, 0.0, 0.0]], 64.0, 24);
        let even = woken(&mut shares, &homes, 10);
        assert_eq!(even.iter().filter(|&&key| key < 100).count(), 5);
    }
}
