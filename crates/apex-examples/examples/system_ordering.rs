//! The order systems run in: the stages of a frame, a stage of your own, the order the data
//! implies inside a stage, and the explicit `.before()`, `.after()` and `.chain()`.
//!
//! Run: cargo run -p apex-examples --example system_ordering

use apex_core::prelude::*;
use apex_scheduler::prelude::*;

/// The named systems below write their name here, so `main` can print the order they ran in.
#[derive(Default)]
struct Trace(Vec<&'static str>);

#[derive(Component)]
struct Position(f32);

#[derive(Component)]
struct Velocity(f32);

// One system for each built-in stage, and one for the stage of our own ("ai").
fn load_level(mut trace: ResMut<Trace>) {
    trace.0.push("load_level");
}
fn begin_frame(mut trace: ResMut<Trace>) {
    trace.0.push("begin_frame");
}
fn read_input(mut trace: ResMut<Trace>) {
    trace.0.push("read_input");
}
fn think(mut trace: ResMut<Trace>) {
    trace.0.push("think");
}
fn resolve_collisions(mut trace: ResMut<Trace>) {
    trace.0.push("resolve_collisions");
}
fn end_frame(mut trace: ResMut<Trace>) {
    trace.0.push("end_frame");
}

// Inside a stage the data decides: `integrate` reads the Velocity that `accelerate` writes, so
// it runs after it, whatever order they are added in.
fn accelerate(mut q: Query<&mut Velocity>) {
    q.for_each_mut(|_, mut velocity| velocity.0 += 1.0);
}
fn integrate(mut q: Query<(&Velocity, &mut Position)>) {
    q.for_each_mut(|_, (velocity, mut position)| position.0 += velocity.0);
}

// These three only share the trace, so the data gives them no useful order: we state it.
fn pick_target(mut trace: ResMut<Trace>) {
    trace.0.push("pick_target");
}
fn aim(mut trace: ResMut<Trace>) {
    trace.0.push("aim");
}
fn fire(mut trace: ResMut<Trace>) {
    trace.0.push("fire");
}

fn main() {
    let mut world = World::new();
    world.insert_resource(Trace::default());
    let ball = world.spawn((Position(0.0), Velocity(0.0)));

    let mut scheduler = Scheduler::new();

    // Stages run in a fixed order; the order of these calls does not matter.
    scheduler.add_systems(StageLabel::Last, end_frame);
    scheduler.add_systems(StageLabel::PostUpdate, resolve_collisions);
    scheduler.add_systems(StageLabel::PreUpdate, read_input);
    scheduler.add_systems(StageLabel::First, begin_frame);
    scheduler.add_systems(StageLabel::Startup, load_level);

    // A stage of our own, placed right before Update. Without a place a custom stage runs after
    // `Last`.
    scheduler.add_systems(StageLabel::tag("ai"), think);
    scheduler.insert_stage_before(StageLabel::Update, StageLabel::tag("ai"));

    // Added reader first: the scheduler still runs the writer first.
    scheduler.add_systems(StageLabel::Update, (integrate, accelerate));

    // `.chain()` runs a tuple in the order written, `.after()` and `.before()` take the other
    // system itself. `pick_target` is added last but runs first.
    scheduler.add_systems(StageLabel::Update, (aim, fire).chain().after(integrate));
    scheduler.add_systems(StageLabel::Update, pick_target.before(aim));

    scheduler.compile_with_world(&world).unwrap();
    // Each "Group N" line of the plan is a group of systems that may run at the same time; the
    // label in brackets is the stage of the frame the group belongs to.
    println!("{}", scheduler.debug_plan_verbose());

    let mut frames = Vec::new();
    for frame in 1..=2 {
        scheduler.run(&mut world);
        let ran = std::mem::take(&mut world.resource_mut::<Trace>().0);
        let velocity = world.get::<Velocity>(ball).unwrap().0;
        let position = world.get::<Position>(ball).unwrap().0;
        println!("frame {frame}: {}", ran.join(" -> "));
        println!("         ball: velocity {velocity}, position {position}");
        frames.push(ran);
    }

    let every_frame = [
        "begin_frame", "read_input", "think", "pick_target", "aim", "fire",
        "resolve_collisions", "end_frame",
    ];
    // Startup runs on the first frame only.
    assert_eq!(frames[0][0], "load_level");
    assert_eq!(frames[0][1..], every_frame);
    assert_eq!(frames[1], every_frame);
    // Position 1 + 2: each frame `integrate` saw the velocity `accelerate` had just written.
    assert_eq!(world.get::<Position>(ball).unwrap().0, 3.0);
}
