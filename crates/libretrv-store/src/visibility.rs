//! What a stranger may see of a player: the one rule for all that trvd shows to people who are not signed in to the
//! game. Its own leaderboards and chat are not strangers.

use std::collections::{HashMap, HashSet};

use rusqlite::{OptionalExtension, params};

use crate::Store;
use crate::accounts;
use crate::error::Result;
use crate::ids::AccountId;
use crate::ts::{self, Ts};

/// Whether account `a` may be shown at all at `?1`: named, let in, whole, not banned
/// not about to be erased and none of the load test's.
pub(crate) const SHOWABLE: &str = "coalesce(a.display_name, '') <> '' AND a.allowed = 1
    AND a.glyph_account_id NOT LIKE 'bench:%'
    AND NOT EXISTS (SELECT 1 FROM account_logins l WHERE l.account_id = a.id
        AND (l.approved = 0 OR l.provisional_until IS NOT NULL))
    AND NOT EXISTS (SELECT 1 FROM sanctions b WHERE b.account_id = a.id AND b.kind = 'ban'
        AND b.lifted_at IS NULL AND (b.ends_at IS NULL OR b.ends_at > ?1))
    AND NOT EXISTS (SELECT 1 FROM account_deletions d WHERE d.account_id = a.id)";

/// What a player chose to show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shows {
    /// Its profile, to anyone; nobody sees it unless the player says so.
    pub profile: bool,
    /// Whether the website and the API leave it off their leaderboards.
    pub off_boards: bool,
    /// Whether who has a link to the map of a world sees where it is there.
    pub on_maps: bool,
}

/// A player that may be shown, and what it shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub account: AccountId,
    /// Its name in game.
    pub name: String,
    pub shows: Shows,
}

/// A place on the podium of an ended contest, of a player that may be shown there.
#[derive(Clone, Debug, PartialEq)]
pub struct Podium {
    pub board: i64,
    /// 1 for a daily contest, 2 for a weekly one.
    pub reset: i64,
    /// When the contest ended, Unix ms.
    pub period_ends: i64,
    pub rank: i64,
    pub score: f64,
    pub account: AccountId,
    pub name: String,
}

/// What strangers see of players; obtained from [`Store::visibility`].
pub struct Visibility<'s> {
    pub(crate) store: &'s mut Store,
}

impl Visibility<'_> {
    /// The players that may be shown among those `which` names, `value` its `?2`.
    fn read(&self, which: &str, value: &dyn rusqlite::ToSql) -> Result<Vec<Seen>> {
        let sql = format!(
            "SELECT a.id, a.display_name, a.public_profile, a.off_boards, a.on_maps FROM accounts a
             WHERE {SHOWABLE} AND {which}"
        );
        let mut statement = self.store.conn.prepare_cached(&sql)?;
        let seen = statement.query_map(params![Ts(ts::now()), value], |row| {
            Ok(Seen {
                account: row.get(0)?,
                name: row.get(1)?,
                shows: Shows {
                    profile: row.get(2)?,
                    off_boards: row.get(3)?,
                    on_maps: row.get(4)?,
                },
            })
        })?;
        Ok(seen.collect::<rusqlite::Result<_>>()?)
    }

    /// What may be seen of `account`; `None` for one that is banned, denied, not approved, not
    /// finished or without a name, which is never seen.
    pub fn of(&self, account: AccountId) -> Result<Option<Seen>> {
        Ok(self.read("a.id = ?2", &account)?.pop())
    }

    /// [`Visibility::of`] the player called `name`, in any case.
    pub fn named(&self, name: &str) -> Result<Option<Seen>> {
        let name = name.trim();
        Ok(self
            .read("a.display_name = ?2 COLLATE NOCASE LIMIT 1", &name)?
            .pop())
    }

    /// [`Visibility::of`] each of `accounts`, without those that are never seen.
    pub fn of_all(&self, accounts: &[AccountId]) -> Result<HashMap<AccountId, Seen>> {
        let ids: Vec<i64> = accounts.iter().map(|account| account.0).collect();
        let ids = serde_json::json!(ids).to_string();
        let seen = self.read("a.id IN (SELECT value FROM json_each(?2))", &ids)?;
        Ok(seen.into_iter().map(|seen| (seen.account, seen)).collect())
    }

    /// The players whose profile anyone may see and whose name starts with `start`, in any case, by
    /// name and `limit` at most.
    pub fn search(&self, start: &str, limit: usize) -> Result<Vec<Seen>> {
        let mut like = String::with_capacity(start.len() + 1);
        for c in start.chars() {
            if matches!(c, '%' | '_' | '\\') {
                like.push('\\');
            }
            like.push(c);
        }
        like.push('%');
        let which = format!(
            "a.public_profile = 1 AND a.display_name LIKE ?2 ESCAPE '\\'
             ORDER BY a.display_name COLLATE NOCASE LIMIT {limit}"
        );
        self.read(&which, &like)
    }

    /// The accounts that the website and the API leave off their leaderboards.
    pub fn off_boards(&self) -> Result<HashSet<AccountId>> {
        let sql = "SELECT id FROM accounts WHERE off_boards = 1";
        let mut statement = self.store.conn.prepare_cached(sql)?;
        let off = statement.query_map([], |row| row.get(0))?;
        Ok(off.collect::<rusqlite::Result<_>>()?)
    }

    /// The first places of all ended contests ([`crate::metrics::Metrics::keep_podiums`]), the last contest first,
    /// without the players that are never seen or want to be left off.
    pub fn podiums(&self) -> Result<Vec<Podium>> {
        let sql = format!(
            "SELECT p.board, p.reset, p.period_ends, p.rank, p.score, a.id, a.display_name
             FROM contest_podiums p JOIN accounts a ON a.id = p.account_id
             WHERE {SHOWABLE} AND a.off_boards = 0
             ORDER BY p.period_ends DESC, p.board, p.rank, a.id"
        );
        let mut statement = self.store.conn.prepare_cached(&sql)?;
        let podiums = statement.query_map([Ts(ts::now())], |row| {
            Ok(Podium {
                board: row.get(0)?,
                reset: row.get(1)?,
                period_ends: row.get(2)?,
                rank: row.get(3)?,
                score: row.get(4)?,
                account: row.get(5)?,
                name: row.get(6)?,
            })
        })?;
        Ok(podiums.collect::<rusqlite::Result<_>>()?)
    }

    /// What `account` chose to show, whether or not it may be seen.
    pub fn shows(&self, account: AccountId) -> Result<Shows> {
        let sql = "SELECT public_profile, off_boards, on_maps FROM accounts WHERE id = ?1";
        let shows = self.store.conn.query_row(sql, [account], |row| {
            Ok(Shows {
                profile: row.get(0)?,
                off_boards: row.get(1)?,
                on_maps: row.get(2)?,
            })
        });
        Ok(shows.optional()?.unwrap_or_default())
    }

    /// `account` shows `shows` from now on.
    pub fn choose(&mut self, account: AccountId, shows: Shows) -> Result<()> {
        let conn = &self.store.conn;
        accounts::ensure_exists(conn, account)?;
        conn.execute(
            "UPDATE accounts SET public_profile = ?2, off_boards = ?3, on_maps = ?4 WHERE id = ?1",
            params![account, shows.profile, shows.off_boards, shows.on_maps],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::Actor;
    use crate::auth::{Admission, SignUp};
    use crate::moderation::{NewSanction, SanctionKind};

    const OPEN: Shows = Shows {
        profile: true,
        off_boards: false,
        on_maps: true,
    };

    fn admin() -> Actor {
        Actor::Admin { uid: 1000, pid: 1 }
    }

    fn sign_up(store: &mut Store, login: &str, name: Option<&str>, approval: bool) -> AccountId {
        let sign_up = SignUp {
            player_name: name,
            login_name: login,
            password_hash: "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaGhhc2hoYXNoaGFzaA",
            code: None,
            email: None,
            admission: Admission {
                open: true,
                invites: true,
                approval,
            },
        };
        let made = store.auth().sign_up(Actor::server(), &sign_up).unwrap();
        made.account()
    }

    #[test]
    fn a_profile_is_private_until_its_player_shows_it() {
        let mut store = Store::open_in_memory().unwrap();
        let one = sign_up(&mut store, "zq_one", Some("Zq_One"), false);
        let seen = store.visibility().of(one).unwrap().unwrap();
        assert_eq!(
            (seen.name.as_str(), seen.shows),
            ("Zq_One", Shows::default())
        );
        assert!(store.visibility().search("zq_", 9).unwrap().is_empty());

        store.visibility().choose(one, OPEN).unwrap();
        assert_eq!(store.visibility().shows(one).unwrap(), OPEN);
        let named = store.visibility().named("zQ_oNE").unwrap().unwrap();
        assert_eq!((named.account, named.shows), (one, OPEN));
        assert_eq!(store.visibility().search("zq_o", 9).unwrap(), [named]);
        for nothing in ["zq%", "z_", "one", "\\"] {
            let found = store.visibility().search(nothing, 9).unwrap();
            assert!(found.is_empty(), "{nothing}");
        }
        assert!(store.visibility().off_boards().unwrap().is_empty());
        let off = Shows {
            off_boards: true,
            ..OPEN
        };
        store.visibility().choose(one, off).unwrap();
        assert_eq!(
            store.visibility().off_boards().unwrap(),
            HashSet::from([one])
        );
    }

    #[test]
    fn who_may_not_play_is_never_seen() {
        let mut store = Store::open_in_memory().unwrap();
        let banned = sign_up(&mut store, "zq_banned", Some("ZqBanned"), false);
        let denied = sign_up(&mut store, "zq_denied", Some("ZqDenied"), false);
        let waiting = sign_up(&mut store, "zq_waiting", Some("ZqWaiting"), true);
        let nameless = sign_up(&mut store, "zq_nameless", None, false);
        let leaving = sign_up(&mut store, "zq_leaving", Some("ZqLeaving"), false);
        let whole = sign_up(&mut store, "zq_whole", Some("ZqWhole"), false);
        let all = [banned, denied, waiting, nameless, leaving, whole];
        for account in all {
            store.visibility().choose(account, OPEN).unwrap();
        }
        let ban = NewSanction {
            kind: SanctionKind::Ban,
            channel: None,
            reason: "zq",
            ends_at: None,
            told: None,
        };
        (store.moderation().sanction(admin(), banned, &ban)).unwrap();
        store.accounts().deny(admin(), denied).unwrap();
        store.ask_erasure(leaving, ts::now()).unwrap();

        let visibility = store.visibility();
        for account in [banned, denied, waiting, nameless, leaving] {
            assert_eq!(visibility.of(account).unwrap(), None);
        }
        assert_eq!(visibility.named("ZqBanned").unwrap(), None);
        let found = visibility.search("zq", 9).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].account, whole);
        assert_eq!(visibility.of_all(&all).unwrap().len(), 1);
    }

    #[test]
    fn a_podium_shows_only_who_may_be_seen_on_boards() {
        let mut store = Store::open_in_memory().unwrap();
        let names = ["ZqOne", "ZqOff", "ZqBanned"];
        let [one, off, banned] = names.map(|name| sign_up(&mut store, name, Some(name), false));
        let rows = [
            (7, banned, 1, 9.0),
            (7, off, 2, 8.0),
            (7, one, 3, 7.0),
            (8, one, 1, 5.0),
        ];
        store.metrics().keep_podiums((2, 1_000), &rows).unwrap();
        store.metrics().keep_podiums((1, 2_000), &[]).unwrap();
        assert_eq!(store.metrics().podiums_through(2).unwrap(), Some(1_000));
        assert_eq!(store.metrics().podiums_through(1).unwrap(), Some(2_000));
        let shown = |store: &mut Store| {
            let podiums = store.visibility().podiums().unwrap().into_iter();
            podiums
                .map(|won| (won.board, won.rank, won.account))
                .collect::<Vec<_>>()
        };
        assert_eq!(shown(&mut store).len(), 4);
        let hidden = Shows {
            off_boards: true,
            ..OPEN
        };
        store.visibility().choose(off, hidden).unwrap();
        let ban = NewSanction {
            kind: SanctionKind::Ban,
            channel: None,
            reason: "zq",
            ends_at: None,
            told: None,
        };
        (store.moderation().sanction(admin(), banned, &ban)).unwrap();
        assert_eq!(shown(&mut store), [(7, 3, one), (8, 1, one)]);
        let clear = |store: &mut Store, board, ends| {
            (store.metrics().clear(admin(), (board, ends), Some(one))).unwrap();
        };
        clear(&mut store, 7, 999);
        assert_eq!(shown(&mut store).len(), 2);
        clear(&mut store, 7, 1_000);
        assert_eq!(shown(&mut store), [(8, 1, one)]);
        clear(&mut store, 8, 0);
        assert!(shown(&mut store).is_empty());
        store.erase_account(admin(), off).unwrap();
    }

    #[test]
    fn an_erased_account_forgets_what_it_showed() {
        let mut store = Store::open_in_memory().unwrap();
        let one = sign_up(&mut store, "zq_one", Some("ZqOne"), false);
        store.visibility().choose(one, OPEN).unwrap();
        store.erase_account(admin(), one).unwrap();
        assert_eq!(store.visibility().shows(one).unwrap(), Shows::default());
    }
}
