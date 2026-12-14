//! The code of the chapter "Resources" (`book/src/resources.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.

use apex_core::prelude::*;
use apex_scheduler::{FnSystemExt, Scheduler, StageLabel};

// ANCHOR: types
#[derive(Debug, PartialEq)]
struct Settings {
    volume: f32,
}

#[derive(Default)]
struct Score(u32);
// ANCHOR_END: types

#[test]
fn a_resource_is_one_value_per_type() {
    // ANCHOR: basics
    let mut world = World::new();
    world.insert_resource(Settings { volume: 0.8 });
    world.insert_resource(Score::default());

    assert_eq!(world.resource::<Settings>().volume, 0.8);
    world.resource_mut::<Score>().0 += 5;
    assert_eq!(world.resource::<Score>().0, 5);

    world.insert_resource(Score(1)); // a second insert replaces the value
    assert_eq!(world.resource::<Score>().0, 1);
    // ANCHOR_END: basics
}

#[test]
fn maybe_there() {
    // ANCHOR: optional
    let mut world = World::new();
    assert!(!world.has_resource::<Score>());
    assert!(world.try_resource::<Score>().is_none());

    world.insert_resource(Score(3));
    if let Some(mut score) = world.try_resource_mut::<Score>() {
        score.0 += 1;
    }
    assert_eq!(world.remove_resource::<Score>().map(|score| score.0), Some(4));
    assert!(!world.has_resource::<Score>());
    // ANCHOR_END: optional
}

#[test]
#[should_panic]
fn a_missing_resource_panics() {
    // ANCHOR: missing
    let world = World::new();
    let _ = world.resource::<Score>(); // panics: there is no Score
    // ANCHOR_END: missing
}

#[test]
fn a_change_is_a_write() {
    let mut world = World::new();
    world.insert_resource(Settings { volume: 0.8 });
    let inserted = world.resource_changed_tick::<Settings>().unwrap();
    world.increment_change_tick();

    // ANCHOR: lazy
    let settings = world.resource_mut::<Settings>();
    assert_eq!(settings.volume, 0.8); // taking ResMut and reading is not a change
    // ANCHOR_END: lazy
    assert_eq!(world.resource_changed_tick::<Settings>(), Some(inserted));

    // ANCHOR: set_if_neq
    world.resource_mut::<Settings>().set_if_neq(Settings { volume: 0.8 }); // equal: no change
    // ANCHOR_END: set_if_neq
    assert_eq!(world.resource_changed_tick::<Settings>(), Some(inserted));

    world.resource_mut::<Settings>().volume = 0.5;
    assert!(world.resource_changed_tick::<Settings>().unwrap() > inserted);
}

// ANCHOR: systems
system! {
    fn score_points(scorers: (&Scorer,), settings: Res<Settings>, score: ResMut<Score>) {
        scorers.for_each(|_, (scorer,)| {
            if settings.volume > 0.0 {
                score.0 += scorer.0;
            }
        });
    }
}

fn double_score(mut score: ResMut<Score>) {
    score.0 *= 2;
}
// ANCHOR_END: systems

#[derive(Component)]
struct Scorer(u32);

#[test]
fn systems_declare_what_they_read_and_write() {
    let mut world = World::new();
    world.insert_resource(Settings { volume: 1.0 });
    world.insert_resource(Score(0));
    world.spawn(Scorer(2));
    world.spawn(Scorer(3));

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, score_points);
    scheduler.add_systems(StageLabel::PostUpdate, double_score);
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Score>().0, 10);
}

// ANCHOR: is_changed
#[derive(Default)]
struct Mixer {
    applied: Vec<f32>,
}

/// Pushes the volume to the mixer only when the settings changed since this system last ran.
fn apply_volume(settings: Res<Settings>, mut mixer: ResMut<Mixer>) {
    if settings.is_changed() {
        mixer.applied.push(settings.volume);
    }
}
// ANCHOR_END: is_changed

#[test]
fn a_system_sees_each_write_of_a_resource_once() {
    let mut world = World::new();
    world.insert_resource(Settings { volume: 0.8 });
    world.insert_resource(Mixer::default());
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, apply_volume);
    scheduler.compile_with_world(&world).unwrap();

    // ANCHOR: is_changed_run
    scheduler.run(&mut world); // the first run sees the resource as new
    scheduler.run(&mut world); // nothing written since
    world.resource_mut::<Settings>().volume = 0.5;
    scheduler.run(&mut world); // the write
    let _ = world.resource_mut::<Settings>().volume; // taking ResMut and reading is not a write
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Mixer>().applied, vec![0.8, 0.5]);
    // ANCHOR_END: is_changed_run
}

// ANCHOR: is_added
#[derive(Default)]
struct Welcomed(u32);

fn welcome(score: Option<Res<Score>>, mut welcomed: ResMut<Welcomed>) {
    if score.is_some_and(|score| score.is_added()) {
        welcomed.0 += 1;
    }
}
// ANCHOR_END: is_added

struct Awake(bool);

#[derive(Default)]
struct Noticed(u32);

fn notice(score: Res<Score>, mut noticed: ResMut<Noticed>) {
    if score.is_changed() {
        noticed.0 += 1;
    }
}

#[test]
fn a_sleeping_system_catches_up_on_a_resource() {
    let mut world = World::new();
    world.insert_resource(Score(0));
    world.insert_resource(Noticed::default());
    world.insert_resource(Awake(true));
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(
        StageLabel::Update,
        notice.run_if(|world: &World| world.resource::<Awake>().0),
    );
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world); // new
    world.resource_mut::<Awake>().0 = false;
    world.resource_mut::<Score>().0 = 1;
    scheduler.run(&mut world); // asleep while the score changes
    scheduler.run(&mut world);
    world.resource_mut::<Awake>().0 = true;
    scheduler.run(&mut world); // its window began when it last ran: it sees the write
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Noticed>().0, 2);
}

#[test]
fn a_system_sees_a_resource_arrive() {
    let mut world = World::new();
    world.insert_resource(Welcomed::default());
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, welcome);
    scheduler.compile_with_world(&world).unwrap();

    // ANCHOR: is_added_run
    scheduler.run(&mut world); // no Score yet
    world.insert_resource(Score(0));
    scheduler.run(&mut world); // it arrived
    world.insert_resource(Score(7)); // inserting over it replaces the value: a change, not an addition
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Welcomed>().0, 1);
    // ANCHOR_END: is_added_run
}
