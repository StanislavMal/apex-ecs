//! Events reach their declared readers whoever sent them and whenever the reader first runs.
//!
//! Two defects closed together (2026-12-14, found writing the book):
//! - an event sent from outside the declared writers - `world.send_event` between frames, a
//!   bridge, `Removed<T>` sent while commands were applied, a script's `emit_event` command -
//!   stayed in `pending` forever: a stage flushed only the types its systems declared writing;
//! - a declared reader got its cursor on its first run, so a queue flushed before that run
//!   treated its events as read by everyone and dropped them (a reader gated off from the first
//!   frame, a reader whose stage comes after a stage that flushes every queue).

use apex_core::prelude::*;
use apex_core::system_param::{AutoSystem, Listen};
use apex_core::world::SystemContext;
use apex_core::AccessDescriptor;
use apex_scheduler::{seq, sys, FnSystemExt, Scheduler, StageLabel};

#[derive(Debug, Clone, Copy, PartialEq)]
struct Ping(u32);

#[derive(Default)]
struct Seen(Vec<u32>);

#[derive(Component)]
struct Burning;

struct Awake(bool);

fn record(mut pings: EventReader<Ping>, mut seen: ResMut<Seen>) {
    for p in pings.read() {
        seen.0.push(p.0);
    }
}

system! {
    fn record_macro(pings: &[Ping], seen: ResMut<Seen>) {
        for p in pings.iter() {
            seen.0.push(p.0);
        }
    }
}

fn send_two(mut pings: EventWriter<Ping>) {
    pings.send(Ping(1));
    pings.send(Ping(2));
}

fn world_with_seen() -> World {
    let mut world = World::new();
    world.add_event::<Ping>();
    world.insert_resource(Seen::default());
    world
}

fn seen(world: &World) -> Vec<u32> {
    world.resource::<Seen>().0.clone()
}

/// An event sent between frames is read in the next frame, by a fn reader and a `system!`
/// reader, on both executors - no `flush_all_events` in the loop.
#[test]
fn an_event_sent_between_frames_reaches_this_frames_readers() {
    for sequential in [false, true] {
        for macro_reader in [false, true] {
            let mut world = world_with_seen();
            let mut sched = Scheduler::new();
            if macro_reader {
                sched.add_systems(StageLabel::Update, record_macro);
            } else {
                sched.add_systems(StageLabel::Update, record);
            }
            let run = |sched: &mut Scheduler, world: &mut World| {
                if sequential {
                    sched.run_sequential(world)
                } else {
                    sched.run(world)
                }
            };
            run(&mut sched, &mut world); // the reader has run once already
            world.send_event(Ping(7));
            world.send_event(Ping(8));
            run(&mut sched, &mut world);
            assert_eq!(seen(&world), vec![7, 8], "sequential {sequential}, macro {macro_reader}");
            run(&mut sched, &mut world);
            assert_eq!(seen(&world), vec![7, 8], "each event read once");
        }
    }
}

/// The same before the reader's very first run.
#[test]
fn an_event_sent_before_the_first_frame_is_read_in_it() {
    let mut world = world_with_seen();
    let mut sched = Scheduler::new();
    sched.add_systems(StageLabel::Update, record);
    world.send_event(Ping(3));
    sched.run(&mut world);
    assert_eq!(seen(&world), vec![3]);
}

fn put_out(commands: &mut Commands, burning: Query<Entity, With<Burning>>) {
    for e in burning.iter() {
        commands.entity(e).remove::<Burning>();
    }
}

#[derive(Default)]
struct PutOut(usize);

fn count_put_out(mut removed: EventReader<Removed<Burning>>, mut n: ResMut<PutOut>) {
    n.0 += removed.read().into_iter().count();
}

/// `Removed<T>` is sent by the world while the stage's commands are applied - no system
/// declares writing it - and reaches a reader of a later stage of the same frame.
#[test]
fn removals_reach_a_later_stage_in_the_same_frame() {
    let mut world = World::new();
    world.track_removals::<Burning>();
    world.insert_resource(PutOut::default());
    world.spawn(Burning);
    world.spawn(Burning);
    let mut sched = Scheduler::new();
    sched.add_systems(StageLabel::Update, put_out);
    sched.add_systems(StageLabel::PostUpdate, count_put_out);
    sched.run(&mut world);
    assert_eq!(world.resource::<PutOut>().0, 2, "same frame");
    sched.run(&mut world);
    assert_eq!(world.resource::<PutOut>().0, 2, "read once");
}

/// ADR-010's no-loss promise for a reader the scheduler has never run: gated off from the
/// first frame, it receives everything sent while it slept.
#[test]
fn a_reader_gated_off_from_the_first_frame_keeps_every_event() {
    for macro_reader in [false, true] {
        let mut world = world_with_seen();
        world.insert_resource(Awake(false));
        let mut sched = Scheduler::new();
        sched.add_systems(StageLabel::Update, send_two);
        let gate = |w: &World| w.resource::<Awake>().0;
        if macro_reader {
            sched.add_systems(StageLabel::PostUpdate, sys("reader", record_macro).run_if(gate));
        } else {
            sched.add_systems(StageLabel::PostUpdate, record.run_if(gate));
        }
        sched.run(&mut world);
        sched.run(&mut world);
        world.resource_mut::<Awake>().0 = true;
        sched.run(&mut world);
        assert_eq!(seen(&world), vec![1, 2, 1, 2, 1, 2], "macro {macro_reader}");
    }
}

/// A stage with an exclusive system flushes every queue; one that runs before a reader's
/// first run used to clear the events the reader had not seen yet.
#[test]
fn a_flush_before_a_readers_first_run_keeps_its_events() {
    let mut world = world_with_seen();
    let mut sched = Scheduler::new();
    sched.add_systems(StageLabel::First, seq("exclusive", |_: &mut World| {}));
    sched.add_systems(StageLabel::Update, record);
    world.send_event(Ping(5));
    world.send_event(Ping(6));
    world.flush_all_events();
    sched.run(&mut world);
    assert_eq!(seen(&world), vec![5, 6]);
}

/// A hand-written `AutoSystem` that declares `Listen<Ping>` but never builds the reader:
/// running is reading, so its declared cursor does not hold the queue.
struct DeclaresButIgnores;

impl AutoSystem for DeclaresButIgnores {
    type Query = ();
    type Resources = ();
    type Events = Listen<Ping>;
    fn run(&mut self, _ctx: SystemContext<'_>) {}
}

#[test]
fn a_declared_reader_that_never_reads_does_not_hold_the_queue() {
    let mut world = world_with_seen();
    let mut sched = Scheduler::new();
    sched.add_systems(StageLabel::Update, send_two);
    sched.add_systems(StageLabel::PostUpdate, sys("ignores", DeclaresButIgnores));
    for _ in 0..4 {
        sched.run(&mut world);
    }
    assert_eq!(world.events::<Ping>().reader_count(), 1, "the declared cursor exists");
    assert_eq!(world.events::<Ping>().retained_ticks(), 0, "and does not hold the queue");
}

/// A runtime-declared system (`add_dynamic_system`) that declares reading an event gets a
/// persistent cursor too: while another reader sleeps and the queue is retained for it, the
/// dynamic reader still reads each event once (a one-shot cursor re-read the retained buffer).
#[test]
fn a_dynamic_reader_reads_each_event_once_under_retention() {
    let mut world = world_with_seen();
    world.insert_resource(Awake(false));
    let mut sched = Scheduler::new();
    sched.add_systems(StageLabel::Update, send_two);
    sched.add_systems(StageLabel::PostUpdate, record.run_if(|w: &World| w.resource::<Awake>().0));
    let counted = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c = counted.clone();
    sched.add_dynamic_system_to_stage(
        "dynamic_reader",
        AccessDescriptor::new().read_event::<Ping>(),
        move |ctx: SystemContext<'_>| {
            // SAFETY: declared by this system; nothing else borrows it here.
            let mut r = unsafe { ctx.event_reader_persistent_auto::<Ping>() };
            c.fetch_add(r.read().as_slice().len(), std::sync::atomic::Ordering::SeqCst);
        },
        StageLabel::PostUpdate,
    );
    for _ in 0..3 {
        sched.run(&mut world);
    }
    assert!(world.events::<Ping>().retained_ticks() > 0, "the sleeping reader holds the queue");
    assert_eq!(counted.load(std::sync::atomic::Ordering::SeqCst), 6, "two a frame, each once");
}

/// One scheduler, several worlds: a host may run one scheduler over a world and over another
/// it forks from it (an editor's document and its play world). A cursor is a seat in ONE
/// world's queue, so each world gives each reader its own: an event sent in either world
/// reaches the readers there, the first world's readers resume where they stopped when the
/// scheduler comes back to it, and a world that is gone leaves nothing behind. Found by the
/// editor: a click in the play world never reached its widget, because the readers had their
/// cursors in the document's queue only.
#[test]
fn one_scheduler_reads_the_events_of_every_world_it_runs() {
    for sequential in [false, true] {
        for macro_reader in [false, true] {
            let mut sched = Scheduler::new();
            // A stage that flushes every queue before the reader runs: a reader without a seat
            // in the world being run loses what was sent before its first run there.
            sched.add_systems(StageLabel::First, seq("exclusive", |_: &mut World| {}));
            if macro_reader {
                sched.add_systems(StageLabel::Update, record_macro);
            } else {
                sched.add_systems(StageLabel::Update, record);
            }
            let run = |sched: &mut Scheduler, world: &mut World| {
                if sequential {
                    sched.run_sequential(world)
                } else {
                    sched.run(world)
                }
            };
            let mut doc = world_with_seen();
            run(&mut sched, &mut doc);
            doc.send_event(Ping(1));
            run(&mut sched, &mut doc);
            assert_eq!(seen(&doc), vec![1], "sequential={sequential} macro={macro_reader}");

            for round in 0..3u32 {
                let mut play = world_with_seen();
                // Sent before the scheduler first runs this world - a fork restores state, and
                // a host hands it input, before its first frame.
                play.send_event(Ping(10 + round));
                play.flush_all_events();
                run(&mut sched, &mut play);
                assert_eq!(play.events::<Ping>().reader_count(), 1, "the play world seats the reader");
                play.send_event(Ping(20 + round));
                run(&mut sched, &mut play);
                assert_eq!(
                    seen(&play),
                    vec![10 + round, 20 + round],
                    "play round {round}: sequential={sequential} macro={macro_reader}"
                );
            }

            doc.send_event(Ping(2));
            run(&mut sched, &mut doc);
            assert_eq!(
                seen(&doc),
                vec![1, 2],
                "back in the document the reader resumes - nothing lost, nothing read twice: \
                 sequential={sequential} macro={macro_reader}"
            );
            assert_eq!(doc.events::<Ping>().reader_count(), 1, "one seat in the document");
            // The flush of `First` comes before the reader in a frame, so the buffer is held one
            // frame for it; one frame later nothing holds the queue.
            run(&mut sched, &mut doc);
            assert_eq!(doc.events::<Ping>().retained_ticks(), 0, "and it does not hold the queue");
        }
    }
}
