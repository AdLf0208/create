//! Game-side glue for Create's interop surface (0.1.0).
//!
//! The motor's saved compound holds its configured `Speed` and the published `Capacity`, `Stress`
//! and `NetworkStatus`. Every server tick rebuilds the pure [`source_state`] from the saved speed
//! and writes the four fields back — the same NBT shape an add-on reads from a neighbour with
//! `native_with_mod_block_entity`. A standalone source has no consumers, so after the first tick the
//! payload is stable and the block answers `Unchanged` (an idle motor does not dirty its chunk).
//!
//! No network solver, no propagation, no cross-mod Rust symbol: those are 0.1.1.

use mod_api::{
    BlockEntityTickEvent, BlockEntityTickReply, Command, CommandArgumentValue, CommandInvocation,
    Compound, DimensionKey, Flow, Host, LevelRef, RegisterCommandsEvent, RunModCommandEvent,
    ServerHost, Tag, Text,
};

use crate::runtime::{
    DEFAULT_SPEED, KineticNode, KineticState, MOTOR_CAPACITY, NetworkStatus, Pos, PressState,
    node_from_state, press_tick, solve_network, source_state,
};
use crate::{MOTOR, PRESS};

/// published NBT keys — the exact shape add-ons consume (architecture doc §2.4).
const SPEED: &str = "Speed";
const CAPACITY: &str = "Capacity";
const STRESS: &str = "Stress";
const STATUS: &str = "NetworkStatus";
/// The press's own transform state, persisted beside the four published fields.
const INPUT: &str = "InputItem";
const OUTPUT: &str = "OutputItem";
const PROGRESS: &str = "PressProgress";

/// The status strings a Create network publishes.
const RUNNING: &str = "Running";
const IDLE: &str = "Idle";
const OVERSTRESSED: &str = "Overstressed";

/// A newly placed motor starts at the artefact's canonical source speed; the first tick
/// publishes `Generated`/`Running` and the rest of the fields.
pub(crate) fn initial_data() -> Compound {
    let mut data = Compound::new();
    put_f32(&mut data, SPEED, DEFAULT_SPEED as f32);
    write_fields(&mut data, DEFAULT_SPEED);
    data
}

/// The four fields of an idle transmission block before the first network solve.
pub(crate) fn idle_data() -> Compound {
    let mut data = Compound::new();
    write_published(&mut data, source_state(0, 0));
    data
}

/// A newly placed press: unpowered, empty, and with an unstarted head.
pub(crate) fn initial_press_data() -> Compound {
    let mut data = idle_data();
    put_string(&mut data, INPUT, "");
    put_string(&mut data, OUTPUT, "");
    put_int(&mut data, PROGRESS, 0);
    data
}

/// Read one press tick: the speed is the one the solver published into this block's own NBT
/// (mechanism 2 — the same world/data feed an add-on reads from a neighbouring block).
pub(crate) fn on_press_tick(event: &mut BlockEntityTickEvent<'_>) {
    let saved = event.entity.nbt.clone();
    let speed = read_i64(&saved, SPEED).unwrap_or(0) as i32;
    let mut state = PressState {
        input: read_string(&saved, INPUT).filter(|s| !s.is_empty()),
        output: read_string(&saved, OUTPUT).filter(|s| !s.is_empty()),
        progress: read_i64(&saved, PROGRESS).unwrap_or(0) as i32,
    };
    let before = state.clone();
    // The bool marks the strike; progress changes are detected by comparing the state.
    let _ = press_tick(&mut state, speed);
    if state == before {
        *event.reply = BlockEntityTickReply::Unchanged;
        return;
    }
    let mut data = saved;
    put_string(&mut data, INPUT, state.input.as_deref().unwrap_or(""));
    put_string(&mut data, OUTPUT, state.output.as_deref().unwrap_or(""));
    put_int(&mut data, PROGRESS, state.progress);
    event.entity.nbt = data;
}

/// The four published fields plus the press transform state, for the client snapshot.
pub(crate) fn press_published_fields(nbt: &Compound) -> Compound {
    let mut tag = published_fields(nbt);
    for key in [INPUT, OUTPUT, PROGRESS] {
        if let Some(value) = field(nbt, key) {
            tag.insert(key.into(), value.clone());
        }
    }
    tag
}

/// One tick: derive the four fields from the saved speed and write them back in place.
pub(crate) fn on_block_entity_tick(event: &mut BlockEntityTickEvent<'_>) {
    let saved = event.entity.nbt.clone();
    let speed = read_f32(&saved, SPEED).unwrap_or(DEFAULT_SPEED as f32);
    let speed_i32 = speed.round() as i32;
    let mut data = saved;
    write_fields(&mut data, speed_i32);
    if data != event.entity.nbt {
        event.entity.nbt = data;
    } else {
        *event.reply = BlockEntityTickReply::Unchanged;
    }
}

/// The four published fields, as a standalone client snapshot and for the command readout.
pub(crate) fn published_fields(nbt: &Compound) -> Compound {
    let mut tag = Compound::new();
    for key in [SPEED, CAPACITY, STRESS, STATUS] {
        if let Some(value) = field(nbt, key) {
            tag.insert(key.into(), value.clone());
        }
    }
    tag
}

/// Read a compound field by its UTF-8 key (`Compound` is keyed by UTF-16 `JavaString`).
fn field<'a>(data: &'a Compound, key: &str) -> Option<&'a Tag> {
    data.iter()
        .find(|(name, _)| name.to_string_lossy() == key)
        .map(|(_, value)| value)
}

/// Compute and store the four values from a configured speed (the pure model's contract).
fn write_fields(data: &mut Compound, configured_speed: i32) {
    write_published(data, source_state(configured_speed, MOTOR_CAPACITY));
}

/// Store a solved state in the four published NBT fields — the shape an add-on reads.
fn write_published(data: &mut Compound, state: KineticState) {
    put_f32(data, SPEED, state.speed as f32);
    put_f32(data, CAPACITY, state.capacity as f32);
    put_f32(data, STRESS, state.stress as f32);
    data.insert(STATUS.into(), Tag::String(status_name(state.status).into()));
}

/// The published status string for a solved state.
fn status_name(status: NetworkStatus) -> &'static str {
    match status {
        NetworkStatus::Generated => RUNNING,
        NetworkStatus::Idle => IDLE,
        NetworkStatus::Overstressed => OVERSTRESSED,
    }
}

/// NBT stores an f32 as its raw IEEE-754 bits (`Tag::Float(u32)`).
fn put_f32(data: &mut Compound, key: &str, value: f32) {
    data.insert(key.into(), Tag::Float(value.to_bits()));
}

fn read_f32(data: &Compound, key: &str) -> Option<f32> {
    match field(data, key) {
        Some(Tag::Float(bits)) => Some(f32::from_bits(*bits)),
        _ => None,
    }
}

fn read_i64(data: &Compound, key: &str) -> Option<i64> {
    match field(data, key) {
        Some(Tag::Float(bits)) => Some(f32::from_bits(*bits) as i64),
        Some(Tag::Long(value)) => Some(*value),
        Some(Tag::Int(value)) => Some(i64::from(*value)),
        _ => None,
    }
}

fn read_status(data: &Compound) -> String {
    match field(data, STATUS) {
        Some(Tag::String(text)) => text.to_string_lossy(),
        _ => IDLE.to_owned(),
    }
}

/// Store a UTF-8 string field (`Compound` is keyed by UTF-16 `JavaString`).
fn put_string(data: &mut Compound, key: &str, value: &str) {
    data.insert(key.into(), Tag::String(value.into()));
}

fn read_string(data: &Compound, key: &str) -> Option<String> {
    match field(data, key) {
        Some(Tag::String(text)) => Some(text.to_string_lossy()),
        _ => None,
    }
}

fn put_int(data: &mut Compound, key: &str, value: i32) {
    data.insert(key.into(), Tag::Int(value));
}

pub(crate) fn warn_refused(error: impl std::fmt::Display) {
    eprintln!(
        "Create: the motor block-entity part was refused: {error} -- the readout will not run"
    );
}

/// `/create source <pos>`, `/create network <pos>` and the press's load/readout pair.
pub(crate) fn on_register_commands(event: &mut RegisterCommandsEvent<'_>) {
    event
        .commands
        .push(Command::new("create source <pos:block_pos>"));
    event
        .commands
        .push(Command::new("create network <pos:block_pos>"));
    event
        .commands
        .push(Command::new("create press load <pos:block_pos> <item:id>"));
    event
        .commands
        .push(Command::new("create press <pos:block_pos>"));
}

/// Reply lines are parsed by `tools/e2e.sh`; the prefix names this mod's readout.
fn reply(host: &mut dyn ServerHost, line: &str) {
    let _ = host.commands().feedback(Text::literal(line));
}

pub(crate) fn on_run_mod_command(
    host: &mut dyn ServerHost,
    event: &mut RunModCommandEvent<'_>,
) -> Flow {
    let invocation = event.command;
    let mut literals = invocation.literals.iter().map(String::as_str);
    let sub = match (literals.next(), literals.next()) {
        (Some("create"), Some(sub)) => sub,
        _ => return Flow::Continue,
    };
    match sub {
        "source" => source_readout(host, invocation),
        "network" => network_readout(host, invocation),
        "press" => match literals.next() {
            Some("load") => press_load(host, invocation),
            Some(_) => Flow::Continue,
            None => press_readout(host, invocation),
        },
        _ => Flow::Continue,
    }
}

/// The 0.1.0 standalone-source readout, unchanged in shape.
fn source_readout(host: &mut dyn ServerHost, invocation: &CommandInvocation) -> Flow {
    let Some(pos) = block_pos(invocation, "pos") else {
        reply(
            host,
            "CREATE_SOURCE refused: usage /create source <x> <y> <z>",
        );
        return Flow::Cancel;
    };
    let Some(level) = level(host, &invocation.dimension) else {
        reply(host, "CREATE_SOURCE refused: dimension not loaded");
        return Flow::Cancel;
    };
    let Some(block) = level.block(&*host, pos) else {
        reply(host, "CREATE_SOURCE refused: position not loaded");
        return Flow::Cancel;
    };
    if block.id(&*host) != MOTOR {
        reply(
            host,
            &format!("CREATE_SOURCE refused: no Create block entity at {pos:?}"),
        );
        return Flow::Cancel;
    }
    let Some(entity) = host.block_entity(level, pos) else {
        reply(
            host,
            "CREATE_SOURCE refused: no block entity at that position",
        );
        return Flow::Cancel;
    };
    let data = entity.data(&*host).unwrap_or_default();
    let speed = read_i64(&data, SPEED).unwrap_or(0);
    let capacity = read_i64(&data, CAPACITY).unwrap_or(0);
    let stress = read_i64(&data, STRESS).unwrap_or(0);
    let status = read_status(&data);
    reply(
        host,
        &format!(
            "CREATE_SOURCE x={} y={} z={} speed={speed} capacity={capacity} stress={stress} status={status}",
            pos[0], pos[1], pos[2]
        ),
    );
    Flow::Cancel
}

/// The 0.1.1 connected-network readout. The graph is read from world block ids and states,
/// and the solved values are published into the saved data of every node in the component.
fn network_readout(host: &mut dyn ServerHost, invocation: &CommandInvocation) -> Flow {
    let Some(pos) = block_pos(invocation, "pos") else {
        reply(
            host,
            "CREATE_NETWORK refused: usage /create network <x> <y> <z>",
        );
        return Flow::Cancel;
    };
    let Some(level) = level(host, &invocation.dimension) else {
        reply(host, "CREATE_NETWORK refused: dimension not loaded");
        return Flow::Cancel;
    };
    if level.block(&*host, pos).is_none() {
        reply(host, "CREATE_NETWORK refused: position not loaded");
        return Flow::Cancel;
    }

    let (state, nodes) = {
        let h: &dyn Host = &*host;
        let lookup = |p: Pos| -> Option<KineticNode> {
            let block = level.block(h, p)?;
            let id = block.id(h);
            let axis_prop = level.block_property(h, p, "axis").unwrap_or_default();
            let facing_prop = level.block_property(h, p, "facing").unwrap_or_default();
            let motor_speed = if id == MOTOR {
                h.block_entity(level, p)
                    .and_then(|entity| entity.data(h))
                    .and_then(|data| read_i64(&data, SPEED))
                    .unwrap_or(i64::from(DEFAULT_SPEED)) as i32
            } else {
                DEFAULT_SPEED
            };
            node_from_state(p, &id, &axis_prop, &facing_prop, motor_speed)
        };
        solve_network(pos, lookup)
    };

    for node_pos in &nodes {
        if let Some(entity) = host.block_entity(level, *node_pos) {
            let mut data = Compound::new();
            write_published(&mut data, state);
            let _ = entity.merge_data(host, data);
        }
    }

    reply(
        host,
        &format!(
            "CREATE_NETWORK x={} y={} z={} speed={} stress={} capacity={} status={}",
            pos[0],
            pos[1],
            pos[2],
            state.speed,
            state.stress,
            state.capacity,
            status_name(state.status)
        ),
    );

    // Read a neighbour's published fields back through the same world/data path an add-on
    // uses — the cross-mod demonstration stays inside this port's parsed readout.
    let published = host
        .block_entity(level, pos)
        .and_then(|entity| entity.data(&*host))
        .unwrap_or_default();
    reply(
        host,
        &format!(
            "CREATE_NETWORK published x={} y={} z={} speed={} stress={} capacity={} status={}",
            pos[0],
            pos[1],
            pos[2],
            read_i64(&published, SPEED).unwrap_or(0),
            read_i64(&published, STRESS).unwrap_or(0),
            read_i64(&published, CAPACITY).unwrap_or(0),
            read_status(&published)
        ),
    );
    Flow::Cancel
}

/// `/create press load <pos> <item>` — put one item in the press's input slot.
fn press_load(host: &mut dyn ServerHost, invocation: &CommandInvocation) -> Flow {
    let Some(pos) = block_pos(invocation, "pos") else {
        reply(
            host,
            "CREATE_PRESS refused: usage /create press load <pos> <item>",
        );
        return Flow::Cancel;
    };
    let Some(level) = level(host, &invocation.dimension) else {
        reply(host, "CREATE_PRESS refused: dimension not loaded");
        return Flow::Cancel;
    };
    let Some(block) = level.block(&*host, pos) else {
        reply(host, "CREATE_PRESS refused: position not loaded");
        return Flow::Cancel;
    };
    if block.id(&*host) != PRESS {
        reply(host, &format!("CREATE_PRESS refused: no press at {pos:?}"));
        return Flow::Cancel;
    }
    let Some(CommandArgumentValue::String(item)) = invocation.argument("item") else {
        reply(host, "CREATE_PRESS refused: item id not understood");
        return Flow::Cancel;
    };
    let Some(entity) = host.block_entity(level, pos) else {
        reply(
            host,
            "CREATE_PRESS refused: no block entity at that position",
        );
        return Flow::Cancel;
    };
    let mut data = Compound::new();
    put_string(&mut data, INPUT, item);
    put_string(&mut data, OUTPUT, "");
    put_int(&mut data, PROGRESS, 0);
    let _ = entity.merge_data(host, data);
    reply(
        host,
        &format!(
            "CREATE_PRESS load x={} y={} z={} input={item}",
            pos[0], pos[1], pos[2]
        ),
    );
    Flow::Cancel
}

/// `/create press <pos>` — the parsed transform readout. `neighbour_speed` is read straight
/// from an adjacent block entity's published NBT (mechanism 2), not from a Rust symbol.
fn press_readout(host: &mut dyn ServerHost, invocation: &CommandInvocation) -> Flow {
    let Some(pos) = block_pos(invocation, "pos") else {
        reply(host, "CREATE_PRESS refused: usage /create press <pos>");
        return Flow::Cancel;
    };
    let Some(level) = level(host, &invocation.dimension) else {
        reply(host, "CREATE_PRESS refused: dimension not loaded");
        return Flow::Cancel;
    };
    let Some(block) = level.block(&*host, pos) else {
        reply(host, "CREATE_PRESS refused: position not loaded");
        return Flow::Cancel;
    };
    if block.id(&*host) != PRESS {
        reply(host, &format!("CREATE_PRESS refused: no press at {pos:?}"));
        return Flow::Cancel;
    }
    let Some(entity) = host.block_entity(level, pos) else {
        reply(
            host,
            "CREATE_PRESS refused: no block entity at that position",
        );
        return Flow::Cancel;
    };
    let data = entity.data(&*host).unwrap_or_default();
    let speed = read_i64(&data, SPEED).unwrap_or(0);
    let input = read_string(&data, INPUT).unwrap_or_default();
    let output = read_string(&data, OUTPUT).unwrap_or_default();
    let progress = read_i64(&data, PROGRESS).unwrap_or(0);

    let mut neighbour_speed = 0_i64;
    let h: &dyn Host = &*host;
    for delta in [
        [1, 0, 0],
        [-1, 0, 0],
        [0, 1, 0],
        [0, -1, 0],
        [0, 0, 1],
        [0, 0, -1],
    ] {
        let next = [pos[0] + delta[0], pos[1] + delta[1], pos[2] + delta[2]];
        let published = h
            .block_entity(level, next)
            .and_then(|neighbour| neighbour.data(h));
        if let Some(published) = published {
            neighbour_speed = neighbour_speed.max(read_i64(&published, SPEED).unwrap_or(0));
        }
    }

    reply(
        host,
        &format!(
            "CREATE_PRESS x={} y={} z={} speed={speed} neighbour_speed={neighbour_speed} input={input} output={output} progress={progress}",
            pos[0], pos[1], pos[2]
        ),
    );
    Flow::Cancel
}

fn block_pos(invocation: &CommandInvocation, name: &str) -> Option<[i32; 3]> {
    match invocation.argument(name) {
        Some(CommandArgumentValue::BlockPos(pos)) => Some(*pos),
        _ => None,
    }
}

fn level(host: &dyn Host, dimension: &DimensionKey) -> Option<LevelRef> {
    dimension.id(host).and_then(|id| host.level(&id))
}
