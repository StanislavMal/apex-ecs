//! Controlling when events are handled. A worker reads at most three jobs a frame with
//! `read_partial` and leaves the rest queued for later frames; a `DelayedQueue` holds reminders
//! back until the frame they are due.
//!
//! Run: cargo run -p apex-examples --example event_queues

use apex_core::events::{DelayedQueue, EventCursor};
use apex_core::prelude::*;
use apex_scheduler::{Scheduler, StageLabel};

const JOBS_PER_FRAME: usize = 3;

#[derive(Debug, Clone, Copy)]
struct Job(u32);

#[derive(Debug, Clone, Copy)]
struct Reminder(&'static str);

/// The worker's own place in the `Job` queue. It moves only when the worker reads.
struct JobCursor(EventCursor);

/// The frame being run, set by `main`.
struct Frame(u32);

#[derive(Default)]
struct Log {
    jobs_done: Vec<u32>,
    reminders: Vec<(u32, &'static str)>,
}

/// An `EventReader` parameter counts every event as read once its system has run, so it cannot
/// leave events for later. A cursor of its own, read with `read_partial`, moves past exactly the
/// events it hands out; the rest stay in the queue for the next frame.
fn work(world: &mut World) {
    let cursor = world.resource::<JobCursor>().0;
    let batch: Vec<u32> = world
        .events_mut::<Job>()
        .read_partial(&cursor, JOBS_PER_FRAME)
        .iter()
        .map(|job| job.0)
        .collect();
    if !batch.is_empty() {
        println!("  worker does jobs {batch:?}");
    }
    world.resource_mut::<Log>().jobs_done.extend(batch);
}

fn remind(mut reminders: EventReader<Reminder>, frame: Res<Frame>, mut log: ResMut<Log>) {
    for reminder in reminders.read() {
        println!("  reminder: {}", reminder.0);
        log.reminders.push((frame.0, reminder.0));
    }
}

fn main() {
    let mut world = World::new();
    world.insert_resource(Frame(0));
    world.insert_resource(Log::default());

    // `send_event` registers `Job` on first use. `Reminder` is read by a system before anything
    // sends it, so it is registered by hand.
    for id in 1..=7 {
        world.send_event(Job(id));
    }
    world.add_event::<Reminder>();
    let cursor = world.events_mut::<Job>().add_reader();
    world.insert_resource(JobCursor(cursor));

    // The queue does not know about frames: a delay is counted in whatever clock is passed to
    // `send_delayed` and `flush_delayed`, here the frame number. Equal due frames keep their order.
    let mut reminders = DelayedQueue::new();
    reminders.send_delayed(Reminder("drink water"), 2, 0);
    reminders.send_delayed(Reminder("save the game"), 4, 0);
    reminders.send_delayed(Reminder("stretch"), 2, 0);

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (work, remind));
    scheduler.compile_with_world(&world).unwrap();

    for frame in 1..=4 {
        println!("frame {frame}");
        world.resource_mut::<Frame>().0 = frame;
        // Due reminders enter the event queue between frames; this frame's readers see them.
        reminders.flush_delayed(frame, world.events_mut::<Reminder>());
        scheduler.run(&mut world);
    }

    let log = world.resource::<Log>();
    // All seven jobs, in order, three a frame: none was skipped or done twice.
    assert_eq!(log.jobs_done, vec![1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(
        log.reminders,
        vec![(2, "drink water"), (2, "stretch"), (4, "save the game")],
    );
    assert!(reminders.is_empty());
}
