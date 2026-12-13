//! A/B stand of the probe a parallel query runs before it wakes the pool: `par_for_each_mut` over
//! light, medium and heavy closures, hot and after a 1 ms idle of the pool, on a ladder of thread
//! pools - plus, per case, the same work on a one-thread pool (`serial` rows: a one-worker query
//! runs inline), so the crossover where parallelism starts to pay is read off the same run. Build two commits and alternate them
//! (`ab_run.py`); every row is a median call time in microseconds.
//!
//! Run: `cargo run --release -p apex-bench --bin par_probe_ab` (`THREADS=2,4,8,12 REPS=101`)

use apex_core::prelude::*;
use apex_core::world::ChunkConfig;
use std::time::{Duration, Instant};

#[derive(Component, Clone, Copy)]
struct Pos([f32; 3]);
#[derive(Component, Clone, Copy)]
struct Vel([f32; 3]);

#[inline(never)]
fn work(x: f32, iters: u32) -> f32 {
    let mut a = x;
    for i in 0..iters {
        a = (a * 1.0001 + i as f32).sqrt();
    }
    a
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

/// (name, rows, iterations of `work` per row - 0 = one add, idle 1 ms before each call)
const CASES: &[(&str, usize, u32, bool)] = &[
    ("light 150", 150, 0, false),
    ("medium 150", 150, 10, false),
    ("heavy 60 x3us", 60, 1_000, false),
    ("light 1k", 1_000, 0, false),
    ("light 3k", 3_000, 0, false),
    ("light 5k", 5_000, 0, false),
    ("light 10k", 10_000, 0, false),
    ("light 100k", 100_000, 0, false),
    ("light 1M", 1_000_000, 0, false),
    ("light 10k idle", 10_000, 0, true),
    ("medium 1k idle", 1_000, 10, true),
    ("medium 10k", 10_000, 10, false),
    ("heavy 1k", 1_000, 100, false),
    ("heavy 200 x3us", 200, 1_000, false),
    ("heavy 100 x30us", 100, 10_000, false),
];

fn time_case(rows: usize, iters: u32, idle: bool, reps: usize) -> f64 {
    let mut w = World::new();
    // `APEX_PAR_WAKE_NS` reaches the probe through the environment config.
    w.set_chunk_config(ChunkConfig::from_env());
    w.spawn_many(rows, |i| (Pos([i as f32; 3]), Vel([1.0; 3])));
    let reps = if rows >= 1_000_000 { reps / 4 + 1 } else { reps };
    let mut t = Vec::with_capacity(reps);
    for _ in 0..reps {
        if idle {
            std::thread::sleep(Duration::from_millis(1));
        }
        let s = Instant::now();
        if iters == 0 {
            w.query_mut::<(&Vel, &mut Pos)>().par_for_each_mut(|_, (v, mut p)| p.0[0] += v.0[0]);
        } else {
            w.query_mut::<(&Vel, &mut Pos)>()
                .par_for_each_mut(|_, (v, mut p)| p.0[0] = work(p.0[0] + v.0[0], iters));
        }
        t.push(s.elapsed().as_secs_f64() * 1e6);
    }
    median(t)
}

fn main() {
    let reps: usize = std::env::var("REPS").ok().and_then(|v| v.parse().ok()).unwrap_or(101);
    let threads: Vec<usize> = std::env::var("THREADS")
        .ok()
        .map(|s| s.split(',').filter_map(|t| t.trim().parse().ok()).collect())
        .unwrap_or_else(|| vec![2, 4, 8, 12]);
    for &(name, rows, iters, idle) in CASES {
        let one = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
        println!("{:<24} {:>10.2}", format!("{name} serial"), one.install(|| time_case(rows, iters, idle, reps)));
        for &t in &threads {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(t).build().unwrap();
            let us = pool.install(|| time_case(rows, iters, idle, reps));
            println!("{:<24} {:>10.2}", format!("{name} @{t}"), us);
        }
    }
}
