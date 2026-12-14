use crate::SystemId;
use std::any::TypeId;
use std::fmt;

/// A stage of the frame (named phases, as in Bevy).
///
/// Stages run strictly sequentially: all systems of stage N
/// finish before stage N+1 begins.
///
/// Standard order: Startup → First → PreUpdate → FixedUpdate → Update → PostUpdate → Last.
/// A `Custom` stage runs after `Last` until [`Scheduler::configure_stages`](crate::Scheduler::configure_stages)
/// or `insert_stage_before` / `insert_stage_after` give it a place.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StageLabel {
    /// Runs once on the first `run()`.
    Startup,
    /// The start of every frame (after `Startup` on the first).
    First,
    /// Input handling, fetching external data.
    PreUpdate,
    /// Fixed time step (physics, deterministic logic).
    /// With a [`FixedTime`](crate::FixedTime) resource in the world it runs as many times per
    /// frame as the accumulated time allows; without one, once per frame.
    FixedUpdate,
    /// Core game logic (movement, AI).
    Update,
    /// Post-processing: transforms, collisions, effects.
    PostUpdate,
    /// Final processing, statistics gathering.
    Last,
    /// User-defined stage with an arbitrary name.
    Custom(String),
}

impl StageLabel {
    /// Create a user-defined stage by name (alias for `StageLabel::Custom`).
    ///
    /// A short constructor for grouping systems::
    /// ```
    /// # use apex_scheduler::StageLabel;
    /// let sim = StageLabel::tag("simulation");
    /// assert_eq!(sim, StageLabel::Custom("simulation".into()));
    /// ```
    pub fn tag(name: impl Into<String>) -> Self {
        StageLabel::Custom(name.into())
    }

    /// All standard stages in execution order.
    pub fn standard_order() -> &'static [StageLabel] {
        &[
            StageLabel::Startup,
            StageLabel::First,
            StageLabel::PreUpdate,
            StageLabel::FixedUpdate,
            StageLabel::Update,
            StageLabel::PostUpdate,
            StageLabel::Last,
        ]
    }

    /// Stage priority for sorting (lower = earlier).
    pub fn priority(&self) -> u8 {
        match self {
            StageLabel::Startup => 0,
            StageLabel::First => 1,
            StageLabel::PreUpdate => 2,
            StageLabel::FixedUpdate => 3,
            StageLabel::Update => 4,
            StageLabel::PostUpdate => 5,
            StageLabel::Last => 6,
            StageLabel::Custom(_) => 7,
        }
    }
}

impl fmt::Display for StageLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StageLabel::Startup => write!(f, "Startup"),
            StageLabel::First => write!(f, "First"),
            StageLabel::PreUpdate => write!(f, "PreUpdate"),
            StageLabel::FixedUpdate => write!(f, "FixedUpdate"),
            StageLabel::Update => write!(f, "Update"),
            StageLabel::PostUpdate => write!(f, "PostUpdate"),
            StageLabel::Last => write!(f, "Last"),
            StageLabel::Custom(name) => write!(f, "Custom({})", name),
        }
    }
}

/// One group of a compiled plan: systems of one stage that may run at the same time.
///
/// The parallel systems within a group have no Read/Write conflicts
/// with each other (guaranteed by `Scheduler::compile`).
/// An exclusive system always runs alone in its group. A stage of the frame
/// ([`StageLabel`]) is one group or several; see `Scheduler::stages`.
#[derive(Debug, Clone)]
pub struct Stage {
    /// Label of the stage this group belongs to.
    pub label: StageLabel,
    /// The systems of the group, in plan order.
    pub system_ids: Vec<SystemId>,
    /// True if all systems of this Stage are conflict-free ParSystems.
    /// False if at least one Sequential system is present.
    pub(crate) all_parallel: bool,
    /// TypeIds of events the systems of this Stage may emit.
    /// After the Stage runs, a per-Stage flush of exactly these types is invoked.
    pub(crate) emit_event_types: Vec<TypeId>,
    /// The Stage holds an exclusive system (`&mut World`, no access descriptor): it may
    /// emit any event type, so after the Stage ALL event queues are flushed (ADR-023).
    pub(crate) flush_all_events: bool,
}

impl Stage {
    /// Creates a group of `system_ids` in stage `label`; `all_parallel` says whether they are
    /// all conflict-free parallel systems. The scheduler builds its groups itself.
    pub(crate) fn new(label: StageLabel, system_ids: Vec<SystemId>, all_parallel: bool) -> Self {
        Self {
            label,
            system_ids,
            all_parallel,
            emit_event_types: Vec::new(),
            flush_all_events: false,
        }
    }

    /// Whether the group can run on several threads: all its systems are parallel and there
    /// are at least two.
    pub fn is_parallelizable(&self) -> bool {
        self.all_parallel && self.system_ids.len() > 1
    }

    /// Returns `true` if the group was compiled in parallel mode
    /// (all systems within are parallel systems without access conflicts), even with one system.
    pub fn is_parallel(&self) -> bool {
        self.all_parallel
    }

    /// The number of systems in the group.
    pub fn system_count(&self) -> usize {
        self.system_ids.len()
    }
}
