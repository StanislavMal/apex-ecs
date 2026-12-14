//! A bundle's write methods copy bytes into columns chosen from what the caller says, unchecked:
//! called from safe code with a made-up row they wrote past a column. They are `unsafe fn`, and
//! a call outside `unsafe` must not compile.
#![allow(dead_code)]

use apex_core::prelude::*;

#[derive(Component)]
struct Health(f32);

fn write_past_the_column(world: &mut World, entity: Entity) {
    let archetype = world.entity_location(entity).unwrap().archetype_id;
    let tick = world.current_tick();
    (Health(1.0),).write_into(world, archetype, 1_000_000, tick);
}

fn main() {}
