//! A PvP match's powerups on the wire, as three recorded matches show them.

use libretrv_codec::{RawMessage, Secret};
use libretrv_entity::{Body, BuildError, Delta, Obj, UpdateBuilder, Val};
use libretrv_world::inventory::ItemData;

use super::entities::{asset_spawn, entity_update};
use super::events::net_event_message;
use super::inventory::item_overrides;
use super::store::ABILITY_BAR_COMPONENT;
use crate::world::content::BAR_SLOTS;
use crate::world::net_event::{self, Param};

/// The box, the same whatever it holds.
const BOX: &str = "pvp/pvp_powerup";
const BOX_SCALE: f32 = 0.27;
const BOX_SIZE: [f32; 3] = [0.43, 1.0, 0.43];

/// What a slot of a player's bar now holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InSlot<'a> {
    /// One of the prefab, with its item id.
    Item(&'a str, u64),
    /// The item it held, used up.
    Used,
    /// Nothing, after [`InSlot::Used`].
    Gone,
    Empty,
}

/// The box `entity` stands at `at`.
pub fn spawn(entity: u64, at: [f32; 3]) -> Result<RawMessage, BuildError> {
    let mut place = Body::new(0x2E)?;
    place
        .set(0, Val::Floats(at.to_vec()))?
        .set(4, Val::F32(BOX_SCALE))?;
    let mut size = Body::new(0x2A)?;
    size.set(0, Val::Floats(BOX_SIZE.to_vec()))?;
    let mut run = UpdateBuilder::new();
    run.push(&place).push(&size);
    Ok(asset_spawn(entity, BOX, run.bytes().to_vec(), at, None))
}

/// The player `own` took a powerup, told to it alone.
#[must_use]
pub fn changed(own: u64) -> RawMessage {
    let name = net_event::NOTIFY_POWERUP_CHANGE;
    let id = net_event::POWERUP_COMPONENT_ID;
    net_event_message(own, name, &[Param::Text(Secret::new(Vec::new()))], id)
}

/// The bar of the player `entity` with `slots` changed.
pub fn bar(entity: u64, slots: &[(usize, InSlot<'_>)]) -> Result<RawMessage, BuildError> {
    let mut slots = slots.to_vec();
    slots.sort_by_key(|(slot, _)| *slot);
    // Every recorded item of a bar, a flag too, is locked against the Loot Collector.
    let locked = item_overrides(&ItemData::Plain, Some(true), None)?;
    let mut bar = Delta::new(ABILITY_BAR_COMPONENT)?;
    for (slot, holds) in slots {
        let value = match holds {
            InSlot::Item(prefab, id) => Obj::new()
                .with(
                    0,
                    Val::prefab_with(prefab, id.cast_signed(), locked.clone()),
                )
                .with(1, Val::Int(1)),
            InSlot::Used => Obj::new()
                .with(0, Val::Patch { changes: vec![] })
                .with(1, Val::Int(0)),
            InSlot::Gone => Obj::new().with(0, Val::Null),
            InSlot::Empty => Obj::new().with(0, Val::Null).with(1, Val::Int(0)),
        };
        bar.set_index(0, BAR_SLOTS as u64, slot as u64, Val::Obj(value))?;
    }
    let mut run = UpdateBuilder::new();
    run.push_delta(&bar);
    Ok(entity_update(entity, &[run.bytes()]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(message: &RawMessage) -> Vec<u8> {
        message.field(1).unwrap().value.as_bytes().unwrap().to_vec()
    }

    #[test]
    fn a_bar_changes_as_recorded() {
        let framed = |body: &[u8]| {
            let length = u8::try_from(body.len()).unwrap();
            [&[0x94, 0x03, length], body].concat()
        };
        let used = [
            0x3e, 0xae, 0x3c, 0xe4, 0x02, 0x5e, 0x02, 0x01, 0x00, 0x10, 0x00, 0x1e, 0x08, 0x1e,
        ];
        assert_eq!(run(&bar(9, &[(22, InSlot::Used)]).unwrap()), framed(&used));
        let gone = [
            0x3e, 0xae, 0x3c, 0xe4, 0x02, 0x5e, 0x01, 0x00, 0x1e, 0x08, 0x1e,
        ];
        assert_eq!(run(&bar(9, &[(22, InSlot::Gone)]).unwrap()), framed(&gone));

        // The new item in a lower slot than the one it takes the place of.
        let item = InSlot::Item("pvp/pvp_consumable_heal_35", 117_557);
        let mut swapped = vec![0x3e, 0xae, 0x3c, 0xd4, 0x03, 0x5e, 0x25, 0x00, 0x1a];
        swapped.extend(b"pvp/pvp_consumable_heal_35");
        swapped.extend([0xea, 0xac, 0x0e, 0x62, 0x04, 0xe0, 0x02, 0x02, 0x1e]);
        swapped.extend([0x10, 0x02, 0x1e]);
        swapped.extend([0xe4, 0x03, 0x5e, 0x01, 0x00, 0x10, 0x00, 0x1e, 0x08, 0x1e]);
        let told = bar(9, &[(30, InSlot::Empty), (29, item)]).unwrap();
        assert_eq!(run(&told), framed(&swapped));
    }

    #[test]
    fn a_box_stands_with_its_size() {
        let sent = run(&spawn(9, [40.5, 134.5, 69.5]).unwrap());
        let mut size = vec![0x2a, 0x0f, 0x0c, 0x34];
        size.extend(BOX_SIZE.iter().flat_map(|v| v.to_le_bytes()));
        size.push(0x1e);
        assert!(sent.ends_with(&size), "{sent:02x?}");
        assert_eq!(sent[0], 0x2e);
    }
}
