//! Rampages: waves near the players in the zones of their tag.

use super::*;
use libretrv_world::Act;
use libretrv_world::rampages::{RAMPAGE_TAG, Rampage};

/// The content with the two bosses' prefabs as the install holds them: a hit takes at most 1.
fn content_with_bosses() -> Arc<libretrv_world::WorldContent> {
    use libretrv_content::tables::{HitClamp, Prefab, Prefabs};
    let bosses = ["prophet_kikaiju", "luna_cassandra"].map(|name| Prefab {
        path: format!("npc/rampage/{name}"),
        kind: libretrv_world::mobs::CREATURE_KIND,
        clamp: Some(HitClamp {
            share: -1.0,
            most: 1,
            least: 0,
        }),
        ..Prefab::default()
    });
    Arc::new(Arc::unwrap_or_clone(content()).with_prefabs(Prefabs::from_prefabs(bosses)))
}

/// A wave warns of a point 21 to 51 blocks from the player and its boss is born there 4 s later at
/// the world's level, 4000 health that every hit takes 1 of; two waves bring each. Its death is
/// each near player's. No wave comes to another zone, nor after the run, and a boss lives 900 s.
#[test]
fn rampage_waves_bring_bosses() {
    let store = Store::open_in_memory().unwrap();
    let mut t = harness_with(store, content_with_bosses());
    let level = ZoneLevel::new(6).unwrap();
    let world = t.registry.fixed_tier_world(&mut t.store, level).unwrap();
    for (session, name) in [(1, "Alice"), (2, "Bob")] {
        let seed = PlayerSeed::new(t.account(name));
        t.registry
            .join(&mut t.store, world, SessionId(session), seed)
            .unwrap();
    }
    let feet = {
        let player = t.instance(world).player(SessionId(1)).unwrap();
        player.position.to_array()
    };
    let recipe = libretrv_world::worlds::Recipe::newest(level);
    let ground = t.instance(world).adventure_ground().unwrap();
    let zone = ground.zone_at(feet[0] as i32, feet[2] as i32).unwrap();
    let here = recipe.zones[zone].tags[0];
    let data = &t.registry.content().data;
    let bosses = ["rampage_kikaiju", "rampage_cassandra"].map(|name| data.find(name).unwrap());
    let rampage = |zone: &str| Rampage {
        bosses: bosses.to_vec(),
        zone: zone.to_owned(),
    };
    assert!(t.instance(world).has_zone_tagged(here));
    assert!(!t.instance(world).has_zone_tagged("nowhere"));

    // The first wave within 144 s, one point for the two players.
    let start = Instant::now();
    let on = Some(rampage(here));
    let mut now = start;
    let mut waves = Vec::new();
    let mut born = Vec::new();
    let mut blasts = 0;
    let blast = |event: &libretrv_world::Outgoing| {
        use libretrv_world::invasions::InvasionEvent;
        event.to == SessionId(1)
            && matches!(
                event.event,
                WorldEvent::Invasion(InvasionEvent::Exploded { .. })
            )
    };
    while waves.len() < 3 {
        now += Duration::from_secs(1);
        t.registry.set_rampage(world, on.clone(), now);
        let tick = t.registry.tick_rampage(world, now);
        if !tick.warned.is_empty() {
            waves.push((now, tick.warned));
        }
        blasts += tick.events.iter().filter(|event| blast(event)).count();
        born.extend(tick.born.into_iter().map(|mob| (now, mob)));
        assert!(now < start + Duration::from_secs(450), "{waves:?}");
    }
    let mut last = start;
    for (at, points) in &waves {
        let apart = at.duration_since(last).as_secs();
        assert!((110..=145).contains(&apart), "{apart}");
        last = *at;
        let [point] = points[..] else {
            panic!("{points:?}")
        };
        let reach = (point[0] - feet[0]).hypot(point[2] - feet[2]);
        assert!((20.0..=52.0).contains(&reach), "{reach}");
    }
    t.registry.set_rampage(world, None, now);
    now += Duration::from_secs(4);
    let tick = t.registry.tick_rampage(world, now);
    born.extend(tick.born.into_iter().map(|mob| (now, mob)));
    assert_eq!(blasts, 2);
    let instance = t.instance(world);
    let mobs: Vec<MobView> = (born.iter())
        .map(|(_, mob)| instance.mob(*mob).unwrap().clone())
        .collect();
    let kinds: Vec<&str> = mobs.iter().map(|mob| mob.kind.as_str()).collect();
    let [kikaiju, cassandra] = ["rampage_kikaiju", "rampage_cassandra"];
    assert_eq!(kinds, [kikaiju, kikaiju, cassandra]);
    for ((at, _), (warned, _)) in born.iter().zip(&waves) {
        assert_eq!(at.duration_since(*warned), Duration::from_secs(4));
    }
    for mob in &mobs {
        assert_eq!(mob.max_health, 4000.0);
        assert_eq!(mob.level, Some(6));
        assert!(mob.tags.iter().any(|tag| tag == RAMPAGE_TAG));
        assert!(mob.tags.iter().any(|tag| tag == here), "{:?}", mob.tags);
    }

    // Any hit takes 1.
    let boss = &mobs[2];
    let beside = [boss.position[0] + 1.5, boss.position[1], boss.position[2]];
    put(&mut t, 1, beside);
    put(&mut t, 2, beside);
    now += Duration::from_secs(1);
    let blow = libretrv_content::tables::DamageInfo {
        flat: 1_000_000,
        ..BLOW
    };
    let struck = t
        .registry
        .strike(SessionId(1), Strike::Ability, Some(&blow), now, &everyone)
        .unwrap();
    let lost: Vec<(i64, bool)> = (to(&struck.events, 1).into_iter())
        .filter_map(|event| match event {
            WorldEvent::MobHit {
                mob, amount, died, ..
            } if mob == boss.entity => Some((amount as i64, died)),
            _ => None,
        })
        .collect();
    assert_eq!(lost, [(1, false)]);

    // Its death counts for both.
    t.registry.take_acts();
    t.registry.kill_mobs(SessionId(1), 6.0, false, now).unwrap();
    t.registry.tick(now + Duration::from_millis(50));
    let acts = t.registry.take_acts();
    let mut credited: Vec<u64> = (acts.iter())
        .filter(|(_, act)| matches!(act, Act::RampageKilled))
        .map(|(session, _)| session.0)
        .collect();
    credited.sort_unstable();
    assert_eq!(credited, [1, 2]);

    // Over, the others stay until their 900 s are up.
    assert!(t.registry.rampaging(world));
    let last = born[1].0 + Duration::from_secs(900);
    t.registry
        .tick_rampage(world, last - Duration::from_secs(1));
    assert!(t.instance(world).mob(mobs[1].entity).is_some());
    t.registry.tick_rampage(world, last);
    assert!(t.instance(world).mob(mobs[1].entity).is_none());
    t.registry.tick(last);
    t.registry
        .tick_rampage(world, last + Duration::from_secs(1));
    assert!(!t.registry.rampaging(world));

    // None where no player stands in its zones.
    t.registry
        .set_rampage(world, Some(rampage("nowhere")), last);
    let tick = t
        .registry
        .tick_rampage(world, last + Duration::from_secs(150));
    assert!(tick.warned.is_empty());
}
