//! Places the castle plugins' game objects (`Dressing::objects`; rooms.yaml `objects`, which holds
//! each value's source and what stands nowhere, and why).

use libretrv_content::blueprint::anchor_object_turns;

use super::DelveData;
use super::devices::{DelveDevice, DeviceKind};
use super::ground::dress::GroundObject;
use crate::ColumnTerrain;
use crate::instance::Instance;

/// A plugin object's state: none of its own.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PluginState {}

/// Tier `n`'s plugin objects stand, from the ground's dressing: nothing without
/// the ground (a hand-built tier), nor once they stand.
pub(crate) fn stand(instance: &mut Instance, n: u32) {
    let ground = (instance.column_terrain())
        .and_then(ColumnTerrain::set)
        .and_then(|set| set.beyond().delve());
    let objects = ground.and_then(|ground| Some(ground.dressing(n)?.objects.clone()));
    stand_objects(instance, n, &objects.unwrap_or_default());
}

/// `objects` stand in tier `n`, those rooms.yaml names, telling nobody: the column
/// view sends them. Nothing once the tier's stand.
pub(crate) fn stand_objects(instance: &mut Instance, n: u32, objects: &[GroundObject]) {
    let plugin = |device: &DelveDevice| device.kind == DeviceKind::PluginStation;
    if (instance.devices()).any(|(_, device)| device.tier == n && plugin(device)) {
        return;
    }
    let roles = &DelveData::builtin().rooms.objects;
    for object in objects.iter().filter(|o| roles.contains_key(&o.prefab)) {
        let [x, y, z] = object.at.map(|v| v as f32);
        let at = [x + 0.5, y, z + 0.5];
        let quarters = f32::from(anchor_object_turns(object.turns));
        let yaw = (-90.0 * quarters).rem_euclid(360.0);
        let device = DelveDevice::new(DeviceKind::PluginStation, object.prefab.as_str(), n);
        let id = instance.sim.ids.next();
        instance.spawn_device(id, device.facing(yaw), at, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::delves::chests::testing::{item, tier, world};

    const STATION: &str = "placeable/crafting/delve/catastrophe_workbench_mini_interactive";
    const GRIFF: &str = "npc/delve/merchant_catastrophe";

    /// A castle tier stands its bench and Griff once, on their cells and turned as their plugins
    /// are, and none of the chests its other plugins hold.
    #[test]
    fn castle_stands_its_stations_alone() {
        let (_store, mut registry, world) = world(vec![item("item/crafting/warpseed")], Vec::new());
        tier(&mut registry, world, 0, (23, 1, false), [50.0, 32.0, 80.0]);
        let object = |prefab: &str, at, turns| GroundObject {
            prefab: prefab.to_owned(),
            at,
            turns,
        };
        let objects = [
            object(STATION, [60, 32, 80], 0),
            object(
                "gameplay/chest_delve_castle_catastra_small",
                [70, 32, 80],
                1,
            ),
            object(
                "gameplay/chest_delve_castle_catastra_keyed",
                [80, 32, 80],
                2,
            ),
            object(GRIFF, [90, 32, 80], 3),
        ];
        let instance = registry.instance_mut(world).unwrap();
        stand_objects(instance, 0, &objects);
        stand_objects(instance, 0, &objects);
        let ents = &instance.sim.ents;
        let plugins = (instance.devices()).filter(|(_, d)| d.kind == DeviceKind::PluginStation);
        let standing: Vec<_> = plugins
            .map(|(id, device)| (device.prefab.as_str(), device.yaw, ents.place[&id].at))
            .collect();
        assert!(DeviceKind::PluginStation.hosted());
        assert_eq!(
            standing,
            [
                (STATION, Some(180.0), [60.5, 32.0, 80.5]),
                (GRIFF, Some(90.0), [90.5, 32.0, 80.5])
            ]
        );
    }
}
