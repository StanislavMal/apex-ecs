//! A/B stand of the leaf policy of `par_for_each`: the halving split it used from wave 5 against
//! guided self-scheduling (chunks of `remaining / P` that shrink toward the end, the default on three
//! workers or more). Both run in ONE process, alternating round by round, on a ladder of thread
//! pools, so every ratio compares the same rows on the same machine state. On two workers both
//! columns are the split (guided is not taken there).
//!
//! Rejected on this stand (2026-12-13): guided with `P = 2 x workers` (a heavy tail x4, but light
//! work -13..35%) and factoring (level with guided on heavy rows, light work -9..23%).
//!
//! - `heavy_compute`   - 1000 rows x 100 matrix inversions (the bench of the same name);
//! - `par_skew`        - 7000 heavy rows over six archetypes of very different sizes;
//! - `par_skew uni`    - the same rows in one archetype;
//! - `hot tail 20k`    - 20k rows in one archetype, the last 5% of them 40x heavier;
//! - `light N`         - `pos += vel` over N rows in one archetype (what an extra chunk costs);
//! - `light frag 60k`  - the same over six archetypes of 10k.
//!
//! Every cell is the median per-call time over the rounds; the ratio is split / guided (above 1 =
//! guided is faster).
//!
//! Run: `cargo run --release -p apex-bench --bin par_leaves_ab`
//! Tuning: `ROUNDS=15 THREADS=2,4,8,12 ONLY=light`

use apex_bench::apex::{heavy_compute::HeavyCompute, par_skew::ParSkew};
use apex_bench::{Position, Velocity};
use apex_core::par_utils::{set_leaf_policy, LeafPolicy};
use apex_core::prelude::*;
use cgmath::Vector3;
use std::time::Instant;

#[derive(Component, Clone, Copy)]
struct Cost(u32);
#[derive(Component, Clone, Copy)]
struct M0;
#[derive(Component, Clone, Copy)]
struct M1;
#[derive(Component, Clone, Copy)]
struct M2;
#[derive(Component, Clone, Copy)]
struct M3;
#[derive(Component, Clone, Copy)]
struct M4;
#[derive(Component, Clone, Copy)]
struct M5;

const POLICIES: [LeafPolicy; 2] = [LeafPolicy::Split, LeafPolicy::Guided];

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn burn(x: f32, rounds: u32) -> f32 {
    let mut v = x;
    for _ in 0..rounds {
        v = (v * 1.000_1 + 0.3).sqrt() + v.sin() * 1e-3;
    }
    v
}

fn pv() -> (Position, Velocity) {
    (Position(Vector3::new(1.0, 2.0, 3.0)), Velocity(Vector3::new(0.1, 0.2, 0.3)))
}

fn light_world(rows: usize) -> World {
    let mut w = World::new();
    w.spawn_many(rows, |_| pv());
    w
}

fn light_frag_world() -> World {
    let mut w = World::new();
    w.spawn_many(10_000, |_| (pv().0, pv().1, M0));
    w.spawn_many(10_000, |_| (pv().0, pv().1, M1));
    w.spawn_many(10_000, |_| (pv().0, pv().1, M2));
    w.spawn_many(10_000, |_| (pv().0, pv().1, M3));
    w.spawn_many(10_000, |_| (pv().0, pv().1, M4));
    w.spawn_many(10_000, |_| (pv().0, pv().1, M5));
    w
}

fn light_run(w: &mut World) {
    w.query_mut::<(&mut Position, &Velocity)>().par_for_each_mut(|_, (mut p, v)| {
        p.0 += v.0;
    });
}

fn hot_tail_world() -> World {
    let mut w = World::new();
    let rows = 20_000u32;
    let hot = rows - rows / 20;
    w.spawn_many(rows as usize, |i| {
        let i = i as u32;
        (Position(Vector3::new(1.0, 0.0, 0.0)), Cost(if i >= hot { 400 } else { 10 }))
    });
    w
}

fn hot_tail_run(w: &mut World) {
    w.query_mut::<(&mut Position, &Cost)>().par_for_each_mut(|_, (mut p, c)| {
        p.0.x = burn(p.0.x, c.0).min(4.0);
    });
}

enum Case {
    Heavy(HeavyCompute),
    Skew(ParSkew),
    World(World, fn(&mut World)),
}

impl Case {
    fn run(&mut self) {
        match self {
            Case::Heavy(b) => b.run(),
            Case::Skew(b) => b.run(),
            Case::World(w, f) => f(w),
        }
    }
}

/// (name, calls per sample, builder)
type CaseRow = (&'static str, usize, fn() -> Case);

fn cases() -> Vec<CaseRow> {
    vec![
        ("heavy_compute", 4, || Case::Heavy(HeavyCompute::new())),
        ("par_skew", 2, || Case::Skew(ParSkew::new())),
        ("par_skew uni", 2, || Case::Skew(ParSkew::new_uniform())),
        ("hot tail 20k", 4, || Case::World(hot_tail_world(), hot_tail_run)),
        ("light 2k", 400, || Case::World(light_world(2_000), light_run)),
        ("light 20k", 200, || Case::World(light_world(20_000), light_run)),
        ("light 200k", 40, || Case::World(light_world(200_000), light_run)),
        ("light 2M", 6, || Case::World(light_world(2_000_000), light_run)),
        ("light frag 60k", 100, || Case::World(light_frag_world(), light_run)),
    ]
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn main() {
    let rounds = env_usize("ROUNDS", 15);
    let threads: Vec<usize> = std::env::var("THREADS")
        .ok()
        .map(|s| s.split(',').filter_map(|t| t.trim().parse().ok()).collect())
        .unwrap_or_else(|| vec![2, 4, 8, 12]);
    let only = std::env::var("ONLY").ok();

    println!(
        "{:<16} {:>3} | {:>10} {:>10} | {:>6}",
        "case", "thr", "split us", "guided", "x"
    );
    for (name, calls, build) in cases() {
        if only.as_deref().is_some_and(|o| !name.contains(o)) {
            continue;
        }
        for &t in &threads {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(t).build().unwrap();
            pool.install(|| {
                let mut case = build();
                let mut samples: Vec<Vec<f64>> = vec![Vec::new(); POLICIES.len()];
                for round in 0..rounds + 2 {
                    for k in 0..POLICIES.len() {
                        // Rotate the order each round so no policy always runs right after another.
                        let idx = (k + round) % POLICIES.len();
                        set_leaf_policy(POLICIES[idx]);
                        let t0 = Instant::now();
                        for _ in 0..calls {
                            case.run();
                        }
                        let us = t0.elapsed().as_secs_f64() * 1e6 / calls as f64;
                        if round >= 2 {
                            samples[idx].push(us);
                        }
                    }
                }
                let m: Vec<f64> = samples.into_iter().map(median).collect();
                println!(
                    "{:<16} {:>3} | {:>10.1} {:>10.1} | {:>6.3}",
                    name,
                    t,
                    m[0],
                    m[1],
                    m[0] / m[1]
                );
            });
        }
    }
    set_leaf_policy(LeafPolicy::Guided);
}
