//! `ScriptContext` — the bridge between the Lua functions and the world.
//!
//! # Lifetime and safety
//!
//! The context lives as long as its `ScriptEngine`, but it reaches the world only during a run:
//! the world is installed before `ScriptEngine::run` or a script system calls into Lua, and
//! removed right after. A Lua function that needs the world outside a run gets an error, or
//! nothing.
//!
//! # Deferred changes
//!
//! A script sees the world through a shared borrow, so structural changes cannot be applied
//! while it runs. Spawns, despawns, resource writes, events and `set_component` writes
//! accumulate in the context and are drained into a `Commands` buffer after the script (or the
//! script system) finishes.

use std::{
    collections::HashMap,
    ptr::NonNull,
};

use apex_core::{
    commands::Commands,
    component::ComponentId,
    entity::Entity,
    world::World,
};

use crate::iterators::QueryDesc;
use crate::registrar::{DeferredWorldOp, ResourceBinding, EventBinding};

// ── SpawnApplierFn ─────────────────────────────────────────────

/// Inserts one script-authored component onto a (reserved) entity via a
/// [`Commands`] buffer. Boxed per registered component type: the closure knows
/// the concrete `T`, converts the Lua value with `T::from_lua`, and queues a
/// typed `commands.insert(entity, T)`. Deferring through `Commands` (rather than
/// a direct `world.insert`) is what gives script spawns deterministic entity ids
/// (the per-system slot's D8b reserver) and keeps them sound under concurrency
/// (no `&mut World` from a script system).
type SpawnApplierFn = Box<dyn Fn(&mlua::Value, Entity, &mut Commands)>;

// ── ScriptSystemDecl ───────────────────────────────────────────

/// A phase-B script system declared from Lua via `system{ name, query, fn }`.
///
/// Holds the parsed query descriptors and a registry key for the Lua function.
/// The engine translates `descs` into a scheduler access declaration and builds
/// a NonSend runner that calls `fn` each frame.
pub(crate) struct ScriptSystemDecl {
    pub name:   String,
    pub descs:  Vec<QueryDesc>,
    pub fn_key: mlua::RegistryKey,
}

// ── DeclaredAccess ─────────────────────────────────────────────

/// The component ids a phase-B script system declared. Installed on the
/// `ScriptContext` for the duration of the system's run so `query`/`commit`
/// resolve ONLY declared components — an undeclared access is a scheduler-blind
/// live access and is refused loudly (§0.2a). `None` ⇒ the monolithic `run()`
/// fallback (one whole-world exclusive system), which is unrestricted.
#[derive(Default)]
pub(crate) struct DeclaredAccess {
    pub reads:  Vec<ComponentId>,
    pub writes: Vec<ComponentId>,
    /// Resources the system declared reading: the ones bound when it was registered.
    pub resources: Vec<std::any::TypeId>,
}

// ── ComponentBinding ───────────────────────────────────────────

/// Information about a component registered for scripting.
///
/// Holds component ↔ Lua conversion functions without being tied to a concrete type T.
#[derive(Clone)]
pub struct ComponentBinding {
    /// Component type name (matches the key in the query table)
    pub name: &'static str,
    /// ComponentId for lookup in archetypes
    pub id:   ComponentId,
    /// `TypeId` of the component. Needed to build a scheduler [`AccessDescriptor`](apex_core::access::AccessDescriptor)
    /// for a script system: conflict detection compares `TypeId` vectors
    /// (not `ComponentId`s), so a script's `Write:Position` must carry
    /// `TypeId::of::<Position>()` to conflict with a Rust `write<Position>`.
    pub type_id: std::any::TypeId,
    /// Read a component from `Column[row]` → `mlua::Value`
    pub read:  unsafe fn(*const u8, &mlua::Lua) -> mlua::Result<mlua::Value>,
    /// Write a component into `Column[row]` from `mlua::Value`; returns false if the type is wrong
    pub write: unsafe fn(*mut u8, &mlua::Value) -> bool,
}

/// A component that scripts reach through its JSON form: what a system's query needs to declare
/// it to the scheduler.
#[derive(Clone, Copy, Debug)]
pub(crate) struct JsonBinding {
    /// The component's id in the world.
    pub id: ComponentId,
    /// The component's `TypeId`, for the scheduler's access.
    pub type_id: std::any::TypeId,
}

// ── SpawnRequest ───────────────────────────────────────────────

/// A request to create an entity, formed from a script.
///
/// Holds a list of (name, RegistryKey) pairs — components for the new entity.
/// The RegistryKey allows deferring extraction of the mlua::Value until apply time.
pub struct SpawnRequest {
    /// List of components: (type name, RegistryKey with the Lua value)
    pub components: Vec<(String, mlua::RegistryKey)>,
}

// ── ScriptContext ──────────────────────────────────────────────

/// The bridge between a Lua script and the ECS world.
///
/// Stored in `Rc<RefCell<ScriptContext>>` inside `ScriptEngine`.
/// Accessed via `lua.set_app_data()` / `lua.app_data_ref()`.
pub struct ScriptContext {
    /// Current frame delta time — set by `ScriptEngine::run` or `ScriptEngine::set_delta_time`.
    pub delta_time: f32,

    /// Raw pointer to the world. Lives exactly within `run()`.
    /// `None` means we are outside `run()` — any access through a script
    /// returns an error instead of UB.
    world_ptr: Option<NonNull<World>>,

    /// Buffer of entities the script asked to despawn. Drained into a `Commands`
    /// buffer after the script finishes (deterministic, deferred structural op).
    pub(crate) deferred_despawns: Vec<Entity>,

    /// Buffer of spawn requests from scripts.
    pub(crate) deferred_spawns: Vec<SpawnRequest>,

    /// Per-component appliers used to insert a spawn request's components via a
    /// `Commands` buffer (name → applier). Owned here (not on `ScriptEngine`) so
    /// both the monolithic `run()` and a phase-B script-system runner share them.
    pub(crate) spawn_appliers: HashMap<String, SpawnApplierFn>,

    /// Registry of components accessible from scripts: name → binding
    pub(crate) bindings: HashMap<&'static str, ComponentBinding>,

    /// Components that scripts reach through their JSON form (`get_component` /
    /// `set_component`): name → (id, type). A system may declare them in its query.
    pub(crate) json_bindings: HashMap<String, JsonBinding>,

    /// Registry of resources accessible from scripts: name → binding
    pub(crate) resource_bindings: HashMap<&'static str, ResourceBinding>,

    /// Registry of events accessible from scripts: name → binding
    pub(crate) event_bindings: HashMap<&'static str, EventBinding>,

    /// Buffer of deferred resource writes: (type_name, RegistryKey)
    /// Applied after the script finishes.
    ///
    /// The key is stored as an owned `String`, not `&'static str`. Previously
    /// `write_resource` did `Box::leak(name)` on EVERY call, which caused a
    /// linear memory leak for a script writing a resource every frame (E3).
    /// The binding lookup is by string anyway, so an owned key is correct and does not leak.
    pub(crate) deferred_resource_writes: Vec<(String, mlua::RegistryKey)>,

    /// Buffer of deferred events: (type_name, RegistryKey)
    /// Applied after the script finishes. Owned `String` key — see E3
    /// in the comment on `deferred_resource_writes`.
    pub(crate) deferred_events: Vec<(String, mlua::RegistryKey)>,

    /// Buffer of deferred serde-path component writes (`set_component`, RT-2):
    /// (entity, component name, PARTIAL JSON value). The value is converted
    /// out of the VM at queue time (no RegistryKey needed — it is plain data),
    /// applied via the `Commands` buffer at the sync point.
    pub(crate) deferred_component_serde_writes: Vec<(Entity, String, serde_json::Value)>,

    /// Entity count — cached to avoid calling world through the ptr every time
    entity_count_cache: usize,

    /// Commit each row a query iterator yields without `commit(entity)`: when the iterator moves
    /// on, when its `for` loop ends, or at the end of the run (`iterators::create_query_iter`).
    pub auto_commit: bool,

    /// The uncommitted-row slots of the auto-committing iterators created in this run, flushed
    /// at its end (`iterators::flush_open_rows`).
    pub(crate) open_rows: Vec<crate::iterators::PendingRow>,

    /// Phase-B script systems declared this compile via `system{}` (drained by
    /// the engine when registering them with the scheduler).
    pub(crate) script_systems: Vec<ScriptSystemDecl>,

    /// The declared component access of the phase-B script system currently
    /// running (`None` for the monolithic `run()` fallback). `query`/`commit`
    /// refuse any component not in this set.
    pub(crate) declared: Option<DeclaredAccess>,

    /// The change window of the phase-B script system currently running - the tick at which it
    /// last ran (`None` for the monolithic `run()` fallback, which reads the world's). Its
    /// `Changed:`/`Added:` filters compare against it: the world's window inside a stage is the
    /// stage's, shared with every other system there (EXCL-CHANGED).
    pub(crate) change_window: Option<apex_core::Tick>,
}

impl ScriptContext {
    /// An empty context: no world installed, nothing bound, auto-commit off.
    pub fn new() -> Self {
        Self {
            delta_time:              0.0,
            world_ptr:               None,
            deferred_despawns:       Vec::new(),
            deferred_spawns:         Vec::new(),
            spawn_appliers:          HashMap::new(),
            bindings:                HashMap::new(),
            json_bindings:           HashMap::new(),
            resource_bindings:       HashMap::new(),
            event_bindings:          HashMap::new(),
            deferred_resource_writes: Vec::new(),
            deferred_events:         Vec::new(),
            deferred_component_serde_writes: Vec::new(),
            entity_count_cache:      0,
            auto_commit:             false,
            open_rows:               Vec::new(),
            script_systems:         Vec::new(),
            declared:                None,
            change_window:           None,
        }
    }

    // ── Lifetime management ────────────────────────────────────

    /// Set the world pointer from a SHARED `&World` before executing the script.
    ///
    /// Stored and only ever read back as `&World` (via
    /// [`world_ref`](Self::world_ref) — the `query`/`commit` declared-cell path and
    /// resource reads). A `&mut World` is NEVER derived from this pointer: every
    /// deferred WRITE (component commit, spawn/despawn, resource, event) goes
    /// through the declared-cell interior-mutable path or a `Commands` buffer, so
    /// the same setter is sound for both the monolithic `run()` (exclusive access)
    /// and a phase-B script system (the concurrent stage holds only `&World`, so a
    /// `&mut World` from this provenance would be UB).
    ///
    /// # Safety
    /// `world` must outlive every use of the pointer within this run (the ptr is
    /// cleared via [`clear_world_ptr`](Self::clear_world_ptr) before the borrow
    /// ends — see the module invariant).
    pub(crate) unsafe fn set_world_ptr(&mut self, world: &World) {
        self.world_ptr = Some(NonNull::new_unchecked(world as *const World as *mut World));
        self.entity_count_cache = world.entity_count();
        self.deferred_despawns.clear();
        self.deferred_spawns.clear();
        self.deferred_resource_writes.clear();
        self.deferred_events.clear();
        self.deferred_component_serde_writes.clear();
        self.open_rows.clear();
    }

    /// Reset the world pointer after the script finishes.
    pub(crate) fn clear_world_ptr(&mut self) {
        self.world_ptr = None;
    }

    // ── Phase-B declared access ────────────────────────────────

    /// Install the running script system's declared component access. While set,
    /// `query`/`commit` refuse any component not declared (§0.2a).
    pub(crate) fn set_declared_access(
        &mut self,
        reads: Vec<ComponentId>,
        writes: Vec<ComponentId>,
        resources: Vec<std::any::TypeId>,
    ) {
        self.declared = Some(DeclaredAccess { reads, writes, resources });
    }

    /// Clear the declared access (back to the unrestricted monolith default).
    pub(crate) fn clear_declared_access(&mut self) {
        self.declared = None;
        self.change_window = None;
    }

    /// Install the running script system's change window (see `change_window`); cleared with
    /// the declared access.
    pub(crate) fn set_change_window(&mut self, window: apex_core::Tick) {
        self.change_window = Some(window);
    }

    /// The base `Changed:`/`Added:` compare against: the running script system's window, or
    /// the world's for the monolithic `run()` fallback.
    pub(crate) fn change_window(&self, world: &World) -> apex_core::Tick {
        self.change_window.unwrap_or_else(|| world.last_run_tick())
    }

    /// Whether component `id` may be READ by the running script system. `true`
    /// when no declaration is installed (the monolithic `run()` fallback).
    pub(crate) fn declares_read(&self, id: ComponentId) -> bool {
        match &self.declared {
            None => true,
            Some(d) => d.reads.contains(&id) || d.writes.contains(&id),
        }
    }

    /// Whether component `id` may be WRITTEN by the running script system. `true`
    /// when no declaration is installed.
    pub(crate) fn declares_write(&self, id: ComponentId) -> bool {
        match &self.declared {
            None => true,
            Some(d) => d.writes.contains(&id),
        }
    }

    /// Drain the script systems declared this compile (for scheduler registration).
    pub(crate) fn take_script_systems(&mut self) -> Vec<ScriptSystemDecl> {
        std::mem::take(&mut self.script_systems)
    }


    /// Get `&World` — read-only (query iterators, resource reads). This is the
    /// ONLY way the stored pointer is dereferenced; no `&mut World` is ever
    /// derived from it (see [`set_world_ptr`](Self::set_world_ptr)).
    pub(crate) fn world_ref(&self) -> &World {
        unsafe {
            self.world_ptr
                .expect("ScriptContext::world_ref called outside run()")
                .as_ref()
        }
    }

    // ── API for Lua functions ─────────────────────────────────

    /// The frame's delta time, as the Lua function `delta_time()` returns it.
    pub fn delta_time(&self) -> f32 {
        self.delta_time
    }

    /// The number of entities in the world, counted when the world was installed for the current run;
    /// the Lua function `entity_count()` returns it.
    pub fn entity_count(&self) -> usize {
        self.entity_count_cache
    }

    /// Queues a spawn; the entity is created when the run's deferred effects are applied.
    pub fn queue_spawn(&mut self, request: SpawnRequest) {
        self.deferred_spawns.push(request);
    }

    /// Queues a despawn of `entity`, applied with the run's deferred effects.
    pub fn queue_despawn(&mut self, entity: Entity) {
        self.deferred_despawns.push(entity);
    }

    /// Queue a deferred serde-path component write (`set_component`).
    pub fn queue_component_serde_write(
        &mut self,
        entity: Entity,
        component: String,
        partial: serde_json::Value,
    ) {
        self.deferred_component_serde_writes.push((entity, component, partial));
    }

    /// Register a per-component spawn applier (see [`SpawnApplierFn`]).
    pub(crate) fn add_spawn_applier(&mut self, name: String, applier: SpawnApplierFn) {
        self.spawn_appliers.insert(name, applier);
    }

    /// Drain the buffered despawns and spawns into `commands` (a per-system slot
    /// for a script system, or a fresh buffer for the monolith). Despawns run
    /// first, then each spawn reserves an entity id from `commands` (deterministic
    /// via the D8b reserver) and its components are inserted via their appliers.
    /// The Lua values are extracted here (the caller holds the VM) and their
    /// registry slots freed.
    pub(crate) fn apply_structural_to_commands(&mut self, lua: &mlua::Lua, commands: &mut Commands) {
        for entity in std::mem::take(&mut self.deferred_despawns) {
            commands.despawn(entity);
        }

        for req in std::mem::take(&mut self.deferred_spawns) {
            // Reserve the entity up front (deterministic id via the reserver); the
            // temporary `EntityCommands` is dropped here so the applier can reborrow
            // `commands`.
            let entity = commands.spawn(()).id();
            for (key, reg_key) in req.components {
                let val: mlua::Value = match lua.registry_value(&reg_key) {
                    Ok(v) => v,
                    Err(e) => {
                        log::warn!("spawn: failed to extract value for '{}': {}", key, e);
                        let _ = lua.remove_registry_value(reg_key);
                        continue;
                    }
                };
                // Applier lookup tolerates casing / underscores (Position vs position).
                let key_lower = key.to_lowercase();
                let key_no_underscore: String = key_lower.chars().filter(|c| *c != '_').collect();
                let applier = self.spawn_appliers.get(&key_lower)
                    .or_else(|| self.spawn_appliers.get(&key_no_underscore))
                    .or_else(|| self.spawn_appliers.get(key.as_str()));
                match applier {
                    Some(applier) => applier(&val, entity, commands),
                    None => log::warn!("spawn: no handler for component '{}'", key),
                }
                let _ = lua.remove_registry_value(reg_key);
            }
        }

        // Serde-path component writes (RT-2) apply after spawns, in buffered
        // order — plain data, no VM access needed at apply time.
        for (entity, name, partial) in std::mem::take(&mut self.deferred_component_serde_writes) {
            commands.add(move |world: &mut apex_core::world::World| {
                crate::reflect::apply_component_json(world, entity, &name, &partial);
            });
        }
    }

    /// Extract each buffered resource write / event emission into a deferred
    /// world op (see [`DeferredWorldOp`]). The Lua values are read here (the
    /// caller holds the VM) and their registry slots freed. Resource writes come
    /// before events, in buffered order.
    fn drain_global_ops(&mut self, lua: &mlua::Lua) -> Vec<DeferredWorldOp> {
        let writes = std::mem::take(&mut self.deferred_resource_writes);
        let events = std::mem::take(&mut self.deferred_events);
        let mut ops: Vec<DeferredWorldOp> = Vec::with_capacity(writes.len() + events.len());

        for (type_name, key) in writes {
            if let Ok(val) = lua.registry_value::<mlua::Value>(&key) {
                if let Some(binding) = self.resource_bindings.get(type_name.as_str()) {
                    if let Some(op) = (binding.defer_write)(&val) {
                        ops.push(op);
                    }
                }
            }
            let _ = lua.remove_registry_value(key);
        }
        for (type_name, key) in events {
            if let Ok(val) = lua.registry_value::<mlua::Value>(&key) {
                if let Some(binding) = self.event_bindings.get(type_name.as_str()) {
                    if let Some(op) = (binding.defer_emit)(&val) {
                        ops.push(op);
                    }
                }
            }
            let _ = lua.remove_registry_value(key);
        }
        ops
    }

    /// Queue deferred resource writes + event emissions on a `Commands` buffer via
    /// `commands.add` — the script-SYSTEM path (no `&mut World` during the
    /// concurrent stage; the scheduler applies the per-system slot afterwards).
    pub(crate) fn apply_globals_to_commands(&mut self, lua: &mlua::Lua, commands: &mut Commands) {
        for op in self.drain_global_ops(lua) {
            commands.add(op);
        }
    }

    // ── Registration ──────────────────────────────────────────

    pub(crate) fn add_binding(&mut self, binding: ComponentBinding) {
        self.bindings.insert(binding.name, binding);
    }

    pub(crate) fn binding(&self, name: &str) -> Option<&ComponentBinding> {
        self.bindings.get(name)
    }

    pub(crate) fn add_resource_binding(&mut self, binding: ResourceBinding) {
        self.resource_bindings.insert(binding.name, binding);
    }

    #[allow(dead_code)]
    pub(crate) fn resource_binding(&self, name: &str) -> Option<&ResourceBinding> {
        self.resource_bindings.get(name)
    }

    pub(crate) fn add_event_binding(&mut self, binding: EventBinding) {
        self.event_bindings.insert(binding.name, binding);
    }

    #[allow(dead_code)]
    pub(crate) fn event_binding(&self, name: &str) -> Option<&EventBinding> {
        self.event_bindings.get(name)
    }

    // ── Resource access from Lua ──────────────────────────────

    /// Reads the bound resource named `type_name` as a Lua value, as the Lua function
    /// `read_resource` does.
    ///
    /// Returns `None` when no resource of that name is bound, the world holds no such resource, the
    /// conversion to Lua fails, or, inside a script system, the resource was bound after the system was
    /// registered (a warning is logged then).
    ///
    /// # Panics
    ///
    /// When the name is bound and no world is installed, that is, outside a run.
    pub fn read_resource(
        &self,
        lua: &mlua::Lua,
        type_name: &str,
    ) -> Option<mlua::Value> {
        let binding = self.resource_bindings.get(type_name)?;
        // CTX-READS: a script system declared the resources bound when it was registered; one
        // bound later is scheduler-blind - refuse loudly (§0.2a), as `get_component` does.
        if let Some(d) = &self.declared {
            if !d.resources.contains(&binding.type_id) {
                log::warn!(
                    "read_resource: '{}' was bound after the script system was registered, so the system does not declare it - register the systems again",
                    type_name
                );
                return None;
            }
        }
        let world = self.world_ref();
        (binding.read)(lua, world).ok()
    }

    /// Queue a deferred resource write, applied with the run's deferred effects.
    ///
    /// A name that no registered resource has is logged as a warning and ignored. Returns an error
    /// only when the Lua value cannot be stored in the VM's registry.
    pub fn write_resource(
        &mut self,
        lua: &mlua::Lua,
        type_name: &str,
        value: mlua::Value,
    ) -> mlua::Result<()> {
        if !self.resource_bindings.contains_key(type_name) {
            log::warn!("write_resource: resource '{}' is not registered", type_name);
            return Ok(());
        }
        let key = lua.create_registry_value(value)?;
        self.deferred_resource_writes.push((type_name.to_owned(), key));
        Ok(())
    }

    /// Queue a deferred event, sent with the run's deferred effects.
    ///
    /// A name that no registered event has is logged as a warning and ignored. Returns an error
    /// only when the Lua value cannot be stored in the VM's registry.
    pub fn emit_event(
        &mut self,
        lua: &mlua::Lua,
        type_name: &str,
        value: mlua::Value,
    ) -> mlua::Result<()> {
        if !self.event_bindings.contains_key(type_name) {
            log::warn!("emit_event: event '{}' is not registered", type_name);
            return Ok(());
        }
        let key = lua.create_registry_value(value)?;
        self.deferred_events.push((type_name.to_owned(), key));
        Ok(())
    }
}

impl Default for ScriptContext {
    fn default() -> Self { Self::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registrar::{ResourceBinding, EventBinding};

    fn dummy_resource_defer(_v: &mlua::Value) -> Option<DeferredWorldOp> { None }
    fn dummy_resource_read(_lua: &mlua::Lua, _w: &World) -> mlua::Result<mlua::Value> {
        Ok(mlua::Value::Nil)
    }
    fn dummy_event_defer(_v: &mlua::Value) -> Option<DeferredWorldOp> { None }

    /// E3: `write_resource` must NOT leak memory per call. Previously each call
    /// did `Box::leak(name)`, so a script writing the same resource every frame
    /// leaked linearly. The deferred buffer now owns the name as a `String`, so
    /// repeated calls with the SAME name allocate no permanent per-call storage.
    ///
    /// We assert the observable contract: N calls with one name produce exactly N
    /// queued writes, each carrying the correct owned name (round-trip), and the
    /// set of DISTINCT queued names stays at 1 (no name explosion / interning bug).
    #[test]
    fn write_resource_does_not_leak_per_call() {
        let lua = mlua::Lua::new();
        let mut ctx = ScriptContext::new();
        ctx.add_resource_binding(ResourceBinding {
            name:  "Score",
            type_id: std::any::TypeId::of::<u32>(),
            read:  dummy_resource_read,
            defer_write: dummy_resource_defer,
        });

        const N: usize = 100;
        for _ in 0..N {
            ctx.write_resource(&lua, "Score", mlua::Value::Integer(1))
                .expect("queued");
        }

        // One queued write per call — round-trip of the name is intact.
        assert_eq!(ctx.deferred_resource_writes.len(), N);
        assert!(ctx.deferred_resource_writes.iter().all(|(n, _)| n == "Score"));

        // Only ONE distinct name across all calls: repeated same-name writes do
        // not grow a per-call leaked/interned name table.
        let distinct: std::collections::HashSet<&str> = ctx
            .deferred_resource_writes
            .iter()
            .map(|(n, _)| n.as_str())
            .collect();
        assert_eq!(distinct.len(), 1);
    }

    /// E3 (events): same no-leak contract for `emit_event`.
    #[test]
    fn emit_event_does_not_leak_per_call() {
        let lua = mlua::Lua::new();
        let mut ctx = ScriptContext::new();
        ctx.add_event_binding(EventBinding {
            name: "Boom",
            defer_emit: dummy_event_defer,
        });

        const N: usize = 100;
        for _ in 0..N {
            ctx.emit_event(&lua, "Boom", mlua::Value::Integer(1))
                .expect("queued");
        }

        assert_eq!(ctx.deferred_events.len(), N);
        let distinct: std::collections::HashSet<&str> = ctx
            .deferred_events
            .iter()
            .map(|(n, _)| n.as_str())
            .collect();
        assert_eq!(distinct.len(), 1);
    }
}
