//! The `QueryParam<Q>` and `CommandsParam` markers: what they declare and what their `fetch`
//! hands out. Neither is reached by a plain-fn or `system!` system (those use `Query` and
//! `&mut Commands`), so nothing else runs them.

use std::any::TypeId;

use apex_core::prelude::*;
use apex_core::{CommandsParam, QueryParam, SubWorld};

#[derive(Component)]
struct Position(f32);

#[derive(Component)]
struct Velocity(f32);

#[derive(Component)]
struct Mass;

struct Gravity;
struct Score;
struct Hit;

/// Runs `f` with a context over every archetype of `world`.
fn with_ctx<T>(world: &mut World, f: impl FnOnce(&SystemContext<'_>) -> T) -> T {
    let archetypes: Vec<usize> = (0..world.archetype_count()).collect();
    // SAFETY: `&mut World` is held for the whole call; nothing else reads or writes it.
    let sub = unsafe { SubWorld::new(world, &archetypes) };
    let ctx = SystemContext::from_sub_world(&sub);
    f(&ctx)
}

#[test]
fn query_param_declares_its_shape() {
    let access = <QueryParam<(&Position, &mut Velocity, With<Mass>)> as SystemParam>::access();
    assert!(access.reads.contains(&TypeId::of::<Position>()));
    assert!(access.writes.contains(&TypeId::of::<Velocity>()));
    assert!(!access.writes.contains(&TypeId::of::<Position>()));
    assert!(!access.uses_commands);
}

#[test]
fn query_param_fetches_a_query_that_filters_and_writes() {
    let mut world = World::new();
    let heavy = world.spawn((Position(1.0), Velocity(3.0), Mass));
    let light = world.spawn((Position(5.0), Velocity(7.0)));

    with_ctx(&mut world, |ctx| {
        // SAFETY: the only borrow taken from `ctx`.
        let query = unsafe { <QueryParam<(&Position, With<Mass>)> as SystemParam>::fetch(ctx) };
        let positions: Vec<f32> = query.iter().map(|(position, ())| position.0).collect();
        assert_eq!(positions, [1.0], "With<Mass> keeps only the heavy entity");
    });
    with_ctx(&mut world, |ctx| {
        // SAFETY: the only borrow taken from `ctx`.
        let mut query = unsafe { <QueryParam<&mut Velocity> as SystemParam>::fetch(ctx) };
        query.for_each_mut(|_, mut velocity| velocity.0 += 100.0);
    });

    assert_eq!(world.get::<Velocity>(heavy).map(|v| v.0), Some(103.0));
    assert_eq!(world.get::<Velocity>(light).map(|v| v.0), Some(107.0));
}

#[test]
fn commands_param_declares_deferred_commands() {
    let access = <CommandsParam as SystemParam>::access();
    assert!(access.uses_commands, "a system with commands is never split into row chunks");
    assert!(access.reads.is_empty() && access.writes.is_empty());
    assert!(<CommandsParam as SystemParam>::has_deferred());

    let mut world = World::new();
    let recorded = with_ctx(&mut world, |ctx| {
        // SAFETY: the only borrow taken from `ctx`.
        let commands = unsafe { <CommandsParam as SystemParam>::fetch(ctx) };
        commands.spawn(Position(0.0));
        commands.len()
    });
    assert_eq!(recorded, 1);
    assert_eq!(world.entity_count(), 0, "recorded, not applied");
}

#[test]
fn a_tuple_of_params_declares_what_each_declares() {
    type Params = (ResRead<Gravity>, ResWrite<Score>, Emit<Hit>, CommandsParam);
    let access = <Params as SystemParam>::access();
    assert!(access.reads.contains(&TypeId::of::<Gravity>()));
    assert!(access.writes.contains(&TypeId::of::<Score>()));
    assert!(access.writes_event.iter().any(|(id, _)| *id == TypeId::of::<Hit>()));
    assert!(access.uses_commands);

    let empty = <() as SystemParam>::access();
    assert!(empty.reads.is_empty() && empty.writes.is_empty() && !empty.uses_commands);
}
