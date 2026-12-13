//! Probe: what `Changed<T>` reads and `&mut T` writes cost, row by row, so two builds of the core
//! can be compared on the SAME rows (an A/B stand, not a ladder).
//!
//! Written for the per-block change-tick bounds (256 rows each): the reading side may skip blocks
//! where nothing changed, and the writing side pays for them in the scoped settle, which now
//! answers for every block instead of stopping at the first stamped row. Both sides are here,
//! and so are the controls that must not move. One number per row, each the median of `REPEATS`:
//!
//! - `read 0.1% scattered`  - `Query<Entity, Changed<P>>::for_each`, 0.1 % of `COUNT` rows changed,
//!   spread evenly (one per 1000 rows: about every fourth block holds one);
//! - `read 1% scattered`    - 1 %, one per 100 rows (every block holds some - the adaptive fallback);
//! - `read 1% clustered`    - 1 %, one contiguous run (a few blocks);
//! - `read 100%`            - every row changed (the flat loop, control);
//! - `par read 0.1%`        - the 0.1 % scattered read through `par_for_each`;
//! - `write all`            - `for_each_mut` stamping every row (control: one compare per block);
//! - `write none`           - `for_each_mut` that stamps nothing (the settle folds every block);
//! - `write first row`      - `for_each_mut` stamping row 0 only (the settle's worst case: the old one
//!   stopped at that row, the new one reads the rest of the column);
//! - `write 1%`             - `for_each_mut` stamping one row in 100;
//! - `par write all`        - `par_for_each_mut` stamping every row;
//! - `get_mut x1000`        - one-shot `World::get_mut` writes (their stamp now raises a block too);
//! - `propagate 0.1%`       - `propagate_transforms` over `COUNT` flat movers, 0.1 % of them moved
//!   (its dirty scan reads the block bounds);
//! - `propagate 100%`       - every mover moved: the parallel road, whose `GlobalTransform` writes
//!   stamp row by row through `Column::set_change_tick` (which now raises a block too).
//!
//! Compare builds by alternating their binaries and reading the ratio of medians; a single run of
//! one binary says nothing about the other.
//!
//! Run: `cargo run --release -p apex-bench --bin changed_blocks_ab`
//! Tuning: `COUNT=100000 REPEATS=31`

use apex_core::prelude::*;
use apex_core::transform::{propagate_transforms, LocalTransform};
use apex_macros::Component;
use std::hint::black_box;
use std::time::{Duration, Instant};

#[derive(Component, Clone, Copy)]
struct P(f32, f32);

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn median(mut v: Vec<Duration>) -> f64 {
    v.sort();
    v[v.len() / 2].as_secs_f64() * 1e6
}

fn world_of(count: usize) -> (World, Vec<Entity>) {
    let mut world = World::new();
    let ents = (0..count).map(|i| world.spawn((P(i as f32, 0.0),))).collect();
    (world, ents)
}

/// A world whose rows `pick(i)` changed after the returned `last_run`.
fn read_world(count: usize, pick: impl Fn(usize) -> bool) -> (World, Tick) {
    let (mut world, ents) = world_of(count);
    world.tick();
    let last_run = world.current_tick();
    world.tick();
    for (i, &e) in ents.iter().enumerate() {
        if pick(i) {
            world.get_mut::<P>(e).unwrap().0 += 1.0;
        }
    }
    (world, last_run)
}

fn time_read(world: &World, last_run: Tick, repeats: usize, out: &mut Vec<Duration>) {
    for _ in 0..repeats {
        let t = Instant::now();
        let mut n = 0usize;
        Query::<Entity, Changed<P>>::new_with_tick(world, last_run).for_each(|_, _| n += 1);
        out.push(t.elapsed());
        black_box(n);
    }
}

fn time_par_read(world: &World, last_run: Tick, repeats: usize, out: &mut Vec<Duration>) {
    for _ in 0..repeats {
        let n = std::sync::atomic::AtomicUsize::new(0);
        let t = Instant::now();
        Query::<Entity, Changed<P>>::new_with_tick(world, last_run).par_for_each(|_, _| {
            n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
        out.push(t.elapsed());
        black_box(n.into_inner());
    }
}

fn time_write(
    world: &mut World,
    repeats: usize,
    out: &mut Vec<Duration>,
    write: impl Fn(Entity) -> bool + Copy,
) {
    for _ in 0..repeats {
        world.tick();
        let t = Instant::now();
        Query::<(Entity, &mut P)>::new_mut(world).for_each_mut(|e, (_, mut p)| {
            if write(e) {
                p.0 += 1.0;
            }
        });
        out.push(t.elapsed());
    }
}

fn main() {
    let count = env_usize("COUNT", 100_000);
    let repeats = env_usize("REPEATS", 31);
    let names = [
        "read 0.1% scattered",
        "read 1% scattered",
        "read 1% clustered",
        "read 100%",
        "par read 0.1%",
        "write all",
        "write none",
        "write first row",
        "write 1%",
        "par write all",
        "get_mut x1000",
        "propagate 0.1%",
        "propagate 100%",
    ];
    let mut rows: Vec<Vec<Duration>> = names.iter().map(|_| Vec::with_capacity(repeats)).collect();

    let (w, lr) = read_world(count, |i| i % 1000 == 500);
    time_read(&w, lr, repeats, &mut rows[0]);
    time_par_read(&w, lr, repeats, &mut rows[4]);
    let (w, lr) = read_world(count, |i| i % 100 == 50);
    time_read(&w, lr, repeats, &mut rows[1]);
    let (w, lr) = read_world(count, |i| (count / 2..count / 2 + count / 100).contains(&i));
    time_read(&w, lr, repeats, &mut rows[2]);
    let (w, lr) = read_world(count, |_| true);
    time_read(&w, lr, repeats, &mut rows[3]);
    drop(w);

    let (mut world, ents) = world_of(count);
    let first = ents[0];
    time_write(&mut world, repeats, &mut rows[5], |_| true);
    time_write(&mut world, repeats, &mut rows[6], |_| false);
    time_write(&mut world, repeats, &mut rows[7], move |e| e == first);
    time_write(&mut world, repeats, &mut rows[8], |e| e.index() % 100 == 7);
    for _ in 0..repeats {
        world.tick();
        let t = Instant::now();
        Query::<&mut P>::new_mut(&mut world).par_for_each_mut(|_, mut p| p.0 += 1.0);
        rows[9].push(t.elapsed());
    }
    for _ in 0..repeats {
        world.tick();
        let t = Instant::now();
        for &e in ents.iter().step_by((count / 1000).max(1)) {
            world.get_mut::<P>(e).unwrap().1 += 1.0;
        }
        rows[10].push(t.elapsed());
    }
    drop(world);

    // Flat movers: the dirty scan of `propagate_transforms` is a `Changed<LocalTransform>` read.
    let mut world = World::new();
    let movers: Vec<Entity> = (0..count)
        .map(|i| world.spawn((LocalTransform::from_xyz(i as f64, 0.0, 0.0),)))
        .collect();
    world.tick();
    propagate_transforms(&mut world);
    for _ in 0..repeats {
        world.tick();
        for &e in movers.iter().step_by(1000) {
            world.get_mut::<LocalTransform>(e).unwrap().translation.y += 1.0;
        }
        let t = Instant::now();
        propagate_transforms(&mut world);
        rows[11].push(t.elapsed());
    }
    for _ in 0..repeats {
        world.tick();
        for &e in &movers {
            world.get_mut::<LocalTransform>(e).unwrap().translation.y += 1.0;
        }
        let t = Instant::now();
        propagate_transforms(&mut world);
        rows[12].push(t.elapsed());
    }

    println!("changed_blocks_ab: COUNT={count} REPEATS={repeats} (median, us)");
    for (name, v) in names.iter().zip(rows) {
        println!("{name:<20} {:>10.1}", median(v));
    }
}
