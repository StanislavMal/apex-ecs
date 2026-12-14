//! The example of the repository's `README.md`. The README cannot include a file, so the gate
//! `the_readme_shows_the_code_its_test_runs` (in `book_includes.rs`) holds its Rust block equal to
//! the `readme` region below.

// ANCHOR: readme
use apex_core::prelude::*;
use apex_scheduler::prelude::*;

#[derive(Component)]
struct Position(f32);

#[derive(Component)]
struct Velocity(f32);

// A system is a function; its parameters say what it reads and writes.
fn movement(mut bodies: Query<(&Velocity, &mut Position)>) {
    for (velocity, mut position) in bodies.iter_mut() {
        position.0 += velocity.0;
    }
}

fn main() {
    let mut world = World::new();
    let ball = world.spawn((Position(0.0), Velocity(1.5)));

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, movement);
    scheduler.compile_with_world(&world).unwrap();

    for _ in 0..4 {
        scheduler.run(&mut world); // one frame
    }
    assert_eq!(world.get::<Position>(ball).unwrap().0, 6.0);
}
// ANCHOR_END: readme

#[test]
fn the_readme_example_runs() {
    main();
}
