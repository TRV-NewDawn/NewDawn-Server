//! Rampages (`libretrv_world::rampages`): the `rampage` world service with its 0x352, in the entry
//! of an adventure world with zones a Rampage comes to, and its `WillSpawnRampage` warning.

use libretrv_codec::RawMessage;
use libretrv_content::binfab::{Element, Field, Object, Value, encode_sections};

use super::events::net_event_message;
use crate::world::net_event::Param;

/// The service's name.
pub const RAMPAGE_SERVICE: &str = "rampage";

/// Its component (0x352, index 425).
const RAMPAGE_COMPONENT: u64 = 0x352;

const RAMPAGE_PATH: &str = "/kiwi/bin/server_data/scenario/services/rampage_standard";

/// A world service's entity kind.
const SERVICE_KIND: u8 = 0x36;

const WILL_SPAWN_RAMPAGE: &str = "WillSpawnRampage";
const RAMPAGE_CONSTANT: u32 = 425;

/// What the warning and a boss's birth show.
const SPAWN_EFFECT: &str = "Particles/character_npc_megaboss_spawn_01.pkfx";
const BOSSES: [&str; 3] = [
    "npc/rampage/luna_cassandra",
    "npc/rampage/pinatagod_trojan",
    "npc/rampage/prophet_kikaiju",
];
/// The tag of the zones a Rampage comes to.
const ZONES: &str = "luminopolis";

/// The service's 0x352, as every Luminopolis world has it. The client reads the effect; what the
/// numbers mean is not known.
fn rampage_body() -> Vec<u8> {
    let text = |text: &'static str| Value::Bytes(text.as_bytes());
    let object = |values: Vec<Value<'static>>| Object {
        fields: (0..)
            .zip(values)
            .map(|(number, value)| Field { number, value })
            .collect(),
    };
    let list = |items: Vec<Value<'static>>, element| Value::Vector {
        items,
        element,
        header_extra: 0,
    };
    let texts = Element::Scalar(8);
    let boss = |path| Value::Object(object(vec![text(path), list(Vec::new(), texts)]));
    let rules = object(vec![
        list(BOSSES.map(boss).into(), Element::Composite(2)),
        Value::Fixed64(120.0_f64.to_bits()),
        Value::Fixed32(900.0_f32.to_bits()),
        list(vec![text(ZONES)], texts),
        Value::Fixed32(500.0_f32.to_bits()),
        text("invasion_explosion"),
        text(SPAWN_EFFECT),
    ]);
    let sections = [
        object(vec![text(SPAWN_EFFECT)]),
        object(vec![Value::Object(rules)]),
    ];
    encode_sections(&sections)
}

/// The service's entity under `id`.
#[must_use]
pub fn rampage_entity(id: u64) -> Vec<u8> {
    let own = Object {
        fields: vec![
            Field {
                number: 0,
                value: Value::Bytes(RAMPAGE_PATH.as_bytes()),
            },
            Field {
                number: 2,
                value: Value::Varint(4),
            },
        ],
    };
    let mut entity = libretrv_entity::EntityBuilder::new(SERVICE_KIND, id.cast_signed());
    entity.push_raw(0, encode_sections(&[own]));
    entity.push_raw(RAMPAGE_COMPONENT, rampage_body());
    entity.assemble()
}

/// `WillSpawnRampage (vec3f point)` on the service `service`.
#[must_use]
pub fn will_spawn_rampage(service: u64, point: [f32; 3]) -> RawMessage {
    let params = [Param::Vec3f(point)];
    net_event_message(service, WILL_SPAWN_RAMPAGE, &params, RAMPAGE_CONSTANT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_reads_as_seen() {
        let entity = rampage_entity(44);
        let view = libretrv_entity::EntityView::parse(&entity).unwrap();
        assert_eq!(view.id(), 44);
        let body = view.component(RAMPAGE_COMPONENT).unwrap().body();
        assert_eq!(body.len(), 270);
        let own = view.component(0).unwrap().body();
        assert!(own.starts_with(b"\x08\x38/kiwi/bin/") && own.ends_with(b"\x20\x04\x1E"));
    }
}
