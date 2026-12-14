//! ApexForge ECS in one crate: the world, the scheduler, saving and loading, isolated worlds,
//! hot reload of data and, with the `scripting` feature, Lua.
//!
//! ```toml
//! [dependencies]
//! apex-ecs = "0.1"
//! # or, with Lua scripting:
//! # apex-ecs = { version = "0.1", features = ["scripting"] }
//! ```
//!
//! One import brings the names most programs need, the derives included:
//!
//! ```
//! use apex_ecs::prelude::*;
//!
//! #[derive(Component, Debug, PartialEq)]
//! struct Position(f32);
//!
//! let mut world = World::new();
//! let entity = world.spawn((Position(1.0),));
//! assert_eq!(world.get::<Position>(entity), Some(&Position(1.0)));
//! ```
//!
//! The root of this crate is `apex-core`: `apex_ecs::World` is `apex_core::World`. The other
//! crates are its modules - [`scheduler`], [`serialization`], [`isolated`], [`hot_reload`] and
//! `scripting` - each the whole of that crate. A program that wants fewer dependencies can name
//! the crates one by one instead; the book shows them that way.
//!
//! The book: <https://stanislavmal.github.io/apex-ecs/>.
#![warn(missing_docs)]

#[doc(inline)]
pub use apex_core::*;

pub use apex_hot_reload as hot_reload;
pub use apex_isolated as isolated;
pub use apex_scheduler as scheduler;
#[cfg(feature = "scripting")]
pub use apex_scripting as scripting;
pub use apex_serialization as serialization;

/// The names most programs need: `use apex_ecs::prelude::*;`. The prelude of `apex-core` and
/// the prelude of the scheduler, together.
pub mod prelude {
    pub use apex_core::prelude::*;
    pub use apex_scheduler::prelude::*;
}
