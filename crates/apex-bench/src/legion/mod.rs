//! The workloads written for `legion`, each beside its ApexForge_ECS twin in `crate::apex`.
//!
//! The components here are payloads: a field such as the `f32` of `Data(f32)` gives the component
//! its size in storage and is never read back, so the dead-code lint would flag every one.
//!
//! Each `Benchmark` is built by the harness through `new()` alone; a `Default` would be a second
//! constructor nothing calls. Its query types are spelled out to match the library's own idiom.
#![allow(dead_code, clippy::new_without_default, clippy::type_complexity)]

pub mod add_remove;
pub mod despawn;
pub mod frag_iter;
pub mod get_component;
pub mod wide_iter;
pub mod heavy_compute;
pub mod schedule;
pub mod simple_insert;
pub mod simple_iter;
