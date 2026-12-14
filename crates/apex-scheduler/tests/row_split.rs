//! Row-split: a system over many entities runs as several tasks at once, each over its own rows.
//! Only a system that keeps nothing between runs is split, and each task runs it through a borrow
//! of its own (ROWSPLIT-SELF-ALIAS): a system whose parameters keep state runs as one task.
//!
//! The stand forces the split at a small entity count (a 4-thread pool, small chunks), so it is
//! also small enough for Miri:
//! `MIRIFLAGS="-Zmiri-disable-isolation -Zmiri-tree-borrows -Zmiri-ignore-leaks"
//! cargo +nightly miri test -p apex-scheduler --test row_split`.

use std::sync::atomic::{AtomicUsize, Ordering};

use apex_core::prelude::*;
use apex_core::system_param::SystemParam;
use apex_core::world::{ChunkConfig, SystemContext};
use apex_core::AccessDescriptor;
use apex_scheduler::{Scheduler, StageLabel};

#[derive(Component, Clone, Copy)]
struct Hits(u32);

const N: usize = 256;

/// Runs `add` one frame over `N` entities with the split forced, and returns how many times the
/// body ran and whether every row was visited exactly once.
fn one_frame(add: impl FnOnce(&mut Scheduler) + Send, runs: &AtomicUsize) -> (usize, bool) {
    let mut world = World::new();
    // Never fall back to serial, allow small chunks: with 4 threads 256 entities split into
    // several concurrent tasks of one system.
    world.set_chunk_config(ChunkConfig {
        min_entities_per_thread: 1,
        dynamic_min_chunk: 8,
        max_chunk_size: 65536,
        auto_serial_fallback: false,
        task_multiplier: 2.0,
        // A one-system stage of few entities still runs on the parallel path.
        auto_disable_stage_parallel: false,
        stage_parallel_min_entities: 0,
        ..Default::default()
    });
    world.spawn_many(N, |_| (Hits(0),));
    runs.store(0, Ordering::SeqCst);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
    // The scheduler is `!Send`: build and run it on the pool thread.
    pool.install(|| {
        let mut scheduler = Scheduler::new();
        add(&mut scheduler);
        scheduler.run(&mut world);
    });
    let mut once = true;
    Query::<&Hits>::new(&world).for_each(|_, hits| once &= hits.0 == 1);
    (runs.load(Ordering::SeqCst), once)
}

static PLAIN_RUNS: AtomicUsize = AtomicUsize::new(0);

fn bump(mut q: Query<&mut Hits>) {
    PLAIN_RUNS.fetch_add(1, Ordering::SeqCst);
    q.for_each_mut(|_, mut hits| hits.0 += 1);
}

#[test]
fn a_system_that_keeps_nothing_is_split_and_visits_each_row_once() {
    let (runs, once) = one_frame(
        |s| {
            s.add_systems(StageLabel::Update, bump);
        },
        &PLAIN_RUNS,
    );
    assert!(runs > 1, "the body ran as several tasks, ran {runs} times");
    assert!(once, "every row is visited exactly once");
}

/// A parameter that keeps a count of its own between runs, in its state.
struct Visits<'w>(&'w mut u64);

// SAFETY: borrows nothing of the world; its state belongs to the system.
unsafe impl SystemParam for Visits<'_> {
    type Item<'w> = Visits<'w>;
    type State = u64;
    fn access() -> AccessDescriptor {
        AccessDescriptor::new()
    }
    unsafe fn fetch<'w>(_ctx: &'w SystemContext<'w>) -> Visits<'w> {
        unreachable!("a stateful parameter is built through get_param")
    }
    unsafe fn get_param<'w>(_ctx: &'w SystemContext<'w>, state: &'w mut u64) -> Visits<'w> {
        Visits(state)
    }
}

static STATEFUL_RUNS: AtomicUsize = AtomicUsize::new(0);

fn bump_counted(visits: Visits, mut q: Query<&mut Hits>) {
    *visits.0 += 1;
    STATEFUL_RUNS.fetch_add(1, Ordering::SeqCst);
    q.for_each_mut(|_, mut hits| hits.0 += 1);
}

#[test]
fn a_system_whose_parameter_keeps_state_runs_as_one_task() {
    // Split, its tasks would write the one state at once.
    let (runs, once) = one_frame(
        |s| {
            s.add_systems(StageLabel::Update, bump_counted);
        },
        &STATEFUL_RUNS,
    );
    assert_eq!(runs, 1, "a system that keeps state runs once a frame");
    assert!(once, "and visits every row");
}

static MACRO_RUNS: AtomicUsize = AtomicUsize::new(0);

system! {
    fn bump_macro(q: (&mut Hits,)) {
        MACRO_RUNS.fetch_add(1, Ordering::SeqCst);
        q.for_each_mut(|_, (mut hits,)| hits.0 += 1);
    }
}

#[test]
fn a_macro_system_that_keeps_nothing_is_split_and_visits_each_row_once() {
    let (runs, once) = one_frame(
        |s| {
            s.add_systems(StageLabel::Update, bump_macro);
        },
        &MACRO_RUNS,
    );
    assert!(runs > 1, "the body ran as several tasks, ran {runs} times");
    assert!(once, "every row is visited exactly once");
}

static CLOSURE_RUNS: AtomicUsize = AtomicUsize::new(0);
static CLOSURE_ROWS: AtomicUsize = AtomicUsize::new(0);

#[test]
fn a_closure_that_captures_nothing_is_split_and_visits_each_row_once() {
    CLOSURE_ROWS.store(0, Ordering::SeqCst);
    let (runs, _) = one_frame(
        |s| {
            s.add_systems(
                StageLabel::Update,
                apex_scheduler::par_access("count", AccessDescriptor::new().read::<Hits>(), |ctx| {
                    CLOSURE_RUNS.fetch_add(1, Ordering::SeqCst);
                    ctx.query::<&Hits>().for_each(|_, _| {
                        CLOSURE_ROWS.fetch_add(1, Ordering::SeqCst);
                    });
                }),
            );
        },
        &CLOSURE_RUNS,
    );
    assert!(runs > 1, "the closure ran as several tasks, ran {runs} times");
    assert_eq!(CLOSURE_ROWS.load(Ordering::SeqCst), N, "every row is visited exactly once");
}
