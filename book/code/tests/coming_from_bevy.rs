//! The code of the chapter "Coming from Bevy" (`book/src/coming-from-bevy.md`).
//! Every claim the chapter makes about this crate's behaviour is an `assert` here; what it says
//! about Bevy is read from Bevy's source at the version the chapter names.

// ANCHOR: imports
use apex_core::prelude::*;
use apex_scheduler::prelude::*;
use apex_scheduler::SchedulerError;
// ANCHOR_END: imports

// ANCHOR: program
#[derive(Component)]
struct Position(f32);

#[derive(Component)]
struct Velocity(f32);

#[derive(Component)]
struct Player;

// A resource and an event are plain types: no derive.
#[derive(Default)]
struct Score(u32);

struct Crossed {
    line: f32,
}

fn setup(commands: &mut Commands) {
    commands.spawn((Position(0.0), Velocity(2.0), Player));
    commands.spawn((Position(0.0), Velocity(1.0)));
}

fn movement(mut bodies: Query<(&Velocity, &mut Position)>) {
    for (velocity, mut position) in bodies.iter_mut() {
        position.0 += velocity.0;
    }
}

fn finish_line(players: Query<&Position, With<Player>>, mut crossed: EventWriter<Crossed>) {
    for position in players.iter() {
        if position.0 >= 4.0 {
            crossed.send(Crossed { line: 4.0 });
        }
    }
}

fn tally(mut crossed: EventReader<Crossed>, mut score: ResMut<Score>) {
    for event in crossed.read() {
        assert_eq!(event.line, 4.0);
        score.0 += 1;
    }
}
// ANCHOR_END: program

#[test]
fn the_same_program() {
    // ANCHOR: run
    let mut world = World::new();
    world.insert_resource(Score::default());
    world.add_event::<Crossed>();

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Startup, setup);
    scheduler.add_systems(StageLabel::Update, (movement, finish_line, tally).chain());
    scheduler.compile_with_world(&world).unwrap();

    for _ in 0..3 {
        scheduler.run(&mut world); // one frame
    }
    // ANCHOR_END: run

    // ANCHOR: outside
    // Outside the systems, a query is built on the world; `single` returns a `Result`.
    let player = Query::<&Position, With<Player>>::new(&world);
    assert_eq!(player.single().map(|position| position.0), Ok(6.0));
    assert_eq!(world.resource::<Score>().0, 2); // frames 2 and 3 crossed the line
    // ANCHOR_END: outside
}

#[test]
fn a_writer_runs_before_its_readers_without_being_told() {
    let mut world = World::new();
    world.insert_resource(Score::default());
    world.add_event::<Crossed>();
    world.spawn((Position(4.0), Player));

    // ANCHOR: data_order
    // No `.chain()`, and the reader is added first: the scheduler still runs the sender of
    // `Crossed` before its reader, so the event is read in the frame it was sent.
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (tally, finish_line));
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Score>().0, 1);
    // ANCHOR_END: data_order
}

// ANCHOR: feed_each_other
#[derive(Default)]
struct Heat(f32);

#[derive(Default)]
struct Fan(f32);

fn warm(mut heat: ResMut<Heat>, fan: Res<Fan>) {
    heat.0 += 1.0 - fan.0;
}

fn cool(heat: Res<Heat>, mut fan: ResMut<Fan>) {
    fan.0 = heat.0 / 10.0;
}
// ANCHOR_END: feed_each_other

#[test]
fn two_systems_that_feed_each_other_need_an_order() {
    let mut world = World::new();
    world.insert_resource(Heat::default());
    world.insert_resource(Fan::default());

    // ANCHOR: feed_each_other_refused
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (warm, cool));
    let refused = scheduler.compile_with_world(&world);
    // Which runs first is yours to say; the scheduler will not pick.
    assert!(matches!(refused, Err(SchedulerError::CircularDependency { .. })));

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (warm, cool).chain());
    assert!(scheduler.compile_with_world(&world).is_ok());
    // ANCHOR_END: feed_each_other_refused
}

// ANCHOR: single
fn follow(player: Single<&Position, With<Player>>, mut score: ResMut<Score>) {
    score.0 = player.0 as u32;
}
// ANCHOR_END: single

#[test]
fn a_single_that_does_not_match_one_entity_skips_the_system() {
    let mut world = World::new();
    world.insert_resource(Score(7));

    // ANCHOR: single_run
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, follow);
    scheduler.compile_with_world(&world).unwrap();

    scheduler.run(&mut world); // no player: `follow` is skipped
    assert_eq!(world.resource::<Score>().0, 7);

    world.spawn((Position(3.0), Player));
    scheduler.run(&mut world); // exactly one: it runs
    assert_eq!(world.resource::<Score>().0, 3);
    // ANCHOR_END: single_run
}

#[test]
fn a_parent_takes_its_children_with_it() {
    // ANCHOR: despawn_tree
    let mut world = World::new();
    let ship = world.spawn((Position(0.0),));
    let crew = world.spawn((Position(0.0),));
    world.add_relation(crew, ChildOf, ship);

    world.despawn(ship);
    assert!(!world.is_alive(crew)); // `ChildOf` cascades: the child goes with its parent
    // ANCHOR_END: despawn_tree
}
