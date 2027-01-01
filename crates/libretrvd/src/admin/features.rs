//! The admin methods that list and switch the features ([`Feature`]).

use libretrv_admin::{
    AdminError, Feature, FeatureInfo, FeatureList, FeatureNeed, FeatureSetParams, Need, to_result,
};
use libretrv_store::{Actor, SiteSetting};
use serde_json::Value;
use tracing::info;

use super::Backend;

impl Backend {
    /// `feature.list`.
    pub(super) fn feature_list(&self) -> Result<Value, AdminError> {
        let shared = &self.shared;
        let need = |need: Need| FeatureNeed {
            text: need.text().to_owned(),
            met: shared.has(need),
        };
        let own = Feature::ALL.iter().map(|feature| FeatureInfo {
            name: feature.name().to_owned(),
            title: feature.title().to_owned(),
            text: feature.text().to_owned(),
            on: shared.feature_switched(*feature),
            works: shared.feature_on(*feature),
            needs: feature.needs().iter().copied().map(need).collect(),
            methods: feature.methods().iter().map(ToString::to_string).collect(),
            switch: None,
        });
        // These were switched before there was a list, each by a method of its own.
        let elsewhere = [
            (
                "web_signup",
                "Sign-up on the account page",
                "New players sign up on the account web page with an email address.",
                (shared.web_page(), shared.web_joins()),
                vec![need(Need::Site), need(Need::Mail)],
                "auth.signup",
            ),
            (
                "two_factor",
                "Two-factor sign-in (2FA)",
                "Players can add a code to their password.",
                (shared.two_factor_on(), shared.two_factor_on()),
                vec![need(Need::Site)],
                "auth.two_factor",
            ),
            (
                "api",
                "HTTP API",
                "Programs read public data, and a player's own once the player allows it.",
                (shared.api_on(), shared.api_on()),
                vec![need(Need::Site)],
                "api.set",
            ),
        ];
        let elsewhere =
            elsewhere.map(
                |(name, title, text, (on, works), needs, switch)| FeatureInfo {
                    name: name.to_owned(),
                    title: title.to_owned(),
                    text: text.to_owned(),
                    on,
                    works,
                    needs,
                    methods: Vec::new(),
                    switch: Some(switch.to_owned()),
                },
            );
        to_result(&FeatureList {
            features: elsewhere.into_iter().chain(own).collect(),
        })
    }

    /// `feature.set`.
    pub(super) async fn feature_set(
        &self,
        actor: Actor,
        FeatureSetParams { on, features }: FeatureSetParams,
    ) -> Result<Value, AdminError> {
        if features.is_empty() {
            return Err(AdminError::invalid_params("name at least one feature"));
        }
        for feature in features.iter().filter(|_| on) {
            let mut needs = feature.needs().iter();
            let lacks = needs.find(|need| match need {
                Need::Feature(other) => !features.contains(other) && !self.shared.has(**need),
                need => !self.shared.has(**need),
            });
            if let Some(need) = lacks {
                let why = format!("{} needs {}", feature.title(), need.text());
                return Err(AdminError::invalid_state(why));
            }
        }
        let mut switches = self.shared.web_sign_ups.setup().features;
        for feature in &features {
            switches.set(*feature, on);
        }
        let kept = switches.kept();
        self.store(move |store| {
            let switch = [(SiteSetting::Features, Some(kept.as_str()))];
            Ok(store.moderation().set_site_settings(actor, &switch)?)
        })
        .await?;
        (self.shared.web_sign_ups).set_setup(|setup| setup.features = switches);
        info!(on, ?features, "an admin switched features");
        self.shared.network.something_changed();
        self.feature_list()
    }

    /// An error while `feature` is off.
    pub(super) fn needs_feature(&self, feature: Feature) -> Result<(), AdminError> {
        if self.shared.feature_on(feature) {
            return Ok(());
        }
        let why = format!(
            "{} is off; switch the feature {feature} on",
            feature.title()
        );
        Err(AdminError::invalid_state(why))
    }
}
