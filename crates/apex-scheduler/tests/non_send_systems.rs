//! A system registered with `add_dynamic_nonsend_system` holds state that is not `Send`. The
//! scheduler keeps it bound to the thread that registered it, so a `Scheduler` is `Send` - it
//! moves to another thread with its world, as an isolated world does - while the `!Send` state is
//! never touched there: running the system on another thread panics with its name, and dropping
//! it there leaks it instead of running its destructor off its own thread. Before, an
//! `IsolatedWorld` claimed `Send` with an `unsafe impl` that such a system made false.

use std::cell::Cell;
use std::rc::Rc;

use apex_core::prelude::*;
use apex_core::AccessDescriptor;
use apex_scheduler::Scheduler;

fn assert_send<T: Send>() {}

#[test]
fn a_scheduler_is_send() {
    assert_send::<Scheduler>();
}

/// The `Rc` counts the runs; it is the state that must not leave its thread.
fn counting_scheduler(runs: &Rc<Cell<u32>>) -> Scheduler {
    let mut scheduler = Scheduler::new();
    let runs = Rc::clone(runs);
    scheduler.add_dynamic_nonsend_system("count_on_main", AccessDescriptor::new(), move |_ctx| {
        runs.set(runs.get() + 1);
    });
    scheduler
}

#[test]
fn a_non_send_system_runs_on_its_own_thread() {
    let runs = Rc::new(Cell::new(0));
    let mut scheduler = counting_scheduler(&runs);
    let mut world = World::new();
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    scheduler.run(&mut world);
    assert_eq!(runs.get(), 2);
}

#[test]
fn a_non_send_system_moved_to_another_thread_refuses_to_run_and_is_not_dropped_there() {
    let runs = Rc::new(Cell::new(0));
    let scheduler = counting_scheduler(&runs);
    let world = World::new();

    let outcome = std::thread::spawn(move || {
        let (mut scheduler, mut world) = (scheduler, world);
        scheduler.compile_with_world(&world).unwrap();
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| scheduler.run(&mut world)));
        let message = match run {
            Ok(()) => String::from("it ran"),
            Err(panic) => panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default(),
        };
        drop(scheduler); // here, off its thread: the closure and its `Rc` must be leaked
        message
    })
    .join()
    .unwrap();

    assert!(
        outcome.contains("system `count_on_main` is not Send"),
        "expected the run to be refused by name, got: {outcome}"
    );
    assert_eq!(runs.get(), 0, "the system ran off its thread");
    // The clone inside the leaked closure was never released, on any thread.
    assert_eq!(Rc::strong_count(&runs), 2);
}
