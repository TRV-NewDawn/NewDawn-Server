//! What accounts have in common: addresses they logged in from, invites, and trades in which one side gave nothing.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::params;
use time::OffsetDateTime;

use crate::Store;
use crate::error::Result;
use crate::ids::AccountId;
use crate::ts::Ts;

/// An address that more accounts than this used says nothing: a school's or a phone network's.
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
}

/// A link of two accounts.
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
        add(
            "SELECT a.account_id, b.account_id, count(*)
             FROM (SELECT address FROM login_addresses GROUP BY address HAVING count(*) BETWEEN 2 AND ?1) shared
             JOIN login_addresses a ON a.address = shared.address
             JOIN login_addresses b ON b.address = shared.address AND b.account_id > a.account_id
             GROUP BY 1, 2",
            LinkKind::Address,
            params![ADDRESS_ACCOUNTS_MAX],
        )?;
        add(
            "SELECT inviter_id, account_id, 1 FROM referrals",
            LinkKind::Invite,
            &[],
        )?;
        add(
            "WITH given (giver, taker) AS (
                 SELECT account_a, account_b FROM trade_log
                     WHERE at >= ?1 AND json_array_length(gave_b) = 0 AND json_array_length(gave_a) > 0
                 UNION ALL
                 SELECT account_b, account_a FROM trade_log
                     WHERE at >= ?1 AND json_array_length(gave_a) = 0 AND json_array_length(gave_b) > 0)
             SELECT giver, taker, count(*) FROM given g
             WHERE NOT EXISTS (SELECT 1 FROM given back WHERE back.giver = g.taker AND back.taker = g.giver)
             GROUP BY 1, 2 HAVING count(*) >= ?2",
            LinkKind::Gifts,
            params![Ts(since), ONE_SIDED_MIN],
        )?;
        let sql = "SELECT count(*) FROM
             (SELECT 1 FROM login_addresses GROUP BY address HAVING count(*) > ?1)";
        let crowded = self
            .conn
            .query_row(sql, [ADDRESS_ACCOUNTS_MAX], |row| row.get(0))?;
        Ok(Links { links, crowded })
    }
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
