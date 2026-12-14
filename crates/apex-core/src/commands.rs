use crate::{
    component::{Component, ComponentId, Tick},
    entity::Entity,
    relations::RelationKind,
    template::TemplateParams,
    world::{Bundle, World},
};

use std::alloc::{alloc, dealloc, Layout};
use std::mem;

/// Attribution ladder for the deferred insert path -- a probe, not a road (see the module
/// header). A child module so it reaches the private queue/arena WITHOUT widening their
/// visibility for the sake of an instrument.
#[doc(hidden)]
pub mod insert_ladder;

// ── Chunk-based bump arena for command payloads ──────────────────
//
// Instead of N separate Box<dyn Trait> allocations for Spawn/Insert,
// the data is written into a single bump buffer. After apply() the cursor is
// reset and the memory is reused without a per-command free.

struct CommandArena {
    data: *mut u8,
    capacity: usize,
    cursor: usize,
    /// Alignment the current backing allocation was made with — a running max of
    /// every payload alignment seen. The base MUST honor the strictest payload
    /// alignment: `base + offset` is only aligned when `base` is a multiple of
    /// the payload's alignment, even though `offset` is a multiple of it too.
    align: usize,
}

impl CommandArena {
    fn new() -> Self {
        Self {
            data: std::ptr::null_mut(),
            capacity: 0,
            cursor: 0,
            align: mem::align_of::<usize>(),
        }
    }

    /// Place T in the arena, return its offset in bytes.
    ///
    /// # SAFETY
    /// On reallocation the existing data is copied via `copy_nonoverlapping`.
    /// This is only safe if `T` is trivially relocatable (has no `Drop` that
    /// references self). For types with Drop (String, Vec<T>) use heap
    /// placement (e.g. `Box::new()`) outside the arena.
    /// In practice: `spawn` and `insert` put data into the arena for later
    /// reading via `std::ptr::read` and dropping via a function pointer.
    fn alloc<T>(&mut self, val: T) -> u32 {
        let align = mem::align_of::<T>();
        let size = mem::size_of::<T>();
        // A payload stricter than the current base alignment forces a realloc so
        // the base honors it (glam's SIMD types are 16-aligned; the old fixed
        // 8-byte base produced misaligned reads/writes for `cmd.spawn((Transform,…))`).
        if align > self.align {
            self.reallocate(self.capacity, align);
        }
        if size == 0 {
            return 0;
        }
        let start = self.cursor.div_ceil(align) * align;
        let end = start + size;
        if end > self.capacity {
            let new_cap = end.max(self.capacity * 2).max(4096);
            self.reallocate(new_cap, self.align);
        }
        let ptr = unsafe { self.data.add(start) as *mut T };
        unsafe {
            ptr.write(val);
        }
        self.cursor = end;
        start as u32
    }

    /// (Re)allocate the backing buffer to hold at least `new_cap` bytes with
    /// alignment `new_align` (>= current), preserving the first `self.cursor`
    /// bytes. Both `new_cap >= self.cursor` and power-of-two `new_align` hold.
    fn reallocate(&mut self, new_cap: usize, new_align: usize) {
        let new_size = new_cap.max(self.cursor).max(1);
        let layout =
            Layout::from_size_align(new_size, new_align).expect("CommandArena: layout overflow");
        let new_data = unsafe { alloc(layout) };
        assert!(!new_data.is_null(), "CommandArena allocation failed");
        if !self.data.is_null() {
            unsafe {
                std::ptr::copy_nonoverlapping(self.data, new_data, self.cursor);
                dealloc(
                    self.data,
                    Layout::from_size_align(self.capacity, self.align).unwrap(),
                );
            }
        }
        self.data = new_data;
        self.capacity = new_size;
        self.align = new_align;
    }

    fn get_ptr(&self, offset: u32) -> *mut u8 {
        if self.data.is_null() {
            // Empty arena (only align-<=self.align ZST payloads were "stored"):
            // return a non-null pointer aligned to `self.align` so ZST reads —
            // which never touch memory — still satisfy the alignment contract.
            return std::ptr::without_provenance_mut(self.align);
        }
        unsafe { self.data.add(offset as usize) }
    }

    fn reset(&mut self) {
        self.cursor = 0;
    }
}

impl Drop for CommandArena {
    fn drop(&mut self) {
        if !self.data.is_null() {
            unsafe {
                dealloc(
                    self.data,
                    Layout::from_size_align(self.capacity, self.align).unwrap(),
                );
            }
        }
    }
}

// ── Function pointer types ───────────────────────────────────────

/// Spawn-apply receives a reserved `Entity` (or `PLACEHOLDER` for standalone Commands without a
/// reserver) — it fills the entity with components via `world.spawn_reserved` (or `world.spawn`).
type SpawnApply = unsafe fn(*mut u8, &mut World, Entity);
/// Batch-apply of consecutive spawn commands of the SAME type `B`: reads bundles from the arena by
/// their offsets and bulk-inserts them into the archetype with a SINGLE resolve (component_ids/
/// archetype/columns — once per batch, not per spawn). Closes the `commands_spawn` gap vs Bevy
/// (apply used to call a single `spawn_at` per EACH entity ⇒ 10k archetype lookups + 20k
/// get_or_register for 10k spawns).
type SpawnApplyBatch = unsafe fn(&mut World, &[(Entity, u32)], &CommandArena);
type InsertApply = unsafe fn(*mut u8, &mut World, Entity);
type RemoveApply = unsafe fn(Entity, &mut World);
type DropFn = unsafe fn(*mut u8);
type AddRelationApply = fn(&mut World, Entity, Entity);
type RemoveRelationApply = fn(&mut World, Entity, Entity);
/// Resolve/register the ComponentId of the command's type — for grouped
/// application of insert bursts (W2-1): the id is needed BEFORE calling typed-apply.
type ComponentIdFn = fn(&mut crate::component::ComponentRegistry) -> ComponentId;

/// Everything a queued `Insert` needs that belongs to its component TYPE and not to the
/// individual command: how to move the payload into the world, how to drop it if the command is
/// never applied, and how to resolve its `ComponentId` for the grouped-burst road.
///
/// Held ONCE per type behind a `&'static`, not once per command. Three function pointers on every
/// queued command are 24 bytes of the same answer written ten thousand times a frame, and the
/// queue's width is the record half's whole cost: `commands_ladder` measured the 48-byte record at
/// 19.9 ns per insert against 5.7 ns for a 12-byte one, with the reference's record half at 7.4
/// (CMD-RECORD-0830). Same lesson as `BundleCache` in `World` — an answer that belongs to the type
/// is not re-stated per call (CONVENTIONS §2, lesson 25).
pub(crate) struct InsertVtable {
    apply: InsertApply,
    drop: DropFn,
    cid: ComponentIdFn,
}

/// The `Spawn` counterpart. `apply_batch` is also the GROUPING key: consecutive spawns of one
/// type share one vtable, so the burst is recognised by comparing `&'static` addresses instead of
/// function pointers. Distinct `B` cannot share a vtable — `spawn_apply_batch::<B>` bulk-inserts
/// through `B`'s own `spawn_bundles_bulk`, so the constants differ by content and the linker has
/// nothing to merge.
pub(crate) struct SpawnVtable {
    apply: SpawnApply,
    apply_batch: SpawnApplyBatch,
    drop: DropFn,
}

/// Per-type constant, monomorphised into a `&'static` at each call site.
trait InsertMeta {
    const VTABLE: InsertVtable;
}

impl<T: Component + Send + 'static> InsertMeta for T {
    const VTABLE: InsertVtable = InsertVtable {
        apply: apply_insert::<T>,
        drop: drop_typed::<T>,
        cid: cid_of::<T>,
    };
}

/// Per-type constant for the spawn road (see [`InsertMeta`]).
trait SpawnMeta {
    const VTABLE: SpawnVtable;
}

impl<B: Bundle + Send + 'static> SpawnMeta for B {
    const VTABLE: SpawnVtable = SpawnVtable {
        apply: spawn_apply::<B>,
        apply_batch: spawn_apply_batch::<B>,
        drop: spawn_drop::<B>,
    };
}

/// Move a queued payload into the world as a component of `entity`.
///
/// # Safety
/// `ptr` must point at a live, owned `T` written by [`Commands::insert`]; it is read (moved) out.
unsafe fn apply_insert<T: Component>(ptr: *mut u8, world: &mut World, entity: Entity) {
    let component = std::ptr::read(ptr as *const T);
    world.insert(entity, component);
}

/// Drop a queued payload in place — the un-applied path (`clear`, `Drop`, dead entity).
///
/// # Safety
/// `ptr` must point at a live, owned `T` that no one else will drop.
unsafe fn drop_typed<T>(ptr: *mut u8) {
    std::ptr::drop_in_place(ptr as *mut T);
}

fn cid_of<T: Component>(registry: &mut crate::component::ComponentRegistry) -> ComponentId {
    registry.get_or_register::<T>()
}

/// The rare, wide payloads live behind a `Box` so the queue's width is set by the COMMON commands.
/// A `Vec<u8>` inline made every queued spawn and insert 16 bytes wider for the sake of a variant
/// that appears when a `ComponentId` is only known dynamically.
struct InsertRawCmd {
    entity: Entity,
    component_id: ComponentId,
    data: Vec<u8>,
    tick: Tick,
}

/// Same reason as [`InsertRawCmd`]: a `String` plus a `Box` is 32 bytes for a variant that spawns
/// from a named template.
struct SpawnFromTemplateCmd {
    name: String,
    params: TemplateParams,
}

// ── Typed command enum ───────────────────────────────────────────
//
// Spawn / Insert store the typed payload in the bump arena instead of Box<dyn Trait>.
// Despawn / Remove / SpawnFromTemplate — inline, without allocation.

enum Command {
    /// Spawn with data in the bump arena (offset + apply fn). `entity` — a pre-reserved id
    /// (see [`Commands::spawn`]), or `Entity::PLACEHOLDER` (standalone Commands without a reserver —
    /// then apply allocates a new id, behaving as before).
    Spawn {
        entity: Entity,
        offset: u32,
        /// The bundle TYPE's constant (see [`SpawnVtable`]) — one `&'static` where three function
        /// pointers used to sit. Also the grouping key: consecutive spawns of one type share it.
        vtable: &'static SpawnVtable,
    },
    /// Insert with data in the bump arena (offset + the component TYPE's constant)
    Insert {
        entity: Entity,
        offset: u32,
        /// The component TYPE's constant (see [`InsertVtable`]).
        vtable: &'static InsertVtable,
    },
    /// Remove — inline
    Remove {
        entity: Entity,
        component_id: ComponentId,
    },
    /// Remove typed — no Box, via a function pointer, requires no data in the arena
    RemoveTyped {
        entity: Entity,
        /// function pointer to call world.remove::<T>()
        remove_fn: RemoveApply,
    },
    /// InsertRaw — insert by ComponentId with raw data. Boxed: see [`InsertRawCmd`].
    InsertRaw(Box<InsertRawCmd>),
    /// Despawn — inline, without allocation
    Despawn(Entity),
    /// SpawnFromTemplate — a rare variant, boxed WHOLE (name and params both): see
    /// [`SpawnFromTemplateCmd`]. `TemplateParams` alone is 3×HashMap ≈ 144 bytes, and the `String`
    /// beside it was another 24 — every `queue.push` in the process paid for them.
    SpawnFromTemplate(Box<SpawnFromTemplateCmd>),
    /// Arbitrary command — Box<dyn FnOnce>
    Apply(Box<dyn FnOnce(&mut World) + Send>),
    /// AddRelation — typed, via a function pointer
    AddRelation {
        subject: Entity,
        target: Entity,
        apply: AddRelationApply,
    },
    /// RemoveRelation — typed, via a function pointer
    RemoveRelation {
        subject: Entity,
        target: Entity,
        apply: RemoveRelationApply,
    },
}

// Size guard: `Command` is written into the queue by the millions on bulk spawns/inserts, so its
// size IS the record half's cost (Vec<Command> is uniform at the size of the largest variant, and
// the probe `commands_ladder` reads 19.9 ns per insert at 48 bytes against 5.7 at 12).
//
// The bound is 32 and it is deliberately TIGHT — it is what holds the two rules that got it here:
// per-TYPE answers live behind a `&'static` vtable, not on the command, and a rare variant's wide
// payload lives behind a `Box`. A new variant that does not follow both breaks this line rather
// than quietly taxing every queued spawn and insert in the engine.
//
// What sets it now: `AddRelation`/`RemoveRelation` at 24 bytes of payload (subject, target, apply).
// Going below 32 means moving that pair into the arena too — measured as worth ~4 ns per insert,
// not taken yet (CMD-RECORD-0830).
const _: () = assert!(
    std::mem::size_of::<Command>() <= 32,
    "Command is bloated — a per-TYPE answer belongs in a &'static vtable and a rare wide payload \
     in a Box; growing this bound taxes every queued command in the engine (CMD-RECORD-0830)"
);

/// Apply of a single spawn command: fill the reserved `entity` (or allocate a new one on
/// `PLACEHOLDER` — standalone Commands). Lifted to module level for reuse in
/// [`Commands::spawn`] and [`Commands::spawn_batch`].
unsafe fn spawn_apply<B: Bundle>(ptr: *mut u8, world: &mut World, entity: Entity) {
    let bundle = std::ptr::read(ptr as *const B);
    if entity == Entity::PLACEHOLDER {
        world.spawn(bundle);
    } else {
        world.spawn_reserved(entity, bundle);
    }
}

unsafe fn spawn_drop<B>(ptr: *mut u8) {
    std::ptr::drop_in_place(ptr as *mut B);
}

/// Bulk-apply a batch of consecutive spawns of the SAME type `B`: move the bundles out of the arena
/// and bulk-insert them (`World::spawn_bundles_bulk` resolves archetype/ids/columns once per batch).
/// `items` — `(entity, offset)`: `entity` is either reserved (the system path) or `PLACEHOLDER`
/// (standalone — ids are allocated on apply). Semantically = N calls to [`spawn_apply`], but without
/// a per-spawn archetype lookup.
unsafe fn spawn_apply_batch<B: Bundle>(
    world: &mut World,
    items: &[(Entity, u32)],
    arena: &CommandArena,
) {
    /// The bundles of `items` not yet moved out of the arena. The arena only frees its memory and
    /// never drops a payload, so when the bulk spawn unwinds part-way (a panicking
    /// `Bundle::write_data_into_batch`) these are dropped HERE - as the intermediate `Vec<B>`
    /// this path used to collect them into dropped its unconsumed tail.
    struct Unmoved<'a, B> {
        items: &'a [(Entity, u32)],
        arena: &'a CommandArena,
        moved: usize,
        _bundle: std::marker::PhantomData<B>,
    }
    impl<B> Drop for Unmoved<'_, B> {
        fn drop(&mut self) {
            for &(_, offset) in &self.items[self.moved..] {
                // SAFETY: each offset holds a valid `B` that nobody has moved out yet.
                unsafe { std::ptr::drop_in_place(self.arena.get_ptr(offset) as *mut B) };
            }
        }
    }

    let entities: Vec<Entity> = items.iter().map(|&(entity, _)| entity).collect();
    let mut unmoved = Unmoved::<B> { items, arena, moved: 0, _bundle: std::marker::PhantomData };
    // Each bundle goes straight from the arena into its columns - no intermediate `Vec<B>`, which
    // was one more pass over the payload bytes and one more allocation per batch.
    world.spawn_bundles_bulk(entities, items.len(), |i| {
        debug_assert_eq!(i, unmoved.moved, "spawn_bundles_bulk takes the bundles once each, in order");
        unmoved.moved += 1;
        // SAFETY: offset points to a valid `B` (written in spawn/spawn_batch); we read (move)
        // ownership, and `moved` now excludes it from the unwind drop above.
        std::ptr::read(arena.get_ptr(items[i].1) as *const B)
    });
}

/// The entity target of an insert-like command — the grouping criterion for bursts (W2-1).
fn insert_target(cmd: &Command) -> Option<Entity> {
    match cmd {
        Command::Insert { entity, .. } => Some(*entity),
        Command::InsertRaw(raw) => Some(raw.entity),
        _ => None,
    }
}

/// Command queue — buffers structural changes to apply after iteration.
///
/// Spawn and Insert use a chunk-based bump arena instead of per-command
/// `Box<dyn Trait>` allocations. At 10k+ commands this saves ~10k heap allocations.
///
/// # Example
/// ```ignore
/// let mut cmds = Commands::new();
/// Query::<&Health>::new(&world).for_each(|entity, health| {
///     if health.current <= 0.0 {
///         cmds.despawn(entity);
///     }
/// });
/// cmds.apply(&mut world);
/// ```
pub struct Commands {
    queue: Vec<Command>,
    /// The buffer [`apply`](Self::apply) swaps in while it drains the live one, so the queue's
    /// allocation is REUSED instead of being rebuilt from capacity zero every time.
    ///
    /// `apply` used to consume the queue with `into_iter`, which hands the allocation to the
    /// iterator and drops it: ten thousand pushes then regrew it through ~19 reallocations on the
    /// next frame, and `commands_ladder` measured that at 6.7 ns per insert of the record half's
    /// 19.9 (CMD-RECORD-0830). Keeping it with `drain(..)` was tried before and was WORSE
    /// (+5–8 %, PE-C4): `vec::Drain` carries a drop guard and its `next` does not optimise to a
    /// pointer bump. This does — it reads the commands out by raw pointer.
    ///
    /// A spare rather than draining in place, because an applied command can reach arbitrary code
    /// (`Command::Apply` holds a closure with `&mut World`): a re-entrant `push` must land in a
    /// queue that this pass is not walking. It lands in the spare, which is live for the duration,
    /// and stays queued for the next `apply` — exactly what `mem::take` used to guarantee.
    spare: Vec<Command>,
    arena: CommandArena,
    /// Entity reserver — lets `spawn().id()` hand back a real `Entity` immediately (see
    /// [`EntityReserver`](crate::entity::EntityReserver)). Injected when Commands is accessed from a
    /// system (`SystemContext::commands`). `None` for standalone `Commands::new()` (tests) — there
    /// `spawn` allocates the id on apply, and `id()` returns `PLACEHOLDER`.
    reserver: Option<crate::entity::EntityReserver>,
}

impl Commands {
    /// An empty queue not bound to a world's entity reserver.
    ///
    /// A [`spawn`](Self::spawn) recorded here gets its entity id when the queue is applied, so
    /// its `id()` is a placeholder; the queue a system gets from its context reserves real ids.
    pub fn new() -> Self {
        Self {
            queue: Vec::new(),
            spare: Vec::new(),
            arena: CommandArena::new(),
            reserver: None,
        }
    }

    /// An empty queue with room for `cap` commands before it reallocates.
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            queue: Vec::with_capacity(cap),
            // The spare grows on the first `apply`, which hands it the drained buffer.
            spare: Vec::new(),
            arena: CommandArena::new(),
            reserver: None,
        }
    }

    /// Bind the entity reserver (called by the engine from `SystemContext::commands`, idempotent).
    /// After this `spawn().id()` returns a real cross-frame `Entity`.
    #[inline]
    pub fn set_reserver(&mut self, reserver: crate::entity::EntityReserver) {
        self.reserver = Some(reserver);
    }

    /// Whether a reserver is bound (i.e. whether `spawn().id()` returns a real id).
    #[inline]
    pub fn has_reserver(&self) -> bool {
        self.reserver.is_some()
    }

    /// Destroy an entity — no allocation, stored inline in the enum
    #[inline]
    pub fn despawn(&mut self, entity: Entity) {
        self.queue.push(Command::Despawn(entity));
    }

    /// Create an entity from a Bundle. Returns [`EntityCommands`] — a builder to attach components,
    /// relations and **child** entities (`with_children`) declaratively, in a plain-fn (1:1 Bevy
    /// `Commands::spawn`). `id()` returns a real `Entity` immediately if Commands is bound to the
    /// world (the system path); otherwise `PLACEHOLDER` (standalone Commands without a reserver).
    /// Existing code `cmd.spawn(bundle);` (without reading the result) works unchanged.
    pub fn spawn<B: Bundle + Send + 'static>(&mut self, bundle: B) -> EntityCommands<'_> {
        let entity = match &self.reserver {
            Some(r) => r.reserve(),
            None => Entity::PLACEHOLDER,
        };
        let offset = self.arena.alloc(bundle);
        self.queue.push(Command::Spawn {
            entity,
            offset,
            vtable: &<B as SpawnMeta>::VTABLE,
        });
        EntityCommands {
            commands: self,
            entity,
        }
    }

    /// Create many entities from same-typed Bundles with a SINGLE reservation (one atomic
    /// `fetch_add` for the whole batch — scales to bulk spawning: particles/streaming/crowds).
    /// Returns the reserved `Entity`s (real cross-frame ids with system Commands;
    /// `PLACEHOLDER` for standalone without a reserver — then ids are allocated on apply). 1:1 Bevy
    /// `Commands::spawn_batch` (but returning ids).
    ///
    /// *Perf:* consecutive spawn commands of the SAME type `B` are applied in a bulk pass
    /// (`spawn_apply_batch` → `World::spawn_bundles_bulk`: archetype/ids/columns are resolved once
    /// per batch, not per spawn). The remaining gap vs Bevy is in the per-item bundle write
    /// (`write_into_batch`).
    pub fn spawn_batch<B, I>(&mut self, bundles: I) -> Vec<Entity>
    where
        B: Bundle + Send + 'static,
        I: IntoIterator<Item = B>,
    {
        let bundles: Vec<B> = bundles.into_iter().collect();
        let entities: Vec<Entity> = match &self.reserver {
            Some(r) => r.reserve_n(bundles.len()),
            None => vec![Entity::PLACEHOLDER; bundles.len()],
        };
        for (&entity, bundle) in entities.iter().zip(bundles) {
            let offset = self.arena.alloc(bundle);
            self.queue.push(Command::Spawn {
                entity,
                offset,
                vtable: &<B as SpawnMeta>::VTABLE,
            });
        }
        entities
    }

    /// Get an [`EntityCommands`] builder for an already existing `entity` (1:1 Bevy
    /// `Commands::entity`) — attach components/relations/children deferred.
    #[inline]
    pub fn entity(&mut self, entity: Entity) -> EntityCommands<'_> {
        EntityCommands {
            commands: self,
            entity,
        }
    }

    /// Add a component to an entity — typed payload in the bump arena
    pub fn insert<T: Component + Send + 'static>(&mut self, entity: Entity, component: T) {
        let offset = self.arena.alloc(component);
        self.queue.push(Command::Insert {
            entity,
            offset,
            vtable: &<T as InsertMeta>::VTABLE,
        });
    }

    /// Insert a component by ComponentId with raw data.
    /// Used when the ComponentId is known dynamically (not via a type).
    pub fn insert_raw(
        &mut self,
        entity: Entity,
        component_id: ComponentId,
        data: Vec<u8>,
        tick: Tick,
    ) {
        self.queue.push(Command::InsertRaw(Box::new(InsertRawCmd {
            entity,
            component_id,
            data,
            tick,
        })));
    }

    /// Remove a component by ComponentId (raw).
    /// Used when the ComponentId is known dynamically (not via a type).
    pub fn remove_raw(&mut self, entity: Entity, component_id: ComponentId) {
        self.queue.push(Command::Remove {
            entity,
            component_id,
        });
    }

    /// Remove a component from an entity — typed variant, without a Box allocation
    pub fn remove<T: Component + Send + 'static>(&mut self, entity: Entity) {
        // SAFETY: typed_remove::<T> is called only in apply() with the correct T.
        // The function pointer needs no data in the bump arena; entity is passed directly.
        unsafe fn typed_remove<T: Component>(entity: Entity, world: &mut World) {
            world.remove::<T>(entity);
        }
        self.queue.push(Command::RemoveTyped {
            entity,
            remove_fn: typed_remove::<T>,
        });
    }

    /// Deferred insertion of a resource (1:1 Bevy `Commands::insert_resource`).
    /// Applied at the sync point together with the rest of the commands.
    pub fn insert_resource<T: Send + Sync + 'static>(&mut self, resource: T) {
        self.add(move |world: &mut World| world.insert_resource(resource));
    }

    /// Queue an arbitrary closure that runs with `&mut World` when the queue is applied.
    ///
    /// The closure runs in its place among the other commands.
    pub fn add<F: FnOnce(&mut World) + Send + 'static>(&mut self, f: F) {
        self.queue.push(Command::Apply(Box::new(f)));
    }

    /// Add a relation between subject and target.
    ///
    /// Executed deferred at `apply()` — safe in parallel systems.
    pub fn add_relation<R: RelationKind>(&mut self, subject: Entity, _kind: R, target: Entity) {
        fn apply<R: RelationKind>(world: &mut World, subject: Entity, target: Entity) {
            // A plain fn pointer cannot capture `_kind`, so the ZST value is
            // rematerialized. SAFETY: the const assert enforces R is a ZST, for
            // which `zeroed` is the unique (trivially valid) value; a non-ZST
            // RelationKind would zero a real value (e.g. a null reference = UB),
            // so it is a compile error rather than a silent footgun.
            const { assert!(std::mem::size_of::<R>() == 0, "RelationKind must be a zero-sized type") };
            let kind: R = unsafe { std::mem::zeroed() };
            world.add_relation(subject, kind, target);
        }
        self.queue.push(Command::AddRelation {
            subject,
            target,
            apply: apply::<R>,
        });
    }

    /// Remove a relation between subject and target.
    ///
    /// Executed deferred at `apply()`.
    pub fn remove_relation<R: RelationKind>(&mut self, subject: Entity, _kind: R, target: Entity) {
        fn apply<R: RelationKind>(world: &mut World, subject: Entity, target: Entity) {
            // See `add_relation`: const assert makes the ZST rematerialization sound.
            const { assert!(std::mem::size_of::<R>() == 0, "RelationKind must be a zero-sized type") };
            let kind: R = unsafe { std::mem::zeroed() };
            world.remove_relation(subject, kind, target);
        }
        self.queue.push(Command::RemoveRelation {
            subject,
            target,
            apply: apply::<R>,
        });
    }

    /// Bulk addition of a relation from many subjects to a single target.
    ///
    /// Optimized via `World::add_relation_batch`.
    pub fn add_relation_batch<R: RelationKind + Send + 'static>(
        &mut self,
        subjects: Vec<Entity>,
        kind: R,
        target: Entity,
    ) {
        // The closure can capture `kind` (RelationKind: Copy), so no `zeroed`.
        self.add(move |world| {
            world.add_relation_batch(&subjects, kind, target);
        });
    }

    /// Create an entity from a registered template with parameters.
    ///
    /// # Example
    /// ```ignore
    /// struct MonsterSpeed;
    /// impl apex_core::template::TemplateParam for MonsterSpeed { type Value = f32; }
    ///
    /// cmds.spawn_template_with("Monster", TemplateParams::new()
    ///     .set::<MonsterSpeed>(10.0f32));
    /// ```
    pub fn spawn_template_with(&mut self, name: &str, params: TemplateParams) {
        self.queue
            .push(Command::SpawnFromTemplate(Box::new(SpawnFromTemplateCmd {
                name: name.to_string(),
                params,
            })));
    }

    /// Create an entity from a template with default parameters.
    ///
    /// # Example
    /// ```ignore
    /// cmds.spawn_template("Monster");
    /// ```
    pub fn spawn_template(&mut self, name: &str) {
        self.queue
            .push(Command::SpawnFromTemplate(Box::new(SpawnFromTemplateCmd {
                name: name.to_string(),
                params: TemplateParams::new(),
            })));
    }

    /// Apply all accumulated commands to the world.
    ///
    /// A burst of CONSECUTIVE inserts on one entity (`insert(e, A);
    /// insert(e, B); …`) is applied as a GROUP — one archetype move per batch
    /// instead of a move-per-component. The order
    /// in which commands are applied is preserved.
    pub fn apply(&mut self, world: &mut World) {
        // Materialize records for reserved `spawn().id()` entities BEFORE processing the queue
        // (their spawn commands will fill in location/components). Idempotent and cheap if there are
        // no reservations.
        world.flush_reserved();
        // The live queue is swapped for the spare (see `spare`), so its allocation comes back to
        // us at the end instead of being dropped with an `into_iter`, and a re-entrant push during
        // an applied closure lands in a queue this pass is not walking.
        let mut queue = std::mem::replace(&mut self.queue, std::mem::take(&mut self.spare));
        let len = queue.len();
        // Ownership of the `len` commands passes to this loop by raw pointer. The length is
        // zeroed FIRST: if an apply panics, the commands still ahead of us are leaked rather than
        // dropped a second time by the Vec. That is what `into_iter` did too — dropping a
        // `Command` never frees its arena payload, only its explicit `drop` pointer does — so
        // panic behaviour is unchanged in substance.
        unsafe { queue.set_len(0) };
        let base = queue.as_ptr();
        // Reusable group buffers (outside the loop — no reallocations).
        let mut group: smallvec::SmallVec<[Command; 8]> = smallvec::SmallVec::new();
        let mut parts: smallvec::SmallVec<[(ComponentId, *const u8, Tick); 8]> =
            smallvec::SmallVec::new();

        // SAFETY of every `base.add(i)` below: `i < len`, and the buffer still holds the `len`
        // initialised commands (nothing writes to `queue` while this loop runs — pushes go to the
        // spare, which is the live queue).
        let mut i = 0usize;
        while i < len {
            let peek_target = |k: usize| -> Option<Entity> {
                if k < len {
                    insert_target(unsafe { &*base.add(k) })
                } else {
                    None
                }
            };
            if let Some(entity) = insert_target(unsafe { &*base.add(i) }) {
                if peek_target(i + 1) == Some(entity) {
                    group.clear();
                    group.push(unsafe { std::ptr::read(base.add(i)) });
                    i += 1;
                    while peek_target(i) == Some(entity) {
                        group.push(unsafe { std::ptr::read(base.add(i)) });
                        i += 1;
                    }
                    self.apply_insert_group(world, entity, &mut group, &mut parts);
                    continue;
                }
            }
            let cmd = unsafe { std::ptr::read(base.add(i)) };
            i += 1;
            // A batch of consecutive spawns of the SAME type `B` (the same `&'static SpawnVtable`)
            // — one bulk-apply with a single archetype resolve instead of a per-spawn `spawn_at`.
            // Spawns of different types, or interleaved with other commands (e.g. `with_children`
            // → Spawn+AddRelation), are not grouped (`items.len()==1` ⇒ single path, no
            // regression). Closes the `commands_spawn` gap vs Bevy.
            if let Command::Spawn {
                entity,
                offset,
                vtable,
            } = cmd
            {
                let mut items: smallvec::SmallVec<[(Entity, u32); 16]> = smallvec::SmallVec::new();
                items.push((entity, offset));
                while i < len {
                    let same = matches!(
                        unsafe { &*base.add(i) },
                        Command::Spawn { vtable: v, .. } if std::ptr::eq(*v, vtable)
                    );
                    if !same {
                        break;
                    }
                    if let Command::Spawn { entity, offset, .. } =
                        unsafe { std::ptr::read(base.add(i)) }
                    {
                        items.push((entity, offset));
                    }
                    i += 1;
                }
                if items.len() == 1 {
                    // A single spawn — the single path without the bulk's Vec allocations.
                    unsafe { (vtable.apply)(self.arena.get_ptr(offset), world, entity) };
                } else {
                    // SAFETY: all items are one type `B` (the same vtable address; the constants
                    // differ by content per `B`, so the linker cannot merge two of them); their
                    // bundles are valid in the arena.
                    unsafe { (vtable.apply_batch)(world, &items, &self.arena) };
                }
                continue;
            }
            self.apply_one(cmd, world);
        }
        self.arena.reset();
        // The drained buffer goes back to whichever slot is empty: normally it becomes the live
        // queue again (the spare stayed empty), and only if the pass queued something re-entrantly
        // does it become the spare. Either way both buffers keep their capacity, so the steady
        // state allocates nothing.
        queue.clear();
        if self.queue.is_empty() {
            self.spare = std::mem::replace(&mut self.queue, queue);
        } else {
            self.spare = queue;
        }
    }

    /// Apply a group of insert/insert_raw on one entity with a single archetype move.
    fn apply_insert_group(
        &self,
        world: &mut World,
        entity: Entity,
        group: &mut smallvec::SmallVec<[Command; 8]>,
        parts: &mut smallvec::SmallVec<[(ComponentId, *const u8, Tick); 8]>,
    ) {
        let tick = world.current_tick();
        parts.clear();
        for cmd in group.iter() {
            match cmd {
                Command::Insert { offset, vtable, .. } => {
                    let cid = (vtable.cid)(&mut world.registry);
                    parts.push((cid, self.arena.get_ptr(*offset) as *const u8, tick));
                }
                Command::InsertRaw(raw) => {
                    parts.push((raw.component_id, raw.data.as_ptr(), raw.tick));
                }
                _ => unreachable!("an insert group contains only Insert/InsertRaw"),
            }
        }

        if world.insert_parts(entity, parts) {
            // Values were copied into the world's ownership: we do NOT drop the typed payloads
            // (equivalent to ptr::read + forget); the Vec<u8> from InsertRaw is just bytes.
            group.clear();
        } else {
            // Entity is dead — we free the typed payloads, as world.insert
            // would have dropped the value on an early return.
            for cmd in group.drain(..) {
                if let Command::Insert { offset, vtable, .. } = cmd {
                    unsafe { (vtable.drop)(self.arena.get_ptr(offset)) };
                }
            }
        }
    }

    /// Apply a single command (outside of groups).
    fn apply_one(&self, cmd: Command, world: &mut World) {
        {
            match cmd {
                Command::Spawn {
                    entity,
                    offset,
                    vtable,
                } => unsafe {
                    (vtable.apply)(self.arena.get_ptr(offset), world, entity);
                },
                Command::Insert {
                    entity,
                    offset,
                    vtable,
                } => unsafe {
                    (vtable.apply)(self.arena.get_ptr(offset), world, entity);
                },
                Command::Remove {
                    entity,
                    component_id,
                } => {
                    world.remove_raw(entity, component_id);
                }
                // SAFETY: remove_fn is a valid function pointer created in remove::<T>.
                // Calling the type-specialized function world.remove::<T>(entity) is safe,
                // since T is statically fixed at command creation.
                Command::RemoveTyped { entity, remove_fn } => unsafe {
                    remove_fn(entity, world);
                },
                Command::InsertRaw(raw) => {
                    let InsertRawCmd {
                        entity,
                        component_id,
                        data,
                        tick,
                    } = *raw;
                    world.insert_raw(entity, component_id, data, tick);
                }
                Command::Despawn(entity) => {
                    // §0.2a (B7): a queued despawn whose target is already gone by
                    // apply time (double-despawn, or a cascade removed it first)
                    // silently no-ops. Surface it — the caller queued a despawn
                    // that did nothing.
                    if !world.despawn(entity) {
                        crate::anomaly!(
                            world, crate::Severity::Warn, "Commands::despawn",
                            Some(entity), None,
                            "no-op (already despawned?)"
                        );
                    }
                }
                Command::SpawnFromTemplate(tpl) => {
                    let SpawnFromTemplateCmd { name, params } = *tpl;
                    // §0.2a (B10): a queued spawn of an unregistered template name
                    // (typo, or the template was never registered) silently spawns
                    // nothing. Surface it.
                    if world.spawn_template_with(&name, &params).is_none() {
                        crate::anomaly!(
                            world, crate::Severity::Warn, "Commands::spawn_template",
                            None, None,
                            "no template registered under name \"{name}\"; nothing spawned"
                        );
                    }
                }
                Command::Apply(f) => {
                    f(world);
                }
                Command::AddRelation {
                    subject,
                    target,
                    apply,
                } => {
                    apply(world, subject, target);
                }
                Command::RemoveRelation {
                    subject,
                    target,
                    apply,
                } => {
                    apply(world, subject, target);
                }
            }
        }
    }

    /// The number of queued commands not yet applied.
    #[inline]
    pub fn len(&self) -> usize {
        self.queue.len()
    }
    /// Whether no command is queued.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// Reset for SLOT REUSE across scheduler stages — [`clear`](Self::clear)
    /// (drops any unapplied payloads, reclaims reservations; the queue and arena
    /// keep their capacity) plus unbinding the reserver, so a stale id block
    /// cannot leak into a stage that did not seed one (which would break
    /// run-to-run deterministic entity ids).
    pub fn reset_for_reuse(&mut self) {
        self.clear();
        self.reserver = None;
    }

    /// Clear without applying — correctly drops the typed data in the arena
    pub fn clear(&mut self) {
        // B5: reclaim reservations from `spawn().id()` that will never be applied.
        self.abandon_queued_reservations();
        for cmd in self.queue.drain(..) {
            match cmd {
                Command::Spawn { offset, vtable, .. } => unsafe {
                    (vtable.drop)(self.arena.get_ptr(offset));
                },
                Command::Insert { offset, vtable, .. } => unsafe {
                    (vtable.drop)(self.arena.get_ptr(offset));
                },
                // RemoveTyped / Remove / InsertRaw store no data in the bump arena — nothing to drop
                Command::RemoveTyped { .. } => {}
                Command::Remove { .. } => {}
                Command::InsertRaw(_) => {}
                Command::AddRelation { .. } => {}
                Command::RemoveRelation { .. } => {}
                _ => {}
            }
        }
        self.arena.reset();
    }

    /// B5: return reservations from un-applied `spawn().id()` calls to the allocator.
    ///
    /// A reserver-bound `Commands` (the system path) that is dropped or cleared with
    /// queued `Spawn`s never materializes those ids — they advanced the shared
    /// high-water / consumed lease slots. Without returning them the id-space leaks
    /// (TD-40 fixed only the *count*, not the leak). We hand the reserved indices to
    /// the reserver's abandoned queue; the allocator reclaims them on the next
    /// [`flush`](crate::entity::EntityAllocator::flush). A no-op without a reserver
    /// (standalone `Commands` reserve `PLACEHOLDER`, which owns no id) or with no
    /// queued spawns (the common post-`apply` case: `apply` empties the queue).
    fn abandon_queued_reservations(&self) {
        let Some(reserver) = &self.reserver else { return };
        let reserved: Vec<Entity> = self
            .queue
            .iter()
            .filter_map(|cmd| match cmd {
                Command::Spawn { entity, .. } if *entity != Entity::PLACEHOLDER => Some(*entity),
                _ => None,
            })
            .collect();
        if reserved.is_empty() {
            return;
        }
        reserver.abandon(&reserved);
    }
}

/// An entity builder in the [`Commands`] queue — chaining components, relations and **children**
/// declaratively, in a plain-fn (1:1 Bevy `EntityCommands`). Returned by
/// [`Commands::spawn`]/[`Commands::entity`].
///
/// ```ignore
/// fn setup(cmd: &mut Commands) {
///     cmd.spawn((Transform::default(), Name("ring")))
///         .with_children(|c| {
///             c.spawn((Transform::default(), Fox));   // ChildOf → ring automatically
///             c.spawn((Transform::default(), Fox));
///         });
/// }
/// ```
pub struct EntityCommands<'a> {
    commands: &'a mut Commands,
    entity: Entity,
}

impl EntityCommands<'_> {
    /// The id of this entity. A real cross-frame `Entity` if Commands is bound to the world (the
    /// system path); otherwise `Entity::PLACEHOLDER` (standalone Commands without a reserver).
    #[inline]
    pub fn id(&self) -> Entity {
        self.entity
    }

    /// B6: panic if this builder wraps a `PLACEHOLDER` id — i.e. `spawn()` on a
    /// standalone `Commands` with no reserver. Such a builder cannot chain deferred
    /// ops (insert / relations / children): the real id is allocated only at apply
    /// time, so the chained command would target `PLACEHOLDER` and be **silently
    /// lost**. A loud panic (§0.2a) beats silent data loss. Fixes: use world-attached
    /// Commands (`SystemContext::commands`, which binds a reserver so `spawn().id()`
    /// is a real id), or pass the whole bundle to `spawn((..))` up front instead of
    /// chaining. `cmd.entity(real)` is unaffected (its id is a real entity).
    #[inline]
    #[track_caller]
    fn assert_bound(&self, op: &str) {
        assert!(
            self.entity != Entity::PLACEHOLDER,
            "EntityCommands::{op} on a PLACEHOLDER id: a standalone Commands (no reserver) \
             cannot chain deferred ops onto spawn() — the spawned id is unknown until apply, \
             so the op would be silently lost. Use world-attached Commands \
             (SystemContext::commands), or spawn the full bundle at once."
        );
    }

    /// Attach a component (deferred). 1:1 Bevy `EntityCommands::insert`.
    #[inline]
    #[track_caller]
    pub fn insert<T: Component + Send + 'static>(self, component: T) -> Self {
        self.assert_bound("insert");
        self.commands.insert(self.entity, component);
        self
    }

    /// Remove a component (deferred).
    #[inline]
    #[track_caller]
    pub fn remove<T: Component + Send + 'static>(self) -> Self {
        self.assert_bound("remove");
        self.commands.remove::<T>(self.entity);
        self
    }

    /// Add a relation `self —kind→ target` (deferred).
    #[inline]
    #[track_caller]
    pub fn add_relation<R: RelationKind>(self, kind: R, target: Entity) -> Self {
        self.assert_bound("add_relation");
        self.commands.add_relation(self.entity, kind, target);
        self
    }

    /// Make `self` a child of `parent` (the [`ChildOf`](crate::relations::ChildOf) relation).
    #[inline]
    #[track_caller]
    pub fn set_parent(self, parent: Entity) -> Self {
        self.assert_bound("set_parent");
        self.commands
            .add_relation(self.entity, crate::relations::ChildOf, parent);
        self
    }

    /// Adopt an ALREADY existing `child` (the `ChildOf` relation child → self). Unlike
    /// [`with_children`](Self::with_children) (which spawns new ones), this binds an existing entity
    /// — needed by the editor/gameplay for reparenting. 1:1 Bevy `EntityCommands::add_child`.
    #[inline]
    #[track_caller]
    pub fn add_child(self, child: Entity) -> Self {
        self.assert_bound("add_child");
        self.commands
            .add_relation(child, crate::relations::ChildOf, self.entity);
        self
    }

    /// Adopt a set of existing entities (see [`add_child`](Self::add_child)).
    #[track_caller]
    pub fn add_children(self, children: &[Entity]) -> Self {
        self.assert_bound("add_children");
        for &child in children {
            self.commands
                .add_relation(child, crate::relations::ChildOf, self.entity);
        }
        self
    }

    /// Detach `self` from its parent (remove its `ChildOf` relation). The parent is resolved on
    /// apply (its id need not be known). 1:1 Bevy `EntityCommands::remove_parent`.
    #[track_caller]
    pub fn remove_parent(self) -> Self {
        self.assert_bound("remove_parent");
        let entity = self.entity;
        self.commands.add(move |world: &mut World| {
            if let Some(parent) = world.target_of(entity, crate::relations::ChildOf) {
                world.remove_relation(entity, crate::relations::ChildOf, parent);
            }
        });
        self
    }

    /// Detach ALL children of `self` (remove their `ChildOf` → self relations) without deleting
    /// them. The children are resolved on apply. 1:1 Bevy `EntityCommands::clear_children`.
    #[track_caller]
    pub fn clear_children(self) -> Self {
        self.assert_bound("clear_children");
        let parent = self.entity;
        self.commands.add(move |world: &mut World| {
            let kids: Vec<Entity> = world.targets_of(crate::relations::ChildOf, parent).collect();
            for child in kids {
                world.remove_relation(child, crate::relations::ChildOf, parent);
            }
        });
        self
    }

    /// Spawn children of this entity declaratively (1:1 Bevy `with_children`). Each `c.spawn(...)`
    /// automatically gets a [`ChildOf`](crate::relations::ChildOf) → this entity relation. Nesting
    /// of arbitrary depth (a child also returns [`EntityCommands`] with its own `with_children`).
    #[track_caller]
    pub fn with_children(self, f: impl FnOnce(&mut ChildSpawner)) -> Self {
        self.assert_bound("with_children");
        let parent = self.entity;
        {
            let mut spawner = ChildSpawner {
                commands: &mut *self.commands,
                parent,
            };
            f(&mut spawner);
        }
        self
    }

    /// Destroy this entity (deferred).
    #[inline]
    #[track_caller]
    pub fn despawn(self) {
        self.assert_bound("despawn");
        self.commands.despawn(self.entity);
    }
}

/// A child spawner inside [`EntityCommands::with_children`]. Each [`ChildSpawner::spawn`] attaches
/// a `ChildOf` → parent relation.
pub struct ChildSpawner<'a> {
    commands: &'a mut Commands,
    parent: Entity,
}

impl ChildSpawner<'_> {
    /// Spawn a child (the `ChildOf` → parent relation is added automatically). Returns the child's
    /// [`EntityCommands`] — you can nest another `with_children`.
    pub fn spawn<B: Bundle + Send + 'static>(&mut self, bundle: B) -> EntityCommands<'_> {
        // `.id()` copies the id and drops the temporary builder → the borrow is released before add_relation.
        let child = self.commands.spawn(bundle).id();
        self.commands
            .add_relation(child, crate::relations::ChildOf, self.parent);
        EntityCommands {
            commands: self.commands,
            entity: child,
        }
    }
}

impl Drop for Commands {
    fn drop(&mut self) {
        // A queue dropped with commands in it loses them: say so. `clear` is the way to discard
        // on purpose. There is no world here to report to - a queue does not belong to one until
        // it is applied - so this is a log line, as in Bevy's command queue. It used to be said
        // only for queued spawns, so a dropped insert or despawn went unremarked.
        if !self.queue.is_empty() {
            crate::warn_once!(
                "Commands dropped with {} command(s) never applied - they are lost; {}",
                self.queue.len(),
                "apply the queue to a world, or clear() it to discard on purpose",
            );
        }
        // B5: reclaim reservations from `spawn().id()` that were never applied.
        self.abandon_queued_reservations();
        // Drop the typed data in the arena before deallocating the buffer
        for cmd in self.queue.drain(..) {
            match cmd {
                Command::Spawn { offset, vtable, .. } => unsafe {
                    (vtable.drop)(self.arena.get_ptr(offset));
                },
                Command::Insert { offset, vtable, .. } => unsafe {
                    (vtable.drop)(self.arena.get_ptr(offset));
                },
                // RemoveTyped / Remove / InsertRaw store no data in the bump arena — nothing to drop
                Command::RemoveTyped { .. } => {}
                Command::Remove { .. } => {}
                Command::InsertRaw(_) => {}
                Command::AddRelation { .. } => {}
                Command::RemoveRelation { .. } => {}
                _ => {}
            }
        }
        // CommandArena::drop() deallocates the backing buffer
    }
}

impl Default for Commands {
    fn default() -> Self {
        Self::new()
    }
}

// ── Tests ────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::component::Component;
    use crate::entity::Entity;

    #[derive(Clone, Copy)]
    struct Pos(f32);
    impl Component for Pos {}

    #[derive(Clone, Copy)]
    struct Vel(f32);
    impl Component for Vel {}

    // ── Basic commands ─────────────────────────────────────────

    #[test]
    fn commands_spawn_entity() {
        let mut world = World::new();
        let mut cmds = Commands::new();

        cmds.spawn((Pos(1.0),));
        assert_eq!(cmds.len(), 1);
        cmds.apply(&mut world);
        assert_eq!(cmds.len(), 0);

        // Verify the entity was created with the component
        let query = crate::query::Query::<&Pos>::new(&world);
        let mut count = 0;
        query.for_each(|_, pos| {
            count += 1;
            assert_eq!(pos.0, 1.0);
        });
        assert_eq!(count, 1);
    }

    #[test]
    fn commands_spawn_id_is_real_entity_and_alive_after_apply() {
        let mut world = World::new();
        let mut cmds = Commands::new();
        cmds.set_reserver(world.entity_reserver());

        // With a reserver, `spawn().id()` returns a real id immediately.
        let e = cmds.spawn((Pos(7.0),)).id();
        assert_ne!(e, Entity::PLACEHOLDER);
        // Before apply — reserved but not alive (like Bevy before the sync point).
        assert!(!world.is_alive(e), "reserved entity is not alive before apply");

        cmds.apply(&mut world);
        assert!(world.is_alive(e), "entity is alive after apply");
        assert_eq!(world.get::<Pos>(e).unwrap().0, 7.0);
    }

    /// B5: a reserver-bound `Commands` dropped WITHOUT `apply` returns its
    /// `spawn().id()` reservations to the allocator, so the id-space stays bounded — a
    /// fresh `Commands` reuses those indices instead of growing past them.
    #[test]
    fn dropped_commands_reservations_are_reclaimed() {
        let mut world = World::new();
        {
            let mut cmds = Commands::new();
            cmds.set_reserver(world.entity_reserver());
            let a = cmds.spawn((Pos(1.0),)).id();
            let b = cmds.spawn((Pos(2.0),)).id();
            let c = cmds.spawn((Pos(3.0),)).id();
            assert_eq!([a.index, b.index, c.index], [0, 1, 2]);
            // `cmds` dropped here without apply → abandons indices 0,1,2.
        }
        world.flush_reserved();

        // A fresh Commands reuses the abandoned indices rather than growing to 3,4,5.
        let mut cmds2 = Commands::new();
        cmds2.set_reserver(world.entity_reserver());
        let reused: std::collections::HashSet<u32> = (0..3)
            .map(|i| cmds2.spawn((Pos(i as f32),)).id().index)
            .collect();
        assert_eq!(
            reused,
            [0, 1, 2].into_iter().collect(),
            "dropped reservations returned to the pool — id-space bounded"
        );
        cmds2.apply(&mut world);
        assert_eq!(world.entity_count(), 3, "only the applied entities are alive");
    }

    /// B6: chaining a deferred op onto `spawn()` from a STANDALONE Commands (no
    /// reserver → PLACEHOLDER id) panics loudly instead of silently losing the op.
    #[test]
    #[should_panic(expected = "PLACEHOLDER")]
    fn standalone_spawn_chained_insert_panics() {
        let mut cmds = Commands::new(); // no reserver
        // `spawn(bundle)` alone is fine; chaining `.insert` onto the PLACEHOLDER id is the bug.
        let _ = cmds.spawn((Pos(1.0),)).insert(Vel(2.0));
    }

    /// B6: `with_children` on a standalone spawn also panics (children would attach to
    /// a PLACEHOLDER parent).
    #[test]
    #[should_panic(expected = "PLACEHOLDER")]
    fn standalone_spawn_with_children_panics() {
        let mut cmds = Commands::new();
        let _ = cmds.spawn((Pos(1.0),)).with_children(|c| {
            c.spawn((Vel(1.0),));
        });
    }

    /// B6: the SAME chaining works when Commands is world-attached (a reserver makes
    /// `spawn().id()` a real id) — the guard targets only the broken standalone path.
    #[test]
    fn world_attached_spawn_chained_insert_works() {
        let mut world = World::new();
        let mut cmds = Commands::new();
        cmds.set_reserver(world.entity_reserver());
        let e = cmds.spawn((Pos(1.0),)).insert(Vel(2.0)).id();
        assert_ne!(e, Entity::PLACEHOLDER);
        cmds.apply(&mut world);
        assert_eq!(world.get::<Pos>(e).unwrap().0, 1.0);
        assert_eq!(world.get::<Vel>(e).unwrap().0, 2.0, "chained insert applied to the real id");
    }

    /// B6: a bare `spawn((..))` with the full bundle (no chaining) still works
    /// standalone — the guard does not fire on the non-chained path.
    #[test]
    fn standalone_spawn_full_bundle_still_works() {
        let mut world = World::new();
        let mut cmds = Commands::new(); // no reserver
        cmds.spawn((Pos(3.0), Vel(4.0))); // full bundle up front — no chaining
        cmds.apply(&mut world);
        let mut count = 0;
        crate::query::Query::<(&Pos, &Vel)>::new(&world)
            .for_each(|_, (p, v)| {
                count += 1;
                assert_eq!((p.0, v.0), (3.0, 4.0));
            });
        assert_eq!(count, 1, "standalone full-bundle spawn materialized correctly");
    }

    /// B5: `clear()` reclaims reservations too (same path as drop).
    #[test]
    fn cleared_commands_reservations_are_reclaimed() {
        let mut world = World::new();
        let mut cmds = Commands::new();
        cmds.set_reserver(world.entity_reserver());
        let a = cmds.spawn((Pos(1.0),)).id();
        let b = cmds.spawn((Pos(2.0),)).id();
        assert_eq!([a.index, b.index], [0, 1]);
        cmds.clear();
        world.flush_reserved();

        // Reuse after clear.
        let c = cmds.spawn((Pos(9.0),)).id();
        assert!(c.index < 2, "cleared reservation index reused (bounded id-space)");
    }

    #[test]
    fn entity_commands_with_children_wires_childof() {
        use crate::relations::ChildOf;
        let mut world = World::new();
        let mut cmds = Commands::new();
        cmds.set_reserver(world.entity_reserver());

        let parent = cmds
            .spawn((Pos(0.0),))
            .with_children(|c| {
                c.spawn((Vel(1.0),));
                c.spawn((Vel(2.0),));
            })
            .id();
        cmds.apply(&mut world);

        let kids: Vec<Entity> = world.targets_of(ChildOf, parent).collect();
        assert_eq!(kids.len(), 2, "both children are linked ChildOf → parent");
        for k in kids {
            assert!(world.get::<Vel>(k).is_some(), "the child carries its own component");
            assert_eq!(
                world.target_of(k, ChildOf),
                Some(parent),
                "the target of the ChildOf relation is the parent"
            );
        }
    }

    #[test]
    fn spawn_batch_reserves_distinct_ids_and_applies() {
        let mut world = World::new();
        let mut cmds = Commands::new();
        cmds.set_reserver(world.entity_reserver());

        let ids = cmds.spawn_batch((0..100).map(|i| (Pos(i as f32),)));
        assert_eq!(ids.len(), 100);
        let uniq: std::collections::HashSet<_> = ids.iter().collect();
        assert_eq!(uniq.len(), 100, "batch ids are unique (a single reservation)");
        assert!(ids.iter().all(|&e| e != Entity::PLACEHOLDER));

        cmds.apply(&mut world);
        for (i, &e) in ids.iter().enumerate() {
            assert!(world.is_alive(e), "entity {i} is alive after apply");
            assert_eq!(world.get::<Pos>(e).unwrap().0, i as f32);
        }
    }

    #[test]
    fn entity_commands_reparent_existing_entities() {
        use crate::relations::ChildOf;
        let mut world = World::new();
        let parent = world.spawn((Pos(0.0),));
        let a = world.spawn((Vel(1.0),));
        let b = world.spawn((Vel(2.0),));

        let mut cmds = Commands::new();
        cmds.set_reserver(world.entity_reserver());

        // Adopt existing a, b.
        cmds.entity(parent).add_children(&[a, b]);
        cmds.apply(&mut world);
        assert_eq!(world.target_of(a, ChildOf), Some(parent));
        assert_eq!(world.target_of(b, ChildOf), Some(parent));

        // Detach a from its parent.
        cmds.entity(a).remove_parent();
        cmds.apply(&mut world);
        assert_eq!(world.target_of(a, ChildOf), None);

        // Detach all children of parent (removes b) without deleting them.
        cmds.entity(parent).clear_children();
        cmds.apply(&mut world);
        assert_eq!(world.target_of(b, ChildOf), None);
        assert!(world.is_alive(b), "clear_children does NOT delete children");
    }

    #[test]
    fn commands_insert_and_remove_component() {
        let mut world = World::new();
        let entity = world.spawn((Pos(0.0),));

        let mut cmds = Commands::new();
        cmds.insert(entity, Vel(5.0));
        cmds.apply(&mut world);

        let vel = world.get::<Vel>(entity).unwrap();
        assert_eq!(vel.0, 5.0);

        cmds.remove::<Vel>(entity);
        cmds.apply(&mut world);
        assert!(world.get::<Vel>(entity).is_none());
    }

    #[test]
    fn commands_despawn_entity() {
        let mut world = World::new();
        let entity = world.spawn((Pos(0.0),));

        let mut cmds = Commands::new();
        cmds.despawn(entity);
        cmds.apply(&mut world);

        assert!(world.get::<Pos>(entity).is_none());
    }

    #[test]
    fn commands_insert_raw_and_remove_raw() {
        let mut world = World::new();
        world.register_component::<Vel>();
        let vel_id = world.registry().get_id::<Vel>().unwrap();

        let entity = world.spawn((Pos(0.0),));

        let mut cmds = Commands::new();
        // insert_raw with raw bytes
        let vel_val: Vel = Vel(7.0);
        let data = unsafe {
            let ptr = &vel_val as *const Vel as *const u8;
            std::slice::from_raw_parts(ptr, std::mem::size_of::<Vel>()).to_vec()
        };
        let tick = world.current_tick();
        cmds.insert_raw(entity, vel_id, data, tick);
        cmds.apply(&mut world);

        let vel = world.get::<Vel>(entity).unwrap();
        assert_eq!(vel.0, 7.0);

        cmds.remove_raw(entity, vel_id);
        cmds.apply(&mut world);
        assert!(world.get::<Vel>(entity).is_none());
    }

    #[test]
    fn commands_apply_clears_queue() {
        let mut world = World::new();
        let mut cmds = Commands::new();

        cmds.spawn((Pos(0.0),));
        cmds.spawn((Pos(1.0),));
        assert_eq!(cmds.len(), 2);

        cmds.apply(&mut world);
        assert_eq!(cmds.len(), 0);
        assert!(cmds.is_empty());
    }

    #[test]
    fn commands_clear_drops_without_apply() {
        let mut cmds = Commands::new();
        cmds.spawn((Pos(1.0),));
        cmds.spawn((Pos(2.0),));
        assert_eq!(cmds.len(), 2);

        cmds.clear();
        assert_eq!(cmds.len(), 0);
        assert!(cmds.is_empty());
    }

    #[test]
    fn commands_spawn_from_template() {
        use crate::entity::Entity;
        use crate::template::{EntityTemplate, TemplateParams};

        #[derive(Clone)]
        struct TestTemplate;
        impl Component for TestTemplate {}

        impl EntityTemplate for TestTemplate {
            fn spawn(&self, world: &mut World, _params: &TemplateParams) -> Entity {
                world.spawn((Pos(99.0),))
            }
        }

        let mut world = World::new();
        world.register_template("test", TestTemplate);

        let mut cmds = Commands::new();
        cmds.spawn_template("test");
        cmds.apply(&mut world);

        let query = crate::query::Query::<&Pos>::new(&world);
        let mut count = 0;
        query.for_each(|_, pos| {
            count += 1;
            assert_eq!(pos.0, 99.0);
        });
        assert_eq!(count, 1);
    }

    #[test]
    fn commands_spawn_from_template_with_params() {
        use crate::template::{EntityTemplate, TemplateParam, TemplateParams};

        struct ParamVal;
        impl TemplateParam for ParamVal {
            type Value = f32;
        }

        struct ParamTemplate {
            default: f32,
        }
        impl Component for ParamTemplate {}

        impl EntityTemplate for ParamTemplate {
            fn spawn(&self, world: &mut World, params: &TemplateParams) -> Entity {
                let val = params.get::<ParamVal>().copied().unwrap_or(self.default);
                world.spawn((Pos(val),))
            }
        }

        let mut world = World::new();
        world.register_component::<Pos>();
        world.register_template("param_test", ParamTemplate { default: 5.0 });

        let mut cmds = Commands::new();
        cmds.spawn_template_with("param_test", TemplateParams::new().set::<ParamVal>(42.0f32));
        cmds.apply(&mut world);

        let query = crate::query::Query::<&Pos>::new(&world);
        let mut found = None;
        query.for_each(|_, pos| found = Some(pos.0));
        assert_eq!(found, Some(42.0));
    }

    // ── Edge cases ─────────────────────────────────────────────

    #[test]
    fn commands_custom_add_fn() {
        let mut world = World::new();

        let mut cmds = Commands::new();
        cmds.add(|w| {
            w.insert_resource(Pos(100.0));
        });
        cmds.apply(&mut world);

        let res = world.resource::<Pos>();
        assert_eq!(res.0, 100.0);
    }

    #[test]
    fn commands_empty_apply_noop() {
        let mut world = World::new();
        let mut cmds = Commands::new();
        cmds.apply(&mut world); // must not panic
        assert!(cmds.is_empty());
    }

    #[test]
    fn commands_with_capacity() {
        let cmds = Commands::with_capacity(1000);
        assert_eq!(cmds.len(), 0);
        assert!(cmds.is_empty());
    }

    #[test]
    fn commands_multiple_spawns() {
        let mut world = World::new();
        let mut cmds = Commands::new();

        for i in 0..100 {
            cmds.spawn((Pos(i as f32),));
        }
        cmds.apply(&mut world);

        let query = crate::query::Query::<&Pos>::new(&world);
        let mut values: Vec<f32> = Vec::new();
        query.for_each(|_, pos| values.push(pos.0));
        values.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(values.len(), 100);
        assert_eq!(values[0], 0.0);
        assert_eq!(values[99], 99.0);
    }

    #[test]
    fn commands_arena_reuse() {
        let mut world = World::new();
        let mut cmds = Commands::new();

        // First cycle: spawn many entities
        for _ in 0..10 {
            cmds.spawn((Pos(1.0),));
        }
        cmds.apply(&mut world);
        assert_eq!(cmds.len(), 0);

        // Second cycle: the arena is already allocated, reused without allocations
        for _ in 0..10 {
            cmds.spawn((Pos(2.0),));
        }
        cmds.apply(&mut world);
        assert_eq!(cmds.len(), 0);

        let query = crate::query::Query::<&Pos>::new(&world);
        let count = query.iter().count();
        assert_eq!(count, 20);
    }

    /// What CMD-RECORD-0830 actually buys, as a value a test can assert: a `Commands` that has
    /// applied once keeps its queue's room, so the second frame's ten thousand pushes reallocate
    /// nothing. `apply` used to consume the queue with `into_iter` and hand the allocation to the
    /// iterator; the probe measured the regrowth at 6.7 ns per insert, and the cell cannot see it
    /// at all (`commands_insert` builds a fresh `Commands` per pass).
    ///
    /// Asserted on CAPACITY and not on a timing, because a timing gate on a few nanoseconds is a
    /// gate whose own spread is its verdict.
    #[test]
    fn a_commands_that_applied_once_keeps_its_queues_room() {
        #[derive(Clone, Copy)]
        struct C(u32);
        impl Component for C {}

        let mut world = World::new();
        let entities: Vec<Entity> = (0..256).map(|i| world.spawn((C(i),))).collect();

        let mut cmds = Commands::new();
        for (i, &e) in entities.iter().enumerate() {
            cmds.insert(e, C(i as u32 + 1000));
        }
        let held = cmds.queue.len();
        assert_eq!(held, entities.len(), "the queue did not hold what was recorded");
        cmds.apply(&mut world);

        assert!(cmds.queue.is_empty(), "apply left commands behind");
        assert!(
            cmds.queue.capacity() >= held,
            "apply threw the queue's allocation away: capacity {} after holding {held} commands \
             — the next frame regrows it from scratch",
            cmds.queue.capacity()
        );

        // And the second round still applies correctly through the reused buffer.
        for (i, &e) in entities.iter().enumerate() {
            cmds.insert(e, C(i as u32 + 2000));
        }
        cmds.apply(&mut world);
        for (i, &e) in entities.iter().enumerate() {
            assert_eq!(
                world.get::<C>(e).map(|c| c.0),
                Some(i as u32 + 2000),
                "entity {i} did not receive the second round"
            );
        }
    }

    /// The queue's width is the record half's cost, so the bound is a fact worth stating in a
    /// test as well as in a `const` assert: a reader who widens a variant should meet the number,
    /// not just a compile error in a file they were not editing.
    #[test]
    fn a_queued_command_is_no_wider_than_the_bound() {
        assert!(
            std::mem::size_of::<Command>() <= 32,
            "Command grew to {} bytes: a per-TYPE answer belongs in a &'static vtable and a rare \
             wide payload in a Box (CMD-RECORD-0830)",
            std::mem::size_of::<Command>()
        );
    }

    // ── W2-1: grouping of insert bursts ────────────────────────

    #[derive(Clone, Copy)]
    struct Acc(f32);
    impl Component for Acc {}
    #[derive(Clone, Copy)]
    struct Hp(f32);
    impl Component for Hp {}

    /// A burst of inserts on one entity is applied as a group: one archetype
    /// move, all components in place, values correct.
    #[test]
    fn commands_insert_burst_grouped_single_move() {
        let mut world = World::new();
        let entity = world.spawn((Pos(0.0),));

        let mut cmds = Commands::new();
        cmds.insert(entity, Vel(1.0));
        cmds.insert(entity, Acc(2.0));
        cmds.insert(entity, Hp(3.0));
        cmds.apply(&mut world);

        assert_eq!(world.get::<Vel>(entity).unwrap().0, 1.0);
        assert_eq!(world.get::<Acc>(entity).unwrap().0, 2.0);
        assert_eq!(world.get::<Hp>(entity).unwrap().0, 3.0);
        assert_eq!(world.get::<Pos>(entity).unwrap().0, 0.0, "the old component survived the move");
    }

    /// A duplicate component in the group: the LAST value survives (command
    /// order is preserved); the intermediate one is dropped.
    #[test]
    fn commands_insert_burst_duplicate_last_wins() {
        let mut world = World::new();
        let entity = world.spawn((Pos(0.0),));

        let mut cmds = Commands::new();
        cmds.insert(entity, Vel(1.0));
        cmds.insert(entity, Vel(2.0));
        cmds.insert(entity, Acc(9.0));
        cmds.apply(&mut world);

        assert_eq!(world.get::<Vel>(entity).unwrap().0, 2.0);
        assert_eq!(world.get::<Acc>(entity).unwrap().0, 9.0);
    }

    /// A group on a DEAD entity: the payloads are freed (no panic and no
    /// leak); the world is unchanged.
    #[test]
    fn commands_insert_burst_dead_entity_drops_payloads() {
        use std::sync::Arc;

        struct Holder(#[allow(dead_code)] Arc<()>);
        impl Component for Holder {}

        let mut world = World::new();
        let entity = world.spawn((Pos(0.0),));
        world.despawn(entity);

        let probe = Arc::new(());
        let mut cmds = Commands::new();
        cmds.insert(entity, Holder(probe.clone()));
        cmds.insert(entity, Holder(probe.clone()));
        cmds.apply(&mut world);

        assert_eq!(Arc::strong_count(&probe), 1, "the dead entity's payloads were dropped");
    }

    /// Grouping does not break ordering with other commands: inserts before
    /// the despawn are applied, and the despawn after kills the entity.
    #[test]
    fn commands_insert_burst_then_despawn_order_preserved() {
        let mut world = World::new();
        let entity = world.spawn((Pos(0.0),));

        let mut cmds = Commands::new();
        cmds.insert(entity, Vel(1.0));
        cmds.insert(entity, Acc(2.0));
        cmds.despawn(entity);
        cmds.apply(&mut world);

        assert!(world.get::<Pos>(entity).is_none(), "the despawn after the burst was applied");
    }

    /// W2-1 leak fix: insert OVER an existing component drops the old value
    /// (both in a group and individually).
    #[test]
    fn commands_insert_overwrite_drops_old_value() {
        use std::sync::Arc;

        struct Holder(#[allow(dead_code)] Arc<()>);
        impl Component for Holder {}

        let probe = Arc::new(());
        let mut world = World::new();
        let entity = world.spawn((Holder(probe.clone()),));
        assert_eq!(Arc::strong_count(&probe), 2);

        // A single insert over an existing one
        world.insert(entity, Holder(probe.clone()));
        assert_eq!(Arc::strong_count(&probe), 2, "the old value was dropped (single path)");

        // The group path (a burst with a duplicate over an existing one)
        let mut cmds = Commands::new();
        cmds.insert(entity, Holder(probe.clone()));
        cmds.insert(entity, Holder(probe.clone()));
        cmds.apply(&mut world);
        assert_eq!(Arc::strong_count(&probe), 2, "the group path drops the overwritten ones");

        world.despawn(entity);
        assert_eq!(Arc::strong_count(&probe), 1);
    }

    #[test]
    fn commands_preserves_tick() {
        let mut world = World::new();
        let mut cmds = Commands::new();

        let entity = world.spawn((Pos(0.0),));
        let _tick_before = world.current_tick();

        // Make a few changes
        cmds.insert(entity, Vel(5.0));
        cmds.apply(&mut world);

        let vel = world.get::<Vel>(entity).unwrap();
        assert_eq!(vel.0, 5.0);
    }

    // ── Arena alignment (B1) ───────────────────────────────────

    #[repr(align(16))]
    #[derive(Clone, Copy, PartialEq, Debug)]
    struct Aligned16([f32; 4]);
    impl Component for Aligned16 {}

    /// Direct arena check: a 16-aligned payload placed after a 1-aligned one must
    /// still come back 16-aligned. Deterministic (no Miri needed): `align_offset`
    /// is exact. On the pre-fix 8-aligned base this returned a base ≡ 8 (mod 16).
    #[test]
    fn arena_honors_payload_alignment_over_eight() {
        let mut arena = CommandArena::new();
        // A 1-byte payload first, so the next 16-aligned one lands at a non-trivial base.
        let _o0 = arena.alloc::<u8>(0xAB);
        let o16 = arena.alloc::<Aligned16>(Aligned16([1.0, 2.0, 3.0, 4.0]));
        let ptr = arena.get_ptr(o16);
        assert_eq!(
            ptr.align_offset(16),
            0,
            "16-aligned payload must be stored at a 16-aligned address"
        );
        // Value round-trips through the read path apply() uses.
        let v = unsafe { std::ptr::read(ptr as *const Aligned16) };
        assert_eq!(v, Aligned16([1.0, 2.0, 3.0, 4.0]));
    }

    /// Growing the alignment mid-stream must relocate earlier payloads to a base
    /// that still honors their (smaller) alignment.
    #[test]
    fn arena_alignment_growth_preserves_earlier_payloads() {
        let mut arena = CommandArena::new();
        let o_a = arena.alloc::<u64>(0x0102_0304_0506_0708);
        let o_b = arena.alloc::<Aligned16>(Aligned16([9.0, 8.0, 7.0, 6.0])); // forces base to 16
        let pa = arena.get_ptr(o_a);
        let pb = arena.get_ptr(o_b);
        assert_eq!(pa.align_offset(8), 0);
        assert_eq!(pb.align_offset(16), 0);
        assert_eq!(unsafe { std::ptr::read(pa as *const u64) }, 0x0102_0304_0506_0708);
        assert_eq!(
            unsafe { std::ptr::read(pb as *const Aligned16) },
            Aligned16([9.0, 8.0, 7.0, 6.0])
        );
    }

    /// End-to-end: an over-aligned component travels through the Commands arena
    /// (spawn + insert) and lands in the world intact. Under Miri this exercises
    /// the arena's alignment contract on the real apply path.
    #[test]
    fn commands_spawn_and_insert_over_aligned_component() {
        let mut world = World::new();
        let mut cmds = Commands::new();
        cmds.set_reserver(world.entity_reserver());

        let e = cmds.spawn((Pos(1.0), Aligned16([1.0, 2.0, 3.0, 4.0]))).id();
        cmds.apply(&mut world);
        assert_eq!(world.get::<Aligned16>(e), Some(&Aligned16([1.0, 2.0, 3.0, 4.0])));

        let e2 = world.spawn((Vel(0.0),));
        cmds.insert(e2, Aligned16([5.0, 6.0, 7.0, 8.0]));
        cmds.apply(&mut world);
        assert_eq!(world.get::<Aligned16>(e2), Some(&Aligned16([5.0, 6.0, 7.0, 8.0])));
    }
}

#[cfg(test)]
mod batch_spawn_unwind {
    //! The batch apply of spawn commands moves each bundle straight from the arena into its
    //! columns. The arena never drops a payload, so a panic part-way must leave every bundle not
    //! yet taken dropped by the batch itself - exactly once, none leaked, none dropped twice.
    use super::*;
    use crate::component::ComponentRegistry;
    use std::cell::Cell;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    struct Tracked(Arc<AtomicUsize>);
    impl Drop for Tracked {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    impl Component for Tracked {
        fn register_requires(reg: &mut ComponentRegistry) {
            reg.register_required::<Tracked, Bomb>();
        }
    }

    thread_local! {
        static BOMB_DEFAULTS: Cell<usize> = const { Cell::new(0) };
    }

    /// Required by `Tracked`: its default is written per row of the batch, after the row's own
    /// bundle - and the third one panics, inside the write loop. Not a ZST: a zero-sized
    /// requirement is never constructed (its column has no bytes to write).
    struct Bomb(#[allow(dead_code)] u8);
    impl Component for Bomb {}
    impl Default for Bomb {
        fn default() -> Self {
            let n = BOMB_DEFAULTS.with(|c| {
                c.set(c.get() + 1);
                c.get()
            });
            assert!(n != 3, "bomb: the third required default panics");
            Bomb(0)
        }
    }

    #[test]
    fn a_panic_mid_batch_drops_each_untaken_bundle_once() {
        let drops = Arc::new(AtomicUsize::new(0));
        let mut world = World::new();
        let mut cmds = Commands::new();
        for _ in 0..6 {
            cmds.spawn(Tracked(drops.clone()));
        }
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cmds.apply(&mut world)));
        assert!(res.is_err(), "the required default must panic inside the batch");
        // Rows 0..=2 were written into the columns before the panic (the rollback leaks their bytes,
        // as it always has - A6); bundles 3, 4, 5 were never taken from the arena and must be
        // dropped by the batch: three drops, not zero (a leak) and not more (a double drop).
        assert_eq!(drops.load(Ordering::Relaxed), 3, "each untaken bundle dropped exactly once");
    }

    #[test]
    fn a_whole_batch_moves_every_bundle_without_dropping_it() {
        BOMB_DEFAULTS.with(|c| c.set(100)); // past the bomb: no panic in this test
        let drops = Arc::new(AtomicUsize::new(0));
        let mut world = World::new();
        let mut cmds = Commands::new();
        for _ in 0..6 {
            cmds.spawn(Tracked(drops.clone()));
        }
        cmds.apply(&mut world);
        assert_eq!(drops.load(Ordering::Relaxed), 0, "a moved bundle is owned by its column, not dropped");
        assert_eq!(world.entity_count(), 6);
        drop(world);
        assert_eq!(drops.load(Ordering::Relaxed), 6, "the columns drop what they own");
    }
}
