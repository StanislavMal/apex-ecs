//! The event API as a user meets it: what a missing registration reports, how a
//! reader's peek iterates, and which queue types cross threads.

use apex_core::events::{Events, UnregisteredEvent};
use apex_core::prelude::*;
use apex_core::system_param::SystemParam;
use apex_core::AccessDescriptor;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Alarm(u32);

#[derive(Debug, Clone, Copy, PartialEq)]
struct Quiet;

/// The declared access of a system that sends `Alarm`s and reads `Quiet`s.
fn alarm_system_access() -> AccessDescriptor {
    <(EventWriter<'static, Alarm>, EventReader<'static, Quiet>) as SystemParam>::access()
}

/// A system's event access is checked against the world by name: the error names
/// the system, the event type, whether it sends or reads, and the call that fixes it.
#[test]
fn an_unregistered_event_type_is_reported_with_the_system_and_the_fix() {
    let mut world = World::new();
    let access = alarm_system_access();

    let err = world
        .check_event_access("ring_bell", &access)
        .expect_err("nothing is registered yet");
    assert_eq!(
        err,
        UnregisteredEvent {
            system: "ring_bell".to_string(),
            event: std::any::type_name::<Alarm>(),
            writes: true,
        }
    );
    let message = err.to_string();
    for part in [
        "system `ring_bell`",
        "sends events of type `event_api::Alarm`",
        "call `world.add_event::<event_api::Alarm>()`",
    ] {
        assert!(message.contains(part), "`{part}` missing from: {message}");
    }

    world.add_event::<Alarm>();
    let err = world
        .check_event_access("ring_bell", &access)
        .expect_err("the read type is still missing");
    assert!(!err.writes);
    assert_eq!(err.event, std::any::type_name::<Quiet>());
    assert!(err.to_string().contains("reads events of type `event_api::Quiet`"), "{err}");

    world.add_event::<Quiet>();
    world.check_event_access("ring_bell", &access).unwrap();
    world.assert_event_access("ring_bell", &access);
}

#[test]
#[should_panic(expected = "system `ring_bell` sends events of type `event_api::Alarm`")]
fn assert_event_access_panics_with_the_names() {
    World::new().assert_event_access("ring_bell", &alarm_system_access());
}

/// Every path that finds no queue names the type and the `add_event` call - not an
/// internal function.
#[test]
#[should_panic(expected = "event type `event_api::Alarm` is not registered on this world: call `world.add_event::<event_api::Alarm>()`")]
fn a_writer_of_an_unregistered_type_names_the_type() {
    let _ = World::new().event_writer::<Alarm>();
}

#[test]
#[should_panic(expected = "call `world.add_event::<event_api::Alarm>()`")]
fn a_reader_of_an_unregistered_type_names_the_type() {
    let _ = World::new().event_reader::<Alarm>();
}

#[test]
#[should_panic(expected = "call `world.add_event::<event_api::Alarm>()`")]
fn the_queue_of_an_unregistered_type_names_the_type() {
    let _ = World::new().events::<Alarm>();
}

/// `send_event` is the one call that registers a type on its own.
#[test]
fn send_event_registers_the_type() {
    let mut world = World::new();
    world.send_event(Alarm(1));
    world.check_event_access("ring_bell", &AccessDescriptor::new().read_event::<Alarm>()).unwrap();
}

/// A reader's peek is an ordinary iterator: `.map`, `.sum` and `for e in &reader`
/// work as on a slice's `iter()`, and `as_slice` gives the slice itself.
#[test]
fn a_reader_peek_is_an_iterator() {
    let mut world = World::new();
    world.add_event::<Alarm>();
    world.send_event(Alarm(2));
    world.send_event(Alarm(5));
    world.advance_frame();

    let mut reader = world.event_reader::<Alarm>();
    let total: u32 = reader.iter().map(|alarm| alarm.0).sum();
    assert_eq!(total, 7);
    let loud: Vec<&Alarm> = reader.iter().filter(|alarm| alarm.0 > 3).collect();
    assert_eq!(loud, [&Alarm(5)]);
    let mut seen = 0;
    for alarm in &reader {
        seen += alarm.0;
    }
    assert_eq!(seen, 7);
    assert_eq!(reader.as_slice(), &[Alarm(2), Alarm(5)]);
    assert_eq!(reader.len(), 2, "a peek does not advance the cursor");

    let read: Vec<u32> = reader.read().iter().map(|alarm| alarm.0).collect();
    assert_eq!(read, [2, 5]);
    assert!(reader.is_empty());
    assert_eq!(reader.iter().count(), 0);
}

/// `Events<T>` is `Send + Sync` for `T: Send + Sync`: a shared `&Events<T>` may be
/// used from several threads (`send_sync` and the `&self` readers).
#[test]
fn an_event_queue_is_sync() {
    fn send_and_sync<T: Send + Sync>() {}
    send_and_sync::<Events<Alarm>>();
}
