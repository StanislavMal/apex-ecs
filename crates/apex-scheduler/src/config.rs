//! SystemConfig — system configuration with conditions (value type, no reference to Scheduler).
//!
//! # Usage
//!
//! ```ignore
//! use apex_scheduler::{sys, seq, par};
//!
//! s.add_systems(StageLabel::Update, (
//!     sys("movement", movement).run_if(is_playing),
//!     seq("cleanup", |w| { ... }),
//!     par("log", |_: SystemContext| println!("tick")),
//! ));
//! ```

use crate::{AccessDescriptor, Condition, ConditionTree, ParSystem, SystemFn};
use apex_core::system_param::{
    AutoSystem, EventAccessList, ExclusiveSystem, IntoAutoSystem, IntoExclusiveSystem,
    ResourceAccessList, WorldQuerySystemAccess,
};
use apex_core::world::SystemContext;

// ── SystemConfig ───────────────────────────────────────────

pub(crate) enum SystemConfigKind {
    Auto(Box<dyn ParSystem>, AccessDescriptor),
    Sequential(SystemFn),
    ParClosure {
        access: AccessDescriptor,
        func: Box<dyn FnMut(SystemContext<'_>) + Send + Sync>,
        /// Event types the body reads on every run (a plain fn's `EventReader<E>`
        /// parameters); empty for a closure with a hand-declared access.
        reads: Vec<(std::any::TypeId, &'static str)>,
        /// The body receives the raw context (`par`, `par_access`): its safe reads are checked
        /// against the declared access (CTX-READS). `false` for a plain fn, which sees only its
        /// parameters.
        checked: bool,
        /// The body as a row-split runner, when it keeps nothing (see [`crate::SplitFn`]).
        split: Option<crate::SplitFn>,
    },
}

/// Configuration of a single system (name + body + conditions + order).
/// Value type — does not reference Scheduler, can be put in a tuple.
pub struct SystemConfig {
    pub(crate) name: String,
    pub(crate) kind: SystemConfigKind,
    pub(crate) condition: ConditionTree,
    pub(crate) condition_access: AccessDescriptor,
    pub(crate) has_deferred: bool,
    /// Names of systems this one must run BEFORE (declared via `.before()`).
    /// Resolved to `SystemId` at compile time (forward references allowed).
    pub(crate) before_names: Vec<String>,
    /// Names of systems this one must run AFTER (declared via `.after()`).
    pub(crate) after_names: Vec<String>,
}

impl SystemConfig {
    /// Run the system only on frames where `condition` returns `true`.
    ///
    /// Conditions added with `run_if` / `run_if_cond` must all hold; they are checked in order
    /// on the main thread before the system's group runs, and checking stops at the first that
    /// decides. A closure declares no access: use [`run_if_cond`](Self::run_if_cond) for a
    /// condition the scheduler should order like a reader of its data.
    pub fn run_if<F>(self, condition: F) -> Self
    where
        F: Fn(&apex_core::world::World) -> bool + Send + Sync + 'static,
    {
        self.push_and_leaf(ConditionTree::leaf(condition), AccessDescriptor::new())
    }

    /// [`run_if`](Self::run_if) with a ready-made [`Condition`] (`resource_exists`,
    /// `every_n_frames`, `.not()`, ...). The condition's declared reads are added to the
    /// system's access, so the scheduler orders the system like one that reads the same data.
    pub fn run_if_cond<C: Condition>(self, condition: C) -> Self {
        let acc = condition.access();
        let leaf = ConditionTree::Leaf(condition.into_check_fn());
        self.push_and_leaf(leaf, acc)
    }

    /// Run the system when `condition` holds OR the conditions added before it do.
    ///
    /// As the first condition it is the whole condition. `a.run_if(x).run_if(y).or_else(z)`
    /// runs when `(x && y) || z`.
    pub fn or_else<F>(self, condition: F) -> Self
    where
        F: Fn(&apex_core::world::World) -> bool + Send + Sync + 'static,
    {
        self.push_or_leaf(ConditionTree::leaf(condition), AccessDescriptor::new())
    }

    /// [`or_else`](Self::or_else) with a ready-made [`Condition`], whose declared reads are added
    /// to the system's access.
    pub fn or_else_cond<C: Condition>(self, condition: C) -> Self {
        let acc = condition.access();
        let leaf = ConditionTree::Leaf(condition.into_check_fn());
        self.push_or_leaf(leaf, acc)
    }

    fn push_and_leaf(mut self, leaf: ConditionTree, acc: AccessDescriptor) -> Self {
        self.condition_access = std::mem::take(&mut self.condition_access).merge(&acc);
        match &mut self.condition {
            ConditionTree::And(ref mut conds) => conds.push(leaf),
            _ => {
                let old = std::mem::replace(&mut self.condition, ConditionTree::And(Vec::new()));
                if let ConditionTree::And(ref mut conds) = self.condition {
                    conds.push(old);
                    conds.push(leaf);
                }
            }
        }
        self
    }

    fn push_or_leaf(mut self, leaf: ConditionTree, acc: AccessDescriptor) -> Self {
        self.condition_access = std::mem::take(&mut self.condition_access).merge(&acc);
        // A system with no condition yet runs always: `or_else` as its first condition is the
        // whole condition, not an alternative to "always" (which would never let it be false).
        if self.condition.is_always() {
            self.condition = ConditionTree::Or(vec![leaf]);
            return self;
        }
        match &mut self.condition {
            ConditionTree::Or(ref mut conds) => conds.push(leaf),
            _ => {
                let old = std::mem::replace(&mut self.condition, ConditionTree::Or(Vec::new()));
                if let ConditionTree::Or(ref mut conds) = self.condition {
                    conds.push(old);
                    conds.push(leaf);
                }
            }
        }
        self
    }

    /// Set the entire condition tree at once, replacing the conditions added so far.
    ///
    /// The access declared by conditions added earlier with `run_if_cond` / `or_else_cond` stays
    /// in the system's access.
    pub fn condition(mut self, tree: ConditionTree) -> Self {
        self.condition = tree;
        self
    }

    /// Declare that this system calls `par_for_each` internally (it already
    /// parallelizes its own body over entities). The scheduler then will NOT
    /// also split its rows across worker tasks — nested parallelism would
    /// oversubscribe the pool.
    ///
    /// No-op on `seq()` systems (Sequential has no component access to split).
    pub fn par_for_each_used(mut self) -> Self {
        match &mut self.kind {
            SystemConfigKind::Auto(_, access) => access.uses_par_for_each = true,
            SystemConfigKind::ParClosure { access, .. } => access.uses_par_for_each = true,
            SystemConfigKind::Sequential(_) => {}
        }
        self
    }
}

// ── Constructors ───────────────────────────────────────────

impl SystemConfig {
    /// AutoSystem — the value itself or the function a stateless `system!` declares (ADR-022).
    pub(crate) fn sys<M, T: IntoAutoSystem<M>>(name: impl Into<String>, s: T) -> Self {
        Self::sys_value(name, s.into_auto_system())
    }

    fn sys_value<S: AutoSystem + 'static>(name: impl Into<String>, s: S) -> Self {
        let name = name.into();
        // PARAM-SELF-CONFLICT: the query, resources and events are built for one run together.
        apex_core::system_param::assert_auto_system_params_disjoint::<S>(&name);
        let mut access = S::Query::system_access()
            .merge(&S::Resources::resource_accesses())
            .merge(&S::Events::event_accesses());
        if S::NEEDS_WHOLE_WORLD {
            access.needs_whole_world = true;
        }
        // W3-4: stateful system → no ASD row-split (run(&mut self)
        // of a single instance cannot be called concurrently from multiple tasks).
        if std::mem::size_of::<S>() > 0 {
            access.stateful = true;
        }
        // F4b: an event-reading system must be single-task — a persistent cursor
        // shared across ASD row-split chunks would re-read events per chunk. Forcing
        // `stateful` keeps it whole (no row-split), so its adapter-owned cursor store
        // is touched by exactly one task.
        if !access.reads_event.is_empty() {
            access.stateful = true;
        }
        struct Adapter<S: AutoSystem> {
            inner: S,
            cursors: apex_core::EventCursors,
            /// CTX-READS: what a hand-written body may read through its context.
            declared: Option<Box<apex_core::world::DeclaredReads>>,
        }
        impl<S: AutoSystem + 'static> ParSystem for Adapter<S> {
            fn access() -> AccessDescriptor { unreachable!() }
            fn splittable(&self) -> bool {
                // A zero-sized system that reads no events (see `AutoSystemAdapter`).
                std::mem::size_of::<S>() == 0 && S::Events::event_accesses().reads_event.is_empty()
            }
            fn run_split(&self, ctx: SystemContext<'_>) {
                // SAFETY: as in `run`; the box is only read.
                let ctx = match &self.declared {
                    Some(d) => unsafe { ctx.with_declared_reads(&**d) },
                    None => ctx,
                };
                // SAFETY: `splittable` holds only for a zero-sized `S`, and `self.inner` is one.
                unsafe { crate::zero_sized_mut::<S>() }.run(ctx);
            }
            fn run(&mut self, ctx: SystemContext<'_>) {
                // SAFETY: only the adapter touches the world through it - the cursors of the
                // event types the system declared.
                let world = unsafe { ctx.world_ref() };
                // F4b: install the persistent cursor store (single-task ⇒ no alias).
                let ctx = unsafe { ctx.with_event_cursors(std::ptr::addr_of_mut!(self.cursors)) };
                // CTX-READS: a hand-written body checks every safe read of its context against what it
                // declared. SAFETY: the box lives in `self` for the run and never changes after it is built.
                let ctx = match &self.declared {
                    Some(d) => unsafe { ctx.with_declared_reads(&**d) },
                    None => ctx,
                };
                self.inner.run(ctx);
                // Running is reading (see `AutoSystemAdapter::run`).
                unsafe { self.cursors.finish_run(world) };
            }
            fn declare_event_readers(&mut self, world: &mut apex_core::world::World) {
                self.cursors.declare(world, &S::Events::event_accesses().reads_event);
            }
            fn release_event_readers(
                &mut self,
            ) -> Vec<(std::any::TypeId, apex_core::events::EventCursor)> {
                self.cursors.take_all()
            }
        }
        let declared = (S::CONTEXT_READS == apex_core::ContextReads::Checked)
            .then(|| Box::new(apex_core::world::DeclaredReads::new(name.clone(), &access)));
        Self {
            name,
            kind: SystemConfigKind::Auto(
                Box::new(Adapter { inner: s, cursors: apex_core::EventCursors::default(), declared }),
                access,
            ),
            condition: ConditionTree::default(),
            condition_access: AccessDescriptor::new(),
            has_deferred: S::HAS_DEFERRED,
            before_names: Vec::new(),
            after_names: Vec::new(),
        }
    }

    /// Sequential system.
    pub(crate) fn seq<F>(name: impl Into<String>, f: F) -> Self
    where
        F: FnMut(&mut apex_core::world::World) + Send + 'static,
    {
        Self {
            name: name.into(),
            kind: SystemConfigKind::Sequential(Box::new(f)),
            condition: ConditionTree::default(),
            condition_access: AccessDescriptor::new(),
            has_deferred: false,
            before_names: Vec::new(),
            after_names: Vec::new(),
        }
    }

    /// Exclusive system (`system!` with `world: &mut World`).
    ///
    /// Declares FULL access and is registered as Sequential — the scheduler
    /// runs it alone. The name is taken from the system itself. Takes the system value or the
    /// function a stateless exclusive `system!` declares.
    pub fn exclusive<M, T: IntoExclusiveSystem<M>>(system: T) -> Self {
        let mut system = system.into_exclusive_system();
        let name = system.name().to_string();
        Self {
            name,
            kind: SystemConfigKind::Sequential(Box::new(move |w| system.run(w))),
            condition: ConditionTree::default(),
            condition_access: AccessDescriptor::new(),
            has_deferred: false,
            before_names: Vec::new(),
            after_names: Vec::new(),
        }
    }

    /// Plain-fn system: an ordinary function with Bevy-style parameters
    /// (`Res<T>`/`ResMut<T>`/`Query<Q>`/`EventReader<E>`/`EventWriter<E>`/
    /// `&mut Commands`). Access is derived from the parameters, the name from the
    /// function name. Usually invoked implicitly via `add_systems(stage, (fn1, …))`.
    pub fn fn_sys<F, M>(f: F) -> Self
    where
        F: apex_core::SystemParamFunction<M>,
    {
        // PARAM-SELF-CONFLICT: the parameters are built for one run together, so two that borrow
        // one value, one of them mutably, would hold two live borrows of it - refuse the system
        // here, before it can run.
        apex_core::system_param::assert_system_params_disjoint::<F::Param>(
            apex_core::short_system_name::<F>(),
        );
        let mut access = <F::Param as apex_core::SystemParam>::access();
        let reads = access.reads_event.clone();
        // W3-4: a system that keeps something between runs - a closure's captures or the state
        // of its parameters - is one task per run; only a body with neither is row-split, each
        // task through a borrow of its own (ROWSPLIT-SELF-ALIAS).
        let keeps_nothing = std::mem::size_of::<F>() == 0
            && std::mem::size_of::<<F::Param as apex_core::SystemParam>::State>() == 0;
        if !keeps_nothing {
            access.stateful = true;
        }
        let split = keeps_nothing.then_some(split_fn_system::<F, M> as crate::SplitFn);
        let has_deferred = <F::Param as apex_core::SystemParam>::has_deferred();
        let mut f = f;
        // V3: the closure OWNS the per-system state (Query arch-index caches etc.),
        // alive across frames. `State: Send + Sync + Default + 'static`, so the box
        // keeps its existing Send + Sync bounds (no ripple).
        let mut state = <<F::Param as apex_core::SystemParam>::State>::default();
        let func: Box<dyn FnMut(SystemContext<'_>) + Send + Sync> =
            Box::new(move |ctx: SystemContext<'_>| {
                // E5: parameter skip-semantics (Single<Q> etc.) — Bevy
                // validate_param: an invalid parameter silently skips the frame.
                // SAFETY: this system's declared access IS `F::Param::access()` (built from it
                // above), so the scheduler runs nothing conflicting beside it; the validation's
                // borrows end before `get_param` takes its own.
                if !unsafe { <F::Param as apex_core::SystemParam>::validate(&ctx) } {
                    return;
                }
                // SAFETY: as above; `item` is the only borrow taken from `ctx`.
                let item =
                    unsafe { <F::Param as apex_core::SystemParam>::get_param(&ctx, &mut state) };
                f.run(item);
            });
        Self {
            name: apex_core::short_system_name::<F>().to_string(),
            kind: SystemConfigKind::ParClosure { access, func, reads, checked: false, split },
            condition: ConditionTree::default(),
            condition_access: AccessDescriptor::new(),
            has_deferred,
            before_names: Vec::new(),
            after_names: Vec::new(),
        }
    }

    /// Parallel closure (no component access).
    pub(crate) fn par<F>(name: impl Into<String>, f: F) -> Self
    where
        F: FnMut(SystemContext<'_>) + Send + Sync + 'static,
    {
        let mut access = AccessDescriptor::new();
        // W3-4: a closure with captures = state → no ASD row-split.
        if std::mem::size_of::<F>() > 0 {
            access.stateful = true;
        }
        Self {
            name: name.into(),
            kind: SystemConfigKind::ParClosure {
                access,
                func: Box::new(f),
                reads: Vec::new(),
                checked: true,
                split: crate::split_of_closure::<F>(),
            },
            condition: ConditionTree::default(),
            condition_access: AccessDescriptor::new(),
            has_deferred: false,
            before_names: Vec::new(),
            after_names: Vec::new(),
        }
    }

    /// Parallel closure with an explicit AccessDescriptor.
    pub(crate) fn par_access<F>(name: impl Into<String>, access: AccessDescriptor, f: F) -> Self
    where
        F: FnMut(SystemContext<'_>) + Send + Sync + 'static,
    {
        let mut access = access;
        // W3-4: a closure with captures = state → no ASD row-split.
        if std::mem::size_of::<F>() > 0 {
            access.stateful = true;
        }
        Self {
            name: name.into(),
            kind: SystemConfigKind::ParClosure {
                access,
                func: Box::new(f),
                reads: Vec::new(),
                checked: true,
                split: crate::split_of_closure::<F>(),
            },
            condition: ConditionTree::default(),
            condition_access: AccessDescriptor::new(),
            has_deferred: false,
            before_names: Vec::new(),
            after_names: Vec::new(),
        }
    }
}

// ── Free function aliases — short API ───────────────────────

/// An [`AutoSystem`] (a struct, a stateful `system!`, or the function a stateless `system!`
/// declares) registered under `name`, as a [`SystemConfig`] to add conditions to.
///
/// # Panics
///
/// Panics if two of the system's parameters borrow one value and either writes it.
pub fn sys<M, T: IntoAutoSystem<M>>(name: impl Into<String>, s: T) -> SystemConfig {
    SystemConfig::sys(name, s)
}

/// An exclusive system under `name`: a closure over the whole `&mut World`, run alone.
pub fn seq<F>(name: impl Into<String>, f: F) -> SystemConfig
where F: FnMut(&mut apex_core::world::World) + Send + 'static
{
    SystemConfig::seq(name, f)
}

/// A parallel closure under `name` that declares no access.
///
/// It receives the system context but may read nothing through it: a read of data it did not
/// declare panics. Use [`par_access`] to declare what the closure reads and writes.
pub fn par<F>(name: impl Into<String>, f: F) -> SystemConfig
where F: FnMut(SystemContext<'_>) + Send + Sync + 'static
{
    SystemConfig::par(name, f)
}

/// A parallel closure under `name` with an explicit [`AccessDescriptor`].
///
/// `access` must declare everything the closure touches: the scheduler orders and
/// parallelizes it by that declaration alone, and a read through the context of data it does
/// not declare panics.
pub fn par_access<F>(name: impl Into<String>, access: AccessDescriptor, f: F) -> SystemConfig
where F: FnMut(SystemContext<'_>) + Send + Sync + 'static
{
    SystemConfig::par_access(name, access, f)
}

// ── IntoScheduleConfigs — single registration entry (U.3/U.4) ──
//
// The marker parameter `M` distinguishes sources (Bevy-style disambiguation),
// which allows passing HETEROGENEOUS elements into `add_systems` as one tuple:
//   - an `AutoSystem` — a value, or the function a stateless `system!` declares (ADR-022);
//   - an `ExclusiveSystem` — a value/closure, or the function of an exclusive `system!`;
//   - ready-made `SystemConfig` (`sys()`/`seq()`/`.run_if()`…).
// Different markers → different trait instantiations → no coherence conflict.

/// Marker: element is a ready-made `SystemConfig`.
#[doc(hidden)]
pub struct ConfigMarker;
/// Marker: element names an `AutoSystem` (parallel system); `M` is its `IntoAutoSystem` marker.
#[doc(hidden)]
pub struct AutoMarker<M>(std::marker::PhantomData<M>);
/// Marker: element names an `ExclusiveSystem`; `M` is its `IntoExclusiveSystem` marker.
#[doc(hidden)]
pub struct ExclusiveMarker<M>(std::marker::PhantomData<M>);
/// Marker: element is a plain-fn system (`SystemParamFunction`).
/// Not a tuple — otherwise it would overlap with the tuple impl of `IntoScheduleConfigs`.
#[doc(hidden)]
pub struct FnSystemMarker<M>(std::marker::PhantomData<M>);

/// Marker: element is an already-assembled [`ScheduleConfigs`] (e.g. the result
/// of `.chain()`/`.before()`/`.after()`).
#[doc(hidden)]
pub struct ScheduleConfigsMarker;

/// A group of configured systems + their ordering edges — what
/// [`IntoScheduleConfigs`] turns systems/tuples into before registration.
///
/// The ordering methods (`.before()`/`.after()`/`.chain()`) return this type. The order
/// `.chain()` sets between the systems of a group is kept when groups are nested in tuples.
/// Orders by target (`.before(x)`) are stored on each system and resolved by name at
/// `compile()`, so the target may be registered later.
pub struct ScheduleConfigs {
    pub(crate) configs: Vec<SystemConfig>,
    /// Positional ordering edges `(before_idx, after_idx)` within `configs`.
    pub(crate) edges: Vec<(usize, usize)>,
}

impl ScheduleConfigs {
    fn single(cfg: SystemConfig) -> Self {
        Self { configs: vec![cfg], edges: Vec::new() }
    }
}

/// A target for [`IntoScheduleConfigs::before`]/[`IntoScheduleConfigs::after`]:
/// either the SYSTEM itself (typo-proof and rename-safe: the target name is derived
/// from the value's type, exactly the name the scheduler registers) or a system NAME
/// (`&str`/`String`, for names known only at run time). The `Marker` parameter only
/// disambiguates the blanket impls; call sites never name it.
pub trait OrderTarget<Marker> {
    /// The registered-name string this target resolves to at `compile()`.
    fn order_target_name(self) -> String;
}

#[doc(hidden)]
pub struct NameTarget;
#[doc(hidden)]
pub struct FnTarget;
#[doc(hidden)]
pub struct AutoTarget;
#[doc(hidden)]
pub struct ExclusiveTarget;

impl OrderTarget<NameTarget> for String {
    fn order_target_name(self) -> String {
        self
    }
}
impl OrderTarget<NameTarget> for &str {
    fn order_target_name(self) -> String {
        self.to_string()
    }
}
/// Typed: a plain-fn system — the same `short_system_name` the registration
/// derives (`config.rs`), so the edge cannot drift from the actual name.
impl<Marker, F: apex_core::SystemParamFunction<Marker>> OrderTarget<(FnTarget, Marker)> for F {
    fn order_target_name(self) -> String {
        apex_core::short_system_name::<F>().to_string()
    }
}
/// Typed: an [`AutoSystem`](apex_core::AutoSystem) — a struct, a stateful `system!`, or the
/// function a stateless `system!` declares — `AutoSystem::name()`, the registered name.
impl<M, T: IntoAutoSystem<M>> OrderTarget<(AutoTarget, M)> for T {
    fn order_target_name(self) -> String {
        <T::System as AutoSystem>::name().to_string()
    }
}
/// Typed: an [`ExclusiveSystem`](apex_core::ExclusiveSystem) — a struct, a stateful exclusive
/// `system!`, or the function a stateless one declares — `ExclusiveSystem::name()`,
/// the name [`SystemConfig::exclusive`] registers it under.
impl<M, T: IntoExclusiveSystem<M>> OrderTarget<(ExclusiveTarget, M)> for T {
    fn order_target_name(self) -> String {
        self.into_exclusive_system().name().to_string()
    }
}

/// Conversion of systems/tuples into [`ScheduleConfigs`] — the single entry
/// point for `add_systems`.
///
/// Implemented for `SystemConfig`, bare `AutoSystem`/`ExclusiveSystem`/plain-fn
/// systems, [`ScheduleConfigs`], and tuples of up to 12 elements. The ordering
/// methods (`before`/`after`/`chain`) declare dependencies directly on the configs
/// (the Bevy idiom); targets are TYPED (`.after(other_system)`) or names; the
/// string-based `Scheduler::before/after/chain` remains for ordering by names known
/// only at run time.
pub trait IntoScheduleConfigs<M>: Sized {
    /// Turn into a group of configs (for `add_systems`).
    fn into_configs(self) -> ScheduleConfigs;

    /// Declare that THIS system (or all systems of the group) run BEFORE the
    /// target system — the system value itself (typed, typo-proof) or its
    /// name. Resolved at `compile()` (forward references allowed).
    fn before<TM>(self, target: impl OrderTarget<TM>) -> ScheduleConfigs {
        let mut c = self.into_configs();
        let name = target.order_target_name();
        for cfg in &mut c.configs {
            cfg.before_names.push(name.clone());
        }
        c
    }

    /// Declare that THIS system (or all systems of the group) run AFTER the
    /// target system (the system value itself, or its name). Resolved at
    /// `compile()`.
    fn after<TM>(self, target: impl OrderTarget<TM>) -> ScheduleConfigs {
        let mut c = self.into_configs();
        let name = target.order_target_name();
        for cfg in &mut c.configs {
            cfg.after_names.push(name.clone());
        }
        c
    }

    /// Chain the systems of the group: `a → b → c` (each after the previous).
    /// A no-op for a single element. Positional (by order in the tuple); no
    /// names needed.
    fn chain(self) -> ScheduleConfigs {
        let mut c = self.into_configs();
        for i in 0..c.configs.len().saturating_sub(1) {
            c.edges.push((i, i + 1));
        }
        c
    }
}

impl IntoScheduleConfigs<ScheduleConfigsMarker> for ScheduleConfigs {
    fn into_configs(self) -> ScheduleConfigs {
        self
    }
}

impl IntoScheduleConfigs<ConfigMarker> for SystemConfig {
    fn into_configs(self) -> ScheduleConfigs {
        ScheduleConfigs::single(self)
    }
}

impl<M, T: IntoAutoSystem<M>> IntoScheduleConfigs<AutoMarker<M>> for T {
    fn into_configs(self) -> ScheduleConfigs {
        let system = self.into_auto_system();
        ScheduleConfigs::single(SystemConfig::sys_value(
            <T::System as AutoSystem>::name(),
            system,
        ))
    }
}

impl<M, T: IntoExclusiveSystem<M>> IntoScheduleConfigs<ExclusiveMarker<M>> for T {
    fn into_configs(self) -> ScheduleConfigs {
        ScheduleConfigs::single(SystemConfig::exclusive(self))
    }
}

/// The row-split runner of a plain-fn system that keeps nothing: neither the function nor the
/// state of its parameters has a byte, so each task makes its own of both.
fn split_fn_system<F, M>(ctx: SystemContext<'_>)
where
    F: apex_core::SystemParamFunction<M>,
{
    // SAFETY: chosen only when `F` and its parameter state are zero-sized (`SystemConfig::fn_sys`).
    let f = unsafe { crate::zero_sized_mut::<F>() };
    let mut state = <<F::Param as apex_core::SystemParam>::State>::default();
    // SAFETY: as in `SystemConfig::fn_sys`: the system's declared access is its parameters'.
    if !unsafe { <F::Param as apex_core::SystemParam>::validate(&ctx) } {
        return;
    }
    // SAFETY: as above; `item` is the only borrow taken from `ctx`.
    let item = unsafe { <F::Param as apex_core::SystemParam>::get_param(&ctx, &mut state) };
    f.run(item);
}

/// Plain-fn system: `fn movement(time: Res<Time>, q: Query<…>)` →
/// `add_systems(stage, (movement, …))`. The marker carries the signature
/// `fn(P1, …)`, so coherence does not conflict with the Auto/Exclusive impls.
impl<F, M> IntoScheduleConfigs<FnSystemMarker<M>> for F
where
    F: apex_core::SystemParamFunction<M>,
{
    fn into_configs(self) -> ScheduleConfigs {
        ScheduleConfigs::single(SystemConfig::fn_sys(self))
    }
}

/// Builder methods directly on a plain-fn system (like Bevy's
/// `IntoSystemConfigs`): `movement.run_if(in_state(Game::Playing))` — without
/// wrapping in `SystemConfig::fn_sys`. (The ordering `.before()/.after()/.chain()`
/// are available via [`IntoScheduleConfigs`].)
pub trait FnSystemExt<M>: apex_core::SystemParamFunction<M> + Sized {
    /// Turn the fn into a [`SystemConfig`] (name from the function name).
    fn into_config(self) -> SystemConfig {
        SystemConfig::fn_sys(self)
    }

    /// Run condition (see [`SystemConfig::run_if`]).
    fn run_if<C>(self, cond: C) -> SystemConfig
    where
        C: Fn(&apex_core::world::World) -> bool + Send + Sync + 'static,
    {
        self.into_config().run_if(cond)
    }

    /// Run condition of a ready-made [`Condition`](crate::Condition) (`resource_exists`,
    /// `every_n_frames`, `.not()`, ...), which declares what it reads (see
    /// [`SystemConfig::run_if_cond`]).
    fn run_if_cond<C: crate::Condition>(self, cond: C) -> SystemConfig {
        self.into_config().run_if_cond(cond)
    }

    /// Run when this condition holds OR the conditions before it do; as the first condition it
    /// is the whole condition (see [`SystemConfig::or_else`]).
    fn or_else<C>(self, cond: C) -> SystemConfig
    where
        C: Fn(&apex_core::world::World) -> bool + Send + Sync + 'static,
    {
        self.into_config().or_else(cond)
    }

    /// [`or_else`](Self::or_else) with a ready-made [`Condition`](crate::Condition).
    fn or_else_cond<C: crate::Condition>(self, cond: C) -> SystemConfig {
        self.into_config().or_else_cond(cond)
    }

    /// The body parallelizes itself with `par_for_each`: the scheduler does not also split it
    /// across tasks (see [`SystemConfig::par_for_each_used`]).
    fn par_for_each_used(self) -> SystemConfig {
        self.into_config().par_for_each_used()
    }
}

impl<F, M> FnSystemExt<M> for F where F: apex_core::SystemParamFunction<M> {}

macro_rules! impl_into_schedule_configs_tuple {
    ($($T:ident : $M:ident),+) => {
        impl<$($T, $M),+> IntoScheduleConfigs<($($M,)+)> for ($($T,)+)
        where
            $( $T: IntoScheduleConfigs<$M>, )+
        {
            #[allow(non_snake_case)]
            fn into_configs(self) -> ScheduleConfigs {
                let ($($T,)+) = self;
                let mut configs: Vec<SystemConfig> = Vec::new();
                let mut edges: Vec<(usize, usize)> = Vec::new();
                $(
                    // Merge: shift the child group's positional edges by the
                    // current count of already-accumulated configs, so nested
                    // `.chain()` calls survive the flatten.
                    let mut sub = $T.into_configs();
                    let offset = configs.len();
                    for (a, b) in sub.edges.drain(..) {
                        edges.push((a + offset, b + offset));
                    }
                    configs.append(&mut sub.configs);
                )+
                ScheduleConfigs { configs, edges }
            }
        }
    };
}

impl_into_schedule_configs_tuple!(A: MA);
impl_into_schedule_configs_tuple!(A: MA, B: MB);
impl_into_schedule_configs_tuple!(A: MA, B: MB, C: MC);
impl_into_schedule_configs_tuple!(A: MA, B: MB, C: MC, D: MD);
impl_into_schedule_configs_tuple!(A: MA, B: MB, C: MC, D: MD, E: ME);
impl_into_schedule_configs_tuple!(A: MA, B: MB, C: MC, D: MD, E: ME, F: MF);
impl_into_schedule_configs_tuple!(A: MA, B: MB, C: MC, D: MD, E: ME, F: MF, G: MG);
impl_into_schedule_configs_tuple!(A: MA, B: MB, C: MC, D: MD, E: ME, F: MF, G: MG, H: MH);
impl_into_schedule_configs_tuple!(A: MA, B: MB, C: MC, D: MD, E: ME, F: MF, G: MG, H: MH, I: MI);
impl_into_schedule_configs_tuple!(A: MA, B: MB, C: MC, D: MD, E: ME, F: MF, G: MG, H: MH, I: MI, J: MJ);
impl_into_schedule_configs_tuple!(A: MA, B: MB, C: MC, D: MD, E: ME, F: MF, G: MG, H: MH, I: MI, J: MJ, K: MK);
impl_into_schedule_configs_tuple!(A: MA, B: MB, C: MC, D: MD, E: ME, F: MF, G: MG, H: MH, I: MI, J: MJ, K: MK, L: ML);
