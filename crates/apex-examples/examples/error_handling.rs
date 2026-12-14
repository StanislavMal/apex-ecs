//! What the world does with an operation it refuses, such as a write to a despawned entity.
//! It does not corrupt itself and it does not stay quiet: it reports an anomaly to the world's
//! `ErrorHandler`, which counts it and, depending on its `ErrorMode`, logs, panics, calls your
//! function, or stays silent.
//!
//! Run: cargo run -p apex-examples --example error_handling

use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Mutex};

use apex_core::prelude::*;
use apex_core::ErrorMode;
use apex_scheduler::prelude::*;

#[derive(Component)]
struct Health(u32);

#[derive(Component)]
struct Bomb;

/// Removes everything that has run out of health.
fn reap(commands: &mut Commands, dying: Query<(Entity, &Health)>) {
    for (entity, health) in dying.iter() {
        if health.0 == 0 {
            commands.despawn(entity);
        }
    }
}

/// A bug: bombs are removed here as well, so a dead bomb is despawned twice.
fn explode(commands: &mut Commands, bombs: Query<(Entity, &Health), With<Bomb>>) {
    for (bomb, health) in bombs.iter() {
        if health.0 == 0 {
            commands.despawn(bomb);
        }
    }
}

/// An entity that has been despawned: every write to it is refused.
fn despawned(world: &mut World) -> Entity {
    let entity = world.spawn(Health(1));
    world.despawn(entity);
    entity
}

fn main() {
    // The default mode, `Warn`, logs through the `log` crate: install a logger to see it.
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    println!("Warn (the default): three frames despawn a dead bomb twice");
    let mut world = World::new();
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (reap, explode));
    scheduler.compile_with_world(&world).unwrap();
    for _ in 0..3 {
        world.spawn((Bomb, Health(0)));
        scheduler.run(&mut world);
    }
    // The log line above appears once per call site; the counter counts every refusal.
    let counts = world.error_handler().counts();
    println!("  counted: {} warnings, {} errors", counts.warn, counts.error);
    assert_eq!(counts.warn, 3);

    println!("Silent: nothing is logged, everything is counted");
    let mut world = World::new();
    world.set_error_mode(ErrorMode::Silent);
    let gone = despawned(&mut world);
    world.insert(gone, Health(5));
    world.remove::<Health>(gone);
    println!("  counted: {}", world.error_handler().counts().total());
    assert_eq!(world.error_handler().counts().total(), 2);
    // A test or a headless run can assert "nothing was refused" this way, frame by frame.
    world.error_handler().reset_counts();
    assert_eq!(world.error_handler().counts().total(), 0);

    println!("Custom: every anomaly goes to your function");
    let mut world = World::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    world.set_error_mode(ErrorMode::Custom(Arc::new(move |anomaly| {
        sink.lock().unwrap().push(anomaly.op);
    })));
    let gone = despawned(&mut world);
    world.insert(gone, Health(5));
    println!("  the handler saw: {:?}", seen.lock().unwrap());
    assert_eq!(*seen.lock().unwrap(), ["World::insert"]);

    // `ErrorHandler::from_env()` reads the mode from APEX_ERROR_MODE=warn|panic|silent.
    println!("Panic: the first anomaly panics - the strict mode for tests");
    let mut world = World::new();
    world.set_error_mode(ErrorMode::Panic);
    let gone = despawned(&mut world);
    panic::set_hook(Box::new(|_| {})); // the message is printed below instead
    let result = panic::catch_unwind(AssertUnwindSafe(|| world.insert(gone, Health(5))));
    let _ = panic::take_hook();
    let message = result.unwrap_err().downcast::<String>().unwrap();
    println!("  panicked: {message}");
    assert!(message.contains("entity already despawned"));
}
