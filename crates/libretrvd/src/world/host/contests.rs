//! The contests: data/leaderboards.yaml's on boards trvd tracks, listed at each world entry in
//! the `leaderboardcontest` service's 0x2E6 and paid while `leaderboards.contests` is on.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, PoisonError};
use std::time::Instant;

use libretrv_content::tables::{Claims, LeaderboardTable};
use libretrv_store::{AccountId, ClubId, EventKind, Store, StoreError};
use libretrv_world::SessionId;
use libretrv_world::crafting::next_reset;
use serde::Deserialize;
use tracing::{info, warn};

use super::WorldHost;
use super::api::{ApiContest, ApiWinner, time_of};
use super::boards::{Boards, data};
use super::claims::Reward;
use crate::protocol::{self, BoardRow, ContestTier};
use crate::world::content::Claiming;

/// The profile `extra` key of the last period end paid, by contest board (a board is named in the
/// contests of its own period alone, [`Contests::load`]).
const PAID_KEY: &str = "contests_paid";
/// A contest claim's text: "Leaderboard Contest: {0}\nRank: {1} - Score: {2}", the score
/// shown whole. Its use here is a guess.
const CONTEST_TEXT: &str = "$Claims_ContestDescription";
const WEEK_MS: i64 = 7 * 86_400_000;
/// The last rank of a contest that is an event, and is kept for good.
const PODIUM: i64 = 3;
/// The most players of one contest that are kept so, when many share a rank.
const PODIUM_MAX: usize = 20;

/// Players with their rank and score, the first place first.
type Placed = Vec<(AccountId, i64, f64)>;

/// The tiers of the boards that name the same ones.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rewards {
    boards: Vec<i64>,
    tiers: Vec<ContestTier>,
}

/// data/leaderboards.yaml's contests: the boards of a day's and of every week's, those each week
/// names besides, in turn from `first_week`, and their tiers.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ContestsFile {
    daily: Vec<i64>,
    weekly: Vec<i64>,
    /// When the first of `weeks` began, Unix milliseconds.
    first_week: i64,
    weeks: Vec<Vec<i64>>,
    rewards: Vec<Rewards>,
}

/// The contests trvd lists and pays: the boards by period, and the tiers of each.
#[derive(Debug, Default)]
pub(crate) struct Contests {
    daily: Vec<i64>,
    weekly: Vec<i64>,
    first_week: i64,
    weeks: Vec<Vec<i64>>,
    tiers: BTreeMap<i64, Vec<ContestTier>>,
}

impl Contests {
    /// data/leaderboards.yaml's contests ([`Contests::of`]).
    pub(crate) fn load(
        table: &LeaderboardTable,
        claims: &Claims,
        refusal: impl Fn(&str) -> Option<&'static str>,
    ) -> Self {
        Self::of(&data().contests, table, claims, refusal)
    }

    /// `file`'s contests on the boards of `table` trvd tracks for their period, each with the
    /// tiers whose claim `claims` has and whose items `refusal` gives no reason against; what is
    /// left out is logged.
    pub(super) fn of(
        file: &ContestsFile,
        table: &LeaderboardTable,
        claims: &Claims,
        refusal: impl Fn(&str) -> Option<&'static str>,
    ) -> Self {
        let mut tiers = BTreeMap::<i64, Vec<ContestTier>>::new();
        for row in &file.rewards {
            let given = row.tiers.iter().filter(|(key, ..)| {
                let why = match claims.get(key) {
                    None => Some("no claim template"),
                    Some(claim) => claim.items.iter().find_map(|(item, _)| refusal(item)),
                };
                if let Some(why) = why {
                    warn!(%key, "a contest tier of {why}, left out");
                }
                why.is_none()
            });
            let given: Vec<ContestTier> = given.cloned().collect();
            for &board in &row.boards {
                tiers.entry(board).or_default().extend_from_slice(&given);
            }
        }
        tiers.retain(|_, tiers| !tiers.is_empty());
        let weekly = || file.weeks.iter().chain([&file.weekly]).flatten();
        let named = file.daily.iter().chain(weekly()).copied().collect();
        let tracked = Boards::new(table, &named);
        // An all-time board in a weekly contest: its standing at the week's end (the captures'
        // weekly mastery boards 1, 20 and 100), kept. Club Power Rank, summed live, likewise.
        let scored = |reset: i64, board: i64| {
            let of = tracked.reset(board);
            let live = reset == 2 && (of == Some(0) || tracked.ranks_clubs(board));
            of == Some(reset) || live
        };
        let mut left = BTreeSet::new();
        let mut kept = |reset: i64, boards: &[i64]| {
            let (kept, out): (Vec<i64>, Vec<i64>) = (boards.iter())
                .partition(|&&board| scored(reset, board) && tiers.contains_key(&board));
            left.extend(out);
            kept
        };
        let daily = kept(1, &file.daily);
        let weekly = kept(2, &file.weekly);
        let weeks = file.weeks.iter().map(|week| kept(2, week)).collect();
        if !left.is_empty() {
            info!(boards = ?left, "contests on boards trvd does not score or reward, left out");
        }
        Self {
            daily,
            weekly,
            first_week: file.first_week,
            weeks,
            tiers,
        }
    }

    /// The boards the contests name.
    pub(crate) fn boards(&self) -> BTreeSet<i64> {
        let weeks = self.weeks.iter().chain([&self.daily, &self.weekly]);
        weeks.flatten().copied().collect()
    }

    /// The contests of the period of `reset` that ends at `ends`: each board named then, with
    /// its tiers.
    pub(super) fn named(&self, reset: i64, ends: i64) -> Vec<(i64, &[ContestTier])> {
        let (every, turn): (&[i64], &[i64]) = match reset {
            1 => (&self.daily, &[]),
            2 => (&self.weekly, self.week(ends)),
            _ => (&[], &[]),
        };
        let boards = every.iter().chain(turn);
        let tiers = |&board| Some((board, self.tiers.get(&board)?.as_slice()));
        boards.filter_map(tiers).collect()
    }

    /// What the week that ends at `ends` names besides every week's.
    fn week(&self, ends: i64) -> &[i64] {
        let gone = (ends - WEEK_MS - self.first_week).div_euclid(WEEK_MS);
        let turn = i64::try_from(self.weeks.len()).ok();
        let turn = turn.and_then(|len| gone.checked_rem_euclid(len));
        let turn = turn.and_then(|turn| self.weeks.get(usize::try_from(turn).ok()?));
        turn.map_or(&[], Vec::as_slice)
    }
}

/// The keys of `tiers` that `rank` and `score` earn, by the REWARDS panel's rule.
fn earned(tiers: &[ContestTier], rank: i64, score: f64) -> impl Iterator<Item = &String> {
    let earns = move |(_, least, worst, _): &&ContestTier| {
        score >= *least && (*worst < 1 || rank <= *worst)
    };
    tiers.iter().filter(earns).map(|(key, ..)| key)
}

/// The ends of the periods of `reset` after `after` until `until`, oldest first.
fn ends_between(reset: i64, after: i64, until: i64) -> Vec<i64> {
    let ends = std::iter::successors(next_reset(reset, after), |&end| next_reset(reset, end));
    ends.take_while(|&end| end <= until).collect()
}

impl WorldHost {
    /// Lists and pays `contests`, none while they are off: the boards they name
    /// tracked, the start line kept or removed. Before any join: a member keeps the boards of its
    /// join.
    pub(crate) fn set_contests(&mut self, store: &mut Store, contests: Option<Arc<Contests>>) {
        let named = contests.as_ref().map(|c| c.boards()).unwrap_or_default();
        let boards = Boards::new(&self.registry.content().leaderboards, &named);
        self.boards = Arc::new(boards);
        let wall = self.registry.wall_ms(Instant::now());
        let since = store
            .metrics()
            .contests_since(contests.as_ref().map(|_| wall));
        let since = since.inspect_err(|error| warn!(%error, "contests' start did not read"));
        self.contests = contests.zip(since.ok().flatten());
    }

    /// Makes this host the one that removes the scores of old periods, now and at each crossing:
    /// the store thread's, which owns no world.
    pub(crate) fn prune_board_scores(&mut self, store: &mut Store) {
        self.prunes_boards = true;
        self.prune_boards(store, self.registry.wall_ms(Instant::now()));
    }

    /// Removes the scores of the periods that ended `keep_weeks` before `wall`, on the host that
    /// prunes them ([`WorldHost::prune_board_scores`]).
    pub(super) fn prune_boards(&self, store: &mut Store, wall: i64) {
        if !self.prunes_boards {
            return;
        }
        let before = wall - data().keep_weeks * WEEK_MS;
        if let Err(error) = store.metrics().prune(before) {
            warn!(%error, "old leaderboard scores were not removed");
        }
    }

    /// What a player's stream counts down to: the challenge, and the resets with the contests that end then.
    pub(crate) fn event_timers(&self) -> Vec<serde_json::Value> {
        let timer = |name: String, at: i64| serde_json::json!({"name": name, "at": at});
        let now = self.registry.wall_ms(Instant::now());
        let report = self.challenge_report();
        let mut timers: Vec<_> = (report.runs.iter())
            .map(|run| {
                let mut name = run.key.replace('_', " ");
                if let Some(first) = name.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                timer(format!("{name} ends"), run.ends)
            })
            .collect();
        if timers.is_empty() && !report.rotation.is_empty() {
            timers.push(timer("Next challenge".to_owned(), report.next_start));
        }
        for (reset, every) in [(1, "Daily"), (2, "Weekly")] {
            let Some(ends) = next_reset(reset, now) else {
                continue;
            };
            let contests = self.contests.as_ref();
            let name = match contests.map_or(0, |(contests, _)| contests.named(reset, ends).len()) {
                0 => format!("{every} reset"),
                1 => format!("{every} reset, 1 contest ends"),
                n => format!("{every} reset, {n} contests end"),
            };
            timers.push(timer(name, ends));
        }
        timers
    }

    /// The `leaderboardcontest` service's 0x2E6 at `now`: the contests of the day and the week
    /// under way, none while they are off, and their ends; `None`, logged, when it is not built.
    pub(crate) fn contests_body(&self, now: Instant) -> Option<Vec<u8>> {
        let wall = self.registry.wall_ms(now);
        let ends = [0, 1, 2].map(|reset| next_reset(reset, wall).unwrap_or_default());
        let listed = |reset: usize| match &self.contests {
            Some((contests, _)) => contests.named(reset as i64, ends[reset]),
            None => Vec::new(),
        };
        let body = protocol::contests_body([0, 1, 2].map(listed), ends);
        body.inspect_err(|error| warn!(%error, "the contests could not be listed"))
            .ok()
    }

    /// Pays the contests of one member due a think: one that joined, or each once a period's
    /// grace passed.
    pub(super) fn pay_contests(&mut self, store: &mut Store, now: Instant) {
        let Some((contests, since)) = self.contests.clone() else {
            return;
        };
        let wall = self.registry.wall_ms(now);
        if self.contests_at.is_some_and(|at| wall >= at) {
            self.contests_at = None;
            let tallies = self.members.values_mut().filter_map(|m| m.tally.as_mut());
            tallies.for_each(|tally| tally.contests = true);
            if self.prunes_boards {
                self.keep_standings(store, &contests, (since, wall));
            }
        }
        let due = self.members.iter_mut().find_map(|(&session, member)| {
            let tally = member.tally.as_mut()?;
            std::mem::take(&mut tally.contests).then_some(session)
        });
        if let Some(session) = due {
            self.pay_contest(store, session, &contests, (since, wall));
        }
    }

    /// Pays `session`'s player each period of `contests` it was not paid that ended after `since`
    /// and a grace before `wall`, within `keep_weeks`, oldest first. A read or a
    /// payment that fails stops it, to pay again the next time.
    fn pay_contest(
        &mut self,
        store: &mut Store,
        session: SessionId,
        contests: &Contests,
        (since, wall): (i64, i64),
    ) {
        let Some(member) = self.members.get(&session) else {
            return;
        };
        let account = member.account;
        let held = member.tally.as_ref().and_then(|t| t.contests_paid.clone());
        let read = || self.read_extra::<BTreeMap<i64, i64>>(store, account, PAID_KEY);
        let Some(mut paid) = held.or_else(read) else {
            warn!("a player's contests paid did not read; none pays");
            return;
        };
        self.keep_paid(session, &paid);
        let file = data();
        let after = since.max(wall - file.keep_weeks * WEEK_MS);
        let content = Arc::clone(self.registry.content());
        let mut marked = false;
        for reset in [1, 2] {
            let ended = ends_between(reset, after, wall - file.grace_s * 1000);
            let latest = ended.last().copied();
            for ends in ended {
                for (board, tiers) in contests.named(reset, ends) {
                    if paid.get(&board).is_some_and(|&at| at >= ends) {
                        continue;
                    }
                    paid.insert(board, ends);
                    marked = true;
                    let own = self.contest_standing(store, (board, tiers), ends, account, latest);
                    let own = match own {
                        Ok(own) => own,
                        Err(error) => {
                            warn!(board, %error, "a contest's ranking did not read; it pays later");
                            return;
                        }
                    };
                    let Some((rank, score)) = own else {
                        continue;
                    };
                    let keys: Vec<String> = earned(tiers, rank, score).cloned().collect();
                    if keys.is_empty() {
                        continue;
                    }
                    let name = content.leaderboards.boards.get(&board);
                    let name = name.map_or("", |board| board.name.as_str());
                    let score = format!("{:.0}", score.floor());
                    let text = [CONTEST_TEXT, name, &rank.to_string(), &score].map(str::to_owned);
                    let mark = serde_json::json!(paid);
                    let reward = Reward {
                        keys: &keys,
                        claiming: Claiming::Items,
                        text: Some(&text),
                        adjust: None,
                        extra: &[],
                        adhoc: &[],
                    };
                    match self.give_claim_with(store, account, reward, &[(PAID_KEY, &mark)]) {
                        Ok(gave) => {
                            marked = false;
                            self.keep_paid(session, &paid);
                            self.tell_gave(account, gave);
                            if rank <= PODIUM {
                                let details = serde_json::json!({ "board": board, "name": name, "rank": rank });
                                let won = EventKind::ContestWon;
                                if let Err(error) =
                                    store.events().record(won, Some(account), &details)
                                {
                                    warn!(board, %error, "a contest won was not recorded");
                                }
                            }
                        }
                        Err(_) => {
                            warn!(board, "a contest's tiers were not given; they pay later");
                            return;
                        }
                    }
                }
            }
        }
        if marked {
            let mark = serde_json::json!(paid);
            match store.profile().set_extras(account, &[(PAID_KEY, &mark)]) {
                Ok(()) => self.keep_paid(session, &paid),
                Err(error) => warn!(%error, "a player's contests paid were not kept"),
            }
        }
    }

    /// `account`'s rank and score on contest board `board` in its period that ended at `ends`;
    /// `None` when it has none. A board ranked live reads the standing kept at that end, kept
    /// first when `ends` is the `latest` ended.
    fn contest_standing(
        &mut self,
        store: &mut Store,
        (board, tiers): (i64, &[ContestTier]),
        ends: i64,
        account: AccountId,
        latest: Option<i64>,
    ) -> Result<Option<(i64, f64)>, StoreError> {
        if !self.boards.ranks_live(board) {
            let rows = self.contest_ranking(store, board, ends)?;
            let own = rows.iter().find(|row| row.id == account.0);
            return Ok(own.map(|row| (i64::from(row.rank), row.score)));
        }
        if latest == Some(ends) {
            self.keep_standing(store, (board, tiers), ends)?;
        }
        store.metrics().kept_standing(board, ends, account)
    }

    /// On the host that prunes the boards, once a period's grace passed: the standing of each
    /// board ranked live of the latest ended periods kept, if no host kept it.
    fn keep_standings(
        &mut self,
        store: &mut Store,
        contests: &Contests,
        (since, wall): (i64, i64),
    ) {
        let grace = data().grace_s * 1000;
        for reset in [1, 2] {
            let Some(&ends) = ends_between(reset, since, wall - grace).last() else {
                continue;
            };
            for (board, tiers) in contests.named(reset, ends) {
                if !self.boards.ranks_live(board) {
                    continue;
                }
                if let Err(error) = self.keep_standing(store, (board, tiers), ends) {
                    warn!(board, %error, "a contest's standing was not kept");
                }
            }
        }
    }

    /// Keeps contest board `board`'s standing at the period end `ends` as it ranks now, unless a
    /// host kept it already. It keeps each account that earns one of `tiers`. On a board of
    /// clubs, each member of a placed club that pays, with the club's rank and score.
    fn keep_standing(
        &mut self,
        store: &mut Store,
        (board, tiers): (i64, &[ContestTier]),
        ends: i64,
    ) -> Result<(), StoreError> {
        if store.metrics().standing_kept(board, ends)? {
            return Ok(());
        }
        let rows = self.ranked(store, board, ends - 1)?;
        let placed = rows.iter().filter_map(|row| {
            let rank = i64::from(row.rank);
            earned(tiers, rank, row.score).next()?;
            Some((row.id, rank, row.score))
        });
        let mut kept: Vec<(AccountId, i64, f64)> = Vec::new();
        if self.boards.ranks_clubs(board) {
            if let Some(clubs) = &self.clubs {
                let book = clubs.read().unwrap_or_else(PoisonError::into_inner);
                for (club, rank, score) in placed {
                    let Some(club) = book.club(ClubId(club)) else {
                        continue;
                    };
                    let pays = |(_, member): &(&AccountId, &libretrv_world::clubs::Member)| {
                        member.primary
                            && member.rank.is_member()
                            && member.joined_at.saturating_mul(1000) < ends
                    };
                    let members = club.members.iter().filter(pays);
                    kept.extend(members.map(|(&account, _)| (account, rank, score)));
                }
            }
        } else {
            kept.extend(placed.map(|(account, rank, score)| (AccountId(account), rank, score)));
        }
        if store.metrics().keep_standing(board, ends, &kept)? {
            info!(
                board,
                ends,
                accounts = kept.len(),
                "a contest's standing kept at its end"
            );
        }
        Ok(())
    }

    /// Who earned one of `tiers` in contest board `board`'s period that ended at `ends`, the first place first;
    /// `None` for a board of clubs, whose standing keeps the members and not the club, and for one whose standing is
    /// not kept yet.
    fn placed(
        &mut self,
        store: &mut Store,
        (board, tiers): (i64, &[ContestTier]),
        ends: i64,
    ) -> Result<Option<Placed>, StoreError> {
        if self.boards.ranks_clubs(board) {
            return Ok(None);
        }
        if self.boards.ranks_live(board) {
            let kept = store.metrics().standing_kept(board, ends)?;
            return match kept {
                true => store.metrics().standing(board, ends).map(Some),
                false => Ok(None),
            };
        }
        let rows = self.ranked(store, board, ends - 1)?.into_iter();
        let rows = rows.map(|row| (AccountId(row.id), i64::from(row.rank), row.score));
        let earns =
            |(_, rank, score): &(_, i64, f64)| earned(tiers, *rank, *score).next().is_some();
        Ok(Some(rows.filter(earns).collect()))
    }

    /// Keeps the first places of each contest that ended since the last time, as far back as its scores are kept.
    pub(crate) fn keep_podiums(&mut self, store: &mut Store) {
        let Some((contests, since)) = self.contests.clone().filter(|_| self.prunes_boards) else {
            return;
        };
        let wall = self.registry.wall_ms(Instant::now());
        self.keep_standings(store, &contests, (since, wall));
        let settled = wall - data().grace_s * 1000;
        let after = since.max(wall - data().keep_weeks * WEEK_MS);
        for reset in [1, 2] {
            if let Err(error) = self.keep_podiums_of(store, &contests, reset, (after, settled)) {
                warn!(reset, %error, "the contests' first places were not kept; they are the next time");
            }
        }
    }

    fn keep_podiums_of(
        &mut self,
        store: &mut Store,
        contests: &Contests,
        reset: i64,
        (after, settled): (i64, i64),
    ) -> Result<(), StoreError> {
        let through = store.metrics().podiums_through(reset)?;
        let after = through.map_or(after, |through| through.max(after));
        for ends in ends_between(reset, after, settled) {
            let mut rows = Vec::new();
            for (board, tiers) in contests.named(reset, ends) {
                let placed = self.placed(store, (board, tiers), ends)?;
                let first = placed.into_iter().flatten();
                let first = first.filter(|(_, rank, _)| *rank <= PODIUM);
                rows.extend(
                    first
                        .take(PODIUM_MAX)
                        .map(|(account, rank, score)| (board, account, rank, score)),
                );
            }
            store.metrics().keep_podiums((reset, ends), &rows)?;
        }
        Ok(())
    }

    /// The first places of every ended contest that are kept ([`libretrv_store::Podium`]), the last contest first.
    pub(crate) fn api_past_winners(
        &self,
        store: &mut Store,
    ) -> Result<Vec<ApiContest>, StoreError> {
        let mut found: Vec<ApiContest> = Vec::new();
        let mut last = None;
        for won in store.visibility().podiums()? {
            let contest = (won.period_ends, won.board);
            if last != Some(contest) {
                last = Some(contest);
                found.push(ApiContest {
                    board: won.board,
                    name: self.board_name(won.board),
                    period: if won.reset == 1 { "daily" } else { "weekly" },
                    ended_at: time_of(won.period_ends),
                    winners: Vec::new(),
                });
            }
            if let Some(contest) = found.last_mut() {
                contest.winners.push(ApiWinner {
                    rank: won.rank,
                    id: won.account.0,
                    name: won.name,
                    score: won.score,
                });
            }
        }
        Ok(found)
    }

    /// The contests of the last day and week whose grace passed, each with the players who earned one of its tiers,
    /// without those who are never seen or want to be left off, and without the contests that [`WorldHost::placed`]
    /// knows nothing of.
    pub(crate) fn api_winners(&mut self, store: &mut Store) -> Result<Vec<ApiContest>, StoreError> {
        let Some((contests, since)) = self.contests.clone() else {
            return Ok(Vec::new());
        };
        let settled = self.registry.wall_ms(Instant::now()) - data().grace_s * 1000;
        let mut found = Vec::new();
        for (reset, period) in [(1, "daily"), (2, "weekly")] {
            let Some(&ends) = ends_between(reset, since, settled).last() else {
                continue;
            };
            for (board, tiers) in contests.named(reset, ends) {
                let Some(placed) = self.placed(store, (board, tiers), ends)? else {
                    continue;
                };
                let accounts: Vec<_> = placed.iter().map(|(account, ..)| *account).collect();
                let seen = store.visibility().of_all(&accounts)?;
                let winners = placed.into_iter().filter_map(|(account, rank, score)| {
                    let seen = seen.get(&account).filter(|seen| !seen.shows.off_boards)?;
                    Some(ApiWinner {
                        rank,
                        id: account.0,
                        name: seen.name.clone(),
                        score,
                    })
                });
                found.push(ApiContest {
                    board,
                    name: self.board_name(board),
                    period,
                    ended_at: time_of(ends),
                    winners: winners.collect(),
                });
            }
        }
        Ok(found)
    }

    /// Keeps `paid`, as the store holds it, on `session`'s tally.
    fn keep_paid(&mut self, session: SessionId, paid: &BTreeMap<i64, i64>) {
        let member = self.members.get_mut(&session);
        if let Some(tally) = member.and_then(|member| member.tally.as_mut()) {
            tally.contests_paid = Some(paid.clone());
        }
    }

    /// The ranking of contest board `board` in its period that ended at `ends`, read once: an
    /// ended period is frozen.
    fn contest_ranking(
        &mut self,
        store: &mut Store,
        board: i64,
        ends: i64,
    ) -> Result<Arc<Vec<BoardRow>>, StoreError> {
        if let Some(rows) = self.contest_rankings.get(&(board, ends)) {
            return Ok(Arc::clone(rows));
        }
        let rows = Arc::new(self.ranked(store, board, ends - 1)?);
        self.contest_rankings
            .insert((board, ends), Arc::clone(&rows));
        Ok(rows)
    }
}
