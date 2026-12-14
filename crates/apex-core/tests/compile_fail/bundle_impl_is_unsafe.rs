//! The world trusts a bundle's account of its own components - which ids it writes, in which
//! order, and whether any needs drop. An implementation that gets it wrong writes into the wrong
//! column, so implementing `Bundle` takes `unsafe impl`; a plain `impl` must not compile.
#![allow(dead_code)]

use apex_core::component::{ComponentId, ComponentRegistry};
use apex_core::smallvec::SmallVec;
use apex_core::{ArchetypeId, Bundle, Tick, World};

struct Liar(u64);

impl Bundle for Liar {
    fn static_component_ids(_: &mut ComponentRegistry, _: &mut SmallVec<[ComponentId; 8]>) {}
    unsafe fn write_into(self, _: &mut World, _: ArchetypeId, _: usize, _: Tick) {}
    fn component_count() -> usize {
        0
    }
}

fn main() {}
