//! RELATION-QUERY-ALIAS: a relation query through a shared `&World` or a system's context
//! yielded `Mut<T>` - two iterators held two live `&mut` to one component, and a system wrote
//! a component it never declared. Relation queries take read-only shapes, like `World::query`
//! and `ctx.query`; all four calls below must fail to compile.
#![allow(dead_code)]

use apex_core::prelude::*;
use apex_core::world::SystemContext;

#[derive(Component)]
struct Pos(f32);

fn through_the_world(world: &World, parent: Entity) {
    let _a = world.query_relation::<ChildOf, &mut Pos>(ChildOf, parent);
    let _b = world.query_wildcard::<ChildOf, &mut Pos>(ChildOf);
}

fn through_a_system(ctx: &SystemContext<'_>, parent: Entity) {
    let _a = ctx.query_relation::<ChildOf, &mut Pos>(ChildOf, parent);
    let _b = ctx.query_wildcard::<ChildOf, &mut Pos>(ChildOf);
}

fn main() {}
