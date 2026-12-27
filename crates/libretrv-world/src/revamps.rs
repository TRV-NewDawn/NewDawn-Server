//! What the class revamps ([`libretrv_content::revamp`]) do beyond the prefabs they bring: rules
//! the game's engine has no part for.

pub(crate) mod neonninja;
pub(crate) mod technique;

pub use neonninja::NinjaKit;

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use libretrv_content::Install;
    use libretrv_content::revamp::Revamp;

    use crate::WorldContent;

    /// Install-gated (`TRV_INSTALL`): the rules find all they name in the install's content, and a
    /// content without revamps has none.
    #[test]
    fn rules_fit_the_install() {
        let Some(root) = std::env::var_os("TRV_INSTALL") else {
            eprintln!("TRV_INSTALL is not set: skipped");
            return;
        };
        let install = Install::open(root).unwrap();
        let plain = WorldContent::from_install(&install, "en").unwrap();
        assert!(plain.revamps.is_empty() && plain.ninja.is_none());
        let install = install.with_revamps(Revamp::all()).unwrap();
        let content = WorldContent::from_install(&install, "en").unwrap();
        assert!(content.ninja.is_some());
        assert!(Arc::ptr_eq(&content.revamps[0], &Revamp::all()[0]));
    }
}
