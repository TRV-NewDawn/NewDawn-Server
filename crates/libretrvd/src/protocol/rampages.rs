//! Rampages (`libretrv_world::rampages`): the `rampage` world service with its 0x352, in the entry
//! of an adventure world with zones a Rampage comes to, and its `WillSpawnRampage` warning.

use libretrv_codec::RawMessage;
use libretrv_content::binfab::{Field, Object, Value, encode_sections};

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

/// The service's 0x352 as seen: the warning's effect, the bosses, 120.0, 900.0, the zones' tag,
/// 500.0 and what is born with a boss. The client reads the effect.
const RAMPAGE_BODY: &[u8] = b"\x08\x2EParticles/character_npc_megaboss_spawn_01.pkfx\x1E\
\x2E\x3E\xAE\x03\x00\x04\
\x08\x1Anpc/rampage/luna_cassandra\xBE\x01\x08\x00\x08\x1E\
\x14\x08\x1Cnpc/rampage/pinatagod_trojan\xBE\x01\x08\x00\x08\x1E\
\x24\x08\x1Bnpc/rampage/prophet_kikaiju\xBE\x01\x08\x00\x08\x1E\
\x08\x16\x00\x00\x00\x00\x00\x00\x5E\x40\x24\x00\x00\x61\x44\
\xBE\x03\x18\x00\x04\x0Bluminopolis\x08\x44\x00\x00\xFA\x43\
\x58\x12invasion_explosion\
\x68\x2EParticles/character_npc_megaboss_spawn_01.pkfx\x1E\x1E";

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
    entity.push_raw(RAMPAGE_COMPONENT, RAMPAGE_BODY.to_vec());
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
