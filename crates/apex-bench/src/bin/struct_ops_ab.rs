//! A/B stand of the structural operations the second set of external proposals changes: an
//! archetype move (insert / remove of a component), despawn, and the `Added<T>` / `Changed<T>`
//! scans. Built from two commits of the core and run alternately (`ab_struct_ops.py` style), every
//! row is the median of its samples in microseconds.
//!
//! - `move 1`          - 10k entities of one component: insert `B`, then remove it, for each;
//! - `move wide`       - the same on entities of four components (104 bytes);
//! - `cmd insert`      - `Commands::insert` of `B` into 10k entities, applied;
//! - `despawn order`   - 10k entities of four components despawned in spawn order;
//! - `despawn rand`    - steady state: spawn 10k (two components), despawn them shuffled;
//! - `despawn string`  - the same with a `String` component (a column that needs drop);
//! - `despawn child`   - 2k parents with 4 children each, the children despawned (relation road);
//! - `spawn 10k`       - control: the spawn half of `despawn rand`;
//! - `added 1/100k`    - one entity spawned per frame into 100k, `Added<A>` scanned;
//! - `changed 1/100k`  - one entity of 100k written per frame, `Changed<A>` scanned (control);
//! - `spawn1k+changed` - 1000 spawned per frame into a growing world, `Changed<A>` scanned (the
//!   catch-up of the block bounds over appended rows).
//!
//! Run: `cargo run --release -p apex-bench --bin struct_ops_ab` (`SAMPLES=41`)

// The payload fields only size the rows; nothing reads them back.
#![allow(dead_code)]

use apex_core::prelude::*;
use std::time::Instant;

#[derive(Component, Clone, Copy)]
struct A(f32);
#[derive(Component, Clone, Copy)]
struct B(f32);
#[derive(Component, Clone, Copy)]
struct Pos([f32; 3]);
#[derive(Component, Clone, Copy)]
struct Vel([f32; 3]);
#[derive(Component, Clone, Copy)]
struct Mat([f32; 16]);
#[derive(Component, Clone, Copy)]
struct Hp(u32);
#[derive(Component, Clone)]
struct Name(String);

const N: usize = 10_000;

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn us(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e6
}

fn shuffle(es: &mut [Entity], seed: u64) {
    let mut s = seed | 1;
    for i in (1..es.len()).rev() {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        es.swap(i, (s % (i as u64 + 1)) as usize);
    }
}

fn main() {
    let samples: usize = std::env::var("SAMPLES").ok().and_then(|v| v.parse().ok()).unwrap_or(41);
    let mut rows: Vec<(&str, Vec<f64>)> = Vec::new();

    // move 1
    let mut w = World::new();
    let es = w.spawn_many(N, |_| (A(0.0),));
    let mut t = Vec::new();
    for _ in 0..samples {
        let s = Instant::now();
        for &e in &es {
            w.insert(e, B(1.0));
        }
        for &e in &es {
            w.remove::<B>(e);
        }
        t.push(us(s));
    }
    rows.push(("move 1", t));

    // move wide
    let mut w = World::new();
    let es = w.spawn_many(N, |i| (Pos([i as f32; 3]), Vel([1.0; 3]), Mat([1.0; 16]), Hp(i as u32)));
    let mut t = Vec::new();
    for _ in 0..samples {
        let s = Instant::now();
        for &e in &es {
            w.insert(e, B(1.0));
        }
        for &e in &es {
            w.remove::<B>(e);
        }
        t.push(us(s));
    }
    assert_eq!(w.get::<Pos>(es[1234]).unwrap().0[0], 1234.0);
    assert_eq!(w.get::<Hp>(es[4321]).unwrap().0, 4321);
    rows.push(("move wide", t));

    // cmd insert
    let mut t = Vec::new();
    for _ in 0..samples {
        let mut w = World::new();
        let es = w.spawn_many(N, |_| (A(0.0),));
        let s = Instant::now();
        let mut c = Commands::new();
        for &e in &es {
            c.insert(e, B(1.0));
        }
        c.apply(&mut w);
        t.push(us(s));
    }
    rows.push(("cmd insert", t));

    // despawn order
    let mut t = Vec::new();
    for _ in 0..samples {
        let mut w = World::new();
        let es = w.spawn_many(N, |i| (Pos([i as f32; 3]), Vel([1.0; 3]), Mat([1.0; 16]), Hp(i as u32)));
        let s = Instant::now();
        for &e in &es {
            w.despawn(e);
        }
        t.push(us(s));
    }
    rows.push(("despawn order", t));

    // despawn rand / spawn / despawn string - one steady-state world
    let mut w = World::new();
    let mut es: Vec<Entity> = Vec::with_capacity(N);
    let (mut sp, mut dr, mut ds) = (Vec::new(), Vec::new(), Vec::new());
    for r in 0..samples as u64 + 3 {
        let s = Instant::now();
        for i in 0..N {
            es.push(w.spawn((Pos([i as f32; 3]), Vel([1.0; 3]))));
        }
        let t_sp = us(s);
        shuffle(&mut es, 7 + r);
        let s = Instant::now();
        for e in es.drain(..) {
            w.despawn(e);
        }
        let t_dr = us(s);
        for i in 0..N {
            es.push(w.spawn((Pos([i as f32; 3]), Name(String::from("x")))));
        }
        shuffle(&mut es, 11 + r);
        let s = Instant::now();
        for e in es.drain(..) {
            w.despawn(e);
        }
        let t_ds = us(s);
        if r >= 3 {
            sp.push(t_sp);
            dr.push(t_dr);
            ds.push(t_ds);
        }
    }
    rows.push(("despawn rand", dr));
    rows.push(("despawn string", ds));

    // despawn child
    let mut t = Vec::new();
    for _ in 0..samples {
        let mut w = World::new();
        let mut kids = Vec::with_capacity(8000);
        for p in 0..2000 {
            let parent = w.spawn((Hp(p),));
            for k in 0..4 {
                let c = w.spawn((Hp(k),));
                w.add_relation(c, ChildOf, parent);
                kids.push(c);
            }
        }
        let s = Instant::now();
        for &c in &kids {
            w.despawn(c);
        }
        t.push(us(s));
    }
    rows.push(("despawn child", t));
    rows.push(("spawn 10k", sp));

    // added 1/100k
    let mut w = World::new();
    w.spawn_many(100_000, |_| (A(0.0),));
    let mut t = Vec::new();
    let mut found = 0usize;
    for _ in 0..samples + 3 {
        let last = w.current_tick();
        w.tick();
        w.spawn((A(1.0),));
        let s = Instant::now();
        Query::<Entity, Added<A>>::new_with_tick(&w, last).for_each(|_, _| found += 1);
        t.push(us(s));
    }
    assert_eq!(found, samples + 3);
    rows.push(("added 1/100k", t.split_off(3)));

    // changed 1/100k
    let mut w = World::new();
    let es = w.spawn_many(100_000, |_| (A(0.0),));
    let mut t = Vec::new();
    let mut found = 0usize;
    for i in 0..samples + 3 {
        let last = w.current_tick();
        w.tick();
        w.get_mut::<A>(es[(i * 7919) % es.len()]).unwrap().0 += 1.0;
        let s = Instant::now();
        Query::<Entity, Changed<A>>::new_with_tick(&w, last).for_each(|_, _| found += 1);
        t.push(us(s));
    }
    assert_eq!(found, samples + 3);
    rows.push(("changed 1/100k", t.split_off(3)));

    // spawn1k+changed
    let mut w = World::new();
    w.spawn_many(10_000, |_| (A(0.0),));
    let mut t = Vec::new();
    for _ in 0..samples + 3 {
        let last = w.current_tick();
        w.tick();
        w.spawn_many(1000, |_| (A(1.0),));
        let mut n = 0usize;
        let s = Instant::now();
        Query::<Entity, Changed<A>>::new_with_tick(&w, last).for_each(|_, _| n += 1);
        t.push(us(s));
        assert_eq!(n, 1000);
    }
    rows.push(("spawn1k+changed", t.split_off(3)));

    for (name, v) in rows {
        println!("{name:<16} {:>10.2}", median(v));
    }
}
