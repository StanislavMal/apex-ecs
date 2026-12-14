//! Lua scripting for an Apex ECS world: Lua 5.4 (through `mlua`) for gameplay logic, triggers,
//! quests and tuning - code that changes often and gains from reloading without a rebuild.
//!
//! A script declares systems with `system{}`: a name, the query that declares what the system
//! touches, and the function to run. [`ScriptEngine::register_systems`] turns them into systems
//! of the scheduler, which orders them next to the Rust ones by what their queries declare. A
//! Lua VM runs on one thread, and calls into it cost more than Rust code does: keep the work over
//! thousands of entities in Rust systems, and give Lua the logic that changes.
//!
//! # Usage
//!
//! ```ignore
//! use std::path::Path;
//! use apex_core::prelude::*;
//! use apex_scheduler::Scheduler;
//! use apex_scripting::{ScriptEngine, Scriptable, WorldScriptingExt};
//!
//! #[derive(Component, Scriptable, Clone)]
//! struct Position { x: f32, y: f32 }
//!
//! #[derive(Component, Scriptable, Clone)]
//! struct Velocity { x: f32, y: f32 }
//!
//! let mut world = World::new();
//! // Load the scripts of a directory and watch it for changes.
//! let mut engine = ScriptEngine::with_dir(Path::new("scripts/"));
//! // Register the types scripts use in the world and the engine at once, before loading.
//! world.register_scriptable::<Position>(&mut engine);
//! world.register_scriptable::<Velocity>(&mut engine);
//! engine.load_scripts()?;
//!
//! let mut scheduler = Scheduler::new();
//! loop {
//!     engine.poll_hot_reload();
//!     engine.register_systems(&mut scheduler); // does nothing unless a script changed
//!     engine.set_delta_time(dt);
//!     scheduler.run(&mut world);
//! }
//! ```
//!
//! # Script example (scripts/movement.lua)
//!
//! ```lua
//! system{
//!     name  = "movement",
//!     query = {"Read:Velocity", "Write:Position"},
//!     fn = function()
//!         local dt = delta_time()
//!         for e in query({"Read:Velocity", "Write:Position"}) do
//!             e.position.x = e.position.x + e.velocity.x * dt
//!             e.position.y = e.position.y + e.velocity.y * dt
//!             commit(e)
//!         end
//!     end,
//! }
//! ```
//!
//! In Lua a component is a table under the type's name in lowercase (`e.position.x`), and every
//! registered type has a constructor (`Position.new(x, y)`). Spawns, despawns, resource writes
//! and events from a script are deferred, like `Commands`, and applied after the stage.
#![warn(missing_docs)]

pub mod context;
pub mod error;
pub mod iterators;
pub mod lua_api;
pub mod reflect;
pub mod registrar;
pub mod script_engine;

pub use context::ScriptContext;
pub use error::ScriptError;
pub use registrar::{ScriptVm, ScriptableRegistrar};
pub use script_engine::ScriptEngine;

// Re-export the macro from apex-macros so users write
// `use apex_scripting::Scriptable` instead of importing it separately
pub use apex_macros::Scriptable;

/// The Lua binding the scripting engine is built on, re-exported: the code
/// `#[derive(Scriptable)]` generates names it as `::apex_scripting::mlua`, so a crate
/// using the derive needs no `mlua` dependency of its own - and cannot pull in a
/// different version or feature set than the engine's VM.
pub use mlua;

use apex_core::world::World;

/// Extension trait: registers types in both World and ScriptEngine at once.
///
/// Removes the need for double registration:
/// ```ignore
/// // Instead of:
/// world.register_component::<Position>();
/// engine.register_component::<Position>(&world);
///
/// // write:
/// world.register_scriptable::<Position>(&mut engine);
/// ```
pub trait WorldScriptingExt {
    /// Registers component `T` in the world, then for scripts in `engine`
    /// ([`ScriptEngine::register_component`]).
    fn register_scriptable<T>(&mut self, engine: &mut ScriptEngine)
    where
        T: ScriptableRegistrar + apex_core::component::Component;

    /// Registers resource `T` for scripts in `engine` ([`ScriptEngine::register_resource`]). The
    /// world needs no registration of its own; the resource is inserted as usual.
    fn register_scriptable_resource<T>(&mut self, engine: &mut ScriptEngine)
    where
        T: ScriptableRegistrar + Send + Sync + 'static;

    /// Adds event `T` to the world, then registers it for scripts in `engine`
    /// ([`ScriptEngine::register_event`]).
    fn register_scriptable_event<T>(&mut self, engine: &mut ScriptEngine)
    where
        T: ScriptableRegistrar + Send + Sync + 'static;

    /// Registers component `T` in the world with its JSON form, then for scripts in `engine`
    /// through that form ([`ScriptEngine::register_component_json`]): `get_component` and
    /// `set_component` reach it, and a system may declare it in its query.
    fn register_scriptable_json<T>(&mut self, engine: &mut ScriptEngine)
    where
        T: apex_core::component::Serializable;
}

impl WorldScriptingExt for World {
    fn register_scriptable<T>(&mut self, engine: &mut ScriptEngine)
    where
        T: ScriptableRegistrar + apex_core::component::Component,
    {
        self.register_component::<T>();
        engine.register_component::<T>(self);
    }

    fn register_scriptable_resource<T>(&mut self, engine: &mut ScriptEngine)
    where
        T: ScriptableRegistrar + Send + Sync + 'static,
    {
        engine.register_resource::<T>();
    }

    fn register_scriptable_json<T>(&mut self, engine: &mut ScriptEngine)
    where
        T: apex_core::component::Serializable,
    {
        self.register_component_serde_json::<T>();
        engine.register_component_json::<T>(self);
    }

    fn register_scriptable_event<T>(&mut self, engine: &mut ScriptEngine)
    where
        T: ScriptableRegistrar + Send + Sync + 'static,
    {
        self.add_event::<T>();
        engine.register_event::<T>();
    }
}
