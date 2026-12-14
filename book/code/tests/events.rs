//! The code of the chapter "Events" (`book/src/events.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.

use apex_core::prelude::*;
use apex_scheduler::{Scheduler, StageLabel};

// ANCHOR: event
#[derive(Debug, Clone, PartialEq)]
struct Hit {
    target: Entity,
    damage: u32,
}
// ANCHOR_END: event

#[derive(Component, Debug, PartialEq)]
struct Health(u32);

// ANCHOR: systems
fn shoot(mut hits: EventWriter<Hit>, targets: Query<Entity, With<Health>>) {
    for target in targets.iter() {
        hits.send(Hit { target, damage: 10 });
    }
}

fn apply_hits(mut hits: EventReader<Hit>, mut healths: Query<&mut Health>) {
    for hit in hits.read() {
        if let Some(mut health) = healths.get_mut(hit.target) {
            health.0 = health.0.saturating_sub(hit.damage);
        }
    }
}
// ANCHOR_END: systems

// ANCHOR: macro_systems
system! {
    fn shoot_twice(targets: (Entity, &Health), hits: &mut Vec<Hit>) {
        targets.for_each(|target, _| {
            hits.send(Hit { target, damage: 1 });
            hits.send(Hit { target, damage: 1 });
        });
    }
}

system! {
    fn count_hits(hits: &[Hit], log: ResMut<HitLog>) {
        log.0.extend(hits.iter().map(|hit| hit.damage));
    }
}
// ANCHOR_END: macro_systems

#[derive(Default)]
struct HitLog(Vec<u32>);

#[test]
fn an_event_crosses_stages_in_one_frame() {
    // ANCHOR: run
    let mut world = World::new();
    world.add_event::<Hit>();
    let a = world.spawn(Health(100));
    let b = world.spawn(Health(50));

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, shoot);
    scheduler.add_systems(StageLabel::PostUpdate, apply_hits);
    scheduler.compile_with_world(&world).unwrap();

    scheduler.run(&mut world); // shot in Update, applied in PostUpdate of the same frame
    assert_eq!(world.get::<Health>(a), Some(&Health(90)));
    assert_eq!(world.get::<Health>(b), Some(&Health(40)));

    scheduler.run(&mut world); // each hit is read once
    assert_eq!(world.get::<Health>(a), Some(&Health(80)));
    // ANCHOR_END: run
}

#[test]
fn the_macro_forms() {
    let mut world = World::new();
    world.add_event::<Hit>();
    world.spawn(Health(100));
    world.insert_resource(HitLog::default());
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, shoot_twice);
    scheduler.add_systems(StageLabel::PostUpdate, count_hits);
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    assert_eq!(world.resource::<HitLog>().0, vec![1, 1]);
    scheduler.run(&mut world);
    assert_eq!(world.resource::<HitLog>().0, vec![1, 1, 1, 1]);
}

#[test]
fn outside_the_scheduler() {
    // ANCHOR: by_hand
    let mut world = World::new();
    let target = world.spawn(Health(1));

    world.send_event(Hit { target, damage: 3 });
    world.advance_frame(); // what the scheduler does after each stage: sent events become readable

    let mut reader = world.event_reader::<Hit>();
    let damage: Vec<u32> = reader.read().into_iter().map(|hit| hit.damage).collect();
    assert_eq!(damage, vec![3]);
    // ANCHOR_END: by_hand
}

#[derive(Component)]
struct Burning;

#[test]
fn removals_are_events_when_asked_for() {
    // ANCHOR: removed
    let mut world = World::new();
    world.track_removals::<Burning>();
    let torch = world.spawn(Burning);

    world.remove::<Burning>(torch);
    world.advance_frame();

    let mut reader = world.event_reader::<Removed<Burning>>();
    let put_out: Vec<Entity> = reader.read().into_iter().map(|removed| removed.entity).collect();
    assert_eq!(put_out, vec![torch]);
    // ANCHOR_END: removed
}

#[test]
fn a_writer_runs_before_its_readers() {
    let mut world = World::new();
    world.add_event::<Hit>();
    world.spawn(Health(100));
    world.insert_resource(HitLog::default());

    // ANCHOR: same_stage
    let mut scheduler = Scheduler::new();
    // The reader is listed first; the scheduler still runs the writer before it.
    scheduler.add_systems(StageLabel::Update, (count_hits, shoot_twice));
    scheduler.compile_with_world(&world).unwrap();

    scheduler.run(&mut world);
    assert_eq!(world.resource::<HitLog>().0, vec![1, 1]); // read in the frame they were sent
    // ANCHOR_END: same_stage
}

#[derive(Default)]
struct OtherLog(Vec<u32>);

fn count_hits_too(mut hits: EventReader<Hit>, mut log: ResMut<OtherLog>) {
    for hit in hits.read() {
        log.0.push(hit.damage);
    }
}

#[test]
fn every_reader_sees_every_event() {
    let mut world = World::new();
    world.add_event::<Hit>();
    world.spawn(Health(100));
    world.insert_resource(HitLog::default());
    world.insert_resource(OtherLog::default());
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, shoot_twice);
    scheduler.add_systems(StageLabel::PostUpdate, (count_hits, count_hits_too));
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    assert_eq!(world.resource::<HitLog>().0, vec![1, 1]);
    assert_eq!(world.resource::<OtherLog>().0, vec![1, 1]);
}

// ANCHOR: gated
struct Awake(bool);
// ANCHOR_END: gated

#[test]
fn a_skipped_reader_keeps_its_events() {
    use apex_scheduler::sys;
    let mut world = World::new();
    world.add_event::<Hit>();
    world.spawn(Health(100));
    world.insert_resource(HitLog::default());

    // ANCHOR: gated_run
    world.insert_resource(Awake(false));
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, shoot_twice); // two hits a frame
    scheduler.add_systems(
        StageLabel::PostUpdate,
        sys("count_hits", count_hits).run_if(|world| world.resource::<Awake>().0),
    );
    scheduler.compile_with_world(&world).unwrap();

    scheduler.run(&mut world); // skipped from the very first frame
    scheduler.run(&mut world); // skipped
    world.resource_mut::<Awake>().0 = true;
    scheduler.run(&mut world); // runs: the four it missed and the two of this frame
    assert_eq!(world.resource::<HitLog>().0.len(), 6);

    world.resource_mut::<Awake>().0 = false;
    scheduler.run(&mut world); // skipped again
    world.resource_mut::<Awake>().0 = true;
    scheduler.run(&mut world);
    assert_eq!(world.resource::<HitLog>().0.len(), 10);
    // ANCHOR_END: gated_run
}

system! {
    fn ignore_hits(hits: &[Hit], awake: Res<Awake>) {
        if !awake.0 {
            return; // ran, read nothing
        }
        let _ = hits.len();
    }
}

#[derive(Default)]
struct IgnoredLater(usize);

system! {
    fn read_after_ignoring(hits: &[Hit], awake: Res<Awake>, seen: ResMut<IgnoredLater>) {
        if awake.0 {
            seen.0 += hits.iter().len();
        }
    }
}

#[test]
fn a_reader_that_ran_has_had_its_chance() {
    let mut world = World::new();
    world.add_event::<Hit>();
    world.spawn(Health(100));
    world.insert_resource(Awake(false));
    world.insert_resource(IgnoredLater::default());
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, shoot_twice);
    scheduler.add_systems(StageLabel::PostUpdate, (ignore_hits, read_after_ignoring));
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world); // both ran, neither read: the two hits are gone for them
    world.resource_mut::<Awake>().0 = true;
    scheduler.run(&mut world);
    assert_eq!(world.resource::<IgnoredLater>().0, 2, "only this frame's hits");
}

#[test]
#[should_panic(expected = "not registered")]
fn a_reader_of_an_unknown_type_panics() {
    let mut world = World::new();
    let _ = world.event_reader::<Hit>();
}

// ANCHOR: unregistered
struct Alarm;

fn raise_alarm(mut alarms: EventWriter<Alarm>) {
    alarms.send(Alarm);
}

#[test]
#[should_panic(expected = "call `world.add_event::<events::Alarm>()`")]
fn a_system_of_an_unregistered_type_names_the_type_and_the_fix() {
    let mut world = World::new(); // no `world.add_event::<Alarm>()`
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, raise_alarm);
    scheduler.run(&mut world); // panics: `Alarm` is not registered
}
// ANCHOR_END: unregistered

#[test]
fn a_despawn_is_a_removal() {
    let mut world = World::new();
    world.track_removals::<Burning>();
    let torch = world.spawn(Burning);
    world.despawn(torch);
    world.advance_frame();
    let mut reader = world.event_reader::<Removed<Burning>>();
    let put_out: Vec<Entity> = reader.read().into_iter().map(|removed| removed.entity).collect();
    assert_eq!(put_out, vec![torch]);
}

// ANCHOR: from_outside
fn log_hits(mut hits: EventReader<Hit>, mut log: ResMut<HitLog>) {
    log.0.extend(hits.read().into_iter().map(|hit| hit.damage));
}
// ANCHOR_END: from_outside

#[test]
fn events_sent_from_outside_the_systems() {
    // ANCHOR: from_outside_run
    let mut world = World::new();
    world.add_event::<Hit>();
    world.insert_resource(HitLog::default());
    let target = world.spawn(Health(1));
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, log_hits);

    world.send_event(Hit { target, damage: 4 }); // from outside every system
    scheduler.run(&mut world);
    assert_eq!(world.resource::<HitLog>().0, vec![4]);
    // ANCHOR_END: from_outside_run
}

#[test]
fn events_from_outside_are_read_once() {
    let mut world = World::new();
    world.add_event::<Hit>();
    world.insert_resource(HitLog::default());
    let target = world.spawn(Health(1));
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, log_hits);
    scheduler.run(&mut world);

    world.send_event(Hit { target, damage: 4 });
    scheduler.run(&mut world);
    scheduler.run(&mut world);
    assert_eq!(world.resource::<HitLog>().0, vec![4]);
}

// ANCHOR: removed_systems
fn put_out(commands: &mut Commands, burning: Query<Entity, With<Burning>>) {
    for torch in burning.iter() {
        commands.entity(torch).remove::<Burning>();
    }
}

#[derive(Default)]
struct PutOut(usize);

fn count_put_out(mut removed: EventReader<Removed<Burning>>, mut count: ResMut<PutOut>) {
    count.0 += removed.read().into_iter().count();
}
// ANCHOR_END: removed_systems

#[test]
fn removals_reach_a_later_stage_of_the_same_frame() {
    let mut world = World::new();
    world.insert_resource(PutOut::default());
    world.spawn(Burning);
    world.spawn(Burning);
    // ANCHOR: removed_run
    world.track_removals::<Burning>();
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, put_out);
    scheduler.add_systems(StageLabel::PostUpdate, count_put_out);

    scheduler.run(&mut world);
    assert_eq!(world.resource::<PutOut>().0, 2); // removed in Update, read in PostUpdate
    // ANCHOR_END: removed_run
    scheduler.run(&mut world);
    assert_eq!(world.resource::<PutOut>().0, 2, "each removal read once");
}
