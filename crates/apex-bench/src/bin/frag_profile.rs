//! Where `fragmented_iter` loses to bevy: its cost split into per call, per archetype, per row and
//! per `Mut`, for apex and bevy in one run.
//!
//! The criterion cell is 26 archetypes x 20 rows of `&mut Data`. Here the same query runs over a
//! ladder of shapes - one row, one archetype of 520 rows, 26 x 20, 26 x 1, 128 x 4, 128 x 1 - read
//! and written, and for apex both through `for_each_mut` (the criterion form, which hands the
//! entity to the closure) and `iter_mut` (item only, as bevy's `iter_mut`). From the ladder:
//! per row = (1 x 520 - 1 x 1) / 519, per archetype = (128 x 1 - 1 x 1) / 127.
//!
//! The criterion cell never advances the world's tick, so every write after the first finds its
//! change bounds already at the current tick. A schedule advances the clock between stages, so a
//! real write pass finds them older and has to raise them: the `w-tick` column is the write
//! `for_each` with the tick advanced before every call, the case a game frame pays.
//!
//! Run: `cargo run --release -p apex-bench --features bevy --bin frag_profile`

use std::hint::black_box;
use std::time::Instant;

const SHAPES: [(usize, usize); 6] = [(1, 1), (1, 520), (26, 20), (26, 1), (128, 4), (128, 1)];

/// Median ns per call over `samples` timed batches of `iters` calls.
fn time_ns(mut f: impl FnMut(), iters: u32, samples: usize) -> f64 {
    for _ in 0..iters {
        f();
    }
    let mut v: Vec<f64> = (0..samples)
        .map(|_| {
            let t = Instant::now();
            for _ in 0..iters {
                f();
            }
            t.elapsed().as_secs_f64() * 1e9 / iters as f64
        })
        .collect();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[samples / 2]
}

/// Calls per timed batch for a shape: about 50 us of work per batch.
fn iters_for(rows: usize) -> u32 {
    (50_000 / rows.max(8)).clamp(200, 20_000) as u32
}

mod apex_side {
    use super::*;
    use apex_core::prelude::*;
    use apex_core::QueryState;
    use apex_macros::Component;

    #[derive(Component)]
    pub struct Data(pub f32);
    #[derive(Component)]
    pub struct M0;
    #[derive(Component)]
    pub struct M1;
    #[derive(Component)]
    pub struct M2;
    #[derive(Component)]
    pub struct M3;
    #[derive(Component)]
    pub struct M4;
    #[derive(Component)]
    pub struct M5;
    #[derive(Component)]
    pub struct M6;

    /// `archs` archetypes x `rows` rows, each `(Data, markers of the bits of its index)`.
    pub fn world(archs: usize, rows: usize) -> World {
        let mut world = World::new();
        for a in 0..archs {
            for _ in 0..rows {
                let e = world.spawn((Data(1.0),));
                for bit in 0..7 {
                    if a & (1 << bit) != 0 {
                        match bit {
                            0 => world.insert(e, M0),
                            1 => world.insert(e, M1),
                            2 => world.insert(e, M2),
                            3 => world.insert(e, M3),
                            4 => world.insert(e, M4),
                            5 => world.insert(e, M5),
                            _ => world.insert(e, M6),
                        }
                    }
                }
            }
        }
        world
    }

    pub fn row(archs: usize, rows: usize) -> [f64; 5] {
        let iters = iters_for(archs * rows);
        let mut world = world(archs, rows);
        let mut w: QueryState<&'static mut Data> = QueryState::new();
        let write_each = time_ns(
            || {
                w.query_mut(&mut world).for_each_mut(|_, mut d| {
                    d.0 *= 2.0;
                })
            },
            iters,
            31,
        );
        let write_iter = time_ns(
            || {
                for mut d in w.query_mut(&mut world).iter_mut() {
                    d.0 *= 2.0;
                }
            },
            iters,
            31,
        );
        let mut r: QueryState<&'static Data> = QueryState::new();
        let mut acc = 0.0f32;
        let read_each = time_ns(
            || {
                r.query(&world).for_each(|_, d| {
                    acc += d.0;
                })
            },
            iters,
            31,
        );
        let empty_call = time_ns(
            || {
                black_box(w.query_mut(&mut world));
            },
            20_000,
            31,
        );
        let write_ticked = time_ns(
            || {
                world.tick();
                w.query_mut(&mut world).for_each_mut(|_, mut d| {
                    d.0 *= 2.0;
                })
            },
            iters,
            31,
        );
        black_box(acc);
        [write_each, write_iter, read_each, empty_call, write_ticked]
    }
}

#[cfg(feature = "bevy")]
mod bevy_side {
    use super::*;
    use bevy_ecs::prelude::*;

    #[derive(Component)]
    pub struct Data(pub f32);
    #[derive(Component)]
    pub struct M0;
    #[derive(Component)]
    pub struct M1;
    #[derive(Component)]
    pub struct M2;
    #[derive(Component)]
    pub struct M3;
    #[derive(Component)]
    pub struct M4;
    #[derive(Component)]
    pub struct M5;
    #[derive(Component)]
    pub struct M6;

    pub fn world(archs: usize, rows: usize) -> World {
        let mut world = World::new();
        for a in 0..archs {
            for _ in 0..rows {
                let mut e = world.spawn(Data(1.0));
                for bit in 0..7 {
                    if a & (1 << bit) != 0 {
                        match bit {
                            0 => e.insert(M0),
                            1 => e.insert(M1),
                            2 => e.insert(M2),
                            3 => e.insert(M3),
                            4 => e.insert(M4),
                            5 => e.insert(M5),
                            _ => e.insert(M6),
                        };
                    }
                }
            }
        }
        world
    }

    pub fn row(archs: usize, rows: usize) -> [f64; 5] {
        let iters = iters_for(archs * rows);
        let mut world = world(archs, rows);
        let mut w = world.query::<&mut Data>();
        let write_each = time_ns(
            || {
                w.iter_mut(&mut world).for_each(|mut d| {
                    d.0 *= 2.0;
                })
            },
            iters,
            31,
        );
        let write_iter = time_ns(
            || {
                for mut d in w.iter_mut(&mut world) {
                    d.0 *= 2.0;
                }
            },
            iters,
            31,
        );
        let mut r = world.query::<&Data>();
        let mut acc = 0.0f32;
        let read_each = time_ns(
            || {
                r.iter(&world).for_each(|d| {
                    acc += d.0;
                })
            },
            iters,
            31,
        );
        let empty_call = time_ns(
            || {
                black_box(w.iter_mut(&mut world));
            },
            20_000,
            31,
        );
        let write_ticked = time_ns(
            || {
                world.increment_change_tick();
                w.iter_mut(&mut world).for_each(|mut d| {
                    d.0 *= 2.0;
                })
            },
            iters,
            31,
        );
        black_box(acc);
        [write_each, write_iter, read_each, empty_call, write_ticked]
    }
}

fn main() {
    println!(
        "{:>10} | {:>40} | {:>40}",
        "shape", "apex: w-each w-iter read call w-tick", "bevy: w-each w-iter read call w-tick"
    );
    let mut apex_rows = Vec::new();
    #[cfg(feature = "bevy")]
    let mut bevy_rows = Vec::new();
    for &(a, r) in &SHAPES {
        let ap = apex_side::row(a, r);
        #[cfg(feature = "bevy")]
        let bv = bevy_side::row(a, r);
        #[cfg(not(feature = "bevy"))]
        let bv = [f64::NAN; 5];
        println!(
            "{:>10} | {:>7.1} {:>7.1} {:>7.1} {:>7.1} {:>7.1} | {:>7.1} {:>7.1} {:>7.1} {:>7.1} {:>7.1}",
            format!("{a}x{r}"),
            ap[0], ap[1], ap[2], ap[3], ap[4], bv[0], bv[1], bv[2], bv[3], bv[4]
        );
        apex_rows.push(ap);
        #[cfg(feature = "bevy")]
        bevy_rows.push(bv);
    }
    let split = |rows: &[[f64; 5]], k: usize| {
        let per_row = (rows[1][k] - rows[0][k]) / 519.0;
        let per_arch = (rows[5][k] - rows[0][k]) / 127.0;
        (rows[0][k], per_arch, per_row)
    };
    println!("\nsplit (ns): one-row call, per extra archetype, per extra row");
    for (k, name) in ["write for_each", "write iter", "read for_each", "", "write ticked"].iter().enumerate() {
        if name.is_empty() {
            continue;
        }
        let (c, pa, pr) = split(&apex_rows, k);
        print!("{name:>15}: apex {c:6.1} {pa:6.2} {pr:6.3}");
        #[cfg(feature = "bevy")]
        {
            let (c, pa, pr) = split(&bevy_rows, k);
            print!("   bevy {c:6.1} {pa:6.2} {pr:6.3}");
        }
        println!();
    }
}
