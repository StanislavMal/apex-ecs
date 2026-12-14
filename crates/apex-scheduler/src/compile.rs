use super::*;

impl Scheduler {
    // ── Compilation ─────────────────────────────────────────────

    /// Compile the schedule: update the dependency graph and build the plan.
    ///
    /// Adds the nodes and edges of the systems registered since the last compile, resolves the
    /// orders given by name, and splits every stage into groups of systems that may run at the
    /// same time. Returns at once when nothing changed since the last compile.
    ///
    /// Returns [`SchedulerError::CircularDependency`] when the graph has a cycle,
    /// [`SchedulerError::SystemNotFound`] when an order names no registered system, and
    /// [`SchedulerError::OrderingAgainstStages`] when an order contradicts the stage order.
    pub fn compile(&mut self) -> Result<(), SchedulerError> {
        // Early out: graph unchanged and the plan is already built
        if !self.graph_dirty && self.execution_plan.is_some() {
            return Ok(());
        }

        // D6: the per-system baselines are KEPT. They are keyed by `SystemId`, which never
        // changes or gets reused (a removed system takes its entry with it), so a rebuilt plan
        // does not invalidate them. Clearing them made every system see every entity as
        // changed on the frame after ANY system was added or removed - a script hot-reload
        // re-registering every frame turned `Changed` into "everything, always"
        // (SCRIPT-RELOAD-LOOP).
        // Sh2: stage indices changed — drop the cost-model history (it re-learns in a
        // couple of frames; a stale index would mis-classify a different stage).
        self.stage_cost_ema_ns.clear();
        self.stage_ran_seq.clear();

        if self.type_names.is_empty() {
            log::debug!(
                "Scheduler::compile: type_names is empty. \
                 Call compile_with_world(&world) to show component and resource names \
                 in debug_plan_verbose()"
            );
        }

        if self.graph_dirty {
            // Resolve the config-declared order (`.before/.after/.chain`) into
            // id edges BEFORE building the graph — all names are now known
            // (forward references allowed). A "name not found" error is loud (§0.2a).
            self.resolve_pending_orderings()?;
            // Incremental update: add only new nodes and edges
            self.add_new_nodes_and_edges()?;
            self.graph_dirty = false;
        }

        // Topological sort of all systems → parallelism levels
        let levels = self.dependency_graph.parallel_levels().map_err(|_| {
            let cycle_info = self.find_cycle_description();
            SchedulerError::CircularDependency { cycle_info }
        })?;

        // For each topo-sort level, split system_ids by stage_label.
        // Then merge the results per label in priority order.
        use rustc_hash::FxHashMap;
        use std::collections::BTreeMap;
        let mut label_stages: BTreeMap<u8, Vec<Stage>> = BTreeMap::new();

        for level in &levels {
            let mut level_by_label: FxHashMap<StageLabel, Vec<SystemId>> = FxHashMap::default();
            for &node in level {
                if let Some(&sys_id) = self.dependency_graph.node_data(node) {
                    // O(1) lookup via system_indices instead of O(N) find()
                    if let Some(system) = self
                        .system_indices
                        .get(&sys_id)
                        .and_then(|&idx| self.systems.get(idx))
                    {
                        level_by_label
                            .entry(system.stage_label.clone())
                            .or_default()
                            .push(sys_id);
                    }
                }
            }
            // D8: determinism — several `Custom(_)` labels share priority 7, so
            // their relative order would come from the FxHashMap iteration
            // (unstable, and different on wasm32). Sort labels (StageLabel: Ord,
            // Custom ordered by name) so stage order is reproducible run-to-run.
            let mut labeled: Vec<(StageLabel, Vec<SystemId>)> =
                level_by_label.into_iter().collect();
            labeled.sort_by(|a, b| a.0.cmp(&b.0));
            for (label, ids) in labeled {
                let prio = label.priority();
                // Split into sub-stages at apply_deferred_after markers
                let sub_groups = split_at_apply_boundaries(&ids, &self.systems, &self.explicit_orderings);
                for group_ids in sub_groups {
                    // A stage is "parallelizable" if every system is access-declared
                    // (worker-dispatched `Parallel` OR main-thread `NonSend`) — B2 runs
                    // NonSend on the main thread concurrently with the worker tasks. A
                    // full-world `Sequential` system makes the stage run on main only.
                    let all_parallel = group_ids.iter().all(|sid| {
                        self.system_indices
                            .get(sid)
                            .and_then(|&idx| self.systems.get(idx))
                            .map(|s| s.kind.is_parallelizable())
                            .unwrap_or(false)
                    });
                    label_stages
                        .entry(prio)
                        .or_default()
                        .push(Stage::new(label.clone(), group_ids, all_parallel));
                }
            }
        }

        // Collect all stages in priority order or the user-defined order
        let mut stages: Vec<Stage> = Vec::new();

        if let Some(order) = &self.stage_order {
            // User-defined stage order
            let mut stage_map: FxHashMap<StageLabel, Vec<Stage>> = FxHashMap::default();
            for (_prio, mut s_stages) in label_stages {
                for stage in s_stages.drain(..) {
                    stage_map
                        .entry(stage.label.clone())
                        .or_default()
                        .push(stage);
                }
            }
            for label in order {
                if let Some(mut s_stages) = stage_map.remove(label) {
                    stages.append(&mut s_stages);
                }
            }
            // Stages not listed in the order — append them, deterministically
            // (D8: by label, otherwise FxHashMap order is unpredictable).
            let mut remaining: Vec<Stage> = stage_map.into_values().flatten().collect();
            remaining.sort_by(|a, b| a.label.cmp(&b.label));
            stages.append(&mut remaining);
        } else {
            // Standard priority order (Startup → First → ... → Last → Custom)
            for (_prio, mut s_stages) in label_stages {
                stages.append(&mut s_stages);
            }
        }

        let flat_order: Vec<SystemId> = stages
            .iter()
            .flat_map(|s| s.system_ids.iter().copied())
            .collect();

        // Collect event_writes for the per-stage flush
        for stage in &mut stages {
            let mut emit_types: FxHashSet<TypeId> = FxHashSet::default();
            let mut flush_all = false;
            for &sys_id in &stage.system_ids {
                if let Some(system) = self
                    .system_indices
                    .get(&sys_id)
                    .and_then(|&idx| self.systems.get(idx))
                {
                    match system.kind.access() {
                        Some(access) => {
                            for &(tid, _) in &access.writes_event {
                                emit_types.insert(tid);
                            }
                        }
                        // An exclusive system declares no event writes but may send any
                        // event through `&mut World` (ADR-023).
                        None => flush_all = true,
                    }
                }
            }
            stage.emit_event_types = emit_types.into_iter().collect();
            stage.flush_all_events = flush_all;
        }

        self.execution_plan = Some(ExecutionPlan { stages, flat_order });
        Ok(())
    }

    /// Compile the schedule, first populating component names.
    ///
    /// Learns the names of the world's component and resource types, then calls
    /// [`compile`](Self::compile). After this, `debug_plan_verbose()` and the errors show real
    /// type names.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let mut sched = Scheduler::new();
    /// // ... add systems ...
    /// sched.compile_with_world(&world).expect("schedule error");
    /// println!("{}", sched.debug_plan_verbose()); // with component names!
    /// ```
    pub fn compile_with_world(&mut self, world: &World) -> Result<(), SchedulerError> {
        self.populate_type_names(world);
        self.compile()
    }

    /// Compute, per system, the archetype indices it needs.
    ///
    /// Called after compile() before run(), once the World exists.
    /// Uses AccessDescriptor.reads/writes (TypeId) to filter.
    pub(crate) fn compute_archetype_indices(&mut self, world: &apex_core::World) {
        let archetypes = world.archetypes();
        let arch_count = archetypes.len();

        // A DIFFERENT world invalidates everything: the incremental scheme below rests on
        // "archetypes are append-only", which holds within one world and says nothing across two.
        // A host may run one scheduler over several (the editor's document world and its separate
        // play world are the same scheduler's guests) — and there a kept cache is either silently
        // wrong (equal counts, different archetypes) or fatal (fewer archetypes ⇒ an index past the
        // end, which is how this was found: a play frame panicked inside a parallel query).
        if world.id() != self.cached_world_id {
            self.system_archetype_indices.clear();
            self.cached_archetype_count = 0;
            self.cached_world_id = world.id();
        }

        // Cache: if the archetype count is unchanged, skip the recompute
        if arch_count == self.cached_archetype_count && !self.system_archetype_indices.is_empty() {
            return;
        }

        // Archetypes are append-only: as the world grows, existing lists are EXTENDED
        // only by the tail archetypes[prev_count..] — a full recompute O(systems ×
        // archetypes) was quadratic on spawn bursts (C-8). A full scan runs
        // only on the first call and for write-less systems (new after compile).
        let prev_count = if self.system_archetype_indices.is_empty() {
            0
        } else {
            self.cached_archetype_count.min(arch_count)
        };

        if arch_count == 0 {
            self.cached_archetype_count = 0;
            return;
        }

        let registry = world.registry();

        // For each system, find the matching archetypes.
        // Use the `any()` criterion: an archetype matches if it contains
        // at least one component from the system. This is correct for SubWorld —
        // the Query itself later filters out non-matching archetypes via matches_archetype.
        for system in &self.systems {
            let access = match system.kind.access() {
                Some(a) => a,
                None => continue, // Sequential — does not use SubWorld
            };

            // Only component TypeIds determine which archetypes a system needs.
            // reads_event / writes_event are virtual accesses for the scheduler,
            // they do not correspond to real data in archetypes.
            let mut system_type_ids: Vec<std::any::TypeId> = Vec::new();
            system_type_ids.extend(access.reads.iter().copied());
            system_type_ids.extend(access.writes.iter().copied());

            if system_type_ids.is_empty() {
                // A system with no components (resources/events only) — the marker
                // "unrestricted" instead of a materialized Vec of all indices.
                self.system_archetype_indices
                    .insert(system.id, SystemArchetypes::All);
                continue;
            }

            // Resolve the ComponentId once per system, not per archetype.
            // (An unresolved TypeId is harmless: an archetype with the component cannot
            // exist before the component is registered.)
            let cids: Vec<apex_core::ComponentId> = system_type_ids
                .iter()
                .filter_map(|tid| registry.get_id_by_type(tid))
                .collect();

            // Extend an existing list from prev_count; a new one (a system that
            // appeared since the last call) is scanned from scratch.
            let start = match self.system_archetype_indices.get(&system.id) {
                Some(SystemArchetypes::Filtered(_)) => prev_count,
                Some(SystemArchetypes::All) => continue, // access set is static
                None => {
                    self.system_archetype_indices
                        .insert(system.id, SystemArchetypes::Filtered(Vec::new()));
                    0
                }
            };
            let Some(SystemArchetypes::Filtered(indices)) =
                self.system_archetype_indices.get_mut(&system.id)
            else {
                unreachable!("the branches above guarantee Filtered");
            };

            for (offset, arch) in archetypes[start..].iter().enumerate() {
                if cids.iter().any(|&cid| arch.has_component(cid)) {
                    indices.push(start + offset);
                }
            }
        }

        self.cached_archetype_count = arch_count;
    }

    /// How the stage order relates two stage labels (ADR-021).
    ///
    /// `Some(Less)` — every stage of `a` runs strictly before every stage of `b` (and `Greater`
    /// the other way): the execution plan concatenates stages in this order and the executor
    /// never overlaps two stages, so a pair of systems from `a` and `b` is serialized by the
    /// stage boundary alone. `None` — the graph decides: the same label, or two `Custom` labels
    /// without `configure_stages` (they share priority 7, and `compile()` interleaves their stages
    /// level by level).
    ///
    /// Mirrors the stage concatenation in `compile()`: listed labels in `configure_stages` order,
    /// unlisted ones after them ordered by label; without an order — by `StageLabel::priority`.
    pub(crate) fn stage_precedence(&self, a: &StageLabel, b: &StageLabel) -> Option<std::cmp::Ordering> {
        use std::cmp::Ordering;
        if a == b {
            return None;
        }
        match &self.stage_order {
            Some(order) => {
                let pa = order.iter().position(|l| l == a);
                let pb = order.iter().position(|l| l == b);
                Some(match (pa, pb) {
                    (Some(x), Some(y)) => x.cmp(&y),
                    (Some(_), None) => Ordering::Less,
                    (None, Some(_)) => Ordering::Greater,
                    (None, None) => a.cmp(b),
                })
            }
            None => {
                let (pa, pb) = (a.priority(), b.priority());
                if pa == pb { None } else { Some(pa.cmp(&pb)) }
            }
        }
    }

    /// The group a system's sequential barrier belongs to (ADR-021): its own stage when the stage
    /// order ranks that stage against every other, and one shared group for the `Custom` labels
    /// that the graph interleaves (no `configure_stages`). A barrier spanning ranked stages tied
    /// them together in the graph for nothing — the plan orders them by stage anyway — and was the
    /// last kind of edge to cross ranked stages.
    fn barrier_group(&self, label: &StageLabel) -> Option<StageLabel> {
        match label {
            StageLabel::Custom(_) if self.stage_order.is_none() => None,
            other => Some(other.clone()),
        }
    }

    pub(crate) fn label_of(&self, id: SystemId) -> Option<&StageLabel> {
        self.system_indices
            .get(&id)
            .and_then(|&i| self.systems.get(i))
            .map(|s| &s.stage_label)
    }

    fn name_of(&self, id: SystemId) -> &str {
        self.system_indices
            .get(&id)
            .and_then(|&i| self.systems.get(i))
            .map(|s| s.name.as_str())
            .unwrap_or("?")
    }

    /// True when the stage order alone serializes the two systems (ADR-021) — their pair needs no
    /// graph edge, neither from an access conflict nor from an explicit ordering.
    fn ranked_across_stages(&self, a: SystemId, b: SystemId) -> bool {
        match (self.label_of(a), self.label_of(b)) {
            (Some(la), Some(lb)) => self.stage_precedence(la, lb).is_some(),
            _ => false,
        }
    }

    /// Checks whether an edge exists between two nodes.
    fn has_edge_between(&self, from: Index, to: Index) -> bool {
        // O(1) check via edge_set instead of O(N) successors()
        self.edge_set.contains(&(from, to))
    }

    /// Incrementally add new nodes and edges to the graph.
    ///
    /// Adds only systems not yet in `graph_nodes`,
    /// and edges for new/changed systems.
    ///
    /// ## Optimization
    /// - On the first compile (empty graph), `has_path()` checks are unnecessary,
    ///   since an empty graph cannot have cycles. This removes O(N²) BFS runs.
    /// - `has_path()` uses the reusable Graph.bfs_visited/bfs_queue buffers
    ///   instead of allocating on every call.
    fn add_new_nodes_and_edges(&mut self) -> Result<(), SchedulerError> {
        let n = self.systems.len();

        // ── 1. Add new nodes (systems) ──────────────────
        let mut new_system_indices = Vec::new();
        for (idx, system) in self.systems.iter().enumerate() {
            if !self.graph_nodes.contains_key(&system.id) {
                let node = self.dependency_graph.add_node(system.id);
                self.graph_nodes.insert(system.id, node);
                new_system_indices.push(idx);
            }
        }

        // If there are no new systems but the graph is marked dirty (e.g. dependencies changed)
        // we must recompute edges for existing systems
        let systems_to_process = if new_system_indices.is_empty() {
            // Process all systems (dependencies may have changed)
            (0..n).collect::<Vec<_>>()
        } else {
            // Process only new systems and their links to existing ones
            new_system_indices
        };

        // ── 2. Explicit dependencies for new/changed systems ──
        // An explicit edge between two systems of stages the stage order ranks (ADR-021) never
        // enters the graph: agreeing with the stage order it is already satisfied by the stage
        // boundary (and as a graph edge it only pushed the later system to a deeper level,
        // splitting its stage into sequential sub-stages); contradicting it, no plan can honour
        // it — that is an error naming both systems and stages, not a silently dropped request.
        // An `independent()` pair asked for no particular order, so the stage order satisfies it.
        for &idx in &systems_to_process {
            let system = &self.systems[idx];
            for (earlier, later) in system
                .after
                .iter()
                .map(|&a| (a, system.id))
                .chain(system.before.iter().map(|&b| (system.id, b)))
            {
                let (Some(le), Some(ll)) = (self.label_of(earlier), self.label_of(later)) else {
                    continue;
                };
                if self.stage_precedence(le, ll) == Some(std::cmp::Ordering::Greater)
                    && !self.order_free_pairs.contains(&(earlier, later))
                {
                    return Err(SchedulerError::OrderingAgainstStages {
                        earlier: self.name_of(earlier).to_string(),
                        later: self.name_of(later).to_string(),
                        earlier_stage: le.to_string(),
                        later_stage: ll.to_string(),
                    });
                }
            }
        }
        for &idx in &systems_to_process {
            let system = &self.systems[idx];

            // Runs after
            for &after_id in &system.after {
                if self.ranked_across_stages(after_id, system.id) {
                    continue;
                }
                if let (Some(&from), Some(&to)) = (
                    self.graph_nodes.get(&after_id),
                    self.graph_nodes.get(&system.id),
                ) {
                    // Check the edge does not already exist
                    if !self.has_edge_between(from, to) {
                        self.dependency_graph
                            .add_edge(from, to, ConflictKind::Explicit);
                        self.edge_set.insert((from, to));
                        self.edge_info.push(GraphEdgeInfo {
                            from_id: after_id,
                            to_id: system.id,
                            kind: ConflictKind::Explicit,
                        });
                    }
                }
            }

            // Runs before
            for &before_id in &system.before {
                if self.ranked_across_stages(system.id, before_id) {
                    continue;
                }
                if let (Some(&from), Some(&to)) = (
                    self.graph_nodes.get(&system.id),
                    self.graph_nodes.get(&before_id),
                ) {
                    if !self.has_edge_between(from, to) {
                        self.dependency_graph
                            .add_edge(from, to, ConflictKind::Explicit);
                        self.edge_set.insert((from, to));
                        self.edge_info.push(GraphEdgeInfo {
                            from_id: system.id,
                            to_id: before_id,
                            kind: ConflictKind::Explicit,
                        });
                    }
                }
            }
        }

        // Optimization: when the graph has no edges at all, has_path() is always
        // false — skip the O(N²) BFS runs. Taken AFTER the explicit-dependency
        // section: the user's `.before/.after/.chain` edges are already in the
        // graph on the FIRST compile too, and the barrier guards below must see
        // them (a chain ordering an exclusive system BEFORE a params system is
        // legal — blind barrier edges would fabricate a CircularDependency).
        let has_existing_edges = !self.edge_set.is_empty();

        // ── 3. Sequential barriers ──
        // One dummy barrier node per barrier group instead of O(N×M) edges:
        //   the group's parallel systems → barrier → the group's sequential systems
        // Result: N+M edges instead of N×M. A group is a stage the stage order ranks, or the
        // shared group of graph-interleaved `Custom` stages (ADR-021, `barrier_group`).
        for old_id in std::mem::take(&mut self.barrier_ids) {
            if let Some(old_barrier) = self.graph_nodes.remove(&old_id) {
                self.dependency_graph.remove_node(old_barrier);
                self.edge_set
                    .retain(|&(a, b)| a != old_barrier && b != old_barrier);
                self.edge_info
                    .retain(|e| e.from_id != old_id && e.to_id != old_id);
            }
        }
        {
            use std::collections::BTreeMap;
            // Group → (parallel ids, sequential ids); a BTreeMap so barrier ids are deterministic.
            let mut groups: BTreeMap<Option<StageLabel>, (Vec<SystemId>, Vec<SystemId>)> =
                BTreeMap::new();
            for &par_idx in &self.par_system_indices {
                let s = &self.systems[par_idx];
                groups.entry(self.barrier_group(&s.stage_label)).or_default().0.push(s.id);
            }
            for &seq_idx in &self.seq_system_indices {
                let s = &self.systems[seq_idx];
                groups.entry(self.barrier_group(&s.stage_label)).or_default().1.push(s.id);
            }
            for (par_ids, seq_ids) in groups.into_values() {
                if par_ids.is_empty() || seq_ids.is_empty() {
                    continue;
                }
                let barrier_sys_id = SystemId(u32::MAX - self.barrier_ids.len() as u32);
                self.barrier_ids.push(barrier_sys_id);
                let barrier_node = self.dependency_graph.add_node(barrier_sys_id);
                self.graph_nodes.insert(barrier_sys_id, barrier_node);

                // Parallel → barrier
                for par_id in par_ids {
                    if let Some(&par_node) = self.graph_nodes.get(&par_id) {
                        if !self.has_edge_between(par_node, barrier_node)
                            && (has_existing_edges
                                && !self.dependency_graph.has_path(barrier_node, par_node)
                                || !has_existing_edges)
                        {
                            self.dependency_graph.add_edge(
                                par_node,
                                barrier_node,
                                ConflictKind::SequentialBarrier,
                            );
                            self.edge_set.insert((par_node, barrier_node));
                            self.edge_info.push(GraphEdgeInfo {
                                from_id: par_id,
                                to_id: barrier_sys_id,
                                kind: ConflictKind::SequentialBarrier,
                            });
                        }
                    }
                }

                // Barrier → sequential
                for seq_id in seq_ids {
                    if let Some(&seq_node) = self.graph_nodes.get(&seq_id) {
                        if !self.has_edge_between(barrier_node, seq_node)
                            && (has_existing_edges
                                && !self.dependency_graph.has_path(seq_node, barrier_node)
                                || !has_existing_edges)
                        {
                            self.dependency_graph.add_edge(
                                barrier_node,
                                seq_node,
                                ConflictKind::SequentialBarrier,
                            );
                            self.edge_set.insert((barrier_node, seq_node));
                            self.edge_info.push(GraphEdgeInfo {
                                from_id: barrier_sys_id,
                                to_id: seq_id,
                                kind: ConflictKind::SequentialBarrier,
                            });
                        }
                    }
                }
            }
        }

        // ── 4. Write/Read conflicts for new/changed systems ─
        for &idx in &systems_to_process {
            let system_i = &self.systems[idx];
            let ai = match system_i.kind.access() {
                Some(a) => a,
                None => continue,
            };

            // Check conflicts against all other systems
            // For Write+Write conflicts, add an edge only if idx < j
            // to avoid duplication
            for j in 0..n {
                if j == idx {
                    continue;
                }

                let system_j = &self.systems[j];
                // ADR-021: the stage order already serializes a pair from two ranked stages — a
                // conflict edge there is redundant at best, and at worst fabricates a cycle
                // (BidirectionalWriteRead adds both directions) or splits the later stage.
                if self
                    .stage_precedence(&system_i.stage_label, &system_j.stage_label)
                    .is_some()
                {
                    continue;
                }
                let aj = match system_j.kind.access() {
                    Some(a) => a,
                    None => continue,
                };

                if let Some((conflict_kind, direction)) = detect_conflict_kind(
                    ai,
                    aj,
                    system_i.id,
                    system_j.id,
                    &self.type_names,
                    self.event_ordering_enabled,
                ) {
                    let is_symmetric = matches!(conflict_kind, ConflictKind::WriteWrite { .. })
                        || matches!(conflict_kind, ConflictKind::EventWriteWrite { .. })
                        || matches!(conflict_kind, ConflictKind::SharedEventReaders { .. })
                        || matches!(conflict_kind, ConflictKind::BidirectionalWriteRead { .. });
                    let is_bidirectional =
                        matches!(conflict_kind, ConflictKind::BidirectionalWriteRead { .. });

                    // For BidirectionalWriteRead we add edges in both directions
                    // to create a real cycle that will be detected as CircularDependency.
                    // If the user has declared an explicit ordering (via a pipeline,
                    // .before(), or .after()), we respect it: edges that contradict the
                    // explicit direction are suppressed, preventing a false cycle.
                    if is_bidirectional {
                        if idx > j {
                            continue; // process only once per pair
                        }
                        let explicit_fwd = self
                            .explicit_orderings
                            .contains(&(system_i.id, system_j.id));
                        let explicit_rev = self
                            .explicit_orderings
                            .contains(&(system_j.id, system_i.id));

                        // Add A→B edge — unless explicitly reversed
                        if let (Some(&from_a), Some(&to_a)) = (
                            self.graph_nodes.get(&system_i.id),
                            self.graph_nodes.get(&system_j.id),
                        ) {
                            if !self.has_edge_between(from_a, to_a) && !explicit_rev {
                                self.dependency_graph
                                    .add_edge(from_a, to_a, conflict_kind.clone());
                                self.edge_set.insert((from_a, to_a));
                                self.edge_info.push(GraphEdgeInfo {
                                    from_id: system_i.id,
                                    to_id: system_j.id,
                                    kind: conflict_kind.clone(),
                                });
                            }
                        }
                        // Add B→A edge — unless explicitly reversed
                        if let (Some(&from_b), Some(&to_b)) = (
                            self.graph_nodes.get(&system_j.id),
                            self.graph_nodes.get(&system_i.id),
                        ) {
                            if !self.has_edge_between(from_b, to_b) && !explicit_fwd {
                                self.dependency_graph
                                    .add_edge(from_b, to_b, conflict_kind.clone());
                                self.edge_set.insert((from_b, to_b));
                                self.edge_info.push(GraphEdgeInfo {
                                    from_id: system_j.id,
                                    to_id: system_i.id,
                                    kind: conflict_kind,
                                });
                            }
                        }
                        continue;
                    }

                    // direction = true means i→j, direction = false means j→i
                    let (from_idx, to_idx, from_id, to_id) = if direction {
                        (idx, j, system_i.id, system_j.id)
                    } else {
                        if j > idx {
                            // process only once per pair for WriteRead
                            continue;
                        }
                        (j, idx, system_j.id, system_i.id)
                    };

                    if is_symmetric && from_idx > to_idx {
                        continue;
                    }

                    // D5: for a symmetric conflict (WriteWrite / EventWriteWrite),
                    // an explicit ordering in EITHER direction already serializes
                    // the two systems, satisfying the conflict. Adding a
                    // registration-oriented edge on top could contradict it and
                    // fabricate a false CircularDependency (e.g. `before("b","a")`
                    // while `a` registered first). Respect the explicit ordering —
                    // its edge is already in the graph — and skip the conflict edge.
                    if is_symmetric
                        && (self.explicit_orderings.contains(&(from_id, to_id))
                            || self.explicit_orderings.contains(&(to_id, from_id)))
                    {
                        continue;
                    }

                    if let (Some(&from), Some(&to)) =
                        (self.graph_nodes.get(&from_id), self.graph_nodes.get(&to_id))
                    {
                        // A symmetric conflict needs SOME order, any order. When the graph
                        // already orders the pair the other way - through a chain of explicit
                        // orders (`first -> update -> a` while `a` registered before `first`),
                        // not only a direct one (D5 above) - that order serializes it, and the
                        // registration-order edge would only close a false cycle
                        // (SCHED-TRANSITIVE-CYCLE). An asymmetric conflict is checked the same way.
                        if !self.has_edge_between(from, to)
                            && !self.dependency_graph.has_path(to, from)
                        {
                            self.dependency_graph
                                .add_edge(from, to, conflict_kind.clone());
                            self.edge_set.insert((from, to));
                            self.edge_info.push(GraphEdgeInfo {
                                from_id,
                                to_id,
                                kind: conflict_kind,
                            });
                        }
                    }
                }
            }
        }

        Ok(())
    }

    /// Try to find a cycle description for the error message.
    fn find_cycle_description(&self) -> String {
        // Simple search: find pairs of systems with mutual dependencies
        let mut pairs = Vec::new();
        for edge in &self.edge_info {
            let reverse = self
                .edge_info
                .iter()
                .any(|e| e.from_id == edge.to_id && e.to_id == edge.from_id);
            if reverse {
                let from_name = self
                    .systems
                    .iter()
                    .find(|s| s.id == edge.from_id)
                    .map(|s| s.name.as_str())
                    .unwrap_or("?");
                let to_name = self
                    .systems
                    .iter()
                    .find(|s| s.id == edge.to_id)
                    .map(|s| s.name.as_str())
                    .unwrap_or("?");
                pairs.push(format!("{} <-> {}", from_name, to_name));
            }
        }
        if pairs.is_empty() {
            "the explicit orders (.before / .after / .chain) form a cycle".to_string()
        } else {
            pairs.dedup();
            let mut msg = pairs.join(", ");
            msg.push_str(
                "\n  Hint: resolve with scheduler.chain(&[\"a\", \"b\"]), \
                 scheduler.before(\"a\", \"b\"), or scheduler.after(\"b\", \"a\")",
            );
            msg
        }
    }

}
