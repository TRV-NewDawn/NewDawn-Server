//! A five-star run on the wire (`libretrv_world::five_star`): its own quest, an entity no prefab
//! holds like any dungeon's, and its entry in the world quest service, which the client draws its
//! clock, its wave and its quests' marks by. The forms are those of the recordings of December 2026
//! (build 103-475).

use libretrv_codec::generated::exe_103_457 as wire;
use libretrv_codec::{Message, RawField, RawMessage, RawValue};
use libretrv_content::binfab::{Field, Object, Value, encode_sections};
use libretrv_content::varint::zigzag;
use libretrv_entity::{Body, Delta, EntityBuilder, Obj, UpdateBuilder, Val};
use libretrv_world::EntityId;
use libretrv_world::five_star::{
    FIVE_STAR_TAG, FiveStarData, FiveStarRow, Kind, LeftBy, MasterChange, MasterQuest, Phase,
};
use libretrv_world::kill_quests::{KillQuest, Objective, REWARDS, quest_uuid};

use super::entities::{cell_fields, entity_update, transform};
use super::quests::{
    ASSAULT, BOSS_SHAPE, CONTROLLER, HEART_MARKER, IN_SCHEMA, KILL, LESSER_SHAPE, MARKER,
    NO_TRIGGER, QUEST_KIND_BYTE, SWARM, TRIGGER_CELL, WORLD_QUESTS, chest_left, kill_ids,
    quest_own, quest_tags, rewards_granted, swarm_live,
};

/// The run's own quest's objective: section 0 as an assault's (its trigger's prefab, a sound, the
/// trigger's cell, f4 the wave's start, f6 the trigger's mask while a wave runs) with a wave's time
/// in f7. Section 1 f0 is its quests by shape, f1, f2 and f5 its lines, f4 its reward's name.
const MASTER: u64 = 0x39c;

/// The sound of the console's use.
const CONSOLE_SOUND: &str = "Play_mob_treasurechest_dth";

/// The mask of the console's body, which f6 holds while it is gone.
const CONSOLE_MASK: i64 = 209;

/// The marker of its 0x180, kept at its end.
const MASTER_MARKER: &str = "poi/red_x_dungeon";

/// A five-star dungeon's quest's region shape (0xC0 f9 f2, 0xC6 f6 f1), `DungeonMaster`.
pub const MASTER_SHAPE: i64 = 6;

/// The tags of a five-star quest's 0xD4 f1, of the kind `kind`.
pub(super) fn five_star_tags(kind: Kind) -> Vec<&'static str> {
    let own = FiveStarData::builtin().kind(kind);
    let own = own.into_iter().flat_map(|row| &row.tags);
    std::iter::once("dungeon")
        .chain(own.map(String::as_str))
        .chain([FIVE_STAR_TAG])
        .collect()
}

/// The world times of a run's clock, its start and its end; `None` where none runs.
pub type Clock = Option<(f64, f64)>;

/// The region shape of one of a run's quests, the boss's or a room's.
#[must_use]
pub fn part_shape(boss: bool) -> i64 {
    if boss { BOSS_SHAPE } else { LESSER_SHAPE }
}

fn cell(cell: [i32; 3]) -> Val {
    Val::Ints(cell.map(i64::from).to_vec())
}

fn id(entity: EntityId) -> Val {
    Val::I64(entity.0.cast_signed())
}

fn region(master: &MasterQuest) -> Val {
    let (low, high) = master.region;
    let region = Obj::new().with(0, cell(low)).with(1, cell(high));
    let region = region.with(2, Val::Int(MASTER_SHAPE));
    let at = master.at.map(|v| v as f32).to_vec();
    let region = region.with(3, Val::Floats(at));
    let region = region.with(4, Val::List(vec![Val::Int(MASTER_SHAPE)]));
    Val::Obj(region.with(5, Val::Str(quest_uuid(master.quest, master.at))))
}

/// The run's quests, each with its shape, the boss's first.
fn shapes(master: &MasterQuest) -> Val {
    let quests = master.quests.iter().map(|&(quest, boss)| {
        let shape = Obj::new().with(0, id(quest));
        Val::Obj(shape.with(1, Val::Int(part_shape(boss))))
    });
    Val::List(quests.collect())
}

/// Whether a wave of `master` runs.
fn waves(master: &MasterQuest) -> bool {
    matches!(master.phase, Phase::Wave(..))
}

/// The trigger fields of `master`'s 0x39C: its cell while the console stands or never stood, the
/// running wave's start, and the console's mask while it is gone.
fn trigger(master: &MasterQuest, clock: Clock) -> [(u64, Val); 3] {
    let running = waves(master);
    let at = if running { NO_TRIGGER } else { master.at };
    let start = clock.filter(|_| running).map_or(-1.0, |(start, _)| start);
    let mask = if running { CONSOLE_MASK } else { 0 };
    [(2, cell(at)), (4, Val::F64(start)), (6, Val::Int(mask))]
}

/// `WORLD_SPAWN_ENTITY` of the run's own quest `master`, of the land's `row`, as it stands.
#[must_use]
pub fn master_spawn(master: &MasterQuest, row: &FiveStarRow, clock: Clock) -> RawMessage {
    let position = master.at.map(|v| v as f32);
    let marker = || Val::Str(HEART_MARKER.to_owned());
    let mut controller = Body::new(CONTROLLER).expect(IN_SCHEMA);
    let fields = [
        (9, region(master)),
        (10, Val::Int(MASTER_SHAPE)),
        (12, Val::Bool(master.won)),
        (15, marker()),
        (16, marker()),
        (18, Val::Bool(true)),
        (20, Val::Bool(waves(master))),
        (21, Val::Str(master.name.clone())),
    ];
    // The chest of a run won, seen in the depths' alone.
    let left = (row.vault.iter()).find(|vault| vault.left_by == LeftBy::Run);
    let left = left.map(|vault| (14, chest_left(&vault.chest)));
    for (num, value) in fields.into_iter().chain(left) {
        controller.set(num, value).expect(IN_SCHEMA);
    }
    let mut objective = Body::new(MASTER).expect(IN_SCHEMA);
    let first = [
        (0, Val::Str(row.console.clone())),
        (1, Val::Str(CONSOLE_SOUND.to_owned())),
        (5, Val::Floats(vec![0.0; 3])),
        (7, Val::F64(master.wave_s as f64)),
    ];
    let [active, before, paused] = row.texts.clone().map(Val::Str);
    let second = [
        (0, shapes(master)),
        (1, active),
        (2, before),
        (4, Val::Str(row.reward.clone())),
        (5, paused),
    ];
    let first = first.into_iter().chain(trigger(master, clock));
    let fields = first.map(|(num, value)| (0, num, value));
    for (section, num, value) in fields.chain(second.map(|(num, value)| (1, num, value))) {
        objective.set_in(section, num, value).expect(IN_SCHEMA);
    }
    let mut shown = Body::new(MARKER).expect(IN_SCHEMA);
    let mark = if master.won {
        HEART_MARKER
    } else {
        MASTER_MARKER
    };
    shown
        .set(0, Val::Str(mark.to_owned()))
        .and_then(|shown| shown.set(1, Val::Bool(master.won)))
        .expect(IN_SCHEMA);
    let mut record = Body::new(TRIGGER_CELL).expect(IN_SCHEMA);
    record.set(0, cell(master.record)).expect(IN_SCHEMA);
    let mut entity = EntityBuilder::new(QUEST_KIND_BYTE, master.quest.0.cast_signed());
    entity
        .push_raw(0x00, quest_own())
        .push(&transform(position, None, None))
        .push(&controller)
        .push(&objective)
        .push_default(0x0c)
        .expect(IN_SCHEMA)
        .push(&quest_tags(&[], &five_star_tags(master.kind)))
        .push(&shown)
        .push(&record);
    let mut fields = vec![
        RawField::new(0, RawValue::Varint(master.quest.0)),
        RawField::bytes(1, entity.assemble()),
    ];
    fields.extend(cell_fields(3, position));
    RawMessage {
        type_id: wire::WorldSpawnEntity::TYPE_ID,
        fields,
    }
}

/// The frame of the run's own quest `master` as a wave began or was won, or at its end. A lost
/// run's changes its start alone, and a won one's ends as any quest does, its rewards granted where
/// its console stood.
#[must_use]
pub fn master_turned(master: &MasterQuest, clock: Clock) -> Vec<RawMessage> {
    let mut run = UpdateBuilder::new();
    if master.won {
        let mut controller = Delta::new(CONTROLLER).expect(IN_SCHEMA);
        controller.set(12, Val::Bool(true)).expect(IN_SCHEMA);
        let mut shown = Delta::new(MARKER).expect(IN_SCHEMA);
        shown
            .set(0, Val::Str(HEART_MARKER.to_owned()))
            .and_then(|shown| shown.set(1, Val::Bool(true)))
            .expect(IN_SCHEMA);
        run.push_delta(&controller).push_delta(&shown);
        let [x, y, z] = master.at.map(|v| v as f32);
        let granted = [x + REWARDS[0], y + REWARDS[1], z + REWARDS[2]];
        return vec![
            rewards_granted(master.quest.0, granted),
            entity_update(master.quest.0, &[run.bytes()]),
        ];
    }
    let mut objective = Delta::new(MASTER).expect(IN_SCHEMA);
    if matches!(master.phase, Phase::Over(..)) {
        objective.set_in(0, 4, Val::F64(-1.0)).expect(IN_SCHEMA);
    } else {
        let mut controller = Delta::new(CONTROLLER).expect(IN_SCHEMA);
        controller
            .set(20, Val::Bool(waves(master)))
            .expect(IN_SCHEMA);
        run.push_delta(&controller);
        // A pause leaves the start (seen in every one).
        for (num, value) in trigger(master, clock) {
            if num != 4 || waves(master) {
                objective.set_in(0, num, value).expect(IN_SCHEMA);
            }
        }
    }
    run.push_delta(&objective);
    vec![entity_update(master.quest.0, &[run.bytes()])]
}

/// A quest of a run as it rests or is asked, or as its creature came: 0xC0 f20, with its objective
/// as it is then.
#[must_use]
pub fn quest_turned(quest: &KillQuest) -> RawMessage {
    let rests = quest.five_star.is_some_and(|part| part.rests);
    let mut controller = Delta::new(CONTROLLER).expect(IN_SCHEMA);
    if rests {
        controller.set(12, Val::Bool(false)).expect(IN_SCHEMA);
    }
    controller.set(20, Val::Bool(rests)).expect(IN_SCHEMA);
    let mut run = UpdateBuilder::new();
    run.push_delta(&controller);
    match &quest.objective {
        Objective::Kill { born, .. } => {
            let field = |number, on: bool| Field {
                number,
                value: Value::Varint(zigzag(i64::from(on))),
            };
            let mut fields = vec![field(3, born.is_some())];
            fields.extend(rests.then(|| field(4, false)));
            let mut kill = encode_sections(&[Object { fields }]);
            kill.extend(kill_ids(born.as_ref()));
            run.push_raw(KILL, kill);
        }
        Objective::Swarm(_) => {
            let mut swarm = Delta::new(SWARM).expect(IN_SCHEMA);
            if rests {
                swarm
                    .set_in(1, 4, swarm_live(0))
                    .and_then(|swarm| swarm.set_in(1, 7, Val::Bool(true)))
                    .expect(IN_SCHEMA);
            } else {
                swarm.set_in(0, 2, cell(quest.at)).expect(IN_SCHEMA);
            }
            swarm.set_in(1, 13, Val::Int(0)).expect(IN_SCHEMA);
            run.push_delta(&swarm);
        }
        Objective::Skulls(_) => {
            let mut assault = Delta::new(ASSAULT).expect(IN_SCHEMA);
            let at = if rests { NO_TRIGGER } else { quest.at };
            assault.set_in(0, 2, cell(at)).expect(IN_SCHEMA);
            run.push_delta(&assault);
        }
        Objective::Invasion(_) => {}
    }
    entity_update(quest.quest.0, &[run.bytes()])
}

/// The clock and the `active` quests of a wave or pause, as 0xC6 f5 holds them.
fn timed(info: Obj, active: Val, clock: Clock) -> Obj {
    let (start, end) = clock.unwrap_or((-1.0, -1.0));
    info.with(5, Val::F64(end))
        .with(8, Val::F64(start))
        .with(9, active)
}

fn ids(quests: &[EntityId]) -> Val {
    Val::List(quests.iter().map(|&quest| id(quest)).collect())
}

/// The run `master` listed by the world quest service `service` for the first time: its 0xC6 f5
/// entry, whole.
#[must_use]
pub fn master_listed(service: u64, master: &MasterQuest, clock: Clock) -> RawMessage {
    let info = Obj::new()
        .with(0, region(master))
        .with(3, shapes(master))
        .with(4, id(master.quest))
        .with(6, Val::F64(master.wave_s as f64));
    // One never begun leaves the rest to the client's own.
    let info = if master.phase == Phase::Idle {
        info
    } else {
        timed(info, ids(&master.active), clock)
            .with(1, ids(&master.done))
            .with(11, Val::Int(master.wave.into()))
    };
    let mut quests = Delta::new(WORLD_QUESTS).expect(IN_SCHEMA);
    quests
        .insert_entry(5, master.quest.0, Val::Obj(info))
        .and_then(|quests| quests.map_count(5, master.listed as u64))
        .expect(IN_SCHEMA);
    let mut run = UpdateBuilder::new();
    run.push_delta(&quests);
    entity_update(service, &[run.bytes()])
}

/// `change` of the listed run `master` in the service `service`: its 0xC6 f5 entry patched, and f6,
/// the quests ended, which holds `ended` after it. `hex` is the dungeon's key on the world map.
#[must_use]
pub fn master_changed(
    service: u64,
    (master, change): (&MasterQuest, MasterChange),
    clock: Clock,
    (ended, hex): (usize, i64),
) -> RawMessage {
    let mut quests = Delta::new(WORLD_QUESTS).expect(IN_SCHEMA);
    let complete = |at: [i32; 3], shape| Obj::new().with(0, cell(at)).with(1, Val::Int(shape));
    // A list left empty in a patch.
    let none = || Val::Elements {
        count: 0,
        items: Vec::new(),
    };
    let info = match change {
        MasterChange::Wave | MasterChange::Pause => {
            let info = Obj::new().with(1, none()).with(2, none());
            if change == MasterChange::Wave {
                let info = timed(info, ids(&master.active), clock);
                Some(info.with(11, Val::Int(master.wave.into())))
            } else {
                for &quest in &master.active {
                    quests.remove_entry(6, quest.0).expect(IN_SCHEMA);
                }
                Some(timed(info, none(), clock))
            }
        }
        MasterChange::Done(quest, at, boss) => {
            let done = complete(at, part_shape(boss));
            quests
                .insert_entry(6, quest.0, Val::Obj(done))
                .expect(IN_SCHEMA);
            let (count, item) = (master.done.len() as u64, vec![id(quest)]);
            let done = match count {
                0 | 1 => Val::List(item),
                _ => Val::Appended {
                    count,
                    from: count - 1,
                    items: item,
                },
            };
            Some(Obj::new().with(1, done))
        }
        MasterChange::Over => {
            let over = complete(master.at, MASTER_SHAPE).with(2, Val::Int(hex));
            quests
                .insert_entry(6, master.quest.0, Val::Obj(over))
                .expect(IN_SCHEMA);
            None
        }
    };
    if let Some(info) = info {
        quests
            .patch_entry(5, master.quest.0, Val::Obj(info))
            .and_then(|quests| quests.map_count(5, master.listed as u64))
            .expect(IN_SCHEMA);
    }
    if change != MasterChange::Wave {
        quests.map_count(6, ended as u64).expect(IN_SCHEMA);
    }
    let mut run = UpdateBuilder::new();
    run.push_delta(&quests);
    entity_update(service, &[run.bytes()])
}

#[cfg(test)]
mod tests {
    use libretrv_world::zones::Hex;
    use std::time::{Duration, Instant};

    use super::*;

    /// The run of a recorded dungeon, its service's messages below as they came.
    fn run() -> MasterQuest {
        let quests = [325713, 325714, 325716, 325718, 325720, 325722];
        let quests = quests
            .map(EntityId)
            .into_iter()
            .zip([true].into_iter().chain([false; 5]));
        MasterQuest {
            quest: EntityId(325724),
            kind: "uplands",
            name: "quest_gl_5star_upper".into(),
            at: [832, 177, 1208],
            region: ([769, 105, 1153], [896, 219, 1278]),
            record: [832, 162, 1215],
            hex: Hex::new(7, 1),
            quests: quests.collect(),
            wave: 0,
            phase: Phase::Idle,
            wave_s: 120,
            won: false,
            active: Vec::new(),
            done: Vec::new(),
            listed: 1,
        }
    }

    /// The 0xC6 body of an update of the service, as hex.
    fn service(message: &RawMessage) -> String {
        use libretrv_content::varint::read_uleb;
        let update = message.field(1).and_then(|f| f.value.as_bytes());
        let mut bytes = &update.unwrap()[..];
        let mut next = || {
            let (value, used) = read_uleb(bytes).unwrap();
            bytes = &bytes[used..];
            value as usize
        };
        assert_eq!(next() as u64, WORLD_QUESTS);
        let size = next();
        assert_eq!(bytes.len(), size, "the update holds nothing else");
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// A wave's start, its first two quests done and its end are byte for byte the recorded ones.
    #[test]
    fn service_as_recorded() {
        let (now, wave) = (Instant::now(), Duration::from_secs(120));
        let mut run = run();
        run.wave = 1;
        run.phase = Phase::Wave(now, wave);
        run.active = run.quests[1..].iter().map(|&(quest, _)| quest).collect();
        let clock = Some((195.534_428_249_113_26, 315.534_428_249_113_26));
        let told = |run: &MasterQuest, change, ended| {
            service(&master_changed(1, (run, change), clock, (ended, 65_543)))
        };
        let begun = "ee05ae0102b8e127be010608be0206085600c0a2048db873408601008045091a716840be0956000452f80400000000001454f80400000000002456f80400000000003458f8040000000000445af804000000000008b001021e04001e";
        assert_eq!(told(&run, MasterChange::Wave, 0), begun);
        let quest = |id: u64, at, boss| MasterChange::Done(EntityId(id), at, boss);
        run.done.push(EntityId(325722));
        let first = "ee05ae0102b8e127be011600045af8040000000000081e0400ee06ae0301b4e1270c30a80de202a61210081e04001e";
        assert_eq!(told(&run, quest(325722, [852, 177, 1171], false), 3), first);
        run.done.push(EntityId(325720));
        let second = "ee05ae0102b8e127be0126101458f8040000000000081e0400ee06ae0401b0e1270c30dc0dce028c1310081e04001e";
        assert_eq!(
            told(&run, quest(325720, [878, 167, 1222], false), 4),
            second
        );
        run.phase = Phase::Pause(now, Duration::from_secs(30));
        let clock = Some((243.143_719_112_034_9, 273.143_719_112_034_9));
        let paused = master_changed(1, (&run, MasterChange::Pause), clock, (3, 65_543));
        let ended = "ee05ae0102b8e127be010608be02060856006069ac4c127140860100c0d25899646e40be0906081e0400ee06ae0303a4e12703a8e12703ace12703b0e12703b4e12704001e";
        assert_eq!(service(&paused), ended);
        run.phase = Phase::Over(now, wave);
        let over = "ee06ae0301b8e1270c30800de202f01210\
                    0c208e80081e04001e";
        assert_eq!(told(&run, MasterChange::Over, 3), over);
    }

    /// The end of a run won, as recorded in Uber 12's: its rewards granted where its console stood,
    /// then its 0xC0 and its 0x180 byte for byte, where a lost one's changes its start alone.
    #[test]
    fn won_run_as_recorded() {
        let mut run = run();
        run.phase = Phase::Over(Instant::now(), Duration::from_secs(300));
        assert_eq!(master_turned(&run, None).len(), 1);
        run.won = true;
        let frame = master_turned(&run, None);
        assert_eq!(frame.len(), 2);
        let update = frame[1].field(1).and_then(|f| f.value.as_bytes());
        let update: String = (update.unwrap().iter())
            .map(|byte| format!("{byte:02x}"))
            .collect();
        for part in ["c001021e", "0809706f692f7265645f7810021e"] {
            assert!(update.contains(part), "{update}");
        }
    }

    /// The run's own quest and its listing read back: its quests by shape and a wave's time.
    #[test]
    fn master_reads_back() {
        let run = run();
        let row = libretrv_world::five_star::FiveStarData::builtin();
        let row = row.kind("uplands").unwrap();
        let spawn = master_spawn(&run, row, None);
        assert_eq!(spawn.type_id, wire::WorldSpawnEntity::TYPE_ID);
        let listed = service(&master_listed(1, &run, None));
        // Its six quests of f3 and its limit of f6, as in the recorded listing of a run never
        // begun.
        let quests = "be03ae0600040651f8040000000000100a1e140652f804000000000010081e";
        assert!(listed.contains(quests), "{listed}");
        assert!(listed.ends_with("660000000000005e401e04001e"), "{listed}");
    }
}
