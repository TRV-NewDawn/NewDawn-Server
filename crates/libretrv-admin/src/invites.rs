//! What a player gets for a friend who came by its invite link: `invite.reward` and `invite.reward_set`.

use serde::{Deserialize, Serialize};

use crate::operations::{GrantAllParams, Stack};
use crate::types::InvalidValue;

/// The least and the most minutes a friend plays before the reward.
pub const INVITE_MINUTES: std::ops::RangeInclusive<u32> = 10..=60_000;

/// The highest mastery rank a friend may have to reach.
pub const INVITE_MASTERY_MAX: u32 = 1000;

/// The most rewards one player may get.
pub const INVITE_REWARDS_MAX: u32 = 1000;

/// What a player gets for each friend, and what the friend does first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InviteReward {
    /// The claim template's key, when no items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// The claim's stacks, when no template.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<Stack>,
    /// The `$AdHocClaim_` text's end of an item claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The minutes a friend is in the game before.
    pub minutes: u32,
    /// The mastery rank a friend reaches before; none when 0.
    #[serde(default)]
    pub mastery: u32,
    /// The most rewards one player gets.
    pub most: u32,
}

/// Parameters of `invite.reward_set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InviteRewardSetParams {
    /// The reward from now on; nothing is given without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reward: Option<InviteReward>,
}

/// Result of `invite.reward` and `invite.reward_set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteRewardStatus {
    /// The reward, if one is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reward: Option<InviteReward>,
    /// The friends who have not played enough yet.
    pub open: u32,
    /// The friends a reward was given for.
    pub paid: u32,
    /// The friends who share an address with their inviter or with another friend, and bring nothing.
    pub shared: u32,
}

impl InviteRewardSetParams {
    pub(crate) fn check(&self) -> Result<(), InvalidValue> {
        let Some(reward) = &self.reward else {
            return Ok(());
        };
        match (&reward.template, reward.items.is_empty()) {
            (Some(_), false) | (None, true) => {
                return Err(InvalidValue::new("a reward is a template or items"));
            }
            (Some(_), true) if reward.text.is_some() => {
                return Err(InvalidValue::new("a template's claim keeps its own text"));
            }
            (None, false) => GrantAllParams {
                items: reward.items.clone(),
                text: None,
                days: None,
            }
            .check()?,
            (Some(_), true) => {}
        }
        if !INVITE_MINUTES.contains(&reward.minutes) {
            return Err(InvalidValue::new(format!(
                "minutes must be {} to {}",
                INVITE_MINUTES.start(),
                INVITE_MINUTES.end()
            )));
        }
        if reward.mastery > INVITE_MASTERY_MAX {
            return Err(InvalidValue::new(format!(
                "mastery must be at most {INVITE_MASTERY_MAX}"
            )));
        }
        if !(1..=INVITE_REWARDS_MAX).contains(&reward.most) {
            return Err(InvalidValue::new(format!(
                "most must be 1 to {INVITE_REWARDS_MAX}"
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reward_is_one_gift_after_real_play() {
        let of = |change: fn(&mut InviteReward)| {
            let mut reward = InviteReward {
                template: Some("tome_flux".to_owned()),
                items: Vec::new(),
                text: None,
                minutes: 120,
                mastery: 0,
                most: 10,
            };
            change(&mut reward);
            InviteRewardSetParams {
                reward: Some(reward),
            }
            .check()
            .is_ok()
        };
        assert!(of(|_| {}));
        assert!(InviteRewardSetParams { reward: None }.check().is_ok());
        assert!(!of(|reward| reward.template = None));
        assert!(!of(|reward| reward.text = Some("Enjoy".to_owned())));
        assert!(!of(|reward| reward.minutes = 0));
        assert!(!of(|reward| reward.most = 0));
        assert!(!of(|reward| reward.mastery = INVITE_MASTERY_MAX + 1));
    }
}
