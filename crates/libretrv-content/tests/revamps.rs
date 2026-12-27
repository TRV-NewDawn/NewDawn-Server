//! The class revamps made of the user's own install, skipped when it is absent (CI has none), as
//! `tests/install.rs` does.

use std::path::PathBuf;

use libretrv_content::revamp::{NeonNinja, Revamp};
use libretrv_content::tables::{
    AbilityUses, EffectDetail, ItemCatalog, LanguageTable, Prefabs, UseKind,
};
use libretrv_content::{Install, InstallOptions};

/// The install of `TRV_INSTALL`, else `None` with a note on stderr.
fn install() -> Option<Install> {
    let Some(root) = std::env::var_os("TRV_INSTALL").map(PathBuf::from) else {
        eprintln!("TRV_INSTALL is not set: skipping the revamps' install tests");
        return None;
    };
    Some(Install::open_with(root, InstallOptions::default()).expect("open"))
}

fn load(install: &Install) -> (AbilityUses, Prefabs) {
    let catalog = ItemCatalog::load(install).expect("catalog");
    AbilityUses::load(install, &catalog, Vec::new()).expect("abilities")
}

#[test]
fn neon_ninja_is_made_of_the_installs_prefabs() {
    let Some(plain) = install() else { return };
    let ninja = Revamp::of_class("neonninja").expect("built in");
    let numbers: NeonNinja = ninja.numbers().expect("numbers");
    let bytes = |install: &Install, path: &str| {
        install.read(&format!("prefabs/{path}.binfab")).expect(path)
    };
    let theirs = |install: &Install| {
        let own = install
            .entries("prefabs/abilities/neonninja/**")
            .expect("glob");
        let own = own.filter(|entry| !install.is_offered(entry));
        own.map(|entry| {
            (
                entry.path().to_owned(),
                install.read_entry(entry).expect("read"),
            )
        })
        .collect::<Vec<_>>()
    };
    let (before, (uses, prefabs)) = (theirs(&plain), load(&plain));
    let (was, kept) = (plain.len(), (uses.len(), prefabs.iter().count()));
    let install = plain
        .with_revamps(Revamp::all())
        .expect("the revamps fit the install");
    assert_eq!(
        theirs(&install),
        before,
        "the game's own prefabs stay as they are"
    );
    assert!(install.len() > was);

    let (uses, prefabs) = load(&install);
    assert!(uses.len() > kept.0 && prefabs.iter().count() > kept.1);
    // Each ability the kit puts on the bar is one the engine runs.
    for (from, to) in ninja.kit() {
        assert!(
            uses.class_abilities("neonninja").any(|path| path == to),
            "{to}"
        );
        assert!(uses.engine_ready(to), "{to}: {:?}", uses.readiness(to));
        assert!(uses.bar().any(|path| path == from), "{from} is the class's");
    }
    let of = |name: &str| uses.get(&ninja.path(name)).expect("held");
    let blade = of("energy_blade");
    let UseKind::SelfCast(cast) = &blade.kind else {
        panic!("{:?}", blade.kind)
    };
    assert_eq!((blade.slot_type, cast.cost), (Some(2), 0));
    assert_eq!(cast.cooldown, numbers.energy_blade.cooldown);
    let swap = prefabs.get(&cast.effects[0]).expect("its swap");
    let effect = swap.effect.as_ref().expect("an effect");
    assert_eq!(f64::from(effect.base.duration), numbers.energy_blade.lasts);
    let shoot = of("energy_blade_effect_shoot");
    let picks = swap.slot_swap().expect("a slot swap").plays;
    assert_eq!(shoot.slot_type, Some(picks));
    let UseKind::Shooter(shooter) = &shoot.kind else {
        panic!("{:?}", shoot.kind)
    };
    assert!(shooter.pierces_bodies);
    let bullet = |path: &str| {
        prefabs
            .get(path)
            .expect("held")
            .projectile
            .clone()
            .expect("flies")
    };
    let theirs = bullet("abilities/neonninja/mark_for_death_effect_bullet");
    assert_eq!(
        bullet(&shooter.bullets[0]),
        theirs,
        "the sword's hit is today's"
    );
    let technique = of("final_technique");
    let UseKind::Dash(dash) = &technique.kind else {
        panic!("{:?}", technique.kind)
    };
    let UseKind::Dash(stasis) = &uses.get("abilities/neonninja/stasis_blade").unwrap().kind else {
        panic!("Stasis Blade is a dash")
    };
    assert_eq!((technique.slot_type, dash.cost), (Some(3), 0));
    assert_eq!(dash.cooldown, numbers.final_technique.cooldown);
    assert_eq!((&dash.hit, dash.slow), (&stasis.hit, stasis.slow));
    let slash = bullet(&ninja.path("final_technique_slash"));
    assert_eq!((slash.mask, slash.hit.hit.factor), (0, 0.0));
    // The stars whose hit a slash takes its share of, and the clone.
    let stars = numbers.final_technique.stars.iter().map(|star| {
        match &prefabs
            .get(star)
            .expect("held")
            .effect
            .as_ref()
            .expect("an effect")
            .detail
        {
            EffectDetail::Damage(damage) => damage.start.hit.factor,
            other => panic!("{star}: {other:?}"),
        }
    });
    assert!(
        stars
            .collect::<Vec<_>>()
            .is_sorted_by(|a, b| 0.0 < *a && a < b)
    );
    assert!(prefabs.get(&numbers.final_technique.clone).is_some());

    // The keys' places are the ones the icons and the names go with.
    let icon = |path: &str| {
        let data = bytes(&install, path);
        let entity = libretrv_content::binfab::parse_entity(&data).expect("entity");
        let body = entity.component(0x62).expect("0x62").to_vec();
        let read = libretrv_content::binfab::parse_sections(&body);
        read.root()
            .and_then(|root| root.str(6))
            .expect("an icon")
            .to_owned()
    };
    assert_eq!(icon(&blade.path), icon("abilities/neonninja/stasis_blade"));
    assert_eq!(
        icon(&technique.path),
        icon("abilities/neonninja/mark_for_death")
    );
    let english = LanguageTable::load(&install, "en").expect("en");
    let name = english.get(&ninja.text_key("final_technique_name"));
    assert_eq!(name, Some("Final Technique"));
}
