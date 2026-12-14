//! The code of the ApexForge_ECS book (ADR-026).
//!
//! A chapter never carries hand-written Rust: it includes a region of a test in `tests/`, marked
//! `// ANCHOR: name` ... `// ANCHOR_END: name`. `cargo test -p apex-book-code` compiles and runs
//! every one of them, and `tests/book_includes.rs` fails a chapter whose include points at a file
//! or a region that is not there, or that writes a Rust block by hand.
//!
//! # What the book says does not compile
//!
//! A chapter that says "the compiler refuses this" is held here: each `compile_fail` example has a
//! twin that differs only in the line under test and must compile, so the failure is that line's.
//!
//! `world.query` is read-only; writing takes `query_mut` (chapter "Queries"):
//!
//! ```
//! use apex_core::prelude::*;
//! #[derive(Component)]
//! struct Health(u32);
//! let mut world = World::new();
//! world.spawn(Health(1));
//! world.query_mut::<&mut Health>().for_each_mut(|_, mut health| health.0 += 1);
//! ```
//!
//! ```compile_fail
//! use apex_core::prelude::*;
//! #[derive(Component)]
//! struct Health(u32);
//! let mut world = World::new();
//! world.spawn(Health(1));
//! world.query::<&mut Health>().for_each_mut(|_, mut health| health.0 += 1);
//! ```
//!
//! Chunks take archetype filters only; `Changed` and `Added` are per row (chapter "Filters"):
//!
//! ```
//! use apex_core::prelude::*;
//! #[derive(Component)]
//! struct Health(u32);
//! let world = World::new();
//! Query::<&Health, With<Health>>::new(&world).for_each_chunk(|_, healths| {
//!     let _ = healths.len();
//! });
//! ```
//!
//! ```compile_fail
//! use apex_core::prelude::*;
//! #[derive(Component)]
//! struct Health(u32);
//! let world = World::new();
//! Query::<&Health, Changed<Health>>::new(&world).for_each_chunk(|_, healths| {
//!     let _ = healths.len();
//! });
//! ```
