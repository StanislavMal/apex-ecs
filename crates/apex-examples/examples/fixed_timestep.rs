//! A fixed time step: the `FixedUpdate` stage runs as many times per frame as the elapsed time
//! allows, so the simulation advances by the same `dt` whatever the frame rate. The time left
//! over is carried to the next frame and tells a renderer how far to interpolate.
//!
//! Run: cargo run -p apex-examples --example fixed_timestep

use apex_core::prelude::*;
use apex_scheduler::prelude::*;

/// The state before and after the last fixed step, so it can be drawn in between.
#[derive(Component)]
struct Position {
    previous: f32,
    current: f32,
}

/// Metres per second.
#[derive(Component)]
struct Velocity(f32);

/// Fixed steps run this frame.
#[derive(Default)]
struct Steps(u32);

/// Where the ball is drawn this frame.
#[derive(Default)]
struct Drawn(f32);

/// Runs in `FixedUpdate`: always advances by the fixed `dt`.
fn integrate(
    time: Res<FixedTime>,
    mut q: Query<(&Velocity, &mut Position)>,
    mut steps: ResMut<Steps>,
) {
    q.for_each_mut(|_, (velocity, mut position)| {
        position.previous = position.current;
        position.current += velocity.0 * time.dt;
    });
    steps.0 += 1;
}

/// Runs in `Update`, once per frame: draws between the last two fixed states, by the fraction of
/// a step left over. That is up to a step behind the simulation, but moves smoothly.
fn interpolate(time: Res<FixedTime>, ball: Single<&Position>, mut drawn: ResMut<Drawn>) {
    let alpha = time.overstep_fraction();
    drawn.0 = ball.previous + (ball.current - ball.previous) * alpha;
}

fn main() {
    let mut world = World::new();
    world.insert_resource(Steps::default());
    world.insert_resource(Drawn::default());
    let ball = world.spawn((Position { previous: 0.0, current: 0.0 }, Velocity(1.0)));

    // 50 steps a second, 20 ms each. A frame that falls far behind runs at most 5 steps and
    // drops the rest, so one slow frame cannot make every following frame slower.
    let mut fixed = FixedTime::from_hz(50.0);
    fixed.max_steps_per_frame = 5;
    world.insert_resource(fixed);

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::FixedUpdate, integrate);
    scheduler.add_systems(StageLabel::Update, interpolate);
    scheduler.compile_with_world(&world).unwrap();

    // Uneven frame times, in milliseconds; the fifth frame is a hitch.
    let frame_ms = [16.0, 33.0, 8.0, 50.0, 250.0, 21.0];
    let mut step_counts = Vec::new();
    let mut left_over = Vec::new();
    for (frame, ms) in frame_ms.into_iter().enumerate() {
        world.resource_mut::<Steps>().0 = 0;
        // Feed the frame's time before running the frame.
        world.resource_mut::<FixedTime>().accumulate(ms / 1000.0);
        scheduler.run(&mut world);

        let steps = world.resource::<Steps>().0;
        let overstep = world.resource::<FixedTime>().overstep_fraction();
        let position = world.get::<Position>(ball).unwrap().current;
        let drawn = world.resource::<Drawn>().0;
        println!(
            "frame {}: {ms:>3} ms, fixed steps: {steps}, ball at {position:.2} m, {overstep:.2} of a step left, drawn at {drawn:.3} m",
            frame + 1,
        );
        step_counts.push(steps);
        left_over.push(overstep);
    }

    // 16 ms is not a step yet; with 33 ms more, 49 ms make two steps and 9 ms carry over, ...
    // The 250 ms hitch would need 12 steps: it runs 5 and drops the rest.
    assert_eq!(step_counts, [0, 2, 0, 3, 5, 1]);
    for (got, want) in left_over.iter().zip([0.80, 0.45, 0.85, 0.35, 0.0, 0.05]) {
        assert!((got - want).abs() < 1e-4, "left over {got}, expected {want}");
    }
    let position = world.get::<Position>(ball).unwrap().current;
    assert!((position - 0.22).abs() < 1e-5, "11 steps of 20 ms at 1 m/s");
}
