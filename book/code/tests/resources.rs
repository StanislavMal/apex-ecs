//! The code of the chapter "Resources" (`book/src/resources.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.

use apex_core::prelude::*;
use apex_scheduler::{Scheduler, StageLabel};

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
