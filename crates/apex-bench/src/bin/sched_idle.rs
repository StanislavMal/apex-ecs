//! Probe: do workers stand idle while a parallel region is still running? The precondition of the
//! scheduler proposals of 2026-12-11 (longest task first, guided self-scheduling): both treat a
//! ragged end of a region, and are worth nothing where there is none.
//!
//! Reads the core's idle probe (`apex_core::idle_probe`, switched on here) over:
//!
//! - `schedule`          - the criterion cell: one stage of three row-split systems (40k rows);
//! - `skewed stage`      - one stage with a HEAVY system that must run as one task (it writes a
//!   resource) beside two light row-split ones: the case the longest-task-first proposal names;
//! - `par_skew`          - `par_for_each` over six archetypes of very different sizes;
//! - `par_skew uniform`  - the same rows in one archetype (control);
//! - `heavy_compute`     - `par_for_each` with 100 matrix inversions per row over 1000 rows.
//!
//! Per scenario: the median over `FRAMES` regions of efficiency (busy / (wall x workers)), of the
//! proposal's first-done tail, and of the worker tail (the share of the region after the first
//! worker ran out of tasks) - see the probe's module docs for why the two tails differ.
//!
//! Run per thread count: `RAYON_NUM_THREADS=4 cargo run --release -p apex-bench --bin sched_idle`
//! Tuning: `FRAMES=200`

use apex_bench::apex::{heavy_compute::HeavyCompute, par_skew::ParSkew, schedule::Schedule};
use apex_core::idle_probe::{take_idle_samples, IdleSample};
use apex_core::prelude::*;
use apex_macros::Component;
use apex_scheduler::Scheduler;

#[derive(Component, Clone, Copy)]
struct Heavy(f32);
#[derive(Component, Clone, Copy)]
struct Light(f32);
#[derive(Component, Clone, Copy)]
struct Other(f32);

struct Tally(u64);

fn burn(x: f32, rounds: usize) -> f32 {
    let mut v = x;
    for _ in 0..rounds {
        v = (v * 1.000_1 + 0.5).sin();
    }
    v
}

system! {
    fn heavy_single(q: (&Heavy,), tally: ResMut<Tally>) {
        // Writes a resource: the executor runs it as ONE task, never split by rows.
        q.for_each(|_, (h,)| tally.0 += burn(h.0, 400) as u64);
    }
}

system! {
    fn light_rows(q: (&mut Light,)) {
        q.for_each_mut(|_, (mut l,)| l.0 = burn(l.0, 20));
    }
}

system! {
    fn other_rows(q: (&mut Other,)) {
        q.for_each_mut(|_, (mut o,)| o.0 = burn(o.0, 20));
    }
}

fn skewed_stage() -> (World, Scheduler) {
    let mut world = World::new();
    world.spawn_many(2_000, |i| (Heavy(i as f32),));
    world.spawn_many(40_000, |i| (Light(i as f32),));
    world.spawn_many(40_000, |i| (Other(i as f32),));
    world.insert_resource(Tally(0));
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(
        apex_scheduler::StageLabel::Update,
        (
            apex_scheduler::sys("light_rows", light_rows),
            apex_scheduler::sys("other_rows", other_rows),
            apex_scheduler::sys("heavy_single", heavy_single),
        ),
    );
    scheduler.compile().unwrap();
    (world, scheduler)
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2]
}

fn report(name: &str, samples: Vec<IdleSample>) {
    // A scenario may produce regions of more than one label; report the busiest label.
    let Some(label) = samples.iter().max_by_key(|s| s.busy_ns).map(|s| s.label.clone()) else {
        println!("{name:<18} (no parallel region recorded)");
        return;
    };
    let s: Vec<&IdleSample> = samples.iter().filter(|s| s.label == label).collect();
    let pick = |f: fn(&IdleSample) -> f64| median(s.iter().map(|x| f(x)).collect());
    println!(
        "{name:<18} {:>6} {:>8.1} {:>6.2} {:>8.2} {:>8.2} {:>6.1} {:>6}/{:<3} {:>8.1}",
        s.len(),
        pick(|x| x.wall_ns as f64 / 1e3),
        pick(|x| x.efficiency),
        pick(|x| x.first_done_tail),
        pick(|x| x.worker_tail),
        pick(|x| x.tasks as f64),
        s[0].workers_used,
        s[0].workers,
        pick(|x| x.longest_task_ns as f64 / 1e3),
    );
}

fn main() {
    // The probe reads its switch once, on the first region: set it before anything runs.
    std::env::set_var("APEX_IDLE_PROBE", "1");
    let frames = std::env::var("FRAMES").ok().and_then(|v| v.parse().ok()).unwrap_or(200usize);
    println!(
        "sched_idle: threads={} FRAMES={frames} (medians; wall and longest task in us)",
        rayon::current_num_threads()
    );
    println!(
        "{:<18} {:>6} {:>8} {:>6} {:>8} {:>8} {:>6} {:>10} {:>8}",
        "scenario", "n", "wall", "eff", "1st-done", "worker", "tasks", "used/pool", "longest"
    );

    let mut b = Schedule::new();
    for _ in 0..10 {
        b.run();
    }
    take_idle_samples();
    for _ in 0..frames {
        b.run();
    }
    report("schedule", take_idle_samples());

    let (mut world, mut scheduler) = skewed_stage();
    for _ in 0..10 {
        scheduler.run(&mut world);
    }
    take_idle_samples();
    for _ in 0..frames {
        scheduler.run(&mut world);
    }
    report("skewed stage", take_idle_samples());

    for (name, mut b) in [("par_skew", ParSkew::new()), ("par_skew uniform", ParSkew::new_uniform())] {
        for _ in 0..10 {
            b.run();
        }
        take_idle_samples();
        for _ in 0..frames {
            b.run();
        }
        report(name, take_idle_samples());
    }

    let mut b = HeavyCompute::new();
    for _ in 0..10 {
        b.run();
    }
    take_idle_samples();
    for _ in 0..frames {
        b.run();
    }
    report("heavy_compute", take_idle_samples());
}
