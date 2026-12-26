//! Codes redeemed on the account page, the players' invite links, and the rewards for the friends who came by one
//! and played.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use libretrv_admin::Feature;
use libretrv_content::tables::player_metric;
use libretrv_store::invites::Rewarded;
use libretrv_store::{AccountId, SanctionKind, StoreError};
use time::OffsetDateTime;
use tokio::time::Instant;
use tracing::{debug, info, warn};

use super::account::{Done, Visitor};
use super::form::Form;
use super::page::{FormName, Refusal};
use super::session::new_token;
use super::{Web, refusal};
use crate::admin::{Backend, JobError, gift_of};
use crate::identity::codes::redeem_digest;
use crate::server::Shared;
use crate::texts::t;
use crate::world::host::RedeemRefusal;

/// Codes that one account and one address may try in an hour.
pub(super) const TRIES_PER_HOUR: usize = 20;

/// How often the friends who played enough are looked for.
const LOOK: Duration = Duration::from_secs(600);

fn redeem_refused(refusal: RedeemRefusal) -> &'static str {
    match refusal {
        RedeemRefusal::TooSoon => t!("redeem.too_soon"),
        RedeemRefusal::Unknown => t!("redeem.unknown"),
        RedeemRefusal::Redeemed => t!("redeem.redeemed"),
        RedeemRefusal::NotServed => t!("redeem.not_served"),
        RedeemRefusal::NotNow => t!("redeem.not_now"),
    }
}

/// `POST /redeem`: what `/redeem` does in the game, for a player who need not be in it.
pub(super) async fn redeem(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    visitor: &Visitor,
    form: &Form,
) -> Result<Done, Refusal> {
    let refuse = |status, field, why| Err(refusal(status, FormName::Redeem, field, why));
    let account = visitor.login.account;
    let now = Instant::now();
    let max = web.redeems.max();
    if !web.redeems.take(account, max, now).passed || !web.redeemers.take(client, max, now).passed {
        return refuse(429, None, t!("redeem.too_many"));
    }
    if !visitor.login.approved {
        return refuse(403, None, t!("account.waits"));
    }
    let code = redeem_digest(form.text("code"));
    let backend = Backend::new(Arc::clone(shared));
    let at = std::time::Instant::now();
    let redeemed = backend
        .for_account(account, move |store, host| {
            let now = OffsetDateTime::now_utc();
            let bans = store
                .moderation()
                .in_force(account, SanctionKind::Ban, now)?;
            if !bans.is_empty() {
                return Ok(None);
            }
            Ok(Some(host.redeem_on_site(store, account, code, at)))
        })
        .await;
    match redeemed {
        Ok(Some(Ok(()))) => {
            info!(%account, "account page: a code redeemed");
            Ok(Done::Said("redeemed"))
        }
        Ok(Some(Err(why))) => {
            info!(%account, peer = %client, ?why, "account page: a code refused");
            refuse(400, Some("code"), redeem_refused(why))
        }
        Ok(None) => refuse(403, None, t!("redeem.banned")),
        Err(error) => {
            debug!(%account, %error, "account page: a code was not redeemed");
            refuse(503, None, t!("redeem.not_now"))
        }
    }
}

/// `POST /invite-link`: a link for the player, in place of the one before.
pub(super) async fn new_link(shared: &Shared, visitor: &Visitor) -> Result<Done, Refusal> {
    let account = visitor.login.account;
    if visitor.login.is_provisional() || !visitor.login.approved {
        let why = t!("account.waits");
        return Err(Refusal::of_page(403, why));
    }
    let Ok(token) = new_token() else {
        return Ok(Done::Failed);
    };
    // 64 bits name a player; they open nothing.
    let token = token[..16].to_owned();
    let set = shared
        .store
        .call(move |store| {
            let now = OffsetDateTime::now_utc();
            store.auth().set_invite_link(account, &token, now)
        })
        .await;
    Ok(match set {
        Ok(Ok(())) => Done::Said("invite-link"),
        _ => Done::Failed,
    })
}

/// The token `typed` when it is a player's link and links are on.
pub(super) async fn known(shared: &Shared, typed: &str) -> Option<String> {
    inviter(shared, typed).await.map(|_| typed.to_owned())
}

/// Whose link has the token `typed`, while links are on.
pub(super) async fn inviter(shared: &Shared, typed: &str) -> Option<AccountId> {
    let fits = typed.len() == 16 && typed.bytes().all(|b| b.is_ascii_hexdigit());
    if !fits || !shared.feature_on(Feature::InviteLinks) {
        return None;
    }
    let token = typed.to_owned();
    let read = shared
        .store
        .call(move |store| store.auth().inviter_with(&token))
        .await;
    read.ok()?.ok()?
}

/// Gives the rewards until trvd stops.
pub(crate) fn serve(shared: &Arc<Shared>) {
    let task = Arc::clone(shared);
    shared.tracker.spawn(async move {
        let mut looks = tokio::time::interval(LOOK);
        loop {
            tokio::select! {
                () = task.shutdown.cancelled() => return,
                _ = looks.tick() => reward(&task).await,
            }
        }
    });
}

/// Gives each player whose friend played enough its reward.
async fn reward(shared: &Arc<Shared>) {
    let Some(reward) = shared.web_sign_ups.setup().invite_reward else {
        return;
    };
    let Some(played) = player_metric("SecondsLoggedIn") else {
        return warn!("the game's counters have no play time; no invite is rewarded");
    };
    if !shared.feature_on(Feature::InviteLinks) {
        return;
    }
    let gift = match gift_of(
        reward.template.clone(),
        &reward.items,
        reward.text.as_deref(),
    ) {
        Ok(gift) => gift,
        Err(error) => return warn!(%error, "the reward for invites cannot be given"),
    };
    let (least, mastery, most) = (
        i64::from(reward.minutes) * 60,
        i64::from(reward.mastery),
        reward.most,
    );
    let due = shared
        .store
        .call(move |store| {
            let mut due = store.auth().invites_due(played, least)?;
            due.retain(|(friend, _)| {
                i64::from(crate::friends::mastery_in(store, *friend)) >= mastery
            });
            Ok::<_, StoreError>(due)
        })
        .await;
    let due = match due {
        Ok(Ok(due)) => due,
        Ok(Err(error)) => return warn!(%error, "the friends who played were not read"),
        Err(_) => return,
    };
    let backend = Backend::new(Arc::clone(shared));
    for (friend, inviter) in due {
        let gift = gift.clone();
        let given = backend
            .for_account(inviter, move |store, host| {
                host.reward_invite(store, (friend, inviter), &gift, most)
                    .map_err(JobError::from)
            })
            .await;
        match given {
            Ok(Rewarded::Paid(_)) => info!(%inviter, %friend, "an invite rewarded"),
            Ok(Rewarded::Shared) => {
                info!(%inviter, %friend, "an invited friend shares an address; no reward");
            }
            Ok(Rewarded::Waits) => debug!(%inviter, %friend, "an invite's reward waits"),
            Err(error) => warn!(%inviter, %friend, %error, "an invite was not rewarded"),
        }
    }
}
