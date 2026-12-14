//! Two kinds of parallelism: one system splitting its own query across threads with
//! `par_for_each_mut`, and the scheduler running systems that share no data side by side.
//!
//! Run: cargo run -p apex-examples --example parallel_query

use apex_core::prelude::*;
use apex_scheduler::prelude::*;

#[derive(Component)]
struct Position(f32);

#[derive(Component)]
struct Velocity(f32);

#[derive(Component)]
struct Health(u32);

const BALLS: usize = 10_000;

/// Hands ranges of rows to worker threads. The closure runs on several threads at once, so it
/// must not depend on the order of the rows.
fn movement(mut q: Query<(&Velocity, &mut Position)>) {
    q.par_for_each_mut(|_, (velocity, mut position)| position.0 += velocity.0);
}

fn gravity(mut q: Query<&mut Velocity>) {
    q.par_for_each_mut(|_, mut velocity| velocity.0 -= 1.0);
}

fn regenerate(mut q: Query<&mut Health>) {
    q.par_for_each_mut(|_, mut health| health.0 = (health.0 + 5).min(100));
}

fn main() {
    let mut world = World::new();
    world.spawn_many(BALLS, |i| (Position(0.0), Velocity(0.0), Health(80 + (i % 20) as u32)));

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (movement, gravity, regenerate));
    scheduler.compile_with_world(&world).unwrap();

    // Each "Group N" line of the plan is a group. `gravity` and `regenerate` share nothing: one
    // group, free to run at the same time. `movement` reads the Velocity `gravity` writes, so it
    // waits for it in a group of its own.
    println!("{}", scheduler.debug_plan());
    let groups = scheduler.stages().unwrap();
    assert_eq!(groups.iter().map(|g| g.system_count()).collect::<Vec<_>>(), [2, 1]);
    assert!(groups[0].is_parallelizable());

    // Whether a group really goes to several threads is decided frame by frame: a group too
    // small to gain from threads runs on one. The result is the same either way.
    for frame in 1..=4 {
        scheduler.run(&mut world);
        let lowest = world.query::<&Position>().iter().map(|p| p.0).fold(f32::MAX, f32::min);
        let highest = world.query::<&Position>().iter().map(|p| p.0).fold(f32::MIN, f32::max);
        let healthy = world.query::<&Health>().iter().filter(|h| h.0 == 100).count();
        println!(
            "frame {frame}: positions from {lowest} to {highest}, {healthy} of {BALLS} balls at full health"
        );
    }

    // Velocities -1, -2, -3, -4 summed over four frames: every ball moved the same.
    assert!(world.query::<&Position>().iter().all(|p| p.0 == -10.0));
    assert!(world.query::<&Health>().iter().all(|h| h.0 == 100));
}
