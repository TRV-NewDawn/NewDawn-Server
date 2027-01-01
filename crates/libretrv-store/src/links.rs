//! What players have in common: addresses they logged in from, PCs, invites, and trades in which one side gave nothing.
//! The characters of a player of the Network count as one, by the first of them.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::params;
use time::OffsetDateTime;

use crate::Store;
use crate::error::Result;
use crate::ids::AccountId;
use crate::ts::Ts;

/// The account and the player that it stands for, for a `WITH`.
pub(crate) const WHO: &str = "who (account, player) AS (
    SELECT a.id, coalesce(n.first, a.id) FROM accounts a LEFT JOIN
        (SELECT account_id, first_value(account_id) OVER (
            PARTITION BY player ORDER BY connected_at, account_id) AS first FROM network_players) n
        ON n.account_id = a.id)";

/// An address or a PC that more players than this used says nothing: a school's or a phone network's.
pub const ADDRESS_ACCOUNTS_MAX: u32 = 8;
/// How many trades one way, and none the other way in return, make a link.
pub const ONE_SIDED_MIN: u32 = 3;
/// How many steps from one account a map around it goes.
const STEPS: usize = 2;

/// What links two accounts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LinkKind {
    /// They logged in from the same address; the count says from how many.
    Address,
    /// The first invited the second.
    Invite,
    /// The first gave the second something for nothing; the count says how often.
    Gifts,
    /// They played on the same PC; the count says on how many.
    Pc,
}

/// A link of two players.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Link {
    pub from: AccountId,
    pub to: AccountId,
    pub kind: LinkKind,
    pub count: u32,
}

/// All links there are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Links {
    pub links: Vec<Link>,
    /// How many addresses were passed over ([`ADDRESS_ACCOUNTS_MAX`]).
    pub crowded: u32,
}

/// The accounts a map shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub accounts: Vec<AccountId>,
    pub links: Vec<Link>,
    /// How many linked accounts found no room.
    pub left_out: usize,
}

fn pair(link: &Link) -> (AccountId, AccountId) {
    (link.from.min(link.to), link.from.max(link.to))
}

impl Links {
    /// The links worth showing, of at most `most` accounts: around `account`, or the strongest of all. A pair that is
    /// linked in more ways counts as stronger, then one that is linked more often.
    pub fn select(self, account: Option<AccountId>, most: usize) -> Selection {
        let mut pairs = BTreeMap::<_, (BTreeSet<LinkKind>, u32)>::new();
        for link in &self.links {
            let (kinds, count) = pairs.entry(pair(link)).or_default();
            kinds.insert(link.kind);
            *count = count.saturating_add(link.count);
        }
        let mut pairs: Vec<_> = pairs.into_iter().collect();
        pairs.sort_by_key(|(pair, (kinds, count))| {
            (std::cmp::Reverse((kinds.len(), *count)), *pair)
        });
        let mut chosen = BTreeSet::from_iter(account);
        let mut wanted = chosen.clone();
        if account.is_some() {
            for _ in 0..STEPS {
                let (here, reached) = (chosen.clone(), wanted.clone());
                for ((a, b), _) in &pairs {
                    for (near, far) in [(a, b), (b, a)] {
                        if reached.contains(near) {
                            wanted.insert(*far);
                        }
                        if here.contains(near) && chosen.len() < most {
                            chosen.insert(*far);
                        }
                    }
                }
            }
        } else {
            for ((a, b), _) in &pairs {
                wanted.extend([*a, *b]);
                let more = usize::from(!chosen.contains(a)) + usize::from(!chosen.contains(b));
                if chosen.len() + more <= most {
                    chosen.extend([*a, *b]);
                }
            }
        }
        let mut links = self.links;
        links.retain(|link| chosen.contains(&link.from) && chosen.contains(&link.to));
        links.sort_unstable();
        Selection {
            links,
            left_out: wanted.difference(&chosen).count(),
            accounts: chosen.into_iter().collect(),
        }
    }
}

impl Store {
    /// The links of all accounts; of the trades, those since `since`.
    pub fn links(&self, since: OffsetDateTime) -> Result<Links> {
        let mut links = Vec::new();
        let mut add = |sql: &str, kind, values: &[&dyn rusqlite::ToSql]| -> Result<()> {
            let mut read = self.conn.prepare_cached(sql)?;
            let rows = read.query_map(values, |row| {
                Ok(Link {
                    from: row.get(0)?,
                    to: row.get(1)?,
                    count: row.get(2)?,
                    kind,
                })
            })?;
            for row in rows {
                links.push(row?);
            }
            Ok(())
        };
        for (kind, table, place) in [
            (LinkKind::Address, "login_addresses", "address"),
            (LinkKind::Pc, "login_pcs", "pc"),
        ] {
            let sql = format!(
                "WITH {WHO}, {},
                 shared AS (SELECT place FROM used GROUP BY place HAVING count(*) BETWEEN 2 AND ?1)
                 SELECT a.player, b.player, count(*) FROM shared
                 JOIN used a ON a.place = shared.place
                 JOIN used b ON b.place = shared.place AND b.player > a.player
                 GROUP BY 1, 2",
                used(table, place)
            );
            add(&sql, kind, params![ADDRESS_ACCOUNTS_MAX])?;
        }
        add(
            &format!(
                "WITH {WHO} SELECT a.player, b.player, count(*) FROM referrals
                 JOIN who a ON a.account = inviter_id JOIN who b ON b.account = account_id
                 WHERE a.player <> b.player GROUP BY 1, 2"
            ),
            LinkKind::Invite,
            &[],
        )?;
        add(
            &format!(
                "WITH {WHO}, given (giver, taker) AS (
                     SELECT a.player, b.player FROM (
                         SELECT account_a AS gave, account_b AS got FROM trade_log
                             WHERE at >= ?1 AND json_array_length(gave_b) = 0 AND json_array_length(gave_a) > 0
                         UNION ALL
                         SELECT account_b, account_a FROM trade_log
                             WHERE at >= ?1 AND json_array_length(gave_a) = 0 AND json_array_length(gave_b) > 0)
                     JOIN who a ON a.account = gave JOIN who b ON b.account = got
                     WHERE a.player <> b.player)
                 SELECT giver, taker, count(*) FROM given g
                 WHERE NOT EXISTS (SELECT 1 FROM given back WHERE back.giver = g.taker AND back.taker = g.giver)
                 GROUP BY 1, 2 HAVING count(*) >= ?2"
            ),
            LinkKind::Gifts,
            params![Ts(since), ONE_SIDED_MIN],
        )?;
        let sql = format!(
            "WITH {WHO}, {} SELECT count(*) FROM
             (SELECT 1 FROM used GROUP BY place HAVING count(*) > ?1)",
            used("login_addresses", "address")
        );
        let crowded = self
            .conn
            .query_row(&sql, [ADDRESS_ACCOUNTS_MAX], |row| row.get(0))?;
        Ok(Links { links, crowded })
    }

    /// The players, by their first accounts, who played on a PC that another player did too.
    pub fn sharing_a_pc(&self) -> Result<BTreeSet<AccountId>> {
        let sql = format!(
            "WITH {WHO}, {} SELECT DISTINCT player FROM used WHERE place IN
             (SELECT place FROM used GROUP BY place HAVING count(*) BETWEEN 2 AND ?1)",
            used("login_pcs", "pc")
        );
        let mut read = self.conn.prepare(&sql)?;
        let players = read.query_map([ADDRESS_ACCOUNTS_MAX], |row| row.get(0))?;
        Ok(players.collect::<rusqlite::Result<_>>()?)
    }
}

/// Each `place` of `table` with every player who used it once, for a `WITH`.
fn used(table: &str, place: &str) -> String {
    format!(
        "used (player, place) AS (SELECT DISTINCT who.player, {place} FROM {table}
         JOIN who ON who.account = account_id)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::Actor;
    use crate::ts;

    fn link(from: i64, to: i64, kind: LinkKind, count: u32) -> Link {
        Link {
            from: AccountId(from),
            to: AccountId(to),
            kind,
            count,
        }
    }

    #[test]
    fn it_finds_shared_addresses_invites_and_one_sided_trades() {
        let mut store = Store::open_in_memory().unwrap();
        let ids: Vec<_> = (0..12)
            .map(|n| {
                let name = format!("8{n:02}");
                let made = store.accounts().allow(Actor::server(), &name, None);
                made.unwrap().id.0
            })
            .collect();
        let now = ts::now();
        let at = |account: i64, address: &str| {
            let sql = "INSERT INTO login_addresses (account_id, address, first_seen, last_seen) VALUES (?1, ?2, ?3, ?3)";
            let values = params![account, address, Ts(now)];
            store.conn.execute(sql, values).unwrap();
        };
        at(ids[0], "192.0.2.1");
        at(ids[1], "192.0.2.1");
        at(ids[0], "192.0.2.2");
        at(ids[1], "192.0.2.2");
        for id in &ids[..9] {
            at(*id, "198.51.100.7");
        }
        let sql =
            "INSERT INTO referrals (account_id, inviter_id, signed_up_at) VALUES (?1, ?2, ?3)";
        let values = params![ids[2], ids[0], Ts(now)];
        store.conn.execute(sql, values).unwrap();
        let trade = |a: i64, b: i64, gave_a: &str, gave_b: &str, at: OffsetDateTime| {
            let sql = "INSERT INTO trade_log (at, account_a, account_b, gave_a, gave_b) VALUES (?1, ?2, ?3, ?4, ?5)";
            let values = params![Ts(at), a, b, gave_a, gave_b];
            store.conn.execute(sql, values).unwrap();
        };
        let some = r#"[{"prefab":"zq","count":1}]"#;
        let old = now - time::Duration::days(10);
        trade(ids[3], ids[4], some, "[]", now);
        trade(ids[4], ids[3], "[]", some, now);
        trade(ids[3], ids[4], some, "[]", now);
        // Friends give back; a fair trade and an old one count for nothing.
        for _ in 0..3 {
            trade(ids[5], ids[6], some, "[]", now);
            trade(ids[7], ids[8], some, some, now);
            trade(ids[9], ids[10], some, "[]", old);
        }
        trade(ids[6], ids[5], some, "[]", now);
        let found = store.links(now - time::Duration::days(5)).unwrap();
        assert_eq!(
            found.links,
            [
                link(ids[0], ids[1], LinkKind::Address, 2),
                link(ids[0], ids[2], LinkKind::Invite, 1),
                link(ids[3], ids[4], LinkKind::Gifts, 3),
            ]
        );
        assert_eq!(found.crowded, 1);
    }

    #[test]
    fn the_characters_of_a_player_count_as_one() {
        let mut store = Store::open_in_memory().unwrap();
        let now = ts::now();
        let ids: Vec<_> = (0..14)
            .map(|n| {
                let name = format!("8{n:02}");
                let made = store.accounts().allow(Actor::server(), &name, None);
                made.unwrap().id
            })
            .collect();
        for (n, id) in ids[..12].iter().enumerate() {
            let player = if n < 6 { "anna" } else { "bert" };
            store.auth().connect_network(*id, player, 6, now).unwrap();
        }
        let (same, other) = ("a".repeat(64), "b".repeat(64));
        for id in &ids[..12] {
            let mut kept = store.moderation();
            kept.logged_in_from(*id, "192.0.2.1", now).unwrap();
            kept.logged_in_on(*id, &same, now).unwrap();
        }
        let mut kept = store.moderation();
        kept.logged_in_from(ids[12], "192.0.2.1", now).unwrap();
        kept.logged_in_on(ids[13], &other, now).unwrap();
        let (anna, bert, carl) = (ids[0], ids[6], ids[12]);
        let found = store.links(now).unwrap();
        let mut links = found.links.clone();
        links.sort_unstable();
        let one = |from: AccountId, to: AccountId, kind| link(from.0, to.0, kind, 1);
        assert_eq!(
            links,
            [
                one(anna, bert, LinkKind::Address),
                one(anna, bert, LinkKind::Pc),
                one(anna, carl, LinkKind::Address),
                one(bert, carl, LinkKind::Address),
            ]
        );
        assert_eq!(found.crowded, 0);
        assert_eq!(store.sharing_a_pc().unwrap(), BTreeSet::from([anna, bert]));

        let alts = store.moderation().alts(ids[3]).unwrap();
        let alts: Vec<_> = (alts.iter())
            .map(|alt| (alt.account, alt.shared, alt.pcs))
            .collect();
        assert_eq!(alts, [(bert, 1, 1), (carl, 1, 0)], "none of her own");
        let later = now + time::Duration::DAY;
        assert_eq!(store.moderation().forget_addresses(later).unwrap(), 26);
        assert!(store.sharing_a_pc().unwrap().is_empty());
    }

    #[test]
    fn a_map_has_a_limit() {
        let mut links = vec![
            link(1, 2, LinkKind::Address, 1),
            link(2, 3, LinkKind::Invite, 1),
            link(3, 4, LinkKind::Gifts, 9),
            link(4, 5, LinkKind::Gifts, 3),
            link(8, 9, LinkKind::Invite, 1),
            link(8, 9, LinkKind::Address, 1),
        ];
        let ids = |selection: &Selection| -> Vec<_> {
            selection.accounts.iter().map(|id| id.0).collect()
        };
        let all = Links {
            links: links.clone(),
            crowded: 0,
        };
        let four = all.clone().select(None, 4);
        assert_eq!((ids(&four), four.left_out), (vec![3, 4, 8, 9], 3));
        assert_eq!(four.links.len(), 3);
        let around = all.clone().select(Some(AccountId(2)), 60);
        assert_eq!((ids(&around), around.left_out), (vec![1, 2, 3, 4], 0));
        let few = all.clone().select(Some(AccountId(2)), 2);
        assert_eq!((few.accounts.len(), few.left_out), (2, 2));
        let alone = all.select(Some(AccountId(77)), 60);
        assert_eq!((ids(&alone), alone.links.len()), (vec![77], 0));
        links.extend((100..400).map(|n| link(1, n, LinkKind::Address, 1)));
        let many = Links { links, crowded: 0 }.select(None, 60);
        assert_eq!(many.accounts.len(), 60);
        assert_eq!(many.accounts.len() + many.left_out, 307);
    }
}
