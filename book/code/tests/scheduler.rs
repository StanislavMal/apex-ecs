//! The code of the chapter "The scheduler" (`book/src/scheduler.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.

// ANCHOR: imports
use apex_core::prelude::*;
use apex_scheduler::prelude::*;
// ANCHOR_END: imports

/// Every system below writes its name here, so a test can read the order they ran in.
#[derive(Default)]
struct Trace(Vec<&'static str>);

fn first(mut trace: ResMut<Trace>) {
    trace.0.push("first");
}
fn update(mut trace: ResMut<Trace>) {
    trace.0.push("update");
}
fn last(mut trace: ResMut<Trace>) {
    trace.0.push("last");
}
fn startup(mut trace: ResMut<Trace>) {
    trace.0.push("startup");
}

fn trace_world() -> World {
    let mut world = World::new();
    world.insert_resource(Trace::default());
    world
}

fn trace(world: &World) -> Vec<&'static str> {
    world.resource::<Trace>().0.clone()
}

#[test]
fn stages_run_in_their_order() {
    // ANCHOR: stages
    let mut world = trace_world();
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Last, last);
    scheduler.add_systems(StageLabel::Update, update);
    scheduler.add_systems(StageLabel::First, first);
    scheduler.add_systems(StageLabel::Startup, startup);
    scheduler.compile_with_world(&world).unwrap();

    scheduler.run(&mut world);
    scheduler.run(&mut world);
    assert_eq!(
        trace(&world),
        ["startup", "first", "update", "last", "first", "update", "last"]
    );
    // ANCHOR_END: stages
}

#[derive(Component, Debug, Clone, Copy, PartialEq)]
struct Position(f32);

#[derive(Component, Debug, Clone, Copy, PartialEq)]
struct Velocity(f32);

// ANCHOR: writer_reader
fn accelerate(mut q: Query<&mut Velocity>) {
    q.for_each_mut(|_, mut velocity| velocity.0 += 1.0);
}

fn integrate(mut q: Query<(&Velocity, &mut Position)>) {
    q.for_each_mut(|_, (velocity, mut position)| position.0 += velocity.0);
}
// ANCHOR_END: writer_reader

#[test]
fn a_writer_runs_before_its_readers() {
    // ANCHOR: writer_first
    let mut world = World::new();
    let ball = world.spawn((Position(0.0), Velocity(0.0)));

    let mut scheduler = Scheduler::new();
    // `integrate` reads the Velocity that `accelerate` writes: it runs after it, though added first.
    scheduler.add_systems(StageLabel::Update, (integrate, accelerate));
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);

    assert_eq!(world.get::<Position>(ball), Some(&Position(1.0)));
    // ANCHOR_END: writer_first
}

fn a(mut trace: ResMut<Trace>) {
    trace.0.push("a");
}
fn b(mut trace: ResMut<Trace>) {
    trace.0.push("b");
}
fn c(mut trace: ResMut<Trace>) {
    trace.0.push("c");
}

struct Score(u32);

fn read_score(score: Res<Score>, mut trace: ResMut<Trace>) {
    trace.0.push(if score.0 == 1 { "after" } else { "before" });
}

fn bump_score(mut score: ResMut<Score>) {
    score.0 += 1;
}

#[test]
fn a_resource_writer_runs_before_its_readers() {
    let mut world = trace_world();
    world.insert_resource(Score(0));
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (read_score, bump_score));
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    assert_eq!(trace(&world), ["after"]);
}

#[test]
fn an_explicit_order_outranks_the_data() {
    let mut world = World::new();
    let ball = world.spawn((Position(0.0), Velocity(0.0)));
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (integrate, accelerate).chain());
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    assert_eq!(world.get::<Position>(ball), Some(&Position(0.0)), "integrate read the old velocity");
}

fn custom_ai(mut trace: ResMut<Trace>) {
    trace.0.push("ai");
}

#[test]
fn a_stage_of_your_own() {
    let mut world = trace_world();
    // ANCHOR: custom_stage
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, update);
    scheduler.add_systems(StageLabel::First, first);
    scheduler.add_systems(StageLabel::tag("ai"), custom_ai);
    scheduler.insert_stage_before(StageLabel::Update, StageLabel::tag("ai"));
    // ANCHOR_END: custom_stage
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    assert_eq!(trace(&world), ["first", "ai", "update"]);
}

#[test]
fn a_stage_of_your_own_without_a_place_runs_last() {
    let mut world = trace_world();
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::tag("ai"), custom_ai);
    scheduler.add_systems(StageLabel::Last, last);
    scheduler.add_systems(StageLabel::Update, update);
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    assert_eq!(trace(&world), ["update", "last", "ai"]);
}

/// The groups of the compiled plan, as `debug_plan` lists them.
fn groups(scheduler: &Scheduler) -> Vec<Vec<String>> {
    let mut groups: Vec<Vec<String>> = Vec::new();
    for line in scheduler.debug_plan().lines() {
        if line.starts_with("Group ") {
            groups.push(Vec::new());
        } else if let Some(rest) = line.trim_start().strip_prefix("- ") {
            let name = rest.split(" [").next().unwrap().rsplit("::").next().unwrap();
            groups.last_mut().unwrap().push(name.to_string());
        }
    }
    groups
}

#[test]
fn independent_systems_keep_the_order_they_were_added() {
    let world = World::new();
    for (first, second) in [("heal", "flee"), ("flee", "heal")] {
        let mut scheduler = Scheduler::new();
        if first == "heal" {
            scheduler.add_systems(StageLabel::Update, (heal, flee));
        } else {
            scheduler.add_systems(StageLabel::Update, (flee, heal));
        }
        scheduler.independent(&["heal", "flee"]).unwrap();
        scheduler.compile_with_world(&world).unwrap();
        assert_eq!(groups(&scheduler), [vec![first.to_string()], vec![second.to_string()]]);
    }
}

#[test]
fn writers_of_the_same_data_run_in_the_order_they_were_added() {
    let mut world = trace_world();
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (c, a, b));
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    assert_eq!(trace(&world), ["c", "a", "b"]);
}

#[test]
fn explicit_order() {
    // ANCHOR: chain
    let mut world = trace_world();
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (c, b, a).chain().after(update));
    scheduler.add_systems(StageLabel::Update, update.after(first));
    scheduler.add_systems(StageLabel::Update, first);
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);

    assert_eq!(trace(&world), ["first", "update", "c", "b", "a"]);
    // ANCHOR_END: chain
}

#[derive(Component)]
struct Health(u32);

// ANCHOR: cycle
fn heal(mut q: Query<(&Position, &mut Health)>) {
    q.for_each_mut(|_, (_position, mut health)| health.0 += 1);
}

fn flee(mut q: Query<(&Health, &mut Position)>) {
    q.for_each_mut(|_, (health, mut position)| {
        if health.0 < 10 {
            position.0 -= 1.0;
        }
    });
}
// ANCHOR_END: cycle

#[test]
fn two_systems_that_feed_each_other_need_an_order() {
    let world = World::new();

    // ANCHOR: cycle_error
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (heal, flee));
    assert!(scheduler.compile_with_world(&world).is_err()); // which goes first?

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (heal, flee).chain()); // this way
    assert!(scheduler.compile_with_world(&world).is_ok());
    // ANCHOR_END: cycle_error

    // ANCHOR: independent
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (heal, flee));
    scheduler.independent(&["heal", "flee"]).unwrap(); // either way; the order added is kept
    assert!(scheduler.compile_with_world(&world).is_ok());
    // ANCHOR_END: independent
}

#[derive(Component)]
struct Ship;

#[derive(Default)]
struct Seen(Vec<usize>);

// ANCHOR: deferred
fn launch(commands: &mut Commands, ships: Query<&Ship>) {
    if ships.is_empty() {
        commands.spawn(Ship);
    }
}

fn count_ships(ships: Query<&Ship>, mut seen: ResMut<Seen>) {
    seen.0.push(ships.len());
}
// ANCHOR_END: deferred

#[test]
fn an_ordered_pair_sees_the_commands_between_them() {
    // ANCHOR: deferred_run
    let mut world = World::new();
    world.insert_resource(Seen::default());

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (launch, count_ships).chain());
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);

    assert_eq!(world.resource::<Seen>().0, vec![1]); // the ship launched this frame
    // ANCHOR_END: deferred_run
}

// ANCHOR: run_if
struct Paused(bool);

fn not_paused(world: &World) -> bool {
    !world.resource::<Paused>().0
}
// ANCHOR_END: run_if

#[test]
fn conditions() {
    let mut world = trace_world();
    // ANCHOR: run_if_use
    world.insert_resource(Paused(false));

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, update.run_if(not_paused));
    scheduler.compile_with_world(&world).unwrap();

    scheduler.run(&mut world);
    world.resource_mut::<Paused>().0 = true;
    scheduler.run(&mut world);
    assert_eq!(trace(&world), ["update"]); // the paused frame skipped it
    // ANCHOR_END: run_if_use
}

#[test]
fn ready_made_conditions() {
    let mut world = trace_world();
    world.insert_resource(Paused(false));
    // ANCHOR: run_if_cond
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(
        StageLabel::Update,
        (
            // every third frame, starting with the first
            first.run_if_cond(every_n_frames(3)),
            // while there is no `Score` resource
            update.run_if_cond(resource_exists::<Score>().not()),
            // when either condition holds
            last.run_if(not_paused).or_else(|world: &World| world.has_resource::<Score>()),
        )
            .chain(),
    );
    // ANCHOR_END: run_if_cond
    scheduler.compile_with_world(&world).unwrap();
    for _ in 0..4 {
        scheduler.run(&mut world);
    }
    assert_eq!(trace(&world), ["first", "update", "last", "update", "last", "update", "last", "first", "update", "last"]);

    world.insert_resource(Score(0));
    world.resource_mut::<Paused>().0 = true;
    world.resource_mut::<Trace>().0.clear();
    scheduler.run(&mut world);
    assert_eq!(trace(&world), ["last"], "no `update` once there is a Score; `last` by its `or_else`");
}

// ANCHOR: states
#[derive(Debug, Clone, Copy, PartialEq)]
enum Screen {
    Menu,
    Playing,
}

fn start_game(mut next: ResMut<NextState<Screen>>) {
    next.set(Screen::Playing);
}
// ANCHOR_END: states

#[test]
fn states() {
    let mut world = trace_world();

    // ANCHOR: states_use
    let mut scheduler = Scheduler::new();
    init_state(&mut world, &mut scheduler, Screen::Menu);
    scheduler.add_systems(
        StageLabel::Update,
        (
            start_game.run_if(in_state(Screen::Menu)),
            first.run_if(on_enter(Screen::Playing)),
            update.run_if(in_state(Screen::Playing)),
            a.run_if(on_exit(Screen::Menu)),
        ),
    );
    scheduler.compile_with_world(&world).unwrap();

    scheduler.run(&mut world); // Menu: asks for Playing
    assert_eq!(world.resource::<State<Screen>>().get(), Screen::Menu);
    scheduler.run(&mut world); // Playing from the start of this frame: entered, and playing
    scheduler.run(&mut world); // still playing
    assert_eq!(trace(&world), ["first", "update", "a", "update"]); // `a`: on_exit(Menu)
    // ANCHOR_END: states_use
}

#[derive(Default)]
struct Steps(u32);

fn step(mut steps: ResMut<Steps>) {
    steps.0 += 1;
}

#[test]
fn a_fixed_step() {
    let mut world = World::new();
    world.insert_resource(Steps::default());

    // ANCHOR: fixed
    world.insert_resource(FixedTime::from_hz(60.0));
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::FixedUpdate, step);
    scheduler.compile_with_world(&world).unwrap();

    world.resource_mut::<FixedTime>().accumulate(0.05); // a slow frame: 3 steps of 1/60 s
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Steps>().0, 3);

    world.resource_mut::<FixedTime>().accumulate(0.01); // a fast frame: not yet a step
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Steps>().0, 3);

    world.resource_mut::<FixedTime>().accumulate(0.01); // with the 0.01 carried over: one step
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Steps>().0, 4);
    // ANCHOR_END: fixed
}
