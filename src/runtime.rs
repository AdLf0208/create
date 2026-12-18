//! Pure kinetic model for Create's interop surface (0.1.0 source, 0.1.1 solver).
//!
//! No game access: the four published values come either from one standalone source block (the
//! 0.1.0 path) or from a bounded solve over a supplied block-id/axis graph (0.1.1). The clamping,
//! the impact values and the exact published numbers come from the cached artefact (see `notes.md`).

/// The published network status of a kinetic component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkStatus {
    /// Rotation is being produced and the network is within its stress capacity.
    Generated,
    /// No generator is connected, so no rotation is produced.
    Idle,
    /// A generator is connected, but the connected consumers exceed its capacity.
    Overstressed,
}

impl NetworkStatus {
    /// The string Create publishes under `NetworkStatus` in a block entity's saved NBT.
    ///
    /// This is the exact spelling a dependent add-on parses (architecture §4.4), so it lives
    /// in the pure model where it is unit-tested rather than in the glue.
    #[must_use]
    pub fn as_published(self) -> &'static str {
        match self {
            Self::Generated => "Running",
            Self::Idle => "Idle",
            Self::Overstressed => "Overstressed",
        }
    }
}

/// The four values an add-on reads from a neighbouring Create block entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KineticState {
    /// Rotation speed in RPM, clamped to `0..=MAX_SPEED`.
    pub speed: i32,
    /// Stress capacity in SU, clamped to `0..=MOTOR_CAPACITY`.
    pub capacity: i64,
    /// Stress on a standalone source: always zero (no consumers in this slice).
    pub stress: i64,
    /// `Generated` while spinning, `Idle` at zero speed.
    pub status: NetworkStatus,
}

/// The artefact's declared speed ceiling (Create's 256 RPM maximum).
pub const MAX_SPEED: i32 = 256;
/// The artefact's canonical source speed, from `create.ponder.shared.rpm16_source`.
pub const DEFAULT_SPEED: i32 = 16;
/// The creative motor's declared stress capacity in SU.
pub const MOTOR_CAPACITY: i64 = 16384;

/// The state a standalone source publishes from its configured speed and declared capacity.
///
/// Speed is clamped to `0..=MAX_SPEED` and capacity to `0..=MOTOR_CAPACITY`; a source with no
/// consumers carries no stress and is idle at zero speed. No solver and no network lookup.
#[must_use]
pub fn source_state(configured_speed: i32, capacity: i64) -> KineticState {
    let speed = configured_speed.clamp(0, MAX_SPEED);
    KineticState {
        status: if speed > 0 {
            NetworkStatus::Generated
        } else {
            NetworkStatus::Idle
        },
        speed,
        capacity: capacity.clamp(0, MOTOR_CAPACITY),
        stress: 0,
    }
}

/// A block position in the solver: x, y, z.
pub type Pos = [i32; 3];

/// The six unit steps the solver walks between neighbouring blocks.
const NEIGHBOURS: [Pos; 6] = [
    [1, 0, 0],
    [-1, 0, 0],
    [0, 1, 0],
    [0, -1, 0],
    [0, 0, 1],
    [0, 0, -1],
];

/// Bound on one solved component, from the artefact's `MAX_NODES` (architecture §3.1).
pub const MAX_NODES: usize = 4096;

/// The axis a kinetic block rotates around.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// The x axis (east/west).
    X,
    /// The y axis (up/down).
    Y,
    /// The z axis (north/south).
    Z,
}

impl Axis {
    /// Read an `axis` block property (`x`, `y` or `z`).
    #[must_use]
    pub fn from_property(value: &str) -> Option<Self> {
        match value {
            "x" => Some(Self::X),
            "y" => Some(Self::Y),
            "z" => Some(Self::Z),
            _ => None,
        }
    }

    /// Read a `facing` block property as the axis it points along.
    #[must_use]
    pub fn from_facing(value: &str) -> Option<Self> {
        match value {
            "east" | "west" => Some(Self::X),
            "up" | "down" => Some(Self::Y),
            "north" | "south" => Some(Self::Z),
            _ => None,
        }
    }

    /// The two faces of a shaft on this axis that carry rotation.
    #[must_use]
    pub fn ports(self) -> [Pos; 2] {
        match self {
            Self::X => [[1, 0, 0], [-1, 0, 0]],
            Self::Y => [[0, 1, 0], [0, -1, 0]],
            Self::Z => [[0, 0, 1], [0, 0, -1]],
        }
    }
}

/// The kinetic role of a recognised Create block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KineticKind {
    /// A rotation generator with a configured speed and a stress capacity.
    Motor { speed: i32, capacity: i64 },
    /// A pure transmission block.
    Shaft,
    /// A cogwheel; large cogs accept the 2:1 meshing rule in later slices.
    Cog { large: bool },
    /// A stress consumer (the mechanical press in this slice).
    Press,
}

impl KineticKind {
    /// Stress impact in SU at the artefact's canonical 16 RPM base speed.
    #[must_use]
    pub fn impact(self) -> i64 {
        match self {
            Self::Press => 8,
            Self::Motor { .. } | Self::Shaft | Self::Cog { .. } => 0,
        }
    }
}

/// One block in a kinetic network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KineticNode {
    /// The block's position.
    pub pos: Pos,
    /// The axis it rotates around.
    pub axis: Axis,
    /// What the block does in the network.
    pub kind: KineticKind,
}

/// Recognise the Create block ids this slice can solve into a node.
///
/// `axis_prop` comes from the `axis` block property of shafts and cogs, `facing_prop` from the
/// `facing` property of motors and presses. An unknown id yields `None`: such a block is invisible
/// to the network, which is the artefact's own `owns()` rule (architecture §3.2).
#[must_use]
pub fn node_from_state(
    pos: Pos,
    id: &str,
    axis_prop: &str,
    facing_prop: &str,
    motor_speed: i32,
) -> Option<KineticNode> {
    let (axis, kind) = match id {
        "create:shaft" | "create:encased_shaft" => {
            (Axis::from_property(axis_prop)?, KineticKind::Shaft)
        }
        "create:cogwheel" => (
            Axis::from_property(axis_prop)?,
            KineticKind::Cog { large: false },
        ),
        "create:large_cogwheel" => (
            Axis::from_property(axis_prop)?,
            KineticKind::Cog { large: true },
        ),
        "create:creative_motor" => (
            Axis::from_facing(facing_prop)?,
            KineticKind::Motor {
                speed: motor_speed.clamp(0, MAX_SPEED),
                capacity: MOTOR_CAPACITY,
            },
        ),
        "create:mechanical_press" => (Axis::from_facing(facing_prop)?, KineticKind::Press),
        _ => return None,
    };
    Some(KineticNode { pos, axis, kind })
}

/// Whether a node carries rotation across the face in `delta`.
fn carries(node: KineticNode, delta: Pos) -> bool {
    match node.kind {
        // A press accepts input on any face it is touched from. This is the slice-2
        // simplification of Create's oriented consumer; it is recorded in notes.md.
        KineticKind::Press => true,
        _ => node.axis.ports().contains(&delta),
    }
}

/// Solve the connected component containing `start` into the four published values.
///
/// The graph is supplied by the caller (the game reads block ids, states and the generator's
/// saved speed). This function never touches game state. Speed is the fastest connected
/// generator, capacity is its declared capacity, and stress is the sum of connected consumer
/// impacts scaled by `|speed| / 16` — Create publishes a press as 8 SU at its canonical 16 RPM.
#[must_use]
pub fn solve(start: Pos, lookup: impl Fn(Pos) -> Option<KineticNode>) -> KineticState {
    solve_network(start, lookup).0
}

/// Solve a component and also return every position in it, so the caller can publish the
/// result into each block's own saved data. The order is breadth-first from `start`.
#[must_use]
pub fn solve_network(
    start: Pos,
    lookup: impl Fn(Pos) -> Option<KineticNode>,
) -> (KineticState, Vec<Pos>) {
    let idle = KineticState {
        speed: 0,
        capacity: 0,
        stress: 0,
        status: NetworkStatus::Idle,
    };
    if lookup(start).is_none() {
        return (idle, Vec::new());
    }
    let mut visited: Vec<Pos> = Vec::new();
    let mut queue = std::collections::VecDeque::new();
    visited.push(start);
    queue.push_back(start);
    let mut speed = 0;
    let mut capacity = 0_i64;
    let mut impact = 0_i64;

    while let Some(pos) = queue.pop_front() {
        let Some(node) = lookup(pos) else { continue };
        match node.kind {
            KineticKind::Motor {
                speed: rpm,
                capacity: cap,
            } => {
                speed = speed.max(rpm);
                capacity = cap;
            }
            kind => impact += kind.impact(),
        }
        for delta in NEIGHBOURS {
            if !carries(node, delta) {
                continue;
            }
            let next = [pos[0] + delta[0], pos[1] + delta[1], pos[2] + delta[2]];
            if visited.contains(&next) {
                continue;
            }
            let Some(neighbour) = lookup(next) else {
                continue;
            };
            if !carries(neighbour, [-delta[0], -delta[1], -delta[2]]) {
                continue;
            }
            if visited.len() >= MAX_NODES {
                break;
            }
            visited.push(next);
            queue.push_back(next);
        }
    }

    let stress = impact * i64::from(speed) / i64::from(DEFAULT_SPEED);
    let status = if speed == 0 {
        NetworkStatus::Idle
    } else if stress > capacity {
        NetworkStatus::Overstressed
    } else {
        NetworkStatus::Generated
    };
    (
        KineticState {
            speed,
            capacity,
            stress,
            status,
        },
        visited,
    )
}

/// The artefact's press cycle length (`PressingBehaviour.CYCLE = 240`).
pub const PRESS_CYCLE: i32 = 240;
/// The head strikes, and the item transforms, at `runningTicks == 120`.
pub const PRESS_STROKE: i32 = 120;
/// Divisor of the artefact's tick-speed curve (`512.0f`).
const PRESS_RATE_DIVISOR: f32 = 512.0;
/// The slowest and fastest head advance per server tick of that curve.
const PRESS_RATE_MIN: f32 = 1.0;
const PRESS_RATE_MAX: f32 = 60.0;

/// Head advance in `runningTicks` per server tick at a given speed.
///
/// Clean-room reading of `PressingBehaviour.getRunningTickSpeed()` in the cached artefact:
/// `0` when stopped, otherwise `(int) lerp(1, 60, clamp(|rpm| / 512, 0, 1))`. At the 16 RPM
/// canonical source speed the press advances 2 per tick and strikes after 60 ticks.
#[must_use]
pub fn press_tick_speed(rpm: i32) -> i32 {
    if rpm == 0 {
        return 0;
    }
    let fraction = (rpm.unsigned_abs() as f32 / PRESS_RATE_DIVISOR).clamp(0.0, 1.0);
    (PRESS_RATE_MIN + (PRESS_RATE_MAX - PRESS_RATE_MIN) * fraction) as i32
}

/// Server ticks until the head reaches its strike point, or `None` when unpowered.
#[must_use]
pub fn press_stroke_ticks(rpm: i32) -> Option<i32> {
    let rate = press_tick_speed(rpm);
    (rate > 0).then(|| (PRESS_STROKE + rate - 1) / rate)
}

/// One pressing recipe from the artefact's `data/create/recipe/pressing/*.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PressRecipe {
    /// The ingredient as declared by the artefact (an item tag).
    pub input: &'static str,
    /// The produced item id.
    pub output: &'static str,
}

/// The artefact's pressing recipes whose outputs are carried ids in this port.
pub const PRESS_RECIPES: [PressRecipe; 4] = [
    PressRecipe {
        input: "c:ingots/iron",
        output: "create:iron_sheet",
    },
    PressRecipe {
        input: "c:ingots/brass",
        output: "create:brass_sheet",
    },
    PressRecipe {
        input: "c:ingots/copper",
        output: "create:copper_sheet",
    },
    PressRecipe {
        input: "c:ingots/gold",
        output: "create:golden_sheet",
    },
];

/// Resolve an inserted item id to the artefact's declared pressing output.
///
/// Both the tag spelling from the recipe file and the concrete ingot id are accepted, so an
/// add-on that inserts either form gets the same sheet. An unknown input yields `None`.
#[must_use]
pub fn pressing_output(input: &str) -> Option<&'static str> {
    match input {
        "c:ingots/iron" | "minecraft:iron_ingot" => Some("create:iron_sheet"),
        "c:ingots/brass" | "create:brass_ingot" => Some("create:brass_sheet"),
        "c:ingots/copper" | "minecraft:copper_ingot" => Some("create:copper_sheet"),
        "c:ingots/gold" | "minecraft:gold_ingot" => Some("create:golden_sheet"),
        _ => None,
    }
}

/// The press's persistent transform state, stored in its block entity's saved data.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PressState {
    /// The item being pressed, or `None` once consumed.
    pub input: Option<String>,
    /// The sheet produced at the strike, or `None` before it.
    pub output: Option<String>,
    /// `runningTicks`, capped at the artefact's strike point.
    pub progress: i32,
}

impl PressState {
    /// A fresh state holding one input item, with an unstarted head.
    #[must_use]
    pub fn with_input(item: &str) -> Self {
        Self {
            input: Some(item.to_owned()),
            output: None,
            progress: 0,
        }
    }
}

/// Advance one press tick, consuming the input and publishing the output at the strike.
///
/// Returns whether the transform happened on this tick. An unpowered press, an empty press
/// or an input with no declared recipe leaves the state untouched.
#[must_use]
pub fn press_tick(state: &mut PressState, rpm: i32) -> bool {
    let Some(output) = state.input.as_deref().and_then(pressing_output) else {
        return false;
    };
    let rate = press_tick_speed(rpm);
    if rate == 0 {
        return false;
    }
    state.progress = (state.progress + rate).min(PRESS_STROKE);
    if state.progress >= PRESS_STROKE {
        state.output = Some(output.to_owned());
        state.input = None;
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_state_matches_the_motor_values() {
        let state = source_state(DEFAULT_SPEED, MOTOR_CAPACITY);
        assert_eq!(
            state,
            KineticState {
                speed: 16,
                capacity: 16384,
                stress: 0,
                status: NetworkStatus::Generated,
            }
        );
    }

    #[test]
    fn zero_speed_is_idle() {
        let state = source_state(0, MOTOR_CAPACITY);
        assert_eq!(state.speed, 0);
        assert_eq!(state.status, NetworkStatus::Idle);
    }

    #[test]
    fn capacity_is_clamped() {
        assert_eq!(source_state(DEFAULT_SPEED, 99_999).capacity, MOTOR_CAPACITY);
        assert_eq!(source_state(DEFAULT_SPEED, -5).capacity, 0);
        assert_eq!(
            source_state(MAX_SPEED + 50, MOTOR_CAPACITY).speed,
            MAX_SPEED
        );
    }

    #[test]
    fn a_standalone_source_has_no_stress() {
        assert_eq!(source_state(DEFAULT_SPEED, MOTOR_CAPACITY).stress, 0);
        assert_eq!(source_state(0, MOTOR_CAPACITY).stress, 0);
    }
}

/// Slice 2 (0.1.1): the kinetics engine. These are written before the solver exists.
#[cfg(test)]
mod solver_tests {
    use super::*;

    fn lookup(nodes: &[KineticNode]) -> impl Fn(Pos) -> Option<KineticNode> + '_ {
        move |p| nodes.iter().copied().find(|node| node.pos == p)
    }

    fn motor(pos: Pos, speed: i32, capacity: i64) -> KineticNode {
        KineticNode {
            pos,
            axis: Axis::X,
            kind: KineticKind::Motor { speed, capacity },
        }
    }

    fn shaft(pos: Pos) -> KineticNode {
        KineticNode {
            pos,
            axis: Axis::X,
            kind: KineticKind::Shaft,
        }
    }

    fn press(pos: Pos) -> KineticNode {
        KineticNode {
            pos,
            axis: Axis::X,
            kind: KineticKind::Press,
        }
    }

    #[test]
    fn solver_propagates_speed_from_motor_through_shaft_to_press() {
        let nodes = [
            motor([0, 0, 0], 16, 16384),
            shaft([1, 0, 0]),
            press([2, 0, 0]),
        ];
        assert_eq!(
            solve([1, 0, 0], lookup(&nodes)),
            KineticState {
                speed: 16,
                capacity: 16384,
                stress: 8,
                status: NetworkStatus::Generated,
            }
        );
    }

    #[test]
    fn unconnected_shaft_is_idle() {
        let nodes = [shaft([5, 0, 0])];
        assert_eq!(
            solve([5, 0, 0], lookup(&nodes)),
            KineticState {
                speed: 0,
                capacity: 0,
                stress: 0,
                status: NetworkStatus::Idle
            }
        );
    }

    #[test]
    fn stress_sums_every_connected_consumer() {
        let nodes = [
            motor([0, 0, 0], 16, 16384),
            shaft([1, 0, 0]),
            press([2, 0, 0]),
            press([-1, 0, 0]),
        ];
        assert_eq!(solve([1, 0, 0], lookup(&nodes)).stress, 16);
    }

    #[test]
    fn stress_scales_with_speed() {
        let nodes = [
            motor([0, 0, 0], 32, 16384),
            shaft([1, 0, 0]),
            press([2, 0, 0]),
        ];
        assert_eq!(solve([1, 0, 0], lookup(&nodes)).stress, 16);
    }

    #[test]
    fn overstressed_network_is_not_running() {
        let nodes = [motor([0, 0, 0], 16, 4), shaft([1, 0, 0]), press([2, 0, 0])];
        let state = solve([1, 0, 0], lookup(&nodes));
        assert_eq!(state.status, NetworkStatus::Overstressed);
        assert_eq!(
            state.speed, 16,
            "the theoretical speed is kept when overstressed"
        );
    }

    #[test]
    fn perpendicular_axes_do_not_connect() {
        let nodes = [
            motor([0, 0, 0], 16, 16384),
            KineticNode {
                pos: [1, 0, 0],
                axis: Axis::Y,
                kind: KineticKind::Shaft,
            },
            press([1, 1, 0]),
        ];
        assert_eq!(solve([1, 0, 0], lookup(&nodes)).status, NetworkStatus::Idle);
    }

    #[test]
    fn node_recognition_covers_the_five_kinetic_ids_and_refuses_unknowns() {
        assert_eq!(
            node_from_state([3, 4, 5], "create:shaft", "x", "", 0)
                .unwrap()
                .kind,
            KineticKind::Shaft
        );
        assert_eq!(
            node_from_state([3, 4, 5], "create:encased_shaft", "y", "", 0)
                .unwrap()
                .kind,
            KineticKind::Shaft
        );
        assert_eq!(
            node_from_state([3, 4, 5], "create:cogwheel", "z", "", 0)
                .unwrap()
                .kind,
            KineticKind::Cog { large: false }
        );
        assert_eq!(
            node_from_state([3, 4, 5], "create:large_cogwheel", "x", "", 0)
                .unwrap()
                .kind,
            KineticKind::Cog { large: true }
        );
        assert_eq!(
            node_from_state([3, 4, 5], "create:creative_motor", "", "east", 16)
                .unwrap()
                .kind,
            KineticKind::Motor {
                speed: 16,
                capacity: 16384
            }
        );
        assert_eq!(
            node_from_state([3, 4, 5], "create:mechanical_press", "", "west", 0)
                .unwrap()
                .kind,
            KineticKind::Press
        );
        assert!(node_from_state([3, 4, 5], "minecraft:stone", "x", "", 0).is_none());
    }

    #[test]
    fn axis_and_facing_properties_map_to_the_right_axis() {
        assert_eq!(
            node_from_state([0, 0, 0], "create:shaft", "z", "", 0)
                .unwrap()
                .axis,
            Axis::Z
        );
        assert_eq!(
            node_from_state([0, 0, 0], "create:creative_motor", "", "east", 16)
                .unwrap()
                .axis,
            Axis::X
        );
        assert_eq!(
            node_from_state([0, 0, 0], "create:mechanical_press", "", "north", 0)
                .unwrap()
                .axis,
            Axis::Z
        );
    }
}

/// Slice 4 (0.1.3): the dependent readout contract. Written before the
/// published status strings move into the pure model.
#[cfg(test)]
mod interop_contract_tests {
    use super::*;

    #[test]
    fn network_status_publishes_the_artefacts_strings() {
        // The strings a dependent add-on reads under `NetworkStatus` from a
        // neighbouring Create block entity's saved NBT (architecture §4.4).
        assert_eq!(NetworkStatus::Generated.as_published(), "Running");
        assert_eq!(NetworkStatus::Idle.as_published(), "Idle");
        assert_eq!(NetworkStatus::Overstressed.as_published(), "Overstressed");
    }
}

/// Slice 3 (0.1.2): the mechanical press as a working consumer. Written before
/// the press model exists; each test names the artefact value it pins.
#[cfg(test)]
mod press_tests {
    use super::*;

    #[test]
    fn press_tick_speed_matches_the_artefact_curve() {
        // PressingBehaviour.getRunningTickSpeed(): (int) lerp(1, 60, clamp(|rpm|/512, 0, 1)).
        assert_eq!(press_tick_speed(0), 0);
        assert_eq!(press_tick_speed(16), 2);
        assert_eq!(press_tick_speed(32), 4);
        assert_eq!(press_tick_speed(256), 30);
    }

    #[test]
    fn press_strikes_in_sixty_ticks_at_canonical_speed() {
        // The head strikes at runningTicks == 120; at 16 RPM it advances 2 per tick.
        assert_eq!(press_stroke_ticks(16), Some(60));
        assert_eq!(press_stroke_ticks(0), None);
    }

    #[test]
    fn unpowered_press_leaves_the_input_untouched() {
        let mut state = PressState::with_input("minecraft:iron_ingot");
        assert!(!press_tick(&mut state, 0));
        assert_eq!(state.input.as_deref(), Some("minecraft:iron_ingot"));
        assert_eq!(state.output, None);
        assert_eq!(state.progress, 0);
    }

    #[test]
    fn press_transform_consumes_input_and_yields_the_declared_sheet() {
        let mut state = PressState::with_input("minecraft:iron_ingot");
        let mut struck = false;
        for tick in 1..=60 {
            struck |= press_tick(&mut state, 16);
            if struck {
                assert_eq!(tick, 60, "the artefact strikes exactly at tick 60");
                break;
            }
        }
        assert!(struck, "a powered press must strike");
        assert_eq!(state.input, None, "the input is consumed");
        assert_eq!(state.output.as_deref(), Some("create:iron_sheet"));
    }

    #[test]
    fn a_non_recipe_input_is_never_transformed() {
        let mut state = PressState::with_input("minecraft:stone");
        for _ in 0..200 {
            assert!(!press_tick(&mut state, 16));
        }
        assert_eq!(state.input.as_deref(), Some("minecraft:stone"));
        assert_eq!(state.output, None);
    }

    #[test]
    fn press_recipe_outputs_are_the_carried_sheet_ids() {
        assert_eq!(
            pressing_output("minecraft:iron_ingot"),
            Some("create:iron_sheet")
        );
        assert_eq!(
            pressing_output("create:brass_ingot"),
            Some("create:brass_sheet")
        );
        assert_eq!(
            pressing_output("minecraft:copper_ingot"),
            Some("create:copper_sheet")
        );
        assert_eq!(
            pressing_output("minecraft:gold_ingot"),
            Some("create:golden_sheet")
        );
        assert_eq!(pressing_output("minecraft:stone"), None);
        assert_eq!(PRESS_RECIPES.len(), 4);
    }
}
