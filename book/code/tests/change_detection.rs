//! The code of the chapter "Change detection" (`book/src/change-detection.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.

use apex_core::prelude::*;
use apex_scheduler::conditions::resource_changed;
use apex_scheduler::prelude::*;

#[derive(Component, Debug, PartialEq)]
struct Health(u32);

#[derive(Component, Debug, PartialEq)]
struct Shield(u32);

#[derive(Component)]
struct Poisoned;

fn changed<F: ReadOnlyWorldQuery>(world: &World, since: Tick) -> Vec<Entity> {
    let mut entities: Vec<Entity> = Query::<Entity, F>::new_with_tick(world, since).iter().collect();
    entities.sort_by_key(|entity| entity.index());
    entities
}

#[test]
fn changes_since_a_tick() {
    // ANCHOR: since
    let mut world = World::new();
    let a = world.spawn(Health(10));
    let _b = world.spawn(Health(10));

    let since = world.increment_change_tick(); // mark the moment
    world.get_mut::<Health>(a).unwrap().0 = 5; // a change after it

    let changed: Vec<Entity> = Query::<Entity, Changed<Health>>::new_with_tick(&world, since)
        .iter()
        .collect();
    assert_eq!(changed, vec![a]);
    // ANCHOR_END: since
}

#[test]
fn the_mark_must_advance_the_clock() {
    // ANCHOR: same_tick
    let mut world = World::new();
    let a = world.spawn(Health(10));

    let since = world.current_tick(); // reads the clock, does not advance it
    world.get_mut::<Health>(a).unwrap().0 = 5; // written at that same tick

    assert!(changed::<Changed<Health>>(&world, since).is_empty()); // invisible
    // ANCHOR_END: same_tick
}

#[test]
fn only_a_write_is_a_change() {
    let mut world = World::new();
    let a = world.spawn(Health(10));
    let b = world.spawn(Health(10));
    let c = world.spawn(Health(10));
    let d = world.spawn(Health(10));
    let since = world.increment_change_tick();

    // ANCHOR: read_through_mut
    let health = world.get_mut::<Health>(a).unwrap();
    assert_eq!(health.0, 10); // reading through `Mut` is not a change
    // ANCHOR_END: read_through_mut

    // ANCHOR: same_value
    world.get_mut::<Health>(d).unwrap().0 = 10; // the same value, still a write: a change
    // ANCHOR_END: same_value

    // ANCHOR: set_if_neq
    let mut health = world.get_mut::<Health>(b).unwrap();
    assert!(!health.set_if_neq(Health(10))); // equal: nothing written, nothing marked
    // ANCHOR_END: set_if_neq

    // ANCHOR: set_changed
    world.get_mut::<Health>(c).unwrap().set_changed(); // marked without a write
    // ANCHOR_END: set_changed

    // ANCHOR: bypass
    world.get_mut::<Health>(a).unwrap().bypass_change_detection().0 = 11; // written, not marked
    // ANCHOR_END: bypass

    assert_eq!(changed::<Changed<Health>>(&world, since), vec![c, d]);
    assert_eq!(world.get::<Health>(a), Some(&Health(11)));
}

#[test]
fn added_is_not_changed() {
    let mut world = World::new();
    let a = world.spawn(Health(10));
    let b = world.spawn(Health(10));

    // ANCHOR: added
    let since = world.increment_change_tick();

    let c = world.spawn(Health(1)); // new: added, and changed
    world.insert(a, Health(7)); // replaced: changed, not added
    world.insert(b, Poisoned); // b moved to another archetype: its Health is neither

    assert_eq!(changed::<Added<Health>>(&world, since), vec![c]);
    assert_eq!(changed::<Changed<Health>>(&world, since), vec![a, c]);
    // ANCHOR_END: added
}

#[test]
fn any_of_several_changes() {
    let mut world = World::new();
    let a = world.spawn((Health(10), Shield(5)));
    let b = world.spawn((Health(10), Shield(5)));
    let _c = world.spawn((Health(10), Shield(5)));
    let since = world.increment_change_tick();
    world.get_mut::<Health>(a).unwrap().0 = 9;
    world.get_mut::<Shield>(b).unwrap().0 = 4;

    // ANCHOR: or
    let either = changed::<Or<(Changed<Health>, Changed<Shield>)>>(&world, since);
    assert_eq!(either, vec![a, b]);
    // ANCHOR_END: or
}

#[test]
fn a_write_slice_marks_its_whole_range() {
    let mut world = World::new();
    world.spawn_many(100, |_| Health(10));
    let since = world.increment_change_tick();

    // ANCHOR: chunks
    world
        .query_mut::<&mut Health>()
        .for_each_chunk_mut(|_entities, healths| {
            healths[0].0 = 9; // one row written...
        });
    assert_eq!(changed::<Changed<Health>>(&world, since).len(), 100); // ...all marked
    // ANCHOR_END: chunks
}

// ANCHOR: system
struct Healed(Vec<u32>);

system! {
    fn watch_health(q: (&Health, Changed<Health>), healed: ResMut<Healed>) {
        q.for_each(|_, (health, ())| healed.0.push(health.0));
    }
}
// ANCHOR_END: system

#[test]
fn a_system_sees_what_changed_since_it_last_ran() {
    // ANCHOR: system_run
    let mut world = World::new();
    let a = world.spawn(Health(10));
    world.spawn(Health(20));
    world.insert_resource(Healed(Vec::new()));

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, watch_health);
    scheduler.compile_with_world(&world).unwrap();

    scheduler.run(&mut world); // first run: everything is new
    assert_eq!(world.resource::<Healed>().0.len(), 2);

    world.resource_mut::<Healed>().0.clear();
    world.get_mut::<Health>(a).unwrap().0 = 15;
    scheduler.run(&mut world); // only what changed since the first run
    assert_eq!(world.resource::<Healed>().0, vec![15]);

    world.resource_mut::<Healed>().0.clear();
    scheduler.run(&mut world); // nothing changed
    assert!(world.resource::<Healed>().0.is_empty());
    // ANCHOR_END: system_run
}

#[derive(Default)]
struct Seen(Vec<usize>);

struct Awake(bool);

#[test]
fn an_exclusive_system_and_a_condition_see_their_own_changes() {
    let mut world = World::new();
    let a = world.spawn(Health(10));
    world.spawn(Health(20));
    world.insert_resource(Seen::default());
    world.insert_resource(Awake(true));
    let mut scheduler = Scheduler::new();
    // ANCHOR: exclusive
    scheduler.add_systems(
        StageLabel::Update,
        seq("count_changed", |world: &mut World| {
            let n = world.query::<(&Health, Changed<Health>)>().iter().count();
            world.resource_mut::<Seen>().0.push(n);
        })
        .run_if(|world: &World| world.resource::<Awake>().0),
    );
    // ANCHOR_END: exclusive

    // ANCHOR: exclusive_run
    scheduler.run(&mut world); // first run: everything is new
    scheduler.run(&mut world); // nothing changed since
    world.resource_mut::<Awake>().0 = false;
    world.get_mut::<Health>(a).unwrap().0 = 15;
    scheduler.run(&mut world); // asleep
    world.resource_mut::<Awake>().0 = true;
    scheduler.run(&mut world); // sees the change made while it slept
    assert_eq!(world.resource::<Seen>().0, vec![2, 0, 1]);
    // ANCHOR_END: exclusive_run
}

#[test]
fn a_condition_sees_what_changed_since_it_last_looked() {
    let mut world = World::new();
    let a = world.spawn(Health(10));
    world.insert_resource(Seen::default());
    let mut scheduler = Scheduler::new();
    // ANCHOR: condition
    let anything_changed =
        |world: &World| world.query::<(&Health, Changed<Health>)>().iter().next().is_some();
    scheduler.add_systems(
        StageLabel::Update,
        seq("react", |world: &mut World| world.resource_mut::<Seen>().0.push(1))
            .run_if(anything_changed),
    );
    // ANCHOR_END: condition
    scheduler.run(&mut world); // the spawn is a change
    scheduler.run(&mut world); // nothing
    world.get_mut::<Health>(a).unwrap().0 = 15;
    scheduler.run(&mut world); // the write
    assert_eq!(world.resource::<Seen>().0.len(), 2);
}

#[derive(PartialEq)]
struct Difficulty(u32);

#[derive(Default)]
struct Rebuilt(u32);

fn rebuild_spawn_table(mut rebuilt: ResMut<Rebuilt>) {
    rebuilt.0 += 1;
}

#[test]
fn a_resource_condition_sees_each_write_once() {
    let mut world = World::new();
    world.insert_resource(Difficulty(1));
    world.insert_resource(Rebuilt::default());
    world.insert_resource(Seen::default());
    let mut scheduler = Scheduler::new();
    // ANCHOR: resource_condition
    scheduler.add_systems(
        StageLabel::Update,
        rebuild_spawn_table.run_if_cond(resource_changed::<Difficulty>()),
    );
    // ANCHOR_END: resource_condition
    // ANCHOR: resource_exclusive
    scheduler.add_systems(
        StageLabel::Update,
        seq("log_difficulty", |world: &mut World| {
            if world.is_resource_changed::<Difficulty>() {
                let level = world.resource::<Difficulty>().0 as usize;
                world.resource_mut::<Seen>().0.push(level);
            }
        }),
    );
    // ANCHOR_END: resource_exclusive
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world); // the first check sees the resource as new
    scheduler.run(&mut world); // nothing written
    world.resource_mut::<Difficulty>().0 = 2;
    scheduler.run(&mut world);
    world.resource_mut::<Difficulty>().set_if_neq(Difficulty(2)); // equal: not written
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Rebuilt>().0, 2);
    assert_eq!(world.resource::<Seen>().0, vec![1, 2]);
}

#[test]
fn outside_the_scheduler_the_world_query_starts_at_the_last_frame() {
    let mut world = World::new();
    let a = world.spawn(Health(10));
    world.spawn(Health(20));
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, seq("frame", |_: &mut World| {}));
    // ANCHOR: outside
    scheduler.run(&mut world); // a frame ends
    world.get_mut::<Health>(a).unwrap().0 = 15;
    let changed = world.query::<(Entity, Changed<Health>)>().iter().count();
    assert_eq!(changed, 1); // written since the frame ended
    // ANCHOR_END: outside
}
