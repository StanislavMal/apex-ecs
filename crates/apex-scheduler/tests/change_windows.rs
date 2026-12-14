//! Everything the scheduler runs reads `Changed`/`Added` against its OWN window.
//!
//! An exclusive system reads the world through `World::query`, a run condition through the
//! `&World` it is handed. Both used to compare against `Tick::ZERO` - every entity changed on
//! every frame - and once the world queries took the world's window, that window was the
//! stage's, which a rebuilt plan reset and which a co-staged system kept advancing while a
//! gated reader slept (EXCL-CHANGED). Bevy runs an exclusive system inside
//! `last_change_tick_scope(system.last_run)`; so do we, and a condition gets its own window.

use std::sync::{Arc, Mutex};

use apex_core::prelude::*;
use apex_core::world::SystemContext;
use apex_core::AccessDescriptor;
use apex_scheduler::prelude::*;

#[derive(Component)]
struct Pos(f32);

#[derive(Default)]
struct Seen(Vec<usize>);

struct Awake(bool);

struct Mutate(bool);

#[derive(Default)]
struct Ran(Vec<u32>);

struct Frame(u32);

fn changed_in(world: &World) -> usize {
    world.query::<(&Pos, Changed<Pos>)>().iter().count()
}

fn exclusive_reader(world: &mut World) {
    let n = changed_in(world);
    world.resource_mut::<Seen>().0.push(n);
}

fn idle(_: Query<&Pos>) {}

fn frame(sched: &mut Scheduler, world: &mut World, sequential: bool) {
    if sequential {
        sched.run_sequential(world);
    } else {
        sched.run(world);
    }
}

fn world_of_two() -> (World, Entity) {
    let mut world = World::new();
    world.insert_resource(Seen::default());
    let moved = world.spawn(Pos(0.0));
    world.spawn(Pos(1.0));
    (world, moved)
}

#[test]
fn an_exclusive_reader_sees_only_what_changed_since_it_last_ran() {
    for sequential in [false, true] {
        let (mut world, moved) = world_of_two();
        let mut sched = Scheduler::new();
        sched.add_systems(StageLabel::Update, seq("reader", exclusive_reader));

        for _ in 0..3 {
            frame(&mut sched, &mut world, sequential);
        }
        world.get_mut::<Pos>(moved).unwrap().0 = 2.0;
        frame(&mut sched, &mut world, sequential);

        assert_eq!(world.resource::<Seen>().0, vec![2, 0, 0, 1], "sequential: {sequential}");
    }
}

#[test]
fn a_gated_exclusive_reader_sees_what_changed_while_it_slept() {
    for sequential in [false, true] {
        let (mut world, moved) = world_of_two();
        world.insert_resource(Awake(true));
        let mut sched = Scheduler::new();
        // A partner in the same stage keeps the stage running while the reader sleeps.
        sched.add_systems(StageLabel::Update, seq("partner", |_: &mut World| {}));
        sched.add_systems(
            StageLabel::Update,
            seq("reader", exclusive_reader).run_if(|w: &World| w.resource::<Awake>().0),
        );

        frame(&mut sched, &mut world, sequential); // the reader sees both new entities
        world.resource_mut::<Awake>().0 = false;
        frame(&mut sched, &mut world, sequential);
        world.get_mut::<Pos>(moved).unwrap().0 = 2.0; // changed while the reader sleeps
        frame(&mut sched, &mut world, sequential);
        world.resource_mut::<Awake>().0 = true;
        frame(&mut sched, &mut world, sequential);

        assert_eq!(world.resource::<Seen>().0, vec![2, 1], "sequential: {sequential}");
    }
}

#[test]
fn a_rebuilt_plan_keeps_an_exclusive_readers_window() {
    for sequential in [false, true] {
        let (mut world, _) = world_of_two();
        let mut sched = Scheduler::new();
        sched.add_systems(StageLabel::Update, seq("reader", exclusive_reader));

        frame(&mut sched, &mut world, sequential);
        frame(&mut sched, &mut world, sequential);
        sched.add_systems(StageLabel::PostUpdate, idle); // the plan is rebuilt
        frame(&mut sched, &mut world, sequential);

        assert_eq!(world.resource::<Seen>().0, vec![2, 0, 0], "sequential: {sequential}");
    }
}

/// The condition runs first in the frame; the change it must see was made by a LATER stage of
/// the previous frame - after the frame boundary the world's own window had moved past it.
#[test]
fn a_run_condition_sees_only_what_changed_since_it_last_checked() {
    for sequential in [false, true] {
        let mut world = World::new();
        let e = world.spawn(Pos(0.0));
        world.insert_resource(Mutate(false));
        world.insert_resource(Ran::default());
        world.insert_resource(Frame(0));
        let mut sched = Scheduler::new();
        sched.add_systems(
            StageLabel::First,
            seq("on_change", |w: &mut World| {
                let f = w.resource::<Frame>().0;
                w.resource_mut::<Ran>().0.push(f);
            })
            .run_if(|w: &World| changed_in(w) > 0),
        );
        sched.add_systems(
            StageLabel::PostUpdate,
            seq("mutator", move |w: &mut World| {
                if w.resource::<Mutate>().0 {
                    w.get_mut::<Pos>(e).unwrap().0 += 1.0;
                }
            }),
        );

        for f in 1..=5 {
            world.resource_mut::<Frame>().0 = f;
            world.resource_mut::<Mutate>().0 = f == 2;
            frame(&mut sched, &mut world, sequential);
        }

        // Frame 1 sees the spawn, frame 3 the write the mutator made late in frame 2.
        assert_eq!(world.resource::<Ran>().0, vec![1, 3], "sequential: {sequential}");
    }
}

/// A system's relation queries read its own window - they compared against `Tick::ZERO`.
#[test]
fn a_systems_relation_queries_read_its_own_window() {
    for sequential in [false, true] {
        let mut world = World::new();
        let parent = world.spawn(Pos(9.0));
        let moved = world.spawn(Pos(0.0));
        let still = world.spawn(Pos(1.0));
        world.add_relation(moved, ChildOf, parent);
        world.add_relation(still, ChildOf, parent);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let mut sched = Scheduler::new();
        sched.add_dynamic_system(
            "children",
            AccessDescriptor::new().read::<Pos>(),
            move |ctx: SystemContext<'_>| {
                let any = ctx.query_wildcard::<ChildOf, (&Pos, Changed<Pos>)>(ChildOf).count();
                let of = ctx.query_relation::<ChildOf, (&Pos, Changed<Pos>)>(ChildOf, parent).count();
                log.lock().unwrap().push((any, of));
            },
        );

        frame(&mut sched, &mut world, sequential);
        frame(&mut sched, &mut world, sequential);
        world.get_mut::<Pos>(moved).unwrap().0 = 2.0;
        frame(&mut sched, &mut world, sequential);

        assert_eq!(*seen.lock().unwrap(), vec![(2, 2), (0, 0), (1, 1)], "sequential: {sequential}");
    }
}

/// A runner that reads the shared world directly gets the oldest window of the systems in its
/// stage. That window was the stage's own, and every rebuilt plan reset it to `Tick::ZERO`.
#[test]
fn the_worlds_window_in_a_stage_survives_a_rebuilt_plan() {
    for sequential in [false, true] {
        let (mut world, moved) = world_of_two();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let mut sched = Scheduler::new();
        sched.add_dynamic_system(
            "raw",
            AccessDescriptor::new().read::<Pos>(),
            // SAFETY: the runner reads only `Pos`, which it declares.
            move |ctx: SystemContext<'_>| log.lock().unwrap().push(changed_in(unsafe { ctx.world_ref() })),
        );

        frame(&mut sched, &mut world, sequential);
        frame(&mut sched, &mut world, sequential);
        sched.add_systems(StageLabel::PostUpdate, idle); // the plan is rebuilt
        frame(&mut sched, &mut world, sequential);
        world.get_mut::<Pos>(moved).unwrap().0 = 2.0;
        frame(&mut sched, &mut world, sequential);

        assert_eq!(*seen.lock().unwrap(), vec![2, 0, 0, 1], "sequential: {sequential}");
    }
}

/// The world's window in a stage is the oldest window of the systems running there. A system
/// that wakes beside the reader - here one that has never run, whose first run sees
/// everything - widens it; the exclusive reader still reads only its own.
#[test]
fn an_exclusive_reader_beside_a_waking_system_keeps_its_own_window() {
    for sequential in [false, true] {
        let (mut world, _) = world_of_two();
        world.insert_resource(Awake(false));
        let mut sched = Scheduler::new();
        sched.add_systems(StageLabel::Update, seq("reader", exclusive_reader));
        sched.add_systems(
            StageLabel::Update,
            seq("sleeper", |_: &mut World| {}).run_if(|w: &World| w.resource::<Awake>().0),
        );

        frame(&mut sched, &mut world, sequential);
        frame(&mut sched, &mut world, sequential);
        world.resource_mut::<Awake>().0 = true; // the sleeper runs for the first time
        frame(&mut sched, &mut world, sequential);

        assert_eq!(world.resource::<Seen>().0, vec![2, 0, 0], "sequential: {sequential}");
    }
}
