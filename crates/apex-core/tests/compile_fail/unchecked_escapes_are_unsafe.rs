//! UNCHECKED-ESCAPES: the hidden `*_unchecked` accessors, `commands`, `world_ref` (CTX-READS: it reached
//! any undeclared value past the checked readers), `SystemParam::fetch`/`get_param`/
//! `validate` and a `SystemParam` impl hand out (or promise) borrows the compiler cannot check -
//! as safe fns, two calls on one shared borrow were two live `&mut` of one value. Every one
//! below must fail to compile without `unsafe`.
#![allow(dead_code, unused_must_use)]

use apex_core::prelude::*;
use apex_core::world::SystemContext;
use apex_core::{AccessDescriptor, ResWrite, SystemParam};

#[derive(Component)]
struct Pos(f32);
struct Score(u32);
struct Ping;

fn through_the_world(world: &World) {
    world.event_reader_unchecked::<Ping>();
    world.event_writer_unchecked::<Ping>();
}

fn through_a_system(ctx: &SystemContext<'_>) {
    ctx.query_unchecked::<&mut Pos>();
    ctx.resource_mut_unchecked::<Score>();
    ctx.try_resource_mut_unchecked::<Score>();
    ctx.event_reader_unchecked::<Ping>();
    ctx.event_reader_persistent_auto::<Ping>();
    ctx.event_writer_unchecked::<Ping>();
    ctx.fetch_unchecked::<ResWrite<Score>>();
    ctx.commands();
    ctx.world_ref();
}

struct Sneaky;
impl SystemParam for Sneaky {
    type Item<'w> = ();
    type State = ();
    fn access() -> AccessDescriptor {
        AccessDescriptor::new()
    }
    unsafe fn fetch<'w>(_ctx: &'w SystemContext<'w>) {}
}

fn main() {}
