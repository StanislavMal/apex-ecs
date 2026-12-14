//! Run conditions as the scheduler applies them, frame by frame: typed conditions over
//! components, combinations of conditions (AND, OR, scope), and the counting conditions
//! `every_n_frames` and `run_until`.

use apex_core::prelude::*;
use apex_scheduler::conditions::{any_with_component, every_n_frames, resource_exists, run_until};
use apex_scheduler::prelude::*;

/// How many times `counted` ran.
#[derive(Default)]
struct Runs(u32);

fn counted(mut runs: ResMut<Runs>) {
    runs.0 += 1;
}

/// A second counter, for two systems with conditions of their own.
#[derive(Default)]
struct OtherRuns(u32);

fn other_counted(mut runs: ResMut<OtherRuns>) {
    runs.0 += 1;
}

struct A(bool);
struct B(bool);

fn a(world: &World) -> bool {
    world.resource::<A>().0
}
fn b(world: &World) -> bool {
    world.resource::<B>().0
}

fn world_with(a: bool, b: bool) -> World {
    let mut world = World::new();
    world.insert_resource(Runs::default());
    world.insert_resource(A(a));
    world.insert_resource(B(b));
    world
}

/// Runs one frame of `systems` over a fresh world with the flags `a`, `b`; did `counted` run?
fn ran_once<M>(a: bool, b: bool, systems: impl IntoScheduleConfigs<M>) -> bool {
    let mut world = world_with(a, b);
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, systems);
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    world.resource::<Runs>().0 == 1
}

#[derive(Component)]
struct Player;

#[test]
fn any_with_component_follows_the_entities_frame_by_frame() {
    let mut world = World::new();
    world.insert_resource(Runs::default());
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(
        StageLabel::Update,
        counted.into_config().run_if_cond(any_with_component::<Player>()),
    );
    scheduler.compile_with_world(&world).unwrap();

    scheduler.run(&mut world);
    assert_eq!(world.resource::<Runs>().0, 0, "no player yet");

    let player = world.spawn(Player);
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Runs>().0, 1, "a player exists");

    world.despawn(player);
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Runs>().0, 1, "the player is gone");
}

#[test]
fn chained_run_if_conditions_must_all_hold() {
    for (x, y) in [(false, false), (false, true), (true, false), (true, true)] {
        assert_eq!(ran_once(x, y, counted.run_if(a).run_if(b)), x && y, "a={x} b={y}");
    }
}

#[test]
fn a_closure_condition_and_a_typed_condition_combine_with_and() {
    let both = || counted.run_if(a).run_if_cond(resource_exists::<B>());
    assert!(ran_once(true, false, both()), "B exists (its value does not matter)");
    assert!(!ran_once(false, true, both()));

    let mut world = world_with(true, true);
    world.remove_resource::<B>();
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, both());
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Runs>().0, 0, "B does not exist");
}

#[test]
fn a_tuple_of_typed_conditions_is_their_and() {
    struct Present;
    struct Absent;
    let mut world = World::new();
    world.insert_resource(Runs::default());
    world.insert_resource(OtherRuns::default());
    world.insert_resource(Present);

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(
        StageLabel::Update,
        (
            counted
                .into_config()
                .run_if_cond((resource_exists::<Present>(), resource_exists::<Runs>())),
            other_counted
                .into_config()
                .run_if_cond((resource_exists::<Present>(), resource_exists::<Absent>())),
        ),
    );
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Runs>().0, 1, "both exist");
    assert_eq!(world.resource::<OtherRuns>().0, 0, "one is missing");
}

#[test]
fn or_else_adds_an_alternative_to_run_if() {
    for (x, y) in [(false, false), (false, true), (true, false), (true, true)] {
        assert_eq!(ran_once(x, y, counted.run_if(a).or_else(b)), x || y, "a={x} b={y}");
    }
}

/// `or_else` as a system's first condition is the whole condition: the system starts with no
/// condition, which runs always, and an alternative to "always" would never be false.
#[test]
fn or_else_as_the_first_condition_is_only_that_condition() {
    for (x, y) in [(false, false), (false, true), (true, false), (true, true)] {
        assert_eq!(ran_once(x, y, counted.or_else(a).or_else(b)), x || y, "a={x} b={y}");
        assert_eq!(ran_once(x, y, counted.or_else(a)), x, "a={x}");
    }
}

#[test]
fn a_scope_condition_and_the_systems_own_combine_with_and() {
    struct Scope(bool);
    for (scope, own) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut world = world_with(own, false);
        world.insert_resource(Scope(scope));
        let mut scheduler = Scheduler::new();
        scheduler.scoped(|s| {
            s.run_condition(|world: &World| world.resource::<Scope>().0);
            s.add_systems(StageLabel::Update, counted.run_if(a));
        });
        scheduler.compile_with_world(&world).unwrap();
        scheduler.run(&mut world);
        assert_eq!(world.resource::<Runs>().0 == 1, scope && own, "scope={scope} own={own}");
    }
}

/// The frames a system ran on, counted from 0.
#[derive(Default)]
struct RanOn {
    frame: u32,
    ran: Vec<u32>,
}

fn record(mut log: ResMut<RanOn>) {
    let frame = log.frame;
    log.ran.push(frame);
}

#[test]
fn every_n_frames_runs_on_the_first_frame_and_every_nth_after_it() {
    let mut world = World::new();
    world.insert_resource(RanOn::default());
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, record.into_config().run_if_cond(every_n_frames(60)));
    scheduler.compile_with_world(&world).unwrap();
    for frame in 0..150 {
        world.resource_mut::<RanOn>().frame = frame;
        scheduler.run(&mut world);
    }
    assert_eq!(world.resource::<RanOn>().ran, [0, 60, 120]);
}

#[test]
fn each_system_counts_its_own_run_until() {
    let mut world = World::new();
    world.insert_resource(Runs::default());
    world.insert_resource(OtherRuns::default());
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(
        StageLabel::Update,
        (
            counted.into_config().run_if_cond(run_until(3)),
            other_counted.into_config().run_if_cond(run_until(5)),
        ),
    );
    scheduler.compile_with_world(&world).unwrap();
    for _ in 0..10 {
        scheduler.run(&mut world);
    }
    assert_eq!(world.resource::<Runs>().0, 3);
    assert_eq!(world.resource::<OtherRuns>().0, 5);
}

struct Alarm;

fn raise_alarm(mut alarms: EventWriter<Alarm>) {
    alarms.send(Alarm);
}

/// A system of an event type the world never registered is refused before anything runs, with the
/// system's name, the type and the call that registers it.
#[test]
#[should_panic(expected = "system `raise_alarm` sends events of type")]
fn a_system_of_an_unregistered_event_type_is_refused_before_it_runs() {
    let mut world = World::new();
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, raise_alarm);
    scheduler.run(&mut world);
}

/// A tuple of conditions is a condition that holds when all of them do, for every length up to
/// twelve. Nine and ten were missing: a tuple of that many did not implement `Condition`.
#[test]
fn a_tuple_of_any_length_up_to_twelve_is_a_condition() {
    fn holds(condition: impl Condition, world: &World) -> bool {
        condition.check(world)
    }
    let mut world = World::new();
    world.insert_resource(Runs::default());
    let r = resource_exists::<Runs>;
    assert!(holds((r(), r(), r(), r(), r(), r(), r(), r(), r()), &world));
    assert!(holds((r(), r(), r(), r(), r(), r(), r(), r(), r(), r()), &world));
    assert!(!holds((r(), r(), r(), r(), r(), r(), r(), r(), r(), resource_exists::<OtherRuns>()), &world));
}

struct Ping;

fn send_ping(mut pings: EventWriter<Ping>) {
    pings.send(Ping);
}

fn read_ping(mut pings: EventReader<Ping>) {
    for _ in pings.read() {}
}

/// Turning the event order off or on after a compile changes the next plan: the dependency graph
/// is incremental and only ever adds edges, so the setting used to keep whatever edges the first
/// compile laid down.
#[test]
fn the_event_order_setting_holds_after_the_first_compile() {
    let mut world = World::new();
    world.add_event::<Ping>();
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (read_ping, send_ping));
    let groups = |s: &Scheduler| s.plan_groups().unwrap().iter().map(|g| g.len()).collect::<Vec<_>>();

    scheduler.compile_with_world(&world).unwrap();
    assert_eq!(groups(&scheduler), [1, 1], "ordered: the sender's group, then the reader's");

    scheduler.enable_event_ordering(false);
    scheduler.compile_with_world(&world).unwrap();
    assert_eq!(groups(&scheduler), [2], "unordered: one group");

    scheduler.enable_event_ordering(true);
    scheduler.compile_with_world(&world).unwrap();
    assert_eq!(groups(&scheduler), [1, 1], "ordered again");
}

/// `every_n_frames(0)` ran on the first check and never again, without a word.
#[test]
#[should_panic(expected = "every_n_frames(0): n must be at least 1")]
fn every_zeroth_frame_is_refused() {
    let _ = every_n_frames(0);
}

