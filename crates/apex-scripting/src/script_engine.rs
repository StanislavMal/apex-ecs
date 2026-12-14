//! `ScriptEngine` — the central control point for Lua scripting.
//!
//! # Lifecycle
//!
//! ```text
//! ScriptEngine::new()
//!   └── lua.globals().set(...)    ← register API functions
//!   └── register_component::<T>() ← register components
//!       └── load_scripts()        ← compiles all .lua files
//!
//! // Game loop:
//! loop {
//!     engine.poll_hot_reload();   ← checks for file changes
//!     engine.run(dt, &mut world); ← runs the active script
//!     world.tick();
//! }
//! ```

use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc,
    time::{Duration, Instant},
};

use notify::{Event, EventKind, RecursiveMode, Watcher};

use apex_core::commands::Commands;
use apex_core::world::World;

use crate::{
    context::{ComponentBinding, ScriptContext},
    error::ScriptError,
    registrar::{EventBinding, ResourceBinding, ScriptableRegistrar},
    lua_api,
};

/// How long after a script's reload a new change of its file waits before it is reloaded: one
/// save often arrives as several file events.
const RELOAD_DEBOUNCE: Duration = Duration::from_millis(50);

// ── CompiledScript ─────────────────────────────────────────────

struct CompiledScript {
    chunk_key: mlua::RegistryKey,
    /// Sandbox environment (_ENV) for script isolation
    env_key:   mlua::RegistryKey,
    #[allow(dead_code)]
    path: PathBuf,
}

// ── ScriptEngine ───────────────────────────────────────────────

pub struct ScriptEngine {
    /// The Lua VM. Held in an `Rc` so phase-B NonSend script-system runners can
    /// share it (they hold their own clone and call the registered function each
    /// frame); the VM stays single-threaded (`!Send`), which is exactly why those
    /// systems are NonSend (main-thread) — wave 3 §5.
    lua:            Rc<mlua::Lua>,
    ctx:            Rc<RefCell<ScriptContext>>,
    scripts:        HashMap<String, CompiledScript>,
    active_script:  String,
    script_dir:     Option<PathBuf>,
    watcher:        Option<Box<dyn Watcher>>,
    watch_rx:       Option<mpsc::Receiver<notify::Result<Event>>>,
    last_reload:    HashMap<String, Instant>,
    /// Scripts whose file changed within [`RELOAD_DEBOUNCE`] of their last reload: reloaded by
    /// the first `poll_hot_reload` after the window passes (name → path).
    pending_reload: HashMap<String, PathBuf>,
    registered_components: Vec<String>,
    /// Scheduler ids of the script systems this engine registered (phase B). Held
    /// so a re-registration (hot-reload) can remove the previous set first, making
    /// [`register_systems`](Self::register_systems) idempotent.
    registered_system_ids: Vec<apex_scheduler::SystemId>,
    /// Bumped whenever the set of compiled scripts or the active script changes
    /// (load, hot-reload, `set_active`).
    generation: u64,
    /// The scheduler (its [`id`](apex_scheduler::Scheduler::id)) and the `generation` the
    /// current script systems were registered from; `register_systems` with both unchanged
    /// does nothing.
    registered_from: Option<(u64, u64)>,
}

impl ScriptEngine {
    // ── Constructor ────────────────────────────────────────────

    pub fn new() -> Self {
        let lua = Rc::new(mlua::Lua::new());

        let ctx = Rc::new(RefCell::new(ScriptContext::new()));

        if let Err(e) = lua_api::register_globals(&lua) {
            log::error!("ScriptEngine: error registering Lua API: {}", e);
        }

        lua.set_app_data(ctx.clone());

        Self {
            lua,
            ctx,
            scripts:        HashMap::new(),
            active_script:  String::new(),
            script_dir:     None,
            watcher:        None,
            watch_rx:       None,
            last_reload:    HashMap::new(),
            pending_reload: HashMap::new(),
            registered_components: Vec::new(),
            registered_system_ids: Vec::new(),
            generation: 0,
            registered_from: None,
        }
    }

    pub fn with_dir(script_dir: &Path) -> Self {
        let mut this = Self::new();

        let (tx, rx) = mpsc::channel();

        let watcher_result = notify::recommended_watcher(
            move |res: notify::Result<Event>| {
                let _ = tx.send(res);
            }
        );

        match watcher_result {
            Ok(mut w) => {
                if let Err(e) = w.watch(script_dir, RecursiveMode::Recursive) {
                    log::warn!("ScriptEngine: failed to set watcher on {:?}: {}", script_dir, e);
                } else {
                    log::debug!("ScriptEngine: watching {:?}", script_dir);
                    this.watcher  = Some(Box::new(w));
                    this.watch_rx = Some(rx);
                }
            }
            Err(e) => {
                log::warn!("ScriptEngine: failed to create watcher: {}", e);
            }
        }

        this.script_dir = Some(script_dir.to_path_buf());
        this
    }

    // ── Sandbox ─────────────────────────────────────────────────

    /// Create an isolated environment for a script.
    /// Includes the Lua standard libraries, API functions, and component constructors.
    fn make_sandbox_env(&self) -> mlua::Result<mlua::Table> {
        let env = self.lua.create_table()?;

        // Standard libraries
        for name in &["math", "string", "table", "ipairs", "pairs", "next",
                      "select", "tonumber", "tostring", "type", "unpack", "assert",
                      "error", "pcall"] {
            if let Ok(val) = self.lua.globals().get::<mlua::Value>(*name) {
                env.set(*name, val)?;
            }
        }

        // API functions
        for name in &["delta_time", "entity_count", "query", "commit", "system",
                      "spawn_entity", "despawn", "read_resource", "write_resource",
                      "emit_event", "get_component", "set_component",
                      "log", "print", "log_debug", "log_warn", "log_error",
                      "inspect"] {
            if let Ok(val) = self.lua.globals().get::<mlua::Value>(*name) {
                env.set(*name, val)?;
            }
        }

        // Component constructors (Position.new, Velocity.new, ...)
        for name in &self.registered_components {
            if let Ok(val) = self.lua.globals().get::<mlua::Value>(name.as_str()) {
                env.set(name.as_str(), val)?;
            }
        }

        Ok(env)
    }

    // ── Component registration ─────────────────────────────────

    pub fn register_component<T>(&mut self, world: &World)
    where
        T: ScriptableRegistrar + apex_core::component::Component,
    {
        let comp_id = match world.registry().get_id::<T>() {
            Some(id) => id,
            None => {
                log::warn!(
                    "ScriptEngine::register_component: {} is not registered in World. \
                     Call world.register_component::<{}>() first.",
                    T::type_name_str(),
                    T::type_name_str(),
                );
                return;
            }
        };

        let binding = ComponentBinding {
            name: T::type_name_str(),
            id:   comp_id,
            type_id: std::any::TypeId::of::<T>(),
            read: |ptr: *const u8, lua: &mlua::Lua| -> mlua::Result<mlua::Value> {
                let val = unsafe { &*(ptr as *const T) };
                val.to_lua(lua)
            },
            write: |ptr: *mut u8, value: &mlua::Value| -> bool {
                if let Some(new_val) = T::from_lua(value) {
                    unsafe { *(ptr as *mut T) = new_val; }
                    true
                } else {
                    log::warn!("commit: failed to convert Lua value to {}", T::type_name_str());
                    false
                }
            },
        };

        self.ctx.borrow_mut().add_binding(binding);

        if let Err(e) = T::register_lua_type(&self.lua) {
            log::error!("ScriptEngine: error registering {}: {}", T::type_name_str(), e);
        }

        self.registered_components.push(T::type_name_str().to_string());

        // Spawn appliers insert the component via a `Commands` buffer (deterministic
        // ids + no `&mut World` from a script system). Registered on the shared
        // `ScriptContext` so both the monolith and a script-system runner reach them.
        let type_name_lower = T::type_name_str().to_lowercase();
        self.ctx.borrow_mut().add_spawn_applier(
            type_name_lower,
            Box::new(move |val: &mlua::Value, entity: apex_core::Entity, commands: &mut apex_core::commands::Commands| {
                if let Some(component) = T::from_lua(val) {
                    commands.insert(entity, component);
                } else {
                    log::warn!("spawn: failed to convert Lua value to {}", T::type_name_str());
                }
            }),
        );

        let exact_name = T::type_name_str().to_string();
        if exact_name.to_lowercase() != exact_name {
            self.ctx.borrow_mut().add_spawn_applier(
                exact_name,
                Box::new(move |val: &mlua::Value, entity: apex_core::Entity, commands: &mut apex_core::commands::Commands| {
                    if let Some(component) = T::from_lua(val) {
                        commands.insert(entity, component);
                    }
                }),
            );
        }

        log::debug!("ScriptEngine: registered component '{}'", T::type_name_str());
    }

    // ── Resource registration ──────────────────────────────────

    pub fn register_resource<T>(&mut self)
    where
        T: ScriptableRegistrar + Send + Sync,
    {
        let binding = ResourceBinding {
            name: T::type_name_str(),
            type_id: std::any::TypeId::of::<T>(),
            read: |lua: &mlua::Lua, world: &World| -> mlua::Result<mlua::Value> {
                let res = world.try_resource::<T>()
                    .ok_or_else(|| mlua::Error::runtime(format!("resource '{}' not found", T::type_name_str())))?;
                res.to_lua(lua)
            },
            // Extract the typed resource NOW into a Send closure that inserts it
            // (T: Send + Sync + 'static). Run directly by the monolith, or queued on
            // a script system's per-system Commands slot.
            defer_write: |value: &mlua::Value| -> Option<crate::registrar::DeferredWorldOp> {
                match T::from_lua(value) {
                    Some(new_val) => Some(Box::new(move |world: &mut World| {
                        world.insert_resource(new_val);
                    })),
                    None => {
                        log::warn!("write_resource: failed to convert Lua value to {}", T::type_name_str());
                        None
                    }
                }
            },
        };
        self.ctx.borrow_mut().add_resource_binding(binding);
        if let Err(e) = T::register_lua_type(&self.lua) {
            log::error!("ScriptEngine: error registering constructor {}: {}", T::type_name_str(), e);
        }
        self.registered_components.push(T::type_name_str().to_string());
        log::debug!("ScriptEngine: registered resource '{}'", T::type_name_str());
    }

    // ── Event registration ─────────────────────────────────────

    pub fn register_event<T>(&mut self)
    where
        T: ScriptableRegistrar + Send + Sync,
    {
        let binding = EventBinding {
            name: T::type_name_str(),
            // Extract the typed event NOW into a Send closure that sends it
            // (T: Send + Sync + 'static). send_event auto-registers the type.
            defer_emit: |value: &mlua::Value| -> Option<crate::registrar::DeferredWorldOp> {
                match T::from_lua(value) {
                    Some(event) => Some(Box::new(move |world: &mut World| {
                        world.send_event(event);
                    })),
                    None => {
                        log::warn!("emit_event: failed to convert Lua value to {}", T::type_name_str());
                        None
                    }
                }
            },
        };
        self.ctx.borrow_mut().add_event_binding(binding);
        if let Err(e) = T::register_lua_type(&self.lua) {
            log::error!("ScriptEngine: error registering constructor {}: {}", T::type_name_str(), e);
        }
        self.registered_components.push(T::type_name_str().to_string());
        log::debug!("ScriptEngine: registered event '{}'", T::type_name_str());
    }

    // ── Script loading ─────────────────────────────────────────

    pub fn load_scripts(&mut self) -> Result<(), ScriptError> {
        let script_dir = self.script_dir.clone().ok_or(ScriptError::NoScriptDir)?;

        let entries = std::fs::read_dir(&script_dir)
            .map_err(|e| ScriptError::io(script_dir.to_string_lossy(), e))?;

        let mut first_name: Option<String> = None;

        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("lua") {
                continue;
            }

            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("unnamed")
                .to_string();

            match self.compile_file(&path) {
                Ok((chunk_key, env_key)) => {
                    log::info!("ScriptEngine: loaded script '{}'", name);
                    self.scripts.insert(name.clone(), CompiledScript { chunk_key, env_key, path });
                    self.generation += 1;
                    if first_name.is_none() {
                        first_name = Some(name);
                    }
                }
                Err(e) => {
                    log::error!("ScriptEngine: compilation error '{}': {}", name, e);
                    return Err(e);
                }
            }
        }

        if let Some(name) = first_name {
            if self.active_script.is_empty() {
                self.active_script = name;
            }
        }

        Ok(())
    }

    pub fn load_script_str(&mut self, name: impl Into<String>, code: &str) -> Result<(), ScriptError> {
        let name = name.into();

        let env = self.make_sandbox_env()
            .map_err(|e| ScriptError::compile(&name, e))?;
        let env_key = self.lua.create_registry_value(mlua::Value::Table(env))
            .map_err(|e| ScriptError::runtime(&name, e))?;

        // Recreate env from the registry — set_environment takes ownership
        let env: mlua::Table = self.lua.registry_value(&env_key)
            .map_err(|e| ScriptError::runtime(&name, e))?;

        let chunk = self.lua.load(code)
            .set_name(&name)
            .set_environment(env)
            .into_function()
            .map_err(|e| ScriptError::compile(&name, e))?;

        let chunk_key = self.lua.create_registry_value(chunk)
            .map_err(|e| ScriptError::runtime(&name, e))?;

        self.scripts.insert(name.clone(), CompiledScript {
            chunk_key,
            env_key,
            path: PathBuf::from(format!("<{}>", name)),
        });
        self.generation += 1;

        if self.active_script.is_empty() {
            self.active_script = name;
        }

        Ok(())
    }

    pub fn set_active(&mut self, name: impl Into<String>) -> Result<(), ScriptError> {
        let name = name.into();
        if self.scripts.contains_key(&name) {
            if self.active_script != name {
                self.active_script = name;
                self.generation += 1;
            }
            Ok(())
        } else {
            Err(ScriptError::NotFound(name))
        }
    }

    // ── Execution ──────────────────────────────────────────────

    pub fn run(&mut self, dt: f32, world: &mut World) {
        if self.active_script.is_empty() {
            return;
        }

        {
            let mut ctx = self.ctx.borrow_mut();
            ctx.delta_time = dt;
            unsafe { ctx.set_world_ptr(world); }
        }

        if let Some(script) = self.scripts.get(&self.active_script) {
            let chunk: mlua::Function = match self.lua.registry_value(&script.chunk_key) {
                Ok(f) => f,
                Err(e) => {
                    log::error!("ScriptEngine: failed to get chunk '{}': {}", self.active_script, e);
                    self.ctx.borrow_mut().clear_world_ptr();
                    return;
                }
            };

            let mut failed = false;
            // Run the chunk — defines functions in the sandbox _ENV
            if let Err(e) = chunk.call::<()>(()) {
                log::error!("ScriptEngine: execution error '{}': {}", self.active_script, e);
                failed = true;
            }

            // Call run() from the sandbox environment
            let env: mlua::Table = match self.lua.registry_value(&script.env_key) {
                Ok(t) => t,
                Err(e) => {
                    log::error!("ScriptEngine: failed to get sandbox '{}': {}", self.active_script, e);
                    crate::iterators::flush_open_rows(&self.ctx, true);
                    self.ctx.borrow_mut().clear_world_ptr();
                    return;
                }
            };
            match env.get::<mlua::Function>("run") {
                Ok(run_fn) => {
                    if let Err(e) = run_fn.call::<()>(()) {
                        log::error!("ScriptEngine: error in run() '{}': {}", self.active_script, e);
                        failed = true;
                    }
                }
                Err(_) => {
                    // run() is not defined — script without a function, only top-level code (already run)
                }
            }
            crate::iterators::flush_open_rows(&self.ctx, failed);
        } else {
            log::warn!("ScriptEngine::run: active script '{}' not found", self.active_script);
            self.ctx.borrow_mut().clear_world_ptr();
            return;
        }

        // Drain ALL deferred effects — despawns, spawns, resource writes, events —
        // into one `Commands` buffer (deterministic spawn ids via the world's
        // reserver), then apply. Exactly the path a script SYSTEM uses through its
        // per-system slot: one unified structural+globals path for both.
        {
            let mut commands = Commands::new();
            commands.set_reserver(world.entity_reserver());
            {
                let mut ctx = self.ctx.borrow_mut();
                ctx.apply_structural_to_commands(&self.lua, &mut commands);
                ctx.apply_globals_to_commands(&self.lua, &mut commands);
            }
            commands.apply(world);
        }

        self.ctx.borrow_mut().clear_world_ptr();
    }

    // ── Phase-B: script systems as scheduler systems ──────────

    /// Set the frame delta time seen by phase-B script systems. Call once before
    /// `scheduler.run(world)` (all script systems share the one VM/context, so
    /// they observe the same `delta_time()` for the frame).
    pub fn set_delta_time(&mut self, dt: f32) {
        self.ctx.borrow_mut().delta_time = dt;
    }

    /// Register the active script's `system{}` declarations as first-class
    /// scheduler systems (phase B).
    ///
    /// Runs the active script's chunk to collect its `system{ name, query, fn }`
    /// declarations, translates each `query` into a scheduler
    /// [`AccessDescriptor`](apex_core::access::AccessDescriptor) (component
    /// `TypeId`s + a `ScriptVm` write token that serializes Lua↔Lua), and
    /// registers a NonSend (main-thread) runner per declaration. The runner shares
    /// the VM (`Rc<Lua>`) and context, installs the declared access for the run,
    /// and calls the Lua function each frame.
    ///
    /// A declaration referencing an unregistered component is REFUSED (not
    /// registered) and logged loudly (§0.2a): registering it with an
    /// under-declared access would let the scheduler run it concurrently with a
    /// conflicting system (a data race). Register those components first.
    ///
    /// The monolithic [`run`](Self::run) remains the fallback for scripts that
    /// define a top-level `run()` instead of `system{}` declarations.
    ///
    /// Idempotent and cheap to call every frame: it does nothing unless a script was
    /// loaded or reloaded, or the active script changed, since it last registered into
    /// this scheduler. When something did change it first REMOVES the previously
    /// registered script systems, then registers the current declarations - so a
    /// reloaded script's changed `system{}` set replaces the old one cleanly (no
    /// duplicate/stale systems). The replacements are new systems: their first run sees
    /// every entity as changed, as any newly added system does; every other system keeps
    /// its change detection.
    pub fn register_systems(&mut self, scheduler: &mut apex_scheduler::Scheduler) {
        let current = (scheduler.id(), self.generation);
        if self.registered_from == Some(current) {
            return; // nothing changed: re-registering would only reset the plan
        }
        // Remove the previous generation of script systems (hot-reload safety) - from the
        // scheduler that holds them: a `SystemId` of another scheduler names a different system.
        let previous = std::mem::take(&mut self.registered_system_ids);
        match self.registered_from {
            Some((holder, _)) if holder == scheduler.id() => {
                for id in previous {
                    scheduler.remove_system(id);
                }
            }
            Some(_) if !previous.is_empty() => log::warn!(
                "register_systems: registering into a different scheduler - the {} script system(s) registered into the previous one stay there",
                previous.len()
            ),
            _ => {}
        }
        self.registered_from = Some(current);

        // Run the active script's chunk so its top-level `system{}` calls record
        // their declarations on the context. (No world access here — `system{}`
        // only records name/query/fn.)
        if self.active_script.is_empty() {
            return;
        }
        let chunk_key = match self.scripts.get(&self.active_script) {
            Some(s) => &s.chunk_key,
            None => {
                log::warn!("register_systems: active script '{}' not found", self.active_script);
                return;
            }
        };
        match self.lua.registry_value::<mlua::Function>(chunk_key) {
            Ok(chunk) => {
                if let Err(e) = chunk.call::<()>(()) {
                    log::error!(
                        "register_systems: error running chunk '{}': {}",
                        self.active_script, e
                    );
                }
            }
            Err(e) => {
                log::error!(
                    "register_systems: failed to get chunk '{}': {}",
                    self.active_script, e
                );
                return;
            }
        }

        let decls = self.ctx.borrow_mut().take_script_systems();
        for decl in decls {
            // Translate the query into scheduler access + declared component ids.
            let access = {
                let ctx = self.ctx.borrow();
                crate::registrar::descs_to_access(&ctx.bindings, &decl.descs)
            };
            if !access.unresolved.is_empty() {
                log::error!(
                    "register_systems: script system '{}' references unregistered \
                     component(s) {:?} — REFUSED (register the component(s) first; an \
                     under-declared access would be a data race under parallelism)",
                    decl.name, access.unresolved
                );
                // Free the function's registry slot — the system will not run.
                let _ = self.lua.remove_registry_value(decl.fn_key);
                continue;
            }

            let lua = self.lua.clone();
            let ctx = self.ctx.clone();
            let fn_key = decl.fn_key;
            let read_ids = access.read_ids;
            let write_ids = access.write_ids;
            // CTX-READS: `read_resource(name)` may name any bound resource, and a script system
            // runs beside Rust systems - declare reading every one bound now, so a writer of
            // one is kept apart. A resource bound later is refused at the read.
            let resource_reads: Vec<std::any::TypeId> =
                self.ctx.borrow().resource_bindings.values().map(|b| b.type_id).collect();
            let mut descriptor = access.descriptor;
            for &t in &resource_reads {
                if !descriptor.reads.contains(&t) {
                    descriptor.reads.push(t);
                }
            }
            let sys_name = decl.name.clone();

            let sys_id = scheduler.add_dynamic_nonsend_system(
                decl.name,
                descriptor,
                move |sys_ctx: apex_core::world::SystemContext<'_>| {
                    // The runtime-declared runner: install the world (SHARED) and
                    // the declared access, run the Lua fn (its query/commit go
                    // through the declared-cell path), then clean up.
                    // SAFETY: the script reads and writes the world only through the
                    // declared-cell path (`query`/`commit`/`get_component`) and the bound
                    // resources, each checked against the access installed below - the access
                    // this system declared.
                    let world = unsafe { sys_ctx.world_ref() };
                    {
                        let mut c = ctx.borrow_mut();
                        // SAFETY: the pointer set from `&World` is read back ONLY as
                        // `&World` (the query/commit declared-cell path) — never as
                        // `&mut World`; the parallel stage holds only `&World`.
                        unsafe { c.set_world_ptr(world); }
                        c.set_declared_access(
                            read_ids.clone(),
                            write_ids.clone(),
                            resource_reads.clone(),
                        );
                        c.set_change_window(sys_ctx.last_run());
                    }

                    let result = match lua.registry_value::<mlua::Function>(&fn_key) {
                        Ok(f) => f.call::<()>(()),
                        Err(e) => {
                            log::error!("script system '{}': function missing: {}", sys_name, e);
                            Ok(())
                        }
                    };
                    if let Err(e) = &result {
                        log::error!("script system '{}' runtime error: {}", sys_name, e);
                    }
                    crate::iterators::flush_open_rows(&ctx, result.is_err());

                    {
                        let mut c = ctx.borrow_mut();
                        // All deferred effects drain into THIS system's per-system
                        // Commands slot — applied by the scheduler after the stage,
                        // never via `&mut World`. Spawn/despawn reserve deterministic
                        // ids (D8b); resource writes / events queue as `commands.add`
                        // closures (the typed value was extracted while the VM was live).
                        // SAFETY: the only borrow of this system's command buffer in the run.
                        let cmds = unsafe { sys_ctx.commands() };
                        c.apply_structural_to_commands(&lua, cmds);
                        c.apply_globals_to_commands(&lua, cmds);
                        c.clear_declared_access();
                        c.clear_world_ptr();
                    }
                },
            );
            self.registered_system_ids.push(sys_id);
        }
    }

    // ── Hot reload ─────────────────────────────────────────────

    /// Recompile the scripts whose files changed on disk. Returns whether any script was
    /// reloaded - then call [`register_systems`](Self::register_systems) to replace the
    /// script systems (calling it every frame regardless is cheap: it does nothing while
    /// no script changed).
    ///
    /// A file that changes again within 50 ms of its script's reload is reloaded by the first
    /// call after those 50 ms, so call this every frame: an editor that saves in several writes
    /// ends with its last write loaded.
    pub fn poll_hot_reload(&mut self) -> bool {
        let rx = match &self.watch_rx {
            Some(rx) => rx,
            None     => return false,
        };

        let mut changed_paths: Vec<PathBuf> = Vec::new();

        loop {
            match rx.try_recv() {
                Ok(Ok(event)) => {
                    if is_lua_modify_event(&event) {
                        changed_paths.extend(event.paths);
                    }
                }
                Ok(Err(e)) => {
                    log::warn!("ScriptEngine watcher error: {}", e);
                }
                Err(mpsc::TryRecvError::Empty)        => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    log::warn!("ScriptEngine: watcher disconnected");
                    break;
                }
            }
        }

        self.reload_changed(changed_paths, Instant::now())
    }

    /// Reload the scripts of `changed_paths` and the pending ones, as of `now`.
    ///
    /// A save often arrives as several file events. A change within [`RELOAD_DEBOUNCE`] of the
    /// script's last reload is not reloaded at once but remembered as pending, and the first call
    /// after the window passes reloads it - the file as it is then, so the last write of a burst
    /// is always the version loaded.
    fn reload_changed(&mut self, mut changed_paths: Vec<PathBuf>, now: Instant) -> bool {
        changed_paths.sort();
        changed_paths.dedup();
        for path in changed_paths {
            if let Some(name) = path.file_stem().and_then(|s| s.to_str()) {
                self.pending_reload.insert(name.to_string(), path.clone());
            }
        }

        let due: Vec<(String, PathBuf)> = self
            .pending_reload
            .iter()
            .filter(|(name, _)| {
                self.last_reload
                    .get(*name)
                    .is_none_or(|last| now.duration_since(*last) >= RELOAD_DEBOUNCE)
            })
            .map(|(name, path)| (name.clone(), path.clone()))
            .collect();

        let mut reloaded = false;
        for (name, path) in due {
            self.pending_reload.remove(&name);
            reloaded |= self.reload_file(&path);
            self.last_reload.insert(name, now);
        }
        reloaded
    }

    /// Recompile one script file; `true` when it compiled and replaced the old version.
    fn reload_file(&mut self, path: &Path) -> bool {
        let name = match path.file_stem().and_then(|s| s.to_str()) {
            Some(n) => n.to_string(),
            None    => return false,
        };

        if !self.scripts.contains_key(&name) {
            log::info!("ScriptEngine: new script '{}'", name);
        } else {
            log::info!("ScriptEngine: reloading script '{}'", name);
        }

        match self.compile_file(path) {
            Ok((chunk_key, env_key)) => {
                self.scripts.insert(name, CompiledScript { chunk_key, env_key, path: path.to_path_buf() });
                self.generation += 1;
                true
            }
            Err(e) => {
                log::error!("ScriptEngine: recompilation error '{}': {}", name, e);
                false
            }
        }
    }

    // ── Helpers ───────────────────────────────────────────────

    fn compile_file(&self, path: &Path) -> Result<(mlua::RegistryKey, mlua::RegistryKey), ScriptError> {
        let code = std::fs::read_to_string(path)
            .map_err(|e| ScriptError::io(path.to_string_lossy(), e))?;

        let name = path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("?");

        let env = self.make_sandbox_env()
            .map_err(|e| ScriptError::compile(name, e))?;
        let env_key = self.lua.create_registry_value(mlua::Value::Table(env))
            .map_err(|e| ScriptError::runtime(name, e))?;
        let env: mlua::Table = self.lua.registry_value(&env_key)
            .map_err(|e| ScriptError::runtime(name, e))?;

        let chunk = self.lua.load(&code)
            .set_name(name)
            .set_environment(env)
            .into_function()
            .map_err(|e| ScriptError::compile(name, e))?;

        let chunk_key = self.lua.create_registry_value(chunk)
            .map_err(|e| ScriptError::runtime(name, e))?;

        Ok((chunk_key, env_key))
    }

    pub fn script_names(&self) -> impl Iterator<Item = &str> {
        self.scripts.keys().map(|s| s.as_str())
    }

    pub fn active_script(&self) -> &str {
        &self.active_script
    }

    pub fn has_scripts(&self) -> bool {
        !self.scripts.is_empty()
    }

    /// Enable/disable auto-commit in query iterators (off by default).
    ///
    /// When enabled, every row a `query(...)` iterator yields is committed without
    /// `commit(entity)`, exactly once: when the iterator moves on to the next row, when the
    /// `for e in query(...)` loop ends however it ends (`break`, `return`, `goto` out of it, or
    /// its last row), or - for an iterator called by hand outside a `for` loop - at the end of the
    /// run. A row whose loop body raised an error is not committed, and a warning names it. An
    /// explicit `commit(e)` in such a loop is harmless: the auto-commit writes the same values again.
    pub fn set_auto_commit(&mut self, enabled: bool) {
        self.ctx.borrow_mut().auto_commit = enabled;
    }
}

impl Default for ScriptEngine {
    fn default() -> Self { Self::new() }
}

// ── Helper functions ───────────────────────────────────────────

fn is_lua_modify_event(event: &Event) -> bool {
    match event.kind {
        EventKind::Modify(_) | EventKind::Create(_) => {
            event.paths.iter().any(|p| {
                p.extension().and_then(|e| e.to_str()) == Some("lua")
            })
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The global `VERSION` the compiled script `name` sets when its chunk runs.
    fn version(engine: &ScriptEngine, name: &str) -> i64 {
        let script = &engine.scripts[name];
        let chunk: mlua::Function = engine.lua.registry_value(&script.chunk_key).unwrap();
        chunk.call::<()>(()).unwrap();
        let env: mlua::Table = engine.lua.registry_value(&script.env_key).unwrap();
        env.get("VERSION").unwrap()
    }

    /// An editor that saves in two writes across two polls: the second write lands inside the
    /// debounce window of the first one's reload. It is not reloaded at once, but the first poll
    /// after the window - with no new file event - loads it.
    #[test]
    fn a_change_inside_the_debounce_window_is_reloaded_after_it() {
        let dir = apex_test_dir::TestDir::new("script_engine_debounce");
        let path = dir.join("game.lua");
        std::fs::write(&path, "VERSION = 1").unwrap();
        let mut engine = ScriptEngine::new();
        engine.script_dir = Some(dir.to_path_buf());
        engine.load_scripts().unwrap();
        let t0 = Instant::now();
        let ms = Duration::from_millis;

        std::fs::write(&path, "VERSION = 2").unwrap(); // the first, partial write
        assert!(engine.reload_changed(vec![path.clone()], t0));
        assert_eq!(version(&engine, "game"), 2);

        std::fs::write(&path, "VERSION = 3").unwrap(); // the last write, 10 ms later
        assert!(!engine.reload_changed(vec![path.clone()], t0 + ms(10)));
        assert_eq!(version(&engine, "game"), 2); // inside the window: not yet

        assert!(engine.reload_changed(Vec::new(), t0 + ms(60)), "the pending change is reloaded");
        assert_eq!(version(&engine, "game"), 3);
        assert!(!engine.reload_changed(Vec::new(), t0 + ms(120))); // nothing left pending
    }
}
