//! Probe: what creating and destroying entities costs, phase by phase, so two builds of the core
//! can be compared on the SAME rows (an A/B stand, not a ladder).
//!
//! Written for the column write that copies a component by its static size instead of the
//! column's runtime `item_size`, and for the column destructor that skips the per-row drop call of
//! a type without drop glue. One number per phase, each the median of `REPEATS` runs:
//!
//! - `spawn_many`        - 10k entities x the `simple_insert` bundle (4 plain components, 116 B);
//! - `world drop`        - destroying that world (the column destructors);
//! - `simple_insert`     - the bench cell as a whole: `World::new` + `spawn_many` + drop;
//! - `spawn x1`          - the same 10k through single `World::spawn` calls;
//! - `commands spawn`    - 10k `Commands::spawn` recorded, then one `apply` (the batch path);
//! - `despawn`           - 10k single `despawn` calls in spawn order;
//! - `drop-glue spawn`   - CONTROL: 10k entities with a `String` and a `Vec` (types WITH drop glue -
//!   their destructor must still run, and their rows must not get faster or slower by accident);
//! - `drop-glue drop`    - destroying that world.
//!
//! Compare builds by alternating their binaries and reading the ratio of medians; a single run of
//! one binary says nothing about the other.
//!
//! Run: `cargo run --release -p apex-bench --bin spawn_drop_ab`
//! Tuning: `COUNT=10000 REPEATS=31`

use apex_bench::{Position, Rotation, Transform, Velocity};
use apex_core::commands::Commands;
use apex_core::prelude::*;
use apex_macros::Component;
use cgmath::{Matrix4, Vector3};
use std::hint::black_box;
use std::time::{Duration, Instant};

// The payloads exist for their drop glue; nothing reads them.
#[allow(dead_code)]
#[derive(Component)]
struct Name(String);

#[allow(dead_code)]
#[derive(Component)]
struct Tags(Vec<u32>);

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn median(mut v: Vec<Duration>) -> f64 {
    v.sort();
    v[v.len() / 2].as_secs_f64() * 1e6
}

fn bundle() -> (Transform, Position, Rotation, Velocity) {
    (Transform(Matrix4::from_scale(1.0)), Position(Vector3::unit_x()), Rotation(Vector3::unit_x()), Velocity(Vector3::unit_x()))
}

fn main() {
    let count = env_usize("COUNT", 10_000);
    let repeats = env_usize("REPEATS", 31);
    let mut rows: Vec<(&str, Vec<Duration>)> = [
        "spawn_many",
        "world drop",
        "simple_insert",
        "spawn x1",
        "commands spawn",
        "despawn",
        "drop-glue spawn",
        "drop-glue drop",
    ]
    .into_iter()
    .map(|n| (n, Vec::with_capacity(repeats)))
    .collect();

    for _ in 0..repeats {
        // spawn_many + world drop, timed apart.
        let mut world = World::new();
        let t = Instant::now();
        world.spawn_many(count, |_| bundle());
        rows[0].1.push(t.elapsed());
        let t = Instant::now();
        drop(black_box(world));
        rows[1].1.push(t.elapsed());

        // The bench cell as one number.
        let t = Instant::now();
        {
            let mut world = World::new();
            world.spawn_many(count, |_| bundle());
        }
        rows[2].1.push(t.elapsed());

        // Single spawns, then single despawns of the same entities.
        let mut world = World::new();
        let mut ents = Vec::with_capacity(count);
        let t = Instant::now();
        for _ in 0..count {
            ents.push(world.spawn(bundle()));
        }
        rows[3].1.push(t.elapsed());
        let t = Instant::now();
        for &e in &ents {
            world.despawn(e);
        }
        rows[5].1.push(t.elapsed());
        drop(world);

        // Commands: record + apply (the batch path of one bundle type).
        let mut world = World::new();
        let t = Instant::now();
        let mut cmds = Commands::new();
        for _ in 0..count {
            cmds.spawn(bundle());
        }
        cmds.apply(&mut world);
        rows[4].1.push(t.elapsed());
        black_box(world.entity_count());
        drop(world);

        // Control: components with drop glue.
        let mut world = World::new();
        let t = Instant::now();
        world.spawn_many(count, |i| (Name(format!("e{i}")), Tags(vec![i as u32; 4])));
        rows[6].1.push(t.elapsed());
        let t = Instant::now();
        drop(black_box(world));
        rows[7].1.push(t.elapsed());
    }

    println!("spawn_drop_ab: COUNT={count} REPEATS={repeats} (median, us)");
    for (name, v) in rows {
        println!("{name:<16} {:>10.1}", median(v));
    }
}
