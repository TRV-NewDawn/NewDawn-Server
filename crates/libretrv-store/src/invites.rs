//! The players' own invite links (`invite_links`) and the reward for a friend who came by one and played
//! (`referrals.link_state`): one a friend, none for accounts that share an address.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv6Addr};

use rusqlite::{Connection, OptionalExtension, params};
use time::OffsetDateTime;

use crate::auth::{Auth, login_of};
use crate::claims::{self, ClaimRow};
use crate::error::Result;
use crate::moderation::{SanctionKind, in_force_of};
use crate::ts::Ts;
use crate::{AccountId, Actor, accounts, audit};

/// What a player's link brought.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InviteLink {
    /// What the link names its player by; `None` until it has one.
    pub token: Option<String>,
    /// The friends who have not played enough yet.
    pub open: u32,
    /// The friends it was rewarded for.
    pub paid: u32,
    /// The friends who share an address.
    pub shared: u32,
    /// The rewards there ever were.
    pub rewards: u32,
}

/// What came of the reward for a friend ([`Auth::reward_invite`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rewarded {
    /// The inviter has it as the claim of this `seq`.
    Paid(i64),
    /// The friend shares an address with the inviter or another of its friends: there is none.
    Shared,
    /// Not now: an account is kept out, has no address known, or the inviter had the most.
    Waits,
}

/// The line that `address` belongs to: an IPv6 /64 is one.
fn line_of(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(ip) => IpAddr::V6(Ipv6Addr::from_bits(ip.to_bits() >> 64 << 64)),
        v4 => v4,
    }
}

fn lines_of(conn: &Connection, account: AccountId) -> Result<HashSet<IpAddr>> {
    let mut read =
        conn.prepare_cached("SELECT address FROM login_addresses WHERE account_id = ?1")?;
    let texts = read.query_map([account], |row| row.get::<_, String>(0))?;
    let texts = texts.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(texts
        .iter()
        .filter_map(|text| text.parse().ok())
        .map(line_of)
        .collect())
}

/// Whether `account`, which `own` lines belong to, shares one with `inviter` or another friend of its link.
fn shares(
    conn: &Connection,
    (account, inviter): (AccountId, AccountId),
    own: &HashSet<IpAddr>,
) -> Result<bool> {
    let mut read = conn.prepare_cached(
        "SELECT account_id FROM referrals
         WHERE inviter_id = ?1 AND link_state IS NOT NULL AND account_id <> ?2",
    )?;
    let friends = read.query_map(params![inviter, account], |row| row.get(0))?;
    let friends = friends.collect::<rusqlite::Result<Vec<AccountId>>>()?;
    for other in friends.into_iter().chain([inviter]) {
        if !lines_of(conn, other)?.is_disjoint(own) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn set_shared(conn: &Connection, account: AccountId) -> Result<()> {
    conn.execute(
        "UPDATE referrals SET link_state = 'shared' WHERE account_id = ?1",
        [account],
    )?;
    Ok(())
}

/// Records `account`, signed up from `addresses`, as a friend of `inviter`'s link; the audit note's words for it.
pub(crate) fn refer_by_link(
    conn: &Connection,
    account: AccountId,
    inviter: AccountId,
    addresses: &[IpAddr],
    now: OffsetDateTime,
) -> Result<String> {
    if login_of(conn, inviter)?.is_none_or(|login| login.is_provisional()) {
        return Ok(String::new());
    }
    let own = addresses.iter().copied().map(line_of).collect();
    let state = match shares(conn, (account, inviter), &own)? {
        true => "shared",
        false => "open",
    };
    conn.execute(
        "INSERT INTO referrals (account_id, inviter_id, signed_up_at, link_state) VALUES (?1, ?2, ?3, ?4)",
        params![account, inviter, Ts(now), state],
    )?;
    Ok(format!(", invited by the link of account {inviter}"))
}

/// Whether `account` may count toward its inviter's badge: one that a link brought only from an address of its own.
pub(crate) fn may_count(conn: &Connection, account: AccountId) -> Result<bool> {
    let found = conn
        .query_row(
            "SELECT inviter_id, link_state FROM referrals WHERE account_id = ?1",
            [account],
            |row| {
                Ok((
                    row.get::<_, AccountId>(0)?,
                    row.get::<_, Option<String>>(1)?,
                ))
            },
        )
        .optional()?;
    Ok(match found {
        Some((inviter, Some(state))) => {
            let own = lines_of(conn, account)?;
            state != "shared" && !own.is_empty() && !shares(conn, (account, inviter), &own)?
        }
        _ => true,
    })
}

impl Auth<'_> {
    /// Has the sign-up that follows, made from `addresses`, come by the invite link of `inviter`.
    #[must_use]
    pub fn invited_by(mut self, inviter: AccountId, addresses: Vec<IpAddr>) -> Self {
        self.invited = Some((inviter, addresses));
        self
    }

    /// `account`'s link and what it brought.
    pub fn invite_link(&self, account: AccountId) -> Result<InviteLink> {
        let conn = &self.store.conn;
        let link = conn
            .query_row(
                "SELECT token, paid FROM invite_links WHERE account_id = ?1",
                [account],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let count = "SELECT count(*) FILTER (WHERE link_state = 'open'),
                            count(*) FILTER (WHERE link_state = 'paid'),
                            count(*) FILTER (WHERE link_state = 'shared')
                     FROM referrals WHERE inviter_id = ?1";
        let (open, paid, shared) = conn.query_row(count, [account], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        let (token, rewards) = link.unzip();
        Ok(InviteLink {
            token,
            open,
            paid,
            shared,
            rewards: rewards.unwrap_or_default(),
        })
    }

    /// Gives `account` the link `token`, in place of the one before, which stops working. Audited as `invite.link`.
    pub fn set_invite_link(
        &mut self,
        account: AccountId,
        token: &str,
        now: OffsetDateTime,
    ) -> Result<()> {
        let tx = self.store.conn.transaction()?;
        accounts::ensure_exists(&tx, account)?;
        tx.execute(
            "INSERT INTO invite_links (account_id, token, created_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (account_id) DO UPDATE SET token = ?2, created_at = ?3",
            params![account, token, Ts(now)],
        )?;
        let target = account.audit_target();
        audit::note(&tx, Actor::server(), "invite.link", &target, "new")?;
        tx.commit()?;
        Ok(())
    }

    /// Whose link has `token`.
    pub fn inviter_with(&self, token: &str) -> Result<Option<AccountId>> {
        let sql = "SELECT account_id FROM invite_links WHERE token = ?1";
        let conn = &self.store.conn;
        Ok(conn.query_row(sql, [token], |row| row.get(0)).optional()?)
    }

    /// The friends of links still open whose counter `metric` is at least `least`, each with its inviter.
    pub fn invites_due(&self, metric: i64, least: i64) -> Result<Vec<(AccountId, AccountId)>> {
        let mut read = self.store.conn.prepare_cached(
            "SELECT r.account_id, r.inviter_id FROM referrals r
             JOIN player_metrics m ON m.account_id = r.account_id AND m.metric = ?1
             WHERE r.link_state = 'open' AND m.value >= ?2 ORDER BY r.account_id",
        )?;
        let due = read.query_map(params![metric, least], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(due.collect::<rusqlite::Result<_>>()?)
    }

    /// Friends of links by state: open, paid and shared.
    pub fn invites_in_all(&self) -> Result<[u32; 3]> {
        let sql = "SELECT count(*) FILTER (WHERE link_state = 'open'),
                          count(*) FILTER (WHERE link_state = 'paid'),
                          count(*) FILTER (WHERE link_state = 'shared') FROM referrals";
        let conn = &self.store.conn;
        Ok(conn.query_row(sql, [], |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?]))?)
    }

    /// Stores `claim` for the inviter of `friend`, once and as one of `most` at most, in one transaction with the note
    /// that it was. Audited as `invite.reward`, by the inviter's id.
    pub fn reward_invite(
        &mut self,
        friend: AccountId,
        claim: &ClaimRow,
        most: u32,
        now: OffsetDateTime,
    ) -> Result<Rewarded> {
        let tx = self.store.conn.transaction()?;
        let inviter = tx
            .query_row(
                "SELECT inviter_id FROM referrals WHERE account_id = ?1 AND link_state = 'open'",
                [friend],
                |row| row.get::<_, AccountId>(0),
            )
            .optional()?;
        let Some(inviter) = inviter else {
            return Ok(Rewarded::Waits);
        };
        let own = lines_of(&tx, friend)?;
        if own.is_empty() || lines_of(&tx, inviter)?.is_empty() {
            return Ok(Rewarded::Waits);
        }
        if shares(&tx, (friend, inviter), &own)? {
            set_shared(&tx, friend)?;
            tx.commit()?;
            return Ok(Rewarded::Shared);
        }
        for account in [friend, inviter] {
            let login = login_of(&tx, account)?;
            let banned = !in_force_of(&tx, account, SanctionKind::Ban, now)?.is_empty();
            if banned || !login.is_some_and(|login| login.allowed && login.approved) {
                return Ok(Rewarded::Waits);
            }
        }
        let counted = tx.execute(
            "UPDATE invite_links SET paid = paid + 1 WHERE account_id = ?1 AND paid < ?2",
            params![inviter, most],
        )?;
        if counted == 0 {
            return Ok(Rewarded::Waits);
        }
        tx.execute(
            "UPDATE referrals SET link_state = 'paid', rewarded_at = ?2 WHERE account_id = ?1",
            params![friend, Ts(now)],
        )?;
        let seq = claims::insert(&tx, inviter, claim)?;
        let note = format!("for account {friend}");
        let target = inviter.audit_target();
        audit::note(&tx, Actor::server(), "invite.reward", &target, &note)?;
        tx.commit()?;
        Ok(Rewarded::Paid(seq))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use crate::auth::{Admission, SignUp};

    const PLAYED: i64 = 7;

    /// An account that logged in to the game from `address`, invited by `inviter` if by any.
    fn join(store: &mut Store, name: &str, address: &str, inviter: Option<AccountId>) -> AccountId {
        let sign_up = SignUp {
            player_name: Some(name),
            login_name: name,
            password_hash: "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaGhhc2hoYXNoaGFzaA",
            code: None,
            email: None,
            admission: Admission {
                open: true,
                invites: true,
                approval: false,
            },
        };
        let mut auth = store.auth();
        if let Some(inviter) = inviter {
            auth = auth.invited_by(inviter, vec![address.parse().unwrap()]);
        }
        let made = auth.sign_up(Actor::server(), &sign_up).unwrap().account();
        let now = crate::ts::now();
        (store.moderation().logged_in_from(made, address, now)).unwrap();
        made
    }

    fn state(store: &Store, friend: AccountId) -> Option<String> {
        let sql = "SELECT link_state FROM referrals WHERE account_id = ?1";
        let read = store.conn.query_row(sql, [friend], |row| row.get(0));
        read.unwrap()
    }

    #[test]
    fn a_friend_who_played_pays_once_up_to_the_most() {
        let mut store = Store::open_in_memory().unwrap();
        let now = crate::ts::now();
        let ann = join(&mut store, "ZqAnn", "192.0.2.1", None);
        store.auth().set_invite_link(ann, "zq-link", now).unwrap();
        let by = store.auth().inviter_with("zq-link").unwrap();
        assert_eq!(
            (by, store.auth().inviter_with("x").unwrap()),
            (Some(ann), None)
        );
        let bob = join(&mut store, "ZqBob", "192.0.2.2", by);
        let cat = join(&mut store, "ZqCat", "192.0.2.3", by);
        let counters = [(bob, vec![(PLAYED, 100)]), (cat, vec![(PLAYED, 99)])];
        store.metrics().upsert(&counters, &[]).unwrap();
        assert_eq!(store.auth().invites_due(PLAYED, 100).unwrap(), [(bob, ann)]);

        let claim = ClaimRow {
            id: "0".repeat(36),
            shown: true,
            template: Some("zq".to_owned()),
            ..ClaimRow::default()
        };
        let mut pay = |friend| {
            let mut auth = store.auth();
            auth.reward_invite(friend, &claim, 1, now).unwrap()
        };
        assert_eq!(pay(bob), Rewarded::Paid(1));
        assert_eq!(pay(bob), Rewarded::Waits, "once");
        assert_eq!(pay(cat), Rewarded::Waits, "the most");
        assert_eq!(store.claims().list(ann).unwrap().len(), 1);
        let link = store.auth().invite_link(ann).unwrap();
        assert_eq!(
            (link.open, link.paid, link.shared, link.rewards),
            (1, 1, 0, 1)
        );
        // A new link keeps the count.
        store.auth().set_invite_link(ann, "zq-next", now).unwrap();
        assert_eq!(store.auth().inviter_with("zq-link").unwrap(), None);
        assert_eq!(store.auth().invite_link(ann).unwrap().rewards, 1);
    }

    #[test]
    fn accounts_that_share_an_address_pay_nothing() {
        let mut store = Store::open_in_memory().unwrap();
        let now = crate::ts::now();
        let ann = join(&mut store, "ZqAnn", "2001:db8:1:1::1", None);
        store.auth().set_invite_link(ann, "zq-link", now).unwrap();
        let home = join(&mut store, "ZqHome", "2001:db8:1:1::99", Some(ann));
        assert_eq!(state(&store, home).as_deref(), Some("shared"));

        // One that signs up elsewhere and plays from the inviter's address.
        let sly = join(&mut store, "ZqSly", "192.0.2.5", Some(ann));
        assert_eq!(state(&store, sly).as_deref(), Some("open"));
        assert!(may_count(&store.conn, sly).unwrap());
        (store
            .moderation()
            .logged_in_from(sly, "2001:db8:1:1::7", now))
        .unwrap();
        assert!(!may_count(&store.conn, sly).unwrap());
        assert_eq!(store.auth().count_referral(sly, now).unwrap(), None);
        let claim = ClaimRow::default();
        let pay = |store: &mut Store, friend| {
            let mut auth = store.auth();
            auth.reward_invite(friend, &claim, 9, now).unwrap()
        };
        assert_eq!(pay(&mut store, sly), Rewarded::Shared);
        assert_eq!(state(&store, sly).as_deref(), Some("shared"));

        // Two friends behind one address, and one whose address is not known any more.
        let one = join(&mut store, "ZqOne", "192.0.2.6", Some(ann));
        let two = join(&mut store, "ZqTwo", "192.0.2.6", Some(ann));
        assert_eq!(state(&store, two).as_deref(), Some("shared"));
        assert_eq!(pay(&mut store, one), Rewarded::Shared);
        let far = join(&mut store, "ZqFar", "192.0.2.7", Some(ann));
        store
            .moderation()
            .forget_addresses(now + time::Duration::DAY)
            .unwrap();
        assert_eq!(pay(&mut store, far), Rewarded::Waits);
        assert!(!may_count(&store.conn, far).unwrap());
        assert!(store.claims().list(ann).unwrap().is_empty());
    }
}
