//! Which features are on ([`Feature`]): as an admin switched each, else as trvd.yaml's `features` says or as it
//! starts.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use libretrv_admin::{Feature, Need};
use libretrv_codec::RawMessage;
use tracing::{debug, warn};

use crate::chat_links::{ChatLinks, Rules};
use crate::server::Shared;
use crate::store_actor::WorldHandle;
use crate::world::host::name_styles::NamedStyles;

/// How often [`serve_world`] looks.
const LOOK: Duration = Duration::from_secs(2);

/// The switches an admin set, as [`libretrv_store::SiteSetting::Features`] keeps them: `name=1` or `name=0`, with
/// spaces between.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Switches(Vec<(Feature, bool)>);

impl Switches {
    /// Reads what was kept; a name this trvd does not know is left out.
    pub(crate) fn read(kept: &str) -> Self {
        let one = |entry: &str| {
            let (name, on) = entry.split_once('=')?;
            Some((name.parse().ok()?, on == "1"))
        };
        Self(kept.split(' ').filter_map(one).collect())
    }

    pub(crate) fn kept(&self) -> String {
        let one = |(feature, on): &(Feature, bool)| format!("{feature}={}", u8::from(*on));
        self.0.iter().map(one).collect::<Vec<_>>().join(" ")
    }

    pub(crate) fn set(&mut self, feature: Feature, on: bool) {
        self.0.retain(|(other, _)| *other != feature);
        self.0.push((feature, on));
    }

    fn get(&self, feature: Feature) -> Option<bool> {
        let mut all = self.0.iter();
        all.find_map(|(other, on)| (*other == feature).then_some(*on))
    }
}

impl Shared {
    /// Whether `feature` is switched on, though it may lack what it needs.
    pub(crate) fn feature_switched(&self, feature: Feature) -> bool {
        let set = self.web_sign_ups.setup().features.get(feature);
        set.unwrap_or_else(|| feature.starts_on() || self.auth.features.contains(&feature))
    }

    /// Whether `need` is there.
    pub(crate) fn has(&self, need: Need) -> bool {
        match need {
            Need::Site => self.auth.ticket_key.is_some(),
            Need::Mail => self.web_sign_ups.setup().proven,
            Need::Api => self.api_on(),
            Need::Feed => self.auth.api_feed.is_some(),
            Need::PublicUrl => self.auth.public_url.is_some(),
            Need::SecureUrl => {
                let url = self.auth.public_url.as_deref();
                let host = url.and_then(crate::identity::host_of);
                url.is_some_and(|url| url.starts_with("https://"))
                    && host.is_some_and(|host| {
                        !host.starts_with('[') && host.parse::<std::net::IpAddr>().is_err()
                    })
            }
            Need::DiscordApp => self.auth.discord.is_some(),
            Need::Addresses => self.moderation.address_days > 0,
            Need::DataDir => self.reload.has_data_dir(),
            Need::Feature(other) => self.feature_on(other),
        }
    }

    /// Whether `feature` works now: switched on, with all it needs.
    pub(crate) fn feature_on(&self, feature: Feature) -> bool {
        self.feature_switched(feature) && feature.needs().iter().all(|need| self.has(*need))
    }
}

/// Every thread that holds worlds.
fn hosts(shared: &Shared) -> Vec<WorldHandle> {
    let mut hosts: Vec<WorldHandle> = vec![shared.store.clone().into()];
    if shared.threads.threaded() {
        hosts.extend(shared.worlds.hosts());
    }
    hosts
}

/// Tells the worlds' content which of its features are on, as they are switched and read anew.
pub(crate) fn serve_world(shared: &Arc<Shared>) {
    let task = Arc::clone(shared);
    shared.tracker.spawn(async move {
        let mut looks = tokio::time::interval(LOOK);
        looks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = task.shutdown.cancelled() => return,
                _ = looks.tick() => {}
            }
            let on = task.feature_on(Feature::TinyQuests);
            task.world_content.get().tiny_quests_on.store(on, Relaxed);
            let on = task.feature_on(Feature::BattleBlock);
            task.world_content.get().battle_block_on.store(on, Relaxed);
            let on = task.feature_on(Feature::LongDays);
            task.world_content.get().long_days_on.store(on, Relaxed);
            let on = task.feature_on(Feature::FullBags);
            task.world_content.get().full_bags_on.store(on, Relaxed);
            let on = task.feature_on(Feature::NameStyles);
            if task.world_content.get().name_styles_on.swap(on, Relaxed) != on {
                for host in hosts(&task) {
                    _ = host.post_world(|_, world| world.name_styles_switched());
                }
            }
            let on = task.feature_on(Feature::ChatLinks);
            let developers = match on {
                true => task.store.call(ChatLinks::developers).await,
                false => Ok(Ok(Vec::new())),
            };
            match developers {
                Ok(Ok(developers)) => {
                    let sites = task.moderation.site().chat_links;
                    let sites = sites.unwrap_or_else(crate::chat_links::usual_sites);
                    if let Some(told) = task
                        .chat_links
                        .change(on.then_some(Rules { sites, developers }))
                    {
                        for host in hosts(&task) {
                            let told = told.clone();
                            _ = host.post_world(move |_, world| world.chat_links_changed(&told));
                        }
                    }
                }
                Ok(Err(error)) => warn!(%error, "the developers did not read"),
                Err(gone) => debug!(%gone, "the developers did not read"),
            }
            let on = task.feature_on(Feature::NameStyles);
            let named = match on {
                true => task.store.call(NamedStyles::read).await,
                false => Ok(Ok(BTreeMap::new())),
            };
            match named {
                Ok(Ok(named)) => {
                    let changed: Arc<[RawMessage]> = task.named_styles.change(named).into();
                    for host in hosts(&task).into_iter().filter(|_| !changed.is_empty()) {
                        let changed = Arc::clone(&changed);
                        _ = host.post_world(move |_, world| world.named_styles_changed(&changed));
                    }
                }
                Ok(Err(error)) => warn!(%error, "the looks of names did not read"),
                Err(gone) => debug!(%gone, "the looks of names did not read"),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_are_kept_and_read_back() {
        let mut switches = Switches::default();
        switches.set(Feature::Themes, true);
        switches.set(Feature::Devices, false);
        switches.set(Feature::Themes, false);
        assert_eq!(switches.kept(), "devices=0 themes=0");
        assert_eq!(Switches::read(&switches.kept()), switches);
        assert_eq!(switches.get(Feature::BugReports), None);
        assert_eq!(Switches::read("gone=1 themes=1").kept(), "themes=1");
        assert_eq!(Switches::read(""), Switches::default());
    }
}
