//! Capture the Flag on the wire, as three recorded matches show it.

use libretrv_codec::RawMessage;
use libretrv_entity::{Body, BuildError, Delta, Obj, UpdateBuilder, Val};

use super::entities::{asset_spawn, entity_update, transform_component};
use super::events::net_event_message;
use super::minigames::GAME_COMPONENT;
use super::powerups::InSlot;
use crate::world::net_event::{self, Param};

/// The team id of the flag that is no team's; the teams' follow it.
pub const NEUTRAL: i64 = super::minigames::GAME_TEAM - 1;

/// A carried flag's f1 in the game service, the same for each flag; what it says is not known.
const CARRIED_KIND: i64 = 428;

/// A flag's 0x0A, the same for each: f11 1, f12 1038.
const FLAG_BODY: [u8; 8] = [0xb0, 0x01, 0x02, 0xc0, 0x01, 0x9c, 0x10, 0x1e];

/// What happened to a flag, each an event on the player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlagEvent {
    Spawned,
    PickedUp,
    Dropped,
    Returned,
    Captured,
}

/// A flag that somebody carries.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Carried {
    pub player: u64,
    pub team: i64,
}

/// A flag at its stand, or lying somewhere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Standing {
    pub entity: u64,
    pub cell: [i32; 3],
    pub away: bool,
    /// The world's clock at its birth.
    pub since: f64,
    pub team: i64,
}

fn suffix(team: i64) -> Option<i64> {
    (team > NEUTRAL).then(|| team - NEUTRAL - 1)
}

/// The flag of `team`: its prefab, a thing in the world and an item alike.
fn prefab(team: i64) -> String {
    suffix(team).map_or("pvp/ctf_flag_noteam".to_owned(), |n| {
        format!("pvp/ctf_flag_team{n}")
    })
}

/// The flag `entity` of `team` comes into being at `at`, at its stand or `away` from it.
pub fn spawn(entity: u64, team: i64, at: [f32; 3], away: bool) -> Result<RawMessage, BuildError> {
    let place = if away { "FLAGLOOSE" } else { "FLAGATHOME" };
    let team_name = suffix(team).map_or("NONE".to_owned(), |n| n.to_string());
    let mut effect = Body::new(0x2C)?;
    effect
        .set(0, Val::Str(format!("$VFX_PVP_CTF_{place}_TEAM{team_name}")))?
        .set(3, Val::Floats(vec![0.0, -0.49, 0.0]))?;
    let mut parts = UpdateBuilder::new();
    parts.push_raw(0x0A, FLAG_BODY.to_vec()).push(&effect);
    let mut run = transform_component(at, None, None);
    run.extend(parts.bytes());
    Ok(asset_spawn(entity, &prefab(team), run, at, None))
}

/// The flag `entity` hops half a block above its birth at `at`, as all 270 recorded flags did right after
/// it. A dropped one's speed was a different one each time, 0.4 to 9.6 upwards.
#[must_use]
pub fn hop(entity: u64, at: [f32; 3]) -> RawMessage {
    let params = [
        Param::Vec3f([at[0], at[1] + 0.5, at[2]]),
        Param::Matrix([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]),
        Param::Vec3f([0.01, 5.0, 0.01]),
        Param::Vec3f([0.0; 3]),
    ];
    let id = net_event::RIGID_BODY_COMPONENT_ID;
    net_event_message(entity, net_event::UPDATE_RIGID_BODY, &params, id)
}

/// `event` of `flag` on the player `entity`: the flag's entity, for a captured one its item id.
#[must_use]
pub fn event(entity: u64, event: FlagEvent, flag: u64) -> RawMessage {
    let name = match event {
        FlagEvent::Spawned => net_event::FLAG_SPAWNED,
        FlagEvent::PickedUp => net_event::FLAG_PICKED_UP,
        FlagEvent::Dropped => net_event::FLAG_DROPPED,
        FlagEvent::Returned => net_event::FLAG_RETURNED,
        FlagEvent::Captured => net_event::FLAG_CAPTURED,
    };
    let flag = [Param::Int64(flag.cast_signed())];
    net_event_message(entity, name, &flag, net_event::ANNOUNCER_COMPONENT_ID)
}

/// The slot `slot` of the bar of the player `entity` now holds the flag of a team, `(item id, team)`, or
/// nothing.
pub fn held(entity: u64, slot: usize, flag: Option<(u64, i64)>) -> Result<RawMessage, BuildError> {
    let prefab = flag.map(|(item, team)| (prefab(team), item));
    let holds =
        (prefab.as_ref()).map_or(InSlot::Empty, |(prefab, item)| InSlot::Item(prefab, *item));
    super::powerups::bar(entity, &[(slot, holds)])
}

/// The game service `service` now tells where the flags are.
pub fn places(
    service: u64,
    carried: &[Carried],
    standing: &[Standing],
) -> Result<RawMessage, BuildError> {
    let carried = carried.iter().map(|flag| {
        Val::Obj(
            Obj::new()
                .with(0, Val::I64(flag.player.cast_signed()))
                .with(1, Val::Int(CARRIED_KIND))
                .with(2, Val::I64(flag.team)),
        )
    });
    let standing = standing.iter().map(|flag| {
        Val::Obj(
            Obj::new()
                .with(0, Val::I64(flag.entity.cast_signed()))
                .with(1, Val::Ints(flag.cell.map(i64::from).to_vec()))
                .with(2, Val::Bool(flag.away))
                .with(3, Val::F64(flag.since))
                .with(4, Val::I64(flag.team)),
        )
    });
    let lists = Obj::new()
        .with(0, Val::List(carried.collect()))
        .with(1, Val::List(standing.collect()));
    let mut game = Delta::new(GAME_COMPONENT)?;
    game.set(4, Val::Obj(Obj::new().with(0, Val::Obj(lists))))?;
    let mut run = UpdateBuilder::new();
    run.push_delta(&game);
    Ok(entity_update(service, &[run.bytes()]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(message: &RawMessage) -> Vec<u8> {
        message.field(1).unwrap().value.as_bytes().unwrap().to_vec()
    }

    fn net_event_params(message: &RawMessage) -> Vec<u8> {
        use libretrv_codec::{Message, generated::exe_103_457::WorldNetEvent};
        WorldNetEvent::from_raw(message)
            .unwrap()
            .params
            .bytes
            .to_vec()
    }

    #[test]
    fn flags_go_as_recorded() {
        let home = spawn(9, 12, [15.5, 131.0, 53.5], false).unwrap();
        let mut seen = vec![0x2e, 0x0f, 0x0c, 0x34, 0, 0, 0x78, 0x41, 0, 0, 0x03, 0x43];
        seen.extend([0, 0, 0x56, 0x42, 0x1e, 0x0a, 0x08]);
        seen.extend(FLAG_BODY);
        seen.extend([0x2c, 0x2e, 0x08, 0x1d]);
        seen.extend(b"$VFX_PVP_CTF_FLAGATHOME_TEAM1");
        seen.extend([
            0x3c, 0x34, 0, 0, 0, 0, 0x48, 0xe1, 0xfa, 0xbe, 0, 0, 0, 0, 0x1e,
        ]);
        assert_eq!(bytes(&home), seen);

        let hop = net_event_params(&hop(9, [45.5, 49.5, 30.5]));
        let mut seen = vec![
            0x0e, 0, 0, 0x36, 0x42, 0, 0, 0x48, 0x42, 0, 0, 0xf4, 0x41, 0x18,
        ];
        for row in 0..3 {
            for column in 0..3 {
                seen.extend(if row == column {
                    [0, 0, 0x80, 0x3f]
                } else {
                    [0; 4]
                });
            }
        }
        seen.extend([
            0x0e, 0x0a, 0xd7, 0x23, 0x3c, 0, 0, 0xa0, 0x40, 0x0a, 0xd7, 0x23, 0x3c,
        ]);
        seen.push(0x0e);
        seen.extend([0; 12]);
        assert_eq!(hop, seen);

        let empty = held(9, 28, None).unwrap();
        let seen = [
            0x94, 0x03, 0x0d, 0x3e, 0xae, 0x3c, 0xc4, 0x03, 0x5e, 0x01, 0x00, 0x10, 0x00, 0x1e,
            0x08, 0x1e,
        ];
        assert_eq!(bytes(&empty), seen);
        assert!(held(9, 28, Some((7, NEUTRAL))).is_ok());
        let lies = Standing {
            entity: 5,
            cell: [1, 2, 3],
            away: true,
            since: 4.0,
            team: 11,
        };
        let holds = Carried {
            player: 9,
            team: NEUTRAL,
        };
        assert!(places(3, &[holds], &[lies]).is_ok());
        assert!(places(3, &[], &[]).is_ok());
    }
}
