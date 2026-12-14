//! The system scheduler of ApexForge_ECS: it decides when each system runs.
//!
//! A [`Scheduler`] holds systems, each in a stage of the frame ([`StageLabel`]). Every system
//! declares what it touches - components, resources and events - and from those declarations
//! the scheduler builds a plan. Within a stage a system that writes data runs before the systems
//! that read it, systems that write the same data run in the order they were added, and systems
//! that share nothing form groups that may run at the same time on several threads. An
//! exclusive system (`&mut World`) runs alone. Between two stages the commands of the stage that
//! ended are applied and its events are moved, so the next stage sees both.
//!
//! # Registering
//!
//! [`Scheduler::add_systems`] takes a stage and one system or a tuple of them:
//!
//! | Kind | Access | Written as |
//! |---|---|---|
//! | plain function | derived from its parameters (`Query`, `Res`, `EventReader`, ...) | `fn movement(q: Query<...>)` |
//! | [`AutoSystem`] | derived from its `Query`, `Resources` and `Events` types | the `system!` macro or a struct |
//! | exclusive | the whole `&mut World`; runs alone | `fn setup(world: &mut World)`, or [`seq`] |
//! | closure | an explicit [`AccessDescriptor`](Access) | [`par_access`], [`Scheduler::add_dynamic_system`] |
//!
//! [`IntoScheduleConfigs`] adds the order on top of the one the data implies: `.before(other)`,
//! `.after(other)` and `.chain()`. [`Scheduler::independent`] accepts either order for two systems
//! that each write what the other reads.
//!
//! Run conditions skip a system on some frames: [`SystemConfig::run_if`] takes a closure,
//! [`SystemConfig::run_if_cond`] a ready-made [`Condition`] from [`conditions`]. The [`states`]
//! module builds app states on conditions, and [`FixedTime`] runs `StageLabel::FixedUpdate` at a
//! fixed step.
//!
//! # Running
//!
//! [`Scheduler::compile`] (or [`Scheduler::compile_with_world`], which also learns the type names
//! for diagnostics) builds the plan and reports cycles and orders that cannot hold;
//! [`Scheduler::run`] runs one frame, compiling first when the plan is missing.
//! [`Scheduler::run_sequential`] runs everything on the calling thread. [`Scheduler::debug_plan`]
//! and [`Scheduler::debug_plan_verbose`] show the plan and why systems were split apart.
#![warn(missing_docs)]

// The scheduler is high-performance code with internal `unsafe` (ASD, SendPtr,
// rayon::scope). Some lints are relaxed on purpose (see the similar block in apex-core).
#![allow(
    clippy::missing_safety_doc,
    clippy::needless_range_loop,
    clippy::nonminimal_bool,
    clippy::question_mark,
    clippy::type_complexity,
    clippy::too_many_arguments,
    clippy::large_enum_variant
)]

pub mod conditions;
/// Event pipelines: explicit producer-to-consumer order for one event type.
pub mod pipeline;
/// Stage labels ([`StageLabel`]) and the groups of a compiled plan ([`Stage`]).
pub mod stage;

pub use config::{
    par, par_access, seq, sys, AutoMarker, ConfigMarker, ExclusiveMarker, FnSystemExt,
    FnSystemMarker, IntoScheduleConfigs, OrderTarget, ScheduleConfigs, ScheduleConfigsMarker,
    SystemConfig,
};
pub mod fixed;
pub use fixed::FixedTime;
pub mod states;
pub use states::{in_state, init_state, on_enter, on_exit, NextState, State, StateTransitions, States};

/// Prelude — the common scheduler API (`use apex_scheduler::prelude::*`).
///
/// The core ECS API is in `apex_core::prelude`; this adds scheduling:
/// `Scheduler`, stages, `add_systems` config (`sys`/`seq`/`par`/`par_access` +
/// `SystemConfig`), run conditions/states, and the fixed-timestep clock.
pub mod prelude {
    pub use crate::config::{
        par, par_access, seq, sys, FnSystemExt, IntoScheduleConfigs, OrderTarget,
        ScheduleConfigs, SystemConfig,
    };
    pub use crate::conditions::{
        any_with_component, every_n_frames, not, resource_added, resource_changed, resource_equals,
        resource_exists, resource_exists_and_changed, run_until,
    };
    pub use crate::fixed::FixedTime;
    pub use crate::stage::{Stage, StageLabel};
    pub use crate::Condition;
    pub use crate::states::{
        in_state, init_state, on_enter, on_exit, NextState, State, StateTransitions, States,
    };
    pub use crate::Scheduler;
    pub use crate::ParallelPolicy;
}

mod config;
use crate::config::SystemConfigKind;

// `impl Scheduler` is split across these modules (child modules see the crate
// root's private items). Each contributes one `impl Scheduler` block:
mod compile;
mod debug;
mod executor;
mod registration;

use apex_core::commands::Commands;
use apex_core::{
    system_param::WorldQuerySystemAccess, world::World,
    AccessDescriptor,
};
use apex_graph::Graph;
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;
use std::any::TypeId;
use thiserror::Error;
use thunderdome::Index;

// ── Main-world per-system profiler (`APEX_MAIN_PROF=1`) ────────────────────
//
// Mirror of the render `APEX_PROF`: the render world and extract have long had a breakdown,
// while main-world exclusive systems were only measured by ad-hoc wrappers in examples.
// Logs every ~2s: mean ms/call per system, sorted descending.

fn main_prof_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("APEX_MAIN_PROF").as_deref() == Ok("1"))
}

fn main_prof_record(name: &str, elapsed: std::time::Duration) {
    use std::sync::Mutex;
    use apex_core::clock::Instant;
    static ACC: Mutex<Vec<(String, f64, u32)>> = Mutex::new(Vec::new());
    static LAST_LOG: Mutex<Option<Instant>> = Mutex::new(None);

    let mut acc = ACC.lock().unwrap();
    let ms = elapsed.as_secs_f64() * 1000.0;
    if let Some(e) = acc.iter_mut().find(|(n, _, _)| n == name) {
        e.1 += ms;
        e.2 += 1;
    } else {
        acc.push((name.to_string(), ms, 1));
    }

    let mut last = LAST_LOG.lock().unwrap();
    if last.map(|t| t.elapsed().as_secs_f32() > 2.0).unwrap_or(true) {
        *last = Some(Instant::now());
        let mut rows: Vec<(String, f64)> = acc
            .iter()
            .map(|(n, sum, count)| (n.clone(), *sum / (*count).max(1) as f64))
            .collect();
        rows.sort_by(|a, b| b.1.total_cmp(&a.1));
        let line: String = rows
            .iter()
            .map(|(n, avg)| format!("{n} {avg:.2}"))
            .collect::<Vec<_>>()
            .join(" | ");
        log::info!("MAIN PROF (ms/call, avg ~2s): {line}");
        for e in acc.iter_mut() {
            e.1 = 0.0;
            e.2 = 0;
        }
    }
}

/// Every ~2s — a summary of the world's archetypes (CR-M4: live-row counter in the
/// `APEX_MAIN_PROF` report; growth in empty/archetypes signals fragmentation).
fn main_prof_world_stats(world: &apex_core::World) {
    use std::sync::Mutex;
    use apex_core::clock::Instant;
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if last.map(|t| t.elapsed().as_secs_f32() > 2.0).unwrap_or(true) {
        *last = Some(Instant::now());
        let s = world.archetype_stats();
        log::info!(
            "MAIN PROF world: archetypes={} (empty={}), rows={}, max_arch_rows={}, \
             mem={:.2} MiB (data={:.2} ticks={:.2} entities={:.2})",
            s.archetypes,
            s.empty_archetypes,
            s.total_rows,
            s.max_rows_in_archetype,
            s.total_bytes() as f64 / (1024.0 * 1024.0),
            s.component_bytes as f64 / (1024.0 * 1024.0),
            s.tick_bytes as f64 / (1024.0 * 1024.0),
            s.entity_bytes as f64 / (1024.0 * 1024.0),
        );
    }
}

pub use apex_core::system_param::{
    AutoSystem, Emit, EventAccessList, Listen, ResRead, ResWrite, ResourceAccessList,
};
pub use apex_core::world::SystemContext;
pub use apex_core::AccessDescriptor as Access;
pub use pipeline::{EventPipelineBuilder, PipelineRole, PipelineValidationError};
pub use stage::{Stage, StageLabel};

// ── ConflictKind ───────────────────────────────────────────────

/// The reason for a dependency between two systems in the graph.
///
/// Stored on the edges of the dependency graph, so that
/// [`Scheduler::debug_plan_verbose`] and [`Scheduler::conflicts_between`] can explain WHY
/// systems ended up in different groups.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConflictKind {
    /// An explicit order: `.before()`, `.after()`, `.chain()`, an event pipeline, or the
    /// deterministic order [`Scheduler::independent`] lays down.
    Explicit,
    /// Both write the same component or resource — a Write+Write conflict.
    ///
    /// Also used, with the name `<whole-world>`, when one of the systems reads the whole world
    /// (a `Ctx` parameter) and the other touches any data.
    WriteWrite {
        /// The type both systems write.
        component_name: &'static str,
    },
    /// One writes, the other reads — a Write+Read conflict; the writer runs first.
    WriteRead {
        /// The type one system writes and the other reads.
        component_name: &'static str,
        /// The [`SystemId`] value of the writer.
        writer_id: u32,
        /// The [`SystemId`] value of the reader.
        reader_id: u32,
    },
    /// Sequential barrier — an exclusive system with the full `&mut World`.
    SequentialBarrier,
    /// Two writers of the same event type.
    EventWriteWrite {
        /// The event type both systems write.
        event_name: &'static str,
    },
    /// A writer and a reader of the same event type; the writer runs first.
    EventWriteRead {
        /// The event type one system writes and the other reads.
        event_name: &'static str,
        /// The [`SystemId`] value of the writer.
        writer_id: u32,
        /// The [`SystemId`] value of the reader.
        reader_id: u32,
    },
    /// Both systems write components that the other reads
    /// (A writes Pos that B reads, B writes Vel that A reads).
    ///
    /// No order follows from the data, so compiling fails with
    /// [`SchedulerError::CircularDependency`] until an explicit order or
    /// [`Scheduler::independent`] picks one.
    BidirectionalWriteRead {
        /// The first system, as `system_<id>`.
        a_name: String,
        /// The second system, as `system_<id>`.
        b_name: String,
    },
    /// Two systems read the SAME event type. They are serialized because each
    /// event reader updates the event queue's shared cursor registry; running them
    /// in parallel would be a data race.
    SharedEventReaders {
        /// The event type both systems read.
        event_name: &'static str,
    },
}

impl std::fmt::Display for ConflictKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConflictKind::Explicit => write!(f, "explicit dependency"),
            ConflictKind::WriteWrite { component_name } => {
                write!(f, "Write+Write conflict on `{}`", component_name)
            }
            ConflictKind::WriteRead { component_name, .. } => {
                write!(f, "Write+Read conflict on `{}`", component_name)
            }
            ConflictKind::SequentialBarrier => write!(f, "sequential barrier (&mut World)"),
            ConflictKind::EventWriteWrite { event_name } => {
                write!(f, "Event Write+Write conflict on `{}`", event_name)
            }
            ConflictKind::EventWriteRead { event_name, .. } => {
                write!(f, "Event Write+Read conflict on `{}`", event_name)
            }
            ConflictKind::SharedEventReaders { event_name } => {
                write!(f, "shared EventReader cursor race on `{}`", event_name)
            }
            ConflictKind::BidirectionalWriteRead { a_name, b_name } => write!(
                f,
                "bidirectional Write+Read between `{}` and `{}`",
                a_name, b_name
            ),
        }
    }
}

// ── SchedulerError ─────────────────────────────────────────────

/// An error building the plan or resolving a system name.
#[derive(Debug, Error)]
pub enum SchedulerError {
    /// The dependency graph has a cycle, so no order satisfies every edge.
    #[error("{cycle_info}")]
    CircularDependency {
        /// A readable description: the pairs of systems ordered both ways, and a hint on how to
        /// order them.
        cycle_info: String,
    },
    /// No system is registered under this name (from `before`/`after`/`chain`/`independent`,
    /// or a name given to `.before()`/`.after()` and resolved at compile).
    #[error("System '{0}' not found")]
    SystemNotFound(String),
    /// An explicit ordering (`before`/`after`/`chain`/a pipeline) asks
    /// `earlier` to run before `later`, but `earlier`'s stage runs after `later`'s in the stage
    /// order (`configure_stages`, or the stage priority) — no plan can honour both.
    #[error("'{earlier}' is ordered before '{later}', but its stage {earlier_stage} runs after {later_stage}: move one of the systems to another stage, reorder the stages (configure_stages), or drop the ordering")]
    OrderingAgainstStages {
        /// The system ordered first.
        earlier: String,
        /// The system ordered second.
        later: String,
        /// The stage of `earlier`.
        earlier_stage: String,
        /// The stage of `later`, which runs before `earlier_stage`.
        later_stage: String,
    },
}

/// The id of a system within the [`Scheduler`] that registered it.
///
/// Ids are issued in registration order and never reused, so an id stays valid until its
/// system is removed. An id means nothing to another scheduler (see [`Scheduler::id`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct SystemId(pub u32);

// ── ConditionTree — composite run conditions ────────────

/// Condition tree: decides whether a system should run this frame.
///
/// Evaluated on the main thread **before** the stage runs.
/// Supports AND (all children true) and OR (at least one true).
///
/// # Composition
///
/// ```text
/// // AND — several run_if in a row:
/// s.run_if(cond_a).run_if(cond_b)        → And([Leaf(a), Leaf(b)])
///
/// // OR — via or_else:
/// s.or_else(cond_a).or_else(cond_b)      → Or([Leaf(a), Leaf(b)])
/// ```
///
/// # Evaluation
///
/// AND short-circuits: as soon as one condition is false, the rest are not checked.
/// OR short-circuits: as soon as one is true, the rest are not checked.
/// A condition that keeps a counter (`run_until`, `every_n_frames`) therefore counts the frames
/// it was CHECKED on: placed after a condition that was false, it is not checked and does not
/// advance. Put such a condition first when it must count every frame.
pub enum ConditionTree {
    /// A single condition.
    Leaf(Box<dyn Fn(&World) -> bool + Send + Sync>),
    /// Holds when every child holds; an empty `And` always holds.
    And(Vec<ConditionTree>),
    /// Holds when at least one child holds; an empty `Or` never holds.
    Or(Vec<ConditionTree>),
}

impl ConditionTree {
    /// True for the empty AND every system starts with: no condition to check.
    #[inline]
    pub(crate) fn is_always(&self) -> bool {
        matches!(self, ConditionTree::And(conds) if conds.is_empty())
    }

    /// Evaluate the condition tree for the given world.
    pub fn evaluate(&self, world: &World) -> bool {
        match self {
            ConditionTree::Leaf(f) => f(world),
            ConditionTree::And(conds) => conds.iter().all(|c| c.evaluate(world)),
            ConditionTree::Or(conds) => conds.iter().any(|c| c.evaluate(world)),
        }
    }

    /// Create a Leaf from a closure.
    pub fn leaf(f: impl Fn(&World) -> bool + Send + Sync + 'static) -> Self {
        ConditionTree::Leaf(Box::new(f))
    }
}

impl Default for ConditionTree {
    fn default() -> Self {
        ConditionTree::And(Vec::new())
    }
}

/// A boxed run-condition closure, the form a [`ConditionTree::Leaf`] stores.
pub type RunCondition = Box<dyn Fn(&World) -> bool + Send + Sync>;

// ── Condition Trait ────────────────────────────────────────────

/// A ready-made run condition that declares what it reads.
///
/// Pass one to [`SystemConfig::run_if_cond`]. Its [`access`](Self::access) is added to the
/// system's, so the scheduler orders the system like one that reads the same data. The
/// conditions of [`conditions`] implement it; a tuple of conditions is a condition that holds
/// when all of them do.
pub trait Condition: Send + Sync + 'static {
    /// Returns `true` when the system should run this frame.
    ///
    /// Called on the main thread before the system's group runs, through `&self`: a condition
    /// that counts keeps its counter in an atomic.
    fn check(&self, world: &World) -> bool;
    /// The data [`check`](Self::check) reads. The default declares nothing.
    fn access(&self) -> AccessDescriptor {
        AccessDescriptor::new()
    }
    /// Returns the condition that holds when this one does not.
    fn not(self) -> NotCondition<Self>
    where
        Self: Sized,
    {
        NotCondition(self)
    }
    /// Boxes the condition as a closure over the world, dropping its declared access.
    fn into_check_fn(self) -> Box<dyn Fn(&World) -> bool + Send + Sync>
    where
        Self: Sized,
    {
        Box::new(move |world: &World| self.check(world))
    }
}

/// A condition that holds when the inner one does not; made by [`Condition::not`] or
/// [`conditions::not`]. It declares the inner condition's access.
pub struct NotCondition<C: Condition>(pub C);

impl<C: Condition> Condition for NotCondition<C> {
    fn check(&self, world: &World) -> bool {
        !self.0.check(world)
    }
    fn access(&self) -> AccessDescriptor {
        self.0.access()
    }
}

macro_rules! impl_condition_tuple {
    ($($T:ident),+) => {
        impl<$($T: Condition),+> Condition for ($($T,)+) {
            #[allow(non_snake_case)]
            fn check(&self, world: &World) -> bool {
                let ($($T,)+) = self;
                $( if !$T.check(world) { return false; } )+
                true
            }
            #[allow(non_snake_case)]
            fn access(&self) -> AccessDescriptor {
                let ($($T,)+) = self;
                AccessDescriptor::new()
                    $( .merge(&$T.access()) )+
            }
        }
    };
}

impl_condition_tuple!(A);
impl_condition_tuple!(A, B);
impl_condition_tuple!(A, B, C);
impl_condition_tuple!(A, B, C, D);
impl_condition_tuple!(A, B, C, D, E);
impl_condition_tuple!(A, B, C, D, E, F);
impl_condition_tuple!(A, B, C, D, E, F, G);
impl_condition_tuple!(A, B, C, D, E, F, G, H);
impl_condition_tuple!(A, B, C, D, E, F, G, H, I);
impl_condition_tuple!(A, B, C, D, E, F, G, H, I, J);
impl_condition_tuple!(A, B, C, D, E, F, G, H, I, J, K);
impl_condition_tuple!(A, B, C, D, E, F, G, H, I, J, K, L);

// ── IntoConditionLeaf — internal dispatch trait ─────────────────

/// The boxed body of an exclusive system: a closure over the whole `&mut World`.
pub type SystemFn = Box<dyn FnMut(&mut World) + Send>;

// ── SendPtr ────────────────────────────────────────────────────

struct SendPtr<T: ?Sized>(*mut T);

// SAFETY: usage is strictly limited to run_hybrid_parallel where
// pointer uniqueness is guaranteed — each ptr comes from a unique index.
unsafe impl<T: ?Sized> Send for SendPtr<T> {}
unsafe impl<T: ?Sized> Sync for SendPtr<T> {}
impl<T: ?Sized> Clone for SendPtr<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: ?Sized> Copy for SendPtr<T> {}

// `SendPtr` is dereferenced directly at the ASD task site (`&mut *task.ptr.0`);
// the former `as_mut`/`as_ref` helpers were never called and were removed in the
// wave-4 dead-code pass.

/// A task for ASD (Adaptive Scope Distribution).
///
/// Holds a pointer to the system (`dyn ParSystem`), a pointer to the system's
/// archetype slice, and the row ranges this task must process.
/// Each task processes a subset of the system's entities.
///
/// If `chunk_ranges` is empty, the task processes all of the system's entities
/// (the whole SubWorld, unrestricted).
#[allow(dead_code)]
struct AsdTask {
    /// Pointer to the `dyn ParSystem` itself — NOT the enclosing `SystemDescriptor`.
    /// A single task forms `&mut *ptr`; the row-split tasks of one system run concurrently
    /// and form only `&*ptr` ([`ParSystem::run_split`]), so none holds a `&mut` another shares.
    ptr: SendPtr<dyn ParSystem>,
    /// One of several row-split tasks of its system: run through `run_split`.
    split: bool,
    /// Archetype indices for this task.
    /// If `chunk_ranges` is empty — all of the system's archetypes.
    /// Otherwise only those present in `chunk_ranges` (narrowed for 4-arch cases).
    arch_indices: SmallVec<[usize; 8]>,
    /// Row ranges that restrict the SubWorld:
    /// `(arch_idx, start, end)` — only these rows of the given archetypes.
    /// If empty — an unrestricted SubWorld (all of the system's entities).
    chunk_ranges: SmallVec<[(usize, usize, usize); 4]>,
    /// D8b: pointer to this system's private per-system `Commands` slot, set ONLY
    /// for single-task (per-system scope, `chunk_ranges` empty) tasks — a command-
    /// emitting system is never row-split, so the slot has a unique writer. Row-split
    /// (query-only) tasks carry `None` and use an inline buffer (they emit no
    /// commands). Applying slots in rank order gives deterministic command ordering.
    cmds: Option<SendPtr<Commands>>,
    /// D6: this system's per-system change-detection baseline (the tick at which the
    /// system last ran). Captured at task-build time on the main thread and applied to
    /// the task's `SystemContext` so `Changed<T>`/`Added<T>` see changes since the
    /// system itself last ran (Bevy parity), independent of stage grouping. `Tick` is
    /// `Copy`/`Send`, so carrying it into the rayon task is trivially sound.
    last_run: apex_core::Tick,
}

unsafe impl Send for AsdTask {}
unsafe impl Sync for AsdTask {}

/// Per-system dispatch info collected once per parallel stage (Sh1: pooled in a
/// Scheduler scratch buffer, reused across frames). Holds the system's `sys_id`
/// rather than a clone of its archetype-index list — the slice is fetched from
/// `system_archetype_indices` at task-build time, so no per-system `Vec` is
/// allocated per frame. Main-thread only (not sent to rayon), so no `Send`.
struct SysInfo {
    ptr: SendPtr<dyn ParSystem>,
    sys_id: SystemId,
    entity_count: usize,
    has_events: bool,
    uses_par_for_each: bool,
    needs_whole_world: bool,
    stateful: bool,
    /// The system can run as several tasks through a shared borrow ([`ParSystem::splittable`]).
    splittable: bool,
    /// Mutates a resource (`ResMut`) or uses `Commands` — cannot be row-split
    /// (the body would run once per chunk ⇒ side-effect multiplied). See TD-37.
    non_query_side_effects: bool,
}

// ── Sh2: cost-model thresholds ──────────────────────────────────
//
// Under the default `ParallelPolicy::CostModel`, the scheduler decides SEQ vs PAR
// from MEASURED work (µs), not entity count (D1/D2): entity thresholds cannot tell
// light work (1 ns/entity) from heavy (500 ns/entity), so they mis-fire both ways.
// A stage whose dispatch-time EMA is below `T_STAGE_SEQ_NS` runs sequentially —
// below it, rayon scope + per-task overhead exceeds the parallel speedup ("valley
// of death", parallel_diagnostics). Defaults are tuned on a 12-thread machine.
// `ParallelPolicy::Fixed` opts OUT of the EMA gates and decides purely from entity
// counts — a deterministic, measurement-free fallback for pathological EMA (e.g.
// a stage whose per-frame cost swings wildly, defeating the smoothing).

/// Below this measured stage EMA (ns), run the stage sequentially.
const T_STAGE_SEQ_NS: f64 = 40_000.0; // 40µs
/// Hysteresis band (±20%) around the threshold to prevent SEQ↔PAR flapping.
const STAGE_HYSTERESIS: f64 = 0.2;
/// EMA smoothing factor (higher = faster adaptation, noisier).
const STAGE_EMA_ALPHA: f64 = 0.2;

/// How the scheduler decides whether a group of parallel systems actually runs on several
/// threads or on one.
///
/// The explicit user floor (`ChunkConfig::stage_parallel_min_entities`) always
/// wins under both policies — it is a hard "never parallelize below N" gate.
/// The policy governs what happens ABOVE that floor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParallelPolicy {
    /// Default. Once a stage's measured dispatch-time EMA is warm, it fully decides
    /// SEQ vs PAR (measured work supersedes entity count). Cold start falls back to
    /// the entity heuristic. The decision adapts to the measured cost of the work.
    #[default]
    CostModel,
    /// Measurement-free fallback: decide SEQ vs PAR purely from entity counts
    /// (per-system `min_entities_for_parallelism` heuristic + the explicit floor),
    /// NEVER consulting the cost-model EMA. Deterministic frame-to-frame; use when
    /// the EMA misbehaves (pathological per-frame cost variance) or when a fixed,
    /// reproducible dispatch decision is required.
    Fixed,
}

// ── ParSystem trait ────────────────────────────────────────────

/// A parallel system with an explicit AccessDescriptor.
///
/// Internal mechanism — use `AutoSystem` for the public API.
pub(crate) trait ParSystem: Send + Sync {
    #[allow(dead_code)]
    fn access() -> AccessDescriptor
    where
        Self: Sized;
    fn run(&mut self, ctx: SystemContext<'_>);
    /// Whether the scheduler may run this system as several row-split tasks at once
    /// (ROWSPLIT-SELF-ALIAS): only when its body can run through a shared borrow of `self`,
    /// [`run_split`](Self::run_split). `false` keeps the system to one task per run.
    fn splittable(&self) -> bool {
        false
    }
    /// One row-split task of a [`splittable`](Self::splittable) system. Several tasks of one
    /// system run at once, so this takes `&self`: no task holds a `&mut` another one shares.
    fn run_split(&self, _ctx: SystemContext<'_>) {
        unreachable!("run_split of a system that is not splittable")
    }
    #[allow(dead_code)]
    fn name() -> &'static str
    where
        Self: Sized,
    {
        std::any::type_name::<Self>()
    }
    /// Give each event type this system declares reading its cursor before the first
    /// run (EVENTS-FIRST-RUN). Only systems whose every run reads all their declared
    /// types implement it: a cursor nobody advances would hold the queue forever.
    fn declare_event_readers(&mut self, _world: &mut World) {}
    /// Hand back the system's event cursors (it is being removed).
    fn release_event_readers(&mut self) -> Vec<(TypeId, apex_core::events::EventCursor)> {
        Vec::new()
    }
}

/// The event types an `AutoSystem` declares reading (`Listen<E>`), without the
/// reads its run conditions add to the descriptor.
fn auto_system_reads<S: AutoSystem>() -> Vec<(TypeId, &'static str)> {
    S::Events::event_accesses().reads_event
}

// ── Row-split of a zero-sized body (ROWSPLIT-SELF-ALIAS) ─────────

/// A row-split task's runner: the body of a system whose own value is zero-sized, so every
/// task can make its own borrow of it.
pub(crate) type SplitFn = for<'a> fn(SystemContext<'a>);

/// A borrow of a zero-sized value that no other borrow shares.
///
/// # Safety
/// `T` is zero-sized and a value of it exists (the system it belongs to was handed to the
/// scheduler). A dangling, aligned pointer is a valid `&mut T` of a zero-sized `T`, and it
/// covers no bytes, so the `&mut` of one row-split task aliases nothing another task holds.
pub(crate) unsafe fn zero_sized_mut<'a, T>() -> &'a mut T {
    debug_assert_eq!(std::mem::size_of::<T>(), 0);
    unsafe { std::ptr::NonNull::<T>::dangling().as_mut() }
}

/// The row-split runner of a closure that captures nothing.
pub(crate) fn split_closure<F: FnMut(SystemContext<'_>) + 'static>(ctx: SystemContext<'_>) {
    // SAFETY: chosen only for a zero-sized `F` (`split_of_closure`), whose value the scheduler holds.
    let f = unsafe { zero_sized_mut::<F>() };
    f(ctx)
}

/// The row-split runner of a closure, if it captures nothing.
pub(crate) fn split_of_closure<F: FnMut(SystemContext<'_>) + 'static>() -> Option<SplitFn> {
    (std::mem::size_of::<F>() == 0).then_some(split_closure::<F> as SplitFn)
}

// ── AutoSystem → ParSystem adapter ────────────────────────────

/// A wrapper that lets an AutoSystem be registered as a ParSystem.
///
/// Access comes from `S::Query::system_access()` — statically,
/// with no room for error.
struct AutoSystemAdapter<S: AutoSystem> {
    inner: S,
    /// F4b: this system's persistent event-read cursors, owned here so they
    /// survive across frames (the adapter is stored by the scheduler). Installed
    /// into the `SystemContext` per run.
    cursors: apex_core::EventCursors,
    /// CTX-READS: what a hand-written body may read through its context
    /// (`AutoSystem::CONTEXT_READS`).
    declared: Option<Box<apex_core::world::DeclaredReads>>,
}

impl<S: AutoSystem + 'static> ParSystem for AutoSystemAdapter<S> {
    fn access() -> AccessDescriptor
    where
        Self: Sized,
    {
        S::Query::system_access()
            .merge(&S::Resources::resource_accesses())
            .merge(&S::Events::event_accesses())
    }

    fn run(&mut self, ctx: SystemContext<'_>) {
        // SAFETY: only the adapter touches the world through it - the cursors of the event types
        // the system declared.
        let world = unsafe { ctx.world_ref() };
        // F4b: install this system's persistent cursor store. SAFETY: `cursors` is
        // owned by `self` (alive for the whole run) and an event-reading system is
        // forced single-task (`stateful`), so no other task aliases the store.
        let ctx = unsafe { ctx.with_event_cursors(std::ptr::addr_of_mut!(self.cursors)) };
        // CTX-READS: a hand-written body checks every safe read of its context against what it
        // declared. SAFETY: the box lives in `self` for the run and never changes after it is built.
        let ctx = match &self.declared {
            Some(d) => unsafe { ctx.with_declared_reads(&**d) },
            None => ctx,
        };
        self.inner.run(ctx);
        // Running is reading - also for a declared reader the body never built.
        // SAFETY: a declared event read conflicts with every other access to that
        // queue, so the scheduler still holds them off.
        unsafe { self.cursors.finish_run(world) };
    }

    fn splittable(&self) -> bool {
        // A zero-sized system that reads no events (an event reader owns cursors, so it is
        // `stateful` and never offered for a split anyway).
        std::mem::size_of::<S>() == 0 && auto_system_reads::<S>().is_empty()
    }

    fn run_split(&self, ctx: SystemContext<'_>) {
        // SAFETY: as in `run`; the box is only read.
        let ctx = match &self.declared {
            Some(d) => unsafe { ctx.with_declared_reads(&**d) },
            None => ctx,
        };
        // SAFETY: `splittable` holds only for a zero-sized `S`, and `self.inner` is one.
        unsafe { zero_sized_mut::<S>() }.run(ctx);
    }

    fn name() -> &'static str
    where
        Self: Sized,
    {
        S::name()
    }

    fn declare_event_readers(&mut self, world: &mut World) {
        self.cursors.declare(world, &auto_system_reads::<S>());
    }

    fn release_event_readers(&mut self) -> Vec<(TypeId, apex_core::events::EventCursor)> {
        self.cursors.take_all()
    }
}

// ── FnParSystem ────────────────────────────────────────────────

struct FnParSystem {
    func: Box<dyn FnMut(SystemContext<'_>) + Send + Sync>,
    access: AccessDescriptor,
    /// The event types a plain-fn system reads through its `EventReader<E>`
    /// parameters - built on every run, so a cursor declared for them before the
    /// first run is always advanced. Empty for a closure with a hand-declared access
    /// (whether its body reads what it declares is not known).
    reads: Vec<(TypeId, &'static str)>,
    /// The system's persistent event cursors, installed into the context per run: the
    /// cursors of `reads`, declared before the first run, and those a hand-declared
    /// reader creates when it first reads.
    cursors: apex_core::EventCursors,
    /// The access declares event reads: install `cursors` (such a system is never
    /// row-split, so one task holds `self`).
    reads_events: bool,
    /// CTX-READS: the body receives the raw context (`par`, `par_access`, a dynamic system), so
    /// its safe reads are checked against `access` (see [`checked`](Self::checked)). `None` for a
    /// plain-fn system, whose body sees only its parameters.
    declared: Option<Box<apex_core::world::DeclaredReads>>,
    /// The body as a row-split runner, when the closure and the state it keeps are zero-sized:
    /// then several tasks run it at once, each through a borrow of its own.
    split: Option<SplitFn>,
}

impl FnParSystem {
    fn new(
        func: Box<dyn FnMut(SystemContext<'_>) + Send + Sync>,
        access: AccessDescriptor,
    ) -> Self {
        Self::with_reads(func, access, Vec::new())
    }

    fn with_reads(
        func: Box<dyn FnMut(SystemContext<'_>) + Send + Sync>,
        access: AccessDescriptor,
        reads: Vec<(TypeId, &'static str)>,
    ) -> Self {
        let reads_events = !access.reads_event.is_empty() || !reads.is_empty();
        Self {
            func,
            access,
            reads,
            cursors: apex_core::EventCursors::default(),
            reads_events,
            declared: None,
            split: None,
        }
    }

    /// Let the scheduler row-split this system with `split` (see [`SplitFn`]).
    fn with_split(mut self, split: Option<SplitFn>) -> Self {
        self.split = split;
        self
    }

    /// Check every safe read the body makes through its context against the declared access of
    /// system `name` (CTX-READS).
    fn checked(mut self, name: &str) -> Self {
        self.declared = Some(Box::new(apex_core::world::DeclaredReads::new(name, &self.access)));
        self
    }
}

impl ParSystem for FnParSystem {
    fn access() -> AccessDescriptor
    where
        Self: Sized,
    {
        AccessDescriptor::new()
    }
    fn run(&mut self, ctx: SystemContext<'_>) {
        // CTX-READS: a hand-written body checks every safe read of its context against what it
        // declared. SAFETY: the box lives in `self` for the run and never changes after it is built.
        let ctx = match &self.declared {
            Some(d) => unsafe { ctx.with_declared_reads(&**d) },
            None => ctx,
        };
        if !self.reads_events {
            (self.func)(ctx);
            return;
        }
        // A system with event readers is never row-split (`has_events`), so this
        // task is the only one holding `self`. SAFETY: as in `AutoSystemAdapter::run`.
        let ctx = unsafe { ctx.with_event_cursors(std::ptr::addr_of_mut!(self.cursors)) };
        (self.func)(ctx);
    }

    fn splittable(&self) -> bool {
        self.split.is_some() && !self.reads_events
    }

    fn run_split(&self, ctx: SystemContext<'_>) {
        // SAFETY: as in `run`; the box is only read.
        let ctx = match &self.declared {
            Some(d) => unsafe { ctx.with_declared_reads(&**d) },
            None => ctx,
        };
        let split = self.split.expect("run_split of a system that is not splittable");
        split(ctx);
    }

    fn declare_event_readers(&mut self, world: &mut World) {
        if !self.reads.is_empty() {
            self.cursors.declare(world, &self.reads);
        }
    }

    fn release_event_readers(&mut self) -> Vec<(TypeId, apex_core::events::EventCursor)> {
        self.cursors.take_all()
    }
}

// ── NonSendSystem (main-thread) ────────────────────────────────

/// A system that MUST run on the main thread because it holds `!Send` state
/// (e.g. a Lua VM). Unlike [`ParSystem`] it carries NO `Send + Sync` bound; the scheduler
/// keeps it in a [`NonSendBox`], which binds it to the thread that registered it.
///
/// The executor never dispatches a NonSend system to a rayon worker: it runs
/// inline on the main thread. Its declared [`AccessDescriptor`] still drives
/// conflict detection, so the scheduler serializes it against conflicting
/// systems — and, via a shared marker-resource write, against other NonSend
/// systems — exactly like a parallel system. The exclusivity is expressed in the
/// access model, not a lock (wave 3 §5 — no `Mutex`, no `Send` fiction).
pub(crate) trait NonSendSystem {
    fn run(&mut self, ctx: SystemContext<'_>);
}

/// A closure NonSend system with an explicit access (mirrors [`FnParSystem`],
/// minus the `Send + Sync` bound on the closure).
struct FnNonSendSystem {
    func: Box<dyn FnMut(SystemContext<'_>)>,
    #[allow(dead_code)]
    access: AccessDescriptor,
    /// CTX-READS: what the runner may read through the context's safe readers.
    declared: Box<apex_core::world::DeclaredReads>,
}

impl NonSendSystem for FnNonSendSystem {
    fn run(&mut self, ctx: SystemContext<'_>) {
        // CTX-READS: a hand-written body checks every safe read of its context against what it
        // declared. SAFETY: the box lives in `self` for the run and never changes after it is built.
        let ctx = unsafe { ctx.with_declared_reads(&*self.declared) };
        (self.func)(ctx);
    }
}

/// A value that need not be `Send`, held by an owner that is: it is reached and dropped only on
/// the thread that created it. Moving it to another thread moves its bytes and nothing else -
/// there it can be neither used ([`get_mut`](Self::get_mut) is `None`) nor dropped (it is
/// leaked), so its `!Send` state is never touched off its own thread.
struct ThreadBound<T> {
    value: std::mem::ManuallyDrop<T>,
    owner: std::thread::ThreadId,
}

impl<T> ThreadBound<T> {
    fn new(value: T) -> Self {
        Self { value: std::mem::ManuallyDrop::new(value), owner: std::thread::current().id() }
    }

    /// The value, on the thread that created it; `None` on any other.
    fn get_mut(&mut self) -> Option<&mut T> {
        (std::thread::current().id() == self.owner).then(|| &mut *self.value)
    }
}

impl<T> Drop for ThreadBound<T> {
    fn drop(&mut self) {
        if std::thread::current().id() == self.owner {
            // SAFETY: the value is dropped once, here, on the thread that owns it.
            unsafe { std::mem::ManuallyDrop::drop(&mut self.value) }
        } else {
            log::warn!(
                "a value bound to another thread was dropped here and is leaked instead: dropping it off its own thread could race with its other handles"
            );
        }
    }
}

// SAFETY: the value is reached (`get_mut`) and dropped only on `owner`, the thread that created
// it. Another thread holding the `ThreadBound` holds its bytes only, which is sound for any `T`.
unsafe impl<T> Send for ThreadBound<T> {}

/// A [`NonSendSystem`] bound to the thread that registered it, with its name for the message when
/// it is run anywhere else. This keeps a [`Scheduler`] `Send` - it can move to another thread
/// with the rest of a world - while a `!Send` system in it still runs only where it was made.
pub(crate) struct NonSendBox {
    system: ThreadBound<Box<dyn NonSendSystem>>,
    name: String,
}

impl NonSendBox {
    fn new(system: Box<dyn NonSendSystem>, name: String) -> Self {
        Self { system: ThreadBound::new(system), name }
    }

    /// Run the system.
    ///
    /// # Panics
    ///
    /// On any thread but the one that registered the system: its state is not `Send`.
    pub(crate) fn run(&mut self, ctx: SystemContext<'_>) {
        match self.system.get_mut() {
            Some(system) => system.run(ctx),
            None => panic!(
                "system `{}` is not Send: it runs only on the thread that registered it, but its scheduler was moved to another thread",
                self.name
            ),
        }
    }
}

impl NonSendSystem for NonSendBox {
    fn run(&mut self, ctx: SystemContext<'_>) {
        NonSendBox::run(self, ctx);
    }
}

// ── SystemKind ─────────────────────────────────────────────────

enum SystemKind {
    Sequential(SystemFn),
    Parallel {
        system: Box<dyn ParSystem>,
        access: AccessDescriptor,
    },
    /// A main-thread system with `!Send` state (see [`NonSendSystem`]). Its access
    /// is declared like `Parallel` (drives conflict detection and stage grouping);
    /// the executor pins its execution to the main thread.
    NonSend {
        system: NonSendBox,
        access: AccessDescriptor,
    },
}

impl SystemKind {
    /// Access-declared (conflict-detected) — eligible to share a *parallelizable*
    /// stage: worker-dispatched `Parallel` systems and main-thread `NonSend`
    /// systems (B2 runs the latter on the main thread concurrently with the
    /// former). Only full-world `Sequential` systems are excluded (they run the
    /// whole stage on the main thread).
    fn is_parallelizable(&self) -> bool {
        matches!(self, SystemKind::Parallel { .. } | SystemKind::NonSend { .. })
    }

    fn access(&self) -> Option<&AccessDescriptor> {
        match self {
            SystemKind::Parallel { access, .. } => Some(access),
            SystemKind::NonSend { access, .. } => Some(access),
            SystemKind::Sequential(_) => None,
        }
    }
}

// ── SystemDescriptor ───────────────────────────────────────────

struct SystemDescriptor {
    id: SystemId,
    name: String,
    kind: SystemKind,
    after: Vec<SystemId>,
    before: Vec<SystemId>,
    /// Execution stage (Update by default).
    stage_label: StageLabel,
    /// Run condition: the system runs only if the condition tree returns true.
    /// Defaults to `ConditionTree::And(Vec::new())` — always true (an empty AND = true).
    run_condition: ConditionTree,
    /// EXCL-CHANGED: the window of the run condition - the tick at which it was last checked
    /// (`None` before the first check: `Tick::first_window`). A condition reads the world it is
    /// handed; the scheduler sets the world's window to this one around the check, so
    /// `Changed<T>` in a condition sees what changed since IT last looked, including writes
    /// made late in the previous frame. Kept here, not in a map: no hashing on the frame path.
    condition_last_run: Option<apex_core::Tick>,
    /// True = apply Commands after this system, splitting the stage into sub-stages.
    /// Set via `sched.apply_deferred()`.
    apply_deferred_after: bool,
    /// True = the system uses deferred operations (Commands).
    /// Determined automatically at registration.
    has_deferred: bool,
}

// ── SystemBuilder ──────────────────────────────────────────────

/// Test-only builder returned by the `add_*_to_stage` registration helpers.
/// The golden-path public API is `add_systems` + [`SystemConfig`] (with
/// `.run_if()`/`.before()`/`.after()`/`.chain()`), which fully superseded
/// builder-chaining; the builder now exists only as test-authoring sugar and is
/// `#[cfg(test)]` (zero footprint in the shipped library — CONVENTIONS §2).
///
/// Holds `&'a mut Scheduler` (not a raw `*mut`): the lifetime guarantees the
/// builder cannot outlive the scheduler — a stored builder + a dropped
/// `Scheduler` would be potential UB with a raw pointer (D10).
#[cfg(test)]
pub(crate) struct SystemBuilder<'a> {
    scheduler: &'a mut Scheduler,
    id: SystemId,
}

#[cfg(test)]
impl<'a> SystemBuilder<'a> {
    pub(crate) fn id(self) -> SystemId {
        self.id
    }

    fn add_condition_leaf(self, leaf: ConditionTree, condition_access: AccessDescriptor) -> Self {
        {
            let sched = &mut *self.scheduler;
            if let Some(sys) = sched.system_by_id_mut(self.id) {
                if let SystemKind::Parallel { ref mut access, .. } = &mut sys.kind {
                    *access = std::mem::take(access).merge(&condition_access);
                }
                match &mut sys.run_condition {
                    ConditionTree::And(ref mut conds) => conds.push(leaf),
                    _ => {
                        let old = std::mem::replace(&mut sys.run_condition, ConditionTree::And(Vec::new()));
                        if let ConditionTree::And(ref mut conds) = sys.run_condition {
                            conds.push(old);
                            conds.push(leaf);
                        }
                    }
                }
            }
        }
        self
    }

    /// Attach a run condition — closure.
    pub(crate) fn run_if<F>(self, condition: F) -> Self
    where
        F: Fn(&World) -> bool + Send + Sync + 'static,
    {
        let leaf = ConditionTree::leaf(condition);
        self.add_condition_leaf(leaf, AccessDescriptor::new())
    }
}

// ── ExecutionPlan ──────────────────────────────────────────────

struct ExecutionPlan {
    stages: Vec<Stage>,
    flat_order: Vec<SystemId>,
}

// ── GraphEdgeInfo ──────────────────────────────────────────────

/// Edge metadata in dependency_graph for verbose diagnostics.
#[derive(Clone, Debug)]
struct GraphEdgeInfo {
    from_id: SystemId,
    to_id: SystemId,
    kind: ConflictKind,
}

// ── OrderEndpoint ──────────────────────────────────────────────

/// One endpoint of a config-declared ordering edge (`.before()`/`.after()`/
/// `.chain()`). Positional endpoints (chain) resolve to `Id` at registration;
/// named endpoints (`.after("x")`) stay `Name` until `compile()` so that
/// forward references (a system named later in another `add_systems` call)
/// resolve correctly.
enum OrderEndpoint {
    Id(SystemId),
    Name(String),
}

// ── Scheduler ─────────────────────────────────────────────────

/// Which archetypes a system needs.
///
/// Systems with no component accesses (resources/events only) get
/// the `All` marker instead of a materialized `Vec` of all indices — on large
/// worlds this removed a Vec<usize> the length of the archetype count per system.
#[derive(Debug, Clone)]
enum SystemArchetypes {
    /// Unrestricted — every archetype matches the system.
    All,
    /// Archetypes containing at least one of the system's components
    /// (the `any()` criterion; the Query itself filters further via matches_archetype).
    Filtered(Vec<usize>),
}

/// The system scheduler: holds systems by stage, builds a plan from what they declare, and runs
/// the plan once per frame.
///
/// # Lifecycle
///
/// ```text
/// add_systems()     →  systems added, plan invalidated
/// compile()         →  dependency graph updated, plan built
/// run()             →  compile() if there is no plan, then one frame
/// ```
///
/// The dependency graph persists between `compile()` calls: a compile after adding systems
/// adds only their nodes and edges. Removing a system or changing the stage order rebuilds it.
///
/// A `Scheduler` is `Send`, so it can move to another thread with its world. A system whose
/// state is not `Send` ([`add_dynamic_nonsend_system`](Self::add_dynamic_nonsend_system)) stays
/// bound to the thread that registered it: running the scheduler anywhere else panics when it
/// reaches that system.
pub struct Scheduler {
    /// Unique within the process (see [`Scheduler::id`]).
    scheduler_id: u64,
    systems: Vec<SystemDescriptor>,
    /// Fast system lookup by SystemId: O(1) instead of O(n)
    system_indices: FxHashMap<SystemId, usize>,
    next_id: u32,
    execution_plan: Option<ExecutionPlan>,
    /// Per-execution-stage change-detection base (TD-52), indexed by position in `execution_plan.stages`.
    /// The change tick at which each EXECUTION stage last ran; set as `world.last_run_tick` before running
    /// that stage (with `current_tick` advanced between stages). Keyed by execution-stage **index** (not
    /// `StageLabel`) because the planner splits conflicting systems of one label into several execution
    /// stages — keying by label would let them clobber one another's base. So a `Changed<T>` reader sees
    /// writes made since ITS OWN stage last ran, including later stages of the previous frame (and it is
    /// effectively per-system for systems the planner sequenced into their own stage).
    ///
    /// EXCL-CHANGED: the stage no longer keeps a window of its own. Every system reads its own
    /// (`system_last_run`), and the world's window follows: a system run on its own gets the world
    /// in its own window, a parallel dispatch the OLDEST window of its systems (see
    /// `open_stage_change_window`). The stage window this replaced was reset by every `compile`, so
    /// the frame after any system was added the world's window was `Tick::ZERO` and everything read
    /// through it changed.
    ///
    /// The window of a system that has not run yet: `Tick::first_window` of the stage's tick, set
    /// when the stage opens (`Tick::ZERO` would stop meaning "before everything" past 2³¹ ticks).
    first_window: apex_core::Tick,
    /// The world tick at which `check_change_ticks` last clamped the windows below.
    windows_checked_at: apex_core::Tick,

    // ── Sh2: cost-model telemetry (per-execution-stage), keyed by stage index ──
    /// EMA of measured stage dispatch time (ns). Drives the cost-based SEQ/PAR
    /// decision (D1/D2): a parallel-eligible stage whose EMA is below the threshold
    /// is run sequentially, because rayon scope + per-task overhead exceeds the
    /// parallel win on light work (the "valley of death"). `0.0` = no history yet
    /// (first frames fall back to the entity-count heuristic). Lazily sized;
    /// cleared on `compile` (indices can change).
    stage_cost_ema_ns: Vec<f64>,
    /// Whether the stage ran sequentially last time — hysteresis to avoid SEQ↔PAR
    /// flapping at the threshold. Lazily sized; cleared on `compile`.
    stage_ran_seq: Vec<bool>,

    // ── Parallelism configuration ───────────────────────────────
    // Stage-parallelism gating moved to `ChunkConfig` on the World (wave 3,
    // §1.7 single-config model): the scheduler reads
    // `world.chunk_config().stage_parallel_min_entities` /
    // `.auto_disable_stage_parallel` at stage-decision time.

    // ── Incremental graph ────────────────────────────────────
    /// Dependency graph: nodes = SystemId, edges = ConflictKind.
    /// Persisted between compile() calls for incremental updates.
    dependency_graph: Graph<SystemId, ConflictKind>,
    /// Maps SystemId → Index in dependency_graph (for fast lookup).
    graph_nodes: FxHashMap<SystemId, Index>,
    /// O(1) edge lookup: (from, to) → exists. Kept in sync with dependency_graph.
    edge_set: FxHashSet<(Index, Index)>,
    /// Edges with full metadata — for verbose diagnostics.
    edge_info: Vec<GraphEdgeInfo>,
    /// True if systems/dependencies were added since the last compile().
    graph_dirty: bool,
    /// Pairs of systems with an explicit order (from a pipeline, `.before` / `.after` / `.chain`).
    /// The edge points from "earlier" to "later": (a, b) means a before b.
    explicit_orderings: FxHashSet<(SystemId, SystemId)>,
    /// The subset of `explicit_orderings` laid down by `independent()` — a deterministic order
    /// for a pair that asked for none. Across two ranked stages the stage order satisfies such a
    /// pair whichever way it points, so it is never an `OrderingAgainstStages` (ADR-021).
    order_free_pairs: FxHashSet<(SystemId, SystemId)>,
    /// Node ids of the sequential barriers of the last graph build, one per barrier group
    /// (ADR-021) — removed and rebuilt with the graph's edges.
    barrier_ids: Vec<SystemId>,
    /// Config-declared ordering edges awaiting name resolution, drained at the
    /// start of `compile()`. Each pair is `(before, after)`: `before` runs
    /// before `after`. Populated by `add_systems` from `.before()`/`.after()`/
    /// `.chain()` on configs; `Name` endpoints are resolved via `find_id_by_name`
    /// at compile so forward references work. Deterministic (insertion order).
    pending_orderings: Vec<(OrderEndpoint, OrderEndpoint)>,

    // ── Seq/Par indices for O(P) sequential barriers ────────────
    /// Indices of sequential systems in self.systems.
    seq_system_indices: Vec<usize>,
    /// Indices of parallel systems in self.systems.
    par_system_indices: Vec<usize>,

    // ── SubWorld mapping ────────────────────────────────────────
    /// Per system — the archetype indices it needs.
    /// Populated in compile() and used in run_hybrid_parallel().
    system_archetype_indices: FxHashMap<SystemId, SystemArchetypes>,
    /// The World's archetype count as of the last compute_archetype_indices().
    /// Used for caching — recompute only on change.
    cached_archetype_count: usize,
    /// WHICH world that cache describes ([`World::id`]).
    ///
    /// The archetype cache is incremental because archetypes are append-only — WITHIN ONE WORLD.
    /// A scheduler may legitimately run over more than one (the editor drives its document world
    /// and, in Play, a separate play world with the same scheduler; any `IsolatedWorld` host can do
    /// the same), and there the assumption is simply false: a different world's archetype indices
    /// mean silently wrong query sets when the counts happen to match, and an out-of-bounds index
    /// when the new world has fewer archetypes. `0` = nothing cached yet (ids start at 1).
    cached_world_id: u64,

    /// Flag: whether the Startup stage has already run.
    startup_completed: bool,

    /// A custom StageLabel order for compile().
    /// If Some — compile() uses this order instead of the hardcoded standard_order().
    /// If None — StageLabel::standard_order() is used.
    stage_order: Option<Vec<StageLabel>>,

    /// Default stage for `add_system`, `add_auto_system`, `add_par`,
    /// `add_par_access` (without the `_to_stage` suffix).
    ///
    /// Defaults to `StageLabel::Update`. Changed via `set_default_stage()`
    /// or temporarily overridden inside `staged()`.
    default_stage_label: StageLabel,

    /// Registry of component names TypeId → &'static str.
    /// Populated from the ComponentRegistry before compile() in run()/run_sequential().
    /// Used by `component_type_name()` to show real component names
    /// and resource names in ConflictKind and `debug_plan_verbose`.
    type_names: FxHashMap<TypeId, &'static str>,
    /// How many component types and resources `type_names` was last filled from: it is filled
    /// again when the world has grown, so a type that appears after the first run is named too.
    type_names_seen: (usize, usize),

    /// Flag: whether to account for `Emit<E>`/`Listen<E>` when building the dependency graph.
    ///
    /// Defaults to `true` — event ordering is guaranteed automatically.
    /// When `false`, behavior matches the state before EventAccessList was introduced:
    /// the Emit/Listen order is undefined (as in earlier engine versions).
    event_ordering_enabled: bool,

    /// The last registered system — for `apply_deferred()`.
    last_added_system_id: Option<SystemId>,

    /// Scope condition: every system registered inside `staged()` while this
    /// condition is active inherits it (auto AND-ed with their own conditions).
    scope_condition: Option<std::sync::Arc<dyn Fn(&World) -> bool + Send + Sync>>,

    // ── Sh1: pooled per-frame scratch buffers (zero steady-state alloc) ──────────
    // NOTE: per-worker `Vec<Commands>` is intentionally NOT pooled here — `Commands`
    // is `!Send`, and a `Vec<Commands>` field would make `Scheduler: !Send` (breaks
    // `ThreadPool::install`). Its outer-Vec alloc is negligible; it stays a local.
    /// Reused `arch_lengths` snapshot (cleared + refilled per frame).
    scratch_arch_lengths: Vec<usize>,
    /// PE-C5: cached identity list `0..n` for whole-world SubWorlds (grows
    /// monotonically with the archetype count; never rebuilt per stage).
    /// While a `SubWorld` built over it is live the vec must not reallocate —
    /// guaranteed because it is only extended via `all_arch_indices` BEFORE the
    /// SubWorld is constructed and untouched while systems run.
    scratch_arch_indices: Vec<usize>,
    /// Reused execution schedule (FixedUpdate expansion) index list.
    scratch_schedule: Vec<usize>,
    /// Reused per-parallel-stage system-info buffer.
    scratch_sys_infos: Vec<SysInfo>,
    /// Reused per-parallel-stage ASD task buffer.
    scratch_tasks: Vec<AsdTask>,
    /// Reused per-parallel-stage skipped-system set.
    scratch_skipped: FxHashSet<SystemId>,

    // ── D8b: deterministic parallel spawn (opt-in) ──────────────────────────────
    /// When true, every command-emitting system in a stage is seeded with a private
    /// entity-id block at a rank-deterministic base, so parallel `Commands` spawns
    /// assign IDENTICAL ids run-to-run given the same start snapshot + inputs — a
    /// record/replay / rollback-netcode primitive Bevy does not provide. Because the
    /// blocks are seeded regardless of the SEQ/PAR path the cost-model picks, id
    /// assignment is path-independent (timing does not perturb ids). Default false;
    /// see the guarantee boundary (steady-state / no-frame-1-overflow) in the guide.
    deterministic_spawn: bool,
    /// D8b: per-system observed spawn count (ids drawn from its block last stage),
    /// for adaptive block sizing (next = observed*2, clamped). Persists across
    /// frames. `SystemId`/`u32` are `Send`, so this is safe as a field (unlike a
    /// `Vec<Commands>`, which would make `Scheduler: !Send`).
    system_spawn_history: FxHashMap<SystemId, u32>,
    /// D8b overflow frontier: count of stage-system overflows past block + escrow to
    /// the shared (non-deterministic) allocator path. Steady-state stays 0; a non-zero
    /// value means a spawn spike exceeded the adaptive block + escrow and that frame's
    /// overflow ids were not run-to-run deterministic. Diagnostics only (a `warn_once!`
    /// also fires); see `deterministic_overflow_count`.
    deterministic_overflow_count: u64,
    /// D6: per-system change-detection baseline — the tick at which each system last
    /// RAN (updated after a system runs, NOT when it is skipped by a run condition).
    /// A system's `SystemContext.last_run` is set from this, so `Changed<T>`/`Added<T>`
    /// see everything written since the system itself last ran, even when it shares an
    /// execution stage with systems that ran while it was skipped (Bevy
    /// `SystemMeta::last_run` parity; the per-execution-stage `stage_last_run` window
    /// was correct only for solo-gated systems). Absent key ⇒ `first_window` (first run
    /// sees everything as new). Survives `compile` (ids are stable); `remove_system`
    /// drops the removed system's entry.
    system_last_run: FxHashMap<SystemId, apex_core::Tick>,

    // ── Sh2: SEQ/PAR dispatch policy (ADR-003) ──────────────────────────────────
    /// Governs how each parallel-eligible stage picks SEQ vs PAR above the explicit
    /// entity floor. Default `CostModel` (measured-EMA adaptive); `Fixed` opts out of
    /// the EMA gates for a deterministic, measurement-free entity heuristic.
    parallel_policy: ParallelPolicy,

    /// Every system's declared event readers hold their cursors (cleared by any
    /// change to the system set; see `prepare_events`).
    event_readers_declared: bool,
    /// Cursors of removed systems, returned to their queues on the next run.
    released_event_readers: Vec<(TypeId, apex_core::events::EventCursor)>,
}


impl Default for Scheduler {
    fn default() -> Self {
        Self::new()
    }
}

// ── Helper functions ────────────────────────────────────

/// Detect a conflict between two systems.
///
/// # Check order
/// 1. Component Write+Write
/// 2. Component Write+Read (both directions)
/// 3. Event Write+Write (two Emits of the same event → conflict)
/// 4. Event Write+Read (Emit + Listen → Emit runs first)
/// 5. Event Read+Read (two Listen of the same event → serialized, `SharedEventReaders`)
///
/// # Event-ordering guarantee
/// The Emit(E) → Listen(E) edge guarantees that every sender of event E
/// runs before any listener of E within a single frame.
/// Two Listen(E) are serialized too: each reader advances its cursor in the one queue.
///
/// # Control
/// If `event_ordering = false`, the event conflict checks (3, 4)
/// are skipped — the Emit/Listen order is undefined for the scheduler. Check 5 is not.
///
/// Returns (ConflictKind, direction) where direction true means i→j.
/// If there are no conflicts — None.
fn detect_conflict_kind(
    ai: &AccessDescriptor,
    aj: &AccessDescriptor,
    id_i: SystemId,
    id_j: SystemId,
    type_names: &FxHashMap<TypeId, &'static str>,
    event_ordering: bool,
) -> Option<(ConflictKind, bool)> {
    // ── Whole-world access (F3) ─────────────────────────────────
    // A whole-world system (e.g. a `Ctx` param — SystemContext can reach any
    // resource / component / event) declares no specific access, so the TypeId
    // checks below would find no conflict and let it run in parallel with a
    // writer — a data race. Treat it conservatively: it conflicts with any other
    // system that touches any data (or is itself whole-world). Symmetric, so it
    // serializes in registration order and an explicit ordering can override it
    // (see D5).
    if ai.needs_whole_world || aj.needs_whole_world {
        let has_access = |a: &AccessDescriptor| {
            a.needs_whole_world
                || !a.reads.is_empty()
                || !a.writes.is_empty()
                || !a.reads_event.is_empty()
                || !a.writes_event.is_empty()
        };
        if has_access(ai) && has_access(aj) {
            return Some((
                ConflictKind::WriteWrite {
                    component_name: "<whole-world>",
                },
                true,
            ));
        }
    }

    // ── Component conflicts ──────────────────────────────────

    // Write+Write: both write the same component
    for w in &ai.writes {
        if aj.writes.contains(w) {
            return Some((
                ConflictKind::WriteWrite {
                    component_name: component_type_name(*w, type_names),
                },
                true,
            )); // i→j
        }
    }
    // Write(i)+Read(j): i writes what j reads
    let i_writes_j_reads = ai.writes.iter().any(|w| aj.reads.contains(w));
    // Write(j)+Read(i): j writes what i reads
    let j_writes_i_reads = aj.writes.iter().any(|w| ai.reads.contains(w));

    if i_writes_j_reads && j_writes_i_reads {
        // Bidirectional WriteRead: both systems write components
        // that the other reads. This is a true cyclic conflict.
        let a_name = format!("system_{}", id_i.0);
        let b_name = format!("system_{}", id_j.0);
        return Some((
            ConflictKind::BidirectionalWriteRead { a_name, b_name },
            true,
        )); // direction irrelevant — use i→j
    }

    if i_writes_j_reads {
        return Some((
            ConflictKind::WriteRead {
                component_name: component_type_name(
                    *ai.writes.iter().find(|w| aj.reads.contains(w)).unwrap(),
                    type_names,
                ),
                writer_id: id_i.0,
                reader_id: id_j.0,
            },
            true,
        )); // i→j (writer → reader)
    }
    if j_writes_i_reads {
        return Some((
            ConflictKind::WriteRead {
                component_name: component_type_name(
                    *aj.writes.iter().find(|w| ai.reads.contains(w)).unwrap(),
                    type_names,
                ),
                writer_id: id_j.0,
                reader_id: id_i.0,
            },
            false,
        )); // j→i
    }

    // ── Event conflicts ─────────────────────────────────────────
    // Active only if `event_ordering = true` (the default).

    if event_ordering {
        // EventWriteWrite: both write the same event type
        for w in &ai.writes_event {
            if aj.writes_event.iter().any(|(id, _)| *id == w.0) {
                return Some((ConflictKind::EventWriteWrite { event_name: w.1 }, true));
                // i→j
            }
        }
        // EventWrite(i)+EventRead(j): i writes the event, j reads it
        for w in &ai.writes_event {
            if aj.reads_event.iter().any(|(id, _)| *id == w.0) {
                return Some((
                    ConflictKind::EventWriteRead {
                        event_name: w.1,
                        writer_id: id_i.0,
                        reader_id: id_j.0,
                    },
                    true,
                )); // i→j (writer → reader)
            }
        }
        // EventWrite(j)+EventRead(i): j writes the event, i reads it
        for w in &aj.writes_event {
            if ai.reads_event.iter().any(|(id, _)| *id == w.0) {
                return Some((
                    ConflictKind::EventWriteRead {
                        event_name: w.1,
                        writer_id: id_j.0,
                        reader_id: id_i.0,
                    },
                    false,
                )); // j→i
            }
        }
    }

    // ── Shared event-reader cursor race (F2) ────────────────────
    // NOT gated by event_ordering: two systems reading the same event type each
    // mutate that queue's shared cursor registry (register/advance/drop), so they
    // must be serialized regardless of ordering policy or the data race is real.
    for (id, name) in &ai.reads_event {
        if aj.reads_event.iter().any(|(oid, _)| oid == id) {
            return Some((ConflictKind::SharedEventReaders { event_name: name }, true));
        }
    }

    None
}

/// Split the `system_ids` list into sub-lists at `apply_deferred_after` markers.
///
/// Used in `compile()` to create sub-stages between sync points.
///
/// Rules:
/// - A system with `apply_deferred_after = true` triggers a split AFTER itself
///   (unless it is the last system in the list)
/// - Several consecutive `apply_deferred_after` → each one splits
/// - Empty sub-stages are not created
fn split_at_apply_boundaries(
    ids: &[SystemId],
    systems: &[SystemDescriptor],
    explicit_orderings: &FxHashSet<(SystemId, SystemId)>,
) -> Vec<Vec<SystemId>> {
    if ids.is_empty() {
        return vec![];
    }

    let mut groups = Vec::new();
    let mut current = Vec::new();

    for (i, &id) in ids.iter().enumerate() {
        let is_last = i + 1 == ids.len();
        current.push(id);

        let sys = systems.iter().find(|s| s.id == id);
        let manual_split = sys.map(|s| s.apply_deferred_after).unwrap_or(false);

        // Auto-split: if this system uses Commands and the next one depends
        // on it explicitly (explicit ordering), insert a split point.
        let auto_split = if !is_last {
            let next_id = ids[i + 1];
            sys.map(|s| s.has_deferred).unwrap_or(false)
                && explicit_orderings.contains(&(id, next_id))
        } else {
            false
        };

        if (manual_split || auto_split) && !is_last {
            groups.push(std::mem::take(&mut current));
        }
    }

    if !current.is_empty() {
        groups.push(current);
    }

    groups
}

/// Get a type name by TypeId.
///
/// Looks the name up in the given `type_names` (populated from the ComponentRegistry).
/// If not found — returns `"<unnamed type>"`.
fn component_type_name(
    type_id: TypeId,
    type_names: &FxHashMap<TypeId, &'static str>,
) -> &'static str {
    type_names.get(&type_id).copied().unwrap_or("<unnamed type>")
}

/// Format a condition tree for debug output.
/// Returns an empty string if there are no conditions (default And([])).
fn format_condition(tree: &ConditionTree) -> String {
    match tree {
        ConditionTree::Leaf(_) => "<condition>".to_string(),
        ConditionTree::And(conds) if conds.is_empty() => String::new(),
        ConditionTree::And(conds) => format!("AND({})", conds.iter().map(|_| "<cond>").collect::<Vec<_>>().join(", ")),
        ConditionTree::Or(conds) => format!("OR({})", conds.iter().map(|_| "<cond>").collect::<Vec<_>>().join(", ")),
    }
}

// ── Tests ─────────────────────────────────────────────────────

#[cfg(test)]
mod tests;
