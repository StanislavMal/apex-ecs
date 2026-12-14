//! An explicit order reached through a chain of systems serializes a symmetric conflict as
//! well as a direct one does (SCHED-TRANSITIVE-CYCLE).
//!
//! Five systems write one resource, so every pair conflicts symmetrically and needs some order.
//! The scheduler put an edge in registration order unless the SAME pair had an explicit order.
//! Registered as `(a, b, c).chain().after(update)`, then `update.after(first)`, then `first`,
//! the explicit order is `first -> update -> a -> b -> c` - complete and consistent - but `a`
//! was registered before `first`, the edge `a -> first` closed a cycle, and compile failed.

use apex_core::prelude::*;
use apex_scheduler::{IntoScheduleConfigs, Scheduler, StageLabel};

#[derive(Default)]
struct Trace(Vec<&'static str>);

fn first(mut t: ResMut<Trace>) {
    t.0.push("first");
}
fn update(mut t: ResMut<Trace>) {
    t.0.push("update");
}
fn a(mut t: ResMut<Trace>) {
    t.0.push("a");
}
fn b(mut t: ResMut<Trace>) {
    t.0.push("b");
}
fn c(mut t: ResMut<Trace>) {
    t.0.push("c");
}

#[test]
fn an_order_through_a_chain_needs_no_registration_order() {
    let mut world = World::new();
    world.insert_resource(Trace::default());
    let mut sched = Scheduler::new();
    sched.add_systems(StageLabel::Update, (a, b, c).chain().after(update));
    sched.add_systems(StageLabel::Update, update.after(first));
    sched.add_systems(StageLabel::Update, first);
    sched.compile().expect("the explicit order is complete and consistent");
    sched.run(&mut world);
    assert_eq!(world.resource::<Trace>().0, ["first", "update", "a", "b", "c"]);
}

#[test]
fn a_real_cycle_is_still_an_error() {
    let mut sched = Scheduler::new();
    sched.add_systems(StageLabel::Update, (a.after(b), b.after(a)));
    assert!(sched.compile().is_err(), "two explicit orders against each other");
}
