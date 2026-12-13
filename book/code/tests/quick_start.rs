//! Chapter "Quick start" (`book/src/quick-start.md`).

// ANCHOR: imports
use apex_core::prelude::*;
use apex_scheduler::{Scheduler, StageLabel};
// ANCHOR_END: imports

// ANCHOR: components
#[derive(Component, Clone, Copy, Debug, PartialEq)]
struct Position {
    x: f32,
    y: f32,
}

#[derive(Component, Clone, Copy, Debug)]
struct Velocity {
    x: f32,
    y: f32,
}
// ANCHOR_END: components

// ANCHOR: system
system! {
    fn movement(q: (&Velocity, &mut Position)) {
        q.for_each_mut(|_entity, (velocity, mut position)| {
            position.x += velocity.x;
            position.y += velocity.y;
        });
    }
}
// ANCHOR_END: system

#[test]
fn quick_start() {
    // ANCHOR: world
    let mut world = World::new();
    let ball = world.spawn((Position { x: 0.0, y: 0.0 }, Velocity { x: 1.0, y: 2.0 }));
    // No `Velocity`: the movement system does not match this entity.
    let wall = world.spawn((Position { x: 5.0, y: 5.0 },));
    // ANCHOR_END: world

    // ANCHOR: schedule
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, movement);
    scheduler.compile_with_world(&world).unwrap();
    for _ in 0..3 {
        scheduler.run(&mut world);
    }
    // ANCHOR_END: schedule

    // ANCHOR: check
    assert_eq!(*world.get::<Position>(ball).unwrap(), Position { x: 3.0, y: 6.0 });
    assert_eq!(*world.get::<Position>(wall).unwrap(), Position { x: 5.0, y: 5.0 });
    // ANCHOR_END: check
}
