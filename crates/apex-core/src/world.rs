use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use std::any::TypeId;
use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::RwLock;

use crate::{
    archetype::{Archetype, ArchetypeId, TickCell},
    commands::Commands,
    component::{Component, ComponentId, ComponentInfo, ComponentRegistry, Tick},
    entity::{Entity, EntityAllocator, EntityLocation},
    error::{ErrorHandler, ErrorMode},
    events::EventRegistry,
    query::{QueryBuilder, WorldQuery},
    relations::{RelationRegistry, SubjectIndex, TargetIndex},
    resources::Resources,
    system_param::{EventReader, EventWriter, Res, ResMut},
    template::TemplateRegistry,
};

/// Attribution ladder for the spawn path -- a probe, not a road (see the module header).
/// A child module so it reaches the private stages of `spawn_at` WITHOUT widening their
/// visibility for the sake of an instrument.
#[doc(hidden)]
pub mod spawn_ladder;

// ── QueryCache ─────────────────────────────────────────────────

struct CacheEntry {
    arch_indices: Arc<[usize]>,
    /// How many of the world's archetypes this entry has already seen (archetypes
    /// are append-only — the list is only extended by the tail
    /// `archetypes[seen_arch_count..]`).
    seen_arch_count: usize,
}

/// Query cache key. The `ids` list ALONE is not enough: `(&A, &B)`
/// and `(&A, Without<B>)` produce the same `fill_ids` but different match
/// semantics — a key on ids alone would poison the cache between them. The
/// triple (ids, positive, required) uniquely defines the shape's match
/// semantics: without-set = ids − positive, optional-set = positive − required.
/// Query cache key (CR-M2b): one `u64` per component — ComponentId in the
/// lower 32 bits, role (required/without/optional) in the upper bits
/// (`WorldQuery::fill_cache_key`). Uniquely encodes the shape's match semantics:
/// `(&A, &B)`, `(&A, Without<B>)` and `(&A, Maybe<B>)` are
/// DISTINCT entries (they previously shared one — cache poisoning).
///
/// Allocation-free hot path: the key is built in a single pass into an inline
/// SmallVec, lookup is zero-copy over `&[u64]` (Borrow), ownership is taken only
/// on insertion.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct QueryCacheKey(SmallVec<[u64; 8]>);

impl std::borrow::Borrow<[u64]> for QueryCacheKey {
    fn borrow(&self) -> &[u64] {
        &self.0
    }
}

/// Archetype-index-list cache backing `World::query` (the `Query` `Shared`
/// source; incremental, CR-M2).
///
/// The invariants it relies on:
/// - archetypes are append-only (never removed, never change composition) →
///   an entry is extended ONLY by new archetypes from index `seen_arch_count`;
/// - moving an entity between archetypes does NOT invalidate the list: which
///   archetypes match a query is a property of the archetype's composition, not
///   of its rows;
/// - empty archetypes ARE INCLUDED in the list (the consumer skips them during
///   iteration) — otherwise an entity moving into an emptied archetype would be
///   lost.
pub(crate) struct QueryCache {
    entries: RwLock<FxHashMap<QueryCacheKey, CacheEntry>>,
}

impl QueryCache {
    pub fn new() -> Self {
        Self {
            entries: RwLock::new(FxHashMap::default()),
        }
    }

    pub fn get_or_compute(
        &self,
        key: &SmallVec<[u64; 8]>,
        archetypes: &[Archetype],
        matches: impl Fn(&Archetype) -> bool,
    ) -> Arc<[usize]> {
        let total = archetypes.len();

        // Hit path: an entry is current if it has seen all current archetypes.
        // Lookup by &[u64] — without building an owning key.
        {
            // Poison is benign here: the map is an append-only cache of derived
            // data — a panic elsewhere while holding the lock cannot leave it in
            // a logically corrupt state, so recover the guard instead of
            // propagating an unrelated panic across every future query.
            let map = self.entries.read().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = map.get(key.as_slice()) {
                if entry.seen_arch_count == total {
                    return entry.arch_indices.clone();
                }
            }
        }

        let mut map = self.entries.write().unwrap_or_else(|e| e.into_inner());
        // Double-check: another thread may have extended it between the read and
        // write lock.
        let (mut indices, start) = match map.get(key.as_slice()) {
            Some(entry) if entry.seen_arch_count == total => {
                return entry.arch_indices.clone();
            }
            Some(entry) => (entry.arch_indices.to_vec(), entry.seen_arch_count),
            None => (Vec::new(), 0),
        };

        // Extend only with new archetypes (append-only invariant).
        indices.extend(
            archetypes[start..]
                .iter()
                .enumerate()
                .filter(|(_, arch)| matches(arch))
                .map(|(i, _)| start + i),
        );

        let arch_indices: Arc<[usize]> = indices.into();
        map.insert(
            QueryCacheKey(key.clone()),
            CacheEntry {
                arch_indices: arch_indices.clone(),
                seen_arch_count: total,
            },
        );

        arch_indices
    }

    /// Full invalidation. Not needed in the current model (archetypes are
    /// append-only); it stays as a hook point for despawn compaction (CR-M4),
    /// should that ever appear.
    #[allow(dead_code)]
    pub fn invalidate(&self) {
        self.entries
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

// ── ArchetypeStats ─────────────────────────────────────────────

/// Summary from [`World::archetype_stats`]: number of archetypes, how many are
/// empty, total live rows, the maximum rows in a single archetype, and memory.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ArchetypeStats {
    /// Number of archetypes, empty ones included.
    pub archetypes: usize,
    /// Number of archetypes that hold no entity at the moment.
    pub empty_archetypes: usize,
    /// Number of rows across all archetypes: the entities stored in them.
    pub total_rows: usize,
    /// The largest number of rows in one archetype.
    pub max_rows_in_archetype: usize,
    /// Allocated for component data (Σ capacity × item_size).
    pub component_bytes: usize,
    /// Allocated for change/added ticks (Σ capacity × 4 × 2).
    pub tick_bytes: usize,
    /// Allocated for archetype entity lists (Σ capacity × 8).
    pub entity_bytes: usize,
}

impl ArchetypeStats {
    /// Total storage memory (components + ticks + entity lists).
    #[inline]
    pub fn total_bytes(&self) -> usize {
        self.component_bytes + self.tick_bytes + self.entity_bytes
    }
}

// ── ArchetypeKey ───────────────────────────────────────────────

/// Key for archetype_index — hashed without a heap allocation.
/// Stores components inline up to 12 of them via SmallVec.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct ArchetypeKey(SmallVec<[ComponentId; 12]>);

impl From<&[ComponentId]> for ArchetypeKey {
    fn from(ids: &[ComponentId]) -> Self {
        Self(ids.iter().copied().collect())
    }
}

/// Zero-copy lookup: lets `archetype_index.get(components)` work directly with
/// `&[ComponentId]` without creating a temporary ArchetypeKey.
impl std::borrow::Borrow<[ComponentId]> for ArchetypeKey {
    fn borrow(&self) -> &[ComponentId] {
        &self.0
    }
}

// ── World ──────────────────────────────────────────────────────

/// Generator of unique world ids (for binding [`QueryState`] to a world).
/// Starts at 1: id 0 is reserved as "nobody's" (a fresh QueryState).
static WORLD_ID_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// The container of everything: entities and their components, resources, events, and the
/// relations between entities.
///
/// Systems get their data from it, and a program usually has one main world. Components need no
/// registration: a type is registered the first time the world sees it.
pub struct World {
    /// Unique within the process; `QueryState` checks it so state from one world
    /// is not applied to another (main vs render vs isolated).
    pub(crate) world_id: u64,
    /// Held only by the world: whoever keeps state FOR this world (a system's event cursors)
    /// keeps a `Weak` of it and knows the world is gone when it no longer upgrades.
    pub(crate) alive: Arc<()>,
    pub(crate) entities: EntityAllocator,
    pub(crate) registry: ComponentRegistry,
    pub(crate) archetypes: Vec<Archetype>,
    pub(crate) archetype_index: FxHashMap<ArchetypeKey, ArchetypeId>,
    /// Index component → list of archetypes containing that component.
    /// Used in Query::new_with_tick for O(1) lookup of candidate archetypes
    /// instead of a linear scan over all archetypes.
    pub(crate) component_arch_index: FxHashMap<ComponentId, SmallVec<[ArchetypeId; 16]>>,
    pub(crate) current_tick: Tick,
    /// The change-detection base for systems: the tick of the previous frame
    /// boundary. `Changed<T>` inside systems compares a row's change-tick against
    /// this value (advanced by the scheduler at the end of the frame /
    /// `advance_change_tick`).
    pub(crate) last_run_tick: Tick,
    pub(crate) query_cache: QueryCache,
    pub(crate) relations: RelationRegistry,
    pub(crate) subject_index: SubjectIndex,
    pub(crate) target_index: TargetIndex,
    pub(crate) resources: Resources,
    pub(crate) events: EventRegistry,
    /// Registry of named templates (EntityTemplate).
    pub(crate) templates: TemplateRegistry,
    /// Chunking configuration for parallel iteration.
    pub(crate) chunk_config: ChunkConfig,
    /// §0.2a policy: what to do with conscious drops/refusals (log/panic/
    /// silent/custom) + anomaly counters. Per-world (see [`crate::error`]).
    pub(crate) error_handler: ErrorHandler,
    /// Composition-hook queue (W3-1): structural operations complete FIRST, then
    /// the dispatcher invokes hooks on a consistent world. Nested structural
    /// operations from hooks append to the same queue — processed by the same
    /// (outer) dispatcher, without recursion.
    pub(crate) hook_queue: Vec<HookEvent>,
    /// The hook dispatcher is already running higher up the stack (re-entrancy
    /// guard).
    pub(crate) hook_dispatch_active: bool,
    /// `(entity, component)` pairs whose `on_replace`/`on_remove` hooks are running higher up the
    /// stack: an operation on the same pair from inside them does not run them again.
    pub(crate) hooks_in_flight: Vec<(Entity, ComponentId)>,
    /// Bundle TYPE -> its resolved composition in this world (see [`BundleCache`]).
    pub(crate) bundles: BundleCache,
    /// Scratch for the column indices a single `spawn` hands to `write_into_batch`.
    /// Lives on the world so the steady state allocates nothing: the cached indices are
    /// copied into it, the borrow of the cache ends, and `&mut World` can be handed on.
    pub(crate) bundle_cols_scratch: Vec<usize>,
}

/// A deferred composition event for the hook dispatcher (W3-1).
#[derive(Clone, Copy)]
pub(crate) enum HookEvent {
    /// The component appeared on the entity: its `on_add` hook.
    Added(Entity, ComponentId),
    /// An insert wrote the component's value, new or over an old one: its `on_insert` hook.
    Inserted(Entity, ComponentId),
    RelationAdded {
        kind_idx: u32,
        subject: Entity,
        target: Entity,
    },
    RelationRemoved {
        kind_idx: u32,
        subject: Entity,
        target: Entity,
    },
    /// Pure sibling reorder (ADR-008): the edge set is unchanged — dispatched
    /// only to `on_relation_reorder` observers, never to add/remove hooks.
    RelationReordered {
        kind_idx: u32,
        subject: Entity,
        target: Entity,
    },
}

/// Rolls back a partially-built bulk-spawn batch on unwind (A6).
///
/// Bulk spawn (`spawn_many_inner`, `spawn_bundles_bulk`) pushes entities into
/// `arch.entities` one at a time inside the write loop, but bumps each column's
/// `len` (and tick cells) only once, AFTER the loop. If a user closure
/// (`make_bundle(i)`) or a bundle's `write_data_into_batch` panics mid-loop,
/// `arch.entities.len()` ends up larger than `col.len` — a broken archetype
/// invariant that makes later queries read uninitialized column rows.
///
/// The guard is armed around the loop and disarmed on success. On unwind its
/// `Drop` truncates `arch.entities` back to `start_row` (which equals the
/// untouched `col.len`), restoring the invariant. Column bytes written for
/// completed rows are leaked rather than dropped, which is memory-safe under
/// unwind (the entities' locations were never published).
struct BulkSpawnRollback<'a> {
    world: &'a mut World,
    arch_idx: usize,
    start_row: usize,
    armed: bool,
}

impl Drop for BulkSpawnRollback<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.world.archetypes[self.arch_idx]
                .entities
                .truncate(self.start_row);
        }
    }
}

impl World {
    /// An empty world: no entities, no resources, no event queues.
    ///
    /// The components declared with `#[derive(Component)]` are registered, and the built-in
    /// relation kinds ([`ChildOf`](crate::relations::ChildOf), `Owns`, `Likes`) are known.
    pub fn new() -> Self {
        let mut registry = ComponentRegistry::new();
        registry.register_all_auto();
        let mut world = Self {
            world_id: WORLD_ID_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            alive: Arc::new(()),
            entities: EntityAllocator::new(),
            registry,
            archetypes: Vec::new(),
            archetype_index: FxHashMap::default(),
            component_arch_index: FxHashMap::default(),
            current_tick: Tick(1),
            last_run_tick: Tick::ZERO,
            query_cache: QueryCache::new(),
            relations: RelationRegistry::new(),
            subject_index: SubjectIndex::new(),
            target_index: TargetIndex::new(),
            resources: Resources::new(),
            events: EventRegistry::new(),
            templates: TemplateRegistry::new(),
            chunk_config: ChunkConfig::default(),
            error_handler: ErrorHandler::default(),
            hook_queue: Vec::new(),
            hook_dispatch_active: false,
            hooks_in_flight: Vec::new(),
            bundles: BundleCache::default(),
            bundle_cols_scratch: Vec::new(),
        };
        world
            .archetypes
            .push(Archetype::new(ArchetypeId::EMPTY, SmallVec::new(), &[]));
        world
            .archetype_index
            .insert(ArchetypeKey(SmallVec::new()), ArchetypeId::EMPTY);
        // The built-in relation kinds are known to every world, so a document holding them
        // restores into a fresh one (a kind registered only on first use was unknown there,
        // and its relations were dropped - a hierarchy came back flat, SERDE-RELKIND).
        world.relations.get_or_register::<crate::relations::ChildOf>();
        world.relations.get_or_register::<crate::relations::Owns>();
        world.relations.get_or_register::<crate::relations::Likes>();
        world
    }

    /// Make relation kind `R` known to this world before any relation of it exists.
    ///
    /// Restoring a snapshot, a transfer or a prefab finds a relation's kind by its name, so the
    /// receiving world must know every kind the document holds; a kind it does not know is
    /// dropped and reported through the [`error_handler`](Self::error_handler). The built-in
    /// kinds (`ChildOf`, `Owns`, `Likes`) are known from [`World::new`]; register your own here
    /// or in a [`WorldRegistrar`](crate::WorldRegistrar). Idempotent.
    pub fn register_relation_kind<R: crate::relations::RelationKind>(&mut self) {
        self.relations.get_or_register::<R>();
    }

    /// The world's unique id within the process (binds [`QueryState`]).
    #[inline]
    pub fn id(&self) -> u64 {
        self.world_id
    }

    /// Auto-run interval for [`check_change_ticks`](Self::check_change_ticks):
    /// every 2²⁶ ticks. Wall-clock time depends on the TICK RATE, not the frame
    /// rate: the scheduler advances the tick once per stage window
    /// (`open_stage_change_window`) plus once per frame boundary, so
    /// `interval ≈ 2²⁶ / (fps · (stages + 1))` — e.g. ~39 hours for a 7-stage
    /// schedule at 60 FPS (480 ticks/s), not "2²⁶ frames". Must stay much
    /// smaller than `2³¹ − Tick::MAX_CHANGE_AGE`, so a tick cannot "wrap
    /// around" between clamp passes (PE-C7).
    const TICK_CHECK_INTERVAL: u32 = 1 << 26;

    /// Advances the global tick. **Does not flush events** — the scheduler makes
    /// them readable at the start of a run and after every stage. For use without a
    /// Scheduler, call [`flush_all_events()`](Self::flush_all_events) manually.
    pub fn tick(&mut self) {
        self.current_tick.0 = self.current_tick.0.wrapping_add(1);
        if self.current_tick.0.is_multiple_of(Self::TICK_CHECK_INTERVAL) {
            self.check_change_ticks();
        }
    }

    /// **The tick a change-driven reader reads at, with its window closed behind it** (ADR-016).
    ///
    /// Returns the current tick and advances the clock (Bevy's `World::increment_change_tick`,
    /// 1:1). A reader that records "I have seen everything up to tick `T`" must not leave the world
    /// standing on `T`: a write made after the reader on that same tick is stamped `T`, the next
    /// run compares `is_newer_than(T)` - strictly greater - and the write is invisible FOREVER, not
    /// late. Inside a schedule the stage windows advance the clock between systems, which is why
    /// the hole only shows for readers called directly (an editor maintenance pass, an extract
    /// between frames) - and why it hid so long: in the engine built on this crate, a transform
    /// spawned right after a direct `propagate_transforms` never received its `GlobalTransform`.
    ///
    /// Use it wherever a reader stamps its own base (`last_run = world.current_tick()`): one call,
    /// and every later write is strictly newer than the mark.
    #[inline]
    pub fn increment_change_tick(&mut self) -> Tick {
        let read_at = self.current_tick;
        self.tick();
        read_at
    }

    /// Advance the change-tick at the frame boundary: remember the current tick
    /// as the `Changed<T>` base for the next frame and increment `current_tick`.
    ///
    /// Called by the scheduler at the end of `run()`/`run_sequential()`. After
    /// this, `Changed<T>` inside systems reliably detects mutations from **this**
    /// frame (rather than "everything"). On the first frame the base is
    /// `Tick::ZERO` (everything new is visible).
    #[inline]
    pub fn advance_change_tick(&mut self) {
        self.last_run_tick = self.current_tick;
        self.current_tick.0 = self.current_tick.0.wrapping_add(1);
        if self.current_tick.0.is_multiple_of(Self::TICK_CHECK_INTERVAL) {
            self.check_change_ticks();
        }
    }

    /// Clamp stale change-ticks to the [`Tick::MAX_CHANGE_AGE`] window (analogous
    /// to Bevy's `check_change_ticks`).
    ///
    /// `Changed<T>` uses wrapping comparison, correct for a difference < 2³¹: a
    /// row unchanged for longer would become falsely Changed after
    /// `2³¹ / ticks-per-second` of uptime (≈ 52 days at the typical 480 ticks/s
    /// of a 7-stage schedule @60 FPS — the tick advances per STAGE, not per
    /// frame). The clamp pulls such ticks to the window boundary, keeping
    /// "unchanged for a long time" forever. Runs automatically from
    /// [`tick`](Self::tick)/[`advance_change_tick`](Self::advance_change_tick)
    /// once every `TICK_CHECK_INTERVAL`; public for prod servers / editors with
    /// their own loop.
    pub fn check_change_ticks(&mut self) {
        let current = self.current_tick;
        self.resources.check_change_ticks(current);
        for arch in &mut self.archetypes {
            for col in &mut arch.columns {
                col.check_change_ticks(current);
            }
        }
        self.last_run_tick.check_against(current);
    }

    /// The world's change-detection window: `Changed<T>`/`Added<T>` in a query built from the
    /// world ([`query`](Self::query), [`Query::new`](crate::query::Query::new), `QueryState`,
    /// the relation queries) see rows written after it.
    ///
    /// Outside a schedule it is the last frame boundary
    /// ([`advance_change_tick`](Self::advance_change_tick)); `Tick::ZERO` before the first.
    /// While the scheduler runs an exclusive system or a run condition, it is THAT system's or
    /// condition's own last run - so a reader sees what changed since it itself last looked,
    /// whatever ran or was rebuilt in between (Bevy's `last_change_tick_scope`).
    #[inline]
    pub fn last_run_tick(&self) -> Tick {
        self.last_run_tick
    }

    /// Set the change-detection base (`Changed<T>`/`Added<T>` compare a row's
    /// change-tick against it). **Internal scheduler API:** it sets this before
    /// each STAGE equal to the tick at which that stage last ran. Together with
    /// advancing `current_tick` between stages ([`tick`](Self::tick)) this gives **cross-stage
    /// change detection**: a write in a late stage of frame N is visible to an
    /// earlier stage of frame N+1, which a single per-frame base would miss.
    /// Direct use outside the scheduler is usually unnecessary.
    #[inline]
    pub fn set_last_run_tick(&mut self, tick: Tick) {
        self.last_run_tick = tick;
    }

    /// Flush specific event types (by TypeId). Used by the Scheduler for
    /// per-Stage flush.
    pub fn flush_events_by_type(&mut self, type_ids: &[std::any::TypeId]) {
        self.events.flush_by_type_id(type_ids);
    }

    /// Flush all events. Used when running without a Scheduler.
    pub fn flush_all_events(&mut self) {
        self.events.flush_all();
    }

    /// Make readable every event sent so far that no flush has reached yet, on
    /// every queue; a queue with nothing pending keeps its readable buffer as it is.
    ///
    /// The scheduler calls it at the start of a run and after every stage, so an
    /// event sent from outside the systems - between frames, through a bridge, by
    /// the world itself (`Removed<T>`) or by a script's commands - reaches the
    /// readers of the same frame. Without a scheduler use
    /// [`advance_frame`](Self::advance_frame) or
    /// [`flush_all_events`](Self::flush_all_events).
    pub fn flush_pending_events(&mut self) {
        self.events.flush_pending();
    }

    /// End the frame: **flush all events + advance the change-tick**.
    ///
    /// A self-contained replacement for the manual `flush_all_events()` +
    /// `tick()` pair when running **without a scheduler**. Call it once at
    /// the end of each game-loop iteration:
    ///
    /// ```ignore
    /// loop {
    ///     // ... mutations, sending events ...
    ///     world.advance_frame(); // events visible next frame, change-tick++
    /// }
    /// ```
    ///
    /// The scheduler does per-stage flush itself; there it need not be called.
    pub fn advance_frame(&mut self) {
        self.flush_all_events();
        self.advance_change_tick();
    }

    /// The world's change tick: what a write made now is stamped with.
    pub fn current_tick(&self) -> Tick {
        self.current_tick
    }
    /// The number of live entities.
    pub fn entity_count(&self) -> usize {
        self.entities.len()
    }
    /// The number of archetypes, empty ones included.
    pub fn archetype_count(&self) -> usize {
        self.archetypes.len()
    }
    /// The number of present resources.
    pub fn resource_count(&self) -> usize {
        self.resources.len()
    }

    /// The type of every present resource, with its name (for diagnostics that hold a `TypeId`).
    pub fn resource_type_names(&self) -> impl Iterator<Item = (std::any::TypeId, &'static str)> + '_ {
        self.resources.type_names()
    }

    /// Get the current chunking configuration.
    #[inline]
    pub fn chunk_config(&self) -> &ChunkConfig {
        &self.chunk_config
    }

    /// Set the chunking configuration.
    #[inline]
    pub fn set_chunk_config(&mut self, config: ChunkConfig) {
        self.chunk_config = config;
    }

    /// The error policy for this world: what happens when an operation is refused or
    /// dropped instead of failing silently (log/panic/silent/custom + anomaly counters).
    /// See [`crate::error`]. Default: [`ErrorMode::Warn`].
    #[inline]
    pub fn error_handler(&self) -> &ErrorHandler {
        &self.error_handler
    }

    /// Mutable access to the error policy — e.g. `world.error_handler_mut().
    /// reset_counts()` before an end-of-frame "zero drops" assertion.
    #[inline]
    pub fn error_handler_mut(&mut self) -> &mut ErrorHandler {
        &mut self.error_handler
    }

    /// Replace the whole error policy (e.g. [`ErrorHandler::from_env`]).
    #[inline]
    pub fn set_error_handler(&mut self, handler: ErrorHandler) {
        self.error_handler = handler;
    }

    /// Shorthand for `world.error_handler_mut().set_mode(mode)` — the common
    /// case of flipping strict/quiet without rebuilding the handler.
    #[inline]
    pub fn set_error_mode(&mut self, mode: ErrorMode) {
        self.error_handler.set_mode(mode);
    }

    /// Remove all entities, preserving resources, registered components, and
    /// events.
    ///
    /// Analogous to `World::clear()` in Bevy. Useful for restarting a level or
    /// resetting a simulation. After the call `entity_count()` returns 0, but
    /// resources and components remain.
    pub fn clear_entities(&mut self) {
        // Collect all entity IDs first to avoid borrow issues
        let entities: Vec<Entity> = self
            .archetypes
            .iter()
            .flat_map(|a| a.entities.iter().copied())
            .collect();
        for entity in entities {
            self.despawn(entity);
        }
    }

    /// Register component `T` (if it is not yet) and return its id.
    ///
    /// Not required: a component is registered the first time the world sees it.
    pub fn register_component<T: Component>(&mut self) -> ComponentId {
        self.registry.register::<T>()
    }

    /// Register component `T` with serialization in the binary format, and return its id.
    ///
    /// The type's JSON and MessagePack forms come along. A component that already has
    /// serialization functions keeps them.
    pub fn register_component_serde<T: crate::component::Serializable>(&mut self) -> ComponentId {
        self.registry.register_serde::<T>()
    }

    /// Register a component with JSON serialization support.
    pub fn register_component_serde_json<T: crate::component::Serializable>(
        &mut self,
    ) -> ComponentId {
        self.registry.register_serde_json::<T>()
    }

    /// Register a component with **context-dependent** serde functions: a
    /// component with an external reference (asset Handle, Entity reference) is
    /// (de)serialized through [`SerdeContext`](crate::SerdeContext), which is
    /// passed into `WorldSerializer::snapshot_with`/`restore_with`. The resolver
    /// lives in the engine/editor ⇒ apex-ecs stays asset-agnostic. See
    /// [`ComponentRegistry::register_serde_with`].
    pub fn register_component_serde_with<T: Component>(
        &mut self,
        fns: crate::component::ComponentSerdeFns,
    ) -> ComponentId {
        self.registry.register_serde_with::<T>(fns)
    }

    /// Register Entity-reference remapping for component `T`: on snapshot
    /// `restore`, old Entity ids INSIDE `T` (e.g. `Target(Entity)`) are updated to
    /// the new ones by a second restore pass via
    /// [`MapEntities::map_entities`](crate::component::MapEntities::map_entities).
    /// Without this, Entity references point into the void after restore.
    pub fn register_map_entities<T: Component + crate::component::MapEntities>(
        &mut self,
    ) -> ComponentId {
        let id = self.registry.get_or_register::<T>();
        let map_fn: crate::component::MapEntitiesFn = |ptr, f| {
            // SAFETY: `ptr` is a valid `*mut T` of a live component (restore contract).
            let val = unsafe { &mut *(ptr as *mut T) };
            val.map_entities(f);
        };
        self.registry.set_map_entities(id, map_fn);
        id
    }

    /// Remap Entity references inside all of `entity`'s components that
    /// registered a [`MapEntitiesFn`](crate::component::MapEntitiesFn), via `f`.
    /// Called by `restore` AFTER the full old→new map is built (including forward
    /// references). No-op for a dead entity / components without remapping.
    pub fn map_entity_refs(&mut self, entity: Entity, f: &mut dyn FnMut(Entity) -> Entity) {
        let Some(loc) = self.entities.get_location(entity) else {
            return;
        };
        let arch_idx = loc.archetype_id.0 as usize;
        let row = loc.row as usize;
        // Snapshot (component_id, map_fn) first — avoids holding a shared borrow
        // of the archetype while taking a mutable one below.
        let mapped: SmallVec<[(ComponentId, crate::component::MapEntitiesFn); 8]> = self.archetypes
            [arch_idx]
            .component_ids
            .iter()
            .filter_map(|&cid| {
                self.registry
                    .get_info(cid)
                    .and_then(|i| i.map_entities)
                    .map(|mf| (cid, mf))
            })
            .collect();
        let this_run = self.current_tick;
        for (cid, map_fn) in mapped {
            let arch = &mut self.archetypes[arch_idx];
            if let Some(col_idx) = arch.column_index(cid) {
                // SAFETY: `row` is live in this archetype; `map_fn` was registered
                // for the type stored in column `cid`.
                let ptr = unsafe { arch.columns[col_idx].get_ptr(row) };
                unsafe { map_fn(ptr, f) };
                // This IS a write, so change detection has to see it. Writing through the raw
                // pointer bypasses `Mut<T>`'s lazy stamp, and without this the remap was invisible:
                // a `Changed<T>` filter never fired, and a consumer caching per-component ticks
                // (the editor's inspector tree) kept serving the pre-remap value — the reference
                // was repaired in the world and stale everywhere that looks at it.
                let col = &mut arch.columns[col_idx];
                if let Some(cell) = col.change_ticks.get_mut(row) {
                    *cell.get_mut() = this_run;
                    col.max_change_tick.raise(this_run);
                    col.raise_block(row, this_run);
                }
            }
        }
    }

    // ── Composition hooks (W3-1) ───────────────────────────────

    /// Register an `on_add` hook for component `T`: called after `T` APPEARED on
    /// an entity (spawn / insert of a new one; replacing the value of an existing
    /// component does NOT fire the hook — that is `on_insert`, and `Changed`, not `Added`).
    ///
    /// The hook is invoked on a consistent world (after the structural operation
    /// completes) and may perform any operations, including structural ones.
    /// One hook per component; re-registration panics (for multiple subscribers
    /// use events). The four hooks are described at [`ComponentHookFn`](crate::component::ComponentHookFn).
    pub fn on_add<T: Component>(&mut self, hook: crate::component::ComponentHookFn) {
        self.set_component_hook::<T>("on_add", hook, crate::component::FLAG_ON_ADD, |h| &mut h.on_add);
    }

    /// Register an `on_insert` hook for component `T`: called after an insert wrote a value of
    /// `T` - a spawn, an insert of a component the entity lacked (after its `on_add`), or an
    /// insert over the value it had. With [`on_replace`](Self::on_replace) it keeps an index over
    /// the VALUE of `T` in step with the world: `on_replace` takes the old value out, `on_insert`
    /// puts the new one in. Runs on a consistent world, as `on_add`.
    ///
    /// One hook per component; re-registration panics.
    pub fn on_insert<T: Component>(&mut self, hook: crate::component::ComponentHookFn) {
        self.set_component_hook::<T>("on_insert", hook, crate::component::FLAG_ON_INSERT, |h| &mut h.on_insert);
    }

    /// Register an `on_replace` hook for component `T`: called BEFORE a value of `T` leaves the
    /// entity - overwritten by an insert, or removed by `remove`/`despawn` (then before
    /// `on_remove`). The old value is still in place: `world.get::<T>(entity)` reads it.
    ///
    /// One hook per component; re-registration panics.
    pub fn on_replace<T: Component>(&mut self, hook: crate::component::ComponentHookFn) {
        self.set_component_hook::<T>("on_replace", hook, crate::component::FLAG_ON_REPLACE, |h| &mut h.on_replace);
    }

    /// Register an `on_remove` hook for component `T`: called BEFORE the entity loses `T` -
    /// `remove`, `despawn`, the despawn of an entity whose despawn cascades to it, commands
    /// alike. The value is still in place (`world.get::<T>(entity)` reads it) and the entity is
    /// alive even when it is being despawned; the removal happens after the hook returns.
    ///
    /// One hook per component; re-registration panics.
    pub fn on_remove<T: Component>(&mut self, hook: crate::component::ComponentHookFn) {
        self.set_component_hook::<T>("on_remove", hook, crate::component::FLAG_ON_REMOVE, |h| &mut h.on_remove);
    }

    fn set_component_hook<T: Component>(
        &mut self,
        kind: &str,
        hook: crate::component::ComponentHookFn,
        flag: u8,
        slot: fn(&mut crate::component::ComponentHooks) -> &mut Option<crate::component::ComponentHookFn>,
    ) {
        let cid = self.registry.get_or_register::<T>();
        let current = slot(self.registry.hooks_mut(cid));
        assert!(
            current.is_none(),
            "{kind} hook for `{}` is already registered (one hook per component; use events for multiple subscribers)",
            std::any::type_name::<T>()
        );
        *current = Some(hook);
        self.registry.set_flag(cid, flag);
    }

    /// Declare: component `C` requires `R` (analogous to Bevy's
    /// `#[require]`).
    ///
    /// When `C` appears on an entity (spawn / insert), a missing `R` is pulled in
    /// via `R::default()` — an explicitly given value always wins. Requirements
    /// are transitive (if `R` itself requires something). For derive types the
    /// attribute is more convenient: `#[derive(Component)]
    /// #[require(LocalTransform)]`.
    ///
    /// ```ignore
    /// world.require_component::<MeshRenderer, LocalTransform>();
    /// world.require_component::<MeshRenderer, GlobalTransform>();
    /// let e = world.spawn((MeshRenderer::new(mesh, mat),)); // transforms pulled in
    /// ```
    pub fn require_component<C: Component, R: Component + Default>(&mut self) {
        self.registry.register_required::<C, R>();
    }

    /// Enable emission of [`Removed<T>`](crate::events::Removed) events when
    /// component `T` is lost (remove/despawn) — analogous to Bevy's
    /// `RemovedComponents`. Read via the usual event paths (`&[Removed<T>]` in
    /// `system!`, `event_reader`); per-reader cursors exclude duplicates.
    ///
    /// Idempotent. For non-enabled types, removals are not recorded (zero cost).
    pub fn track_removals<T: Component>(&mut self) {
        let cid = self.registry.get_or_register::<T>();
        self.events.register::<crate::events::Removed<T>>();
        self.registry.hooks_mut(cid).emit_removed = Some(|events, entity| {
            events
                .get_or_register_mut::<crate::events::Removed<T>>()
                .send(crate::events::Removed::new(entity));
        });
        self.registry
            .set_flag(cid, crate::component::FLAG_TRACK_REMOVED);
    }

    /// Register an `on_add` hook for relation kind `R`: called after a successful
    /// `add_relation` with `(subject, target)`. Multiple hooks per kind are
    /// allowed (fan-out) and fire in registration order.
    pub fn on_relation_add<R: crate::relations::RelationKind>(
        &mut self,
        hook: crate::relations::RelationHookFn,
    ) {
        let kind_idx = self.relations.get_or_register::<R>();
        self.relations.add_on_add(kind_idx, hook);
    }

    /// Register an `on_remove` hook for relation kind `R`: called after a pair
    /// disappears — an explicit `remove_relation` OR cleanup on despawn of the
    /// subject/target (including cascade; the entities may be dead by then).
    /// Multiple hooks per kind are allowed (fan-out), registration order.
    pub fn on_relation_remove<R: crate::relations::RelationKind>(
        &mut self,
        hook: crate::relations::RelationHookFn,
    ) {
        let kind_idx = self.relations.get_or_register::<R>();
        self.relations.add_on_remove(kind_idx, hook);
    }

    /// Register an `on_reorder` hook for relation kind `R`: called after a PURE
    /// sibling reorder (`set_relation_index`, or `insert_relation_at` on an
    /// existing pair) with `(subject, target)`. The edge set is unchanged on
    /// reorder, so add/remove hooks deliberately do not fire (ADR-008) — order
    /// mirrors (UI paint order, editor outliner) subscribe here. Multiple hooks
    /// per kind are allowed (fan-out), registration order.
    pub fn on_relation_reorder<R: crate::relations::RelationKind>(
        &mut self,
        hook: crate::relations::RelationHookFn,
    ) {
        let kind_idx = self.relations.get_or_register::<R>();
        self.relations.add_on_reorder(kind_idx, hook);
    }

    /// Hook dispatcher: called at the END of public structural operations.
    /// Fast path (no subscribers / queue empty) — a single check.
    #[inline]
    pub(crate) fn flush_hooks(&mut self) {
        if self.hook_queue.is_empty() || self.hook_dispatch_active {
            return;
        }
        self.flush_hooks_slow();
    }

    #[cold]
    fn flush_hooks_slow(&mut self) {
        // RAII: reset the dispatch flag and drop any undelivered hooks on the way
        // out — INCLUDING a panic in a user hook. Otherwise a panicking hook would
        // leave `hook_dispatch_active` set forever, silently disabling all future
        // hook dispatch and letting the queue grow unbounded (A7).
        struct DispatchGuard<'a> {
            world: &'a mut World,
        }
        impl Drop for DispatchGuard<'_> {
            fn drop(&mut self) {
                self.world.hook_queue.clear();
                self.world.hook_dispatch_active = false;
            }
        }

        self.hook_dispatch_active = true;
        let guard = DispatchGuard { world: self };
        let world = &mut *guard.world;

        let mut i = 0;
        // Hooks may append events to the tail of the queue (nested structural
        // operations) — a plain while over a growing Vec, without recursion.
        while i < world.hook_queue.len() {
            let ev = world.hook_queue[i];
            i += 1;
            match ev {
                HookEvent::Added(entity, cid) => {
                    // Required components (D2-4) arrived with the structural operation itself (ADR-019): the hook
                    // sees the entity with its full composition.
                    let hook = world.registry.hooks(cid).and_then(|h| h.on_add);
                    if let Some(f) = hook {
                        f(world, entity);
                    }
                }
                HookEvent::Inserted(entity, cid) => {
                    let hook = world.registry.hooks(cid).and_then(|h| h.on_insert);
                    if let Some(f) = hook {
                        f(world, entity);
                    }
                }
                HookEvent::RelationAdded {
                    kind_idx,
                    subject,
                    target,
                } => {
                    // Copy the inline list out: hooks take &mut World and may
                    // register further hooks mid-dispatch.
                    for f in world.relations.add_hooks(kind_idx) {
                        f(world, subject, target);
                    }
                }
                HookEvent::RelationReordered {
                    kind_idx,
                    subject,
                    target,
                } => {
                    for f in world.relations.reorder_hooks(kind_idx) {
                        f(world, subject, target);
                    }
                }
                HookEvent::RelationRemoved {
                    kind_idx,
                    subject,
                    target,
                } => {
                    for f in world.relations.remove_hooks(kind_idx) {
                        f(world, subject, target);
                    }
                }
            }
        }
        // `guard` drops here → clears the queue and resets the flag (also on panic).
    }

    /// Queue the hooks of a freshly created entity by the list of its
    /// components (the caller has already checked `registry.any_flags()`).
    fn queue_added_hooks(&mut self, entity: Entity, ids: &[ComponentId]) {
        self.queue_insert_hooks(entity, ids, &[]);
    }

    /// Queue the `on_add` hooks of `fresh` - components that appeared on `entity` - then the
    /// `on_insert` hooks of `fresh` and of `replaced` - components whose value the insert wrote
    /// over the old one: every `on_add` of the operation before any `on_insert`. Returns whether
    /// anything was queued (the caller has already checked `registry.any_flags()`).
    fn queue_insert_hooks(&mut self, entity: Entity, fresh: &[ComponentId], replaced: &[ComponentId]) -> bool {
        let before = self.hook_queue.len();
        for &cid in fresh {
            if self.registry.flags(cid) & crate::component::FLAG_ON_ADD != 0 {
                self.hook_queue.push(HookEvent::Added(entity, cid));
            }
        }
        for &cid in fresh.iter().chain(replaced) {
            if self.registry.flags(cid) & crate::component::FLAG_ON_INSERT != 0 {
                self.hook_queue.push(HookEvent::Inserted(entity, cid));
            }
        }
        self.hook_queue.len() != before
    }

    /// Whether the live `entity` holds component `cid`.
    #[inline]
    fn holds(&self, entity: Entity, cid: ComponentId) -> bool {
        self.entities
            .get_location(entity)
            .is_some_and(|loc| self.archetypes[loc.archetype_id.0 as usize].has_component(cid))
    }

    /// Run the `on_replace` hooks of `cids` on `entity`, then - when `removing` - their
    /// `on_remove` hooks, while the values are still in place (see
    /// [`ComponentHookFn`](crate::component::ComponentHookFn)). A hook whose component an
    /// earlier hook took away does not run. A pair whose hooks are already running higher up the
    /// stack is skipped: the operation a hook performs on its own component does not call the
    /// hook again. The hooks may change anything, so the caller reads the world afresh after.
    #[cold]
    fn run_before_hooks(&mut self, entity: Entity, cids: &[ComponentId], removing: bool) {
        let mark = self.hooks_in_flight.len();
        for &cid in cids {
            if !self.hooks_in_flight.contains(&(entity, cid)) {
                self.hooks_in_flight.push((entity, cid));
            }
        }
        if self.hooks_in_flight.len() == mark {
            return;
        }
        // RAII: the pairs leave the in-flight list also when a hook panics - otherwise their
        // hooks would be skipped for good.
        struct InFlight<'a> {
            world: &'a mut World,
            mark: usize,
        }
        impl Drop for InFlight<'_> {
            fn drop(&mut self) {
                self.world.hooks_in_flight.truncate(self.mark);
            }
        }
        let guard = InFlight { world: self, mark };
        let world = &mut *guard.world;
        let mine: SmallVec<[ComponentId; 8]> = world.hooks_in_flight[mark..].iter().map(|&(_, cid)| cid).collect();
        for &cid in &mine {
            let hook = world.registry.hooks(cid).and_then(|h| h.on_replace);
            if let Some(f) = hook {
                if world.holds(entity, cid) {
                    f(world, entity);
                }
            }
        }
        if removing {
            for &cid in &mine {
                let hook = world.registry.hooks(cid).and_then(|h| h.on_remove);
                if let Some(f) = hook {
                    if world.holds(entity, cid) {
                        f(world, entity);
                    }
                }
            }
        }
    }

    /// The `on_replace`/`on_remove` hooks of every component of `entity`, which is about to be
    /// despawned. A component a hook gives the entity meanwhile gets its hooks too: what the
    /// entity holds when they are done is what the despawn removes.
    #[cold]
    fn run_despawn_hooks(&mut self, entity: Entity) {
        let mut done: SmallVec<[ComponentId; 8]> = SmallVec::new();
        loop {
            let Some(loc) = self.entities.get_location(entity) else {
                return;
            };
            let pending: SmallVec<[ComponentId; 8]> = self.archetypes[loc.archetype_id.0 as usize]
                .component_ids
                .iter()
                .copied()
                .filter(|&cid| {
                    self.registry.flags(cid) & crate::component::REMOVE_HOOK_MASK != 0 && !done.contains(&cid)
                })
                .collect();
            if pending.is_empty() {
                return;
            }
            done.extend_from_slice(&pending);
            self.run_before_hooks(entity, &pending, true);
        }
    }

    /// The immediate emission of the `Removed<T>` event of a component the entity LOST (the
    /// caller has already checked `registry.any_flags()`; its `on_remove` hook ran before).
    fn notify_removed(&mut self, entity: Entity, cid: ComponentId) {
        let flags = self.registry.flags(cid);
        if flags & crate::component::FLAG_TRACK_REMOVED != 0 {
            let emit = self.registry.hooks(cid).and_then(|h| h.emit_removed);
            if let Some(f) = emit {
                f(&mut self.events, entity);
            }
        }
    }

    /// The component registry: every component type this world knows, with its id and layout.
    pub fn registry(&self) -> &ComponentRegistry {
        &self.registry
    }

    /// Mutable access to the component registry.
    pub fn registry_mut(&mut self) -> &mut ComponentRegistry {
        &mut self.registry
    }

    /// Every archetype of the world, empty ones included, indexed by archetype id.
    pub fn archetypes(&self) -> &[Archetype] {
        &self.archetypes
    }

    /// Archetype summary — debug / profiling.
    ///
    /// Empty archetypes are not reused for another composition and are not
    /// compacted (the append-only invariant is cheaper; a slot for a MATCHING
    /// composition is reused via archetype_index). This summary is a tool for
    /// observing their count.
    pub fn archetype_stats(&self) -> ArchetypeStats {
        let mut stats = ArchetypeStats {
            archetypes: self.archetypes.len(),
            ..Default::default()
        };
        for arch in &self.archetypes {
            let rows = arch.len();
            stats.total_rows += rows;
            if rows == 0 {
                stats.empty_archetypes += 1;
            }
            stats.max_rows_in_archetype = stats.max_rows_in_archetype.max(rows);
            stats.entity_bytes += arch.entities.capacity() * std::mem::size_of::<Entity>();
            for col in &arch.columns {
                let (data, ticks) = col.allocated_bytes();
                stats.component_bytes += data;
                stats.tick_bytes += ticks;
            }
        }
        stats
    }

    /// The relation kinds this world knows.
    pub fn relation_registry(&self) -> &RelationRegistry {
        &self.relations
    }

    /// Mutable access to the relation kinds this world knows.
    pub fn relation_registry_mut(&mut self) -> &mut RelationRegistry {
        &mut self.relations
    }

    /// Insert a component's raw serialized bytes by [`ComponentId`] (dynamic:
    /// the component type is not known statically — used on snapshot/prefab
    /// restore). The `_dyn` suffix marks a method addressed by id instead of by type.
    #[inline]
    pub fn insert_dyn(
        &mut self,
        entity: Entity,
        component_id: ComponentId,
        data: Vec<u8>,
        tick: Tick,
    ) {
        self.insert_raw(entity, component_id, data, tick);
    }

    pub(crate) unsafe fn archetype_ptr(&self, idx: usize) -> *mut Archetype {
        &self.archetypes[idx] as *const Archetype as *mut Archetype
    }

    // ── Resources ──────────────────────────────────────────────

    /// Insert a resource, stamping the current tick as its change tick.
    ///
    /// Over a present `T` the old value is dropped and the resource counts as changed, not
    /// added.
    pub fn insert_resource<T: Send + Sync + 'static>(&mut self, value: T) {
        let tick = self.current_tick;
        self.resources.insert(value, tick);
    }

    /// Put a resource back **as it was**, stamping `tick` as its change tick instead of the
    /// world's current one -- the closing half of a LOAN.
    ///
    /// [`insert_resource`](Self::insert_resource) is right for a value that ARRIVED: a new value
    /// is a change, and every reader gated on the tick owes itself a re-read. A loan is the other
    /// case, and it has no expression without this. A caller that takes a resource OUT of the
    /// world for the length of a call -- so a `&mut World` inside that call cannot alias it --
    /// and puts the same value back has changed nothing; the plain insert says it has, and a
    /// reader whose whole job is to skip work while the value stands still (an asset table's
    /// prepare pass, a cache keyed on the tick) then rebuilds every time anyone so much as LOOKS
    /// at the world through such a bracket.
    ///
    /// Read the tick before the take ([`resource_changed_tick`](Self::resource_changed_tick)) and
    /// hand it back here, and the loan becomes invisible -- which is what a loan is.
    ///
    /// **The judgement stays with the caller**, and it is a real one: if the borrower WROTE
    /// through the loan, put the value back the ordinary way, or the change it made is one no
    /// reader will ever see.
    pub fn insert_resource_with_tick<T: Send + Sync + 'static>(&mut self, value: T, tick: Tick) {
        self.resources.insert(value, tick);
    }

    /// Include resource `R` in the snapshot (opt-in, binary `postcard`). After this,
    /// `WorldSerializer::snapshot` saves the present resource `R`, and `restore`
    /// restores it. Without registration, resources do NOT go into the snapshot
    /// (the world may contain non-serializable resources — GPU handles, etc.).
    pub fn register_resource_serde<
        R: serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static,
    >(
        &mut self,
    ) {
        self.resources.register_serde::<R>();
    }

    /// Include resource `R` in the snapshot as a JSON value — for resources that ride a
    /// text document a person reads (a scene), the counterpart of `register_component_serde_json`.
    pub fn register_resource_serde_json<
        R: serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static,
    >(
        &mut self,
    ) {
        self.resources.register_serde_json::<R>();
    }

    /// Snapshot every resource registered via
    /// [`register_resource_serde`](Self::register_resource_serde) or
    /// [`register_resource_serde_json`](Self::register_resource_serde_json), sorted by type name.
    /// Consumed by `WorldSerializer`.
    pub fn snapshot_resources_serde(&self) -> Result<Vec<crate::resources::SerializedResource>, String> {
        self.resources.snapshot_serde()
    }

    /// [`snapshot_resources_serde`](Self::snapshot_resources_serde) with the format chosen by the
    /// caller (ADR-024): `None` — as registered, `Some(format)` — every resource in that format.
    pub fn snapshot_resources_serde_as(
        &self,
        format: Option<&str>,
    ) -> Result<Vec<crate::resources::SerializedResource>, String> {
        self.resources.snapshot_serde_as(format)
    }

    /// Restore one resource from its serde bytes written as `format`. `Ok(true)` = applied,
    /// `Ok(false)` = type not registered for serde on this world (the caller warns
    /// rather than dropping it silently). Consumed by `WorldSerializer`.
    pub fn restore_resource_serde(
        &mut self,
        type_name: &str,
        format: &str,
        bytes: &[u8],
    ) -> Result<bool, String> {
        let tick = self.current_tick;
        self.resources.restore_serde(type_name, format, bytes, tick)
    }


    /// Opt resource `R` into the name-addressed read-only JSON view
    /// (dynamic consumers: reflective bindings, scripting, inspector-class
    /// tools). Independent of the snapshot registry.
    pub fn register_resource_reflect<R: serde::Serialize + Send + Sync + 'static>(&mut self) {
        self.resources.register_reflect::<R>();
    }

    /// Serialize a reflect-registered resource to a JSON tree by name
    /// (full `type_name` or unambiguous last segment). `None` — name unknown/
    /// ambiguous or the resource is not currently present.
    pub fn resource_json_by_name(&self, name: &str) -> Option<Result<serde_json::Value, String>> {
        let fns = self.resources.reflect_by_name(name)?;
        (fns.to_json)(&self.resources)
    }

    /// The change tick of resource `T` (`None` when absent). Stamped by
    /// `insert_resource` and by a write through a [`ResMut`] (`deref_mut`; acquiring
    /// one stamps nothing). Compare with
    /// [`Tick::is_newer_than`](crate::component::Tick::is_newer_than).
    pub fn resource_changed_tick<T: Send + Sync + 'static>(&self) -> Option<Tick> {
        self.resources.changed_tick::<T>()
    }

    /// The tick at which resource `T` was added - inserted while the world held none of its
    /// type (`None` when absent). Inserting over a present value keeps it.
    pub fn resource_added_tick<T: Send + Sync + 'static>(&self) -> Option<Tick> {
        self.resources.added_tick::<T>()
    }

    /// Whether resource `T` was written after the world's window began
    /// ([`last_run_tick`](Self::last_run_tick)): in an exclusive system or a run condition, since
    /// that system ran or that condition was checked last; outside the scheduler, since the end
    /// of the last frame. `false` when absent. A system with parameters asks its `Res<T>`.
    pub fn is_resource_changed<T: Send + Sync + 'static>(&self) -> bool {
        self.resources
            .changed_tick::<T>()
            .is_some_and(|t| t.is_newer_than(self.last_run_tick))
    }

    /// Whether resource `T` was added after the world's window began (see
    /// [`is_resource_changed`](Self::is_resource_changed)). `false` when absent.
    pub fn is_resource_added<T: Send + Sync + 'static>(&self) -> bool {
        self.resources
            .added_tick::<T>()
            .is_some_and(|t| t.is_newer_than(self.last_run_tick))
    }

    /// Resource `T` as a [`Res`](crate::system_param::Res) whose `is_changed` / `is_added` measure
    /// from `last_run`; `None` when absent.
    #[inline]
    pub(crate) fn resource_in_window<T: Send + Sync + 'static>(
        &self,
        last_run: Tick,
    ) -> Option<crate::system_param::Res<'_, T>> {
        self.resources
            .get_with_ticks::<T>()
            .map(|(value, added, changed)| crate::system_param::Res::with_ticks(value, added, changed, last_run))
    }

    /// The change tick of a resource registered with
    /// [`register_resource_reflect`](Self::register_resource_reflect), by name
    /// (same resolution as [`resource_json_by_name`](Self::resource_json_by_name)).
    pub fn resource_changed_tick_by_name(&self, name: &str) -> Option<Tick> {
        let fns = self.resources.reflect_by_name(name)?;
        self.resources.changed_tick_by_type(&fns.type_id)
    }

    /// The resource of type `T`.
    ///
    /// # Panics
    ///
    /// If no `T` is present; [`try_resource`](Self::try_resource) returns `None` instead.
    #[track_caller]
    pub fn resource<T: Send + Sync + 'static>(&self) -> &T {
        self.resources.get::<T>()
    }

    /// Exclusive resource access with LAZY change detection (as Bevy's
    /// `World::resource_mut`): the returned [`ResMut`] stamps the change
    /// tick on `deref_mut` — merely acquiring it is not a change, so a
    /// read-or-skip pattern through the exclusive world no longer trips
    /// `Changed`-gated consumers. The eager low-level path remains on
    /// [`Resources::get_mut`] (explicitly documented stamping).
    #[track_caller]
    pub fn resource_mut<T: Send + Sync + 'static>(&mut self) -> crate::system_param::ResMut<'_, T> {
        self.try_resource_mut::<T>().unwrap_or_else(|| {
            panic!(
                "resource_mut: resource {} not found",
                std::any::type_name::<T>()
            )
        })
    }

    /// The resource of type `T`, or `None` if none is present.
    pub fn try_resource<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.resources.try_get::<T>()
    }

    /// Fallible [`resource_mut`](Self::resource_mut): `None` when no `T` is present. The same
    /// lazy contract: the change tick is stamped on `deref_mut`, not on acquisition.
    pub fn try_resource_mut<T: Send + Sync + 'static>(
        &mut self,
    ) -> Option<crate::system_param::ResMut<'_, T>> {
        let this_run = self.current_tick;
        let last_run = self.last_run_tick;
        let (ptr, tick) = self.resources.get_raw_parts::<T>()?;
        // SAFETY: `&mut self` guarantees exclusive access to the resource for
        // the borrow; ptr/tick come from `get_raw_parts` and live in the slot.
        Some(unsafe { crate::system_param::ResMut::from_raw_parts(ptr, tick, last_run, this_run) })
    }

    /// Take the resource of type `T` out of the world; `None` if none is present.
    pub fn remove_resource<T: Send + Sync + 'static>(&mut self) -> Option<T> {
        self.resources.remove::<T>()
    }

    /// Whether a resource of type `T` is present.
    pub fn has_resource<T: Send + Sync + 'static>(&self) -> bool {
        self.resources.contains::<T>()
    }

    // ── Events ─────────────────────────────────────────────────

    /// Register event type `T`: give the world a queue for it. Does nothing if it has one.
    ///
    /// A type must be registered before anything reads or writes it; only
    /// [`send_event`](Self::send_event) registers one on its own.
    pub fn add_event<T: Send + Sync + 'static>(&mut self) {
        self.events.register::<T>();
    }

    /// Check that this world has a queue for every event type `access` reads or
    /// writes - the declared access of system `system`.
    ///
    /// Event types are registered explicitly ([`add_event`](Self::add_event)); only
    /// [`send_event`](Self::send_event) registers a type on its own. A runner calls
    /// this before a system's first run, so a missing `add_event` is reported by
    /// the system and the event type, before any system runs, instead of by the
    /// parameter that finds no queue in the middle of a frame.
    pub fn check_event_access(
        &self,
        system: &str,
        access: &crate::access::AccessDescriptor,
    ) -> Result<(), crate::events::UnregisteredEvent> {
        let missing = |list: &[(TypeId, &'static str)], writes: bool| {
            list.iter()
                .find(|(tid, _)| !self.events.contains_type_id(*tid))
                .map(|&(_, event)| crate::events::UnregisteredEvent {
                    system: system.to_string(),
                    event,
                    writes,
                })
        };
        match missing(&access.writes_event, true).or_else(|| missing(&access.reads_event, false)) {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    /// [`check_event_access`](Self::check_event_access) that panics with the
    /// [`UnregisteredEvent`](crate::events::UnregisteredEvent) message: it names the
    /// system, the event type and the `add_event` call that registers it.
    #[track_caller]
    pub fn assert_event_access(&self, system: &str, access: &crate::access::AccessDescriptor) {
        if let Err(err) = self.check_event_access(system, access) {
            panic!("{err}");
        }
    }

    /// The queue of event type `T`.
    ///
    /// # Panics
    ///
    /// If `T` was not registered with [`add_event`](Self::add_event).
    #[track_caller]
    pub fn events<T: Send + Sync + 'static>(&self) -> &crate::events::Events<T> {
        self.events.get::<T>()
    }

    /// Mutable access to the queue of event type `T`.
    ///
    /// # Panics
    ///
    /// If `T` was not registered with [`add_event`](Self::add_event).
    #[track_caller]
    pub fn events_mut<T: Send + Sync + 'static>(&mut self) -> &mut crate::events::Events<T> {
        self.events.get_mut::<T>()
    }

    /// Send an event.
    ///
    /// If the event type is not yet registered, it is registered automatically
    /// (a call to `world.add_event::<T>()` is not required).
    pub fn send_event<T: Send + Sync + 'static>(&mut self, event: T) {
        self.events.get_or_register_mut::<T>().send(event);
    }

    /// Pre-allocate capacity for events of the given type.
    ///
    /// Avoids repeated reallocations when sending events in bulk within one tick.
    /// Call before the send loop.
    pub fn event_reserve<T: Send + Sync + 'static>(&mut self, capacity: usize) {
        self.events.get_or_register_mut::<T>().reserve(capacity);
    }

    /// Reserve capacity for events by TypeId.
    ///
    /// Called by the scheduler based on `AccessDescriptor::event_reserve()`.
    pub fn event_reserve_by_type(&mut self, type_id: TypeId, capacity: usize) {
        self.events.reserve_by_type(type_id, capacity);
    }

    pub(crate) fn event_queue_ptr<T: Send + Sync + 'static>(
        &self,
    ) -> Option<*mut crate::events::Events<T>> {
        self.events.get_raw_ptr::<T>()
    }

    /// Create an event reader with a per-reader cursor, from a system holding an
    /// exclusive `&mut World`.
    ///
    /// Takes `&mut self` (ADR-002): reading advances the queue's read cursor,
    /// so mutating it through a shared `&World` would be a safe-reachable data race
    /// — `World: Sync` lets safe code share `&World` across threads and call this on
    /// two threads at once, each doing `&mut *ptr` on the same queue. The exclusive
    /// borrow makes that unrepresentable. Systems that declare event access as a
    /// parameter (`EventReader<T>` / `Listen<E>`) go through the scheduler-validated
    /// path instead, never this method.
    #[inline]
    pub fn event_reader<T: Send + Sync + 'static>(&mut self) -> EventReader<'_, T> {
        // SAFETY: `&mut self` is exclusive, so no other access to `T`'s queue aliases.
        unsafe {
            let ptr = self
                .event_queue_ptr::<T>()
                .unwrap_or_else(|| crate::events::event_type_not_registered::<T>());
            EventReader::new(&mut *ptr)
        }
    }

    /// Create an event writer from a system holding an exclusive `&mut World`.
    ///
    /// Takes `&mut self` for the same reason as [`event_reader`](Self::event_reader)
    /// (ADR-002). For the common single-event case prefer
    /// [`send_event`](Self::send_event).
    #[inline]
    pub fn event_writer<T: Send + Sync + 'static>(&mut self) -> EventWriter<'_, T> {
        // SAFETY: `&mut self` is exclusive, so no other access to `T`'s queue aliases.
        unsafe {
            let ptr = self
                .event_queue_ptr::<T>()
                .unwrap_or_else(|| crate::events::event_type_not_registered::<T>());
            EventWriter::from_ptr(ptr)
        }
    }

    /// Read events through a shared `&World` WITHOUT the exclusivity guarantee
    /// (an ADR-002 escape hatch). Advancing the read cursor through `&self` races
    /// if two threads share this `&World` (`World: Sync`). Sound ONLY when the caller
    /// guarantees no concurrent access to `T`'s queue — e.g. the sequential Extract
    /// stage, which reads MainWorld events under a declared `Extract<Listen<E>>`
    /// access with no concurrent world access. `#[doc(hidden)]`: an internal escape,
    /// not blessed API — prefer the `&mut self` [`event_reader`](Self::event_reader).
    #[doc(hidden)]
    #[inline]
    /// # Safety
    /// No other access to `T`'s queue - on this thread or another sharing this `&World` - is
    /// live while the result is (two calls on one `&World` would otherwise be two live writers of
    /// one queue).
    pub unsafe fn event_reader_unchecked<T: Send + Sync + 'static>(&self) -> EventReader<'_, T> {
        unsafe {
            let ptr = self
                .event_queue_ptr::<T>()
                .unwrap_or_else(|| crate::events::event_type_not_registered::<T>());
            EventReader::new(&mut *ptr)
        }
    }

    /// Send events through a shared `&World` WITHOUT the exclusivity guarantee —
    /// symmetric escape hatch to
    /// [`event_reader_unchecked`](Self::event_reader_unchecked) (ADR-002). Same
    /// contract: sound only when the caller guarantees no concurrent access to `T`'s
    /// queue. `#[doc(hidden)]`: an internal escape, prefer the `&mut self`
    /// [`event_writer`](Self::event_writer).
    #[doc(hidden)]
    #[inline]
    /// # Safety
    /// No other access to `T`'s queue - on this thread or another sharing this `&World` - is
    /// live while the result is (two calls on one `&World` would otherwise be two live writers of
    /// one queue).
    pub unsafe fn event_writer_unchecked<T: Send + Sync + 'static>(&self) -> EventWriter<'_, T> {
        unsafe {
            let ptr = self
                .event_queue_ptr::<T>()
                .unwrap_or_else(|| crate::events::event_type_not_registered::<T>());
            EventWriter::from_ptr(ptr)
        }
    }

    // ── Spawn ──────────────────────────────────────────────────

    /// Create an entity from a Bundle.
    ///
    /// For an empty entity (no components) use `spawn(())`.
    /// For a single component — `spawn((MyComponent,))`.
    /// For several — `spawn((A, B, C))`.
    pub fn spawn<B: Bundle>(&mut self, bundle: B) -> Entity {
        let entity = self.entities.allocate();
        self.spawn_at(entity, bundle);
        entity
    }

    /// Entity reserver descriptor (shares the atomic high-water with the
    /// allocator). Cloned into [`Commands`] so that
    /// `commands.spawn().id()` yields a real `Entity` from a parallel system (1:1
    /// Bevy `Entities::reserve_entity`).
    #[inline]
    pub fn entity_reserver(&self) -> crate::entity::EntityReserver {
        self.entities.reserver()
    }

    /// Reserve a deterministic reuse-aware block of `size` entity indices
    /// (freed slots first, then fresh ones) and return a bound reserver. The
    /// scheduler calls this on the main thread in the rank order of the stage's
    /// systems → block bases/slices are deterministic, and reuse bounds the id
    /// space under churn (see [`EntityReserver`](crate::entity::EntityReserver),
    /// [`reclaim_entity_block_tail`](Self::reclaim_entity_block_tail)).
    #[inline]
    pub fn reserve_entity_block(&self, size: u32) -> crate::entity::EntityReserver {
        self.entities.reserve_block(size)
    }

    /// Return the unused tail of a block to the reuse pool (indices reserved
    /// by the block but not spawned). The scheduler calls this AFTER applying the
    /// stage's commands (`flush` grew the records), in rank order → deterministic
    /// reuse and a bounded id space under despawn+respawn churn.
    #[inline]
    pub fn reclaim_entity_block_tail(&mut self, unused: &[crate::entity::Entity]) {
        self.entities.reclaim_block_tail(unused);
    }

    /// Materialize records for all indices reserved via
    /// [`World::entity_reserver`]. Called by
    /// [`Commands::apply`](crate::commands::Commands::apply) before processing the
    /// queue, before spawn commands set components on reserved entities.
    /// Idempotent / cheap.
    #[inline]
    pub fn flush_reserved(&mut self) {
        self.entities.flush();
    }

    /// Spawn components onto an ALREADY reserved (via [`World::entity_reserver`])
    /// entity — the `commands.spawn().id()` path. Semantically identical to
    /// [`World::spawn`], but does not allocate a new id; it fills the passed one
    /// (its record is guaranteed by [`World::flush_reserved`] at the apply
    /// boundary).
    #[inline]
    pub fn spawn_reserved<B: Bundle>(&mut self, entity: Entity, bundle: B) {
        self.spawn_at(entity, bundle);
    }

    /// Shared spawn body: fill a SPECIFIC entity with the components of `bundle`.
    /// The entity's record is created if needed (`ensure_record`) — required for
    /// reserved ids that ran ahead of the flush; for a direct `spawn` (the
    /// allocator already created the record) this is a no-op.
    fn spawn_at<B: Bundle>(&mut self, entity: Entity, bundle: B) {
        // §0.2a (A10): spawning onto an entity that is ALREADY located would
        // orphan its current row (a phantom duplicate that later iterations walk
        // over uninitialised/stale storage). Reserved-but-unflushed ids are
        // location-less, so they pass; only a genuinely live entity trips this.
        // In debug it is a hard error (developer bug); in release we refuse
        // loudly and drop `bundle` rather than corrupt storage.
        if self.entities.get_location(entity).is_some() {
            #[cfg(debug_assertions)]
            panic!(
                "spawn_at on already-live entity {}:{} — would orphan its row",
                entity.index, entity.generation,
            );
            #[cfg(not(debug_assertions))]
            {
                crate::anomaly!(
                    self, crate::Severity::Warn, "World::spawn_at",
                    Some(entity), None,
                    "already-live entity refused (bundle dropped) to avoid orphaning its row"
                );
                return;
            }
        }
        self.entities.ensure_record(entity.index());
        // The bundle's composition, archetype and column layout are a property of the TYPE —
        // resolved once per type per world, not per spawn (see [`BundleCache`]).
        let slot = self.bundle_slot::<B>();
        let archetype_id = self.bundles.infos[slot].archetype;
        if self.bundles.infos[slot].decl_ids.is_empty() {
            // Fast path for an empty entity (spawn(()))
            let row = unsafe { self.archetypes[0].allocate_row(entity) } as u32;
            self.entities.set_location(
                entity,
                EntityLocation {
                    archetype_id: ArchetypeId::EMPTY,
                    row,
                },
            );
            return;
        }
        // Normal path. The column indices are copied into the world's scratch so the borrow of
        // the cache ends before `write_into_batch` takes `&mut World`; the scratch keeps its
        // capacity across spawns, so the steady state allocates nothing.
        let mut cols = std::mem::take(&mut self.bundle_cols_scratch);
        cols.clear();
        cols.extend_from_slice(&self.bundles.infos[slot].cols);
        let row = self.archetypes[archetype_id.0 as usize].entities.len();
        let tick = self.current_tick;
        self.archetypes[archetype_id.0 as usize]
            .entities
            .push(entity);
        // `write_into_batch` is the SAME write as `write_into` (data + ticks + `col.len`), only
        // with the column index already known instead of re-derived per component.
        // SAFETY: `archetype_id` is the bundle's cached archetype, `cols` its cached column
        // indices in `static_component_ids` order, and `row` the length of its entity list before
        // this push - the length of every column too, which the archetype keeps equal.
        unsafe { bundle.write_into_batch(self, archetype_id, row, tick, &cols) };
        self.bundle_cols_scratch = cols;
        self.write_required_defaults(slot, archetype_id, row, tick, true);
        self.entities.set_location(
            entity,
            EntityLocation {
                archetype_id,
                row: row as u32,
            },
        );
        if self.registry.any_flags() {
            let ids = self.bundles.infos[slot].sorted_ids.clone();
            self.queue_added_hooks(entity, &ids);
            self.flush_hooks();
        }
    }

    /// Internal shared method for `spawn_many` / `spawn_many_silent`.
    /// Always returns `Vec<Entity>`; the public wrappers decide whether to return
    /// it or ignore it.
    fn spawn_many_inner<B, F>(&mut self, count: usize, mut make_bundle: F) -> Vec<Entity>
    where
        B: Bundle,
        F: FnMut(usize) -> B,
    {
        if count == 0 {
            return Vec::new();
        }

        // Composition, archetype and column layout come from the shared [`BundleCache`] —
        // one derivation per bundle TYPE, the same one `spawn` uses. `sorted_ids` is the
        // archetype key and the hook order; `cols` is in DECLARATION order, which is what
        // `write_data_into_batch` traverses (traversal order matters: a mismatch writes a
        // component into another component's column — UB). §10.10: the composition is taken
        // STATICALLY (by the type `B`), without a `make_bundle(0)` probe — the closure is not
        // called an extra time for composition and need not be pure.
        let slot = self.bundle_slot::<B>();
        let ids = self.bundles.infos[slot].sorted_ids.clone();
        let col_indices: SmallVec<[usize; 8]> =
            self.bundles.infos[slot].cols.iter().copied().collect();

        let archetype_id = self.bundles.infos[slot].archetype;
        let arch_idx = archetype_id.0 as usize;
        let start_row = self.archetypes[arch_idx].entities.len();
        let tick = self.current_tick;

        self.archetypes[arch_idx].entities.reserve(count);
        for col in &mut self.archetypes[arch_idx].columns {
            col.reserve(count);
        }

        let entities = self.entities.allocate_batch(count);

        // ALWAYS per-entity: `make_bundle(i)` is called for EACH entity (the
        // closure contract is per-index data). The former bulk-copy "copy row 0 to
        // all" WAS INCORRECT: it called `make_bundle` only for row 0 ⇒
        // `spawn_many(n, |i| A(i))` silently gave ALL of them A(0) (loss of
        // per-entity data). `col_indices` (traversal order) makes the per-column
        // write correct. Perf: we write DATA per-entity (`write_data_into_batch`,
        // without ticks/len), and set ticks/`len` PER-COLUMN once per batch (resize
        // instead of count×ncols pushes).
        {
            // A6: if `make_bundle(i)` panics mid-loop, roll the archetype back to
            // a consistent state (entities.len() == col.len) instead of leaving
            // ghost entity rows over uninitialized column memory.
            let mut guard = BulkSpawnRollback {
                world: &mut *self,
                arch_idx,
                start_row,
                armed: true,
            };
            {
                let world = &mut *guard.world;
                for (i, &entity) in entities.iter().enumerate() {
                    let row = start_row + i;
                    let bundle = make_bundle(i);
                    world.archetypes[arch_idx].entities.push(entity);
                    // SAFETY: the columns of `col_indices` were reserved for `count` rows from
                    // `start_row` above; ticks and lengths are set for the whole batch below.
                    unsafe { bundle.write_data_into_batch(world, archetype_id, row, tick, &col_indices) };
                    world.write_required_defaults(slot, archetype_id, row, tick, false);
                }
            }
            guard.armed = false;
            drop(guard);
            // Ticks + len — PER-COLUMN, to the ABSOLUTE target (start_row+count).
            // This is robust to BOTH write paths: for data-only overrides
            // (leaf/tuple/derive) it fills count new slots; for the default (manual
            // impl → write_into_batch already set ticks/len) it is a no-op.
            let target_len = start_row + count;
            let required_cols: SmallVec<[usize; 2]> =
                self.bundles.infos[slot].required.iter().map(|(c, _)| *c).collect();
            let arch = &mut self.archetypes[arch_idx];
            for &col_idx in col_indices.iter().chain(required_cols.iter()) {
                let col = &mut arch.columns[col_idx];
                col.change_ticks
                    .resize_with(target_len, || TickCell::new(tick));
                col.added_ticks
                    .resize_with(target_len, || TickCell::new(tick));
                col.len = target_len;
                // Direct tick writes bypass `Column::push` — the PE-C2
                // aggregates must still see the spawn tick.
                col.max_change_tick.raise(tick);
                col.max_added_tick.raise(tick);
            }
        }

        self.entities
            .set_locations_batch(&entities, archetype_id, start_row as u32);

        if self.registry.any_flags() {
            let flagged: SmallVec<[ComponentId; 8]> = ids
                .iter()
                .copied()
                .filter(|&cid| self.registry.flags(cid) & crate::component::ADDED_NOTIFY_MASK != 0)
                .collect();
            if !flagged.is_empty() {
                for &entity in &entities {
                    self.queue_insert_hooks(entity, &flagged, &[]);
                }
                self.flush_hooks();
            }
        }
        entities
    }

    /// Spawn `count` entities with bundles of one type, the `i`-th built by `make_bundle(i)`,
    /// and return their ids in order.
    ///
    /// The composition, archetype and columns are resolved once for the whole batch, so this
    /// is the cheap way to spawn many entities of one kind. `make_bundle` is called exactly once
    /// per entity, in order.
    pub fn spawn_many<B, F>(&mut self, count: usize, make_bundle: F) -> Vec<Entity>
    where
        B: Bundle,
        F: FnMut(usize) -> B,
    {
        self.spawn_many_inner(count, make_bundle)
    }

    /// [`spawn_many`](Self::spawn_many) for a caller that does not need the ids.
    pub fn spawn_many_silent<B, F>(&mut self, count: usize, make_bundle: F)
    where
        B: Bundle,
        F: FnMut(usize) -> B,
    {
        self.spawn_many_inner(count, make_bundle);
    }

    /// Bulk-spawn a batch of entities with PER-ELEMENT bundles of a single type
    /// `B` into ONE archetype with a single resolve
    /// (`component_ids`/archetype/columns — once per batch, NOT per spawn). The
    /// `Commands::apply` path for consecutive same-type spawn commands (see
    /// `spawn_apply_batch`): removes the per-spawn `spawn_at` tax (10k archetype
    /// lookups for 10k spawns). `entities` — either all reserved (the system path;
    /// their records were materialized by a preceding `flush_reserved`), or all
    /// `PLACEHOLDER` (standalone `Commands` — then the ids are allocated here with
    /// a single `allocate_batch`).
    ///
    /// The bundles come from `next(i)`, called exactly once per item, in order, each just before
    /// its row is written: the caller moves every bundle straight from its own storage (the
    /// command arena) into the columns. A panic part-way leaves the rest uncalled - the caller
    /// owns them and drops them.
    pub(crate) fn spawn_bundles_bulk<B: Bundle>(
        &mut self,
        entities: Vec<Entity>,
        count: usize,
        mut next: impl FnMut(usize) -> B,
    ) {
        if count == 0 {
            return;
        }
        debug_assert_eq!(entities.len(), count);

        // PLACEHOLDER (standalone) ⇒ allocate fresh ids; otherwise take the
        // reserved ones.
        let placeholder = entities[0] == Entity::PLACEHOLDER;
        debug_assert!(
            entities
                .iter()
                .all(|&e| (e == Entity::PLACEHOLDER) == placeholder),
            "a batch of spawn commands from one Commands is homogeneous in reserver presence"
        );
        let entities: Vec<Entity> = if placeholder {
            self.entities.allocate_batch(count)
        } else {
            for &e in &entities {
                self.entities.ensure_record(e.index());
            }
            entities
        };

        // Archetype/ids/columns come from the shared [`BundleCache`] — derived once per bundle
        // TYPE, not per batch and certainly not per spawn. `cols` is in DECLARATION order
        // (= `write_data_into_batch` traversal order), `sorted_ids` is the archetype key.
        let slot = self.bundle_slot::<B>();
        let ids = self.bundles.infos[slot].sorted_ids.clone();
        if ids.is_empty() {
            // Empty bundle (`spawn(())`) — into the EMPTY archetype.
            for (i, &entity) in entities.iter().enumerate() {
                let _bundle = next(i);
                let row = unsafe { self.archetypes[0].allocate_row(entity) } as u32;
                self.entities.set_location(
                    entity,
                    EntityLocation {
                        archetype_id: ArchetypeId::EMPTY,
                        row,
                    },
                );
            }
            return;
        }
        let archetype_id = self.bundles.infos[slot].archetype;
        let arch_idx = archetype_id.0 as usize;
        let start_row = self.archetypes[arch_idx].entities.len();
        let tick = self.current_tick;
        self.archetypes[arch_idx].entities.reserve(count);
        for col in &mut self.archetypes[arch_idx].columns {
            col.reserve(count);
        }
        let col_indices: SmallVec<[usize; 8]> =
            self.bundles.infos[slot].cols.iter().copied().collect();

        // Bundles are DIFFERENT per item ⇒ write the DATA of each via
        // write_data_into_batch (with precomputed col_indices in traversal order —
        // without repeated get_or_register / archetype lookup); ticks/len —
        // per-column to the absolute target (robust to data-only override and the
        // default).
        {
            // A6: a custom `Bundle::write_data_into_batch` that panics mid-loop
            // must not leave ghost entity rows over uninitialized column memory.
            let mut guard = BulkSpawnRollback {
                world: &mut *self,
                arch_idx,
                start_row,
                armed: true,
            };
            {
                let world = &mut *guard.world;
                for (i, &entity) in entities.iter().enumerate() {
                    let bundle = next(i);
                    let row = start_row + i;
                    world.archetypes[arch_idx].entities.push(entity);
                    // SAFETY: the columns of `col_indices` were reserved for `count` rows from
                    // `start_row` above; ticks and lengths are set for the whole batch below.
                    unsafe { bundle.write_data_into_batch(world, archetype_id, row, tick, &col_indices) };
                    world.write_required_defaults(slot, archetype_id, row, tick, false);
                }
            }
            guard.armed = false;
            drop(guard);
        }
        let target_len = start_row + count;
        let required_cols: SmallVec<[usize; 2]> = self.bundles.infos[slot].required.iter().map(|(c, _)| *c).collect();
        for &col_idx in col_indices.iter().chain(required_cols.iter()) {
            let col = &mut self.archetypes[arch_idx].columns[col_idx];
            col.change_ticks
                .resize_with(target_len, || TickCell::new(tick));
            col.added_ticks
                .resize_with(target_len, || TickCell::new(tick));
            col.len = target_len;
            // Direct tick writes bypass `Column::push` — the PE-C2 aggregates
            // must still see the spawn tick.
            col.max_change_tick.raise(tick);
            col.max_added_tick.raise(tick);
        }
        self.entities
            .set_locations_batch(&entities, archetype_id, start_row as u32);

        if self.registry.any_flags() {
            let flagged: SmallVec<[ComponentId; 8]> = ids
                .iter()
                .copied()
                .filter(|&cid| self.registry.flags(cid) & crate::component::ADDED_NOTIFY_MASK != 0)
                .collect();
            if !flagged.is_empty() {
                for &entity in &entities {
                    self.queue_insert_hooks(entity, &flagged, &[]);
                }
                self.flush_hooks();
            }
        }
    }

    /// Create entities from an iterator of bundles (like Bevy's `spawn_batch`).
    ///
    /// Lets you spawn entities with different component sets in one batch:
    ///
    /// ```rust
    /// # use apex_core::prelude::*;
    /// # let mut world = World::new();
    /// # #[derive(Component)] struct Health(f32);
    /// # #[derive(Component)] struct Armor(f32);
    /// world.spawn_batch([
    ///     (Health(100.0), Armor(10.0)),
    ///     (Health(50.0),  Armor(5.0)),
    /// ]);
    /// ```
    ///
    /// Internally collects the iterator into a `Vec` and calls `spawn` for each
    /// element. For many bundles of one type, [`spawn_many`](Self::spawn_many) is cheaper:
    /// it resolves the composition once for the whole batch.
    pub fn spawn_batch<I>(&mut self, iter: I) -> Vec<Entity>
    where
        I: IntoIterator,
        I::Item: Bundle,
    {
        let items: Vec<I::Item> = iter.into_iter().collect();
        let mut entities = Vec::with_capacity(items.len());
        for bundle in items {
            entities.push(self.spawn(bundle));
        }
        entities
    }

    // ── Component ops ──────────────────────────────────────────

    /// Insert `component` into `entity`.
    ///
    /// If the entity has a `T`, the old value is dropped and replaced, which is a change, not
    /// an addition. Otherwise the entity moves to the archetype with `T`, together with the
    /// components `T` requires that it lacks. Hooks of `T` run as for any insert. Inserting
    /// into a dead entity drops `component` and reports a warning through the world's error
    /// handler.
    pub fn insert<T: Component>(&mut self, entity: Entity, component: T) {
        let component_id = self.registry.get_or_register::<T>();
        if self.registry.any_flags()
            && self.registry.flags(component_id) & crate::component::FLAG_ON_REPLACE != 0
            && self.holds(entity, component_id)
        {
            // The old value is about to go: its `on_replace` sees it. What follows reads the
            // world afresh - the hook may have removed the component or despawned the entity.
            self.run_before_hooks(entity, &[component_id], false);
        }
        let location = match self.entities.get_location(entity) {
            Some(loc) => loc,
            None => {
                // §0.2a: inserting into a dead entity is a no-op — `component` is
                // dropped here (no leak), but the write is silently lost. Surface
                // it so the caller learns the entity was already despawned.
                crate::anomaly!(
                    self, crate::Severity::Warn, "World::insert",
                    Some(entity), Some(std::any::type_name::<T>()),
                    "component dropped, not inserted (entity already despawned)"
                );
                return;
            }
        };
        let current_idx = location.archetype_id.0 as usize;

        if self.archetypes[current_idx].has_component(component_id) {
            let tick = self.current_tick;
            unsafe {
                if let Some(col_idx) = self.archetypes[current_idx].column_index(component_id) {
                    let col = &mut self.archetypes[current_idx].columns[col_idx];
                    // replace_at drops the OLD value (W2-1: write_at silently lost
                    // it — a leak for Drop types: String, Vec, Arc…).
                    col.replace_at(
                        location.row as usize,
                        &component as *const T as *const u8,
                        tick,
                    );
                }
            }
            std::mem::forget(component);
            if self.registry.any_flags() && self.queue_insert_hooks(entity, &[], &[component_id]) {
                self.flush_hooks();
            }
            return;
        }

        let (new_arch_id, required) = self.insert_target(location.archetype_id, component_id);
        let new_row = self.move_entity(entity, location, new_arch_id);
        let tick = self.current_tick;
        unsafe {
            self.archetypes[new_arch_id.0 as usize].write_component(
                new_row as usize,
                component_id,
                &component as *const T as *const u8,
                tick,
            );
        }
        std::mem::forget(component);
        self.write_inserted_requirements(new_arch_id, new_row as usize, &required, tick);
        self.entities.set_location(
            entity,
            EntityLocation {
                archetype_id: new_arch_id,
                row: new_row,
            },
        );
        // The folded requirements appeared too: their own `on_add` and requirements run as if inserted one by one.
        if self.registry.any_flags() {
            let fresh: SmallVec<[ComponentId; 4]> =
                std::iter::once(component_id).chain(required.iter().map(|(id, _)| *id)).collect();
            if self.queue_insert_hooks(entity, &fresh, &[]) {
                self.flush_hooks();
            }
        }
    }

    /// Insert a component from raw data.
    ///
    /// `data` — the byte representation of an owned `T` (the source is
    /// `forget`-ten by the caller). The length MUST match the component size.
    pub(crate) fn insert_raw(
        &mut self,
        entity: Entity,
        component_id: ComponentId,
        data: Vec<u8>,
        tick: Tick,
    ) {
        // The raw bytes must match the component's storage layout exactly — a
        // short buffer would make the column copy read past the Vec (OOB) (B8).
        let info_size = self
            .registry
            .get_info(component_id)
            .map(|i| i.size)
            .unwrap_or_else(|| panic!("insert_raw: component {component_id:?} is not registered"));
        assert!(
            data.len() == info_size,
            "insert_raw: data length {} != component size {info_size} for {component_id:?}",
            data.len(),
        );
        if self.registry.any_flags()
            && self.registry.flags(component_id) & crate::component::FLAG_ON_REPLACE != 0
            && self.holds(entity, component_id)
        {
            // As in `insert`: the old value's `on_replace` first, then a fresh read.
            self.run_before_hooks(entity, &[component_id], false);
        }
        let location = match self.entities.get_location(entity) {
            Some(loc) => loc,
            None => {
                // Entity is dead: `data` is a moved-out `T`, so dropping the raw
                // `Vec<u8>` would free the buffer without running `T::drop`,
                // leaking owned fields (String/Arc/Vec). Run drop_fn so ownership
                // is honored exactly once (A9); the column never received a copy.
                // §0.2a: the insert is silently lost — surface the dead-entity hit.
                crate::anomaly!(
                    self, crate::Severity::Warn, "World::insert_raw",
                    Some(entity), None,
                    "data for {component_id:?} dropped, not inserted (entity already despawned)"
                );
                if !data.is_empty() {
                    if let Some(info) = self.registry.get_info(component_id) {
                        // `data` is a `Vec<u8>` (alignment 1), but `drop_fn` runs
                        // `drop_in_place::<T>`, which requires a `T`-aligned
                        // pointer — dropping straight off the `Vec` is unaligned
                        // UB for any `T` with `align > 1`. Move the bytes into a
                        // correctly-aligned scratch allocation and drop there.
                        let layout =
                            std::alloc::Layout::from_size_align(info.size, info.align).unwrap();
                        unsafe {
                            let aligned = std::alloc::alloc(layout);
                            assert!(!aligned.is_null(), "insert_raw: allocation failed");
                            std::ptr::copy_nonoverlapping(data.as_ptr(), aligned, info.size);
                            // Ownership now lives in `aligned`; drop it exactly
                            // once. The original `data` buffer is freed as raw
                            // bytes when it drops at end of scope (no `T::drop`).
                            (info.drop_fn)(aligned);
                            std::alloc::dealloc(aligned, layout);
                        }
                    }
                }
                return;
            }
        };
        let current_idx = location.archetype_id.0 as usize;

        if self.archetypes[current_idx].has_component(component_id) {
            if !data.is_empty() {
                unsafe {
                    if let Some(col_idx) = self.archetypes[current_idx].column_index(component_id) {
                        let col = &mut self.archetypes[current_idx].columns[col_idx];
                        // replace_at: drop of the old value (see W2-1).
                        col.replace_at(location.row as usize, data.as_ptr(), tick);
                    }
                }
            }
            if self.registry.any_flags() && self.queue_insert_hooks(entity, &[], &[component_id]) {
                self.flush_hooks();
            }
            return;
        }

        let (new_arch_id, required) = self.insert_target(location.archetype_id, component_id);
        let new_row = self.move_entity(entity, location, new_arch_id);
        unsafe {
            self.archetypes[new_arch_id.0 as usize].write_component(
                new_row as usize,
                component_id,
                data.as_ptr(),
                tick,
            );
        }
        self.write_inserted_requirements(new_arch_id, new_row as usize, &required, tick);
        self.entities.set_location(
            entity,
            EntityLocation {
                archetype_id: new_arch_id,
                row: new_row,
            },
        );
        // The folded requirements appeared too: their own `on_add` and requirements run as if inserted one by one.
        if self.registry.any_flags() {
            let fresh: SmallVec<[ComponentId; 4]> =
                std::iter::once(component_id).chain(required.iter().map(|(id, _)| *id)).collect();
            if self.queue_insert_hooks(entity, &fresh, &[]) {
                self.flush_hooks();
            }
        }
    }

    /// Batch insertion of components for one entity (W2-1): ONE archetype move
    /// for the whole batch instead of a move per component. Used by
    /// `Commands::apply` for bursts of `insert` on a single entity.
    ///
    /// `parts` — (ComponentId, pointer to value, tick). Values are TRANSFERRED BY
    /// OWNERSHIP (byte copy into the column; the caller must `forget` the source /
    /// not drop the bytes). Already-existing components are overwritten with a
    /// drop of the old value; duplicates in the batch are applied in order (the
    /// last one survives, intermediate ones are dropped).
    ///
    /// Returns `false` (nothing written) if the entity is dead — the caller must
    /// free the payloads itself.
    pub(crate) fn insert_parts(
        &mut self,
        entity: Entity,
        parts: &[(ComponentId, *const u8, Tick)],
    ) -> bool {
        if self.registry.any_flags() {
            // The `on_replace` hooks of the values the batch overwrites see the old values; the
            // payloads are the caller's, out of the hooks' reach. What follows reads the world
            // afresh.
            let mut replaced: SmallVec<[ComponentId; 8]> = SmallVec::new();
            for &(cid, _, _) in parts {
                if self.registry.flags(cid) & crate::component::FLAG_ON_REPLACE != 0
                    && self.holds(entity, cid)
                    && !replaced.contains(&cid)
                {
                    replaced.push(cid);
                }
            }
            if !replaced.is_empty() {
                self.run_before_hooks(entity, &replaced, false);
            }
        }
        let location = match self.entities.get_location(entity) {
            Some(loc) => loc,
            None => {
                // §0.2a: batch insert onto a dead entity — the caller owns the
                // payloads and frees them (see `apply_insert_group`), but the
                // write is lost. Surface the dead-entity hit.
                crate::anomaly!(
                    self, crate::Severity::Warn, "World::insert_parts",
                    Some(entity), None,
                    "{} component(s) dropped, not inserted (entity already despawned)",
                    parts.len()
                );
                return false;
            }
        };

        // Final archetype — via a chain of add_edges, WITHOUT moving data. Along
        // the way we collect FRESHLY added components with an on_add subscription
        // (a duplicate in the batch does not reach here a second time — the
        // component is already in the target composition).
        let any_flags = self.registry.any_flags();
        let mut fresh: SmallVec<[ComponentId; 8]> = SmallVec::new();
        // Components the entity held before the batch: the insert writes over their values.
        let mut replaced: SmallVec<[ComponentId; 8]> = SmallVec::new();
        let mut target = location.archetype_id;
        for &(cid, _, _) in parts {
            if !self.archetypes[target.0 as usize].has_component(cid) {
                target = self.find_or_create_archetype_with(target, cid);
                fresh.push(cid);
            } else if any_flags
                && self.archetypes[location.archetype_id.0 as usize].has_component(cid)
                && !replaced.contains(&cid)
            {
                replaced.push(cid);
            }
        }
        // ADR-019: the requirements of what arrived that the entity still lacks, transitively - in the same move.
        let mut required: SmallVec<[(ComponentId, crate::component::RequiredDefaultFn); 2]> = SmallVec::new();
        let mut k = 0;
        while k < fresh.len() {
            let cid = fresh[k];
            k += 1;
            if self.registry.flags(cid) & crate::component::FLAG_REQUIRES == 0 {
                continue;
            }
            let reqs: SmallVec<[(ComponentId, crate::component::RequiredDefaultFn); 4]> = self
                .registry
                .required_defaults(cid)
                .map(|s| s.iter().copied().collect())
                .unwrap_or_default();
            for (rid, write) in reqs {
                if !self.archetypes[target.0 as usize].has_component(rid) {
                    target = self.find_or_create_archetype_with(target, rid);
                    required.push((rid, write));
                    fresh.push(rid);
                }
            }
        }

        let row = if target != location.archetype_id {
            let new_row = self.move_entity(entity, location, target);
            self.entities.set_location(
                entity,
                EntityLocation {
                    archetype_id: target,
                    row: new_row,
                },
            );
            new_row as usize
        } else {
            location.row as usize
        };

        let arch = &mut self.archetypes[target.0 as usize];
        for &(cid, ptr, tick) in parts {
            // New column (len == row) — push; existing — replace with a drop of
            // the old value.
            unsafe { arch.write_or_replace_component(row, cid, ptr, tick) };
        }
        if !required.is_empty() {
            let tick = parts.first().map_or(self.current_tick, |p| p.2);
            self.write_inserted_requirements(target, row, &required, tick);
        }
        if any_flags {
            self.queue_insert_hooks(entity, &fresh, &replaced);
        }
        self.flush_hooks();
        true
    }

    /// Remove a component by raw ComponentId.
    pub(crate) fn remove_raw(&mut self, entity: Entity, component_id: ComponentId) {
        if self.entities.get_location(entity).is_none() {
            // §0.2a: remove targeting a dead entity is a no-op — surface it.
            crate::anomaly!(
                self, crate::Severity::Warn, "World::remove_raw",
                Some(entity), None,
                "no-op: {component_id:?} not removed (entity already despawned)"
            );
            return;
        }
        self.remove_by_id(entity, component_id);
    }

    /// Remove `component_id` from the live `entity`: its `on_replace`/`on_remove` hooks first,
    /// while the value is still in place, then the move. `true` - the entity held the component
    /// when called (the hooks may have taken it away themselves).
    fn remove_by_id(&mut self, entity: Entity, component_id: ComponentId) -> bool {
        if !self.holds(entity, component_id) {
            return false;
        }
        if self.registry.any_flags() && self.registry.flags(component_id) & crate::component::REMOVE_HOOK_MASK != 0 {
            self.run_before_hooks(entity, &[component_id], true);
        }
        // Read afresh: the hooks may have removed the component or despawned the entity.
        let Some(location) = self.entities.get_location(entity) else {
            return true;
        };
        if !self.archetypes[location.archetype_id.0 as usize].has_component(component_id) {
            return true;
        }
        let new_arch_id =
            self.find_or_create_archetype_without(location.archetype_id, component_id);
        let new_row = self.move_entity(entity, location, new_arch_id);
        self.entities.set_location(
            entity,
            EntityLocation {
                archetype_id: new_arch_id,
                row: new_row,
            },
        );
        if self.registry.any_flags() {
            self.notify_removed(entity, component_id);
            self.flush_hooks();
        }
        true
    }

    /// Remove component `T` from `entity`, dropping its value; `true` if it was removed.
    ///
    /// `false` if the entity lacks `T`, or is dead (then a warning is reported through the
    /// world's error handler). The `on_replace` and `on_remove` hooks of `T` run before the
    /// value goes.
    pub fn remove<T: Component>(&mut self, entity: Entity) -> bool {
        let component_id = match self.registry.get_id::<T>() {
            Some(id) => id,
            None => return false,
        };
        if self.entities.get_location(entity).is_none() {
            // §0.2a: remove targeting a dead entity is a no-op. `false` is
            // returned (as for "component absent"), but most callers ignore
            // it — surface the dead-entity case explicitly.
            crate::anomaly!(
                self, crate::Severity::Warn, "World::remove",
                Some(entity), Some(std::any::type_name::<T>()),
                "no-op: component not removed (entity already despawned)"
            );
            return false;
        }
        self.remove_by_id(entity, component_id)
    }

    /// Remove an entity and ALL of its relations (as subject and as target).
    ///
    /// For relation kinds with `cascade_delete_on_target_despawn()` (e.g.
    /// `ChildOf`) subjects are despawned in cascade — iteratively, without
    /// recursion. For other kinds the pairs are cleaned out of the indices: no
    /// relation outlives its target (the generation-honesty of TargetIndex).
    pub fn despawn(&mut self, entity: Entity) -> bool {
        if !self.entities.is_alive(entity) {
            return false;
        }
        // Direct road - the common case: no relation touches the entity (neither as target nor as
        // subject) and no component listens for its removal. The cascade below would then do
        // nothing but pay for its stack and index probes; this is the same row removal without them.
        if !self.registry.any_flags()
            && !self.target_index.has_target(entity.index)
            && self.subject_index.has_none(entity.index)
        {
            if let Some(location) = self.entities.get_location(entity) {
                let arch = &mut self.archetypes[location.archetype_id.0 as usize];
                // SAFETY: `location` is the live entity's row in that archetype.
                if let Some(displaced) = unsafe { arch.remove_row(location.row as usize) } {
                    self.entities.set_location(displaced, location);
                }
            }
            self.entities.free(entity);
            self.flush_hooks();
            return true;
        }
        let mut stack: SmallVec<[Entity; 8]> = SmallVec::new();
        stack.push(entity);

        while let Some(cur) = stack.pop() {
            if !self.entities.is_alive(cur) {
                continue; // already removed by cascade via another path
            }
            if self.registry.any_flags() {
                // `on_replace`/`on_remove` see the entity whole - alive, with its components and
                // relations - before anything of it goes. Everything below reads afresh.
                self.run_despawn_hooks(cur);
                if !self.entities.is_alive(cur) {
                    continue; // a hook despawned it
                }
            }

            // ── Relations where cur is the target ──────────────
            if self.target_index.has_target(cur.index) {
                for kind_idx in 0..self.relations.kind_count() as u32 {
                    let Some(subjects) = self.target_index.take_subjects(kind_idx, cur.index)
                    else {
                        continue;
                    };
                    let pair = crate::relations::RelationPair {
                        kind_idx,
                        target: cur,
                    };
                    for &s in &subjects {
                        self.subject_index.remove(s.index, pair);
                    }
                    if self.relations.has_remove_hook(kind_idx) {
                        for &s in &subjects {
                            self.hook_queue.push(HookEvent::RelationRemoved {
                                kind_idx,
                                subject: s,
                                target: cur,
                            });
                        }
                    }
                    if self.relations.is_cascade(kind_idx) {
                        stack.extend(subjects);
                    }
                }
            }

            // ── Relations where cur is the subject ─────────────
            for pair in self.subject_index.take_all(cur.index) {
                self.target_index
                    .remove(pair.kind_idx, pair.target.index, cur);
                if self.relations.has_remove_hook(pair.kind_idx) {
                    self.hook_queue.push(HookEvent::RelationRemoved {
                        kind_idx: pair.kind_idx,
                        subject: cur,
                        target: pair.target,
                    });
                }
            }

            // ── Storage row ────────────────────────────────────
            let location = match self.entities.get_location(cur) {
                Some(loc) => loc,
                None => {
                    self.entities.free(cur);
                    continue;
                }
            };
            let arch_idx = location.archetype_id.0 as usize;

            // `Removed<T>` events for the loss of ALL of the entity's components (their
            // `on_remove` hooks ran at the top of this iteration).
            if self.registry.any_flags() {
                let ids: SmallVec<[ComponentId; 8]> = self.archetypes[arch_idx]
                    .component_ids
                    .iter()
                    .copied()
                    .filter(|&cid| self.registry.flags(cid) != 0)
                    .collect();
                for cid in ids {
                    self.notify_removed(cur, cid);
                }
            }

            unsafe {
                if let Some(displaced) =
                    self.archetypes[arch_idx].remove_row(location.row as usize)
                {
                    self.entities.set_location(
                        displaced,
                        EntityLocation {
                            archetype_id: location.archetype_id,
                            row: location.row,
                        },
                    );
                }
            }
            self.entities.free(cur);
        }
        self.flush_hooks();
        true
    }

    // ── Read / Write ───────────────────────────────────────────

    /// The entity's component `T`; `None` if the entity is dead or has no `T`.
    #[inline]
    pub fn get<T: Component>(&self, entity: Entity) -> Option<&T> {
        let component_id = self.registry.get_id::<T>()?;
        let location = self.entities.get_location(entity)?;
        unsafe {
            self.archetypes[location.archetype_id.0 as usize]
                .get_component::<T>(location.row as usize, component_id)
        }
    }

    /// The change tick of one component on one entity (`None` when the
    /// entity is dead or lacks the component). Manual change detection for
    /// dynamic consumers (reflective bindings, tooling) — compare with
    /// [`Tick::is_newer_than`](crate::component::Tick::is_newer_than); inside
    /// a query prefer the `Changed<T>` filter.
    pub fn component_tick(&self, entity: Entity, component_id: ComponentId) -> Option<Tick> {
        let location = self.entities.get_location(entity)?;
        self.archetypes[location.archetype_id.0 as usize]
            .change_tick_of(location.row as usize, component_id)
    }

    /// Typed [`component_tick`](Self::component_tick).
    pub fn component_tick_of<T: Component>(&self, entity: Entity) -> Option<Tick> {
        let component_id = self.registry.get_id::<T>()?;
        self.component_tick(entity, component_id)
    }

    // ── Dynamic serde-tree component access (RT-2) ─────────────
    //
    // The reflective path shared by the editor inspector, scripting
    // (`get_component`/`set_component`) and reflective UI bindings: a
    // JSON-registered component round-trips through `ComponentSerdeFns`
    // as a `serde_json::Value` tree.

    /// Read one component of one entity as a JSON tree. `Ok(None)` — the
    /// entity is dead or lacks the component (probing is not an error);
    /// `Err` — unknown/ambiguous name, no serde registration, or a non-JSON
    /// serde format.
    pub fn component_json(
        &self,
        entity: Entity,
        name: &str,
    ) -> Result<Option<serde_json::Value>, String> {
        self.component_json_with(entity, name, &mut crate::component::NoContext)
    }

    /// The same read, through a caller's [`SerdeContext`](crate::SerdeContext).
    ///
    /// **A component may need one to be readable at all.** A type whose document form is a
    /// reference — an asset PATH where the live component holds a handle — can only name that
    /// reference through a context that knows the project; handed [`NoContext`](crate::NoContext) it has nothing to
    /// write and must say so. Before this pair existed, the context-free door was the ONLY door,
    /// so every such component was read through a context that could not name its references, and
    /// what came back looked like a component whose reference was EMPTY.
    ///
    /// That is not a hypothetical: an editor user lost a texture off a fog volume that way
    /// — the value was read blind, the emptied slot was merged with an edit,
    /// and the merged tree was written back over the real one.
    ///
    /// The context-free [`component_json`](Self::component_json) stays, and stays correct, for
    /// every type that references nothing.
    pub fn component_json_with(
        &self,
        entity: Entity,
        name: &str,
        ctx: &mut dyn crate::component::SerdeContext,
    ) -> Result<Option<serde_json::Value>, String> {
        let info = self.registry.find_by_name(name)?;
        let component_id = info.id;
        let serde_fns = json_fns(info)?;
        let Some(location) = self.entities.get_location(entity) else {
            return Ok(None);
        };
        let arch = &self.archetypes[location.archetype_id.0 as usize];
        let Some(col_idx) = arch.column_index(component_id) else {
            return Ok(None);
        };
        // SAFETY: the row is alive (location just resolved), the column is the
        // registered component's; serialize_fn reads it as the registered `T`.
        let bytes = unsafe {
            let ptr = arch.columns_raw()[col_idx].get_raw_ptr(location.row as usize);
            (serde_fns.serialize_fn)(ptr, ctx)
        }
        .map_err(|e| format!("serialize of '{}' failed: {e:?}", info.name))?;
        let value = serde_json::from_slice(&bytes)
            .map_err(|e| format!("the JSON fns of '{}' wrote what is not JSON: {e}", info.name))?;
        Ok(Some(value))
    }

    /// REPLACE one component of one entity from a WHOLE JSON value tree
    /// (deserialize + [`insert_dyn`](Self::insert_dyn); adds the component if
    /// absent). The change tick is stamped — the write is visible to
    /// `Changed<T>`. For a partial edit use
    /// [`apply_component_json`](Self::apply_component_json).
    pub fn set_component_json(
        &mut self,
        entity: Entity,
        name: &str,
        value: &serde_json::Value,
    ) -> Result<(), String> {
        self.set_component_json_with(entity, name, value, &mut crate::component::NoContext)
    }

    /// The same write, through a caller's [`SerdeContext`](crate::SerdeContext) — see
    /// [`component_json_with`](Self::component_json_with) for why a component may need one.
    ///
    /// This is the half that can DESTROY authored work rather than merely misreport it: a
    /// reference the document carries, resolved through a context that cannot resolve anything,
    /// becomes an empty slot in the live component, and the next save writes the emptiness back.
    pub fn set_component_json_with(
        &mut self,
        entity: Entity,
        name: &str,
        value: &serde_json::Value,
        ctx: &mut dyn crate::component::SerdeContext,
    ) -> Result<(), String> {
        let info = self.registry.find_by_name(name)?;
        let component_id = info.id;
        let serde_fns = json_fns(info)?;
        if !self.is_alive(entity) {
            return Err(format!("entity {entity:?} is not alive"));
        }
        let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
        let raw = (serde_fns.deserialize_fn)(&bytes, ctx)
            .map_err(|e| format!("deserialize into '{}' failed: {e:?}", info.name))?;
        let tick = self.current_tick;
        self.insert_dyn(entity, component_id, raw, tick);
        Ok(())
    }

    /// PARTIAL component edit: current tree ⊕ `partial` (deep-merge,
    /// [`json_merge`](crate::json_merge) — the `edit_setComponent` semantics)
    /// → whole write via [`set_component_json`](Self::set_component_json).
    /// On an absent component the partial must be a complete value.
    pub fn apply_component_json(
        &mut self,
        entity: Entity,
        name: &str,
        partial: &serde_json::Value,
    ) -> Result<(), String> {
        let mut none = crate::component::NoContext;
        self.apply_component_json_with(entity, name, partial, &mut none)
    }

    /// The same partial edit, through a caller's [`SerdeContext`](crate::SerdeContext).
    ///
    /// **The most dangerous of the three doors**, because it is the only one that READS and WRITES
    /// in one gesture: the base tree is read, the partial is merged into it, and the result is
    /// written back WHOLE. Read blind, every reference the component held comes back empty, the
    /// merge leaves it empty (a partial says nothing about fields it does not name), and the write
    /// stores that emptiness — so a caller who edited one number silently cleared an asset it never
    /// touched. The context flows through both halves here for exactly that reason.
    pub fn apply_component_json_with(
        &mut self,
        entity: Entity,
        name: &str,
        partial: &serde_json::Value,
        ctx: &mut dyn crate::component::SerdeContext,
    ) -> Result<(), String> {
        let merged = match self.component_json_with(entity, name, ctx)? {
            Some(mut base) => {
                crate::component::json_merge(&mut base, partial);
                base
            }
            None => partial.clone(),
        };
        self.set_component_json_with(entity, name, &merged, ctx).map_err(|e| {
            format!("{e} (a partial write on an absent component must carry ALL fields)")
        })
    }

    #[inline]
    /// Mutable access with LAZY change-detection: the returned [`Mut<T>`](crate::query::Mut)
    /// stamps the world's current tick only when the caller actually mutates it (via
    /// `DerefMut` / `set_changed`), not on mere access, so `Changed<T>` fires as it does
    /// for a write through `Query<&mut T>`, and a read-only access marks nothing. `Mut<T>` derefs to
    /// `&mut T`, so most call sites are unchanged; use `bypass_change_detection`
    /// to opt out or `&mut *m` where a `&mut T` is required explicitly.
    pub fn get_mut<T: Component>(&mut self, entity: Entity) -> Option<crate::query::Mut<'_, T>> {
        let component_id = self.registry.get_id::<T>()?;
        self.get_mut_by_id(entity, component_id)
    }

    // ── Random-access fast path (CR-M3) ────────────────────────
    //
    // Hot loops (animation: ~22k get_mut/frame) take the ComponentId ONCE per
    // pass via `component_id::<T>()` and then go through `get_by_id`/
    // `get_mut_by_id` — without a TypeId hash on every call.

    /// The ComponentId of type `T`, if it is registered.
    #[inline]
    pub fn component_id<T: Component>(&self) -> Option<ComponentId> {
        self.registry.get_id::<T>()
    }

    /// `get` by a pre-taken ComponentId (see [`component_id`](Self::component_id)).
    ///
    /// `component_id` must correspond to `T` (debug_assert).
    #[inline]
    pub fn get_by_id<T: Component>(&self, entity: Entity, component_id: ComponentId) -> Option<&T> {
        debug_assert_eq!(
            self.registry.get_id::<T>(),
            Some(component_id),
            "get_by_id: ComponentId does not correspond to T"
        );
        let location = self.entities.get_location(entity)?;
        unsafe {
            self.archetypes[location.archetype_id.0 as usize]
                .get_component::<T>(location.row as usize, component_id)
        }
    }

    /// `get_mut` by a pre-taken ComponentId — with LAZY change-detection through
    /// [`Mut<T>`](crate::query::Mut) (see [`get_mut`](Self::get_mut)).
    #[inline]
    pub fn get_mut_by_id<T: Component>(
        &mut self,
        entity: Entity,
        component_id: ComponentId,
    ) -> Option<crate::query::Mut<'_, T>> {
        debug_assert_eq!(
            self.registry.get_id::<T>(),
            Some(component_id),
            "get_mut_by_id: ComponentId does not correspond to T"
        );
        let location = self.entities.get_location(entity)?;
        let this_run = self.current_tick;
        let row = location.row as usize;

        let arch = &mut self.archetypes[location.archetype_id.0 as usize];
        let col_idx = arch.column_index(component_id)?;
        let col = &mut arch.columns[col_idx];
        // A13: hand out a `Mut<T>` that stamps the change-tick lazily on
        // mutation, instead of eagerly here. `change_ticks` is `Vec<TickCell>`
        // (interior-mutable), so the base cast to `*mut Tick` carries cell
        // provenance (A2); the tick pointer and the `&mut T` value point into
        // disjoint buffers (ticks vs data), so they do not alias.
        debug_assert!(row < col.change_ticks.len());
        let change_tick = unsafe { (col.change_ticks.as_ptr() as *mut Tick).add(row) };
        let max_change_tick = &col.max_change_tick as *const crate::archetype::TickAggregate;
        let block_tick = col.block_ptr_for_row(row);
        let value = unsafe { col.get_mut::<T>(row) };
        Some(crate::query::Mut {
            value,
            change_tick,
            max_change_tick,
            block_tick,
            // One-shot access: this `Mut` outlives no iteration state, so the
            // aggregate is raised on the stamp itself (BENCH-REGRESS-0824).
            defer_agg: false,
            this_run,
        })
    }

    /// Whether `entity` is alive: spawned and not despawned since (its generation is current).
    #[inline]
    pub fn is_alive(&self, entity: Entity) -> bool {
        self.entities.is_alive(entity)
    }

    /// The entity's storage location (archetype + row), if it is alive.
    ///
    /// Random access for whole-entity readers: the serializer's subtree snapshot walks a GIVEN
    /// entity list through this instead of scanning every archetype — an editor deleting N models
    /// used to pay a full-world scan per despawn capture, O(N × world) for one gesture
    /// (engine PERF_ECONOMY PE.2).
    #[inline]
    pub fn entity_location(&self, entity: Entity) -> Option<crate::entity::EntityLocation> {
        self.entities.get_location(entity)
    }

    /// Check whether the entity has component `T`.
    ///
    /// O(1) after the first call for the given archetype (column_index is cached).
    #[inline]
    pub fn has_component<T: Component>(&self, entity: Entity) -> bool {
        let Some(cid) = self.registry.get_id::<T>() else {
            return false;
        };
        let Some(loc) = self.entities.get_location(entity) else {
            return false;
        };
        self.archetypes[loc.archetype_id.0 as usize].has_component(cid)
    }

    // ── Query API ──────────────────────────────────────────────

    /// Cached typed read-only query (like Bevy's `world.query::<Q>()`; a mirror
    /// of `ctx.query` in systems). The archetype list is taken from the
    /// incremental global cache. Write shapes — via
    /// [`query_mut`](Self::query_mut) (exclusive borrow).
    ///
    /// `Changed<T>`/`Added<T>` compare against the world's window,
    /// [`last_run_tick`](Self::last_run_tick): in an exclusive system, what changed since that
    /// system last ran. An explicit base - [`query_changed`](Self::query_changed).
    pub fn query<Q: WorldQuery + crate::query::ReadOnlyWorldQuery>(
        &self,
    ) -> crate::query::Query<'_, '_, Q> {
        crate::query::Query::from_world_cached(self, self.last_run_tick)
    }

    /// The same with an explicit change-detection base (`Changed<T>`/`Added<T>`
    /// in Q).
    pub fn query_changed<Q: WorldQuery + crate::query::ReadOnlyWorldQuery>(
        &self,
        last_run: Tick,
    ) -> crate::query::Query<'_, '_, Q> {
        crate::query::Query::from_world_cached(self, last_run)
    }

    /// A query of any shape (including `&mut T`) under an exclusive world
    /// borrow. Change filters compare against the world's window, as in
    /// [`query`](Self::query).
    pub fn query_mut<Q: WorldQuery>(&mut self) -> crate::query::Query<'_, '_, Q> {
        let last_run = self.last_run_tick;
        crate::query::Query::from_world_cached(self, last_run)
    }

    /// [`query_mut`](Self::query_mut) with an explicit change-detection base.
    pub fn query_mut_changed<Q: WorldQuery>(
        &mut self,
        last_run: Tick,
    ) -> crate::query::Query<'_, '_, Q> {
        crate::query::Query::from_world_cached(self, last_run)
    }

    /// Dynamic READ query by runtime `ComponentId`/name (rare case: types not
    /// known statically — scripting/inspector/agent-IPC). For ordinary code — the
    /// typed [`query`](Self::query). Mutation —
    /// [`query_builder_mut`](Self::query_builder_mut).
    pub fn query_builder(&self) -> QueryBuilder<'_> {
        QueryBuilder::new(self)
    }

    /// Dynamic READ/WRITE query (exclusive world borrow ⇒ the yielded `&mut T`
    /// are guaranteed not to alias). See
    /// [`QueryBuilderMut`](crate::query::QueryBuilderMut).
    pub fn query_builder_mut(&mut self) -> crate::query::QueryBuilderMut<'_> {
        crate::query::QueryBuilderMut::new(self)
    }

    /// Dynamic READ/WRITE query from a SHARED `&World`, for a runtime-declared
    /// system (scripting / agent-IPC) whose write access the SCHEDULER validated.
    /// Component writes go through the world's interior-mutable columns, so no
    /// `&mut World` is formed — sound to call while the stage holds only `&World`
    /// (a concurrent NonSend system on the main thread). See
    /// [`QueryBuilderMut::from_declared_cell`](crate::query::QueryBuilderMut::from_declared_cell).
    ///
    /// # Safety
    /// The caller MUST have declared every written component to the scheduler,
    /// which MUST have serialized this system against every conflicting one (the
    /// same disjoint-access contract as a worker's SubWorld). An under-declared
    /// write is a data race.
    #[doc(hidden)]
    pub unsafe fn query_builder_mut_declared(&self) -> crate::query::QueryBuilderMut<'_> {
        crate::query::QueryBuilderMut::from_declared_cell(self)
    }

    // ── Internal methods ───────────────────────────────────────

    /// **Where an entity in `current` lands when it gains `add`** (ADR-019): the archetype with `add` AND every
    /// requirement of it (transitively) `current` lacks - one move instead of one per requirement - and those
    /// requirements, to be written into the moved row by [`write_inserted_requirements`](Self::write_inserted_requirements).
    pub(crate) fn insert_target(
        &mut self,
        current: ArchetypeId,
        add: ComponentId,
    ) -> (ArchetypeId, SmallVec<[(ComponentId, crate::component::RequiredDefaultFn); 2]>) {
        let mut target = self.find_or_create_archetype_with(current, add);
        let mut required: SmallVec<[(ComponentId, crate::component::RequiredDefaultFn); 2]> = SmallVec::new();
        if self.registry.flags(add) & crate::component::FLAG_REQUIRES == 0 {
            return (target, required);
        }
        let mut walk: SmallVec<[ComponentId; 4]> = SmallVec::new();
        walk.push(add);
        let mut k = 0;
        while k < walk.len() {
            let reqs: SmallVec<[(ComponentId, crate::component::RequiredDefaultFn); 4]> = self
                .registry
                .required_defaults(walk[k])
                .map(|s| s.iter().copied().collect())
                .unwrap_or_default();
            k += 1;
            for (rid, write) in reqs {
                if !self.archetypes[target.0 as usize].has_component(rid) {
                    target = self.find_or_create_archetype_with(target, rid);
                    required.push((rid, write));
                    walk.push(rid);
                }
            }
        }
        (target, required)
    }

    /// The defaults of the requirements [`insert_target`](Self::insert_target) folded, written into the moved `row`
    /// with the insert's tick (as the spawn writes them).
    fn write_inserted_requirements(
        &mut self,
        archetype: ArchetypeId,
        row: usize,
        required: &[(ComponentId, crate::component::RequiredDefaultFn)],
        tick: Tick,
    ) {
        for &(rid, write) in required {
            let arch = &mut self.archetypes[archetype.0 as usize];
            let Some(col_idx) = arch.column_index(rid) else { continue };
            let col = &mut arch.columns[col_idx];
            // SAFETY: the requirement's own column in the archetype the row was moved into; the move pushed every
            // column the source had, so this new column's next row is `row`.
            unsafe { write(col, row) };
            col.change_ticks.push(TickCell::new(tick));
            col.added_ticks.push(TickCell::new(tick));
            col.max_change_tick.raise(tick);
            col.max_added_tick.raise(tick);
            col.len += 1;
        }
    }

    pub(crate) fn find_or_create_archetype_with(
        &mut self,
        current: ArchetypeId,
        add: ComponentId,
    ) -> ArchetypeId {
        if let Some(&id) = self.archetypes[current.0 as usize].add_edges.get(&add) {
            return id;
        }
        let mut new_components: Vec<ComponentId> = self.archetypes[current.0 as usize]
            .component_ids
            .iter()
            .copied()
            .collect();
        new_components.push(add);
        new_components.sort_unstable();
        let new_id = self.get_or_create_archetype(&new_components);
        self.archetypes[current.0 as usize]
            .add_edges
            .insert(add, new_id);
        self.archetypes[new_id.0 as usize]
            .remove_edges
            .insert(add, current);
        new_id
    }

    pub(crate) fn find_or_create_archetype_without(
        &mut self,
        current: ArchetypeId,
        remove: ComponentId,
    ) -> ArchetypeId {
        if let Some(&id) = self.archetypes[current.0 as usize]
            .remove_edges
            .get(&remove)
        {
            return id;
        }
        let new_components: Vec<ComponentId> = self.archetypes[current.0 as usize]
            .component_ids
            .iter()
            .copied()
            .filter(|&id| id != remove)
            .collect();
        let new_id = self.get_or_create_archetype(&new_components);
        self.archetypes[current.0 as usize]
            .remove_edges
            .insert(remove, new_id);
        self.archetypes[new_id.0 as usize]
            .add_edges
            .insert(remove, current);
        new_id
    }

    #[inline(never)]
    pub(crate) fn get_or_create_archetype(&mut self, components: &[ComponentId]) -> ArchetypeId {
        // Borrow<[ComponentId]> — zero-copy lookup without creating an ArchetypeKey
        if let Some(&id) = self.archetype_index.get(components) {
            return id;
        }
        // A duplicate component id means the same component was listed twice
        // (e.g. once in a tuple and again inside a nested Bundle, or an insert of
        // a component the entity already has). Building an archetype from it would
        // create a phantom second column that later drops through a null pointer
        // on despawn — reject loudly (§0.2a; Bevy panics the same way). All callers
        // pass a sorted list, so duplicates are adjacent.
        debug_assert!(
            components.windows(2).all(|w| w[0] <= w[1]),
            "get_or_create_archetype requires a sorted component list"
        );
        if let Some(dup) = components.windows(2).find_map(|w| (w[0] == w[1]).then_some(w[0])) {
            let name = self
                .registry
                .get_info(dup)
                .map(|i| i.name)
                .unwrap_or("<unknown>");
            panic!(
                "duplicate component `{name}` in bundle — a component may appear only once per entity"
            );
        }
        let id = ArchetypeId(self.archetypes.len() as u32);
        let infos: Vec<&ComponentInfo> = components
            .iter()
            .filter_map(|&cid| self.registry.get_info(cid))
            .collect();
        let arch = Archetype::new(id, components.iter().copied().collect(), &infos);
        for &cid in &arch.component_ids {
            self.component_arch_index.entry(cid).or_default().push(id);
        }
        self.archetypes.push(arch);
        self.archetype_index
            .insert(ArchetypeKey::from(components), id);
        // We do not invalidate the QueryCache: cache entries pick up new
        // archetypes incrementally (seen_arch_count), and entity moves do not
        // change the list.
        id
    }

    pub(crate) fn move_entity(
        &mut self,
        entity: Entity,
        from_location: EntityLocation,
        to_archetype_id: ArchetypeId,
    ) -> u32 {
        let from_idx = from_location.archetype_id.0 as usize;
        let to_idx = to_archetype_id.0 as usize;
        let from_row = from_location.row as usize;
        debug_assert_ne!(from_idx, to_idx, "move_entity within one archetype");

        // Both archetypes borrowed once, not re-indexed in `self.archetypes` per column.
        let (from, to) = if from_idx < to_idx {
            let (lo, hi) = self.archetypes.split_at_mut(to_idx);
            (&mut lo[from_idx], &mut hi[0])
        } else {
            let (lo, hi) = self.archetypes.split_at_mut(from_idx);
            (&mut hi[0], &mut lo[to_idx])
        };
        let to_row = to.entities.len();
        to.entities.push(entity);

        // One merge pass over the two SORTED component lists (`get_or_create_archetype` builds
        // every archetype from a sorted list, and its columns follow that order): each source
        // column meets its target column without a per-column lookup, and is moved or dropped.
        debug_assert!(
            from.component_ids.windows(2).all(|w| w[0] < w[1])
                && to.component_ids.windows(2).all(|w| w[0] < w[1])
        );
        let to_ids = &to.component_ids;
        let to_cols = &mut to.columns;
        let mut j = 0usize;
        for column in from.columns.iter_mut() {
            let cid = column.component_id;
            while j < to_ids.len() && to_ids[j] < cid {
                j += 1;
            }
            if j < to_ids.len() && to_ids[j] == cid {
                // Present in both archetypes: move the row (data and BOTH ticks, W3-1).
                unsafe { column.move_row_to(from_row, &mut to_cols[j], to_row) };
                j += 1;
            } else {
                // Absent in the target: drop.
                unsafe { column.swap_remove_and_drop(from_row) };
            }
        }

        // Fix up the location for the displaced entity (swap_remove)
        let from_last = self.archetypes[from_idx].entities.len() - 1;
        if from_row != from_last {
            let displaced = self.archetypes[from_idx].entities[from_last];
            self.archetypes[from_idx].entities.swap(from_row, from_last);
            self.archetypes[from_idx].entities.pop();
            self.entities.set_location(
                displaced,
                EntityLocation {
                    archetype_id: from_location.archetype_id,
                    row: from_row as u32,
                },
            );
        } else {
            self.archetypes[from_idx].entities.pop();
        }

        to_row as u32
    }

    // ── Optimization 4.1: add_relation_batch ───────────────────

    /// Batch-add the same relation from many subjects to a single target.
    ///
    /// Relations are not part of archetype identity, so this is just a
    /// bulk insert into the indices — O(S), without structural world changes.
    pub fn add_relation_batch<R: crate::relations::RelationKind>(
        &mut self,
        subjects: &[Entity],
        _kind: R,
        target: Entity,
    ) {
        if subjects.is_empty() {
            return;
        }
        let kind_idx = self.relations.get_or_register::<R>();
        for &subject in subjects {
            self.add_relation_by_kind_idx(subject, kind_idx, target);
        }
    }
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

// ── MainWorld ──────────────────────────────────────────────────

/// Wraps a [`World`] for temporary insertion as a resource.
///
/// Used by extract systems to read the main world while running on the
/// render world's scheduler. Bevy-compatible pattern.
pub struct MainWorld(pub World);

impl MainWorld {
    /// The wrapped main world.
    pub fn world(&self) -> &World {
        &self.0
    }
}

// §1.4 audit (2026-07-06): the unsafe impls ARE required and ARE sound; journaled here
// so the invariant is explicit rather than assumed.
//
// WHY REQUIRED: `World` is not `Send`/`Sync` (it holds thread-affine internals). To let
// an extract system read the main world, the main world is inserted into the RENDER
// world as a `MainWorld` resource — and resource storage is `Send + Sync`-bounded (it is
// shared with the parallel scheduler). So `MainWorld` must be `Send + Sync` to be a
// resource at all; without these impls the extract path does not compile.
//
// WHY SOUND (load-bearing invariant): `MainWorld` exists in the render world ONLY for the
// duration of the EXTRACT stage, which the scheduler runs SEQUENTIALLY (extract is a
// whole-world/exclusive stage — no two systems touch `MainWorld` concurrently), and it is
// removed and handed back to the main thread when extract ends. The type is marked
// `Send + Sync`, but no concurrent access to the wrapped world ever occurs. If extract is
// ever made to run in parallel with a system touching `MainWorld`, this becomes unsound —
// keep extract sequential.
unsafe impl Send for MainWorld {}
unsafe impl Sync for MainWorld {}

// ── SystemContext ──────────────────────────────────────────────

// The constants were replaced by adaptive logic in adaptive_chunk_size.
// MIN_CHUNK_SIZE and MAX_CHUNK_SIZE are no longer used.
// Kept only for backward compatibility, if needed.

/// Default of [`ChunkConfig::max_chunk_size`]: the most entities one task of a parallel
/// iteration gets.
pub const DEFAULT_MAX_CHUNK_SIZE: usize = 65536;

/// Configuration of the parallel chunking strategy.
///
/// Defines how [`adaptive_chunk_size`] splits entities into chunks for parallel
/// iteration (`par_for_each`).
///
/// The single carrier of parallelism tuning: both chunk-sizing
/// ([`adaptive_chunk_size`]) and the scheduler's stage-level gating (whether to
/// parallelize a stage at all). Passed via `World::set_chunk_config()`; the
/// scheduler reads the stage-gating fields from `world.chunk_config()`. If not
/// set explicitly — [`ChunkConfig::default()`]; [`ChunkConfig::from_env()`] reads
/// overrides from the environment.
///
/// # Example
///
/// ```ignore
/// let config = ChunkConfig {
///     min_entities_per_thread: 32,
///     max_chunk_size: 8192,
///     ..Default::default()
/// };
/// world.set_chunk_config(config);
/// ```
#[derive(Debug, Clone)]
pub struct ChunkConfig {
    /// The minimum number of entities per thread below which parallelism is not
    /// worthwhile. For 8 threads with `min = 16`, worlds up to 128 entities go
    /// into a single chunk (serial).
    ///
    /// Default: 16.
    pub min_entities_per_thread: usize,

    /// Dynamic minimum chunk size — protection against rayon micro-tasks. If the
    /// computed chunk size is smaller than this value, it is raised to it.
    ///
    /// Default: 64.
    pub dynamic_min_chunk: usize,

    /// Maximum chunk size (a growth limiter for huge worlds).
    ///
    /// Default: [`DEFAULT_MAX_CHUNK_SIZE`]; [`ChunkConfig::from_env`] reads
    /// `APEX_PAR_CHUNK_SIZE` into it.
    pub max_chunk_size: usize,

    /// If `true` — always use a single chunk for `N < min_entities_per_thread *
    /// threads`. If `false` — always split into `threads` chunks (even small
    /// ones).
    ///
    /// Default: `true`.
    pub auto_serial_fallback: bool,

    /// How many times more tasks to create than Rayon threads. 1.0 = exactly
    /// num_threads tasks, 2.0 = twice as many. More tasks → better work-stealing,
    /// but more per-task overhead.
    ///
    /// Default: `2.0`.
    pub task_multiplier: f32,

    // ── Stage-level parallelism gating (read by the scheduler) ──
    /// Explicit floor: a stage runs SEQUENTIALLY when the total entity count of
    /// its systems is below this. `0` = no floor (the cost-model / heuristic
    /// decides). When `> 0` it always wins over the auto-heuristic.
    ///
    /// Default: `0`.
    pub stage_parallel_min_entities: usize,

    /// When `true`, the scheduler auto-disables stage parallelism on the cold
    /// start (no cost history yet) via a per-system entity-count heuristic
    /// (≈15k/25k/80k entity per system for 3+/2/1 systems). Once the cost-model
    /// has measured a stage it supersedes this. `false` = always attempt
    /// parallel (subject to the cost-model once warm).
    ///
    /// Default: `true`.
    pub auto_disable_stage_parallel: bool,

    /// What waking one worker of the pool costs, in nanoseconds. A `par_for_each` whose rows fit in
    /// one adaptive chunk (and so would run inline) first times its first rows on the calling
    /// thread, and goes parallel when their work reaches this times the pool's worker count -
    /// waking twelve workers costs more than waking two (`par_utils::probe_few_rows`): 100 rows of
    /// 30 us each are parallel work, whatever their count says. `0` = no probe, the row count
    /// decides as before. Environment: `APEX_PAR_WAKE_NS`.
    ///
    /// Default: [`DEFAULT_PAR_WAKE_NS_PER_WORKER`].
    pub par_wake_ns_per_worker: u64,
}

/// Default of [`ChunkConfig::par_wake_ns_per_worker`]: the break-even of `par_probe_ab` on a
/// 12-thread desktop - a light query pays for its pool from about 0.6 us of work per worker
/// (1.5 us on two workers, 8 us on twelve).
pub const DEFAULT_PAR_WAKE_NS_PER_WORKER: u64 = 600;

impl Default for ChunkConfig {
    fn default() -> Self {
        Self {
            min_entities_per_thread: 16,
            dynamic_min_chunk: 64,
            max_chunk_size: DEFAULT_MAX_CHUNK_SIZE,
            auto_serial_fallback: true,
            task_multiplier: 2.0,
            stage_parallel_min_entities: 0,
            auto_disable_stage_parallel: true,
            par_wake_ns_per_worker: DEFAULT_PAR_WAKE_NS_PER_WORKER,
        }
    }
}

impl ChunkConfig {
    /// Config from [`Default`] with environment overrides applied. Single env
    /// entry point (replaces the former `set_par_chunk_size` global atomic that
    /// silently fed `Default`). Reads `APEX_PAR_CHUNK_SIZE` → `max_chunk_size`.
    ///
    /// Apply with `world.set_chunk_config(ChunkConfig::from_env())`.
    pub fn from_env() -> Self {
        let mut cfg = Self::default();
        if let Ok(val) = std::env::var("APEX_PAR_CHUNK_SIZE") {
            if let Ok(n) = val.trim().parse::<usize>() {
                if n > 0 {
                    cfg.max_chunk_size = n;
                }
            }
        }
        if let Ok(val) = std::env::var("APEX_PAR_WAKE_NS") {
            if let Ok(n) = val.trim().parse::<u64>() {
                cfg.par_wake_ns_per_worker = n;
            }
        }
        cfg
    }
}

/// Compute the adaptive chunk size based on the entity count and configuration.
///
/// Logic (accounting for `task_multiplier` for Rayon work-stealing):
/// 1. If `auto_serial_fallback` and `entity_count < min_entities_per_thread * thread_count` — one chunk (serial).
/// 2. Otherwise — `ceil(entity_count / thread_count / task_multiplier)`, clamped to `[dynamic_min_chunk, max_chunk_size]`.
pub fn adaptive_chunk_size(entity_count: usize, num_threads: usize, config: &ChunkConfig) -> usize {
    if entity_count == 0 {
        return 1;
    }
    let n = num_threads.max(1);
    let serial_threshold = config.min_entities_per_thread.saturating_mul(n);
    if config.auto_serial_fallback && entity_count < serial_threshold {
        return entity_count;
    }
    let targets = if n > 1 {
        (n as f32 * config.task_multiplier).ceil() as usize
    } else {
        1
    };
    let raw = entity_count.div_ceil(targets);
    raw.clamp(config.dynamic_min_chunk, config.max_chunk_size)
        .min(entity_count)
}

/// Persistent per-system event-read cursors.
///
/// Owned by the system runner (the AutoSystem adapter in the scheduler) and
/// reused across runs, so a `system!` event reader resumes where it left off —
/// no duplicate reads on a FixedUpdate catch-up. This is the AutoSystem analogue
/// of the plain-fn golden path, where the cursor lives in
/// [`EventReaderState`](crate::system_param) (`SystemParam::State`).
///
/// Keyed by event `TypeId`. A system reads only a handful of event types, so a
/// linear scan beats a hash map. Two readers of the SAME event type in one system
/// share one cursor (read-once total) — a rare, well-defined degenerate case.
///
/// **Per world.** A cursor is a seat in ONE world's queue, and one scheduler may run
/// over several worlds (an editor runs its document's scheduler over the play world it
/// forks from the document, and back). So the store keeps one group of cursors per
/// world the system has read in: each world seats each reader, and coming back to a
/// world resumes its cursors where they stopped. A group whose world is gone is dropped
/// when the store next meets a new world - nothing to give back, the queue went with it.
///
/// Soundness: the store is reachable from [`SystemContext`] via a raw pointer, set
/// by the runner for a single-task system only (event-reading systems are forced
/// `stateful` ⇒ never split by rows across tasks), so exactly one task ever forms `&mut *ptr`
/// — the same invariant as [`deferred_cmds`](SystemContext).
#[derive(Default)]
pub struct EventCursors {
    worlds: Vec<WorldCursors>,
}

/// The cursors of one system in one world.
struct WorldCursors {
    world: u64,
    alive: std::sync::Weak<()>,
    slots: Vec<(TypeId, Option<crate::events::EventCursor>)>,
}

/// A cursor of a removed system, to be given back to its own world's queue.
///
/// The scheduler keeps it until it runs that world again; if the world is gone first,
/// there is nothing to give back.
#[doc(hidden)]
pub struct ReleasedEventCursor {
    world: u64,
    alive: std::sync::Weak<()>,
    tid: TypeId,
    cursor: crate::events::EventCursor,
}

impl ReleasedEventCursor {
    /// Give the cursor back if `world` is its world. True once it needs no keeping:
    /// given back, or its world is gone.
    pub fn release_in(&self, world: &mut World) -> bool {
        if self.alive.strong_count() == 0 {
            return true;
        }
        if self.world != world.world_id {
            return false;
        }
        world.events.remove_reader_by_type_id(self.tid, self.cursor);
        true
    }
}

impl EventCursors {
    /// The cursors held in `world`, the group created on the first visit. A new
    /// group first drops the groups of worlds that are gone, so a host that forks
    /// world after world keeps only the live ones.
    #[inline]
    fn in_world(&mut self, world: &World) -> &mut Vec<(TypeId, Option<crate::events::EventCursor>)> {
        let i = match self.worlds.iter().position(|g| g.world == world.world_id) {
            Some(i) => i,
            None => {
                self.worlds.retain(|g| g.alive.strong_count() > 0);
                self.worlds.push(WorldCursors {
                    world: world.world_id,
                    alive: Arc::downgrade(&world.alive),
                    slots: Vec::new(),
                });
                self.worlds.len() - 1
            }
        };
        &mut self.worlds[i].slots
    }

    /// The persistent cursor slot for event type `tid` in `world`, created (as
    /// `None`) on first access and reused thereafter.
    #[inline]
    pub fn slot_for(&mut self, world: &World, tid: TypeId) -> &mut Option<crate::events::EventCursor> {
        let slots = self.in_world(world);
        if let Some(i) = slots.iter().position(|(t, _)| *t == tid) {
            &mut slots[i].1
        } else {
            slots.push((tid, None));
            &mut slots.last_mut().unwrap().1
        }
    }

    /// Give every declared read type its cursor now, before the system first runs.
    ///
    /// A cursor created lazily on the first run would not exist while the queue is
    /// flushed before that run, and a queue with no cursor treats its events as read
    /// by everyone: a system gated off from the first frame, or one whose stage
    /// comes after a flush, lost what was sent before it ran (ADR-010's no-loss
    /// promise held only for a reader that had already run). The scheduler calls
    /// this when it builds the plan. A type not registered yet keeps the lazy path.
    #[doc(hidden)]
    pub fn declare(&mut self, world: &mut World, reads: &[(TypeId, &'static str)]) {
        for &(tid, _) in reads {
            let slot = self.slot_for(world, tid);
            if slot.is_none() {
                *slot = world.events.add_reader_by_type_id(tid);
            }
        }
    }

    /// Take every cursor out of the store (the system is being removed: its cursors
    /// must be released, or they pin the queues' retention forever).
    #[doc(hidden)]
    pub fn take_all(&mut self) -> Vec<ReleasedEventCursor> {
        let mut out = Vec::new();
        // A gone world's queue went with it: nothing to give back there.
        for g in self.worlds.drain(..).filter(|g| g.alive.strong_count() > 0) {
            for (tid, c) in g.slots {
                if let Some(cursor) = c {
                    out.push(ReleasedEventCursor { world: g.world, alive: g.alive.clone(), tid, cursor });
                }
            }
        }
        out
    }

    /// "Running is reading" for every declared reader of a system that ran - also
    /// one its body never built (a hand-written `AutoSystem` declaring `Listen<E>`).
    /// A reader the body did build has already advanced on drop; this is idempotent.
    ///
    /// # Safety
    /// Called right after the system's run, while the scheduler still holds every
    /// other reader and writer of these event types off (a declared event read
    /// conflicts with every other access to the same queue).
    #[doc(hidden)]
    pub unsafe fn finish_run(&self, world: &World) {
        let Some(g) = self.worlds.iter().find(|g| g.world == world.world_id) else { return };
        for &(tid, cursor) in &g.slots {
            if let Some(cursor) = cursor {
                // SAFETY: the caller's contract - exclusive access to these queues.
                unsafe { world.events.advance_reader_to_end(tid, cursor) };
            }
        }
    }
}

/// What a system declared, for the run-time check of its context's safe readers.
///
/// The scheduler runs systems side by side by what they DECLARE. A body that receives the raw
/// [`SystemContext`] - a hand-written `AutoSystem`, a `par_access` closure, a dynamic system - can
/// name any type in `ctx.resource::<T>()` or `ctx.query::<Q>()`, and an undeclared read there
/// raced a parallel system that writes it. Its runner installs this
/// ([`SystemContext::with_declared_reads`]); every safe reader of the context checks the types it
/// reads against it and panics naming the system and the type. A `system!` needs no check: its
/// body reaches the context only through a `Ctx` parameter, which declares the whole world.
#[doc(hidden)]
pub struct DeclaredReads {
    system: String,
    /// Components and resources the system declared, read or written.
    ids: Vec<TypeId>,
    /// The system declared the whole world: it reads anything, and the scheduler runs nothing
    /// that touches data beside it.
    whole_world: bool,
}

impl DeclaredReads {
    /// The reads `access`, the declared access of system `system`, allows.
    pub fn new(system: impl Into<String>, access: &crate::access::AccessDescriptor) -> Self {
        let mut ids = access.reads.clone();
        ids.extend(access.writes.iter().copied().filter(|t| !access.reads.contains(t)));
        Self { system: system.into(), ids, whole_world: access.needs_whole_world }
    }

    #[inline]
    fn check(&self, id: TypeId, name: &'static str) {
        if !self.whole_world && !self.ids.contains(&id) {
            undeclared_read(&self.system, name);
        }
    }

    fn check_query<Q: crate::system_param::WorldQuerySystemAccess>(&self) {
        if self.whole_world {
            return;
        }
        // Filters (`With`/`Without`) read no data: only the components the query borrows count.
        let mut p = crate::access::ParamAccess::default();
        Q::param_access(&mut p);
        for &(id, name) in p.components_read.iter().chain(&p.components_written) {
            self.check(id, name);
        }
    }
}

/// The fns the JSON doors of the world read and write a component with: the type's text pair,
/// whichever pair it was registered with first. A plain registration gives every format, so a type
/// registered binary for saves is still readable by name; only context-dependent fns, which exist
/// in one format, can lack JSON.
fn json_fns(info: &crate::component::ComponentInfo) -> Result<&crate::component::ComponentSerdeFns, String> {
    let Some(registered) = &info.serde else {
        return Err(format!(
            "component '{}' has no serde registration - register_component_serde_json it",
            info.name
        ));
    };
    info.serde_as(crate::component::PayloadKind::Text).ok_or_else(|| {
        format!(
            "component '{}' has no JSON form: its context-dependent serde fns are '{}' only; {}",
            info.name, registered.format, "register JSON fns for it to read and write it by name"
        )
    })
}

#[cold]
#[inline(never)]
fn undeclared_read(system: &str, name: &str) -> ! {
    panic!(
        "system `{system}` reads `{}` through its context without declaring it. The scheduler runs systems side by side by what they declare, so an undeclared read races a system that writes it. Declare it - in the system's `Query`/`Resources` (an `AutoSystem`) or its `AccessDescriptor` (`par_access`, a dynamic system) - or declare the whole world (`NEEDS_WHOLE_WORLD`, `AccessDescriptor::whole_world`).",
        crate::access::readable_type_name(name)
    )
}

/// A system's view of the world for one run: the sub-worlds it covers, its change-detection
/// window, its command buffer and, when its runner installs it, the declared access its reads
/// are checked against.
///
/// The scheduler builds one per system run. Once the declared access is installed, a read the
/// system did not declare panics, so it cannot race a system that writes the same data.
pub struct SystemContext<'w> {
    /// The SubWorlds this system sees. Usually one SubWorld, but there may be
    /// several if the system works with multiple groups of archetypes.
    pub(crate) sub_worlds: &'w [crate::sub_world::SubWorld<'w>],
    /// D8b: per-system command slot. Points at THIS system's private `Commands`
    /// buffer, owned by the scheduler for the duration of the stage. The scheduler
    /// hands a slot only to SINGLE-TASK systems (a command-emitting system declares
    /// `uses_commands` ⇒ `non_query_side_effects` ⇒ it is never row-split), so
    /// exactly one task ever forms `&mut *ptr` — no cross-task aliasing. Row-split
    /// (query-only) tasks get `None` and fall back to `inline_cmds`. Applying these
    /// per-system buffers in rank order gives deterministic command ordering (D8b).
    /// If `None` — `inline_cmds` is used (sequential / undeclared paths).
    pub(crate) deferred_cmds: Option<*mut Commands>,
    /// A local Commands for sequential systems or when deferred_cmds is not set.
    /// Used instead of the global static `DUMMY_COMMANDS`.
    pub(crate) inline_cmds: UnsafeCell<Commands>,
    /// D6: this system's change-detection baseline — the tick at which THIS system
    /// last ran (`Changed<T>`/`Added<T>` see everything written since). Per-SYSTEM,
    /// not per-stage: a `run_if`-gated system that shares a stage with systems that
    /// run while it is skipped still sees changes accumulated since IT last ran
    /// (Bevy `SystemMeta::last_run` parity). Defaults to the world's stage window
    /// (`last_run_tick`) in the constructors, so a directly-built context behaves
    /// exactly as before; the scheduler OVERRIDES it per system via
    /// [`with_last_run`](Self::with_last_run).
    pub(crate) last_run: Tick,
    /// F4b: this system's persistent event-read cursors, owned by the runner (the
    /// AutoSystem adapter) and installed per run via
    /// [`with_event_cursors`](Self::with_event_cursors). `Some` only for a
    /// SINGLE-TASK system (event readers are forced `stateful` ⇒ no row-split), so
    /// exactly one task ever forms `&mut *ptr` — same invariant as `deferred_cmds`.
    /// `None` for directly-built contexts / non-event systems ⇒ readers fall back
    /// to a fresh transient cursor.
    pub(crate) event_cursors: Option<*mut EventCursors>,
    /// CTX-READS: what the running system declared, installed by a runner whose body receives this
    /// context via [`with_declared_reads`](Self::with_declared_reads). The safe readers check every
    /// type they read against it. `None` - a directly-built context, or a runner whose body sees
    /// no context (a plain-fn system, a `system!` without `Ctx`) or reads the whole world.
    pub(crate) declared: Option<*const DeclaredReads>,
}

unsafe impl Send for SystemContext<'_> {}
unsafe impl Sync for SystemContext<'_> {}

impl<'w> SystemContext<'w> {
    /// A context over `sub_worlds`, with the world's own change-detection window and a command
    /// buffer of its own; its reads are not checked against any declared access.
    ///
    /// The context reads the world of the first sub-world; most of its methods panic if
    /// `sub_worlds` is empty.
    #[doc(hidden)]
    pub fn new(sub_worlds: &'w [crate::sub_world::SubWorld<'w>]) -> Self {
        Self {
            last_run: Self::default_last_run(sub_worlds),
            sub_worlds,
            deferred_cmds: None,
            inline_cmds: UnsafeCell::new(Commands::new()),
            event_cursors: None,
            declared: None,
        }
    }

    /// Creates a SystemContext from a single SubWorld (the most common case).
    pub fn from_sub_world(sub_world: &'w crate::sub_world::SubWorld<'w>) -> Self {
        Self {
            last_run: sub_world.world().last_run_tick(),
            sub_worlds: std::slice::from_ref(sub_world),
            deferred_cmds: None,
            inline_cmds: UnsafeCell::new(Commands::new()),
            event_cursors: None,
            declared: None,
        }
    }

    /// D6: the default change-detection baseline for a directly-built context — the
    /// world's stage window (`last_run_tick`). Preserves pre-D6 behavior for any caller
    /// that does not set a per-system tick via [`with_last_run`](Self::with_last_run).
    #[inline]
    fn default_last_run(sub_worlds: &[crate::sub_world::SubWorld<'_>]) -> Tick {
        sub_worlds
            .first()
            .map(|s| s.world().last_run_tick())
            .unwrap_or(Tick::ZERO)
    }

    /// Override the change-detection baseline with THIS system's `last_run` tick.
    /// The scheduler calls this per system so `Changed<T>`/`Added<T>` see everything
    /// written since the system itself last ran, independent of stage grouping.
    ///
    /// `#[doc(hidden)]`: an internal scheduler↔core seam (the scheduler owns the
    /// per-system tick), not blessed public API.
    #[doc(hidden)]
    #[inline]
    pub fn with_last_run(mut self, last_run: Tick) -> Self {
        self.last_run = last_run;
        self
    }

    /// This system's change-detection window: the tick at which it last ran (`Tick::ZERO`
    /// before its first run). Its `Changed<T>`/`Added<T>` see rows written after it. A runner
    /// that builds its own queries from [`world_ref`](Self::world_ref) passes it as their base -
    /// the world's own window is shared by every system of the stage.
    #[inline]
    pub fn last_run(&self) -> Tick {
        self.last_run
    }

    /// Create a context with a per-system command buffer.
    ///
    /// # Safety
    /// `deferred_cmds` must point to a `Commands` owned by the caller (scheduler)
    /// and alive for the context's lifetime, handed only to a single-task system
    /// (not split by rows across tasks), so no other task forms a concurrent `&mut` to the same slot
    /// (see [`commands`](Self::commands)).
    pub unsafe fn with_commands(
        sub_worlds: &'w [crate::sub_world::SubWorld<'w>],
        deferred_cmds: *mut Commands,
    ) -> Self {
        Self {
            last_run: Self::default_last_run(sub_worlds),
            sub_worlds,
            deferred_cmds: Some(deferred_cmds),
            inline_cmds: UnsafeCell::new(Commands::new()),
            event_cursors: None,
            declared: None,
        }
    }

    /// Install this system's persistent event-cursor store for the run.
    ///
    /// # Safety
    /// `cursors` must point to an [`EventCursors`] owned by the caller (the
    /// AutoSystem adapter) and alive for the context's lifetime, handed only to a
    /// single-task system (event readers are forced `stateful` ⇒ no row-split), so
    /// no other task forms a concurrent `&mut` to the same store (mirrors
    /// [`with_commands`](Self::with_commands)).
    ///
    /// `#[doc(hidden)]`: an internal scheduler↔core seam, not blessed public API.
    #[doc(hidden)]
    #[inline]
    pub unsafe fn with_event_cursors(mut self, cursors: *mut EventCursors) -> Self {
        self.event_cursors = Some(cursors);
        self
    }

    /// Check every safe read of this context against `declared`, the running system's
    /// declared access - the runner of a body that receives the context installs it.
    ///
    /// # Safety
    /// `declared` points to a [`DeclaredReads`] that outlives the context and is not mutated
    /// while it is alive.
    ///
    /// `#[doc(hidden)]`: an internal scheduler-core seam, not blessed public API.
    #[doc(hidden)]
    #[inline]
    pub unsafe fn with_declared_reads(mut self, declared: *const DeclaredReads) -> Self {
        self.declared = Some(declared);
        self
    }

    /// Panics unless the running system declared `T` (see [`DeclaredReads`]).
    #[inline]
    fn check_read<T: 'static>(&self) {
        if let Some(d) = self.declared {
            // SAFETY: `with_declared_reads` - alive and unchanged for the context's lifetime.
            unsafe { &*d }.check(TypeId::of::<T>(), std::any::type_name::<T>());
        }
    }

    /// Panics unless the running system declared every component `Q` reads.
    #[inline]
    fn check_query<Q: crate::system_param::WorldQuerySystemAccess>(&self) {
        if let Some(d) = self.declared {
            // SAFETY: as in `check_read`.
            unsafe { &*d }.check_query::<Q>();
        }
    }

    /// Get the `Commands` for the current thread. Commands are applied by the
    /// scheduler after the Stage completes.
    ///
    /// `&self → &mut Commands` is intentional: the command buffer is either a
    /// private per-system slot (the owner system is single-task, i.e. not
    /// row-split, → unique access from one thread) or an `UnsafeCell` in
    /// sequential/undeclared mode, so the uniqueness of `&mut` is guaranteed
    /// without `&mut self`.
    ///
    /// # Safety
    /// No other `&mut Commands` taken from this context is live while the result is: two calls
    /// hand out two `&mut` of the one buffer (were it a safe fn, it would be a way round the
    /// refusal of a system that takes `Commands` twice). A system takes its buffer as a
    /// parameter (`&mut Commands`, `cmd: Cmd` in `system!`) rather than calling this.
    #[allow(clippy::mut_from_ref)]
    #[inline]
    pub unsafe fn commands(&self) -> &mut Commands {
        let cmds = if let Some(ptr) = self.deferred_cmds {
            // SAFETY: `ptr` is this system's private command slot (D8b). The
            // scheduler hands a slot ONLY to single-task systems (a
            // command-emitting system carries `uses_commands` ⇒
            // `non_query_side_effects` ⇒ never row-split), so exactly one task
            // forms this `&mut`. Row-split (query-only) tasks get `None` and do not
            // alias the slot.
            unsafe { &mut *ptr }
        } else {
            // SAFETY: inline_cmds is used only when a per-system slot is not set
            // (sequential / row-split-inline). Access is exclusive — one thread,
            // its own ctx.
            unsafe { &mut *self.inline_cmds.get() }
        };
        // The single point of reserver injection: any `cmd.spawn().id()` from a
        // system gets a real cross-frame `Entity` (the reserver shares the atomic
        // high-water with the allocator of the same world the commands are applied
        // to). Idempotent — an Arc clone once per Commands lifetime.
        if !cmds.has_reserver() {
            cmds.set_reserver(self.world().entity_reserver());
        }
        cmds
    }

    /// Get the World (for backward compatibility).
    /// Used for query, resource, and event access.
    pub(crate) fn world(&self) -> &'w World {
        self.sub_worlds[0].world()
    }

    /// `&World` escape hatch for a runtime-declared runner (a dynamic script /
    /// agent-IPC system registered via
    /// [`add_dynamic_nonsend_system`](../../apex_scheduler) whose access is known
    /// only at run time). The runner must have DECLARED every component it reads
    /// or writes — exactly like [`query_unchecked`](Self::query_unchecked) — so
    /// the scheduler serialized conflicting systems and a whole-world `&World`
    /// restricted to the declared components (mutation goes through the world's
    /// interior-mutable columns, never a `&mut World`) is sound.
    ///
    /// `#[doc(hidden)]`: an internal scheduler↔runner seam, not blessed public
    /// API (a typed system declares access as parameters instead).
    ///
    /// # Safety
    /// The caller touches through the result only what the running system declared (were it
    /// a safe fn, `ctx.world_ref().resource::<T>()` would read an undeclared `T` past the check of
    /// the context's own readers, racing a parallel writer of it).
    #[doc(hidden)]
    #[inline]
    pub unsafe fn world_ref(&self) -> &'w World {
        self.sub_worlds[0].world()
    }

    /// Read-only query over the system's SubWorld. Requires `Q: ReadOnlyWorldQuery`:
    /// a mutable query obtained from `ctx` is UNDECLARED write access, and the
    /// scheduler parallelizes systems by their DECLARED access — an undeclared `&mut`
    /// is a safe-reachable data race (the reason `Query::new` over a shared `&World` is read-only too).
    /// Declare mutable access as a system PARAMETER (`q: Query<&mut T>` in the
    /// signature) — the scheduler validates it and serializes conflicts — rather than
    /// reaching for a mutable `ctx.query`.
    ///
    /// In a body that receives the context (a hand-written `AutoSystem`, `par_access`)
    /// every component `Q` reads must be declared, or this panics naming it.
    #[inline]
    pub fn query<Q: WorldQuery + crate::query::ReadOnlyWorldQuery + crate::system_param::WorldQuerySystemAccess>(&self) -> crate::query::Query<'_, '_, Q> {
        self.check_query::<Q>();
        // D6: the change-detection base is THIS system's `last_run` (per-system, set by
        // the scheduler), so `Changed<T>` sees everything written since the system last
        // ran — reliable even for a gated system sharing a stage (TD-9 / Bevy parity).
        let last_run = self.last_run;
        // SAFETY: read-only `Q` cannot alias `&mut`; the SubWorld is scheduler-vended.
        unsafe { crate::query::Query::from_sub_world(&self.sub_worlds[0], last_run) }
    }

    /// Query with an ARBITRARY (possibly mutable) `Q`, WITHOUT the read-only bind.
    ///
    /// The caller must guarantee the system DECLARED this access, so the scheduler
    /// serializes conflicting systems (otherwise an undeclared `&mut` races). This
    /// holds for the declared query built by `SystemParam` / the `system!` macro —
    /// which is the ONLY intended caller. Prefer a mutable query PARAMETER. Hidden
    /// from docs: an internal escape, not blessed API (mirrors `Query::new_unchecked`).
    #[doc(hidden)]
    #[inline]
    /// # Safety
    /// The running system declared this access - as a parameter, in its `AccessDescriptor`, or in
    /// its `AutoSystem` associated types - so the scheduler runs no conflicting system beside it;
    /// and no other borrow of the same data taken from this context is live while the result is
    /// (two calls would hand out two live `&mut` of one value).
    pub unsafe fn query_unchecked<Q: WorldQuery>(&self) -> crate::query::Query<'_, '_, Q> {
        // D6: per-system change-detection base (see `query`).
        let last_run = self.last_run;
        // SAFETY: the caller guarantees the access was declared (see doc); the
        // context's SubWorlds are scheduler-vended under that validated access.
        unsafe { crate::query::Query::from_sub_world(&self.sub_worlds[0], last_run) }
    }

    /// [`query`](Self::query) with an explicit change-detection base.
    #[inline]
    pub fn query_changed<Q: WorldQuery + crate::query::ReadOnlyWorldQuery + crate::system_param::WorldQuerySystemAccess>(
        &self,
        last_run: Tick,
    ) -> crate::query::Query<'_, '_, Q> {
        self.check_query::<Q>();
        // SAFETY: see `query` above (read-only Q).
        unsafe { crate::query::Query::from_sub_world(&self.sub_worlds[0], last_run) }
    }

    /// Resource `T`, read. In a body that receives the context (a hand-written
    /// `AutoSystem`, `par_access`) `T` must be declared, or this panics naming it.
    #[inline]
    #[track_caller]
    pub fn resource<T: Send + Sync + 'static>(&self) -> Res<'_, T> {
        self.check_read::<T>();
        // The change window is this system's own, as for its queries.
        self.world().resource_in_window::<T>(self.last_run).unwrap_or_else(|| {
            panic!(
                "Resource `{}` not found. Did you forget insert_resource()?",
                std::any::type_name::<T>()
            )
        })
    }

    /// Mutable resource access WITHOUT a declared-access check. The scheduler
    /// parallelizes systems by their DECLARED access, so a `ResMut` obtained from
    /// `ctx` that the system did NOT declare is a safe-reachable data race (the same
    /// class [`query`](Self::query) rules out by being read-only). Declare it as a `ResMut<T>` PARAMETER — the
    /// scheduler validates it and serializes conflicts. The ONLY intended callers are
    /// `SystemParam` (`ResMut`/`ResWrite`) and the `system!` macro, where access is
    /// validated. `#[doc(hidden)]`: an internal escape, not blessed API.
    #[doc(hidden)]
    #[inline]
    /// # Safety
    /// The running system declared this access - as a parameter, in its `AccessDescriptor`, or in
    /// its `AutoSystem` associated types - so the scheduler runs no conflicting system beside it;
    /// and no other borrow of the same data taken from this context is live while the result is
    /// (two calls would hand out two live `&mut` of one value).
    pub unsafe fn resource_mut_unchecked<T: Send + Sync + 'static>(&self) -> ResMut<'_, T> {
        unsafe {
            let world = self.world();
            let (ptr, tick) = world
                .resources
                .get_raw_parts::<T>()
                .expect("resource_mut_unchecked: resource not found");
            ResMut::from_raw_parts(ptr, tick, self.last_run, world.current_tick())
        }
    }

    /// [`resource`](Self::resource), `None` when there is none; the same check.
    #[inline]
    pub fn try_resource<T: Send + Sync + 'static>(&self) -> Option<Res<'_, T>> {
        self.check_read::<T>();
        self.world().resource_in_window::<T>(self.last_run)
    }

    /// Fallible [`resource_mut_unchecked`](Self::resource_mut_unchecked) — the same
    /// caveat: declared access required, internal escape.
    #[doc(hidden)]
    #[inline]
    /// # Safety
    /// The running system declared this access - as a parameter, in its `AccessDescriptor`, or in
    /// its `AutoSystem` associated types - so the scheduler runs no conflicting system beside it;
    /// and no other borrow of the same data taken from this context is live while the result is
    /// (two calls would hand out two live `&mut` of one value).
    pub unsafe fn try_resource_mut_unchecked<T: Send + Sync + 'static>(&self) -> Option<ResMut<'_, T>> {
        unsafe {
            let world = self.world();
            world
                .resources
                .get_raw_parts::<T>()
                .map(|(ptr, tick)| ResMut::from_raw_parts(ptr, tick, self.last_run, world.current_tick()))
        }
    }

    /// Event-reader access WITHOUT a declared-access check (ADR-002). Building
    /// a reader calls `add_reader`, which mutates the event's cursor registry
    /// (push/realloc); a reader obtained from `ctx` that the system did NOT declare
    /// (`Listen<E>`) races with concurrent readers/writers of the same event that the
    /// scheduler ran in parallel — it cannot see the undeclared access. Declare it as
    /// an `EventReader<E>` PARAMETER — the scheduler validates it, serializes
    /// conflicts, and (via `SystemParam::State`) keeps the cursor PERSISTENT across
    /// frames (no duplicate reads).
    ///
    /// ONE-SHOT SNAPSHOT semantics: the fresh cursor starts at 0 and is freed on
    /// drop, so under retention (a lagging gated reader elsewhere) it re-reads
    /// the whole retained buffer — fine for inspection/tools, WRONG for
    /// side-effectful exactly-once consumption. Consumers use a declared param
    /// or [`event_reader_persistent_auto`](Self::event_reader_persistent_auto).
    /// `#[doc(hidden)]`: an internal escape mirroring `event_writer_unchecked`, not
    /// blessed API.
    #[doc(hidden)]
    #[inline]
    /// # Safety
    /// The running system declared this access - as a parameter, in its `AccessDescriptor`, or in
    /// its `AutoSystem` associated types - so the scheduler runs no conflicting system beside it;
    /// and no other borrow of the same data taken from this context is live while the result is
    /// (two calls would hand out two live `&mut` of one value).
    pub unsafe fn event_reader_unchecked<T: Send + Sync + 'static>(&self) -> EventReader<'_, T> {
        unsafe {
            let ptr = self
                .world()
                .event_queue_ptr::<T>()
                .unwrap_or_else(|| crate::events::event_type_not_registered::<T>());
            EventReader::new(&mut *ptr)
        }
    }

    /// F4: build an [`EventReader`] over a PERSISTENT per-system cursor stored in
    /// `cursor` (the system's `SystemParam` state). Created on first call and
    /// reused every frame, so the read position survives across frames /
    /// FixedUpdate catch-up runs (no reset-to-zero ⇒ no duplicate reads). The
    /// only intended caller is `SystemParam for EventReader`.
    ///
    /// # Safety
    /// Same contract as [`event_reader`](Self::event_reader): the scheduler
    /// serializes conflicting event access, so this system has exclusive access
    /// to `T`'s queue for the call.
    #[inline]
    pub(crate) fn event_reader_persistent<T: Send + Sync + 'static>(
        &self,
        cursor: &mut Option<crate::events::EventCursor>,
    ) -> EventReader<'_, T> {
        unsafe {
            let ptr = self
                .world()
                .event_queue_ptr::<T>()
                .unwrap_or_else(|| crate::events::event_type_not_registered::<T>());
            let events = &mut *ptr;
            let c = match *cursor {
                Some(c) => c,
                None => {
                    let c = events.add_reader();
                    *cursor = Some(c);
                    c
                }
            };
            EventReader::from_persistent(events, c)
        }
    }

    /// Build an [`EventReader`] over the running system's PERSISTENT cursor for
    /// `T`, taken from the per-system [`EventCursors`] store installed by the runner
    /// (the AutoSystem adapter) via [`with_event_cursors`](Self::with_event_cursors).
    /// The cursor resumes across runs, so a `system!` event reader does not
    /// re-read on a FixedUpdate catch-up (the AutoSystem analogue of the plain-fn
    /// `EventReader<E>` param's `SystemParam::State` persistence).
    ///
    /// Falls back to a fresh transient cursor when no store is installed (a
    /// directly-built context, not run through the scheduler adapter).
    ///
    /// The ONLY intended caller is the `system!` macro's event-reader parameter,
    /// where event access is declared (`Listen<E>`) and the scheduler forces the
    /// system single-task. `#[doc(hidden)]`: an internal escape, not blessed API.
    #[doc(hidden)]
    #[inline]
    /// # Safety
    /// The running system declared this access - as a parameter, in its `AccessDescriptor`, or in
    /// its `AutoSystem` associated types - so the scheduler runs no conflicting system beside it;
    /// and no other borrow of the same data taken from this context is live while the result is
    /// (two calls would hand out two live `&mut` of one value).
    pub unsafe fn event_reader_persistent_auto<T: Send + Sync + 'static>(&self) -> EventReader<'_, T> {
        match self.event_cursors {
            Some(ptr) => {
                // SAFETY: `ptr` points to the runner-owned `EventCursors` for THIS
                // system, installed via `with_event_cursors` for a single-task
                // system (event readers are forced `stateful` ⇒ no row-split), so
                // no other task aliases it. The `&mut` is transient (the returned
                // reader borrows `&self`, not the store).
                let slot = unsafe { &mut *ptr }.slot_for(self.world(), TypeId::of::<T>());
                self.event_reader_persistent::<T>(slot)
            }
            // No per-system store (direct/non-scheduler context): fresh cursor.
            None => self.event_reader_unchecked::<T>(),
        }
    }

    /// Event-writer access WITHOUT a declared-access check. An `EventWriter`
    /// obtained from `ctx` that the system did NOT declare (`Emit<E>`) races with
    /// other undeclared writers/readers of the same event. Declare it as an
    /// `EventWriter<E>` PARAMETER. The ONLY intended callers are `SystemParam` and the
    /// `system!` macro. `#[doc(hidden)]`: an internal escape, not blessed API.
    #[doc(hidden)]
    #[inline]
    /// # Safety
    /// The running system declared this access - as a parameter, in its `AccessDescriptor`, or in
    /// its `AutoSystem` associated types - so the scheduler runs no conflicting system beside it;
    /// and no other borrow of the same data taken from this context is live while the result is
    /// (two calls would hand out two live `&mut` of one value).
    pub unsafe fn event_writer_unchecked<T: Send + Sync + 'static>(&self) -> EventWriter<'_, T> {
        unsafe {
            let ptr = self
                .world()
                .event_queue_ptr::<T>()
                .unwrap_or_else(|| crate::events::event_type_not_registered::<T>());
            EventWriter::from_ptr(ptr)
        }
    }

    /// The number of live entities in the whole world, not only in this context's sub-worlds.
    #[inline]
    pub fn entity_count(&self) -> usize {
        self.world().entity_count()
    }

    /// Fetch declared parameters via [`SystemParam`](crate::system_param::SystemParam).
    ///
    /// `#[doc(hidden)]` + `_unchecked`: this bypasses the scheduler's access
    /// validation — `P` is fetched whether or not the running system *declared*
    /// it, so `fetch_unchecked::<ResWrite<B>>()` from a system that didn't declare
    /// `B` is an undeclared mutable access (a data race, the class ADR-002 rules out). Sound
    /// only when `P` equals the system's declared params (`Self::Params`), which
    /// the scheduler validated. The blessed path is params-as-access (declared
    /// `SystemParam` arguments); direct `fetch` is the raw mechanism, not API.
    #[doc(hidden)]
    #[inline]
    /// # Safety
    /// `P::access()` is part of the running system's declared access, and nothing else taken from
    /// this context aliases what `P` borrows (see [`SystemParam`](crate::system_param::SystemParam)).
    pub unsafe fn fetch_unchecked<P: crate::system_param::SystemParam>(&self) -> P::Item<'_> {
        P::fetch(self)
    }

    // Iteration only via ctx.query::<Q>().for_each(...)
    // or ctx.query::<Q>().par_for_each(...)
}

// ── Relations API on SystemContext ─────────────────────────────────

impl<'w> SystemContext<'w> {
    /// Query by relation: find all entities with relation `R` to `target` that
    /// also have components `Q`. `Q` only reads, as in [`query`](Self::query): a write
    /// through it would be undeclared access - declare a
    /// `Query<&mut T>` parameter and reach the subjects by id instead.
    #[inline]
    pub fn query_relation<R: crate::relations::RelationKind, Q: WorldQuery + crate::query::ReadOnlyWorldQuery + crate::system_param::WorldQuerySystemAccess>(
        &self,
        _kind: R,
        target: Entity,
    ) -> crate::relations::RelationIter<'_, Q> {
        self.check_query::<Q>();
        self.world().query_relation_since::<R, Q>(target, self.last_run)
    }

    /// Wildcard query: find all entities with any relation of kind `R` that also
    /// have components `Q`. `Q` only reads (see [`query_relation`](Self::query_relation)).
    #[inline]
    pub fn query_wildcard<R: crate::relations::RelationKind, Q: WorldQuery + crate::query::ReadOnlyWorldQuery + crate::system_param::WorldQuerySystemAccess>(
        &self,
        _kind: R,
    ) -> crate::relations::RelationIter<'_, Q> {
        self.check_query::<Q>();
        self.world().query_wildcard_since::<R, Q>(self.last_run)
    }

    /// Subjects pointing at `parent` via relation `R` (see
    /// [`World::targets_of`](crate::world::World::targets_of)).
    #[inline]
    pub fn targets_of<R: crate::relations::RelationKind>(
        &self,
        kind: R,
        parent: Entity,
    ) -> impl Iterator<Item = Entity> + '_ {
        self.world().targets_of(kind, parent)
    }

    /// Check for a relation `R` between `subject` and `target`.
    #[inline]
    pub fn has_relation<R: crate::relations::RelationKind>(
        &self,
        subject: Entity,
        _kind: R,
        target: Entity,
    ) -> bool {
        self.world().has_relation(subject, _kind, target)
    }

    /// Target of the first relation `R` from `subject` (see
    /// [`World::target_of`](crate::world::World::target_of)).
    #[inline]
    pub fn target_of<R: crate::relations::RelationKind>(
        &self,
        subject: Entity,
        kind: R,
    ) -> Option<Entity> {
        self.world().target_of(subject, kind)
    }
}

// ── QueryState — per-system query state (W2-0, Bevy model) ─────

/// Owner of long-lived query state: the list of matching archetypes plus the
/// resolved ComponentIds. Grows INCREMENTALLY (archetypes are append-only); in
/// steady state `query()` is a single counter check — no locks, no hash lookups,
/// no allocations (unlike the global `QueryCache`, which pays key+hash+RwLock+
/// Arc-clone on every call).
///
/// Bound to a specific world by [`World::id`]: applying it to a different world
/// (main vs render vs isolated) transparently rebuilds the state — one world's
/// ComponentIds are not valid in another.
///
/// Carries the same `(D, F)` data/filter split as [`Query`](crate::query::Query);
/// `F` defaults to `()`.
///
/// ```ignore
/// struct ExtractMeshes {
///     q: QueryState<(&Mesh, &GlobalTransform)>,
/// }
/// // in the hot loop:
/// self.q.query(&world).for_each(|e, (mesh, gt)| { ... });
/// ```
pub struct QueryState<D: WorldQuery, F: WorldQuery = ()> {
    world_id: u64,
    ids: crate::query::IdBuf,
    /// Whether every component of the shape was registered at update time.
    /// Until then ids are re-read each call (registration is lazy) and the
    /// archetype scan does not start.
    ids_resolved: bool,
    arch_indices: Vec<usize>,
    seen_arch_count: usize,
    _phantom: std::marker::PhantomData<fn() -> (D, F)>,
}

impl<D: WorldQuery, F: WorldQuery> Default for QueryState<D, F> {
    fn default() -> Self {
        Self::new()
    }
}

impl<D: WorldQuery, F: WorldQuery> QueryState<D, F> {
    /// Empty state; binds to a world on the first [`query`](Self::query).
    pub fn new() -> Self {
        Self {
            world_id: 0,
            ids: crate::query::IdBuf::new(),
            ids_resolved: false,
            arch_indices: Vec::new(),
            seen_arch_count: 0,
            _phantom: std::marker::PhantomData,
        }
    }

    /// Read-only query with change-detection base `world.last_run_tick()` (as
    /// `ctx.query` in systems). Write shapes — [`query_mut`](Self::query_mut).
    #[inline]
    pub fn query<'a>(&'a mut self, world: &'a World) -> crate::query::Query<'a, 'a, D, F>
    where
        D: crate::query::ReadOnlyWorldQuery,
        F: crate::query::ReadOnlyWorldQuery,
    {
        let last_run = world.last_run_tick();
        self.query_with_tick(world, last_run)
    }

    /// Read-only query with an explicit `last_run` base (for `Changed<T>` shapes
    /// with their own frame boundary, e.g. extract systems).
    pub fn query_with_tick<'a>(
        &'a mut self,
        world: &'a World,
        last_run: Tick,
    ) -> crate::query::Query<'a, 'a, D, F>
    where
        D: crate::query::ReadOnlyWorldQuery,
        F: crate::query::ReadOnlyWorldQuery,
    {
        self.update(world);
        crate::query::Query::from_state_parts(world, &self.arch_indices, &self.ids, last_run)
    }

    /// Any-shape query under an exclusive world borrow.
    #[inline]
    pub fn query_mut<'a>(&'a mut self, world: &'a mut World) -> crate::query::Query<'a, 'a, D, F> {
        let last_run = world.last_run_tick();
        self.query_mut_with_tick(world, last_run)
    }

    /// [`query_mut`](Self::query_mut) with an explicit `last_run` base.
    pub fn query_mut_with_tick<'a>(
        &'a mut self,
        world: &'a mut World,
        last_run: Tick,
    ) -> crate::query::Query<'a, 'a, D, F> {
        crate::query::assert_no_self_alias::<(D, F)>(world);
        self.update(world);
        crate::query::Query::from_state_parts(world, &self.arch_indices, &self.ids, last_run)
    }

    /// Any-shape query through the unsafe world escape.
    ///
    /// # Safety
    /// Same contract as [`Query::new_unchecked`](crate::query::Query::new_unchecked).
    pub unsafe fn query_unchecked_with_tick<'a>(
        &'a mut self,
        world: crate::unsafe_world_cell::UnsafeWorldCell<'a>,
        last_run: Tick,
    ) -> crate::query::Query<'a, 'a, D, F> {
        let world = world.world();
        crate::query::assert_no_self_alias::<(D, F)>(world);
        self.update(world);
        crate::query::Query::from_state_parts(world, &self.arch_indices, &self.ids, last_run)
    }

    /// Incremental update for the world: rebuild on world change, resolve ids
    /// lazily (lazy component registration), scan ONLY new archetypes.
    fn update(&mut self, world: &World) {
        if self.world_id != world.world_id {
            self.world_id = world.world_id;
            self.ids = crate::query::IdBuf::new();
            self.ids_resolved = false;
            self.arch_indices.clear();
            self.seen_arch_count = 0;
        }

        if !self.ids_resolved {
            // The INVALID sentinel marks a not-yet-registered component of the
            // shape. It may be legitimate forever (Maybe/Without/dead Or branch),
            // so do not block the scan — re-read ids each call; if the resolution
            // changed (a component was registered later), rescan archetypes from
            // scratch: the matches may have changed.
            let mut fresh = crate::query::IdBuf::new();
            <(D, F)>::fill_ids(world, &mut fresh);
            if fresh != self.ids {
                self.ids = fresh;
                self.arch_indices.clear();
                self.seen_arch_count = 0;
            }
            self.ids_resolved = !self.ids.contains(&ComponentId::INVALID);
        }

        let total = world.archetypes.len();
        if self.seen_arch_count < total {
            for (i, arch) in world.archetypes[self.seen_arch_count..].iter().enumerate() {
                if <(D, F)>::matches_archetype(arch, &self.ids) {
                    self.arch_indices.push(self.seen_arch_count + i);
                }
            }
            self.seen_arch_count = total;
        }
    }
}

// ── Bundle resolution cache ────────────────────────────────────

/// A bundle TYPE resolved against THIS world: which components it contributes, which
/// archetype a spawn of it lands in, and where each of its components sits inside that
/// archetype.
///
/// # Why it exists
///
/// The answer belongs to the bundle TYPE, not to the call — and `spawn` used to re-derive it
/// every time. A four-component spawn paid: four `TypeId` -> `ComponentId` hash lookups
/// (`static_component_ids`), a sort, a hash of the sorted id list (`get_or_create_archetype`),
/// then inside `write_into` FOUR more `TypeId` lookups and four `column_index` scans. Nine hash
/// lookups per spawn to learn something that never changes.
///
/// Measured 2026-08-30 (`--bin relations_shapes`, 100k individual spawns): three extra
/// components cost apex 5313 us against bevy's 1252 us — 4.2x — because bevy resolves a bundle
/// ONCE into a `BundleInfo` and keys it by `TypeId::of::<B>()`. This is the same shape, in our
/// storage model.
///
/// It also removes a real hazard: the same derivation was written out THREE times
/// (`spawn_at`, `spawn_many_inner`, `spawn_bundles_bulk`), each ending in a `filter_map` that
/// would SILENTLY shorten `col_indices` if a column were ever missing — and a short
/// `col_indices` makes the tuple `write_into_batch` slice the wrong sub-range, i.e. write a
/// component into another component's column. One derivation, one place, and a missing column
/// now refuses loudly at registration instead (§0.2a).
///
/// # Why the cached archetype cannot go stale
///
/// A bundle's composition is static (it comes from the TYPE), `ComponentId`s are stable for the
/// life of a world, and archetypes are append-only — `get_or_create_archetype` never removes or
/// renumbers one. So the mapping bundle -> archetype -> columns is fixed from its first use.
pub(crate) struct BundleInfo {
    /// Component ids in the bundle's DECLARATION order — the order every `write_*_into_batch`
    /// traverses. NOT sorted: `cols` must be in traversal order, or a component is written
    /// into the wrong column (UB).
    decl_ids: SmallVec<[ComponentId; 8]>,
    /// The same ids SORTED — the archetype key, and the order added-hooks are queued in.
    sorted_ids: SmallVec<[ComponentId; 8]>,
    /// The archetype a spawn of this bundle lands in (`ArchetypeId::EMPTY` for an empty bundle).
    archetype: ArchetypeId,
    /// Column index inside `archetype` of each id of `decl_ids`, in that same order.
    cols: Vec<usize>,
    /// The bundle's requirements it does not carry itself, transitively (ADR-019): their column in
    /// `archetype` and the write of their default. A spawn writes them into the same row, so a required
    /// component costs no archetype move after the spawn.
    required: SmallVec<[(usize, crate::component::RequiredDefaultFn); 2]>,
}

/// Per-world registry of [`BundleInfo`], keyed by the bundle type.
#[derive(Default)]
pub(crate) struct BundleCache {
    by_type: FxHashMap<TypeId, u32>,
    infos: Vec<BundleInfo>,
    /// The registry's requirement generation the bundles were resolved under: a requirement declared later
    /// changes an archetype a bundle lands in, so the cache is resolved again from scratch.
    requires_generation: u64,
}

impl World {
    /// **The folded requirements of a spawned row** (ADR-019): each requirement the bundle at `slot` does not carry
    /// gets its default written into `row`. `bookkeep` - the single spawn - also pushes the row's ticks and `len`, as
    /// `write_into_batch` does for the bundle's own columns; the bulk spawns set those per column after the loop.
    #[inline]
    pub(crate) fn write_required_defaults(&mut self, slot: usize, archetype_id: ArchetypeId, row: usize, tick: Tick, bookkeep: bool) {
        let n = self.bundles.infos[slot].required.len();
        for i in 0..n {
            let (col_idx, write) = self.bundles.infos[slot].required[i];
            let col = &mut self.archetypes[archetype_id.0 as usize].columns[col_idx];
            // SAFETY: `col_idx` is the requirement's own column in this archetype (resolved with it in
            // `register_bundle`), and `row` is the row being spawned - the column's next.
            unsafe { write(col, row) };
            if bookkeep {
                col.change_ticks.push(TickCell::new(tick));
                col.added_ticks.push(TickCell::new(tick));
                col.max_change_tick.raise(tick);
                col.max_added_tick.raise(tick);
                col.len += 1;
            }
        }
    }

    /// Slot of `B` in the bundle cache, resolving it on first use.
    #[inline]
    fn bundle_slot<B: Bundle>(&mut self) -> usize {
        if self.bundles.requires_generation != self.registry.requires_generation() {
            self.bundles = BundleCache {
                requires_generation: self.registry.requires_generation(),
                ..BundleCache::default()
            };
        }
        match self.bundles.by_type.get(&TypeId::of::<B>()) {
            Some(&slot) => slot as usize,
            None => self.register_bundle::<B>(),
        }
    }

    /// First-use resolution of a bundle type (cold: once per type per world).
    #[cold]
    fn register_bundle<B: Bundle>(&mut self) -> usize {
        let mut decl_ids: SmallVec<[ComponentId; 8]> = SmallVec::new();
        B::static_component_ids(&mut self.registry, &mut decl_ids);
        // ADR-019: the requirements the bundle does not carry, transitively - folded into its archetype.
        let mut required_ids: SmallVec<[(ComponentId, crate::component::RequiredDefaultFn); 2]> = SmallVec::new();
        let mut walk: SmallVec<[ComponentId; 8]> = decl_ids.clone();
        let mut k = 0;
        while k < walk.len() {
            let reqs: SmallVec<[(ComponentId, crate::component::RequiredDefaultFn); 4]> = self
                .registry
                .required_defaults(walk[k])
                .map(|s| s.iter().copied().collect())
                .unwrap_or_default();
            k += 1;
            for (rid, write) in reqs {
                if !decl_ids.contains(&rid) && !required_ids.iter().any(|(id, _)| *id == rid) {
                    required_ids.push((rid, write));
                    walk.push(rid);
                }
            }
        }
        let mut sorted_ids = decl_ids.clone();
        sorted_ids.extend(required_ids.iter().map(|(id, _)| *id));
        sorted_ids.sort_unstable();

        let (archetype, cols) = if sorted_ids.is_empty() {
            (ArchetypeId::EMPTY, Vec::new())
        } else {
            let archetype = self.get_or_create_archetype(&sorted_ids);
            let arch = &self.archetypes[archetype.0 as usize];
            let cols = decl_ids
                .iter()
                .map(|&id| {
                    // Cannot fail: the archetype was just built from exactly these ids, and
                    // `get_or_create_archetype` already rejected duplicates. If it ever did,
                    // silently dropping the entry would misalign every later component's
                    // column — refuse loudly instead (§0.2a).
                    arch.column_index(id).unwrap_or_else(|| {
                        panic!(
                            "bundle `{}` declares component {:?}, absent from the archetype built \
                             from its own composition",
                            std::any::type_name::<B>(),
                            id
                        )
                    })
                })
                .collect();
            (archetype, cols)
        };

        let required = required_ids
            .iter()
            .map(|&(id, write)| {
                let col = self.archetypes[archetype.0 as usize].column_index(id).unwrap_or_else(|| {
                    panic!(
                        "bundle `{}`: required component {:?} absent from the archetype built with it",
                        std::any::type_name::<B>(),
                        id
                    )
                });
                (col, write)
            })
            .collect();
        let slot = self.bundles.infos.len();
        self.bundles.infos.push(BundleInfo {
            decl_ids,
            sorted_ids,
            archetype,
            cols,
            required,
        });
        self.bundles.by_type.insert(TypeId::of::<B>(), slot as u32);
        slot
    }
}

// ── Bundle ─────────────────────────────────────────────────────

/// A set of components spawned together: a tuple of components, or a struct with
/// `#[derive(Bundle)]`.
///
/// `'static` is what lets a bundle be cached by its own type (`BundleCache`); it costs
/// nothing, since `Component: Send + Sync + 'static` already, and it matches the reference
/// (bevy's `Bundle: DynamicBundle + Send + Sync + 'static`).
///
/// # Safety
///
/// The world picks the columns a bundle is written into from what the bundle says about
/// itself, and copies bytes into them unchecked. An implementation must therefore:
///
/// - push in [`static_component_ids`](Self::static_component_ids) the id of every component
///   the `write_*` methods write, in the order they write them, and no other id;
///   [`component_count`](Self::component_count) is the number of those ids;
/// - write each component into the column of its own id, once, as the methods' own safety
///   sections describe;
/// - return `true` from [`needs_drop`](Self::needs_drop) when any of its components needs drop.
///
/// Every component, every tuple of bundles and every `#[derive(Bundle)]` struct meets these;
/// there is rarely a reason to write an implementation by hand.
pub unsafe trait Bundle: Sized + 'static {
    /// The bundle composition in DECLARATION order WITHOUT constructing a value:
    /// derive/tuples know it statically from the types. This removes the
    /// `make_bundle(0)` probe footgun in `spawn_many` (the closure no longer has
    /// to be pure and is not called an extra time for the composition).
    ///
    /// The order is DECLARATION order, NOT sorted: `col_indices` for
    /// `write_into_batch` must be in traversal order (otherwise a write to the
    /// wrong column — UB). The sorted archetype key is given by
    /// [`component_ids`](Self::component_ids).
    fn static_component_ids(
        registry: &mut ComponentRegistry,
        out: &mut SmallVec<[ComponentId; 8]>,
    );

    /// The composition as a SORTED owned `SmallVec` — the archetype key. Delegates
    /// to [`static_component_ids`](Bundle::static_component_ids) + `sort_unstable`.
    ///
    /// ⚠ This DERIVES the composition on every call (one hash lookup per component plus a sort).
    /// No spawn path uses it any more — they read the world's cached resolution instead (see
    /// `BundleCache`). Kept as a public convenience for one-off introspection; never call it in
    /// a loop.
    fn component_ids(&self, registry: &mut ComponentRegistry) -> SmallVec<[ComponentId; 8]> {
        let mut out = SmallVec::new();
        Self::static_component_ids(registry, &mut out);
        out.sort_unstable();
        out
    }

    /// Move the bundle's components into row `row` of archetype `archetype_id`, stamping `tick`
    /// as their added and change tick.
    ///
    /// The world calls it while it spawns. It writes the columns only, not the archetype's
    /// entity list, so it is not a way to spawn.
    ///
    /// # Safety
    ///
    /// `archetype_id` must name an archetype of `world` with a column for every component of the
    /// bundle, and `row` must be the row being appended to those columns: equal to the length
    /// of each of them.
    unsafe fn write_into(self, world: &mut World, archetype_id: ArchetypeId, row: usize, tick: Tick);

    /// The number of components in this Bundle (statically, for splitting
    /// col_indices).
    fn component_count() -> usize;

    /// Batch write of components with precomputed column indices.
    ///
    /// By default calls `write_into`. Overridden for optimization: uses the passed
    /// `col_indices` instead of repeatedly calling `get_or_register` and
    /// `column_index` for each entity.
    ///
    /// # Safety
    ///
    /// As for [`write_into`](Self::write_into), and `col_indices` must hold, for each id of
    /// [`static_component_ids`](Self::static_component_ids) in that order, the index of that
    /// component's column in the archetype.
    unsafe fn write_into_batch(
        self,
        world: &mut World,
        archetype_id: ArchetypeId,
        row: usize,
        tick: Tick,
        _col_indices: &[usize],
    ) {
        // SAFETY: the caller upholds `write_into`'s contract, which this one includes.
        unsafe { self.write_into(world, archetype_id, row, tick) }
    }

    /// Write component data for a batch spawn ([`World::spawn_many`]). OVERRIDDEN
    /// (leaf/tuple/derive) to be data-only: writes ONLY data (without change/added
    /// ticks and without `col.len`), while the caller sets ticks/`len` PER-COLUMN
    /// once per batch (much cheaper than `count×ncols` pushes). The **default**
    /// (for manual `impl Bundle`) is the full `write_into_batch` (data+ticks+len).
    /// The caller is robust to BOTH: it uses the ABSOLUTE target
    /// (`start_row+count`) for `resize`/`len`, so ticks/len already set by the
    /// default are a no-op, and for a data-only override they are filled in.
    /// `tick` is used by the default and ignored by overrides.
    ///
    /// # Safety
    ///
    /// `archetype_id` must name an archetype of `world`, `col_indices` must be as for
    /// [`write_into_batch`](Self::write_into_batch), and each of those columns must have
    /// capacity reserved for `row`. The caller then sets the ticks and the length of the
    /// columns for every row written this way.
    unsafe fn write_data_into_batch(
        self,
        world: &mut World,
        archetype_id: ArchetypeId,
        row: usize,
        tick: Tick,
        col_indices: &[usize],
    ) {
        // SAFETY: the caller upholds `write_into_batch`'s contract, which this one includes.
        unsafe { self.write_into_batch(world, archetype_id, row, tick, col_indices) }
    }

    /// Returns true if at least one component of the Bundle has Drop (needed for
    /// spawn_many).
    ///
    /// For types with Drop, bulk-copy via `copy_nonoverlapping` is unsafe, so a
    /// per-entity loop is used.
    fn needs_drop() -> bool {
        false
    }
}

// ── Blanket impl: any Component is a Bundle (of a single component) ──

unsafe impl<T: Component> Bundle for T {
    #[inline(always)]
    fn component_count() -> usize {
        1
    }

    #[inline(always)]
    fn static_component_ids(
        registry: &mut ComponentRegistry,
        out: &mut SmallVec<[ComponentId; 8]>,
    ) {
        out.push(registry.get_or_register::<T>());
    }

    #[inline(always)]
    unsafe fn write_into(self, world: &mut World, archetype_id: ArchetypeId, row: usize, tick: Tick) {
        let cid = world.registry.get_or_register::<T>();
        if let Some(ci) = world.archetypes[archetype_id.0 as usize].column_index(cid) {
            unsafe {
                let col = &mut world.archetypes[archetype_id.0 as usize].columns[ci];
                debug_assert_eq!(col.item_size, std::mem::size_of::<T>());
                // Grown for a zero-sized type too: its capacity holds no bytes, but it sizes the
                // tick blocks every row needs (`Column::size_blocks`).
                if col.len >= col.capacity {
                    col.grow();
                }
                if std::mem::size_of::<T>() > 0 {
                    let dst = col.get_ptr(row);
                    // The size of `T`, not the column's runtime `item_size`: a length known at
                    // compile time lets the copy fold into a few moves instead of a `memcpy` call.
                    std::ptr::copy_nonoverlapping(
                        &self as *const T as *const u8,
                        dst,
                        std::mem::size_of::<T>(),
                    );
                }
                col.change_ticks.push(TickCell::new(tick));
                col.added_ticks.push(TickCell::new(tick));
                col.max_change_tick.raise(tick);
                col.max_added_tick.raise(tick);
                col.len += 1;
            }
        }
        std::mem::forget(self);
    }

    #[inline(always)]
    unsafe fn write_into_batch(
        self,
        world: &mut World,
        archetype_id: ArchetypeId,
        row: usize,
        tick: Tick,
        col_indices: &[usize],
    ) {
        let col_idx = col_indices[0];
        unsafe {
            let col = &mut world.archetypes[archetype_id.0 as usize].columns[col_idx];
            debug_assert_eq!(col.item_size, std::mem::size_of::<T>());
            // Grown for a zero-sized type too (the tick blocks, see `write_into`).
            if col.len >= col.capacity {
                col.grow();
            }
            if std::mem::size_of::<T>() > 0 {
                let dst = col.get_ptr(row);
                // Static size: see `write_into`.
                std::ptr::copy_nonoverlapping(&self as *const T as *const u8, dst, std::mem::size_of::<T>());
            }
            col.change_ticks.push(TickCell::new(tick));
            col.added_ticks.push(TickCell::new(tick));
            col.max_change_tick.raise(tick);
            col.max_added_tick.raise(tick);
            col.len += 1;
        }
        std::mem::forget(self);
    }

    #[inline(always)]
    unsafe fn write_data_into_batch(
        self,
        world: &mut World,
        archetype_id: ArchetypeId,
        row: usize,
        _tick: Tick,
        col_indices: &[usize],
    ) {
        let col_idx = col_indices[0];
        // SAFETY: capacity is reserved by the caller (`reserve(count)`), `row` is
        // within bounds; ticks/`len` are set by the caller per-column AFTER writing
        // the data of all rows (data-only).
        unsafe {
            let col = &mut world.archetypes[archetype_id.0 as usize].columns[col_idx];
            debug_assert_eq!(col.item_size, std::mem::size_of::<T>());
            if std::mem::size_of::<T>() > 0 {
                let dst = col.get_ptr(row);
                // Static size: see `write_into`.
                std::ptr::copy_nonoverlapping(&self as *const T as *const u8, dst, std::mem::size_of::<T>());
            }
        }
        std::mem::forget(self);
    }

    #[inline(always)]
    fn needs_drop() -> bool {
        std::mem::needs_drop::<T>()
    }
}

// ── Recursive impl_bundle! for Bundle tuples ──
//
// Tuple elements are any Bundle (components, other Bundle structs, tuples).
// The arity count is 12 (like Bevy).

macro_rules! impl_bundle {
    ($($T:ident),+) => {
        #[allow(non_snake_case)]
        unsafe impl<$($T: Bundle),+> Bundle for ($($T,)+) {
            #[inline]
            fn component_count() -> usize {
                0usize $( + $T::component_count() )+
            }

            /// IMPORTANT (batch-spawn correctness): pushes ids in the tuple's
            /// DECLARATION order — the same one in which `write_into_batch`
            /// traverses the components. `component_ids` (the trait default) SORTS
            /// (the archetype key), whereas `col_indices` for `write_into_batch`
            /// MUST be in traversal order, otherwise a component is written to the
            /// wrong column (UB: writing a 64B Matrix4 into a 12B column). See
            /// `spawn_many_inner`/`spawn_bundles_bulk` — they build `col_indices`
            /// from here.
            #[inline]
            fn static_component_ids(
                registry: &mut ComponentRegistry,
                out: &mut SmallVec<[ComponentId; 8]>,
            ) {
                $( $T::static_component_ids(registry, out); )+
            }

            #[inline]
            unsafe fn write_into(
                self,
                world:        &mut World,
                archetype_id: ArchetypeId,
                row:          usize,
                tick:         Tick,
            ) {
                #[allow(non_snake_case)]
                let ($($T,)+) = self;
                // SAFETY: each element writes its own components under this call's contract.
                $( unsafe { $T.write_into(world, archetype_id, row, tick) }; )+
            }

            #[inline]
            unsafe fn write_into_batch(
                self,
                world:        &mut World,
                archetype_id: ArchetypeId,
                row:          usize,
                tick:         Tick,
                col_indices:  &[usize],
            ) {
                #[allow(non_snake_case)]
                let ($($T,)+) = self;
                let mut _offset = 0usize;
                $(
                    let _cnt = $T::component_count();
                    // SAFETY: each element gets the slice of `col_indices` for its own components.
                    unsafe { $T.write_into_batch(world, archetype_id, row, tick, &col_indices[_offset.._offset + _cnt]) };
                    _offset += _cnt;
                )+
            }

            #[inline]
            unsafe fn write_data_into_batch(
                self,
                world:        &mut World,
                archetype_id: ArchetypeId,
                row:          usize,
                tick:         Tick,
                col_indices:  &[usize],
            ) {
                #[allow(non_snake_case)]
                let ($($T,)+) = self;
                let mut _offset = 0usize;
                $(
                    let _cnt = $T::component_count();
                    // SAFETY: as above, for the data-only write.
                    unsafe { $T.write_data_into_batch(world, archetype_id, row, tick, &col_indices[_offset.._offset + _cnt]) };
                    _offset += _cnt;
                )+
            }

            #[inline]
            fn needs_drop() -> bool {
                false $( || $T::needs_drop() )+
            }
        }
    };
}

impl_bundle!(A);
impl_bundle!(A, B);
impl_bundle!(A, B, C);
impl_bundle!(A, B, C, D);
impl_bundle!(A, B, C, D, E);
impl_bundle!(A, B, C, D, E, F);
impl_bundle!(A, B, C, D, E, F, G);
impl_bundle!(A, B, C, D, E, F, G, H);
impl_bundle!(A, B, C, D, E, F, G, H, I);
impl_bundle!(A, B, C, D, E, F, G, H, I, J);
impl_bundle!(A, B, C, D, E, F, G, H, I, J, K);
impl_bundle!(A, B, C, D, E, F, G, H, I, J, K, L);
// ── impl Bundle for () ────────────────────────────────────────

unsafe impl Bundle for () {
    fn component_count() -> usize {
        0
    }

    fn static_component_ids(
        _registry: &mut ComponentRegistry,
        _out: &mut SmallVec<[ComponentId; 8]>,
    ) {
    }

    unsafe fn write_into(self, _world: &mut World, _archetype_id: ArchetypeId, _row: usize, _tick: Tick) {
        // ()
    }

    fn needs_drop() -> bool {
        false
    }
}

// ── Entity accessor ladder (R-4) ───────────────────────────────
//
// Honest names for the three access levels (Bevy-parity ladder):
//   • `EntityRef`      — read-only view over `&World`  (get / relation reads);
//   • `EntityWorldMut` — full mutable access over `&mut World`, INCLUDING
//     structural ops (insert / remove / despawn) + relations + hierarchy sugar.
// (`EntityMut` — component-mutation-only, usable as `QueryData` with disjoint
//  access — is a separate feature, not yet built.)
//
// Obtain them via `World::entity` (read), `World::entity_mut` (full), or the
// checked `get_entity` / `get_entity_mut`.

/// Read-only view over a single entity's components and relations. Obtained via
/// [`World::entity`] / [`World::get_entity`]. For mutation use
/// [`EntityWorldMut`] (via [`World::entity_mut`]).
pub struct EntityRef<'w> {
    world: &'w World,
    entity: Entity,
}

impl<'w> EntityRef<'w> {
    /// Return the entity id.
    pub fn id(&self) -> Entity {
        self.entity
    }

    /// Whether the entity is still alive.
    pub fn is_alive(&self) -> bool {
        self.world.entities.is_alive(self.entity)
    }

    /// Read component `T` (immutable), or `None` if absent.
    pub fn get<T: Component>(&self) -> Option<&T> {
        self.world.get::<T>(self.entity)
    }

    /// Whether this entity has a relation `R` to `target`.
    pub fn has_relation<R: crate::relations::RelationKind>(&self, kind: R, target: Entity) -> bool {
        self.world.has_relation(self.entity, kind, target)
    }

    /// Target of the first relation `R` from this entity (e.g. its parent for
    /// [`ChildOf`](crate::relations::ChildOf)).
    pub fn target_of<R: crate::relations::RelationKind>(&self, kind: R) -> Option<Entity> {
        self.world.target_of(self.entity, kind)
    }

    /// Entities that relate to this one by `R` (e.g. its children for
    /// [`ChildOf`](crate::relations::ChildOf)).
    pub fn targets_of<R: crate::relations::RelationKind>(
        &self,
        kind: R,
    ) -> impl Iterator<Item = Entity> + '_ {
        self.world.targets_of(kind, self.entity)
    }
}

/// Full mutable access to a single entity — structural ops (insert / remove /
/// despawn), component mutation, relations, and hierarchy sugar. Obtained via
/// [`World::entity_mut`] / [`World::get_entity_mut`]. For read-only access use
/// [`EntityRef`] (via [`World::entity`]).
pub struct EntityWorldMut<'w> {
    world: &'w mut World,
    entity: Entity,
}

impl<'w> EntityWorldMut<'w> {
    /// Return the entity id.
    pub fn id(&self) -> Entity {
        self.entity
    }

    /// Check whether the entity is alive.
    pub fn is_alive(&self) -> bool {
        self.world.entities.is_alive(self.entity)
    }

    /// Insert a component into the entity.
    pub fn insert<T: Component>(&mut self, component: T) -> &mut Self {
        self.world.insert(self.entity, component);
        self
    }

    /// Remove a component of type T from the entity.
    pub fn remove<T: Component>(&mut self) -> bool {
        self.world.remove::<T>(self.entity)
    }

    /// Despawn the entity.
    pub fn despawn(&mut self) -> bool {
        self.world.despawn(self.entity)
    }

    /// Read component T.
    pub fn get<T: Component>(&self) -> Option<&T> {
        self.world.get::<T>(self.entity)
    }

    /// Read component T mutably (lazy change-detection — [`Mut<T>`](crate::query::Mut)).
    pub fn get_mut<T: Component>(&mut self) -> Option<crate::query::Mut<'_, T>> {
        self.world.get_mut::<T>(self.entity)
    }

    /// Add a relation between this entity and target.
    pub fn add_relation<R: crate::relations::RelationKind>(
        &mut self,
        kind: R,
        target: Entity,
    ) -> &mut Self {
        self.world.add_relation(self.entity, kind, target);
        self
    }

    /// Remove a relation.
    pub fn remove_relation<R: crate::relations::RelationKind>(
        &mut self,
        kind: R,
        target: Entity,
    ) -> &mut Self {
        self.world.remove_relation(self.entity, kind, target);
        self
    }

    /// Check for a relation.
    pub fn has_relation<R: crate::relations::RelationKind>(&self, kind: R, target: Entity) -> bool {
        self.world.has_relation(self.entity, kind, target)
    }

    // ── Hierarchy sugar (immediate mirror of EntityCommands) ──────
    //
    // `EntityWorldMut` holds `&mut World`, so these apply the `ChildOf` relation
    // immediately (no deferral). Same semantics as the deferred
    // `EntityCommands::{set_parent,add_child,…}` — first-class relations UX in
    // both the immediate and command paths (§1.9 gap: sugar was Commands-only).

    /// Make this entity a child of `parent` (immediate [`ChildOf`](crate::relations::ChildOf)
    /// relation). Immediate mirror of
    /// [`EntityCommands::set_parent`](crate::commands::EntityCommands::set_parent).
    pub fn set_parent(&mut self, parent: Entity) -> &mut Self {
        self.world
            .add_relation(self.entity, crate::relations::ChildOf, parent);
        self
    }

    /// Adopt an EXISTING `child` (immediate `ChildOf` child → self). Mirror of
    /// [`EntityCommands::add_child`](crate::commands::EntityCommands::add_child).
    pub fn add_child(&mut self, child: Entity) -> &mut Self {
        self.world
            .add_relation(child, crate::relations::ChildOf, self.entity);
        self
    }

    /// Adopt a set of existing entities as children (see [`add_child`](Self::add_child)).
    pub fn add_children(&mut self, children: &[Entity]) -> &mut Self {
        for &child in children {
            self.world
                .add_relation(child, crate::relations::ChildOf, self.entity);
        }
        self
    }

    /// Detach this entity from its parent (drop its `ChildOf` relation), if any.
    /// Mirror of [`EntityCommands::remove_parent`](crate::commands::EntityCommands::remove_parent).
    pub fn remove_parent(&mut self) -> &mut Self {
        let entity = self.entity;
        if let Some(parent) = self.world.target_of(entity, crate::relations::ChildOf) {
            self.world
                .remove_relation(entity, crate::relations::ChildOf, parent);
        }
        self
    }

    /// Detach ALL children of this entity (drop their `ChildOf` → self) without
    /// despawning them. Mirror of
    /// [`EntityCommands::clear_children`](crate::commands::EntityCommands::clear_children).
    pub fn clear_children(&mut self) -> &mut Self {
        let parent = self.entity;
        let kids: Vec<Entity> = self
            .world
            .targets_of(crate::relations::ChildOf, parent)
            .collect();
        for child in kids {
            self.world
                .remove_relation(child, crate::relations::ChildOf, parent);
        }
        self
    }

    /// Spawn children of this entity declaratively (immediate mirror of
    /// [`EntityCommands::with_children`](crate::commands::EntityCommands::with_children)).
    /// Each `c.spawn(...)` immediately gets a
    /// [`ChildOf`](crate::relations::ChildOf) → this entity relation; nesting is
    /// arbitrary (a child's [`EntityWorldMut`] also has `with_children`).
    pub fn with_children(&mut self, f: impl FnOnce(&mut WorldChildSpawner)) -> &mut Self {
        let parent = self.entity;
        let mut spawner = WorldChildSpawner {
            world: &mut *self.world,
            parent,
        };
        f(&mut spawner);
        self
    }
}

/// Immediate child-spawner for [`EntityWorldMut::with_children`]. Each
/// [`spawn`](WorldChildSpawner::spawn) attaches a `ChildOf` → parent relation.
pub struct WorldChildSpawner<'w> {
    world: &'w mut World,
    parent: Entity,
}

impl WorldChildSpawner<'_> {
    /// Spawn a child (a `ChildOf` → parent relation is attached automatically).
    /// Returns the child's [`EntityWorldMut`] — nest another `with_children` on it.
    pub fn spawn<B: Bundle>(&mut self, bundle: B) -> EntityWorldMut<'_> {
        let child = self.world.spawn(bundle);
        self.world
            .add_relation(child, crate::relations::ChildOf, self.parent);
        EntityWorldMut {
            world: self.world,
            entity: child,
        }
    }
}

impl World {
    /// Read-only accessor for `entity` (see [`EntityRef`]). Does not check that
    /// the entity is alive — reads on a stale id return `None`. For a checked
    /// lookup use [`get_entity`](World::get_entity); for mutation use
    /// [`entity_mut`](World::entity_mut).
    pub fn entity(&self, entity: Entity) -> EntityRef<'_> {
        EntityRef {
            world: self,
            entity,
        }
    }

    /// Full mutable accessor for `entity` (see [`EntityWorldMut`]). For a checked
    /// lookup use [`get_entity_mut`](World::get_entity_mut).
    pub fn entity_mut(&mut self, entity: Entity) -> EntityWorldMut<'_> {
        EntityWorldMut {
            world: self,
            entity,
        }
    }

    /// Read-only accessor, or `None` if the entity is not alive.
    pub fn get_entity(&self, entity: Entity) -> Option<EntityRef<'_>> {
        self.entities
            .is_alive(entity)
            .then_some(EntityRef { world: self, entity })
    }

    /// Full mutable accessor, or `None` if the entity is not alive.
    pub fn get_entity_mut(&mut self, entity: Entity) -> Option<EntityWorldMut<'_>> {
        self.entities
            .is_alive(entity)
            .then_some(EntityWorldMut { world: self, entity })
    }
}

// ── Scripting API ──────────────────────────────────────────────────────────
//
// Public accessors for apex-scripting.
// Separated from the main impl World to make clear: this is external API,
// not the world's internal logic.

impl World {
    /// Access to the entity allocator — for obtaining an Entity by index.
    ///
    /// Used by `despawn()` from Rhai scripts.
    #[inline]
    pub fn entity_allocator(&self) -> &crate::entity::EntityAllocator {
        &self.entities
    }

    /// The index (into `archetypes()`) of the archetype currently holding `entity`,
    /// or `None` if the entity is dead. Archetypes are append-only and never
    /// reindexed, so this index is a **stable structural identity**: it changes iff
    /// the entity gains or loses a component (an archetype move). A reflection
    /// consumer caching per-entity data pairs it with a change tick
    /// (`DynItem::changed_since`) to detect both structural and value edits. O(1).
    #[inline]
    pub fn entity_archetype_index(&self, entity: Entity) -> Option<usize> {
        self.entities.get_location(entity).map(|loc| loc.archetype_id.0 as usize)
    }

    /// Get the ComponentId by the type's string name.
    ///
    /// Used by `apex-scripting` to resolve names from scripts. The search is
    /// linear (O(N) over the number of registered components), but is called only
    /// at engine initialization — not in the hot path.
    pub fn component_id_by_name(&self, name: &str) -> Option<crate::component::ComponentId> {
        self.registry
            .iter()
            .find(|info| info.name == name)
            .map(|i| i.id)
    }

    // ── EntityTemplate API ────────────────────────────────────────

    /// Register a named entity template.
    pub fn register_template(
        &mut self,
        name: &str,
        template: impl crate::template::EntityTemplate + 'static,
    ) {
        self.templates.register(name, template);
    }

    /// Create an entity from a registered template with parameters.
    ///
    /// If the template returns `Some(parent)` from
    /// [`EntityTemplate::parent()`](crate::template::EntityTemplate::parent),
    /// then after spawn `ChildOf(parent)` is set automatically. The counterpart to
    /// [`spawn_template`](Self::spawn_template) (default parameters), following the
    /// `_with` canon (see `docs/CONVENTIONS.md`).
    pub fn spawn_template_with(
        &mut self,
        name: &str,
        params: &crate::template::TemplateParams,
    ) -> Option<crate::entity::Entity> {
        // Clone the Arc and release the registry borrow — now `&mut World` is free
        // for `spawn`, and the template survives even its own re-registration (B4).
        let template = self.templates.get_arc(name)?;
        let entity = template.spawn(self, params);
        if let Some(parent) = template.parent() {
            self.add_relation(entity, crate::relations::ChildOf, parent);
        }
        Some(entity)
    }

    /// Create an entity from a template with default parameters.
    pub fn spawn_template(&mut self, name: &str) -> Option<crate::entity::Entity> {
        self.spawn_template_with(name, &crate::template::TemplateParams::new())
    }

    /// Whether a template is registered under `name`.
    pub fn has_template(&self, name: &str) -> bool {
        self.templates.has(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A system's event cursors keep one group per LIVE world: a host that forks world after
    /// world (an editor pressing Play again and again) must not grow every reader's store, nor
    /// make it scan the groups of worlds that are gone.
    #[test]
    fn event_cursors_drop_the_groups_of_worlds_that_are_gone() {
        struct Beep;
        let reads = [(TypeId::of::<Beep>(), "Beep")];
        let mut doc = World::new();
        doc.add_event::<Beep>();
        let mut cursors = EventCursors::default();
        cursors.declare(&mut doc, &reads);
        for _ in 0..5 {
            let mut play = World::new();
            play.add_event::<Beep>();
            cursors.declare(&mut play, &reads);
            assert_eq!(play.events::<Beep>().reader_count(), 1, "the play world seats the reader");
        }
        assert_eq!(cursors.worlds.len(), 2, "the document and the last play world, no more");
        cursors.declare(&mut doc, &reads);
        assert_eq!(doc.events::<Beep>().reader_count(), 1, "coming back reuses the document's seat");
        let released = cursors.take_all();
        assert_eq!(released.len(), 1, "a gone world's cursor is not handed back");
        assert!(released.iter().all(|r| r.release_in(&mut doc)));
        assert_eq!(doc.events::<Beep>().reader_count(), 0);
    }

    /// **A reflective door hands the caller's context to the component's serde** (apex-engine
    /// TD-467; the defect was found by an editor user, who lost a texture off a fog volume).
    ///
    /// A component whose document form is a REFERENCE — an asset path where the live value holds a
    /// handle — can only be read and written through a context that knows how to name and resolve
    /// it. `component_json` / `set_component_json` / `apply_component_json` used to hard-code
    /// `NoContext`, so such a component could not survive them: it read back with an emptied
    /// reference, and the write stored that emptiness into the live world.
    ///
    /// `apply_component_json` is the one that destroys work, because it is the only door that
    /// READS and WRITES in one gesture: a partial says nothing about the fields it does not name,
    /// so an emptied reference in the base survives the merge and lands in the world. This test
    /// walks that gesture, which is the gesture the editor user actually made.
    #[test]
    fn a_reflective_door_carries_the_callers_serde_context() {
        use crate::component::{ComponentSerdeFns, NoContext, SerdeContext};
        use std::any::Any;

        // A context that can name references; without it the component has nothing to write.
        struct Names;
        impl SerdeContext for Names {
            fn as_any(&self) -> &dyn Any {
                self
            }
            fn as_any_mut(&mut self) -> &mut dyn Any {
                self
            }
        }

        // The shape of every asset-holding component: a live id that MEANS something only through
        // the context. Serialised without one there is no honest answer, so it writes `null`
        // exactly as the engine's own bridges did before they learned to refuse — this test is
        // about the DOOR, so the component keeps the lenient behaviour and the door is what must
        // stop losing the value.
        // A manual `impl Component` (the derive macro is not in scope inside the core's own
        // tests, and a lazily-registered component is the wasm shape anyway — TD-25).
        #[derive(Debug, PartialEq)]
        struct Ref {
            id: Option<u64>,
            other: i32,
        }
        impl Component for Ref {}

        let fns = ComponentSerdeFns {
            serialize_fn: |ptr, ctx| {
                let r = unsafe { &*(ptr as *const Ref) };
                let named = ctx.as_any().downcast_ref::<Names>().is_some();
                let id = if named { r.id } else { None };
                serde_json::to_vec(&serde_json::json!({ "id": id, "other": r.other }))
                    .map_err(|e| crate::component::ComponentSerdeError::SerializationFailed(e.to_string()))
            },
            deserialize_fn: |bytes, ctx| {
                let v: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| {
                    crate::component::ComponentSerdeError::DeserializationFailed(e.to_string())
                })?;
                let named = ctx.as_any().downcast_ref::<Names>().is_some();
                let r = Ref {
                    id: if named { v["id"].as_u64() } else { None },
                    other: v["other"].as_i64().unwrap_or(0) as i32,
                };
                let size = std::mem::size_of::<Ref>();
                let mut buf = vec![0u8; size];
                unsafe {
                    std::ptr::copy_nonoverlapping(&r as *const Ref as *const u8, buf.as_mut_ptr(), size);
                }
                Ok(buf)
            },
            format: "json",
        };

        let mut w = World::default();
        w.register_component_serde_with::<Ref>(fns);
        let e = w.spawn((Ref { id: Some(7), other: 1 },));

        // 1. THE CONTROL — through a context that can name it, the reference is there.
        let mut names = Names;
        let read = w.component_json_with(e, "Ref", &mut names).unwrap().unwrap();
        assert_eq!(read["id"], 7, "the control: with a context the reference reads");

        // 2. THE DEFECT — a partial edit that says nothing about the reference must not eat it.
        //    Before the door carried the context this wrote `id: null` into the live world: read
        //    blind (id → null), merged (a partial does not mention id), written back (id → None).
        w.apply_component_json_with(e, "Ref", &serde_json::json!({ "other": 42 }), &mut names)
            .unwrap();
        assert_eq!(
            w.get::<Ref>(e).unwrap(),
            &Ref { id: Some(7), other: 42 },
            "a partial edit must change what it names and nothing else"
        );

        // 3. …AND THE CONTEXT-FREE DOOR IS STILL THERE, still correct for what it is for: a type
        //    that references nothing loses nothing through it. Shown on this same component to
        //    make the boundary explicit — blind, the reference is what does not survive, and that
        //    is precisely why a caller holding assets must pass its context.
        let mut none = NoContext;
        let blind = w.component_json_with(e, "Ref", &mut none).unwrap().unwrap();
        assert_eq!(blind["other"], 42, "the fields that need no context read blind");
        assert!(blind["id"].is_null(), "and the reference is the part a blind read cannot answer");
    }

    #[derive(Debug, PartialEq)]
    struct Score(u32);

    // ── BundleCache: the resolved layout belongs to ONE world ──

    // Declared WITHOUT `#[derive(Component)]` on purpose: a derived component is pre-registered
    // in every world by the distributed-slice registrar, in slice order, so two worlds would
    // always agree on its id and the divergence this test needs could not happen. A manual impl
    // is registered lazily, on first use — which is also the wasm behaviour for every component
    // (TD-25), so this is not an artificial shape.
    #[derive(Clone, Copy, PartialEq, Debug)]
    struct Narrow(u32);
    impl Component for Narrow {}
    #[derive(Clone, Copy, PartialEq, Debug)]
    struct Widest(u64);
    impl Component for Widest {}

    /// A bundle's resolved column layout is a fact about a bundle type IN A WORLD, never about
    /// the type alone: two worlds can assign different `ComponentId`s to the same components and
    /// therefore order the archetype's columns differently. Here the two worlds are made to
    /// disagree (each registers a different component first) and then spawn the SAME bundle
    /// type. A layout cached across worlds — or one that assumed columns follow DECLARATION
    /// order rather than id order — would write each field into the other's column, and the
    /// read-backs below would come apart.
    #[test]
    fn bundle_layout_is_resolved_per_world_not_per_type() {
        let mut narrow_first = World::new();
        narrow_first.spawn((Narrow(1),)); // Narrow takes the lower id here
        let a = narrow_first.spawn((Narrow(7), Widest(9)));

        let mut widest_first = World::new();
        widest_first.spawn((Widest(1),)); // ... and the higher id there
        let b = widest_first.spawn((Narrow(7), Widest(9)));

        // The premise of the test: the two worlds really did diverge. If this ever stops
        // holding, the assertions below pass for a reason that has nothing to do with the cache.
        let (n1, w1) = (
            narrow_first.registry.register::<Narrow>(),
            narrow_first.registry.register::<Widest>(),
        );
        let (n2, w2) = (
            widest_first.registry.register::<Narrow>(),
            widest_first.registry.register::<Widest>(),
        );
        assert!(
            (n1 < w1) != (n2 < w2),
            "the two worlds must order these components differently for this test to mean \
             anything (got {n1:?}/{w1:?} and {n2:?}/{w2:?})"
        );

        for (world, entity, label) in [
            (&narrow_first, a, "narrow registered first"),
            (&widest_first, b, "widest registered first"),
        ] {
            assert_eq!(
                world.get::<Narrow>(entity).copied(),
                Some(Narrow(7)),
                "{label}: narrow field read back from the wrong column"
            );
            assert_eq!(
                world.get::<Widest>(entity).copied(),
                Some(Widest(9)),
                "{label}: wide field read back from the wrong column"
            );
        }
    }

    /// `spawn` and `spawn_many` now read the SAME cached layout instead of each deriving its
    /// own. They must land in one archetype and write the same fields to the same columns —
    /// otherwise one of the two paths is quietly writing into the other's columns.
    #[test]
    fn spawn_and_spawn_many_share_one_layout() {
        let mut world = World::new();
        let single = world.spawn((Narrow(3), Widest(4)));
        let batch = world.spawn_many(2, |i| (Narrow(10 + i as u32), Widest(20 + i as u64)));

        let arch = |w: &World, e: Entity| w.entities.get_location(e).map(|l| l.archetype_id);
        assert_eq!(
            arch(&world, single),
            arch(&world, batch[0]),
            "one bundle type must resolve to one archetype on both spawn paths"
        );
        assert_eq!(world.get::<Narrow>(single).copied(), Some(Narrow(3)));
        assert_eq!(world.get::<Widest>(single).copied(), Some(Widest(4)));
        for (i, &e) in batch.iter().enumerate() {
            assert_eq!(world.get::<Narrow>(e).copied(), Some(Narrow(10 + i as u32)));
            assert_eq!(world.get::<Widest>(e).copied(), Some(Widest(20 + i as u64)));
        }
    }

    // ── RT-1: resource change ticks ────────────────────────────

    #[test]
    fn resource_change_tick_lifecycle() {
        let mut world = World::new();
        assert_eq!(world.resource_changed_tick::<Score>(), None, "absent = None");

        world.insert_resource(Score(1));
        let inserted_at = world.resource_changed_tick::<Score>().expect("stamped on insert");
        assert_eq!(inserted_at, world.current_tick());

        // A frame boundary later the stale tick is NOT newer than last_run.
        world.advance_change_tick();
        let last_run = world.last_run_tick();
        assert!(
            !world.resource_changed_tick::<Score>().expect("present").is_newer_than(last_run),
            "no mutation this frame — not 'changed'"
        );

        // A write through the exclusive world stamps (lazily, on deref_mut).
        world.resource_mut::<Score>().0 = 2;
        assert!(
            world.resource_changed_tick::<Score>().expect("present").is_newer_than(last_run),
            "mutation this frame — 'changed'"
        );
    }

    /// PE-C6: `World::resource_mut` is LAZY — acquisition alone stamps nothing,
    /// `set_if_neq` with an equal value stays quiet, a real write stamps.
    #[test]
    fn resource_mut_acquisition_is_not_a_change() {
        let mut world = World::new();
        world.insert_resource(Score(1));
        world.tick();
        let base = world.resource_changed_tick::<Score>().unwrap();

        // Acquisition + shared read: no stamp.
        {
            let r = world.resource_mut::<Score>();
            assert_eq!(r.0, 1);
        }
        assert_eq!(world.resource_changed_tick::<Score>(), Some(base));

        // set_if_neq with the same value: no stamp.
        world.tick();
        assert!(!world.resource_mut::<Score>().set_if_neq(Score(1)));
        assert_eq!(world.resource_changed_tick::<Score>(), Some(base));

        // A differing value writes and stamps.
        assert!(world.resource_mut::<Score>().set_if_neq(Score(2)));
        let stamped = world.resource_changed_tick::<Score>().unwrap();
        assert!(stamped.is_newer_than(base));
        assert_eq!(world.resource::<Score>().0, 2);
    }

    /// **A loan is not a change** (`insert_resource_with_tick`): a bracket that takes a resource
    /// out of the world and puts the same value back must leave the tick where it found it, or
    /// every reader gated on that tick rebuilds because somebody LOOKED.
    ///
    /// The second half is what keeps the door honest: put the value back at the current tick --
    /// what a borrower that actually wrote owes its readers -- and the change is seen.
    #[test]
    fn a_resource_put_back_as_a_loan_does_not_look_changed() {
        let mut world = World::new();
        world.insert_resource(Score(1));
        world.tick();
        world.tick();
        let taken_at = world.resource_changed_tick::<Score>().expect("stamped on insert");
        assert!(
            taken_at != world.current_tick(),
            "the frames above must move the clock away from the insert, or this stand cannot tell a preserved tick from a fresh one"
        );

        let borrowed = world.remove_resource::<Score>().expect("taken out");
        assert_eq!(world.resource_changed_tick::<Score>(), None, "out of the world while lent");
        world.insert_resource_with_tick(borrowed, taken_at);
        assert_eq!(
            world.resource_changed_tick::<Score>(),
            Some(taken_at),
            "the loan came back as it left -- nobody wrote, so nothing changed"
        );

        // And a borrower that DID write puts it back at the current tick, where it is seen.
        let mut written = world.remove_resource::<Score>().expect("taken out");
        written.0 = 2;
        world.insert_resource(written);
        assert_eq!(
            world.resource_changed_tick::<Score>(),
            Some(world.current_tick()),
            "a write through the loan is a change like any other"
        );
    }

    #[test]
    fn shared_resource_read_does_not_change_tick() {
        let mut world = World::new();
        world.insert_resource(Score(7));
        world.advance_change_tick();
        let last_run = world.last_run_tick();
        let _ = world.resource::<Score>();
        let _ = world.try_resource::<Score>();
        assert!(
            !world.resource_changed_tick::<Score>().expect("present").is_newer_than(last_run)
        );
    }

    // ── RT-1: manual component tick access ─────────────────────

    #[test]
    fn component_tick_manual_change_detection() {
        struct Hp(u32);
        impl crate::component::Component for Hp {}
        struct Unrelated(#[allow(dead_code)] u32);
        impl crate::component::Component for Unrelated {}

        let mut world = World::new();
        world.register_component::<Unrelated>();
        let e = world.spawn((Hp(10),));
        let dead = world.spawn((Hp(1),));
        world.despawn(dead);

        assert!(world.component_tick_of::<Hp>(e).is_some());
        assert_eq!(world.component_tick_of::<Hp>(dead), None, "dead entity = None");
        assert_eq!(world.component_tick_of::<Unrelated>(e), None, "missing component = None");

        world.advance_change_tick();
        let last_run = world.last_run_tick();
        assert!(
            !world.component_tick_of::<Hp>(e).expect("present").is_newer_than(last_run),
            "untouched row is not 'changed'"
        );
        world.get_mut::<Hp>(e).expect("alive").0 = 11;
        assert!(
            world.component_tick_of::<Hp>(e).expect("present").is_newer_than(last_run),
            "get_mut write stamps the row tick"
        );
    }

    // ── RT-2: resource JSON reflection through the world ───────

    #[test]
    fn resource_json_by_name_roundtrip() {
        #[derive(serde::Serialize)]
        struct Inventory {
            gold: u32,
        }
        let mut world = World::new();
        world.register_resource_reflect::<Inventory>();
        assert!(world.resource_json_by_name("Inventory").is_none(), "not inserted yet");
        world.insert_resource(Inventory { gold: 250 });
        let json = world
            .resource_json_by_name("Inventory")
            .expect("present")
            .expect("serializes");
        assert_eq!(json.pointer("/gold").and_then(|v| v.as_u64()), Some(250));
        assert!(world.resource_changed_tick_by_name("Inventory").is_some());
        assert!(world.resource_json_by_name("Unknown").is_none());
    }

    /// A type registered with binary fns (for compact saves) is still read and written by name:
    /// a plain registration gives every format, and the JSON doors take the text pair, not the
    /// pair the registration named. They used to take the latter and refuse the type.
    #[test]
    fn a_type_registered_binary_is_read_and_written_by_name() {
        #[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
        struct Gold(u32);
        impl crate::component::Component for Gold {}

        let mut world = World::new();
        world.register_component_serde::<Gold>();
        let name = std::any::type_name::<Gold>();
        let e = world.spawn((Gold(7),));
        assert_eq!(world.component_json(e, name).unwrap(), Some(serde_json::json!(7)));
        world.set_component_json(e, name, &serde_json::json!(9)).unwrap();
        assert_eq!(world.get::<Gold>(e), Some(&Gold(9)));
        world.apply_component_json(e, name, &serde_json::json!(11)).unwrap();
        assert_eq!(world.get::<Gold>(e), Some(&Gold(11)));
    }

    // ── W2-3: tick-wrap clamp ──────────────────────────────────

    #[test]
    fn check_change_ticks_clamps_stale_rows() {
        use crate::query::Changed;

        struct P(#[allow(dead_code)] f32);
        impl crate::component::Component for P {}

        let mut world = World::new();
        let _e = world.spawn((P(0.0),)); // the row's change-tick = current tick

        // Simulate long uptime: jumps < 2³¹ with a clamp between them — in total
        // far past the overflow period.
        for _ in 0..4 {
            world.current_tick.0 = world.current_tick.0.wrapping_add(1 << 30);
            world.check_change_ticks();
        }

        // last_run is "yesterday": the row is very old and must NOT be Changed.
        let last_run = Tick(world.current_tick.0.wrapping_sub(2));
        let changed = crate::query::Query::<(Changed<P>, &P)>::new_with_tick(&world, last_run)
            .iter()
            .count();
        assert_eq!(changed, 0, "the clamp kept the row as 'unchanged for a long time'");

        // Control: WITHOUT the clamp the same scenario produces a false Changed.
        let mut world2 = World::new();
        let _e2 = world2.spawn((P(0.0),));
        world2.current_tick.0 = world2.current_tick.0.wrapping_add(1 << 31).wrapping_add(8);
        let last_run2 = Tick(world2.current_tick.0.wrapping_sub(2));
        let false_changed =
            crate::query::Query::<(Changed<P>, &P)>::new_with_tick(&world2, last_run2)
                .iter()
                .count();
        assert_eq!(false_changed, 1, "sanity: without the clamp, wrap gives a false Changed");
    }

    // ── R-4: entity accessor ladder + immediate hierarchy sugar ──────

    #[test]
    fn entity_accessor_ladder_and_hierarchy_sugar() {
        use crate::relations::ChildOf;

        struct Tag(u32);
        impl crate::component::Component for Tag {}

        let mut world = World::new();
        let parent = world.spawn((Tag(0),));
        let c1 = world.spawn((Tag(1),));
        let c2 = world.spawn((Tag(2),));

        // entity_mut(): full mutable — immediate hierarchy sugar.
        world.entity_mut(parent).add_child(c1);
        world.entity_mut(parent).add_children(&[c2]);

        // entity(): read-only — relation navigation + component read.
        assert_eq!(world.entity(parent).targets_of(ChildOf).count(), 2);
        assert_eq!(world.entity(c1).target_of(ChildOf), Some(parent));
        assert!(world.entity(c1).has_relation(ChildOf, parent));
        assert_eq!(world.entity(c1).get::<Tag>().unwrap().0, 1);

        // set_parent re-links c1 to a fresh parent p2.
        let p2 = world.spawn((Tag(9),));
        world.entity_mut(c1).set_parent(p2);
        assert_eq!(world.entity(c1).target_of(ChildOf), Some(p2));

        // remove_parent detaches.
        world.entity_mut(c1).remove_parent();
        assert_eq!(world.entity(c1).target_of(ChildOf), None);

        // clear_children drops all of parent's remaining children (c2).
        world.entity_mut(parent).clear_children();
        assert_eq!(world.entity(parent).targets_of(ChildOf).count(), 0);

        // with_children: immediate declarative spawn with nesting.
        let root = world.spawn((Tag(100),));
        world.entity_mut(root).with_children(|c| {
            c.spawn((Tag(101),));
            c.spawn((Tag(102),)).with_children(|gc| {
                gc.spawn((Tag(103),));
            });
        });
        let root_kids: Vec<Entity> = world.entity(root).targets_of(ChildOf).collect();
        assert_eq!(root_kids.len(), 2, "with_children spawned 2 direct children");
        // The nested grandchild exists under the second child.
        let mid = root_kids
            .iter()
            .copied()
            .find(|&e| world.entity(e).get::<Tag>().unwrap().0 == 102)
            .unwrap();
        assert_eq!(world.entity(mid).targets_of(ChildOf).count(), 1, "grandchild nested");

        // Checked accessors: None on a despawned id.
        let dead = world.spawn((Tag(7),));
        world.despawn(dead);
        assert!(world.get_entity(dead).is_none());
        assert!(world.get_entity_mut(dead).is_none());
        assert!(world.get_entity(root).is_some());
    }

    /// A6 regression: a panic in `make_bundle(i)` mid `spawn_many` must roll the
    /// archetype back to a consistent state — `entities.len() == col.len` — not
    /// leave ghost entity rows over uninitialized column memory. Pre-fix the loop
    /// pushed one entity per iteration but bumped `col.len` only after the loop,
    /// so a mid-loop panic left `entities.len() > col.len` and later queries read
    /// uninitialized rows.
    #[test]
    fn spawn_many_panic_rolls_back_batch() {

        #[derive(Debug)]
        struct P(#[allow(dead_code)] u32);
        impl crate::component::Component for P {}

        let mut world = World::new();
        world.spawn((P(1),));
        world.spawn((P(2),));
        let before = crate::query::Query::<&P>::new(&world).iter().count();
        assert_eq!(before, 2);

        // `make_bundle` panics on the 4th element, after rows 0..3 were pushed.
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            world.spawn_many(5, |i| {
                if i == 3 {
                    panic!("boom at {i}");
                }
                (P(100 + i as u32),)
            });
        }));
        assert!(res.is_err(), "the make_bundle panic must propagate");

        // The partial batch was rolled back — the archetype is consistent again.
        let after = crate::query::Query::<&P>::new(&world).iter().count();
        assert_eq!(after, before, "partial spawn_many batch rolled back on panic");

        // The world remains fully usable after the rollback.
        world.spawn((P(9),));
        let n = crate::query::Query::<&P>::new(&world).iter().count();
        assert_eq!(n, 3);
    }

    // ── W2-0: QueryState ───────────────────────────────────────

    #[test]
    fn query_state_incremental_and_reusable() {

        struct P(f32);
        impl crate::component::Component for P {}
        struct Tag;
        impl crate::component::Component for Tag {}

        let mut world = World::new();
        world.spawn((P(1.0),));

        let mut state = QueryState::<&P>::new();
        assert_eq!(state.query(&world).iter().count(), 1);

        // A new archetype AFTER the first query — the state is extended by the tail.
        world.spawn((P(2.0), Tag));
        assert_eq!(state.query(&world).iter().count(), 2);

        // A repeat call with no changes — a pure hit (nothing is rescanned).
        assert_eq!(state.query(&world).iter().count(), 2);
        let mut sum = 0.0;
        state.query(&world).for_each(|_, p| sum += p.0);
        assert_eq!(sum, 3.0);
    }

    #[test]
    fn query_state_rebinds_to_other_world() {

        struct P(#[allow(dead_code)] f32);
        impl crate::component::Component for P {}

        let mut a = World::new();
        let mut b = World::new();
        a.spawn((P(0.0),));
        b.spawn((P(0.0),));
        b.spawn((P(0.0),));

        let mut state = QueryState::<&P>::new();
        assert_eq!(state.query(&a).iter().count(), 1);
        assert_eq!(state.query(&b).iter().count(), 2, "the state rebound to world B");
        assert_eq!(state.query(&a).iter().count(), 1, "and back to A");
    }

    #[test]
    fn query_state_resolves_late_registered_component() {

        struct Late(#[allow(dead_code)] u32);
        impl crate::component::Component for Late {}

        let mut world = World::new();
        let mut state = QueryState::<&Late>::new();
        // The component is not yet registered — the query is empty but does not panic.
        assert_eq!(state.query(&world).iter().count(), 0);

        world.spawn((Late(7),));
        assert_eq!(state.query(&world).iter().count(), 1, "ids resolved after registration");
    }

    #[test]
    fn query_state_hands_every_element_of_a_shape_its_own_column() {
        // A `Query` made from a `QueryState` borrows the state's component ids rather than copying
        // them. Every element of the shape must still read the column of its own id - writing and
        // reading, in either order of the shape, through `get`, and after a component of the shape
        // is registered late (the state then replaces its ids, and the borrow must see the new
        // ones). Equal-sized components, so a crossed id reads a wrong value, not a wrong size.
        use crate::query::With;

        struct A(u32);
        impl crate::component::Component for A {}
        struct B(u32);
        impl crate::component::Component for B {}
        struct Mark;
        impl crate::component::Component for Mark {}
        struct Late(u32);
        impl crate::component::Component for Late {}

        let mut world = World::new();
        let marked: Vec<Entity> = (0..4u32).map(|i| world.spawn((A(i), B(100 + i), Mark))).collect();
        world.spawn((A(50), B(150)));

        let mut write = QueryState::<(&A, &mut B), With<Mark>>::new();
        let mut visited = Vec::new();
        write.query_mut(&mut world).for_each_mut(|entity, (a, mut b)| {
            assert_eq!(b.0, 100 + a.0, "B is read from the row of A");
            assert_eq!(entity, marked[a.0 as usize], "the entity is the row's own");
            b.0 += 1000;
            visited.push(a.0);
        });
        visited.sort_unstable();
        assert_eq!(visited, vec![0, 1, 2, 3], "With<Mark> keeps the unmarked row out");

        let mut read = QueryState::<(&B, &A)>::new();
        let mut pairs: Vec<(u32, u32)> = read.query(&world).iter().map(|(b, a)| (b.0, a.0)).collect();
        pairs.sort_unstable();
        assert_eq!(pairs, vec![(150, 50), (1100, 0), (1101, 1), (1102, 2), (1103, 3)]);
        let q = read.query(&world);
        let (b, a) = q.get(marked[2]).expect("a matching entity");
        assert_eq!((b.0, a.0), (1102, 2));

        let mut late = QueryState::<(&A, &Late)>::new();
        assert_eq!(late.query(&world).iter().count(), 0, "Late is not registered yet");
        world.spawn((A(7), Late(70)));
        let got: Vec<(u32, u32)> = late.query(&world).iter().map(|(a, l)| (a.0, l.0)).collect();
        assert_eq!(got, vec![(7, 70)], "the ids replaced after registration are the ones read");
    }

    #[test]
    fn query_state_changed_with_explicit_tick() {
        use crate::query::Changed;

        struct P(f32);
        impl crate::component::Component for P {}

        let mut world = World::new();
        let target = world.spawn((P(0.0),));
        let _other = world.spawn((P(0.0),));

        world.tick();
        let last_run = world.current_tick();
        world.tick();

        if let Some(mut p) = world.get_mut::<P>(target) {
            p.0 = 1.0;
        }

        let mut state = QueryState::<(Entity, Changed<P>, &P)>::new();
        let hits: Vec<_> = state
            .query_with_tick(&world, last_run)
            .iter()
            .map(|(e, _, _)| e)
            .collect();
        assert_eq!(hits, vec![target]);
    }

    #[test]
    fn system_context_try_resource_some() {
        let mut world = World::new();
        world.insert_resource(Score(42));
        // SAFETY: the test holds the only reference to `world`; nothing conflicts.
        let sw = unsafe { crate::sub_world::SubWorld::new(&world, &[]) };
        let ctx = SystemContext::from_sub_world(&sw);

        let res = ctx.try_resource::<Score>();
        assert!(res.is_some());
        assert_eq!(*res.unwrap(), Score(42));
    }

    #[test]
    fn system_context_try_resource_none() {
        let world = World::new();
        // SAFETY: the test holds the only reference to `world`; nothing conflicts.
        let sw = unsafe { crate::sub_world::SubWorld::new(&world, &[]) };
        let ctx = SystemContext::from_sub_world(&sw);

        assert!(ctx.try_resource::<Score>().is_none());
    }

    #[test]
    fn system_context_try_resource_mut_some() {
        let mut world = World::new();
        world.insert_resource(Score(10));
        // SAFETY: the test holds the only reference to `world`; nothing conflicts.
        let sw = unsafe { crate::sub_world::SubWorld::new(&world, &[]) };
        let ctx = SystemContext::from_sub_world(&sw);

        // SAFETY: a test-built context over a world nothing else borrows.
        let res_mut = unsafe { ctx.try_resource_mut_unchecked::<Score>() };
        assert!(res_mut.is_some());
        assert_eq!(*res_mut.unwrap(), Score(10));
    }

    #[test]
    fn system_context_try_resource_mut_none() {
        let world = World::new();
        // SAFETY: the test holds the only reference to `world`; nothing conflicts.
        let sw = unsafe { crate::sub_world::SubWorld::new(&world, &[]) };
        let ctx = SystemContext::from_sub_world(&sw);

        // SAFETY: a test-built context over a world nothing else borrows.
        assert!(unsafe { ctx.try_resource_mut_unchecked::<Score>() }.is_none());
    }

    #[test]
    fn adaptive_chunk_size_small_world() {
        let cfg = ChunkConfig::default();
        // entity_count < min_per_thread * threads → serial fallback (one chunk = entity_count)
        assert_eq!(adaptive_chunk_size(50, 8, &cfg), 50); // 50 < 16*8=128 → serial
        assert_eq!(adaptive_chunk_size(50, 4, &cfg), 50); // 50 < 16*4=64 → serial
        assert_eq!(adaptive_chunk_size(1, 8, &cfg), 1); // 1 < 128 → serial
        assert_eq!(adaptive_chunk_size(99, 8, &cfg), 99); // 99 < 128 → serial
    }

    #[test]
    fn adaptive_chunk_size_medium_world() {
        let cfg = ChunkConfig::default();
        // entity_count >= threshold → ceil(ec / threads), clamped to [dynamic_min_chunk=64, max]
        assert_eq!(adaptive_chunk_size(200, 8, &cfg), 64); // ceil(200/8)=25 < 64 → 64
        assert_eq!(adaptive_chunk_size(500, 8, &cfg), 64); // ceil(500/8)=63 < 64 → 64
        assert_eq!(adaptive_chunk_size(100, 8, &cfg), 100); // 100 < 128 → serial
    }

    #[test]
    fn adaptive_chunk_size_large_world() {
        let cfg = ChunkConfig::default();
        // task_multiplier=2.0 → targets=ceil(8*2)=16 → ceil(1000/16)=63 → clamp(63,64,65536)=64
        assert_eq!(adaptive_chunk_size(1000, 8, &cfg), 64);
        // targets=16 → ceil(10000/16)=625
        assert_eq!(adaptive_chunk_size(10000, 8, &cfg), 625);
    }

    #[test]
    fn adaptive_chunk_size_single_thread() {
        let cfg = ChunkConfig::default();
        // single thread → targets=1 (multiplier only for n>1)
        assert_eq!(adaptive_chunk_size(50, 1, &cfg), 50);
        assert_eq!(adaptive_chunk_size(200, 1, &cfg), 200);
        assert_eq!(adaptive_chunk_size(1000, 1, &cfg), 1000);
    }

    #[test]
    fn adaptive_chunk_size_max_cap() {
        let cfg = ChunkConfig::default();
        // single thread → targets=1 → ceil(131072/1)=131072 → cap 65536
        assert_eq!(
            adaptive_chunk_size(DEFAULT_MAX_CHUNK_SIZE * 2, 1, &cfg),
            DEFAULT_MAX_CHUNK_SIZE
        );
        // 8 threads → targets=16 → ceil(131072/16)=8192, within bounds
        assert_eq!(
            adaptive_chunk_size(DEFAULT_MAX_CHUNK_SIZE * 2, 8, &cfg),
            8192
        );
    }

    #[test]
    fn adaptive_chunk_size_transition_points() {
        let cfg = ChunkConfig::default();
        // 99 < 128 (16*8) → serial
        assert_eq!(adaptive_chunk_size(99, 8, &cfg), 99);
        // 100 < 128 → serial
        assert_eq!(adaptive_chunk_size(100, 8, &cfg), 100);
        // 999 >= 128 → targets=ceil(8*2.0)=16 → ceil(999/16)=63 → clamp(63,64,65536)=64
        assert_eq!(adaptive_chunk_size(999, 8, &cfg), 64);
        // 1000 >= 128 → targets=16 → ceil(1000/16)=63 → clamp=64
        assert_eq!(adaptive_chunk_size(1000, 8, &cfg), 64);
    }

    #[test]
    fn chunk_config_no_serial_fallback() {
        let cfg = ChunkConfig {
            min_entities_per_thread: 16,
            dynamic_min_chunk: 1,
            max_chunk_size: 4096,
            auto_serial_fallback: false,
            task_multiplier: 1.0,
            ..Default::default()
        };
        // auto_serial_fallback = false → always split into threads chunks
        // multiplier=1.0 → targets=8 → ceil(50/8)=7
        assert_eq!(adaptive_chunk_size(50, 8, &cfg), 7);
        // ceil(1/8) = 1
        assert_eq!(adaptive_chunk_size(1, 8, &cfg), 1);
    }

    #[test]
    fn chunk_config_custom_thresholds() {
        let cfg = ChunkConfig {
            min_entities_per_thread: 8,
            dynamic_min_chunk: 1,
            max_chunk_size: 8192,
            auto_serial_fallback: true,
            task_multiplier: 1.0,
            ..Default::default()
        };
        // 8 * 8 = 64 threshold
        assert_eq!(adaptive_chunk_size(50, 8, &cfg), 50); // 50 < 64 → serial
        assert_eq!(adaptive_chunk_size(100, 8, &cfg), 13); // 100 >= 64 → ceil(100/8)=13
    }

    // ── Bundle composition tests ─────────────────────────────────

    #[derive(Debug, PartialEq)]
    struct Pos {
        x: f32,
        y: f32,
    }
    impl crate::component::Component for Pos {}

    #[derive(Debug, PartialEq)]
    struct Vel {
        x: f32,
        y: f32,
    }
    impl crate::component::Component for Vel {}

    #[derive(Debug, PartialEq)]
    struct Hp(f32);
    impl crate::component::Component for Hp {}

    #[derive(Debug, PartialEq)]
    struct Armor(f32);
    impl crate::component::Component for Armor {}

    #[derive(Debug, PartialEq)]
    struct Team(u8);
    impl crate::component::Component for Team {}

    /// TD-1: `Query::iter()` must not skip the first archetype.
    #[test]
    fn cached_query_iter_does_not_skip_first_archetype() {

        // One archetype (only Pos).
        let mut world = World::new();
        let a = world.spawn((Pos { x: 1.0, y: 0.0 },));
        let b = world.spawn((Pos { x: 2.0, y: 0.0 },));
        let got: Vec<_> = world
            .query_changed::<(Entity, &Pos)>(Tick::ZERO)
            .iter()
            .map(|(e, _)| e)
            .collect();
        assert_eq!(got.len(), 2, "iter() must return BOTH entities (not skip the first)");
        assert!(got.contains(&a) && got.contains(&b));

        // Several archetypes: (Pos) and (Pos, Vel).
        let c = world.spawn((Pos { x: 3.0, y: 0.0 }, Vel { x: 0.0, y: 0.0 }));
        let got2: Vec<_> = world
            .query_changed::<(Entity, &Pos)>(Tick::ZERO)
            .iter()
            .map(|(e, _)| e)
            .collect();
        assert_eq!(got2.len(), 3, "iter() must cover all archetypes, including the first");
        assert!(got2.contains(&a) && got2.contains(&b) && got2.contains(&c));

        // for_each and iter produce the same set.
        let mut fe = 0usize;
        world.query_changed::<&Pos>(Tick::ZERO).for_each(|_, _| fe += 1);
        assert_eq!(fe, got2.len(), "for_each and iter must be consistent");
    }

    /// CR-M2: `(&A, &B)` and `(&A, Without<B>)` have the same
    /// fill_ids — the cache entries must NOT poison each other.
    #[test]
    fn cached_query_without_does_not_share_entry_with_read() {
        use crate::query::Without;

        let mut world = World::new();
        let _both = world.spawn((Pos { x: 1.0, y: 0.0 }, Vel { x: 0.0, y: 0.0 }));
        let only_pos = world.spawn((Pos { x: 2.0, y: 0.0 },));

        // First warm the cache with the shape (Read, Read)…
        let with_vel = world.query::<(&Pos, &Vel)>().len();
        assert_eq!(with_vel, 1);

        // …then (Read, Without) must see ITS OWN archetype list.
        let mut seen = Vec::new();
        world
            .query::<(&Pos, Without<Vel>)>()
            .for_each(|e, _| seen.push(e));
        assert_eq!(seen, vec![only_pos], "the Without shape must not share a cache entry with the Read shape");
    }

    /// CR-M2: a cache entry is incrementally extended with archetypes created
    /// AFTER the list was first built.
    #[test]
    fn cached_query_picks_up_new_archetypes() {

        let mut world = World::new();
        world.spawn((Pos { x: 1.0, y: 0.0 },));
        assert_eq!(world.query::<&Pos>().len(), 1);

        // A new archetype (Pos, Vel) after warming the cache.
        world.spawn((Pos { x: 2.0, y: 0.0 }, Vel { x: 0.0, y: 0.0 }));
        assert_eq!(world.query::<&Pos>().len(), 2);
    }

    /// CR-M2: an entity that moved into an EMPTIED archetype is not lost by the
    /// cache (empty archetypes stay in the lists; insert/remove do not reset the
    /// cache).
    #[test]
    fn cached_query_sees_entity_in_repopulated_archetype() {

        let mut world = World::new();
        let e = world.spawn((Pos { x: 1.0, y: 0.0 }, Vel { x: 3.0, y: 0.0 }));
        assert_eq!(world.query::<(&Pos, &Vel)>().len(), 1);

        // The (Pos, Vel) archetype empties…
        world.remove::<Vel>(e);
        assert_eq!(world.query::<(&Pos, &Vel)>().len(), 0);

        // …and fills up again — the cached list must see it.
        world.insert(e, Vel { x: 4.0, y: 0.0 });
        let mut seen = Vec::new();
        world
            .query::<(&Pos, &Vel)>()
            .for_each(|ent, _| seen.push(ent));
        assert_eq!(seen, vec![e]);
    }

    /// CR-M2 (C-4): on a world with >128 archetypes, Query::new takes candidates
    /// from component_arch_index by the RAREST required component.
    #[test]
    fn query_new_candidates_from_rarest_component_on_large_world() {
        use crate::query::{Query, With};

        struct F0;
        struct F1;
        struct F2;
        struct F3;
        struct F4;
        struct F5;
        struct F6;
        struct F7;
        struct Rare(#[allow(dead_code)] u32);
        impl crate::component::Component for F0 {}
        impl crate::component::Component for F1 {}
        impl crate::component::Component for F2 {}
        impl crate::component::Component for F3 {}
        impl crate::component::Component for F4 {}
        impl crate::component::Component for F5 {}
        impl crate::component::Component for F6 {}
        impl crate::component::Component for F7 {}
        impl crate::component::Component for Rare {}

        let mut world = World::new();
        let mut rare_holder = None;
        // 200 unique compositions → >128 archetypes (the candidate path).
        for i in 0..200u32 {
            let e = world.spawn((Pos { x: i as f32, y: 0.0 },));
            if i & 1 != 0 { world.insert(e, F0); }
            if i & 2 != 0 { world.insert(e, F1); }
            if i & 4 != 0 { world.insert(e, F2); }
            if i & 8 != 0 { world.insert(e, F3); }
            if i & 16 != 0 { world.insert(e, F4); }
            if i & 32 != 0 { world.insert(e, F5); }
            if i & 64 != 0 { world.insert(e, F6); }
            if i & 128 != 0 { world.insert(e, F7); }
            if i == 137 {
                world.insert(e, Rare(7));
                rare_holder = Some(e);
            }
        }
        assert!(world.archetype_count() > 128, "the test needs the candidate path");

        // Rare component: candidates = 1 archetype, the result is correct.
        let got: Vec<_> = Query::<(Entity, &Pos, &Rare)>::new(&world)
            .iter()
            .map(|(e, _, _)| e)
            .collect();
        assert_eq!(got, vec![rare_holder.unwrap()]);

        // The With shape via the same path.
        let cnt = Query::<(&Pos, With<Rare>)>::new(&world).iter().count();
        assert_eq!(cnt, 1);

        // A wide query on the same world — all 200 rows are present.
        let all = Query::<&Pos>::new(&world).iter().count();
        assert_eq!(all, 200);
    }

    // Nested Bundle — manual implementation (proc-macros do not work inside apex-core)
    struct PlayerBase {
        pos: Pos,
        hp: Hp,
    }

    unsafe impl crate::Bundle for PlayerBase {
        fn component_count() -> usize {
            2
        }

        fn static_component_ids(
            registry: &mut crate::ComponentRegistry,
            out: &mut SmallVec<[crate::ComponentId; 8]>,
        ) {
            <Pos as crate::Bundle>::static_component_ids(registry, out);
            <Hp as crate::Bundle>::static_component_ids(registry, out);
        }

        unsafe fn write_into(
            self,
            world: &mut crate::World,
            archetype_id: crate::ArchetypeId,
            row: usize,
            tick: crate::Tick,
        ) {
            crate::Bundle::write_into(self.pos, world, archetype_id, row, tick);
            crate::Bundle::write_into(self.hp, world, archetype_id, row, tick);
        }

        fn needs_drop() -> bool {
            false || <Pos as crate::Bundle>::needs_drop() || <Hp as crate::Bundle>::needs_drop()
        }
    }

    struct ArmedPlayer {
        base: PlayerBase,
        weapon: Vel,
        armor: Armor,
    }

    unsafe impl crate::Bundle for ArmedPlayer {
        fn component_count() -> usize {
            4
        }

        fn static_component_ids(
            registry: &mut crate::ComponentRegistry,
            out: &mut SmallVec<[crate::ComponentId; 8]>,
        ) {
            <PlayerBase as crate::Bundle>::static_component_ids(registry, out);
            <Vel as crate::Bundle>::static_component_ids(registry, out);
            <Armor as crate::Bundle>::static_component_ids(registry, out);
        }

        unsafe fn write_into(
            self,
            world: &mut crate::World,
            archetype_id: crate::ArchetypeId,
            row: usize,
            tick: crate::Tick,
        ) {
            crate::Bundle::write_into(self.base, world, archetype_id, row, tick);
            crate::Bundle::write_into(self.weapon, world, archetype_id, row, tick);
            crate::Bundle::write_into(self.armor, world, archetype_id, row, tick);
        }

        fn needs_drop() -> bool {
            false
                || <PlayerBase as crate::Bundle>::needs_drop()
                || <Vel as crate::Bundle>::needs_drop()
                || <Armor as crate::Bundle>::needs_drop()
        }
    }

    #[test]
    fn bundle_nested_struct_spawn() {
        let mut world = World::new();
        let e = world.spawn(ArmedPlayer {
            base: PlayerBase {
                pos: Pos { x: 10.0, y: 20.0 },
                hp: Hp(100.0),
            },
            weapon: Vel { x: 1.0, y: 0.5 },
            armor: Armor(50.0),
        });

        // All components are present
        assert_eq!(world.get::<Pos>(e), Some(&Pos { x: 10.0, y: 20.0 }));
        assert_eq!(world.get::<Hp>(e), Some(&Hp(100.0)));
        assert_eq!(world.get::<Vel>(e), Some(&Vel { x: 1.0, y: 0.5 }));
        assert_eq!(world.get::<Armor>(e), Some(&Armor(50.0)));
        assert!(world.get::<Team>(e).is_none());
    }

    #[test]
    fn bundle_tuple_of_bundles_spawn() {
        let mut world = World::new();
        let e = world.spawn((
            PlayerBase {
                pos: Pos { x: 1.0, y: 2.0 },
                hp: Hp(75.0),
            },
            Vel { x: 3.0, y: 4.0 },
            Team(1),
        ));

        // A tuple of a Bundle struct + components works
        assert_eq!(world.get::<Pos>(e), Some(&Pos { x: 1.0, y: 2.0 }));
        assert_eq!(world.get::<Hp>(e), Some(&Hp(75.0)));
        assert_eq!(world.get::<Vel>(e), Some(&Vel { x: 3.0, y: 4.0 }));
        assert_eq!(world.get::<Team>(e), Some(&Team(1)));
        assert!(world.get::<Armor>(e).is_none());
    }

    #[test]
    fn bundle_single_component_direct_spawn() {
        let mut world = World::new();
        // Component directly in spawn (blanket impl<T: Component> Bundle for T)
        let e = world.spawn(Pos { x: 5.0, y: 6.0 });
        assert_eq!(world.get::<Pos>(e), Some(&Pos { x: 5.0, y: 6.0 }));
    }

    #[test]
    fn bundle_mixed_tuple_of_components_and_bundles() {
        let mut world = World::new();
        // Mix: single components + a Bundle struct + one more component (without
        // duplicate components between the tuple and the nested Bundle).
        let e = world.spawn((
            PlayerBase {
                pos: Pos { x: 7.0, y: 8.0 },
                hp: Hp(80.0),
            },
            Armor(30.0),
            Team(2),
        ));

        assert_eq!(world.get::<Pos>(e), Some(&Pos { x: 7.0, y: 8.0 }));
        assert_eq!(world.get::<Hp>(e), Some(&Hp(80.0)));
        assert_eq!(world.get::<Armor>(e), Some(&Armor(30.0)));
        assert_eq!(world.get::<Team>(e), Some(&Team(2)));
    }

    /// A1: a component appearing both in the tuple AND inside a nested Bundle is
    /// a duplicate — the old behavior silently built a phantom second column that
    /// dropped through a null pointer on despawn. It must be rejected loudly.
    #[test]
    #[should_panic(expected = "duplicate component")]
    fn bundle_duplicate_across_tuple_and_nested_bundle_panics() {
        let mut world = World::new();
        let _ = world.spawn((
            Hp(200.0), // <- also inside PlayerBase below
            PlayerBase {
                pos: Pos { x: 7.0, y: 8.0 },
                hp: Hp(80.0),
            },
            Armor(30.0),
        ));
    }

    #[test]
    fn bundle_spawn_many_with_bundle_struct() {
        let mut world = World::new();
        // spawn_many works with nested Bundle (bulk-copy when needs_drop() == false)
        let entities = world.spawn_many(10, |_| ArmedPlayer {
            base: PlayerBase {
                pos: Pos { x: 50.0, y: 50.0 },
                hp: Hp(100.0),
            },
            weapon: Vel { x: 0.1, y: 0.0 },
            armor: Armor(10.0),
        });

        assert_eq!(entities.len(), 10);
        // Check via direct get, not via query
        for &e in &entities {
            assert!(world.get::<Pos>(e).is_some(), "Entity {:?} missing Pos", e);
            assert!(world.get::<Hp>(e).is_some(), "Entity {:?} missing Hp", e);
            assert!(world.get::<Vel>(e).is_some(), "Entity {:?} missing Vel", e);
            assert!(
                world.get::<Armor>(e).is_some(),
                "Entity {:?} missing Armor",
                e
            );
        }
    }

    /// Regression: `spawn_many`/bulk-path must write components to the COLUMN BY
    /// THEIR ID, not positionally in declaration order. The bug (before the
    /// col_indices fix): `col_indices` was built from SORTED ids, but
    /// `write_into_batch` consumed them in DECLARATION order ⇒ when "declaration
    /// order ≠ id order" a component was written to the wrong column (UB: 64B into
    /// a 1B column, data corruption — manifested as a heavy_compute regression).
    /// Here the declaration order (Big, Small) is the REVERSE of the id order
    /// (Small registered first ⇒ smaller id).
    #[test]
    fn spawn_many_writes_components_by_id_not_declaration_position() {
        #[derive(Clone, Copy, PartialEq, Debug)]
        struct BigComp([u64; 8]); // 64 bytes
        impl Component for BigComp {}
        #[derive(Clone, Copy, PartialEq, Debug)]
        struct SmallComp(u8); // 1 byte
        impl Component for SmallComp {}

        let mut world = World::new();
        // Small BEFORE Big ⇒ id(Small) < id(Big). The bundle declaration order is the REVERSE.
        world.register_component::<SmallComp>();
        world.register_component::<BigComp>();

        let entities = world.spawn_many(256, |i| (BigComp([i as u64; 8]), SmallComp(0xAB)));
        assert_eq!(entities.len(), 256);

        for (i, &e) in entities.iter().enumerate() {
            let big = world.get::<BigComp>(e).expect("BigComp present");
            let small = world.get::<SmallComp>(e).expect("SmallComp present");
            assert_eq!(
                big.0, [i as u64; 8],
                "BigComp entity[{i}] corrupted — component written to the wrong column (col_indices order)"
            );
            assert_eq!(small.0, 0xAB, "SmallComp entity[{i}] corrupted");
        }
    }

    #[test]
    fn bundle_spawn_batch_heterogeneous_bundles() {
        let mut world = World::new();
        // Different spawn approaches in one test
        let boss = world.spawn(ArmedPlayer {
            base: PlayerBase {
                pos: Pos { x: 1.0, y: 1.0 },
                hp: Hp(50.0),
            },
            weapon: Vel { x: 0.0, y: 0.0 },
            armor: Armor(10.0),
        });
        let minion = world.spawn((Pos { x: 2.0, y: 2.0 }, Hp(25.0), Team(3)));
        let empty = world.spawn(());

        assert!(world.has_component::<Pos>(boss));
        assert_eq!(world.get::<Armor>(boss), Some(&Armor(10.0)));
        assert!(world.has_component::<Pos>(minion));
        assert_eq!(world.get::<Team>(minion), Some(&Team(3)));
        assert!(!world.has_component::<Pos>(empty));
    }
}

// ── W3-1: hooks/observers + Added/Removed ──────────────────────

#[cfg(test)]
mod hooks_and_added_tests {
    use super::*;
    use crate::query::{Added, Changed, Query};

    #[derive(Debug, PartialEq)]
    struct Hp(u32);
    impl Component for Hp {}

    #[derive(Debug, PartialEq)]
    struct Armor(u32);
    impl Component for Armor {}

    /// Log of hook calls (a resource — the subscriber's state lives in resources).
    #[derive(Default)]
    struct HookLog {
        added: Vec<Entity>,
        removed: Vec<Entity>,
        removed_alive: Vec<bool>,
        rel_added: Vec<(Entity, Entity)>,
        rel_removed: Vec<(Entity, Entity)>,
        rel_reordered: Vec<(Entity, Entity)>,
        markers: Vec<u32>,
    }

    fn log_world() -> World {
        let mut w = World::new();
        w.insert_resource(HookLog::default());
        w
    }

    // ── Added<T> ───────────────────────────────────────────────

    #[test]
    fn added_detects_fresh_spawn_and_expires_next_frame() {
        let mut world = World::new();
        world.spawn((Hp(1),));

        let lr = world.last_run_tick();
        let n = Query::<(Added<Hp>, &Hp)>::new_with_tick(&world, lr)
            .iter()
            .count();
        assert_eq!(n, 1, "a fresh spawn is visible to Added<T>");

        world.advance_change_tick();
        let lr = world.last_run_tick();
        let n = Query::<(Added<Hp>, &Hp)>::new_with_tick(&world, lr)
            .iter()
            .count();
        assert_eq!(n, 0, "on the next frame Added<T> expires");
    }

    #[test]
    fn added_survives_archetype_move_and_not_retriggered() {
        let mut world = World::new();
        let e = world.spawn((Hp(1),));
        world.advance_change_tick();
        let lr = world.last_run_tick();

        // insert Armor moves the entity into a new archetype: Added<Armor> — yes,
        // Added<Hp> — NO (the added-tick survived the move).
        world.insert(e, Armor(5));
        let added_armor = Query::<(Added<Armor>, &Armor)>::new_with_tick(&world, lr)
            .iter()
            .count();
        let added_hp = Query::<(Added<Hp>, &Hp)>::new_with_tick(&world, lr)
            .iter()
            .count();
        assert_eq!(added_armor, 1);
        assert_eq!(added_hp, 0, "an archetype move does not 'update' Added");
    }

    #[test]
    fn reinsert_existing_is_changed_but_not_added() {
        let mut world = World::new();
        let e = world.spawn((Hp(1),));
        world.advance_change_tick();
        let lr = world.last_run_tick();

        world.insert(e, Hp(2)); // replace of an existing one
        let added = Query::<(Added<Hp>, &Hp)>::new_with_tick(&world, lr)
            .iter()
            .count();
        let changed = Query::<(Changed<Hp>, &Hp)>::new_with_tick(&world, lr)
            .iter()
            .count();
        assert_eq!(added, 0, "replace does not re-trigger Added (like Bevy)");
        assert_eq!(changed, 1, "replace marks Changed");
        assert_eq!(world.get::<Hp>(e), Some(&Hp(2)));
    }

    #[test]
    fn added_alignment_survives_swap_remove() {
        let mut world = World::new();
        let e0 = world.spawn((Hp(0),));
        let _e1 = world.spawn((Hp(1),));
        let _e2 = world.spawn((Hp(2),));
        world.advance_change_tick();
        let lr = world.last_run_tick();

        let e3 = world.spawn((Hp(3),)); // the only "fresh" one
        world.despawn(e0); // swap_remove: e3 moves to row 0

        let fresh: Vec<Entity> = Query::<(Entity, Added<Hp>, &Hp)>::new_with_tick(&world, lr)
            .iter()
            .map(|(e, _, _)| e)
            .collect();
        assert_eq!(
            fresh,
            vec![e3],
            "swap_remove preserves added-tick alignment"
        );
    }

    // ── on_add / on_remove ─────────────────────────────────────

    #[test]
    fn on_add_fires_for_spawn_insert_and_commands_burst() {
        let mut world = log_world();
        world.on_add::<Hp>(|w, e| w.resource_mut::<HookLog>().added.push(e));

        let a = world.spawn((Hp(1),)); // spawn
        let b = world.spawn((Armor(0),));
        world.insert(b, Hp(2)); // insert (archetype move)

        // Commands burst → insert_parts (the batch path W2-1).
        let c = world.spawn((Armor(0),));
        let mut cmds = Commands::new();
        cmds.insert(c, Hp(3));
        cmds.insert(c, Armor(1)); // replace — NOT on_add
        cmds.apply(&mut world);

        assert_eq!(world.resource::<HookLog>().added, vec![a, b, c]);
    }

    #[test]
    fn on_add_fires_for_spawn_many() {
        let mut world = log_world();
        world.on_add::<Hp>(|w, e| w.resource_mut::<HookLog>().added.push(e));
        let spawned = world.spawn_many(3, |i| (Hp(i as u32),));
        assert_eq!(world.resource::<HookLog>().added, spawned);
    }

    /// A7: a panic in a user hook must not leave dispatch permanently disabled —
    /// the guard resets the flag and clears the queue on unwind, so later hooks
    /// still fire.
    #[test]
    fn panicking_hook_does_not_permanently_disable_dispatch() {
        let mut world = log_world();
        world.on_add::<Hp>(|_w, _e| panic!("boom in hook"));
        world.on_add::<Armor>(|w, e| w.resource_mut::<HookLog>().added.push(e));

        // Spawning Hp fires the panicking hook.
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            world.spawn((Hp(1),));
        }));
        assert!(res.is_err(), "the on_add hook panicked");
        assert!(
            !world.hook_dispatch_active,
            "dispatch flag must be reset after the panic (A7)"
        );

        // A later hook must still fire — dispatch is not permanently disabled.
        let a = world.spawn((Armor(0),));
        assert_eq!(
            world.resource::<HookLog>().added,
            vec![a],
            "hooks must still work after a prior hook panicked"
        );
    }

    #[test]
    fn on_add_hook_can_do_structural_changes() {
        // The hook pulls in Armor for everyone who got Hp (a precursor to required
        // components D2-4). The nested insert goes through the same queue.
        let mut world = World::new();
        world.on_add::<Hp>(|w, e| {
            if !w.has_component::<Armor>(e) {
                w.insert(e, Armor(100));
            }
        });
        let e = world.spawn((Hp(1),));
        assert_eq!(world.get::<Armor>(e), Some(&Armor(100)));
        assert_eq!(world.get::<Hp>(e), Some(&Hp(1)));
    }

    #[test]
    fn on_remove_fires_for_remove_and_despawn_before_the_value_goes() {
        let mut world = log_world();
        world.on_remove::<Hp>(|w, e| {
            let alive = w.is_alive(e);
            let value = w.get::<Hp>(e).map(|hp| hp.0);
            let mut log = w.resource_mut::<HookLog>();
            log.removed.push(e);
            log.removed_alive.push(alive);
            log.markers.extend(value);
        });

        let a = world.spawn((Hp(1),));
        world.remove::<Hp>(a);
        let b = world.spawn((Hp(2),));
        world.despawn(b);

        let log = world.resource::<HookLog>();
        assert_eq!(log.removed, vec![a, b]);
        assert_eq!(log.removed_alive, vec![true, true], "a despawned entity is alive in its hooks");
        assert_eq!(log.markers, vec![1, 2], "the hook reads the value it is losing");
        assert!(!world.has_component::<Hp>(a) && !world.is_alive(b));
    }

    #[test]
    fn on_remove_fires_for_cascade_despawn() {
        let mut world = log_world();
        world.on_remove::<Hp>(|w, e| w.resource_mut::<HookLog>().removed.push(e));

        let parent = world.spawn((Armor(0),));
        let child = world.spawn((Hp(1),));
        world.add_relation(child, crate::relations::ChildOf, parent);

        world.despawn(parent); // the cascade removes child
        assert!(!world.is_alive(child));
        assert_eq!(world.resource::<HookLog>().removed, vec![child]);
    }

    #[test]
    #[should_panic(expected = "is already registered")]
    fn double_on_add_registration_panics() {
        let mut world = World::new();
        world.on_add::<Hp>(|_, _| {});
        world.on_add::<Hp>(|_, _| {});
    }

    // ── Relation hooks ─────────────────────────────────────────

    #[test]
    fn relation_hooks_fire_on_add_remove_and_despawn_cleanup() {
        let mut world = log_world();
        world.on_relation_add::<crate::relations::Owns>(|w, s, t| {
            w.resource_mut::<HookLog>().rel_added.push((s, t))
        });
        world.on_relation_remove::<crate::relations::Owns>(|w, s, t| {
            w.resource_mut::<HookLog>().rel_removed.push((s, t))
        });

        let owner = world.spawn((Hp(1),));
        let item = world.spawn((Armor(0),));
        world.add_relation(owner, crate::relations::Owns, item);
        world.remove_relation(owner, crate::relations::Owns, item);

        // The relation again — cleanup via despawn of the target.
        world.add_relation(owner, crate::relations::Owns, item);
        world.despawn(item);

        let log = world.resource::<HookLog>();
        assert_eq!(log.rel_added, vec![(owner, item), (owner, item)]);
        assert_eq!(
            log.rel_removed,
            vec![(owner, item), (owner, item)],
            "explicit remove + despawn cleanup"
        );
    }

    /// Fan-out: several subsystems can watch the same kind — hooks fire in
    /// registration order (e.g. UI layout + editor both observing ChildOf).
    #[test]
    fn relation_hooks_fan_out_in_registration_order() {
        let mut world = log_world();
        world.on_relation_add::<crate::relations::Owns>(|w, _, _| {
            w.resource_mut::<HookLog>().markers.push(1)
        });
        world.on_relation_add::<crate::relations::Owns>(|w, _, _| {
            w.resource_mut::<HookLog>().markers.push(2)
        });
        world.on_relation_remove::<crate::relations::Owns>(|w, _, _| {
            w.resource_mut::<HookLog>().markers.push(10)
        });
        world.on_relation_remove::<crate::relations::Owns>(|w, _, _| {
            w.resource_mut::<HookLog>().markers.push(20)
        });

        let owner = world.spawn((Hp(1),));
        let item = world.spawn((Armor(0),));
        world.add_relation(owner, crate::relations::Owns, item);
        world.remove_relation(owner, crate::relations::Owns, item);

        assert_eq!(world.resource::<HookLog>().markers, vec![1, 2, 10, 20]);
    }

    /// A pure reorder fires ONLY the reorder hook — never add/remove (the edge
    /// set is unchanged, ADR-008).
    #[test]
    fn reorder_fires_only_reorder_hook() {
        let mut world = log_world();
        world.on_relation_add::<crate::relations::ChildOf>(|w, s, t| {
            w.resource_mut::<HookLog>().rel_added.push((s, t))
        });
        world.on_relation_remove::<crate::relations::ChildOf>(|w, s, t| {
            w.resource_mut::<HookLog>().rel_removed.push((s, t))
        });
        world.on_relation_reorder::<crate::relations::ChildOf>(|w, s, t| {
            w.resource_mut::<HookLog>().rel_reordered.push((s, t))
        });

        let parent = world.spawn((Hp(0),));
        let a = world.spawn((Hp(1),));
        let b = world.spawn((Hp(2),));
        world.add_relation(a, crate::relations::ChildOf, parent);
        world.add_relation(b, crate::relations::ChildOf, parent);
        let adds_before = world.resource::<HookLog>().rel_added.len();

        // set_relation_index and insert_relation_at on an existing pair = reorders.
        assert!(world.set_relation_index(a, crate::relations::ChildOf, parent, 1));
        world.insert_relation_at(b, crate::relations::ChildOf, parent, 0);

        let log = world.resource::<HookLog>();
        assert_eq!(log.rel_reordered, vec![(a, parent), (b, parent)]);
        assert_eq!(log.rel_added.len(), adds_before, "no add hooks on reorder");
        assert!(log.rel_removed.is_empty(), "no remove hooks on reorder");

        // A no-move reorder (same position) still counts as a successful move_to
        // (clamped) — the hook reports the call, consumers dedupe by state.
    }

    // ── track_removals / Removed<T> ────────────────────────────

    #[test]
    fn removed_events_emitted_for_remove_and_despawn() {
        let mut world = World::new();
        world.track_removals::<Hp>();

        let a = world.spawn((Hp(1),));
        let b = world.spawn((Hp(2),));
        world.remove::<Hp>(a);
        world.despawn(b);

        world.flush_all_events();
        let mut reader = world.event_reader::<crate::events::Removed<Hp>>();
        let got: Vec<Entity> = reader.read().iter().map(|r| r.entity).collect();
        assert_eq!(got, vec![a, b]);
    }

    // ── D2-4: required components ──────────────────────────────

    #[test]
    fn required_components_via_derive_attr() {
        #[derive(apex_macros::Component, Default, Debug, PartialEq)]
        struct LocalTf(u32);
        #[derive(apex_macros::Component, Default, Debug, PartialEq)]
        struct GlobalTf(u32);

        #[derive(apex_macros::Component)]
        #[require(LocalTf, GlobalTf)]
        struct Renderer;

        let mut world = World::new(); // derive registrars via linkme
        let e = world.spawn((Renderer,));
        assert_eq!(
            world.get::<LocalTf>(e),
            Some(&LocalTf(0)),
            "the missing required was pulled in via default"
        );
        assert_eq!(world.get::<GlobalTf>(e), Some(&GlobalTf(0)));

        // An explicitly given value wins over the default.
        let e2 = world.spawn((Renderer, LocalTf(7)));
        assert_eq!(world.get::<LocalTf>(e2), Some(&LocalTf(7)));
        assert_eq!(world.get::<GlobalTf>(e2), Some(&GlobalTf(0)));

        // The insert path also pulls it in.
        let e3 = world.spawn((Hp(1),));
        world.insert(e3, Renderer);
        assert_eq!(world.get::<GlobalTf>(e3), Some(&GlobalTf(0)));
    }

    #[test]
    fn required_components_transitive_and_manual_api() {
        // C requires B, B requires A — the manual API (for types with a manual
        // impl Component, as in the engine).
        #[derive(Default, Debug, PartialEq)]
        struct A(u8);
        impl Component for A {}
        #[derive(Default, Debug, PartialEq)]
        struct B(u8);
        impl Component for B {}
        struct C;
        impl Component for C {}

        let mut world = World::new();
        world.require_component::<C, B>();
        world.require_component::<B, A>();

        let e = world.spawn((C,));
        assert_eq!(world.get::<B>(e), Some(&B(0)), "direct requirement");
        assert_eq!(world.get::<A>(e), Some(&A(0)), "transitive via the queue");
    }

    #[test]
    fn required_components_user_on_add_sees_full_entity() {
        struct C;
        impl Component for C {}
        #[derive(Default)]
        struct R(#[allow(dead_code)] u8);
        impl Component for R {}

        let mut world = log_world();
        world.require_component::<C, R>();
        // The owner's on_add is called AFTER the requires are pulled in.
        world.on_add::<C>(|w, e| {
            assert!(
                w.has_component::<R>(e),
                "the required component is already present at the on_add call"
            );
            w.resource_mut::<HookLog>().added.push(e);
        });
        let e = world.spawn((C,));
        assert_eq!(world.resource::<HookLog>().added, vec![e]);
    }

    /// **A required component lands with the spawn, not after it** (ADR-019).
    ///
    /// The requirement used to be an `insert` queued after the spawn: every spawn of a bundle lacking it built the
    /// bundle's own archetype, moved the row into the archetype with the requirement, and paid the move again for
    /// each requirement. Measured by the engine (`diag_drawn_mesh_cost`, 100 000 renderers): one requirement doubled
    /// the spawn, 10.3 -> 20.9 ms. Now the bundle's archetype already holds its requirements, transitively, and their
    /// defaults are written into the same row, on every spawn road - one at a time, `spawn_many`, and the batched
    /// commands. The witness of "no move" is that the archetype of the bare bundle is never built. An explicit value
    /// still wins (the bundle then carries it), a requirement declared after the bundle was first spawned reaches the
    /// next spawn, the added tick is the spawn's, and a requirement that owns heap memory is written and dropped once.
    #[test]
    fn a_required_component_lands_with_the_spawn_not_after_it() {
        #[derive(Debug, PartialEq)]
        struct Named(String);
        impl Default for Named {
            fn default() -> Self {
                Named("default".to_string())
            }
        }
        impl Component for Named {}
        #[derive(Default, Debug, PartialEq)]
        struct Leaf(u32);
        impl Component for Leaf {}
        #[derive(Debug, PartialEq)]
        struct Host(u32);
        impl Component for Host {}

        let mut world = World::new();
        world.require_component::<Host, Named>();
        world.require_component::<Named, Leaf>();
        let host = world.registry.get_id::<Host>().unwrap();
        let bare_archetype_built = |world: &World| world.archetypes.iter().any(|a| a.columns.len() == 1 && a.has_component(host));

        let e = world.spawn((Host(1),));
        assert_eq!(world.get::<Named>(e), Some(&Named("default".into())), "the direct requirement");
        assert_eq!(world.get::<Leaf>(e), Some(&Leaf(0)), "the transitive one");
        assert!(!bare_archetype_built(&world), "the bundle's own archetype was built: the requirement moved the row");
        let explicit = world.spawn((Host(2), Named("mine".into())));
        assert_eq!(world.get::<Named>(explicit), Some(&Named("mine".into())), "an explicit value wins");
        assert_eq!(world.get::<Leaf>(explicit), Some(&Leaf(0)), "and its own requirement still comes");

        let mark = world.increment_change_tick();
        world.spawn_many(3, |i| (Host(10 + i as u32),));
        let mut cmds = crate::commands::Commands::new();
        for i in 0..3 {
            cmds.spawn((Host(20 + i),));
        }
        cmds.apply(&mut world);
        let mut hosts = 0;
        crate::query::Query::<(&Host, &Named, &Leaf)>::new(&world).for_each(|_, (_, n, _)| {
            hosts += 1;
            assert!(n.0 == "default" || n.0 == "mine");
        });
        assert_eq!(hosts, 2 + 3 + 3, "every road: one at a time, spawn_many, the batched commands");
        assert!(!bare_archetype_built(&world), "no road built the bare archetype");
        let added = crate::query::Query::<&Named, crate::query::Added<Named>>::new_with_tick(&world, mark).iter().count();
        assert_eq!(added, 6, "the bulk roads stamp the requirement's added tick, as the bundle's own columns");

        // Declared after the bundle was resolved: the next spawn folds it too.
        #[derive(Default, Debug, PartialEq)]
        struct Late(u8);
        impl Component for Late {}
        world.require_component::<Host, Late>();
        let late = world.spawn((Host(3),));
        assert_eq!(world.get::<Late>(late), Some(&Late(0)), "a requirement declared after the bundle was cached");
        // Declared twice: one closure, one default (the registry is idempotent).
        world.require_component::<Host, Late>();
        assert_eq!(world.registry.required_defaults(host).map(|r| r.len()), Some(2), "Named and Late, each once");
    }

    /// **A component inserted onto an existing entity brings its requirements in the same move** (ADR-019) - the
    /// `insert` road and the batched `insert_parts` road of the commands. The witness of "one move" is that no row
    /// ever lived in an archetype holding the component without its requirement (the edge chain may name one, empty;
    /// a row that passed through leaves its vector's capacity behind); the requirement's own `on_add` still
    /// runs (it used to run from the requirement's separate insert), and a requirement the entity already carries
    /// keeps its value.
    #[test]
    fn an_inserted_component_brings_its_requirements_in_the_same_move() {
        #[derive(Default, Debug, PartialEq)]
        struct Req(u8);
        impl Component for Req {}
        #[derive(Default, Debug, PartialEq)]
        struct Deep(u8);
        impl Component for Deep {}
        struct Owner;
        impl Component for Owner {}
        #[derive(Debug, PartialEq)]
        struct Other(u8);
        impl Component for Other {}

        let mut world = log_world();
        world.require_component::<Owner, Req>();
        world.require_component::<Req, Deep>();
        world.on_add::<Req>(|w, e| w.resource_mut::<HookLog>().added.push(e));
        let (owner, req) = (world.registry.get_id::<Owner>().unwrap(), world.registry.get_id::<Req>().unwrap());
        let half_built =
            |world: &World| world.archetypes.iter().any(|a| a.has_component(owner) && !a.has_component(req) && a.entities.capacity() > 0);

        let a = world.spawn((Other(1),));
        world.insert(a, Owner);
        assert_eq!((world.get::<Req>(a), world.get::<Deep>(a)), (Some(&Req(0)), Some(&Deep(0))), "insert: both, transitively");
        let b = world.spawn((Other(2), Req(7)));
        world.insert(b, Owner);
        assert_eq!(world.get::<Req>(b), Some(&Req(7)), "a requirement already carried keeps its value");
        let c = world.spawn((Other(3),));
        let mut cmds = crate::commands::Commands::new();
        cmds.insert(c, Owner);
        cmds.apply(&mut world);
        assert_eq!(world.get::<Deep>(c), Some(&Deep(0)), "the batched commands road");
        assert!(!half_built(&world), "a row lived in an archetype with the owner and without its requirement: a second move");
        assert_eq!(world.resource::<HookLog>().added, vec![a, b, c], "the requirement's on_add ran where it was added: a's insert, b's spawn, c's commands");
    }

    // ── W3-5: memory in archetype_stats ────────────────────────

    #[test]
    fn archetype_stats_reports_memory() {
        let mut world = World::new();
        world.spawn_many(100, |i| (Hp(i as u32),));
        let s = world.archetype_stats();
        assert!(s.component_bytes >= 100 * std::mem::size_of::<Hp>());
        assert!(s.tick_bytes >= 100 * 2 * std::mem::size_of::<Tick>()); // change + added
        assert!(s.entity_bytes >= 100 * std::mem::size_of::<Entity>());
        assert_eq!(
            s.total_bytes(),
            s.component_bytes + s.tick_bytes + s.entity_bytes
        );
    }

    #[test]
    fn untracked_component_emits_nothing() {
        let mut world = World::new();
        world.track_removals::<Hp>();
        let e = world.spawn((Armor(1),));
        world.despawn(e); // Armor is not tracked

        world.flush_all_events();
        let mut reader = world.event_reader::<crate::events::Removed<Hp>>();
        assert_eq!(reader.read().iter().count(), 0);
    }

    // ── Soundness regressions (CORE_AUDIT wave 1) ──────────────

    /// A1: a bundle listing the same component twice would build an archetype
    /// with a phantom second column (`len=0, data=null`) that drops through a
    /// null pointer on despawn. Must panic loudly at spawn instead.
    #[test]
    #[should_panic(expected = "duplicate component")]
    fn spawn_duplicate_component_in_bundle_panics() {
        let mut world = World::new();
        let _ = world.spawn((Hp(1), Hp(2)));
    }

    /// B8: `insert_raw` copies `component.size` bytes from the buffer — a short
    /// buffer would read past it (OOB). The length is validated loudly.
    #[test]
    #[should_panic(expected = "component size")]
    fn insert_raw_wrong_size_panics() {
        let mut world = World::new();
        let cid = world.register_component::<Hp>();
        let e = world.spawn((Armor(0),));
        let tick = world.current_tick();
        world.insert_raw(e, cid, vec![0u8; 1], tick); // Hp is 4 bytes
    }

    /// A9: `insert_raw` on a dead entity must run the component's drop_fn — the
    /// bytes are a moved-out `T`; dropping the raw `Vec<u8>` alone would leak
    /// `T`'s owned fields.
    #[test]
    fn insert_raw_on_dead_entity_drops_value_not_leaks() {
        use std::sync::Arc;
        struct DropComp(#[allow(dead_code)] Arc<()>);
        impl Component for DropComp {}

        let mut world = World::new();
        let cid = world.register_component::<DropComp>();

        let dead = world.spawn((Armor(0),));
        world.despawn(dead); // handle is now stale → insert_raw takes the dead path

        let probe = Arc::new(());
        let comp = DropComp(probe.clone());
        let size = std::mem::size_of::<DropComp>();
        let bytes = unsafe {
            let mut v = vec![0u8; size];
            std::ptr::copy_nonoverlapping(&comp as *const DropComp as *const u8, v.as_mut_ptr(), size);
            std::mem::forget(comp); // ownership moves into the bytes
            v
        };
        assert_eq!(Arc::strong_count(&probe), 2);
        let tick = world.current_tick();
        world.insert_raw(dead, cid, bytes, tick);
        assert_eq!(
            Arc::strong_count(&probe),
            1,
            "insert_raw on a dead entity must drop the value, not leak it"
        );
    }

    /// B4: a template that re-registers itself from inside its own `spawn` must
    /// not free the handle underfoot. The registry hands out an `Arc` clone, so
    /// the running template stays alive across the re-registration.
    #[test]
    fn template_can_reregister_itself_during_spawn() {
        use crate::template::{EntityTemplate, TemplateParams};

        struct SelfReplacing;
        impl EntityTemplate for SelfReplacing {
            fn spawn(&self, world: &mut World, _p: &TemplateParams) -> Entity {
                // Replaces the map entry mid-spawn — with the old Box+raw-pointer
                // path this dropped `self` underfoot (UAF).
                world.register_template("t", SelfReplacing);
                world.spawn((Hp(7),))
            }
        }

        let mut world = World::new();
        world.register_template("t", SelfReplacing);
        let e = world.spawn_template("t").unwrap();
        assert!(world.is_alive(e));
        assert_eq!(world.get::<Hp>(e), Some(&Hp(7)));
    }
}

#[cfg(test)]
mod loudness_wave4 {
    //! Regression tests for the wave-4 §0.2a loudness pass: misuse paths that
    //! used to be silent no-ops now surface a throttled `warn_once!`, and the
    //! A10 re-spawn footgun refuses instead of orphaning a row.
    use super::*;
    use crate::commands::Commands;
    use std::sync::{Mutex, OnceLock};

    #[derive(Debug, PartialEq)]
    struct Comp(u32);
    impl Component for Comp {}

    // ── Capturing logger (Warn level), keyed by unique markers ─────────────
    // `warn_once!` fires once per process per call site, so tests can't rely on
    // ordering — instead each assertion greps for a marker only it emits.
    static LOG_BUF: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    fn log_buf() -> &'static Mutex<Vec<String>> {
        LOG_BUF.get_or_init(|| Mutex::new(Vec::new()))
    }
    struct CapLogger;
    impl log::Log for CapLogger {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, r: &log::Record) {
            if r.level() == log::Level::Warn {
                log_buf().lock().unwrap().push(r.args().to_string());
            }
        }
        fn flush(&self) {}
    }
    static CAP_LOGGER: CapLogger = CapLogger;
    fn install_logger() {
        static INIT: OnceLock<bool> = OnceLock::new();
        INIT.get_or_init(|| {
            log::set_max_level(log::LevelFilter::Warn);
            log::set_logger(&CAP_LOGGER).is_ok()
        });
    }
    fn count(needle: &str) -> usize {
        log_buf()
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m.contains(needle))
            .count()
    }

    /// `warn_once!` emits exactly once per call site regardless of hit count.
    #[test]
    fn warn_once_throttles_to_single_emission() {
        install_logger();
        for _ in 0..8 {
            crate::warn_once!("APEX_LOUD_MARKER_c1p7 repeated");
        }
        assert_eq!(
            count("APEX_LOUD_MARKER_c1p7"),
            1,
            "warn_once must fire at most once per call site"
        );
    }

    /// A10 (debug): spawning onto an already-live entity is rejected by the
    /// guard. Without it, the second spawn silently orphans the entity's row.
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "already-live")]
    fn a10_spawn_at_on_live_entity_is_rejected() {
        let mut world = World::new();
        let e = world.spawn((Comp(1),));
        world.spawn_reserved(e, (Comp(2),));
    }

    /// A10 (release): the guard refuses without corrupting the world — the live
    /// entity keeps its original component and the entity count is unchanged.
    #[test]
    #[cfg(not(debug_assertions))]
    fn a10_spawn_at_on_live_entity_refused_release() {
        let mut world = World::new();
        let e = world.spawn((Comp(1),));
        let before = world.entity_count();
        world.spawn_reserved(e, (Comp(2),));
        assert_eq!(world.entity_count(), before);
        assert_eq!(world.get::<Comp>(e), Some(&Comp(1)));
    }

    /// B7: a double-despawn queued in Commands applies cleanly — the second
    /// despawn is a no-op and leaves the world consistent.
    #[test]
    fn b7_commands_double_despawn_is_clean_noop() {
        let mut world = World::new();
        let e = world.spawn((Comp(1),));
        let mut cmds = Commands::new();
        cmds.despawn(e);
        cmds.despawn(e);
        cmds.apply(&mut world);
        assert!(!world.is_alive(e));
        assert_eq!(world.entity_count(), 0);
    }

    /// B10: a queued spawn of an unregistered template name spawns nothing and
    /// does not disturb the world.
    #[test]
    fn b10_commands_unknown_template_spawns_nothing() {
        let mut world = World::new();
        let before = world.entity_count();
        let mut cmds = Commands::new();
        cmds.spawn_template("does-not-exist");
        cmds.apply(&mut world);
        assert_eq!(world.entity_count(), before);
    }
}

#[cfg(test)]
mod wave5_par_split {
    //! Correctness of the wave-5 adaptive-split `par_for_each_split` (§7 A/B
    //! candidate): it must visit every matched entity exactly once and produce
    //! results identical to the fixed-chunk `par_for_each`, on a SKEWED archetype
    //! distribution (one big + several small archetypes — where split's
    //! cross-archetype balancing differs from per-archetype chunking).
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Debug, Clone, Copy, PartialEq)]
    struct N(u32);
    impl Component for N {}
    struct MA;
    impl Component for MA {}
    struct MB;
    impl Component for MB {}
    struct MC;
    impl Component for MC {}

    fn skewed_world() -> (World, usize) {
        let mut world = World::new();
        for i in 0..4000u32 {
            world.spawn((N(i),));
        } // big archetype
        for i in 0..50u32 {
            world.spawn((N(i), MA));
        } // small
        for i in 0..13u32 {
            world.spawn((N(i), MB));
        } // tiny
        for i in 0..1u32 {
            world.spawn((N(i), MC));
        } // singleton
        (world, 4000 + 50 + 13 + 1)
    }

    #[test]
    fn par_split_visits_every_entity_exactly_once() {
        let (world, total) = skewed_world();
        let count = AtomicUsize::new(0);
        world.query::<&N>().par_for_each(|_, _| {
            count.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(count.load(Ordering::Relaxed), total);
    }

    #[test]
    fn par_split_write_matches_sequential() {
        // Parallel (adaptive-split) mutation.
        let (mut wp, _) = skewed_world();
        wp.query_mut::<&mut N>()
            .par_for_each_mut(|_, mut n| n.0 = n.0.wrapping_mul(2).wrapping_add(1));
        let mut par: Vec<u32> = wp
            .query::<&N>()
            .iter()
            .map(|n| n.0)
            .collect();
        par.sort_unstable();

        // Sequential reference on an identically-built world.
        let (mut ws, _) = skewed_world();
        ws.query_mut::<&mut N>()
            .for_each_mut(|_, mut n| n.0 = n.0.wrapping_mul(2).wrapping_add(1));
        let mut seq: Vec<u32> = ws
            .query::<&N>()
            .iter()
            .map(|n| n.0)
            .collect();
        seq.sort_unstable();

        assert_eq!(
            par, seq,
            "split par_for_each must mutate each entity exactly like sequential"
        );
    }
}

#[cfg(test)]
mod wave6_bundle {
    //! §10.10: `spawn_many` takes the bundle composition STATICALLY
    //! (`Bundle::static_component_ids`), so the `make_bundle` closure is called
    //! exactly `count` times — no extra `make_bundle(0)` probe. This removes the
    //! footgun that the closure had to be pure.
    use super::*;

    #[derive(Debug, PartialEq)]
    struct C(u32);
    impl Component for C {}

    #[test]
    fn spawn_many_calls_make_bundle_exactly_count_times() {
        let mut world = World::new();
        let mut calls = 0usize;
        let entities = world.spawn_many(5, |i| {
            calls += 1;
            C(i as u32)
        });
        assert_eq!(entities.len(), 5);
        assert_eq!(
            calls, 5,
            "make_bundle must run exactly `count` times (no make_bundle(0) probe)"
        );
        // Per-entity data is intact (probe removal did not disturb the loop).
        for (i, &e) in entities.iter().enumerate() {
            assert_eq!(world.get::<C>(e), Some(&C(i as u32)));
        }
    }

    /// E6: `map_entity_refs` rewrites the registered component's Entity fields in
    /// place through the raw `MapEntitiesFn` path (Miri-checked unsafe).
    #[test]
    fn e6_map_entity_refs_remaps_in_place() {
        #[derive(Debug, PartialEq)]
        struct Link(Entity);
        impl Component for Link {}
        impl crate::component::MapEntities for Link {
            fn map_entities(&mut self, f: &mut dyn FnMut(Entity) -> Entity) {
                self.0 = f(self.0);
            }
        }

        let mut world = World::new();
        world.register_map_entities::<Link>();
        let a = world.spawn(());
        let b = world.spawn(());
        let e = world.spawn((Link(a),));
        assert_eq!(world.get::<Link>(e).unwrap().0, a);

        let mut remap = |old: Entity| if old == a { b } else { old };
        world.map_entity_refs(e, &mut remap);
        assert_eq!(world.get::<Link>(e).unwrap().0, b, "ref remapped a -> b");
    }

    /// E6: a remap is a WRITE, so change detection must see it.
    ///
    /// The raw `MapEntitiesFn` path bypasses `Mut<T>`'s lazy stamp, so without an explicit one the
    /// component changes under every observer's nose: `Changed<T>` never fires and anything caching
    /// per-component ticks keeps serving the pre-remap value. Found downstream, where an editor
    /// repaired a reference in the world and every reader kept reporting the broken one.
    #[test]
    fn e6_map_entity_refs_marks_the_component_changed() {
        #[derive(Debug, PartialEq)]
        struct Link(Entity);
        impl Component for Link {}
        impl crate::component::MapEntities for Link {
            fn map_entities(&mut self, f: &mut dyn FnMut(Entity) -> Entity) {
                self.0 = f(self.0);
            }
        }

        let mut world = World::new();
        world.register_map_entities::<Link>();
        let a = world.spawn(());
        let b = world.spawn(());
        let e = world.spawn((Link(a),));
        // A settled world: everything is older than `since`.
        world.advance_change_tick();
        let since = world.current_tick();
        world.advance_change_tick();
        let changed = |world: &World| {
            world.query_builder().build().unwrap().get(e).unwrap().changed_since(since)
        };
        assert!(!changed(&world), "nothing has touched it yet");

        world.map_entity_refs(e, &mut |old| if old == a { b } else { old });
        assert!(changed(&world), "the remap is visible to change detection");
    }

    /// The registry answers "does anything here hold entity references?" without a world walk — the
    /// gate a consumer needs before sweeping every entity to repair references.
    #[test]
    fn any_map_entities_is_false_until_something_registers() {
        struct Link(Entity);
        impl Component for Link {}
        impl crate::component::MapEntities for Link {
            fn map_entities(&mut self, f: &mut dyn FnMut(Entity) -> Entity) {
                self.0 = f(self.0);
            }
        }

        let mut world = World::new();
        assert!(!world.registry().any_map_entities(), "a fresh world declares none");
        world.registry_mut().register::<Link>();
        assert!(
            !world.registry().any_map_entities(),
            "registering the TYPE is not declaring the references"
        );
        world.register_map_entities::<Link>();
        assert!(world.registry().any_map_entities());
    }
}

#[cfg(test)]
mod column_drop_glue {
    //! A column skips its per-row destructor calls for a type without drop glue
    //! (`ComponentInfo::needs_drop`) - and ONLY for such a type: a type with drop glue is dropped
    //! once per row on every road that ends a row (despawn, remove, the world's destruction).
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[derive(Clone, Copy)]
    struct Plain(#[allow(dead_code)] [f32; 3]);
    impl Component for Plain {}

    struct Glue(Arc<AtomicUsize>);
    impl Drop for Glue {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    impl Component for Glue {}

    #[test]
    fn needs_drop_is_the_types_drop_glue() {
        let mut world = World::new();
        let plain = world.registry.get_or_register::<Plain>();
        let glue = world.registry.get_or_register::<Glue>();
        let string = world.registry.get_or_register::<Named>();
        assert!(!world.registry.get_info(plain).unwrap().needs_drop);
        assert!(world.registry.get_info(glue).unwrap().needs_drop);
        assert!(world.registry.get_info(string).unwrap().needs_drop, "a field with drop glue gives the type drop glue");
    }

    struct Named(#[allow(dead_code)] String);
    impl Component for Named {}

    #[test]
    fn every_road_that_ends_a_row_drops_it_once() {
        let drops = Arc::new(AtomicUsize::new(0));
        let mut world = World::new();
        let ents = world.spawn_many(100, |i| (Glue(drops.clone()), Plain([i as f32; 3])));
        for &e in &ents[..10] {
            world.despawn(e);
        }
        assert_eq!(drops.load(Ordering::Relaxed), 10, "despawn");
        for &e in &ents[10..20] {
            world.remove::<Glue>(e);
        }
        assert_eq!(drops.load(Ordering::Relaxed), 20, "remove");
        drop(world);
        assert_eq!(drops.load(Ordering::Relaxed), 100, "the world's destruction drops the 80 left");
    }
}

#[cfg(test)]
mod archetype_move {
    //! An archetype move copies every column by its size (`copy_small` has its own branch for 4,
    //! 8, 12 and 16 bytes) and keeps both ticks of every moved row.
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq)]
    struct S1(u8);
    impl Component for S1 {}
    #[derive(Clone, Copy, Debug, PartialEq)]
    struct S4(u32);
    impl Component for S4 {}
    #[derive(Clone, Copy, Debug, PartialEq)]
    struct S8(u64);
    impl Component for S8 {}
    #[derive(Clone, Copy, Debug, PartialEq)]
    struct S12([u32; 3]);
    impl Component for S12 {}
    #[derive(Clone, Copy, Debug, PartialEq)]
    struct S16([u32; 4]);
    impl Component for S16 {}
    #[derive(Clone, Copy, Debug, PartialEq)]
    struct S20([u32; 5]);
    impl Component for S20 {}
    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Zst;
    impl Component for Zst {}
    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Moved(u32);
    impl Component for Moved {}

    fn bundle(i: u32) -> (S1, S4, S8, S12, S16, S20, Zst) {
        let k = i.wrapping_mul(0x9e37_79b9);
        (
            S1(k as u8),
            S4(k ^ 1),
            S8(((k as u64) << 32) | (k ^ 2) as u64),
            S12([k ^ 3, k ^ 4, k ^ 5]),
            S16([k ^ 6, k ^ 7, k ^ 8, k ^ 9]),
            S20([k ^ 10, k ^ 11, k ^ 12, k ^ 13, k ^ 14]),
            Zst,
        )
    }

    fn assert_row(world: &World, e: Entity, i: u32) {
        let b = bundle(i);
        assert_eq!(world.get::<S1>(e), Some(&b.0), "S1 of {i}");
        assert_eq!(world.get::<S4>(e), Some(&b.1), "S4 of {i}");
        assert_eq!(world.get::<S8>(e), Some(&b.2), "S8 of {i}");
        assert_eq!(world.get::<S12>(e), Some(&b.3), "S12 of {i}");
        assert_eq!(world.get::<S16>(e), Some(&b.4), "S16 of {i}");
        assert_eq!(world.get::<S20>(e), Some(&b.5), "S20 of {i}");
        assert!(world.get::<Zst>(e).is_some(), "Zst of {i}");
    }

    #[test]
    fn a_move_keeps_every_byte_and_both_ticks() {
        let mut world = World::new();
        let es: Vec<Entity> = (0..600).map(|i| world.spawn(bundle(i))).collect();
        let spawned_at = world.current_tick();
        world.tick();
        // Rewrite a stripe so the moved rows carry two different change ticks.
        for &e in es.iter().step_by(5) {
            world.get_mut::<S12>(e).unwrap().0[0] ^= 0;
        }
        let written_at = world.current_tick();
        world.tick();
        for round in 0..4u32 {
            for (i, &e) in es.iter().enumerate() {
                if !(i as u32 + round).is_multiple_of(3) {
                    world.insert(e, Moved(i as u32));
                }
            }
            for (i, &e) in es.iter().enumerate() {
                if (i as u32 + round).is_multiple_of(2) {
                    world.remove::<Moved>(e);
                }
            }
        }
        let s12 = world.component_id::<S12>().unwrap();
        let s20 = world.component_id::<S20>().unwrap();
        for (i, &e) in es.iter().enumerate() {
            assert_row(&world, e, i as u32);
            let want = if i % 5 == 0 { written_at } else { spawned_at };
            assert_eq!(world.component_tick(e, s12), Some(want), "change tick of {i} moved");
            assert_eq!(world.component_tick(e, s20), Some(spawned_at), "change tick of {i}");
            let loc = world.entities.get_location(e).unwrap();
            let arch = &world.archetypes[loc.archetype_id.0 as usize];
            let col = &arch.columns[arch.column_index(s12).unwrap()];
            assert_eq!(col.get_added_tick(loc.row as usize), spawned_at, "added tick of {i} moved");
        }
    }
}

#[cfg(test)]
mod despawn_direct_road {
    //! Despawn of an entity no relation touches takes a direct road; rows, locations, drops and
    //! relations must end exactly as the cascade road leaves them.
    use super::*;
    use crate::relations::{ChildOf, Owns};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Debug, Clone, Copy, PartialEq)]
    struct Plain(u32);
    impl Component for Plain {}

    #[derive(Debug, Clone, Copy, PartialEq)]
    struct Tag;
    impl Component for Tag {}

    static DROPS: AtomicUsize = AtomicUsize::new(0);
    #[derive(Debug)]
    struct Counted(u32);
    impl Drop for Counted {
        fn drop(&mut self) {
            DROPS.fetch_add(1, Ordering::Relaxed);
        }
    }
    impl Component for Counted {}

    #[test]
    fn plain_zero_sized_and_drop_columns_stay_consistent() {
        let mut world = World::new();
        let es: Vec<Entity> = (0..300).map(|i| world.spawn((Plain(i), Tag, Counted(i)))).collect();
        DROPS.store(0, Ordering::Relaxed);
        for &e in es.iter().step_by(3) {
            assert!(world.despawn(e));
            assert!(!world.despawn(e), "a second despawn is a no-op");
        }
        let removed = es.iter().step_by(3).count();
        assert_eq!(DROPS.load(Ordering::Relaxed), removed, "each despawned Drop value dropped once");
        for (i, &e) in es.iter().enumerate() {
            if i % 3 == 0 {
                assert!(!world.is_alive(e));
            } else {
                assert_eq!(world.get::<Plain>(e), Some(&Plain(i as u32)), "a displaced row keeps its data");
                assert_eq!(world.get::<Counted>(e).map(|c| c.0), Some(i as u32));
                assert!(world.get::<Tag>(e).is_some());
            }
        }
        assert_eq!(world.entity_count(), 300 - removed);
    }

    #[test]
    fn an_entity_a_relation_touches_still_takes_the_cascade_road() {
        let mut world = World::new();
        // A subject: despawning it must clear its target's subject list.
        let parent = world.spawn((Plain(0),));
        let child = world.spawn((Plain(1),));
        world.add_relation(child, ChildOf, parent);
        assert!(world.despawn(child));
        assert_eq!(world.targets_of(ChildOf, parent).count(), 0);
        // A target of a non-cascading kind: despawning it must clear the subject's pair.
        let owner = world.spawn((Plain(2),));
        let item = world.spawn((Plain(3),));
        world.add_relation(item, Owns, owner);
        assert!(world.despawn(owner));
        assert!(world.is_alive(item), "Owns does not cascade");
        assert_eq!(world.target_of(item, Owns), None, "no relation outlives its target");
        // Touched by nothing now: the direct road.
        assert!(world.despawn(parent));
        assert!(world.despawn(item));
        assert_eq!(world.entity_count(), 0);
    }
}
