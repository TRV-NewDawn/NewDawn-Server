//! How fast the classes' attacks fire, by their animations. Needs an install of any build, in
//! `TRV_INSTALL`.

use libretrv_content::Install;
use libretrv_content::tables::{AbilityUses, ItemCatalog, ShotKeys};

#[test]
fn attacks_fire_at_a_sane_rate() {
    let Some(root) = std::env::var_os("TRV_INSTALL") else {
        eprintln!("no TRV_INSTALL: skipping the shot rates");
        return;
    };
    let install = Install::open(std::path::Path::new(&root)).expect("open install");
    let catalog = ItemCatalog::load(&install).expect("catalog");
    let (uses, _) = AbilityUses::load(&install, &catalog, Vec::new()).expect("abilities");
    let keys = ShotKeys::load(&install, &uses);
    let mut seen = 0;
    for class in uses.classes() {
        for path in uses.class_abilities(class) {
            if keys.key(path, 0).is_none() {
                continue;
            }
            let rate = keys.rate(path);
            println!("{path}: {rate:?} shots a second");
            assert!(
                rate.is_some_and(|rate| (0.2..20.0).contains(&rate)),
                "{path}: {rate:?}"
            );
            seen += 1;
        }
    }
    assert!(seen > 10, "{seen}");
}
