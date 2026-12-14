use std::any::TypeId;

// ComponentMask (512-bit O(1) conflict mask) removed in the wave-4 dead-code
// pass: `assign_masks` was never called, so the masks stayed EMPTY and
// `conflicts_with` always took the linear-scan fallback — the whole mask
// fast-path (struct, fields, assign_masks, conflicts_with_fast) was dead (C8).
//
// ArchetypeMask (fixed 1024 bits) removed in CR-M4: its only live consumer was
// exclude_mask in Query::new (redundant after CR-M2 — Without is correctly
// filtered in matches_archetype), and beyond 1024 archetypes set/get silently
// degraded into a no-op (C-9).

/// Declaration of a system's Read/Write access to world data.
///
/// Stores `TypeId` vectors of read/written components and events. Conflicts
/// between systems are determined by a linear comparison of these vectors (the
/// number of components per system is small).
///
/// Conflict rules — analogous to the Rust borrow checker:
/// - Write + Read  → conflict
/// - Write + Write → conflict
/// - Read  + Read  → no conflict (parallel)
///
/// Also supports declaring access to events:
/// - `read_event<T>()` / `write_event<T>()` — declare reading/writing of events
/// - Two writers of the same event type conflict (WriteWrite)
/// - A writer and a reader of the same event type conflict (WriteRead)
/// - Two readers of the same event type — do NOT conflict
#[derive(Default, Clone, Debug)]
pub struct AccessDescriptor {
    /// Type ids of the components and resources the system reads, each once.
    pub reads: Vec<TypeId>,
    /// Type ids of the components and resources the system writes, each once.
    pub writes: Vec<TypeId>,
    /// Event types the system reads (TypeId, type_name).
    pub reads_event: Vec<(TypeId, &'static str)>,
    /// Event types the system writes (TypeId, type_name).
    pub writes_event: Vec<(TypeId, &'static str)>,
    /// Flag: the system uses `par_for_each` internally.
    /// The scheduler will not chunk such a system via ASD
    /// (avoids oversubscribing the rayon thread pool).
    pub uses_par_for_each: bool,
    /// Flag: the system needs ALL entities (global access).
    /// ASD chunking is forbidden — the system always receives the full SubWorld.
    pub needs_whole_world: bool,
    /// Flag: the system has STATE (`size_of::<S>() > 0` — `system!` state
    /// systems, capturing closures). ASD row-split is forbidden (W3-4): several
    /// split tasks would call `run(&mut self)` of ONE system concurrently — a
    /// race on the state. Set by the scheduler at registration; does not
    /// restrict parallelism BETWEEN systems.
    pub stateful: bool,
    /// Flag: the system MUTATES a resource (`ResMut`/`ResWrite`). ASD
    /// decomposition is FORBIDDEN (TD-37): a plain-fn system body runs once per
    /// chunk, so a resource mutation would be multiplied by the number of chunks
    /// (a silent bug only at scale) + a race on parallel chunks. Set by
    /// `ResMut::access()`/`ResWrite::access()`; does not restrict parallelism
    /// BETWEEN systems (that is decided by the conflict on the `writes` TypeId,
    /// which the resource also joins).
    pub writes_resource: bool,
    /// Flag: the system uses `Commands` (deferred structural operations). ASD
    /// decomposition is FORBIDDEN (TD-37): non-entity-local commands would be
    /// duplicated across chunks. Set by `Commands`/`CommandsParam::access()`.
    pub uses_commands: bool,
    /// Types and reserved capacities for event buffers.
    /// The scheduler calls `world.event_reserve::<T>(cap)` before running the
    /// system, to avoid reallocations on the hot send() path.
    pub event_reserves: Vec<(TypeId, usize)>,
}

impl AccessDescriptor {
    /// An empty declaration: nothing read or written, no flag set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Declare reading of the component or resource `T`. Declaring it again changes nothing.
    pub fn read<T: 'static>(mut self) -> Self {
        let tid = TypeId::of::<T>();
        if !self.reads.contains(&tid) {
            self.reads.push(tid);
        }
        self
    }

    /// Declare writing of the component or resource `T`. Declaring it again changes nothing.
    pub fn write<T: 'static>(mut self) -> Self {
        let tid = TypeId::of::<T>();
        if !self.writes.contains(&tid) {
            self.writes.push(tid);
        }
        self
    }

    /// Declare reading of events of type T.
    pub fn read_event<T: 'static>(mut self) -> Self {
        let tid = TypeId::of::<T>();
        let name = std::any::type_name::<T>();
        if !self.reads_event.iter().any(|(id, _)| *id == tid) {
            self.reads_event.push((tid, name));
        }
        self
    }

    /// Mark that the system uses `par_for_each` internally.
    /// The scheduler will not additionally chunk the system via ASD.
    pub fn par_for_each_used(mut self) -> Self {
        self.uses_par_for_each = true;
        self
    }

    /// Mark that the system needs access to ALL entities (global access).
    /// The scheduler will not chunk the system via ASD.
    pub fn whole_world(mut self) -> Self {
        self.needs_whole_world = true;
        self
    }

    /// Mark that the system MUTATES a resource (`ResMut`/`ResWrite`). Forbids ASD
    /// decomposition (the system body would run once per chunk ⇒ resource
    /// mutation × number of chunks). See TD-37.
    pub fn resource_write(mut self) -> Self {
        self.writes_resource = true;
        self
    }

    /// Mark that the system uses `Commands`. Forbids ASD decomposition
    /// (non-entity-local commands would be duplicated across chunks). See TD-37.
    pub fn commands_used(mut self) -> Self {
        self.uses_commands = true;
        self
    }

    /// Declare writing of events of type T.
    pub fn write_event<T: 'static>(mut self) -> Self {
        let tid = TypeId::of::<T>();
        let name = std::any::type_name::<T>();
        if !self.writes_event.iter().any(|(id, _)| *id == tid) {
            self.writes_event.push((tid, name));
        }
        self
    }

    /// Reserve capacity for the event buffer of type T.
    ///
    /// Avoids `Vec` reallocations during bulk event sending in a loop.
    /// The scheduler calls `world.event_reserve::<T>(capacity)` before running
    /// the system based on this declaration.
    pub fn event_reserve<T: 'static>(mut self, capacity: usize) -> Self {
        let tid = TypeId::of::<T>();
        self.event_reserves.push((tid, capacity));
        self
    }

    /// This declaration together with `other`: the union of the reads, the writes and the event
    /// accesses, every flag set in either, and the larger buffer reservation of each event type.
    pub fn merge(mut self, other: &AccessDescriptor) -> Self {
        // O(N+M) deduplication via HashSet instead of O(N²) contains+push
        Self::dedup_push(&mut self.reads, &other.reads);
        Self::dedup_push(&mut self.writes, &other.writes);
        Self::dedup_push_event(&mut self.reads_event, &other.reads_event);
        Self::dedup_push_event(&mut self.writes_event, &other.writes_event);
        // Propagate the par_for_each flag
        self.uses_par_for_each = self.uses_par_for_each || other.uses_par_for_each;
        self.needs_whole_world = self.needs_whole_world || other.needs_whole_world;
        self.stateful = self.stateful || other.stateful;
        self.writes_resource = self.writes_resource || other.writes_resource;
        self.uses_commands = self.uses_commands || other.uses_commands;
        // Merge event reservations (take the maximum per type)
        for &(tid, cap) in &other.event_reserves {
            if let Some(entry) = self.event_reserves.iter_mut().find(|(id, _)| *id == tid) {
                entry.1 = entry.1.max(cap);
            } else {
                self.event_reserves.push((tid, cap));
            }
        }
        self
    }

    /// O(N) data-conflict check via a linear comparison of the write/read
    /// vectors.
    ///
    /// Write(self) ∩ (Read(other) ∪ Write(other)) ≠ ∅, or
    /// Write(other) ∩ Read(self) ≠ ∅. The number of components per system is
    /// small, so a linear scan is enough.
    pub fn conflicts_with(&self, other: &AccessDescriptor) -> bool {
        if !self.writes.is_empty() || !other.writes.is_empty() {
            for w in &self.writes {
                if other.reads.contains(w) || other.writes.contains(w) {
                    return true;
                }
            }
            for w in &other.writes {
                if self.reads.contains(w) || self.writes.contains(w) {
                    return true;
                }
            }
        }
        // No writes — no conflict
        false
    }

    /// O(N+M) deduplication — linear scan for small sets, HashSet for large ones.
    fn dedup_push(vec: &mut Vec<TypeId>, items: &[TypeId]) {
        if items.is_empty() {
            return;
        }
        // Threshold: if the total size < 8 — O(N²) is cheaper than allocating a HashSet
        if vec.len() + items.len() < 8 {
            for &item in items {
                if !vec.contains(&item) {
                    vec.push(item);
                }
            }
            return;
        }
        // For large sets — HashSet as before
        let mut set: std::collections::HashSet<TypeId> = vec.iter().cloned().collect();
        for &item in items {
            if set.insert(item) {
                vec.push(item);
            }
        }
    }

    /// O(N+M) deduplication for event tuples (TypeId, type_name).
    fn dedup_push_event(vec: &mut Vec<(TypeId, &'static str)>, items: &[(TypeId, &'static str)]) {
        if items.is_empty() {
            return;
        }
        if vec.len() + items.len() < 8 {
            for &item in items {
                if !vec.iter().any(|(id, _)| *id == item.0) {
                    vec.push(item);
                }
            }
            return;
        }
        let mut set: std::collections::HashSet<TypeId> = vec.iter().map(|(id, _)| *id).collect();
        for &item in items {
            if set.insert(item.0) {
                vec.push(item);
            }
        }
    }

    /// Whether the declaration reads and writes nothing: no component, resource or event. The
    /// flags and the event reservations are not looked at.
    pub fn is_empty(&self) -> bool {
        self.reads.is_empty()
            && self.writes.is_empty()
            && self.reads_event.is_empty()
            && self.writes_event.is_empty()
    }
}

// ── One system's parameters against each other (PARAM-SELF-CONFLICT) ──

/// What ONE parameter of a system borrows, and the bounds of the entities it borrows them on: the
/// unit the self-conflict check of a system's parameters compares.
///
/// The scheduler keeps conflicting systems apart by their merged [`AccessDescriptor`]s. Inside one
/// system nothing does: every parameter is built for the same run, so two parameters that borrow
/// one value, one of them mutably, hold two live borrows of it. Such a system is refused when it is
/// registered ([`assert_params_disjoint`]), as Bevy refuses it (`error[B0001]`). Entity borrows
/// bounded by filters that cannot both hold - `With<M>` (or a `&M`/`&mut M` term) on one query,
/// `Without<M>` on the other - share no entity and do not conflict; a resource is one value, so
/// two borrows of it always meet.
#[derive(Clone, Debug, Default)]
pub struct ParamAccess {
    /// The parameter, as the refusal names it.
    pub param: String,
    /// Components the parameter reads on the entities it visits.
    pub components_read: Vec<(TypeId, &'static str)>,
    /// Components the parameter writes on the entities it visits.
    pub components_written: Vec<(TypeId, &'static str)>,
    /// Every entity the parameter visits has all of these...
    pub with: Vec<TypeId>,
    /// ...and none of these.
    pub without: Vec<TypeId>,
    /// Resources the parameter reads.
    pub resources_read: Vec<(TypeId, &'static str)>,
    /// Resources the parameter writes.
    pub resources_written: Vec<(TypeId, &'static str)>,
    /// Event queues the parameter reads: a reader advances the system's one cursor of the type.
    pub events_read: Vec<(TypeId, &'static str)>,
    /// Event queues the parameter writes.
    pub events_written: Vec<(TypeId, &'static str)>,
    /// The parameter is the system's command buffer (`&mut Commands`).
    pub commands: bool,
    /// The parameter reads any component of any entity and any resource: the context of a
    /// `system!` (`Ctx`), whose safe readers can name any type. Bevy's `&World`.
    pub reads_world: bool,
}

/// What two parameters of one system both borrow (see [`ParamAccess`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParamOverlap {
    /// A component both borrow on a common entity, one of them mutably.
    Component(&'static str),
    /// A resource both borrow, one of them mutably.
    Resource(&'static str),
    /// An event queue both use.
    Event(&'static str),
    /// Both are the command buffer.
    Commands,
    /// One reads the whole world (see [`ParamAccess::reads_world`]); the other writes this
    /// component or resource.
    World(&'static str),
}

fn push_entry(list: &mut Vec<(TypeId, &'static str)>, entry: (TypeId, &'static str)) {
    if !list.iter().any(|(t, _)| *t == entry.0) {
        list.push(entry);
    }
}

fn push_id(list: &mut Vec<TypeId>, id: TypeId) {
    if !list.contains(&id) {
        list.push(id);
    }
}

fn first_shared(
    written: &[(TypeId, &'static str)],
    read: &[(TypeId, &'static str)],
    other_written: &[(TypeId, &'static str)],
) -> Option<&'static str> {
    written
        .iter()
        .find(|(t, _)| read.iter().chain(other_written).any(|(u, _)| u == t))
        .map(|&(_, name)| name)
}

impl ParamAccess {
    /// An empty access of the parameter named `param`.
    pub fn named(param: impl Into<String>) -> Self {
        Self { param: param.into(), ..Self::default() }
    }

    /// The access of a parameter that reports only an [`AccessDescriptor`]: every type it declares is
    /// taken both as a component borrow on every entity and as a resource borrow, so the check can
    /// refuse more than it should, never let an overlap through.
    pub fn from_descriptor(param: impl Into<String>, access: &AccessDescriptor) -> Self {
        let mut p = Self::named(param);
        // A descriptor carries no type names: the refusal names the parameters instead.
        for &t in &access.reads {
            p.read_component_id(t, "");
            push_entry(&mut p.resources_read, (t, ""));
        }
        for &t in &access.writes {
            p.write_component_id(t, "");
            push_entry(&mut p.resources_written, (t, ""));
        }
        for &e in &access.reads_event {
            push_entry(&mut p.events_read, e);
        }
        for &e in &access.writes_event {
            push_entry(&mut p.events_written, e);
        }
        p.commands = access.uses_commands;
        p
    }

    /// The parameter reads component `T` on the entities it visits.
    pub fn read_component<T: 'static>(&mut self) {
        self.read_component_id(TypeId::of::<T>(), std::any::type_name::<T>());
    }

    /// The parameter writes component `T` on the entities it visits.
    pub fn write_component<T: 'static>(&mut self) {
        self.write_component_id(TypeId::of::<T>(), std::any::type_name::<T>());
    }

    /// [`read_component`](Self::read_component) by id.
    pub fn read_component_id(&mut self, id: TypeId, name: &'static str) {
        push_entry(&mut self.components_read, (id, name));
    }

    /// [`write_component`](Self::write_component) by id.
    pub fn write_component_id(&mut self, id: TypeId, name: &'static str) {
        push_entry(&mut self.components_written, (id, name));
    }

    /// Every entity the parameter visits has component `T`.
    pub fn require<T: 'static>(&mut self) {
        push_id(&mut self.with, TypeId::of::<T>());
    }

    /// No entity the parameter visits has component `T`.
    pub fn exclude<T: 'static>(&mut self) {
        push_id(&mut self.without, TypeId::of::<T>());
    }

    /// [`require`](Self::require) by id.
    pub fn require_id(&mut self, id: TypeId) {
        push_id(&mut self.with, id);
    }

    /// [`exclude`](Self::exclude) by id.
    pub fn exclude_id(&mut self, id: TypeId) {
        push_id(&mut self.without, id);
    }

    /// The parameter reads resource `T`.
    pub fn read_resource<T: 'static>(&mut self) {
        push_entry(&mut self.resources_read, (TypeId::of::<T>(), std::any::type_name::<T>()));
    }

    /// The parameter writes resource `T`.
    pub fn write_resource<T: 'static>(&mut self) {
        push_entry(&mut self.resources_written, (TypeId::of::<T>(), std::any::type_name::<T>()));
    }

    /// The parameter reads events `E`.
    pub fn read_event<E: 'static>(&mut self) {
        push_entry(&mut self.events_read, (TypeId::of::<E>(), std::any::type_name::<E>()));
    }

    /// The parameter writes events `E`.
    pub fn write_event<E: 'static>(&mut self) {
        push_entry(&mut self.events_written, (TypeId::of::<E>(), std::any::type_name::<E>()));
    }

    /// The parameter reads any component and any resource (see [`reads_world`](Self::reads_world)).
    pub fn read_world(&mut self) {
        self.reads_world = true;
    }

    /// No entity visited by `self` is visited by `other`: one requires a component the other
    /// excludes.
    pub fn entities_disjoint(&self, other: &ParamAccess) -> bool {
        self.with.iter().any(|t| other.without.contains(t))
            || self.without.iter().any(|t| other.with.contains(t))
    }

    /// What `self` and `other`, two parameters of one system, both borrow - `None` when they can
    /// be live together.
    pub fn overlap_with(&self, other: &ParamAccess) -> Option<ParamOverlap> {
        if self.commands && other.commands {
            return Some(ParamOverlap::Commands);
        }
        // A reader of the whole world meets every write, whatever entities the writer visits;
        // two readers of it share nothing mutable.
        if self.reads_world != other.reads_world {
            let writer = if self.reads_world { other } else { self };
            if let Some(&(_, name)) =
                writer.components_written.first().or(writer.resources_written.first())
            {
                return Some(ParamOverlap::World(name));
            }
        }
        if let Some(name) =
            first_shared(&self.resources_written, &other.resources_read, &other.resources_written)
                .or_else(|| {
                    first_shared(&other.resources_written, &self.resources_read, &self.resources_written)
                })
        {
            return Some(ParamOverlap::Resource(name));
        }
        // Any two uses of one queue meet: a writer pushes into the queue a reader walks, and two
        // readers advance the system's one cursor of the type.
        let mine = self.events_read.iter().chain(&self.events_written);
        for &(t, name) in mine {
            if other.events_read.iter().chain(&other.events_written).any(|(u, _)| *u == t) {
                return Some(ParamOverlap::Event(name));
            }
        }
        if self.entities_disjoint(other) {
            return None;
        }
        first_shared(&self.components_written, &other.components_read, &other.components_written)
            .or_else(|| {
                first_shared(&other.components_written, &self.components_read, &self.components_written)
            })
            .map(ParamOverlap::Component)
    }
}

/// The first two parameters of a system that cannot be live together: `(i, j, what)`, `i < j`.
pub fn first_param_overlap(params: &[ParamAccess]) -> Option<(usize, usize, ParamOverlap)> {
    for i in 0..params.len() {
        for j in i + 1..params.len() {
            if let Some(what) = params[i].overlap_with(&params[j]) {
                return Some((i, j, what));
            }
        }
    }
    None
}

/// The refusal of system `system`, whose parameters `a` and `b` both borrow `what`.
pub fn param_overlap_message(system: &str, a: &ParamAccess, b: &ParamAccess, what: &ParamOverlap) -> String {
    let named = |name: &str, otherwise: &str| {
        if name.is_empty() {
            otherwise.to_string()
        } else {
            format!("`{}`", readable_type_name(name))
        }
    };
    let (shared, advice) = match what {
        ParamOverlap::Component(name) => (
            format!("borrow the component {} on the same entities, and one of them writes it", named(name, "they declare")),
            "Bound the queries with filters that cannot both hold (`With<M>` on one, `Without<M>` on the other) or merge them into one query",
        ),
        ParamOverlap::Resource(name) => (
            format!("borrow the resource {}, and one of them writes it", named(name, "they declare")),
            "A resource is one value: take it once (`ResMut<T>` reads it too)",
        ),
        ParamOverlap::Event(name) => (
            format!("both use the event queue {}", named(name, "they declare")),
            "Take each event type once per system: a writer pushes into the queue a reader walks, and two readers advance the one cursor the system has; answer events in another system",
        ),
        ParamOverlap::Commands => (
            "are both the command buffer".to_string(),
            "Take `Commands` once",
        ),
        ParamOverlap::World(name) => (
            format!(
                "meet: one reads the whole world through the context, the other writes {}",
                named(name, "what it declares")
            ),
            "Take what the body reads as parameters instead of the context (`Res<T>`, a query, `Related<R>` for relations)",
        ),
    };
    format!(
        "system `{system}` cannot be registered: its parameters `{}` and `{}` {shared}, so a run would hold two live borrows of it (PARAM-SELF-CONFLICT). {advice}.",
        a.param, b.param
    )
}

/// Refuse a system two of whose parameters cannot be live together (see [`ParamAccess`]). Called
/// once, when the system is registered: it panics naming both parameters, as Bevy does.
pub fn assert_params_disjoint(system: &str, params: &[ParamAccess]) {
    if let Some((i, j, what)) = first_param_overlap(params) {
        panic!("{}", param_overlap_message(system, &params[i], &params[j], &what));
    }
}

/// `full` without module paths and lifetimes: `apex_core::query::Query<'_, '_, (&mut game::Pos,), ()>`
/// reads `Query<(&mut Pos,), ()>`.
pub fn readable_type_name(full: &str) -> String {
    let mut out = String::with_capacity(full.len());
    let mut segment = String::new();
    let mut chars = full.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\'' {
            // A lifetime says nothing to the reader: drop it with the separator after it.
            while chars.peek().is_some_and(|n| n.is_alphanumeric() || *n == '_') {
                chars.next();
            }
            if chars.peek() == Some(&',') {
                chars.next();
            }
            if chars.peek() == Some(&' ') {
                chars.next();
            }
        } else if c.is_alphanumeric() || c == '_' {
            segment.push(c);
        } else if c == ':' && chars.peek() == Some(&':') {
            chars.next();
            segment.clear();
        } else {
            out.push_str(&segment);
            segment.clear();
            out.push(c);
        }
    }
    out.push_str(&segment);
    out
}

/// Create an `AccessDescriptor` with declarative syntax.
///
/// Supports `read<T>`, `write<T>`, `read_event<T>`, `write_event<T>`.
///
/// # Example
///
/// ```ignore
/// access_desc!(read<Vel>, write<Pos>, read_event<DamageEvent>)
/// ```
#[macro_export]
macro_rules! access_desc {
    () => {
        $crate::AccessDescriptor::new()
    };
    ($($action:ident < $ty:ty >),+ $(,)?) => {{
        let mut desc = $crate::AccessDescriptor::new();
        $(
            desc = desc.$action::<$ty>();
        )+
        desc
    }};
}
