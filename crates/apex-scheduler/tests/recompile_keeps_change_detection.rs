//! A rebuilt plan keeps every system's change-detection baseline.
//!
//! `compile` used to clear the per-system `last_run` ticks, so adding or removing ANY system
//! made every other system see every entity as changed on the next frame - and a script
//! engine that re-registered its systems each frame turned `Changed` into "everything, always"
//! (SCRIPT-RELOAD-LOOP). The baselines are keyed by `SystemId`, which is never reused.

use apex_core::prelude::*;
use apex_scheduler::{Scheduler, StageLabel};

#[derive(Component)]
struct Pos(f32);

#[derive(Default)]
struct Changes(Vec<usize>);

fn count_changed(q: Query<&Pos, Changed<Pos>>, mut log: ResMut<Changes>) {
    log.0.push(q.iter().count());
}

fn idle(_: Query<&Pos>) {}

fn idle_too(_: Query<&Pos>) {}

#[test]
fn adding_systems_does_not_reset_the_others() {
    let mut world = World::new();
    world.insert_resource(Changes::default());
    let moved = world.spawn(Pos(0.0));
    world.spawn(Pos(1.0));
    let mut sched = Scheduler::new();
    sched.add_systems(StageLabel::Update, count_changed);

    sched.run(&mut world); // first run: both are new
    sched.add_systems(StageLabel::Update, idle); // the plan is rebuilt
    sched.run(&mut world);
    world.get_mut::<Pos>(moved).unwrap().0 = 2.0;
    sched.add_systems(StageLabel::PostUpdate, idle_too); // and again
    sched.run(&mut world);

    assert_eq!(world.resource::<Changes>().0, vec![2, 0, 1]);
}
