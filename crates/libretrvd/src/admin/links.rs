//! `watch.links`: the map of what players have in common.

use libretrv_admin::links::{
    AccountLink, LINKED_ACCOUNTS_MAX, LinkKind, LinkMap, LinkedAccount, WatchLinksParams,
};
use libretrv_admin::{AdminError, to_result};
use libretrv_store::links::{self, ADDRESS_ACCOUNTS_MAX, ONE_SIDED_MIN};
use serde_json::Value;
use time::OffsetDateTime;

use super::moderation::label_of;
use super::{Backend, existing, resolve_account};

/// The days of trades that are looked at.
const GIFT_DAYS: u32 = 90;

impl Backend {
    pub(super) async fn watch_links(&self, params: WatchLinksParams) -> Result<Value, AdminError> {
        let map = self
            .store(move |store| {
                let now = OffsetDateTime::now_utc();
                let around = match &params.account {
                    Some(account) => {
                        let account = resolve_account(store, account)?;
                        existing(store, account)?;
                        let first = store.auth().first_characters()?.remove(&account);
                        Some(first.unwrap_or(account))
                    }
                    None => None,
                };
                let since = now - time::Duration::days(i64::from(GIFT_DAYS));
                let found = store.links(since)?;
                let crowded = found.crowded;
                let shown = found.select(around, LINKED_ACCOUNTS_MAX);
                let mut accounts = Vec::with_capacity(shown.accounts.len());
                for account in shown.accounts {
                    accounts.push(LinkedAccount {
                        account: label_of(store, account)?,
                        banned: store.auth().is_banned(account, now)?,
                    });
                }
                let link = |link: links::Link| AccountLink {
                    from: link.from.0.unsigned_abs(),
                    to: link.to.0.unsigned_abs(),
                    kind: match link.kind {
                        links::LinkKind::Address => LinkKind::Address,
                        links::LinkKind::Invite => LinkKind::Invite,
                        links::LinkKind::Gifts => LinkKind::Gifts,
                        links::LinkKind::Pc => LinkKind::Pc,
                    },
                    count: link.count,
                };
                Ok(LinkMap {
                    accounts,
                    links: shown.links.into_iter().map(link).collect(),
                    left_out: u32::try_from(shown.left_out).unwrap_or(u32::MAX),
                    crowded,
                    address_accounts_max: ADDRESS_ACCOUNTS_MAX,
                    gifts_min: ONE_SIDED_MIN,
                    gift_days: GIFT_DAYS,
                })
            })
            .await?;
        to_result(&map)
    }
}
