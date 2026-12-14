//! One system's parameters are checked against each other (PARAM-SELF-CONFLICT).
//!
//! The scheduler keeps two systems that conflict apart; inside one system nothing did. Every
//! parameter is built for the same run, so two parameters that borrow one value, one of them
//! mutably, held two live borrows of it - two `ResMut<Score>`, `Query<&mut Pos>` beside
//! `Query<&Pos>`, a reader and a writer of one event queue all ran. Bevy refuses such a system when
//! it is initialised (`error[B0001]`) and lets queries through whose filters keep their entities
//! apart; so do we, when the system is registered, naming both parameters.

use apex_core::prelude::*;
use apex_scheduler::prelude::*;

#[derive(Component)]
struct Pos(f32);
#[derive(Component)]
struct Vel;
#[derive(Component)]
struct Crew;
#[derive(Component)]
struct Ship;

struct Score(u32);
#[derive(Clone)]
struct Ping;

/// The refusal a registration panics with.
fn refusal(add: impl FnOnce(&mut Scheduler)) -> String {
    let mut sched = Scheduler::new();
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| add(&mut sched)))
        .expect_err("the system must be refused when it is registered");
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
        .expect("a text panic")
}

fn accepted(add: impl FnOnce(&mut Scheduler)) {
    let mut sched = Scheduler::new();
    add(&mut sched);
}

// ── refused ──────────────────────────────────────────────────────────

fn two_res_mut(_a: ResMut<Score>, _b: ResMut<Score>) {}
fn res_and_res_mut(_a: Res<Score>, _b: ResMut<Score>) {}
fn write_and_read_query(_a: Query<&mut Pos>, _b: Query<&Pos>) {}
fn write_query_and_single(_a: Query<&mut Pos>, _b: Single<&Pos>) {}
fn reader_and_writer(_a: EventReader<Ping>, _b: EventWriter<Ping>) {}
fn two_writers(_a: EventWriter<Ping>, _b: EventWriter<Ping>) {}
fn two_readers(_a: EventReader<Ping>, _b: EventReader<Ping>) {}
fn two_command_buffers(_a: &mut Commands, _b: &mut Commands) {}
/// `With<Crew>` and `With<Ship>` can both hold: an entity with both is visited twice.
fn two_markers(_a: Query<&mut Pos, With<Crew>>, _b: Query<&mut Pos, With<Ship>>) {}
/// `Changed<Pos>` reads the ticks a `Mut<Pos>` of the other parameter writes.
fn changed_beside_a_writer(_a: Query<&Vel, Changed<Pos>>, _b: Query<&mut Pos>) {}
/// Crew or ship: one branch has no `Crew`.
type CrewOrShip = Or<(With<Crew>, With<Ship>)>;
/// One branch of the `Or` has no `Crew`: its entities are not kept from the `Without<Crew>` ones.
fn or_with_a_branch_outside(
    _a: Query<&mut Pos, CrewOrShip>,
    _b: Query<&mut Pos, Without<Crew>>,
) {
}
/// `MaybeWrite` writes where the component is present and bounds no entity.
fn maybe_write_beside_a_reader(_a: Query<(Entity, MaybeWrite<Vel>)>, _b: Query<&Vel>) {}
/// A parameter inside a tuple parameter is a parameter too.
fn inside_a_tuple(_a: (Res<Score>, Query<&Pos>), _b: (Query<&Vel>, ResMut<Score>)) {}

#[test]
fn parameters_that_borrow_one_value_are_refused_naming_both() {
    let msg = refusal(|s| {
        s.add_systems(StageLabel::Update, two_res_mut);
    });
    assert!(msg.contains("two_res_mut"), "names the system: {msg}");
    assert!(msg.contains("`ResMut<Score>` and `ResMut<Score>`"), "names both parameters: {msg}");
    assert!(msg.contains("the resource `Score`"), "names what both borrow: {msg}");

    let msg = refusal(|s| {
        s.add_systems(StageLabel::Update, res_and_res_mut);
    });
    assert!(msg.contains("`Res<Score>` and `ResMut<Score>`"), "{msg}");

    let msg = refusal(|s| {
        s.add_systems(StageLabel::Update, write_and_read_query);
    });
    assert!(msg.contains("the component `Pos`"), "{msg}");
    assert!(msg.contains("Without<M>"), "the refusal says how to keep the queries apart: {msg}");

    let msg = refusal(|s| {
        s.add_systems(StageLabel::Update, write_query_and_single);
    });
    assert!(msg.contains("Single<"), "{msg}");

    let msg = refusal(|s| {
        s.add_systems(StageLabel::Update, reader_and_writer);
    });
    assert!(msg.contains("the event queue `Ping`"), "{msg}");
    refusal(|s| {
        s.add_systems(StageLabel::Update, two_writers);
    });
    refusal(|s| {
        s.add_systems(StageLabel::Update, two_readers);
    });

    let msg = refusal(|s| {
        s.add_systems(StageLabel::Update, two_command_buffers);
    });
    assert!(msg.contains("command buffer"), "{msg}");
}

#[test]
fn filters_that_can_both_hold_do_not_keep_queries_apart() {
    refusal(|s| {
        s.add_systems(StageLabel::Update, two_markers);
    });
    refusal(|s| {
        s.add_systems(StageLabel::Update, changed_beside_a_writer);
    });
    refusal(|s| {
        s.add_systems(StageLabel::Update, or_with_a_branch_outside);
    });
    refusal(|s| {
        s.add_systems(StageLabel::Update, maybe_write_beside_a_reader);
    });
    refusal(|s| {
        s.add_systems(StageLabel::Update, inside_a_tuple);
    });
}

// ── accepted ─────────────────────────────────────────────────────────

fn with_and_without(_a: Query<&mut Pos, With<Crew>>, _b: Query<&mut Pos, Without<Crew>>) {}
/// A `&Crew` term bounds the entities as `With<Crew>` does.
fn term_and_without(_a: Query<(&mut Pos, &Crew)>, _b: Query<&Pos, Without<Crew>>) {}
fn two_readers_of_a_component(_a: Query<&Pos>, _b: Query<&Pos, With<Crew>>) {}
fn two_readers_of_a_resource(_a: Res<Score>, _b: Res<Score>) {}
/// Crew on a ship or crew that moves: every branch requires `Crew`.
type CrewEitherWay = Or<((With<Crew>, With<Ship>), (With<Crew>, With<Vel>))>;
/// Every branch of the `Or` requires `Crew`.
fn or_inside_with(
    _a: Query<&mut Pos, CrewEitherWay>,
    _b: Query<&mut Pos, Without<Crew>>,
) {
}
fn changed_kept_apart(_a: Query<&Vel, (Changed<Pos>, With<Crew>)>, _b: Query<&mut Pos, Without<Crew>>) {}
fn different_values(_a: ResMut<Score>, _b: Query<&mut Pos>, _c: EventWriter<Ping>, _d: &mut Commands) {}

#[test]
fn parameters_kept_apart_are_accepted() {
    accepted(|s| {
        s.add_systems(StageLabel::Update, with_and_without);
    });
    accepted(|s| {
        s.add_systems(StageLabel::Update, term_and_without);
    });
    accepted(|s| {
        s.add_systems(StageLabel::Update, two_readers_of_a_component);
    });
    accepted(|s| {
        s.add_systems(StageLabel::Update, two_readers_of_a_resource);
    });
    accepted(|s| {
        s.add_systems(StageLabel::Update, or_inside_with);
    });
    accepted(|s| {
        s.add_systems(StageLabel::Update, changed_kept_apart);
    });
    accepted(|s| {
        s.add_systems(StageLabel::Update, different_values);
    });
}

// ── system! ──────────────────────────────────────────────────────────

system! {
    fn macro_res_twice(a: ResMut<Score>, b: Res<Score>) {
        let _ = (&a.0, &b.0);
    }
}

system! {
    fn macro_answers_its_own_events(pings: &[Ping], out: &mut Vec<Ping>) {
        let _ = (&pings, &out);
    }
}

system! {
    fn macro_distinct(q: (&mut Pos,), a: ResMut<Score>, pings: &[Ping]) {
        let _ = (&q, a.0, &pings);
    }
}

#[test]
fn a_macro_system_is_checked_too() {
    let msg = refusal(|s| {
        s.add_systems(StageLabel::Update, macro_res_twice);
    });
    assert!(msg.contains("macro_res_twice") && msg.contains("the resource `Score`"), "{msg}");
    let msg = refusal(|s| {
        s.add_systems(StageLabel::Update, macro_answers_its_own_events);
    });
    assert!(msg.contains("the event queue `Ping`"), "{msg}");
    accepted(|s| {
        s.add_systems(StageLabel::Update, macro_distinct);
    });
}

// ── an accepted system runs ──────────────────────────────────────────

fn split_by_crew(mut crew: Query<&mut Pos, With<Crew>>, mut rest: Query<&mut Pos, Without<Crew>>) {
    crew.for_each_mut(|_, mut pos| pos.0 += 1.0);
    rest.for_each_mut(|_, mut pos| pos.0 += 10.0);
}

#[test]
fn queries_kept_apart_write_their_own_entities() {
    let mut world = World::new();
    let sailor = world.spawn((Pos(0.0), Crew));
    let hull = world.spawn((Pos(0.0), Ship));
    let mut sched = Scheduler::new();
    sched.add_systems(StageLabel::Update, split_by_crew);
    sched.run(&mut world);
    assert_eq!(world.get::<Pos>(sailor).map(|p| p.0), Some(1.0));
    assert_eq!(world.get::<Pos>(hull).map(|p| p.0), Some(10.0));
}
