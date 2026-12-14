//! Reacting to changes: `Added<T>` and `Changed<T>` query filters, `Removed<T>` events,
//! `Res::is_changed` for a resource, and `set_if_neq`, which writes only when the value differs.
//! Between frames the program pokes the world; each frame prints what the systems detected.
//!
//! Run: cargo run -p apex-examples --example change_detection

use apex_core::prelude::*;
use apex_scheduler::prelude::*;

#[derive(Component)]
struct Name(&'static str);

#[derive(Component, PartialEq)]
struct Health(u32);

#[derive(PartialEq)]
struct Weather(&'static str);

/// What the systems detected this frame; `main` prints and clears it.
#[derive(Default)]
struct Detected(Vec<String>);

/// `Added<T>` matches entities that got `T` since this system last ran.
fn report_added(added: Query<&Name, Added<Health>>, mut detected: ResMut<Detected>) {
    for name in added.iter() {
        detected.0.push(format!("{} got Health", name.0));
    }
}

/// `Changed<T>` matches entities whose `T` was written since this system last ran. A new
/// component counts as written, so a spawn shows up here too.
fn report_changed(
    changed: Query<(&Name, &Health), Changed<Health>>,
    mut detected: ResMut<Detected>,
) {
    for (name, health) in changed.iter() {
        detected.0.push(format!("{}'s Health changed to {}", name.0, health.0));
    }
}

/// A removed component leaves nothing to query, so removals arrive as `Removed<T>` events.
fn report_removed(
    mut removed: EventReader<Removed<Health>>,
    names: Query<&Name>,
    mut detected: ResMut<Detected>,
) {
    for event in removed.read() {
        let name = names.get(event.entity).map_or("a despawned entity", |name| name.0);
        detected.0.push(format!("{name} lost Health"));
    }
}

/// A resource changes when it is written. `is_changed` tells whether that happened since this
/// system last ran; the first run sees the resource as new.
fn report_weather(weather: Res<Weather>, mut detected: ResMut<Detected>) {
    if weather.is_changed() {
        detected.0.push(format!("the weather is now {}", weather.0));
    }
}

fn run_frame(scheduler: &mut Scheduler, world: &mut World, expected: &[&str]) {
    scheduler.run(world);
    let detected = std::mem::take(&mut world.resource_mut::<Detected>().0);
    for line in &detected {
        println!("  detected: {line}");
    }
    if detected.is_empty() {
        println!("  detected: nothing");
    }
    assert_eq!(detected, expected);
}

fn main() {
    let mut world = World::new();
    world.insert_resource(Detected::default());
    world.insert_resource(Weather("sunny"));
    world.track_removals::<Health>(); // removals are recorded only for the types that ask

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(
        StageLabel::Update,
        (
            report_added,
            report_changed,
            report_removed,
            report_weather,
        )
            .chain(),
    );
    scheduler.compile_with_world(&world).unwrap();

    println!("frame 1: spawn Alice and Bob");
    let alice = world.spawn((Name("Alice"), Health(10)));
    let bob = world.spawn((Name("Bob"), Health(10)));
    run_frame(
        &mut scheduler,
        &mut world,
        &[
            "Alice got Health",
            "Bob got Health",
            "Alice's Health changed to 10",
            "Bob's Health changed to 10",
            "the weather is now sunny",
        ],
    );

    println!("frame 2: touch nothing");
    run_frame(&mut scheduler, &mut world, &[]);

    println!("frame 3: Bob takes 3 damage, and it starts to rain");
    world.get_mut::<Health>(bob).unwrap().0 -= 3;
    world.resource_mut::<Weather>().0 = "rain";
    run_frame(
        &mut scheduler,
        &mut world,
        &["Bob's Health changed to 7", "the weather is now rain"],
    );

    println!("frame 4: write Bob's health again with the same value");
    world.get_mut::<Health>(bob).unwrap().0 = 7; // a write is a change, equal or not
    run_frame(&mut scheduler, &mut world, &["Bob's Health changed to 7"]);

    println!("frame 5: the same values again, through set_if_neq");
    world.get_mut::<Health>(bob).unwrap().set_if_neq(Health(7)); // equal: nothing written
    world.resource_mut::<Weather>().set_if_neq(Weather("rain"));
    run_frame(&mut scheduler, &mut world, &[]);

    println!("frame 6: remove Alice's Health");
    world.remove::<Health>(alice);
    run_frame(&mut scheduler, &mut world, &["Alice lost Health"]);

    println!("frame 7: give Alice Health again");
    world.insert(alice, Health(5));
    run_frame(
        &mut scheduler,
        &mut world,
        &["Alice got Health", "Alice's Health changed to 5"],
    );

    println!("frame 8: despawn Bob");
    world.despawn(bob); // a despawn removes every component; Bob's Name is gone too
    run_frame(&mut scheduler, &mut world, &["a despawned entity lost Health"]);
}
