use super::*;

impl Scheduler {
    /// Creates an empty scheduler with the standard stage order.
    pub fn new() -> Self {
        static NEXT_SCHEDULER_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            scheduler_id: NEXT_SCHEDULER_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            systems: Vec::new(),
            system_indices: FxHashMap::default(),
            next_id: 0,
            execution_plan: None,
            first_window: apex_core::Tick::ZERO,
            windows_checked_at: apex_core::Tick::ZERO,
            stage_cost_ema_ns: Vec::new(),
            stage_ran_seq: Vec::new(),
            dependency_graph: Graph::new(),
            graph_nodes: FxHashMap::default(),
            edge_set: FxHashSet::default(),
            edge_info: Vec::new(),
            graph_dirty: false,
            explicit_orderings: FxHashSet::default(),
            order_free_pairs: FxHashSet::default(),
            barrier_ids: Vec::new(),
            pending_orderings: Vec::new(),
            seq_system_indices: Vec::new(),
            par_system_indices: Vec::new(),
            system_archetype_indices: FxHashMap::default(),
            cached_archetype_count: 0,
            cached_world_id: 0,
            startup_completed: false,
            stage_order: None,
            default_stage_label: StageLabel::Update,
            type_names: FxHashMap::default(),
            type_names_seen: (0, 0),
            event_ordering_enabled: true,
            last_added_system_id: None,
            scope_condition: None,
            scratch_arch_lengths: Vec::new(),
            scratch_arch_indices: Vec::new(),
            scratch_schedule: Vec::new(),
            scratch_sys_infos: Vec::new(),
            scratch_tasks: Vec::new(),
            scratch_skipped: FxHashSet::default(),
            deterministic_spawn: false,
            system_spawn_history: FxHashMap::default(),
            deterministic_overflow_count: 0,
            system_last_run: FxHashMap::default(),
            parallel_policy: ParallelPolicy::default(),
            event_readers_declared: true,
            released_event_readers: Vec::new(),
        }
    }

    /// This scheduler's id, unique within the process. A [`SystemId`] means something only in
    /// the scheduler that issued it; a caller that keeps ids across calls (a script engine
    /// re-registering its systems) checks it is handed the same scheduler.
    pub fn id(&self) -> u64 {
        self.scheduler_id
    }

    /// D6: this system's change-detection baseline — the tick at which it last ran, or
    /// `first_window` if it has not run yet (first run sees everything as new). Read when
    /// building the system's `SystemContext`.
    #[inline]
    pub(crate) fn system_window(&self, sys_id: SystemId) -> apex_core::Tick {
        self.system_last_run
            .get(&sys_id)
            .copied()
            .unwrap_or(self.first_window)
    }

    /// EXCL-CHANGED: evaluate system `idx`'s run condition inside the condition's OWN change
    /// window, then move that window to now. A condition reads the `&World` it is handed, so
    /// the world's window is set around the check and restored after it.
    pub(crate) fn check_run_condition(&mut self, idx: usize, world: &mut World) -> bool {
        let system = &mut self.systems[idx];
        if system.run_condition.is_always() {
            return true;
        }
        let now = world.current_tick();
        let window = system
            .condition_last_run
            .unwrap_or_else(|| apex_core::Tick::first_window(now));
        let outer = world.last_run_tick();
        world.set_last_run_tick(window);
        let pass = system.run_condition.evaluate(world);
        world.set_last_run_tick(outer);
        system.condition_last_run = Some(now);
        pass
    }

    /// Clamp every stored change window into the `Tick::MAX_CHANGE_AGE` range from `current`,
    /// as [`World::check_change_ticks`] clamps the rows. A system gated off for longer than
    /// that would otherwise compare against a tick 2³¹ behind and read an arbitrary half of the
    /// world as changed. [`run`](Self::run) calls it every 2²⁶ ticks; a loop of its own that
    /// drives the world's tick calls it alongside `World::check_change_ticks`.
    pub fn check_change_ticks(&mut self, current: apex_core::Tick) {
        for window in self.system_last_run.values_mut() {
            window.check_against(current);
        }
        for window in self.systems.iter_mut().filter_map(|s| s.condition_last_run.as_mut()) {
            window.check_against(current);
        }
        self.windows_checked_at = current;
    }

    /// Clamp the windows when 2²⁶ ticks have passed since the last clamp (the world's own
    /// interval). Called at the frame boundary.
    pub(crate) fn check_change_ticks_when_due(&mut self, current: apex_core::Tick) {
        const CHECK_INTERVAL: u32 = 1 << 26;
        if current.0.wrapping_sub(self.windows_checked_at.0) >= CHECK_INTERVAL {
            self.check_change_ticks(current);
        }
    }

    /// D6: advance the baseline of every system that RAN this stage (the `enabled` set)
    /// to `this_run`. Skipped systems are absent from `enabled`, so their baseline is
    /// left untouched — that is the whole point: a gated system's window reaches back to
    /// when it last ran, across the frames it sat out.
    #[inline]
    pub(crate) fn advance_system_windows(
        &mut self,
        enabled: &FxHashSet<SystemId>,
        this_run: apex_core::Tick,
    ) {
        for &sys_id in enabled {
            self.system_last_run.insert(sys_id, this_run);
        }
    }

    /// With [deterministic spawning](Self::set_deterministic_spawn) on: how many times a
    /// system spawned more entities than its id block (and reserve) could hold, so the extra
    /// ids came from the shared allocator and were not deterministic. Each time also logs a
    /// throttled warning. Stays 0 while spawning is deterministic. For tests and diagnostics.
    #[inline]
    pub fn deterministic_overflow_count(&self) -> u64 {
        self.deterministic_overflow_count
    }

    /// Sets how the scheduler decides whether a group of parallel systems runs on several
    /// threads or on one.
    ///
    /// [`ParallelPolicy::CostModel`] (default) lets the measured dispatch-time EMA
    /// decide once warm. [`ParallelPolicy::Fixed`] opts out of the EMA gates and
    /// decides purely from entity counts — deterministic frame-to-frame, for
    /// pathological-EMA stages or when a reproducible dispatch decision is required.
    /// The explicit floor (`ChunkConfig::stage_parallel_min_entities`) applies under
    /// both.
    pub fn set_parallel_policy(&mut self, policy: ParallelPolicy) -> &mut Self {
        self.parallel_policy = policy;
        self
    }

    /// The active [`ParallelPolicy`].
    #[inline]
    pub fn parallel_policy(&self) -> ParallelPolicy {
        self.parallel_policy
    }

    /// Turns deterministic entity-id assignment for parallel spawning on or off.
    ///
    /// Systems that run in parallel and spawn through `Commands` reserve ids at the same time,
    /// so by default which entity gets which id can differ from run to run. When on, each
    /// command-emitting system draws its ids from a block of its own, and the same world with
    /// the same inputs gets the same ids on every run - for replays, rollback networking and
    /// reproducible tests. It costs some id space (more under heavy despawn and respawn), so it
    /// is off by default. See [`deterministic_overflow_count`](Self::deterministic_overflow_count)
    /// for the case a block runs out.
    pub fn set_deterministic_spawn(&mut self, on: bool) -> &mut Self {
        self.deterministic_spawn = on;
        self
    }

    /// Whether [deterministic spawning](Self::set_deterministic_spawn) is on.
    #[inline]
    pub fn deterministic_spawn(&self) -> bool {
        self.deterministic_spawn
    }

    /// D8b: adaptive per-system block size — `None` (never dispatched) → a generous
    /// initial guess; `Some(0)` (observed non-spawning) → no block; else observed
    /// peak ×2 (slack so steady-state never overflows), clamped to a small floor.
    pub(crate) fn block_size_for(&self, sys_id: SystemId) -> u32 {
        const INITIAL: u32 = 256;
        const FLOOR: u32 = 8;
        match self.system_spawn_history.get(&sys_id) {
            None => INITIAL,
            Some(&0) => 0,
            Some(&v) => v.saturating_mul(2).max(FLOOR),
        }
    }

    /// D8b overflow frontier: the id-block actually SEEDED per system = the adaptive
    /// [`block_size_for`] PLUS an escrow margin. The escrow is a rank-deterministic,
    /// contention-free private tail: a spike that exceeds the adaptive block still
    /// draws DETERMINISTIC ids from the escrow instead of falling to the shared,
    /// non-deterministic path — extending the single-binary determinism guarantee
    /// (ADR-001) from "steady-state only" to "steady-state + spikes within the escrow".
    /// The unused escrow tail is reclaimed each stage ([`commit_spawn_history`]), so the
    /// id-space stays bounded. Beyond block+escrow, the reserve falls through LOUDLY
    /// (telemetry). Escrow = half the block (a modest margin — the block is already
    /// 2× the observed peak, so this covers a ~3× peak spike; kept modest so the extra
    /// reclaim churn stays small on this opt-in path). Returns 0 iff the block is 0.
    pub(crate) fn seed_size_for(&self, sys_id: SystemId) -> u32 {
        const ESCROW_FLOOR: u32 = 8;
        let block = self.block_size_for(sys_id);
        if block == 0 {
            return 0;
        }
        let escrow = (block / 2).max(ESCROW_FLOOR);
        block.saturating_add(escrow)
    }

    /// D8b: after a stage applies (`flush` grew records), for each seeded system:
    /// (1) fold its observed spawn count (block size − remaining) into the adaptive-
    /// sizing history — `reserver` shares the block cursor with the one handed to the
    /// system, so `block_remaining` reflects consumption; on overflow (remaining 0)
    /// `used == size`, so the next block doubles toward demand; (2) reclaim the block's
    /// UNUSED tail to the reuse pool — reserved-but-not-spawned indices go back to the
    /// free-list (in rank order → deterministic), keeping the id-space bounded under
    /// despawn+respawn churn. Drains `seeded`.
    pub(crate) fn commit_spawn_history(
        &mut self,
        seeded: &mut Vec<(SystemId, u32, apex_core::entity::EntityReserver)>,
        world: &mut World,
    ) {
        for (sys_id, size, reserver) in seeded.drain(..) {
            // D8b overflow telemetry (§0.2a — loud, not silent): the system exhausted
            // its block AND its escrow and fell to the shared, non-deterministic path.
            // Its overflow ids this frame are NOT run-to-run deterministic. Count every
            // occurrence (diagnostics) and warn once per process (throttled).
            if reserver.block_overflowed() {
                self.deterministic_overflow_count =
                    self.deterministic_overflow_count.saturating_add(1);
                apex_core::warn_once!(
                    "deterministic_spawn: a system exhausted its id block + escrow and \
                     fell back to the shared allocator — this frame's overflow entity ids \
                     are NOT run-to-run deterministic. The block grows next frame; if this \
                     recurs, the spawn spike exceeds the adaptive block + escrow margin."
                );
            }
            let used = size - reserver.block_remaining().unwrap_or(0);
            self.system_spawn_history.insert(sys_id, used);
            world.reclaim_entity_block_tail(&reserver.unused_block_ids());
        }
    }

    // ── Registration ────────────────────────────────────────────
    //
    // The ONLY public entry point is `add_systems(label, …)` (+ the constructors
    // `sys`/`seq`/`par`/`par_access` and bare identifiers). The methods below are
    // internal building blocks and the backbone of the internal tests; the public
    // zoo of 15 add_* variants was removed by the API revision of 2026-06-12.

    /// Register a Sequential system (full &mut World).
    /// Stage is `default_stage_label` (`Update` by default).
    #[cfg(test)]
    pub(crate) fn add_system<F>(&mut self, name: impl Into<String>, func: F) -> SystemBuilder<'_>
    where
        F: FnMut(&mut World) + Send + 'static,
    {
        self.add_system_to_stage(name, func, self.default_stage_label.clone())
    }

    /// Register a Sequential system in the given stage.
    /// Test-only builder helper — production code uses `add_systems` + `seq()`.
    #[cfg(test)]
    pub(crate) fn add_system_to_stage<F>(
        &mut self,
        name: impl Into<String>,
        func: F,
        stage_label: StageLabel,
    ) -> SystemBuilder<'_>
    where
        F: FnMut(&mut World) + Send + 'static,
    {
        let id = SystemId(self.next_id);
        self.next_id += 1;
        self.last_added_system_id = Some(id);
        let index = self.systems.len();
        self.systems.push(SystemDescriptor {
            id,
            name: name.into(),
            kind: SystemKind::Sequential(Box::new(func)),
            after: Vec::new(),
            before: Vec::new(),
            stage_label,
            run_condition: ConditionTree::default(),
            condition_last_run: None,
            apply_deferred_after: false,
            has_deferred: false,
        });
        self.system_indices.insert(id, index);
        self.seq_system_indices.push(index);
        self.invalidate_plan();
        self.merge_scope_condition(id);
        SystemBuilder {
            scheduler: self,
            id,
        }
    }

    /// Register a Sequential system in the Startup stage (runs once).
    #[cfg(test)]
    pub(crate) fn add_startup_system<F>(&mut self, name: impl Into<String>, func: F) -> SystemBuilder<'_>
    where
        F: FnMut(&mut World) + Send + 'static,
    {
        let name_str = name.into();
        if self.startup_completed {
            log::warn!(
                "add_startup_system: `{}` added after Startup already completed — will never run",
                name_str
            );
        }
        self.add_system_to_stage(name_str, func, StageLabel::Startup)
    }

    /// Register an AutoSystem.
    /// Stage is `default_stage_label` (`Update` by default).
    #[cfg(test)]
    pub(crate) fn add_auto_system<M, T>(&mut self, name: impl Into<String>, system: T) -> SystemBuilder<'_>
    where
        T: apex_core::IntoAutoSystem<M>,
    {
        self.add_auto_system_to_stage(name, system, self.default_stage_label.clone())
    }

    /// Register an AutoSystem in the given stage.
    #[cfg(test)]
    pub(crate) fn add_auto_system_to_stage<M, T>(
        &mut self,
        name: impl Into<String>,
        system: T,
        stage_label: StageLabel,
    ) -> SystemBuilder<'_>
    where
        T: apex_core::IntoAutoSystem<M>,
    {
        self.add_auto_system_value_to_stage(name, system.into_auto_system(), stage_label)
    }

    #[cfg(test)]
    fn add_auto_system_value_to_stage<S>(
        &mut self,
        name: impl Into<String>,
        system: S,
        stage_label: StageLabel,
    ) -> SystemBuilder<'_>
    where
        S: AutoSystem + 'static,
    {
        let name = name.into();
        apex_core::system_param::assert_auto_system_params_disjoint::<S>(&name);
        let id = SystemId(self.next_id);
        self.next_id += 1;
        self.last_added_system_id = Some(id);
        let mut access = S::Query::system_access()
            .merge(&S::Resources::resource_accesses())
            .merge(&S::Events::event_accesses());
        if S::NEEDS_WHOLE_WORLD {
            access.needs_whole_world = true;
        }
        // W3-4: a stateful system is not split by ASD row-split — multiple
        // tasks would call run(&mut self) on one instance concurrently.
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
        let declared = (S::CONTEXT_READS == apex_core::ContextReads::Checked)
            .then(|| Box::new(apex_core::world::DeclaredReads::new(name.clone(), &access)));
        let adapter =
            AutoSystemAdapter { inner: system, cursors: apex_core::EventCursors::default(), declared };
        let index = self.systems.len();
        self.systems.push(SystemDescriptor {
            id,
            name,
            kind: SystemKind::Parallel {
                system: Box::new(adapter),
                access,
            },
            after: Vec::new(),
            before: Vec::new(),
            stage_label,
            run_condition: ConditionTree::default(),
            condition_last_run: None,
            apply_deferred_after: false,
            has_deferred: S::HAS_DEFERRED,
        });
        self.system_indices.insert(id, index);
        self.par_system_indices.push(index);
        self.invalidate_plan();
        self.merge_scope_condition(id);
        SystemBuilder {
            scheduler: self,
            id,
        }
    }

    /// Register an AutoSystem in the Startup stage.
    #[cfg(test)]
    pub(crate) fn add_startup_auto_system<M, T>(&mut self, name: impl Into<String>, system: T) -> SystemBuilder<'_>
    where
        T: apex_core::IntoAutoSystem<M>,
    {
        let name_str = name.into();
        if self.startup_completed {
            log::warn!(
                "add_startup_auto_system: `{}` added after Startup already completed — will never run",
                name_str
            );
        }
        self.add_auto_system_to_stage(name_str, system, StageLabel::Startup)
    }

    /// Register a ParSystem.
    /// Stage is `default_stage_label` (`Update` by default).
    #[allow(dead_code)]
    pub(crate) fn add_par_system<S: ParSystem + 'static>(
        &mut self,
        name: impl Into<String>,
        system: S,
    ) -> SystemId {
        self.add_par_system_to_stage(name, system, self.default_stage_label.clone())
    }

    /// Register a ParSystem in the given stage.
    #[allow(dead_code)]
    pub(crate) fn add_par_system_to_stage<S: ParSystem + 'static>(
        &mut self,
        name: impl Into<String>,
        system: S,
        stage_label: StageLabel,
    ) -> SystemId {
        let id = SystemId(self.next_id);
        self.next_id += 1;
        self.last_added_system_id = Some(id);
        let mut access = S::access();
        // W3-4: a stateful system → no ASD row-split.
        if std::mem::size_of::<S>() > 0 {
            access.stateful = true;
        }
        let index = self.systems.len();
        self.systems.push(SystemDescriptor {
            id,
            name: name.into(),
            kind: SystemKind::Parallel {
                system: Box::new(system),
                access,
            },
            after: Vec::new(),
            before: Vec::new(),
            stage_label,
            run_condition: ConditionTree::default(),
            condition_last_run: None,
            apply_deferred_after: false,
            has_deferred: false,
        });
        self.system_indices.insert(id, index);
        self.par_system_indices.push(index);
        self.invalidate_plan();
        self.merge_scope_condition(id);
        id
    }

    /// Register a ParSystem in the Startup stage.
    #[allow(dead_code)]
    pub(crate) fn add_startup_par_system<S: ParSystem + 'static>(
        &mut self,
        name: impl Into<String>,
        system: S,
    ) -> SystemId {
        self.add_par_system_to_stage(name, system, StageLabel::Startup)
    }


    /// Register a parallel closure system with explicit access.
    ///
    /// `access` describes which components/resources/events the system reads
    /// and writes — the scheduler uses this to resolve conflicts.
    ///
    /// Stage is `default_stage_label` (`Update` by default).
    ///
    /// ```
    /// # use apex_core::prelude::*;
    /// # use apex_core::access_desc;
    /// # use apex_scheduler::{Scheduler, StageLabel};
    /// # let mut sched = Scheduler::new();
    /// # #[derive(Component)] struct Pos { x: f32, y: f32 }
    /// # #[derive(Component)] struct Vel { x: f32, y: f32 }
    /// sched.add_par_access(
    ///     "physics",
    ///     access_desc!(read<Vel>, write<Pos>),
    ///     |ctx| {
    ///         // SAFETY: the access is declared just above; nothing else borrows it here.
    ///         unsafe { ctx.query_unchecked::<(&Vel, &mut Pos)>() }.for_each_mut(|_, (v, mut p)| {
    ///             p.x += v.x;
    ///         });
    ///     },
    /// );
    /// ```
    #[cfg(test)]
    pub(crate) fn add_par_access<F>(
        &mut self,
        name: impl Into<String>,
        access: AccessDescriptor,
        func: F,
    ) -> SystemBuilder<'_>
    where
        F: FnMut(SystemContext<'_>) + Send + Sync + 'static,
    {
        self.add_par_access_to_stage(name, access, func, self.default_stage_label.clone())
    }

    /// Register a parallel closure system with explicit access
    /// in the given stage.
    #[cfg(test)]
    fn add_par_access_to_stage<F>(
        &mut self,
        name: impl Into<String>,
        access: AccessDescriptor,
        func: F,
        stage_label: StageLabel,
    ) -> SystemBuilder<'_>
    where
        F: FnMut(SystemContext<'_>) + Send + Sync + 'static,
    {
        let id = SystemId(self.next_id);
        self.next_id += 1;
        self.last_added_system_id = Some(id);
        let mut access = access;
        // W3-4: a capturing closure = state → no ASD row-split.
        if std::mem::size_of::<F>() > 0 {
            access.stateful = true;
        }
        let name = name.into();
        let system = FnParSystem::new(Box::new(func), access.clone())
            .checked(&name)
            .with_split(split_of_closure::<F>());
        let index = self.systems.len();
        self.systems.push(SystemDescriptor {
            id,
            name,
            kind: SystemKind::Parallel {
                system: Box::new(system),
                access,
            },
            after: Vec::new(),
            before: Vec::new(),
            stage_label,
            run_condition: ConditionTree::default(),
            condition_last_run: None,
            apply_deferred_after: false,
            has_deferred: false,
        });
        self.system_indices.insert(id, index);
        self.par_system_indices.push(index);
        self.invalidate_plan();
        self.merge_scope_condition(id);
        SystemBuilder {
            scheduler: self,
            id,
        }
    }

    // ── Dynamic (runtime-declared access) registration ─────────
    //
    // The lower layer of registration: a system built from an explicit
    // `AccessDescriptor` + a runner closure, instead of a typed `AutoSystem`
    // whose access is derived from `SystemParam` types at compile time. The typed
    // `add_systems` path is the compile-time special case; both converge on the
    // same `SystemDescriptor` backbone. Foundation for scripting / agent-IPC,
    // whose access is known only at runtime (query strings, hot-reload).
    //
    // §0.2a contract: the caller MUST declare every component/resource/event the
    // runner touches. An under-declared access is a data race under parallelism —
    // exactly as for any hand-written `AccessDescriptor` (`add_par_access`).

    /// Register a `Send` runner with an explicit access — dispatched to a rayon
    /// worker like any parallel system. For systems whose access is known only at run time
    /// (scripts, tools). Runs in `StageLabel::Update`. Returns the new system's [`SystemId`]
    /// (for later removal).
    ///
    /// `access` must declare everything the runner touches: the scheduler orders and
    /// parallelizes it by that declaration alone. A read through the context of data it does
    /// not declare panics.
    pub fn add_dynamic_system<F>(
        &mut self,
        name: impl Into<String>,
        access: AccessDescriptor,
        runner: F,
    ) -> SystemId
    where
        F: FnMut(SystemContext<'_>) + Send + Sync + 'static,
    {
        self.add_dynamic_system_to_stage(name, access, runner, self.default_stage_label.clone())
    }

    /// [`add_dynamic_system`](Self::add_dynamic_system) in a specific stage.
    pub fn add_dynamic_system_to_stage<F>(
        &mut self,
        name: impl Into<String>,
        mut access: AccessDescriptor,
        runner: F,
        stage_label: StageLabel,
    ) -> SystemId
    where
        F: FnMut(SystemContext<'_>) + Send + Sync + 'static,
    {
        // A runtime-declared runner is opaque to row-split: its effects are not
        // provably confined to a query partition, so it must run single-task.
        access.stateful = true;
        let has_deferred = access.uses_commands;
        let name = name.into();
        let system = FnParSystem::new(Box::new(runner), access.clone()).checked(&name);
        self.push_descriptor(
            name,
            SystemKind::Parallel { system: Box::new(system), access },
            stage_label,
            has_deferred,
        )
    }

    /// Register a runner that need not be `Send`, with an explicit access. It runs on the thread
    /// that registers it, never on a worker; its access still drives conflict detection,
    /// so the scheduler serializes it against conflicting systems (and against other systems
    /// of this kind). Runs in `StageLabel::Update`. Returns the new system's [`SystemId`].
    ///
    /// As for [`add_dynamic_system`](Self::add_dynamic_system), `access` must declare
    /// everything the runner touches.
    ///
    /// The scheduler stays `Send`. If it is moved to another thread, [`run`](Self::run) panics
    /// there when it reaches this system, and dropping the scheduler there leaks the runner
    /// instead of running its destructor off its own thread.
    pub fn add_dynamic_nonsend_system<F>(
        &mut self,
        name: impl Into<String>,
        access: AccessDescriptor,
        runner: F,
    ) -> SystemId
    where
        F: FnMut(SystemContext<'_>) + 'static,
    {
        self.add_dynamic_nonsend_system_to_stage(
            name,
            access,
            runner,
            self.default_stage_label.clone(),
        )
    }

    /// [`add_dynamic_nonsend_system`](Self::add_dynamic_nonsend_system) in a specific stage.
    pub fn add_dynamic_nonsend_system_to_stage<F>(
        &mut self,
        name: impl Into<String>,
        mut access: AccessDescriptor,
        runner: F,
        stage_label: StageLabel,
    ) -> SystemId
    where
        F: FnMut(SystemContext<'_>) + 'static,
    {
        access.stateful = true;
        let has_deferred = access.uses_commands;
        let name = name.into();
        let declared = Box::new(apex_core::world::DeclaredReads::new(name.clone(), &access));
        let system = FnNonSendSystem { func: Box::new(runner), access: access.clone(), declared };
        let system = crate::NonSendBox::new(Box::new(system), name.to_string());
        self.push_descriptor(
            name,
            SystemKind::NonSend { system, access },
            stage_label,
            has_deferred,
        )
    }

    /// Shared backbone for the dynamic registration entry points: push one
    /// `SystemDescriptor`, index it, and invalidate the plan.
    ///
    /// Both dynamic kinds (`Parallel` and `NonSend`) are ACCESS-DECLARED, so they
    /// join `par_system_indices` — normal conflict detection resolves their
    /// ordering (`compile.rs`), and they group before the sequential barrier.
    /// Only full-world `Sequential` systems (no access) belong in
    /// `seq_system_indices` (the global barrier). A `NonSend` system declares
    /// access exactly like `Parallel`; it merely executes on the main thread.
    fn push_descriptor(
        &mut self,
        name: String,
        kind: SystemKind,
        stage_label: StageLabel,
        has_deferred: bool,
    ) -> SystemId {
        let id = SystemId(self.next_id);
        self.next_id += 1;
        self.last_added_system_id = Some(id);
        let index = self.systems.len();
        self.systems.push(SystemDescriptor {
            id,
            name,
            kind,
            after: Vec::new(),
            before: Vec::new(),
            stage_label,
            run_condition: ConditionTree::default(),
            condition_last_run: None,
            apply_deferred_after: false,
            has_deferred,
        });
        self.system_indices.insert(id, index);
        self.par_system_indices.push(index);
        self.invalidate_plan();
        self.merge_scope_condition(id);
        id
    }

    /// Remove a previously-registered system by its [`SystemId`]. Returns `true`
    /// if a system with that id existed and was removed.
    ///
    /// Removing a system shifts the positional `systems` vector, so the id→index
    /// map and the seq/par index lists are rebuilt, the id is dropped from every
    /// id-keyed structure, and any ordering edge referencing it is pruned. The
    /// incremental dependency graph is reset (the next [`compile`](Self::compile)
    /// rebuilds it from the surviving systems) — robust and cheaper to reason
    /// about than surgical node/edge deletion, and hot-reload is infrequent.
    ///
    /// `SystemId`s are monotonic and never reused, so surviving systems keep their
    /// ids (only their positions change). Intended for dynamic reconfiguration
    /// such as script hot-reload (re-registering a script's systems).
    pub fn remove_system(&mut self, id: SystemId) -> bool {
        let Some(&index) = self.system_indices.get(&id) else {
            return false;
        };

        // 1. Drop the descriptor, preserving the relative order of the rest. Its event
        //    cursors go back to their queues on the next run (that holds the world):
        //    a cursor nobody advances would hold every later event of its type.
        let mut removed = self.systems.remove(index);
        if let SystemKind::Parallel { system, .. } = &mut removed.kind {
            self.released_event_readers.extend(system.release_event_readers());
        }

        // 2. Rebuild the id→index map and the seq/par index lists (positions of
        //    every system after `index` shifted down by one).
        self.system_indices.clear();
        self.seq_system_indices.clear();
        self.par_system_indices.clear();
        for (i, sys) in self.systems.iter().enumerate() {
            self.system_indices.insert(sys.id, i);
            if sys.kind.is_parallelizable() {
                self.par_system_indices.push(i);
            } else {
                self.seq_system_indices.push(i);
            }
        }

        // 3. Drop the id from every id-keyed structure.
        self.system_archetype_indices.remove(&id);
        self.system_last_run.remove(&id);
        self.system_spawn_history.remove(&id);

        // 4. Prune ordering references to the removed id.
        self.explicit_orderings.retain(|(a, b)| *a != id && *b != id);
        self.order_free_pairs.retain(|(a, b)| *a != id && *b != id);
        self.pending_orderings.retain(|(a, b)| {
            !matches!(a, OrderEndpoint::Id(x) if *x == id)
                && !matches!(b, OrderEndpoint::Id(x) if *x == id)
        });
        for sys in &mut self.systems {
            sys.before.retain(|x| *x != id);
            sys.after.retain(|x| *x != id);
        }
        if self.last_added_system_id == Some(id) {
            self.last_added_system_id = None;
        }

        // 5. Reset the incremental dependency graph — the next compile rebuilds it
        //    from the surviving systems (all "new" to an empty graph).
        self.reset_graph();

        self.invalidate_plan();
        true
    }

    /// Drop the incremental dependency graph: the next compile rebuilds it from every
    /// registered system (all "new" to an empty graph). Needed whenever edges laid down earlier
    /// may no longer hold — a removed system, or a new stage order (its edges depend on which
    /// stages the order ranks, ADR-021); the incremental path only ever ADDS edges.
    fn reset_graph(&mut self) {
        self.dependency_graph = Graph::new();
        self.graph_nodes.clear();
        self.edge_set.clear();
        self.edge_info.clear();
        self.barrier_ids.clear();
    }

    // Stage-parallelism gating is configured on the World, not the scheduler
    // (wave 3, §1.7): `world.set_chunk_config(ChunkConfig {
    // stage_parallel_min_entities, auto_disable_stage_parallel, ..default() })`.
    // The scheduler reads these from `world.chunk_config()` at run time — one
    // config object for all parallelism tuning. (Former setters
    // `set_parallel_min_entities` / `set_parallel_auto_disable` removed.)

    /// Heuristic: the minimum entity count per system for parallelism to pay
    /// off (rayon overhead < gain).
    ///
    /// Thresholds were found empirically via the `parallel_diagnostics` scaling benchmark
    /// (12 cores, release). The "valley of death" (PAR 2-3x slower than SEQ) sits
    /// in the 5,000-10,000 entity range for multi-system and up to 50,000 for single-system.
    pub(crate) fn min_entities_for_parallelism(num_systems: usize) -> usize {
        if num_systems >= 3 {
            15_000 // 3+ systems — amortizes rayon overhead at 25K+ entities
        } else if num_systems >= 2 {
            25_000 // 2 systems — PAR/SEQ crossover around 25K
        } else {
            80_000 // 1 system — row-level chunking only, crossover ~100K
        }
    }

    /// Register systems in the given stage via a closure.
    ///
    /// Inside the closure `default_stage_label` is temporarily set to `label`,
    /// so every `add_*_system` (without `_to_stage`) inside lands in that stage.
    ///
    /// After the closure the previous stage is restored.
    ///
    /// Handy for grouping a plugin's systems:
    /// ```
    /// # use apex_scheduler::{Scheduler, StageLabel};
    /// # use apex_core::world::SystemContext;
    /// let mut sched = Scheduler::new();
    ///
    /// sched.set_default_stage(StageLabel::tag("update"));
    ///
    /// sched.staged(StageLabel::tag("input"), |s| {
    ///     s.add_par("read_keys", |_: SystemContext<'_>| {});
    /// });
    ///
    /// sched.staged(StageLabel::tag("render"), |s| {
    ///     s.add_par("draw", |_: SystemContext<'_>| {});
    /// });
    ///
    /// sched.add_par("particles", |_: SystemContext<'_>| {});
    /// ```
    #[cfg(test)]
    pub(crate) fn staged<F>(&mut self, label: StageLabel, f: F) -> &mut Self
    where
        F: FnOnce(&mut Self),
    {
        let previous = std::mem::replace(&mut self.default_stage_label, label);
        let saved_condition = self.scope_condition.clone();
        f(self);
        self.default_stage_label = previous;
        // The scope condition applies only INSIDE the block (it used to "stick" to
        // all subsequent registrations — a latent bug found by the audit
        // 2026-06-12).
        self.scope_condition = saved_condition;
        self
    }

    /// Condition scope: every system registered inside the closure —
    /// including via [`add_systems`](Self::add_systems) — gets the conditions
    /// set by [`run_condition`](Self::run_condition) (AND-ed with their own).
    /// Scopes nest (conditions combine with AND); on leaving the block
    /// the previous scope is restored.
    ///
    /// ```
    /// # use apex_scheduler::{Scheduler, StageLabel, seq};
    /// # let mut sched = Scheduler::new();
    /// sched.scoped(|s| {
    ///     s.run_condition(|w| !w.has_resource::<bool>());
    ///     s.add_systems(StageLabel::Update, (
    ///         seq("movement", |_w: &mut apex_core::world::World| {}),
    ///         seq("ai", |_w: &mut apex_core::world::World| {}),
    ///     ));
    ///     // both systems inherit the pause condition
    /// });
    /// ```
    pub fn scoped<F>(&mut self, f: F) -> &mut Self
    where
        F: FnOnce(&mut Self),
    {
        let saved_condition = self.scope_condition.clone();
        f(self);
        self.scope_condition = saved_condition;
        self
    }

    /// Set a scope condition — every system registered inside
    /// the current [`scoped`](Self::scoped) block automatically gets this
    /// condition (AND-ed with their own). Repeated calls inside
    /// the block combine with AND.
    ///
    /// # Example
    /// ```
    /// # use apex_scheduler::{Scheduler, StageLabel, seq};
    /// # let mut sched = Scheduler::new();
    /// sched.scoped(|s| {
    ///     s.run_condition(|w| !w.has_resource::<bool>());
    ///     s.add_systems(StageLabel::Update, (
    ///         seq("movement", |_w: &mut apex_core::world::World| {}),
    ///         seq("ai", |_w: &mut apex_core::world::World| {}),
    ///     ));
    ///     // both systems inherit the pause condition
    /// });
    /// ```
    pub fn run_condition<F>(&mut self, condition: F) -> &mut Self
    where
        F: Fn(&World) -> bool + Send + Sync + 'static,
    {
        let leaf: std::sync::Arc<dyn Fn(&World) -> bool + Send + Sync> = std::sync::Arc::new(condition);
        self.scope_condition = match self.scope_condition.take() {
            None => Some(leaf),
            Some(existing) => Some(std::sync::Arc::new(move |w: &World| existing(w) && leaf(w))),
        };
        self
    }

    fn merge_scope_condition(&mut self, sys_id: SystemId) {
        if let Some(ref scope_fn) = self.scope_condition {
            let scope_clone = std::sync::Arc::clone(scope_fn);
            if let Some(sys) = self.system_by_id_mut(sys_id) {
                let leaf = ConditionTree::leaf(move |w: &World| (*scope_clone)(w));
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
    }

    /// Add an explicit dependency: `system` runs after `after_id`.
    pub(crate) fn add_dependency(&mut self, system: SystemId, after_id: SystemId) {
        if let Some(s) = self.systems.iter_mut().find(|s| s.id == system) {
            if !s.after.contains(&after_id) {
                s.after.push(after_id);
            }
            self.explicit_orderings.insert((after_id, system));
            self.invalidate_plan();
        }
    }

    /// Drain config-declared orderings (`.before()`/`.after()`/`.chain()`),
    /// resolving name endpoints to ids and recording each as a dependency edge.
    /// Called once at the start of `compile()` while the graph is dirty; a name
    /// that resolves to no system surfaces as `SystemNotFound` (loud, §0.2a).
    pub(crate) fn resolve_pending_orderings(&mut self) -> Result<(), SchedulerError> {
        if self.pending_orderings.is_empty() {
            return Ok(());
        }
        let pending = std::mem::take(&mut self.pending_orderings);
        for (before, after) in pending {
            let before_id = self.resolve_order_endpoint(&before)?;
            let after_id = self.resolve_order_endpoint(&after)?;
            // `after` runs after `before` ⇒ dependency edge before → after.
            self.add_dependency(after_id, before_id);
        }
        Ok(())
    }

    fn resolve_order_endpoint(&self, ep: &OrderEndpoint) -> Result<SystemId, SchedulerError> {
        match ep {
            OrderEndpoint::Id(id) => Ok(*id),
            OrderEndpoint::Name(name) => self.find_id_by_name(name),
        }
    }

    /// `a` runs before `b`, by registered name.
    ///
    /// An explicit order takes precedence over automatically detected read-write
    /// conflicts: if the scheduler sees `BidirectionalWriteRead` between `a` and `b`,
    /// the edge contradicting the explicit order is suppressed (no cycle).
    ///
    /// A name is the one a system was registered under (a function's own name); the last
    /// `::` segment alone also matches when it names exactly one system. Returns
    /// [`SchedulerError::SystemNotFound`] for an unknown name. For ordering known at build
    /// time, prefer `.before()` / `.after()` on the system ([`IntoScheduleConfigs`]).
    pub fn before(&mut self, a_name: &str, b_name: &str) -> Result<(), SchedulerError> {
        let a_id = self.find_id_by_name(a_name)?;
        let b_id = self.find_id_by_name(b_name)?;
        self.add_dependency(b_id, a_id);
        Ok(())
    }

    /// `a` runs after `b`, by registered name (see [`before`](Self::before)).
    ///
    /// An explicit order takes precedence over automatically detected read-write
    /// conflicts: if the scheduler sees `BidirectionalWriteRead` between `a` and `b`,
    /// the edge contradicting the explicit order is suppressed (no cycle).
    pub fn after(&mut self, a_name: &str, b_name: &str) -> Result<(), SchedulerError> {
        let a_id = self.find_id_by_name(a_name)?;
        let b_id = self.find_id_by_name(b_name)?;
        self.add_dependency(a_id, b_id);
        Ok(())
    }

    pub(crate) fn find_id_by_name(&self, name: &str) -> Result<SystemId, SchedulerError> {
        // Exact match first.
        if let Some(s) = self.systems.iter().find(|s| s.name == name) {
            return Ok(s.id);
        }
        // Fallback: match the last `::` path segment, so a fn-based exclusive system registered
        // under its `type_name` (e.g. "my_crate::init_metrics") can be referenced by its short name
        // ("init_metrics") in `chain`/`after`. Only when exactly one system matches (no ambiguity).
        let mut matches = self
            .systems
            .iter()
            .filter(|s| s.name.rsplit("::").next() == Some(name));
        if let Some(first) = matches.next() {
            if matches.next().is_none() {
                return Ok(first.id);
            }
        }
        Err(SchedulerError::SystemNotFound(name.to_string()))
    }

    /// A chain of systems: each runs after the previous one.
    ///
    /// `sched.chain(&["grav", "phys"])` is equivalent to `sched.before("grav", "phys")`.
    ///
    /// For N names it creates N-1 dependencies:
    /// `names[0] → names[1] → ... → names[N-1]`.
    pub fn chain(&mut self, names: &[&str]) -> Result<(), SchedulerError> {
        for w in names.windows(2) {
            self.before(w[0], w[1])?;
        }
        Ok(())
    }

    /// Declare systems mutually **order-independent**: on `BidirectionalWriteRead` between them
    /// the scheduler does NOT fail compilation (`CircularDependency`) but serializes them in
    /// **deterministic registration order** (reproducible across builds).
    ///
    /// When to use: two systems have a cross read-write conflict (A writes T read by
    /// B; B writes U read by A), but their execution order **does not matter** for the logic — and you
    /// don't want to invent an artificial `before`/`after`. The data conflict still prevents
    /// parallel execution (no races) — `independent` only drops the requirement to *explicitly pick*
    /// a direction, fixing it deterministically (system registration order).
    ///
    /// Difference from Bevy `ambiguous_with`: that allows an ARBITRARY order (non-determinism); we
    /// keep determinism (important for replays and networking).
    ///
    /// For N names it covers all pairs. Systems are named (as in `before`/`after`/`chain`).
    pub fn independent(&mut self, names: &[&str]) -> Result<(), SchedulerError> {
        let mut ids = Vec::with_capacity(names.len());
        for n in names {
            ids.push(self.find_id_by_name(n)?);
        }
        // For each pair — an edge in REGISTRATION order (position in `self.systems`); collect the pairs
        // up front, so we don't hold an immutable borrow of `self.systems` during `add_dependency`.
        let mut ordered: Vec<(SystemId, SystemId)> = Vec::new();
        for i in 0..ids.len() {
            for j in (i + 1)..ids.len() {
                let (a, b) = (ids[i], ids[j]);
                let pa = self.systems.iter().position(|s| s.id == a);
                let pb = self.systems.iter().position(|s| s.id == b);
                let (first, second) = match (pa, pb) {
                    (Some(pa), Some(pb)) if pb < pa => (b, a),
                    _ => (a, b),
                };
                ordered.push((first, second));
            }
        }
        for (first, second) in ordered {
            // `first` → `second`: explicit ordering suppresses the opposing BidirectionalWriteRead edge.
            self.add_dependency(second, first);
            self.order_free_pairs.insert((first, second));
        }
        Ok(())
    }

    /// Put `stage` right before `anchor` in the stage order, every other stage keeping its place:
    /// `insert_stage_before(StageLabel::Update, StageLabel::tag("ai"))`. Starts from the order set
    /// so far, or from [`StageLabel::standard_order`].
    ///
    /// # Panics
    ///
    /// Panics if `anchor` is not in that order.
    pub fn insert_stage_before(&mut self, anchor: StageLabel, stage: StageLabel) {
        self.insert_stage(anchor, stage, 0);
    }

    /// Put `stage` right after `anchor` in the stage order (see
    /// [`insert_stage_before`](Self::insert_stage_before)).
    pub fn insert_stage_after(&mut self, anchor: StageLabel, stage: StageLabel) {
        self.insert_stage(anchor, stage, 1);
    }

    fn insert_stage(&mut self, anchor: StageLabel, stage: StageLabel, offset: usize) {
        let mut order =
            self.stage_order.clone().unwrap_or_else(|| StageLabel::standard_order().to_vec());
        order.retain(|label| *label != stage);
        let Some(at) = order.iter().position(|label| *label == anchor) else {
            panic!(
                "insert stage `{stage}` next to `{anchor}`: `{anchor}` is not in the stage order {order:?} - insert it first"
            );
        };
        order.insert(at + offset, stage);
        self.configure_stages(order);
    }

    /// Set the order of the stages for compile().
    ///
    /// By default stages are ordered by priority:
    /// `Startup(0) → First(1) → PreUpdate(2) → FixedUpdate(3) → Update(4) → PostUpdate(5) → Last(6)
    /// → Custom(7)`; `Custom` labels share a priority, so without this method the graph interleaves
    /// their stages.
    ///
    /// To change the order (e.g. `First` after `Update`), use this method:
    ///
    /// ```ignore
    /// # use apex_scheduler::stage::StageLabel::*;
    /// let mut scheduler = Scheduler::new();
    /// scheduler.configure_stages(vec![Startup, Update, First, PreUpdate, PostUpdate, Last]);
    /// ```
    ///
    /// Stages not listed in `order` are appended at the end in ascending priority order (`Custom`
    /// ones by name) - so `order` names every stage whose place matters. To place one stage of
    /// your own next to a standard one, use [`insert_stage_before`](Self::insert_stage_before) /
    /// [`insert_stage_after`](Self::insert_stage_after).
    ///
    /// The stage order is an ordering in its own right: two systems in stages it ranks
    /// run in stage order and need no `before`/`after`/`chain` between them, whatever data they
    /// share; an explicit ordering against it is [`SchedulerError::OrderingAgainstStages`].
    pub fn configure_stages(&mut self, order: Vec<StageLabel>) {
        if self.stage_order.as_ref() != Some(&order) {
            // The graph's cross-stage edges depend on which stages the order ranks (ADR-021).
            self.reset_graph();
        }
        self.stage_order = Some(order);
        self.invalidate_plan();
    }

    // ── Run Conditions ─────────────────────────────────────────

    /// Attach a run condition to a system by name (AND composition).
    #[cfg(test)]
    pub(crate) fn set_run_if<F>(&mut self, name: &str, condition: F) -> Result<(), SchedulerError>
    where
        F: Fn(&World) -> bool + Send + Sync + 'static,
    {
        let id = self.find_id_by_name(name)?;
        let leaf = ConditionTree::leaf(condition);
        if let Some(sys) = self.system_by_id_mut(id) {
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
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn set_run_if_cond<C: Condition>(
        &mut self,
        name: &str,
        condition: C,
    ) -> Result<(), SchedulerError> {
        let id = self.find_id_by_name(name)?;
        let acc = condition.access();
        let leaf = ConditionTree::Leaf(condition.into_check_fn());
        if let Some(sys) = self.system_by_id_mut(id) {
            if let SystemKind::Parallel { ref mut access, .. } = &mut sys.kind {
                *access = std::mem::take(access).merge(&acc);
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
        Ok(())
    }

    // ── Apply Deferred ─────────────────────────────────────────

    /// Insert a sync point after the last registered system.
    ///
    /// At `compile()` the stage is split into sub-stages, and between them all
    /// accumulated `Commands` are applied and events are flushed.
    ///
    /// Typical use — between `add_systems` calls:
    /// ```
    /// # use apex_scheduler::{Scheduler, StageLabel, seq};
    /// # let mut sched = Scheduler::new();
    /// let combat = StageLabel::tag("combat");
    /// sched.add_systems(combat.clone(), seq("spawner", |_w: &mut apex_core::world::World| {}));
    /// sched.apply_deferred(); // ← spawner commands applied before the next systems
    /// sched.add_systems(combat, seq("camera", |_w: &mut apex_core::world::World| {}));
    /// ```
    pub fn apply_deferred(&mut self) -> &mut Self {
        if let Some(last_id) = self.last_added_system_id {
            if let Some(sys) = self.system_by_id_mut(last_id) {
                sys.apply_deferred_after = true;
            }
        }
        self
    }

    // ── add_systems — tuple API (the professional way) ──────────

    /// Register several systems at once via the tuple API.
    ///
    /// This is the recommended way to register. Systems are configured
    /// with conditions BEFORE registration, which avoids a double-borrow conflict.
    ///
    /// # Example
    /// ```
    /// # use apex_scheduler::{Scheduler, StageLabel, sys, seq, IntoScheduleConfigs};
    /// # let mut sched = Scheduler::new();
    /// sched.add_systems(StageLabel::Update, (
    ///     sys("a", MoveSys).run_if(|_: &apex_core::world::World| true),
    ///     seq("cleanup", |_: &mut apex_core::world::World| {}),
    /// ));
    /// # struct MoveSys;
    /// # impl apex_scheduler::AutoSystem for MoveSys {
    /// #     type Query = (); type Resources = (); type Events = ();
    /// #     fn run(&mut self, _: apex_core::world::SystemContext<'_>) {}
    /// # }
    /// ```
    ///
    /// # Ordering
    ///
    /// Dependencies are declared right on the configs via `.before()`/`.after()`
    /// (by system name) and `.chain()` (positionally, by tuple order). Names
    /// are resolved at `compile()`, so forward references are allowed:
    /// ```
    /// # use apex_scheduler::{Scheduler, StageLabel, seq, IntoScheduleConfigs};
    /// # let mut sched = Scheduler::new();
    /// # let s = |_: &mut apex_core::world::World| {};
    /// sched.add_systems(StageLabel::Update, (
    ///     seq("input", s).before("physics"),      // input → physics
    ///     (seq("gravity", s), seq("physics", s)).chain(), // gravity → physics
    ///     seq("render", s).after("physics"),       // physics → render
    /// ));
    /// sched.compile().unwrap();
    /// ```
    /// For ordering by names known only at run time
    /// use `Scheduler::before`/`after`/`chain`.
    pub fn add_systems<M>(
        &mut self,
        stage_label: StageLabel,
        systems: impl IntoScheduleConfigs<M>,
    ) -> &mut Self {
        let ScheduleConfigs { configs, edges } = systems.into_configs();
        let mut ids = Vec::with_capacity(configs.len());
        for mut cfg in configs {
            // Config-declared name orderings (`.before("x")`/`.after("x")`) are
            // deferred: the referenced system may be registered later. Positional
            // ids for chain edges are captured below.
            let before_names = std::mem::take(&mut cfg.before_names);
            let after_names = std::mem::take(&mut cfg.after_names);
            let id = self.register_system_config(cfg, stage_label.clone());
            for b in before_names {
                // self runs BEFORE b.
                self.pending_orderings
                    .push((OrderEndpoint::Id(id), OrderEndpoint::Name(b)));
            }
            for a in after_names {
                // a runs BEFORE self.
                self.pending_orderings
                    .push((OrderEndpoint::Name(a), OrderEndpoint::Id(id)));
            }
            ids.push(id);
        }
        // Positional chain edges: configs[bi] runs before configs[ai].
        for (bi, ai) in edges {
            self.pending_orderings.push((
                OrderEndpoint::Id(ids[bi]),
                OrderEndpoint::Id(ids[ai]),
            ));
        }
        self
    }

    /// Internal registration of one SystemConfig.
    fn register_system_config(&mut self, cfg: SystemConfig, stage_label: StageLabel) -> SystemId {
        if stage_label == StageLabel::Startup && self.startup_completed {
            log::warn!(
                "add_systems(Startup, …): `{}` added after Startup finished — it will not run",
                cfg.name
            );
        }
        let id = SystemId(self.next_id);
        self.next_id += 1;
        self.last_added_system_id = Some(id);
        let index = self.systems.len();

        match cfg.kind {
            SystemConfigKind::Auto(system, mut access) => {
                access = access.merge(&cfg.condition_access);
                self.systems.push(SystemDescriptor {
                    id,
                    name: cfg.name,
                    kind: SystemKind::Parallel { system, access },
                    after: Vec::new(),
                    before: Vec::new(),
                    stage_label,
                    run_condition: cfg.condition,
                    condition_last_run: None,
                    apply_deferred_after: false,
                    has_deferred: cfg.has_deferred,
                });
                self.par_system_indices.push(index);
            }
            SystemConfigKind::Sequential(f) => {
                self.systems.push(SystemDescriptor {
                    id,
                    name: cfg.name,
                    kind: SystemKind::Sequential(f),
                    after: Vec::new(),
                    before: Vec::new(),
                    stage_label,
                    run_condition: cfg.condition,
                    condition_last_run: None,
                    apply_deferred_after: false,
                    has_deferred: cfg.has_deferred,
                });
                self.seq_system_indices.push(index);
            }
            SystemConfigKind::ParClosure { access, func, reads, checked, split } => {
                let access = access.merge(&cfg.condition_access);
                let mut system = FnParSystem::with_reads(func, access.clone(), reads).with_split(split);
                if checked {
                    system = system.checked(&cfg.name);
                }
                self.systems.push(SystemDescriptor {
                    id,
                    name: cfg.name,
                    kind: SystemKind::Parallel {
                        system: Box::new(system),
                        access,
                    },
                    after: Vec::new(),
                    before: Vec::new(),
                    stage_label,
                    run_condition: cfg.condition,
                    condition_last_run: None,
                    apply_deferred_after: false,
                    has_deferred: cfg.has_deferred,
                });
                self.par_system_indices.push(index);
            }
        }

        self.system_indices.insert(id, index);
        // Scope conditions (scoped/run_condition) apply to the add_systems path too
        // (previously only to the internal registration methods: the documented
        // "scoped + add_systems" pattern silently dropped the condition — a latent bug
        // found by the audit of 2026-06-12).
        self.merge_scope_condition(id);
        self.invalidate_plan();
        id
    }

    /// Get `&mut SystemDescriptor` by `SystemId` (O(1)).
    pub(crate) fn system_by_id_mut(&mut self, id: SystemId) -> Option<&mut SystemDescriptor> {
        self.system_indices
            .get(&id)
            .and_then(|&idx| self.systems.get_mut(idx))
    }

    fn invalidate_plan(&mut self) {
        // NOTE: do NOT reset stage_order — it must persist
        // across recompiles (see the configure_stages_persists_across_compiles test).
        self.execution_plan = None;
        self.graph_dirty = true;
        self.event_readers_declared = false;
    }

    /// Before a run: release the event cursors of removed systems, give every new
    /// declared reader its cursor (EVENTS-FIRST-RUN), and make readable the events
    /// sent since the last stage flush - from outside the systems, between frames
    /// (EVENTS-OUTSIDE-SEND). Readers are declared first, so the flush retains the
    /// events for them.
    pub(crate) fn prepare_events(&mut self, world: &mut World) {
        for (tid, cursor) in self.released_event_readers.drain(..) {
            world.remove_event_reader_by_type_id(tid, cursor);
        }
        if !self.event_readers_declared {
            // Before anything runs: a system whose event types the world has not registered is
            // refused with its name, the type and the call that registers it.
            for sys in &self.systems {
                if let Some(access) = sys.kind.access() {
                    world.assert_event_access(&sys.name, access);
                }
            }
            for sys in &mut self.systems {
                if let SystemKind::Parallel { system, .. } = &mut sys.kind {
                    system.declare_event_readers(world);
                }
            }
            self.event_readers_declared = true;
        }
        world.flush_pending_events();
    }

    /// Control automatic event-based ordering.
    ///
    /// When `true` (the default): every system with `Emit<E>` is guaranteed to
    /// run before systems with `Listen<E>` within a single frame.
    ///
    /// When `false`: the Emit/Listen order is not defined by the scheduler.
    /// Use only if the order does not matter and you want to maximize parallelism.
    /// Two readers of one event type are serialized either way. It may be changed at any time;
    /// the next compile builds the plan under the new setting.
    pub fn enable_event_ordering(&mut self, enabled: bool) -> &mut Self {
        if self.event_ordering_enabled != enabled {
            self.event_ordering_enabled = enabled;
            // The edges an event order laid down (or left out) are in the incremental graph,
            // which only ever adds: rebuild it under the new setting.
            self.reset_graph();
        }
        self.invalidate_plan();
        self
    }

    /// Create an event pipeline for type E: an explicit order from the systems that send `E`
    /// to the systems that read it, by registered name.
    ///
    /// # Example
    /// ```ignore
    /// sched.add_systems(StageLabel::Update, (physics, armor, health));
    /// // physics sends Hit; armor reads Hit and sends Wound; health reads Wound
    ///
    /// Scheduler::event_pipeline::<Hit>()
    ///     .produced_by("physics")
    ///     .consumed_by("armor")
    ///     .build(&mut sched);
    /// Scheduler::event_pipeline::<Wound>()
    ///     .produced_by("armor")
    ///     .consumed_by("health")
    ///     .build(&mut sched);
    /// ```
    pub fn event_pipeline<E: Send + Sync + 'static>() -> EventPipelineBuilder<E> {
        EventPipelineBuilder::new()
    }

    /// Get a system's AccessDescriptor by its SystemId.
    ///
    /// Returns `None` if the system is not found or is a sequential system.
    pub(crate) fn system_access(&self, id: SystemId) -> Option<&AccessDescriptor> {
        self.system_indices
            .get(&id)
            .and_then(|&idx| self.systems.get(idx)?.kind.access())
    }

    /// Populate `type_names` from the world's component registry and its resources, so
    /// `component_type_name()` names both. Filled again only when the world has more component
    /// types or resources than last time (two integer compares on the frame path); a type that
    /// appears after the first run is named as well.
    ///
    /// Called automatically in `run()` / `run_sequential()` and `compile_with_world()`.
    pub(crate) fn populate_type_names(&mut self, world: &World) {
        let seen = (world.registry().len(), world.resource_count());
        if seen == self.type_names_seen {
            return;
        }
        self.type_names_seen = seen;
        for info in world.registry().iter() {
            self.type_names.insert(info.type_id, info.name);
        }
        for (type_id, name) in world.resource_type_names() {
            self.type_names.insert(type_id, name);
        }
    }

}
