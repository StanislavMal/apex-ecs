//! The code of the chapter "Systems" (`book/src/systems.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.

// ANCHOR: imports
use apex_core::prelude::*;
use apex_scheduler::{Scheduler, StageLabel};
// ANCHOR_END: imports

#[derive(Component, Debug, Clone, Copy, PartialEq)]
struct Position {
    x: f32,
    y: f32,
}

#[derive(Component, Debug, Clone, Copy, PartialEq)]
struct Velocity {
    x: f32,
    y: f32,
}

#[derive(Component)]
struct Frozen;

#[derive(Component)]
struct Player;

// ANCHOR: resources
struct Gravity(f32);

#[derive(Default)]
struct Frames(u32);
// ANCHOR_END: resources

// ANCHOR: macro_system
system! {
    fn movement(q: (&Velocity, &mut Position, Without<Frozen>)) {
        q.for_each_mut(|_entity, (velocity, mut position, ())| {
            position.x += velocity.x;
            position.y += velocity.y;
        });
    }
}
// ANCHOR_END: macro_system

// ANCHOR: macro_params
system! {
    fn fall(q: (&mut Velocity,), gravity: Res<Gravity>, frames: ResMut<Frames>) {
        q.for_each_mut(|_, (mut velocity,)| velocity.y -= gravity.0);
        frames.0 += 1;
    }
}
// ANCHOR_END: macro_params

// ANCHOR: plain_fn
fn fall_plain(gravity: Res<Gravity>, mut q: Query<&mut Velocity, Without<Frozen>>) {
    q.for_each_mut(|_, mut velocity| velocity.y -= gravity.0);
}
// ANCHOR_END: plain_fn

// ANCHOR: param_overlap
// `hunters` visits the player too: on the player both queries borrow its `Position`.
fn chase(mut hunters: Query<&mut Position>, prey: Query<&Position, With<Player>>) {
    let Some(target) = prey.iter().next().copied() else { return };
    hunters.for_each_mut(|_, mut position| position.x += (target.x - position.x) / 2.0);
}
// ANCHOR_END: param_overlap

// ANCHOR: param_apart
fn chase_apart(mut hunters: Query<&mut Position, Without<Player>>, prey: Query<&Position, With<Player>>) {
    let Some(target) = prey.iter().next().copied() else { return };
    hunters.for_each_mut(|_, mut position| position.x += (target.x - position.x) / 2.0);
}
// ANCHOR_END: param_apart

// ANCHOR: ctx_whole_world
// `Ctx` reads the whole world, so it may not sit beside a parameter that writes.
system! {
    fn census(ctx: Ctx, frames: ResMut<Frames>) {
        frames.0 = ctx.entity_count() as u32;
    }
}

// What the body reads, taken as a parameter instead: every entity, through a query.
system! {
    fn census_by_query(all: (Entity,), frames: ResMut<Frames>) {
        frames.0 = all.iter().count() as u32;
    }
}
// ANCHOR_END: ctx_whole_world

// ANCHOR: stateful
system! {
    struct Counter {
        runs: u32 = 0,
    }
    fn run(s: &mut Self, frames: ResMut<Frames>) {
        s.runs += 1;
        frames.0 = s.runs * 10;
    }
}
// ANCHOR_END: stateful

// ANCHOR: exclusive
system! {
    fn setup(world: &mut World) {
        if world.entity_count() == 0 {
            world.spawn((Position { x: 0.0, y: 10.0 }, Velocity { x: 1.0, y: 0.0 }));
        }
    }
}
// ANCHOR_END: exclusive

fn world() -> (World, Entity, Entity) {
    let mut world = World::new();
    let ball = world.spawn((Position { x: 0.0, y: 10.0 }, Velocity { x: 1.0, y: 0.0 }));
    let ice = world.spawn((Position { x: 5.0, y: 0.0 }, Velocity { x: 1.0, y: 0.0 }, Frozen));
    world.insert_resource(Gravity(1.0));
    world.insert_resource(Frames::default());
    (world, ball, ice)
}

#[test]
fn a_macro_system_runs() {
    let (mut world, ball, ice) = world();

    // ANCHOR: register
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (fall, movement));
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    // ANCHOR_END: register

    assert_eq!(world.resource::<Frames>().0, 1);
    let ball_position = *world.get::<Position>(ball).unwrap();
    assert_eq!(ball_position.x, 1.0);
    assert_eq!(world.get::<Position>(ice), Some(&Position { x: 5.0, y: 0.0 }));
}

#[test]
fn a_plain_function_is_a_system() {
    let (mut world, ball, ice) = world();
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, fall_plain);
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    assert_eq!(world.get::<Velocity>(ball), Some(&Velocity { x: 1.0, y: -1.0 }));
    assert_eq!(world.get::<Velocity>(ice), Some(&Velocity { x: 1.0, y: 0.0 }));
}

#[test]
fn a_system_keeps_its_state() {
    let (mut world, ..) = world();
    // ANCHOR: stateful_register
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, Counter::default());
    scheduler.compile_with_world(&world).unwrap();
    for _ in 0..3 {
        scheduler.run(&mut world);
    }
    assert_eq!(world.resource::<Frames>().0, 30);
    // ANCHOR_END: stateful_register
}

#[test]
fn an_exclusive_system_has_the_whole_world() {
    let mut world = World::new();
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Startup, setup);
    scheduler.add_systems(StageLabel::Update, movement);
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    scheduler.run(&mut world);
    assert_eq!(world.entity_count(), 1);
}

#[test]
fn parameters_of_one_system_may_not_borrow_one_value() {
    // ANCHOR: param_refused
    let refused = std::panic::catch_unwind(|| {
        Scheduler::new().add_systems(StageLabel::Update, chase);
    });
    assert!(refused.is_err(), "`chase` is refused when it is registered");
    // ANCHOR_END: param_refused

    let refused = std::panic::catch_unwind(|| {
        Scheduler::new().add_systems(StageLabel::Update, census);
    });
    assert!(refused.is_err(), "`census` reads the whole world beside a write");
    let (mut counted, _, _) = world();
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, census_by_query);
    scheduler.run(&mut counted);
    assert_eq!(counted.resource::<Frames>().0, 2);

    let mut world = World::new();
    let player = world.spawn((Position { x: 10.0, y: 0.0 }, Player));
    let hunter = world.spawn((Position { x: 0.0, y: 0.0 },));
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, chase_apart);
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    assert_eq!(world.get::<Position>(hunter).map(|p| p.x), Some(5.0));
    assert_eq!(world.get::<Position>(player).map(|p| p.x), Some(10.0));
}
