//! Hand-rolled performance harness for the core and the scheduler.
//!
//! Sections: entity spawn paths, `has_relation`, scheduler throughput, `compile()` cost,
//! resources, events, queries, structural changes (insert / despawn / `Commands`), sequential
//! vs parallel scheduler frames, and intra-system `par_for_each`.
//!
//! Three harnesses decide what is inside the clock:
//!   * `bench_with_setup`: one-shot operations. `setup()` builds fresh state outside the clock,
//!     `f(&mut state)` is the only timed code, and the state is dropped after the clock stops.
//!   * `bench_steady`: repeatable operations on one prepared world. Warm-up runs first (query
//!     caches, rayon pool, first-touch pages), then the median of `RUNS` timed runs.
//!   * `bench_seq_par`: the same steady-state loop for a sequential and a parallel variant, each
//!     on its own freshly built world.
//!
//! Every world is built through `new_world`, which applies `ChunkConfig::from_env`, so
//! `APEX_PAR_CHUNK_SIZE` / `APEX_PAR_WAKE_NS` take effect in the numbers below.
//!
//! Run:
//!   cargo run -p apex-bench --release --example perf
//!   cargo run -p apex-bench --release --example perf -- --quick   (10k entities instead of 100k)

use std::hint::black_box;
use std::time::{Duration, Instant};

use apex_core::access_desc;
use apex_core::prelude::*;
use apex_core::world::{ChunkConfig, DEFAULT_MAX_CHUNK_SIZE};
use apex_macros::Component;
use apex_scheduler::{par_access, seq, sys, Scheduler, StageLabel};

// ── Components, resources, events ────────────────────────────────────────────

#[derive(Component, Clone, Copy)]
struct Position {
    x: f32,
    y: f32,
    z: f32,
}
#[derive(Component, Clone, Copy)]
struct Velocity {
    x: f32,
    y: f32,
    z: f32,
}
#[derive(Component, Clone, Copy)]
struct Health {
    current: f32,
    max: f32,
}
#[derive(Component, Clone, Copy)]
struct Player;
#[derive(Component, Clone, Copy)]
struct Enemy;
#[derive(Component, Clone, Copy)]
struct Temperature(f32);
#[derive(Component, Clone, Copy)]
struct Mana {
    current: f32,
    max: f32,
}

#[derive(Clone, Copy)]
struct PhysicsConfig {
    gravity: f32,
    dt: f32,
}
#[derive(Clone, Copy, Default)]
struct FrameCounter {
    count: u64,
}
#[derive(Clone, Copy)]
struct DamageEvent {
    amount: f32,
}

// ── Harness ──────────────────────────────────────────────────────────────────

const RUNS: usize = 7;
/// Frames are short (milliseconds) and noisy, so the seq/par comparison takes more samples.
const FRAME_RUNS: usize = 15;
const WARMUP_RUNS: usize = 3;
/// Frame runs warm up longer: the scheduler's cost model needs a few frames of history.
const FRAME_WARMUP_RUNS: usize = 10;

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

fn report(label: &str, elapsed: Duration, ops: u64) {
    let ns = elapsed.as_nanos() as f64;
    let ns_op = if ops > 0 { ns / ops as f64 } else { ns };
    let mops = if elapsed.as_secs_f64() > 0.0 {
        ops as f64 / elapsed.as_secs_f64() / 1e6
    } else {
        f64::INFINITY
    };
    println!("  {label:<72} {ns_op:>10.2} ns/op  {mops:>8.2} M ops/s");
}

/// One-shot operation on fresh state. `f` returns the number of operations it performed.
fn bench_with_setup<S, T, F>(label: &str, mut setup: S, mut f: F)
where
    S: FnMut() -> T,
    F: FnMut(&mut T) -> u64,
{
    {
        let mut state = setup();
        black_box(f(&mut state));
    }

    let mut times = Vec::with_capacity(RUNS);
    let mut ops = 0;
    for _ in 0..RUNS {
        let mut state = setup();
        let t0 = Instant::now();
        ops = black_box(f(&mut state));
        times.push(t0.elapsed());
        drop(state); // after the clock stopped
    }
    report(label, median(times), ops);
}

/// Repeatable operation on one prepared world, measured in steady state.
fn bench_steady<F>(label: &str, mut world: World, ops: u64, mut f: F)
where
    F: FnMut(&mut World),
{
    for _ in 0..WARMUP_RUNS {
        f(&mut world);
    }
    let mut times = Vec::with_capacity(RUNS);
    for _ in 0..RUNS {
        let t0 = Instant::now();
        f(&mut world);
        times.push(t0.elapsed());
    }
    black_box(world.entity_count());
    report(label, median(times), ops);
}

/// Median frame time of `run` on a world from `setup`, after warm-up runs.
fn frame_time<S, F>(setup: &mut S, run: &mut F) -> f64
where
    S: FnMut() -> World,
    F: FnMut(&mut World),
{
    let mut world = setup();
    for _ in 0..FRAME_WARMUP_RUNS {
        run(&mut world);
    }
    let mut times = Vec::with_capacity(FRAME_RUNS);
    for _ in 0..FRAME_RUNS {
        let t0 = Instant::now();
        run(&mut world);
        times.push(t0.elapsed());
    }
    black_box(world.entity_count());
    median(times).as_secs_f64() * 1000.0
}

fn bench_seq_par<S, FS, FP>(label: &str, mut setup: S, mut run_seq: FS, mut run_par: FP)
where
    S: FnMut() -> World,
    FS: FnMut(&mut World),
    FP: FnMut(&mut World),
{
    let seq_ms = frame_time(&mut setup, &mut run_seq);
    let par_ms = frame_time(&mut setup, &mut run_par);
    let speedup = if par_ms > 0.0 { seq_ms / par_ms } else { f64::INFINITY };
    println!("  {label:<68}  SEQ={seq_ms:.3}ms  PAR={par_ms:.3}ms  speedup={speedup:.2}x");
}

/// Two identical compiled schedulers: one driven with `run_sequential`, one with `run`.
/// `compile()` happens here, before any clock starts.
fn bench_sched_pair(label: &str, setup: impl FnMut() -> World, build: impl Fn(&mut Scheduler)) {
    let compile_one = || {
        let mut s = Scheduler::new();
        build(&mut s);
        s.compile().unwrap();
        s
    };
    let (mut seq_sched, mut par_sched) = (compile_one(), compile_one());
    bench_seq_par(
        label,
        setup,
        move |w| seq_sched.run_sequential(w),
        move |w| par_sched.run(w),
    );
}

// ── World factories ──────────────────────────────────────────────────────────

fn new_world() -> World {
    let mut world = World::new();
    world.set_chunk_config(ChunkConfig::from_env());
    world
}

fn make_world_3comp(n: usize) -> World {
    let mut world = new_world();
    world.spawn_many_silent(n, |i| {
        let f = i as f32;
        (
            Position { x: f, y: f * 0.5, z: 0.0 },
            Velocity { x: 1.0, y: 0.5, z: 0.0 },
            Health { current: 100.0, max: 100.0 },
        )
    });
    world
}

/// The world plus every entity in it; the list is gathered by a query so spawn tests do not
/// pay for it.
fn make_world_3comp_with_entities(n: usize) -> (World, Vec<Entity>) {
    let world = make_world_3comp(n);
    let mut entities = Vec::with_capacity(n);
    world.query::<&Position>().for_each(|e, _| entities.push(e));
    (world, entities)
}

fn make_world_5comp(n: usize) -> World {
    let mut world = new_world();
    world.spawn_many_silent(n, |i| {
        let f = i as f32;
        (
            Position { x: f, y: f * 0.5, z: 0.0 },
            Velocity { x: 1.0, y: 0.5, z: 0.0 },
            Health { current: 100.0, max: 100.0 },
            Temperature(20.0 + f * 0.001),
            Mana { current: 50.0, max: 100.0 },
        )
    });
    world
}

/// Three disjoint archetypes: Pos+Vel, Temp, Mana. Each heavy system owns one of them.
fn make_isolated_world(n: usize) -> World {
    let mut world = new_world();
    world.spawn_many_silent(n, |i| {
        let f = i as f32;
        (Position { x: f, y: f * 0.5, z: 0.0 }, Velocity { x: 1.0, y: 0.5, z: 0.0 })
    });
    world.spawn_many_silent(n, |i| (Temperature(20.0 + i as f32 * 0.001),));
    world.spawn_many_silent(n, |i| (Mana { current: i as f32 % 100.0, max: 100.0 },));
    world
}

// ── Systems ──────────────────────────────────────────────────────────────────

system! {
    fn move_sys(
        q: (&Velocity, &mut Position),
    ) {
        q.for_each_mut(|_, (v, mut p)| {
            p.x += v.x * 0.016;
            p.y += v.y * 0.016;
            p.z += v.z * 0.016;
        });
    }
}

system! {
    fn hp_sys(
        q: (&mut Health,),
    ) {
        q.for_each_mut(|_, (mut hp,)| {
            hp.current = hp.current.min(hp.max).max(0.0);
        });
    }
}

system! {
    fn temp_sys(
        q: (&mut Temperature,),
    ) {
        q.for_each_mut(|_, (mut t,)| {
            t.0 += (20.0 - t.0) * 0.001;
        });
    }
}

system! {
    fn mana_sys(
        q: (&mut Mana,),
    ) {
        q.for_each_mut(|_, (mut m,)| {
            m.current = (m.current + 0.2).min(m.max);
        });
    }
}

/// Body shared by the sequential and `par_for_each` variants of the heavy physics system.
#[inline(always)]
fn heavy_phys_step(v: &mut Velocity, p: &mut Position) {
    let dt = 0.016f32;
    let speed = (v.x * v.x + v.y * v.y + v.z * v.z).sqrt();
    let angle = speed.atan2(1.0);
    let drag = angle.cos() * 0.99;
    v.x = v.x * drag + angle.sin() * 0.001;
    v.y = v.y * drag - 9.8 * dt;
    v.z *= drag;
    p.x += v.x * dt;
    p.y += v.y * dt;
    p.z += v.z * dt;
    if p.y < 0.0 {
        p.y = 0.0;
        v.y = v.y.abs() * 0.8;
    }
}

#[inline(always)]
fn heavy_temp_step(t: &mut Temperature) {
    let ambient = 20.0f32;
    let diff = t.0 - ambient;
    let rate = (diff * 0.1).tanh() * 0.05;
    t.0 -= rate;
    t.0 = t.0.clamp(ambient - diff.abs().sqrt(), ambient + diff.abs().sqrt());
}

#[inline(always)]
fn heavy_mana_step(m: &mut Mana) {
    let ratio = m.current / m.max;
    let regen = (1.0 - ratio).sqrt() * 0.5;
    m.current = (m.current + regen).min(m.max);
    if ratio > 0.9 {
        m.current *= 1.0 - (ratio - 0.9).powi(2) * 0.01;
    }
}

system! {
    fn heavy_phys_sys(
        q: (&mut Velocity, &mut Position),
    ) {
        q.for_each_mut(|_, (mut v, mut p)| heavy_phys_step(&mut v, &mut p));
    }
}

system! {
    fn heavy_temp_sys(
        q: (&mut Temperature,),
    ) {
        q.for_each_mut(|_, (mut t,)| heavy_temp_step(&mut t));
    }
}

system! {
    fn heavy_mana_sys(
        q: (&mut Mana,),
    ) {
        q.for_each_mut(|_, (mut m,)| heavy_mana_step(&mut m));
    }
}

// ── 1. Spawn paths ───────────────────────────────────────────────────────────

fn bench_batch_allocator(n: usize) {
    let count = n * 1000;
    println!("-- Spawn paths ({n}k entities) --");

    bench_with_setup(
        &format!("spawn loop             ({n}k) [baseline]"),
        new_world,
        |world| {
            for i in 0..count {
                let f = i as f32;
                world.spawn((
                    Position { x: f, y: f * 0.5, z: 0.0 },
                    Velocity { x: 1.0, y: 0.5, z: 0.0 },
                    Health { current: 100.0, max: 100.0 },
                ));
            }
            black_box(world.entity_count());
            count as u64
        },
    );

    // The returned Vec is kept in the state so its drop is outside the clock.
    bench_with_setup(
        &format!("spawn_many             ({n}k) [batch + collect]"),
        || (new_world(), Vec::<Entity>::new()),
        |(world, kept)| {
            *kept = world.spawn_many(count, |i| {
                let f = i as f32;
                (
                    Position { x: f, y: f * 0.5, z: 0.0 },
                    Velocity { x: 1.0, y: 0.5, z: 0.0 },
                    Health { current: 100.0, max: 100.0 },
                )
            });
            black_box(kept.len());
            kept.len() as u64
        },
    );

    bench_with_setup(
        &format!("spawn_many_silent      ({n}k) [batch, no collect]"),
        new_world,
        |world| {
            world.spawn_many_silent(count, |i| {
                let f = i as f32;
                (
                    Position { x: f, y: f * 0.5, z: 0.0 },
                    Velocity { x: 1.0, y: 0.5, z: 0.0 },
                    Health { current: 100.0, max: 100.0 },
                )
            });
            black_box(world.entity_count());
            count as u64
        },
    );

    bench_with_setup(
        &format!("spawn_many_silent 1comp ({n}k)"),
        new_world,
        |world| {
            world.spawn_many_silent(count, |i| (Position { x: i as f32, y: 0.0, z: 0.0 },));
            black_box(world.entity_count());
            count as u64
        },
    );

    bench_with_setup(
        &format!("spawn_many_silent 4comp ({n}k)"),
        new_world,
        |world| {
            world.spawn_many_silent(count, |i| {
                let f = i as f32;
                (
                    Position { x: f, y: 0.0, z: 0.0 },
                    Velocity { x: 1.0, y: 0.0, z: 0.0 },
                    Health { current: 100.0, max: 100.0 },
                    Temperature(20.0),
                )
            });
            black_box(world.entity_count());
            count as u64
        },
    );

    bench_with_setup(
        &format!("spawn_many_silent zero-sized component ({n}k)"),
        new_world,
        |world| {
            world.spawn_many_silent(count, |_| (Player,));
            black_box(world.entity_count());
            count as u64
        },
    );
}

// ── 2. has_relation ──────────────────────────────────────────────────────────

fn bench_has_relation(n: usize) {
    const CHILDREN_PER_PARENT: usize = 8;
    let parent_count = n * 100;
    let checks = parent_count * CHILDREN_PER_PARENT;
    println!("\n-- has_relation ({checks} checks) --");

    // (child, its parent, a different parent), every child of every parent.
    let build = || {
        let mut world = new_world();
        let parents: Vec<Entity> = (0..parent_count)
            .map(|i| world.spawn((Position { x: i as f32, y: 0.0, z: 0.0 },)))
            .collect();
        let mut triples = Vec::with_capacity(checks);
        for (k, &parent) in parents.iter().enumerate() {
            let wrong = parents[(k + 1) % parents.len()];
            for j in 0..CHILDREN_PER_PARENT {
                let child = world.spawn((Position { x: j as f32, y: 0.0, z: 0.0 },));
                world.add_relation(child, ChildOf, parent);
                triples.push((child, parent, wrong));
            }
        }
        (world, triples)
    };

    bench_with_setup(&format!("has_relation TRUE  ({checks})"), build, |(world, triples)| {
        let mut found = 0usize;
        for &(child, parent, _) in triples.iter() {
            if world.has_relation(child, ChildOf, parent) {
                found += 1;
            }
        }
        assert_eq!(found, triples.len(), "every (child, parent) pair must hold");
        black_box(found);
        triples.len() as u64
    });

    bench_with_setup(
        &format!("has_relation FALSE ({checks}, wrong parent)"),
        build,
        |(world, triples)| {
            let mut found = 0usize;
            for &(child, _, wrong) in triples.iter() {
                if world.has_relation(child, ChildOf, wrong) {
                    found += 1;
                }
            }
            assert_eq!(found, 0, "no (child, wrong parent) pair may hold");
            black_box(found);
            triples.len() as u64
        },
    );
}

// ── 3. Scheduler throughput ──────────────────────────────────────────────────

fn bench_scheduler_throughput(n: usize) {
    let count = n * 1000;
    println!("\n-- Scheduler throughput ({n}k entities), run_sequential() only --");
    println!("  world prepared and scheduler compiled outside the clock; steady state");

    let run_only = |mut sched: Scheduler| {
        sched.compile().unwrap();
        move |w: &mut World| sched.run_sequential(w)
    };

    {
        let mut s = Scheduler::new();
        s.add_systems(StageLabel::Update, sys("move", move_sys));
        bench_steady(
            &format!("1 AutoSystem                ({n}k)"),
            make_world_3comp(count),
            count as u64,
            run_only(s),
        );
    }

    {
        let mut s = Scheduler::new();
        s.add_systems(StageLabel::Update, sys("move", move_sys));
        s.add_systems(StageLabel::Update, sys("hp", hp_sys));
        s.compile().unwrap();
        assert_eq!(s.stages().unwrap().len(), 1, "no conflicts: one stage");
        bench_steady(
            &format!("2 AutoSystem no-conflict    ({n}k, 1 stage)"),
            make_world_3comp(count),
            count as u64,
            run_only(s),
        );
    }

    {
        let mut s = Scheduler::new();
        s.add_systems(
            StageLabel::Update,
            par_access("physics", access_desc!(read<PhysicsConfig>, write<Position>), |ctx| {
                let dt = ctx.resource::<PhysicsConfig>().dt;
                // SAFETY: declared by this system; nothing else borrows it here.
                unsafe { ctx.query_unchecked::<&mut Position>() }.for_each_mut(|_, mut pos| {
                    pos.x += dt;
                });
            }),
        );
        let mut world = make_world_3comp(count);
        world.insert_resource(PhysicsConfig { gravity: 9.8, dt: 0.016 });
        bench_steady(
            &format!("par_access system + resource ({n}k)"),
            world,
            count as u64,
            run_only(s),
        );
    }

    {
        let mut s = Scheduler::new();
        s.add_systems(
            StageLabel::Update,
            seq("move", |world: &mut World| {
                Query::<(&Velocity, &mut Position)>::new_mut(world).for_each_mut(|_, (v, mut p)| {
                    p.x += v.x;
                    p.y += v.y;
                });
            }),
        );
        bench_steady(
            &format!("1 sequential (&mut World) system ({n}k)"),
            make_world_3comp(count),
            count as u64,
            run_only(s),
        );
    }

    {
        let mut s = Scheduler::new();
        s.add_systems(StageLabel::Update, sys("physics", move_sys));
        s.add_systems(StageLabel::Update, sys("hp_clamp", hp_sys));
        s.add_systems(StageLabel::Update, seq("commands", |_w: &mut World| {}));
        s.add_systems(StageLabel::Update, sys("ai", move_sys));
        s.compile().unwrap();
        println!("  Mixed pipeline plan:\n{}", s.debug_plan());
    }
}

// ── 4. compile() cost ────────────────────────────────────────────────────────

struct WritePositionSys;
impl AutoSystem for WritePositionSys {
    type Query = &'static mut Position;
    type Resources = ();
    type Events = ();
    fn run(&mut self, _: SystemContext<'_>) {}
}

struct WriteVelocitySys;
impl AutoSystem for WriteVelocitySys {
    type Query = &'static mut Velocity;
    type Resources = ();
    type Events = ();
    fn run(&mut self, _: SystemContext<'_>) {}
}

/// A scheduler with `count` systems added and NOT compiled. System `i` writes `Position` when
/// `pick(i)` holds and `Velocity` otherwise; systems writing the same component conflict.
fn scheduler_with(count: usize, pick: impl Fn(usize) -> bool) -> Scheduler {
    let mut sched = Scheduler::new();
    for i in 0..count {
        if pick(i) {
            sched.add_systems(StageLabel::Update, sys(format!("s{i}"), WritePositionSys));
        } else {
            sched.add_systems(StageLabel::Update, sys(format!("s{i}"), WriteVelocitySys));
        }
    }
    sched
}

fn bench_compile_overhead() {
    println!("\n-- Scheduler compile() cost --");
    println!("  A-B: systems are added in setup, only compile() is timed");

    println!("  --- A. two component sets, alternating ---");
    for &n_sys in &[1usize, 5, 10, 20, 50] {
        bench_with_setup(
            &format!("compile() {n_sys:>2} systems (Pos / Vel alternating)"),
            || scheduler_with(n_sys, |i| i % 2 == 0),
            |sched| {
                sched.compile().unwrap();
                black_box(sched.stages().unwrap().len());
                1
            },
        );
    }

    println!("\n  --- B. maximum conflicts (all write Position) ---");
    for &n_sys in &[2usize, 5, 10, 20] {
        bench_with_setup(
            &format!("compile() {n_sys:>2} systems (all &mut Position)"),
            || scheduler_with(n_sys, |_| true),
            |sched| {
                sched.compile().unwrap();
                assert_eq!(sched.stages().unwrap().len(), n_sys);
                1
            },
        );
    }

    println!();
    bench_with_setup(
        "compile() 10 systems: 5 par + 5 sequential",
        || {
            let mut sched = Scheduler::new();
            for i in 0..5 {
                sched.add_systems(StageLabel::Update, sys(format!("p{i}"), WriteVelocitySys));
            }
            for i in 0..5 {
                sched.add_systems(StageLabel::Update, seq(format!("s{i}"), |_w: &mut World| {}));
            }
            sched
        },
        |sched| {
            sched.compile().unwrap();
            black_box(sched.stages().unwrap().len());
            1
        },
    );

    println!("\n  --- C. batch vs incremental (timed: Scheduler::new + add + compile) ---");
    println!("  batch = N adds then 1 compile(); incremental = N x (add, compile())");
    for &n_sys in &[10usize, 20] {
        bench_with_setup(
            &format!("batch:       {n_sys} adds + 1 compile()"),
            || (),
            |()| {
                let mut sched = Scheduler::new();
                for i in 0..n_sys {
                    sched.add_systems(StageLabel::Update, sys(format!("s{i}"), WriteVelocitySys));
                }
                sched.compile().unwrap();
                black_box(sched.stages().unwrap().len());
                1
            },
        );
        bench_with_setup(
            &format!("incremental: {n_sys} adds + {n_sys} compile()"),
            || (),
            |()| {
                let mut sched = Scheduler::new();
                for i in 0..n_sys {
                    sched.add_systems(StageLabel::Update, sys(format!("s{i}"), WriteVelocitySys));
                    sched.compile().unwrap();
                }
                black_box(sched.stages().unwrap().len());
                1
            },
        );
        println!();
    }

    println!("  --- D. idempotency: second compile() on an unchanged graph ---");
    for &n_sys in &[5usize, 10, 20] {
        bench_with_setup(
            &format!("2nd compile() (graph unchanged, N={n_sys})"),
            || {
                let mut sched = scheduler_with(n_sys, |_| false);
                sched.compile().unwrap();
                sched
            },
            |sched| {
                // one call is below the clock's resolution: repeat, report per call
                for _ in 0..1000 {
                    black_box(&mut *sched).compile().unwrap();
                }
                black_box(sched.stages().unwrap().len());
                1000
            },
        );
    }

    println!("\n  --- E. recompile after a change (timed: the change + compile()) ---");
    bench_with_setup(
        "add 1 system, recompile (N=10 -> 11)",
        || {
            let mut sched = scheduler_with(10, |_| false);
            sched.compile().unwrap();
            sched
        },
        |sched| {
            sched.add_systems(StageLabel::Update, sys("s_new", WriteVelocitySys));
            sched.compile().unwrap();
            black_box(sched.stages().unwrap().len());
            1
        },
    );

    bench_with_setup(
        "after() ordering edge, recompile (N=5)",
        || {
            let mut sched = Scheduler::new();
            sched.add_systems(
                StageLabel::Update,
                (sys("sa", WriteVelocitySys), sys("sb", WriteVelocitySys)),
            );
            for i in 2..5 {
                sched.add_systems(StageLabel::Update, sys(format!("s{i}"), WriteVelocitySys));
            }
            sched.compile().unwrap();
            sched
        },
        |sched| {
            sched.after("sb", "sa").unwrap();
            sched.compile().unwrap();
            black_box(sched.stages().unwrap().len());
            1
        },
    );
}

// ── 5. Resources ─────────────────────────────────────────────────────────────

fn bench_resources(n: usize) {
    let count = n * 1000;
    println!("\n-- Resources ({n}k operations) --");

    let with_config = || {
        let mut w = new_world();
        w.insert_resource(PhysicsConfig { gravity: 9.8, dt: 0.016 });
        w
    };

    // `black_box(&*world)` hides the world from the optimizer each iteration, so the lookup
    // cannot be hoisted out of the loop.
    bench_with_setup(&format!("resource::<T>() read      ({n}k)"), with_config, |world| {
        let mut sum = 0.0f64;
        for _ in 0..count {
            sum += black_box(&*world).resource::<PhysicsConfig>().gravity as f64;
        }
        black_box(sum);
        count as u64
    });

    bench_with_setup(
        &format!("resource_mut::<T>() write ({n}k)"),
        || {
            let mut w = new_world();
            w.insert_resource(FrameCounter::default());
            w
        },
        |world| {
            for i in 0..count {
                // read-modify-write: not a dead store the optimizer could collapse
                world.resource_mut::<FrameCounter>().count += black_box(i as u64);
            }
            black_box(world.resource::<FrameCounter>().count);
            count as u64
        },
    );

    bench_with_setup(&format!("has_resource::<T>()       ({n}k)"), with_config, |world| {
        let mut found = 0u64;
        for _ in 0..count {
            if black_box(&*world).has_resource::<PhysicsConfig>() {
                found += 1;
            }
        }
        assert_eq!(found, count as u64);
        black_box(found);
        count as u64
    });
}

// ── 6. Events ────────────────────────────────────────────────────────────────

fn bench_events(n: usize) {
    let count = n * 1000;
    println!("\n-- Events ({n}k events) --");

    bench_with_setup(
        &format!("send -> tick -> flush -> iter ({n}k)"),
        || {
            let mut w = new_world();
            w.add_event::<DamageEvent>();
            w
        },
        |world| {
            let cursor = world.events_mut::<DamageEvent>().add_reader();
            for _ in 0..count {
                world.send_event(DamageEvent { amount: 10.0 });
            }
            world.tick();
            world.flush_all_events();
            let mut read = 0usize;
            let mut sum = 0.0f32;
            for ev in world.events::<DamageEvent>().iter(&cursor) {
                sum += ev.amount;
                read += 1;
            }
            assert_eq!(read, count, "the reader must see every event sent");
            black_box(sum);
            count as u64
        },
    );
}

// ── 7. Query ─────────────────────────────────────────────────────────────────

fn bench_query(n: usize) {
    let count = n * 1000;
    println!("\n-- Query ({n}k entities), steady state --");

    bench_steady(
        &format!("Query::new + for_each              ({n}k)"),
        make_world_3comp(count),
        count as u64,
        |world| {
            let mut sum = 0.0f32;
            Query::<&Position>::new(world).for_each(|_, p| sum += p.x);
            black_box(sum);
        },
    );

    bench_steady(
        &format!("world.query (cached) + for_each    ({n}k)"),
        make_world_3comp(count),
        count as u64,
        |world| {
            let mut sum = 0.0f32;
            world.query::<&Position>().for_each(|_, p| sum += p.x);
            black_box(sum);
        },
    );

    bench_steady(
        &format!("Query<(&Vel, &mut Pos)> for_each_mut ({n}k)"),
        make_world_3comp(count),
        count as u64,
        |world| {
            Query::<(&Velocity, &mut Position)>::new_mut(world).for_each_mut(|_, (v, mut p)| {
                p.x += v.x;
                p.y += v.y;
            });
        },
    );

    // `Player` entities have no `Position`, so (&Position, With<Player>) matches nothing. The
    // timed work is the archetype walk, which is far below the clock's resolution for one
    // query, so each run builds and runs the query 1000 times; ns/op is per query.
    let mut world = make_world_3comp(count);
    for _ in 0..100 {
        world.spawn((Player,));
    }
    bench_steady(
        &format!("Query<(&Pos, With<Player>)> 0 results ({n}k entities, per query)"),
        world,
        1000,
        |world| {
            let mut c = 0u64;
            for _ in 0..1000 {
                Query::<(&Position, With<Player>)>::new(black_box(&*world))
                    .for_each(|_, _| c += 1);
            }
            assert_eq!(c, 0);
            black_box(c);
        },
    );
}

// ── 8. Structural changes ────────────────────────────────────────────────────

fn bench_structural(n: usize) {
    let count = n * 1000;
    println!("\n-- Structural changes ({n}k entities) --");

    bench_with_setup(
        &format!("insert component  ({n}k) [archetype transition per entity]"),
        || {
            let mut world = new_world();
            let entities: Vec<Entity> = (0..count)
                .map(|i| {
                    world.spawn((
                        Position { x: i as f32, y: 0.0, z: 0.0 },
                        Velocity { x: 1.0, y: 0.0, z: 0.0 },
                    ))
                })
                .collect();
            (world, entities)
        },
        |(world, entities)| {
            for &e in entities.iter() {
                world.insert(e, Temperature(1.0));
            }
            black_box(world.entity_count());
            entities.len() as u64
        },
    );

    bench_with_setup(
        &format!("despawn           ({n}k)"),
        || make_world_3comp_with_entities(count),
        |(world, entities)| {
            for &e in entities.iter() {
                world.despawn(e);
            }
            assert_eq!(world.entity_count(), 0);
            count as u64
        },
    );

    bench_with_setup(
        &format!("Commands::despawn + apply ({n}k), apply only"),
        || {
            let (world, entities) = make_world_3comp_with_entities(count);
            let mut cmds = Commands::with_capacity(count);
            for &e in &entities {
                cmds.despawn(e);
            }
            (world, cmds)
        },
        |(world, cmds)| {
            cmds.apply(world);
            assert_eq!(world.entity_count(), 0);
            count as u64
        },
    );
}

// ── 9. Parallel scheduler ────────────────────────────────────────────────────

/// Declares a component `$comp` and a system `$sys` that writes only it.
macro_rules! solo_system {
    ($comp:ident, $sys:ident) => {
        #[derive(Component, Clone, Copy)]
        struct $comp(f32);

        system! {
            fn $sys(
                q: (&mut $comp,),
            ) {
                q.for_each_mut(|_, (mut c,)| {
                    c.0 = (c.0 * 1.01 + 0.5).sin();
                });
            }
        }
    };
}

solo_system!(C0, solo_sys_0);
solo_system!(C1, solo_sys_1);
solo_system!(C2, solo_sys_2);
solo_system!(C3, solo_sys_3);
solo_system!(C4, solo_sys_4);
solo_system!(C5, solo_sys_5);
solo_system!(C6, solo_sys_6);
solo_system!(C7, solo_sys_7);
solo_system!(C8, solo_sys_8);
solo_system!(C9, solo_sys_9);
solo_system!(C10, solo_sys_10);
solo_system!(C11, solo_sys_11);

/// Adds the first `count` of the twelve single-component systems.
fn add_solo_systems(s: &mut Scheduler, count: usize) {
    macro_rules! add {
        ($($i:literal => $f:ident),* $(,)?) => {
            $( if count > $i { s.add_systems(StageLabel::Update, sys(concat!("s", $i), $f)); } )*
        };
    }
    add!(0 => solo_sys_0, 1 => solo_sys_1, 2 => solo_sys_2, 3 => solo_sys_3,
         4 => solo_sys_4, 5 => solo_sys_5, 6 => solo_sys_6, 7 => solo_sys_7,
         8 => solo_sys_8, 9 => solo_sys_9, 10 => solo_sys_10, 11 => solo_sys_11);
}

/// Twelve archetypes with one component each, `n` entities apiece.
fn make_12arch_world(n: usize) -> World {
    let mut world = new_world();
    world.spawn_many_silent(n, |i| (C0(i as f32),));
    world.spawn_many_silent(n, |i| (C1(i as f32),));
    world.spawn_many_silent(n, |i| (C2(i as f32),));
    world.spawn_many_silent(n, |i| (C3(i as f32),));
    world.spawn_many_silent(n, |i| (C4(i as f32),));
    world.spawn_many_silent(n, |i| (C5(i as f32),));
    world.spawn_many_silent(n, |i| (C6(i as f32),));
    world.spawn_many_silent(n, |i| (C7(i as f32),));
    world.spawn_many_silent(n, |i| (C8(i as f32),));
    world.spawn_many_silent(n, |i| (C9(i as f32),));
    world.spawn_many_silent(n, |i| (C10(i as f32),));
    world.spawn_many_silent(n, |i| (C11(i as f32),));
    world
}

/// Heavy systems that parallelize inside the system through `par_for_each_mut`.
struct HeavyPhysParSys;
impl AutoSystem for HeavyPhysParSys {
    type Query = (&'static mut Velocity, &'static mut Position);
    type Resources = ();
    type Events = ();
    fn run(&mut self, ctx: SystemContext<'_>) {
        // SAFETY: declared by this system; nothing else borrows it here.
        unsafe { ctx.query_unchecked::<(&mut Velocity, &mut Position)>() }
            .par_for_each_mut(|_, (mut v, mut p)| heavy_phys_step(&mut v, &mut p));
    }
}

struct HeavyTempParSys;
impl AutoSystem for HeavyTempParSys {
    type Query = &'static mut Temperature;
    type Resources = ();
    type Events = ();
    fn run(&mut self, ctx: SystemContext<'_>) {
        // SAFETY: declared by this system; nothing else borrows it here.
        unsafe { ctx.query_unchecked::<&mut Temperature>() }
            .par_for_each_mut(|_, mut t| heavy_temp_step(&mut t));
    }
}

struct HeavyManaParSys;
impl AutoSystem for HeavyManaParSys {
    type Query = &'static mut Mana;
    type Resources = ();
    type Events = ();
    fn run(&mut self, ctx: SystemContext<'_>) {
        // SAFETY: declared by this system; nothing else borrows it here.
        unsafe { ctx.query_unchecked::<&mut Mana>() }
            .par_for_each_mut(|_, mut m| heavy_mana_step(&mut m));
    }
}

fn bench_parallel_scheduler(n: usize) {
    let count = n * 1000;
    println!(
        "\n-- Parallel scheduler, frame time (rayon threads: {}) --",
        rayon::current_num_threads()
    );
    println!("  frame = one sched.run() / run_sequential(); steady state, compile() outside the clock");

    println!("\n  --- Light workload (memory-bound) ---");
    bench_sched_pair(
        &format!("2 light systems ({n}k)  Move+Hp"),
        || make_world_5comp(count),
        |s| {
            s.add_systems(StageLabel::Update, sys("move", move_sys));
            s.add_systems(StageLabel::Update, sys("hp", hp_sys));
        },
    );
    bench_sched_pair(
        &format!("4 light systems ({n}k)  Move+Hp+Temp+Mana  [1 stage]"),
        || make_world_5comp(count),
        |s| {
            s.add_systems(StageLabel::Update, sys("move", move_sys));
            s.add_systems(StageLabel::Update, sys("hp", hp_sys));
            s.add_systems(StageLabel::Update, sys("temp", temp_sys));
            s.add_systems(StageLabel::Update, sys("mana", mana_sys));
        },
    );

    // Each heavy system owns its own archetype: no shared cache lines between systems.
    println!("\n  --- Heavy workload (CPU-bound, ISOLATED archetypes) ---");
    println!("  Pos+Vel -> heavy_phys | Temp -> heavy_temp | Mana -> heavy_mana");
    bench_sched_pair(
        &format!("2 CPU-bound, isolated archetypes ({n}k each)"),
        || make_isolated_world(count),
        |s| {
            s.add_systems(StageLabel::Update, sys("phys", heavy_phys_sys));
            s.add_systems(StageLabel::Update, sys("temp", heavy_temp_sys));
        },
    );
    bench_sched_pair(
        &format!("3 CPU-bound, isolated archetypes ({n}k each)"),
        || make_isolated_world(count),
        |s| {
            s.add_systems(StageLabel::Update, sys("phys", heavy_phys_sys));
            s.add_systems(StageLabel::Update, sys("temp", heavy_temp_sys));
            s.add_systems(StageLabel::Update, sys("mana", heavy_mana_sys));
        },
    );

    // The same systems on one shared archetype: the gap to the isolated runs is the cost of
    // sharing the archetype's memory.
    println!("\n  --- Heavy workload (CPU-bound, SHARED archetype, for comparison) ---");
    bench_sched_pair(
        &format!("2 CPU-bound, shared archetype Pos+Vel+Temp+Mana ({n}k)"),
        || make_world_5comp(count),
        |s| {
            s.add_systems(StageLabel::Update, sys("phys", heavy_phys_sys));
            s.add_systems(StageLabel::Update, sys("temp", heavy_temp_sys));
        },
    );
    bench_sched_pair(
        &format!("3 CPU-bound, shared archetype Pos+Vel+Temp+Mana ({n}k)"),
        || make_world_5comp(count),
        |s| {
            s.add_systems(StageLabel::Update, sys("phys", heavy_phys_sys));
            s.add_systems(StageLabel::Update, sys("temp", heavy_temp_sys));
            s.add_systems(StageLabel::Update, sys("mana", heavy_mana_sys));
        },
    );

    // Does intra-system `par_for_each` add anything when whole systems already run in parallel?
    println!("\n  --- for_each vs par_for_each inside systems (inter-system parallelism on) ---");
    bench_sched_pair(
        &format!("[for_each]     2 CPU-bound, isolated archetypes ({n}k each)"),
        || make_isolated_world(count),
        |s| {
            s.add_systems(StageLabel::Update, sys("phys", heavy_phys_sys));
            s.add_systems(StageLabel::Update, sys("temp", heavy_temp_sys));
        },
    );
    bench_sched_pair(
        &format!("[par_for_each] 2 CPU-bound, isolated archetypes ({n}k each)"),
        || make_isolated_world(count),
        |s| {
            s.add_systems(StageLabel::Update, sys("phys", HeavyPhysParSys).par_for_each_used());
            s.add_systems(StageLabel::Update, sys("temp", HeavyTempParSys).par_for_each_used());
        },
    );
    bench_sched_pair(
        &format!("[for_each]     3 CPU-bound, isolated archetypes ({n}k each)"),
        || make_isolated_world(count),
        |s| {
            s.add_systems(StageLabel::Update, sys("phys", heavy_phys_sys));
            s.add_systems(StageLabel::Update, sys("temp", heavy_temp_sys));
            s.add_systems(StageLabel::Update, sys("mana", heavy_mana_sys));
        },
    );
    bench_sched_pair(
        &format!("[par_for_each] 3 CPU-bound, isolated archetypes ({n}k each)"),
        || make_isolated_world(count),
        |s| {
            s.add_systems(StageLabel::Update, sys("phys", HeavyPhysParSys).par_for_each_used());
            s.add_systems(StageLabel::Update, sys("temp", HeavyTempParSys).par_for_each_used());
            s.add_systems(StageLabel::Update, sys("mana", HeavyManaParSys).par_for_each_used());
        },
    );

    // N systems, each writing its own component on its own archetype: the best case for
    // inter-system parallelism. A speedup far below the thread count points at the scheduler,
    // not at data contention.
    println!("\n  --- Maximum inter-system parallelism: N systems x 1 component ---");
    for &systems in &[2usize, 4, 8, 12] {
        bench_sched_pair(
            &format!("{systems:>2} solo systems, {systems:>2} archetypes ({n}k each)"),
            || make_12arch_world(count),
            |s| add_solo_systems(s, systems),
        );
    }

    println!("\n  --- Pipeline with a sequential barrier ---");
    bench_sched_pair(
        &format!("[Move+Hp] -> barrier -> [Move2+Hp2] ({n}k)"),
        || make_world_5comp(count),
        |s| {
            s.add_systems(StageLabel::Update, sys("p1", move_sys));
            s.add_systems(StageLabel::Update, sys("h1", hp_sys));
            s.add_systems(StageLabel::Update, seq("barrier", |_: &mut World| {}));
            s.add_systems(StageLabel::Update, sys("p2", move_sys));
            s.add_systems(StageLabel::Update, sys("h2", hp_sys));
        },
    );

    {
        let mut sched = Scheduler::new();
        sched.add_systems(StageLabel::Update, sys("move", move_sys));
        sched.add_systems(StageLabel::Update, sys("hp", hp_sys));
        sched.add_systems(StageLabel::Update, sys("temp", temp_sys));
        sched.add_systems(StageLabel::Update, sys("mana", mana_sys));
        sched.add_systems(StageLabel::Update, seq("commands", |_w: &mut World| {}));
        sched.add_systems(StageLabel::Update, sys("move2", move_sys));
        sched.add_systems(StageLabel::Update, sys("hp2", hp_sys));
        sched.compile_with_world(&make_world_5comp(100)).unwrap();
        println!("\n  Pipeline plan:\n{}", sched.debug_plan());
    }
}

// ── 10. Intra-system parallelism ─────────────────────────────────────────────

/// A system whose body is either sequential (`for_each_mut`) or parallel (`par_for_each_mut`).
struct LightSys {
    parallel: bool,
}
impl AutoSystem for LightSys {
    type Query = (&'static Velocity, &'static mut Position);
    type Resources = ();
    type Events = ();
    fn run(&mut self, ctx: SystemContext<'_>) {
        let step = |v: &Velocity, p: &mut Position| {
            p.x += v.x * 0.016;
            p.y += v.y * 0.016;
            let len = (p.x * p.x + p.y * p.y).sqrt();
            if len > 10000.0 {
                p.x /= len;
                p.y /= len;
            }
        };
        // SAFETY: declared by this system; nothing else borrows it here.
        let mut q = unsafe { ctx.query_unchecked::<(&Velocity, &mut Position)>() };
        if self.parallel {
            q.par_for_each_mut(|_, (v, mut p)| step(v, &mut p));
        } else {
            q.for_each_mut(|_, (v, mut p)| step(v, &mut p));
        }
    }
}

struct HeavySys {
    parallel: bool,
}
impl AutoSystem for HeavySys {
    type Query = (&'static Velocity, &'static mut Position);
    type Resources = ();
    type Events = ();
    fn run(&mut self, ctx: SystemContext<'_>) {
        let step = |v: &Velocity, p: &mut Position| {
            let dt = 0.016f32;
            let speed = (v.x * v.x + v.y * v.y + v.z * v.z).sqrt();
            let angle = speed.atan2(1.0);
            let drag = angle.cos() * 0.99;
            p.x += v.x * drag * dt;
            p.y += v.y * drag * dt - 9.8 * dt * dt * 0.5;
            p.z += v.z * drag * dt;
        };
        // SAFETY: declared by this system; nothing else borrows it here.
        let mut q = unsafe { ctx.query_unchecked::<(&Velocity, &mut Position)>() };
        if self.parallel {
            q.par_for_each_mut(|_, (v, mut p)| step(v, &mut p));
        } else {
            q.for_each_mut(|_, (v, mut p)| step(v, &mut p));
        }
    }
}

fn bench_intra_system_parallel(n: usize) {
    println!("\n-- Intra-system parallelism: for_each vs par_for_each --");
    println!("  rayon threads: {}", rayon::current_num_threads());
    println!("  both variants run through run_sequential(); parallelism is inside the system");

    let make_multiarch = || {
        let quarter = n * 250;
        let mut world = new_world();
        world.spawn_many_silent(quarter, |i| {
            let f = i as f32;
            (
                Position { x: f, y: f * 0.5, z: 0.0 },
                Velocity { x: 1.0, y: 0.5, z: 0.0 },
                Health { current: 100.0, max: 100.0 },
            )
        });
        world.spawn_many_silent(quarter, |i| {
            let f = i as f32;
            (
                Position { x: f + 1000.0, y: f * 0.3, z: 0.0 },
                Velocity { x: 0.5, y: 1.0, z: 0.0 },
                Temperature(1.0 + (i % 10) as f32 * 0.1),
            )
        });
        world.spawn_many_silent(quarter, |i| {
            let f = i as f32;
            (
                Position { x: f * 2.0, y: f * 0.7, z: 0.0 },
                Velocity { x: 0.3, y: 0.8, z: 0.0 },
                Player,
            )
        });
        world.spawn_many_silent(quarter, |i| {
            let f = i as f32;
            (
                Position { x: f * 1.5, y: f * 0.2, z: 0.0 },
                Velocity { x: 0.8, y: 0.2, z: 0.0 },
                Enemy,
            )
        });
        world
    };

    // Built and compiled once per variant, before any clock starts.
    let one_system_sched = |system| {
        let mut s = Scheduler::new();
        s.add_systems(StageLabel::Update, system);
        s.compile().unwrap();
        s
    };

    println!("  --- Light workload (memory-bound) ---");
    let mut light_seq = one_system_sched(sys("seq", LightSys { parallel: false }));
    let mut light_par = one_system_sched(sys("par", LightSys { parallel: true }));
    bench_seq_par(
        &format!("for_each vs par_for_each ({n}k, 4 archetypes, sqrt)"),
        make_multiarch,
        move |w| light_seq.run_sequential(w),
        move |w| light_par.run_sequential(w),
    );

    println!("  --- Heavy workload (CPU-bound: atan2 + cos) ---");
    let mut heavy_seq = one_system_sched(sys("seq", HeavySys { parallel: false }));
    let mut heavy_par = one_system_sched(sys("par", HeavySys { parallel: true }));
    bench_seq_par(
        &format!("for_each vs par_for_each ({n}k, 4 archetypes, atan2+cos)"),
        make_multiarch,
        move |w| heavy_seq.run_sequential(w),
        move |w| heavy_par.run_sequential(w),
    );

    println!("  Parallel pays off when CPU-bound and entity count >> max_chunk_size.");
}

// ── main ─────────────────────────────────────────────────────────────────────

fn main() {
    let quick = std::env::args().any(|a| a == "--quick");
    // n thousand entities in most tests
    let n: usize = if quick { 10 } else { 100 };

    println!("=== Apex ECS performance harness ===");
    println!(
        "Build: {}",
        if cfg!(debug_assertions) { "DEBUG (run with --release)" } else { "release" }
    );
    println!("Rayon threads: {}", rayon::current_num_threads());
    let cfg = ChunkConfig::from_env();
    if cfg.max_chunk_size == DEFAULT_MAX_CHUNK_SIZE {
        println!(
            "max_chunk_size: default ({DEFAULT_MAX_CHUNK_SIZE}); set APEX_PAR_CHUNK_SIZE to override"
        );
    } else {
        println!("max_chunk_size: {} (from APEX_PAR_CHUNK_SIZE)", cfg.max_chunk_size);
    }
    println!("par_wake_ns_per_worker: {}", cfg.par_wake_ns_per_worker);
    println!("Entities: {n}k per test{}", if quick { " (--quick)" } else { "" });
    println!();

    // Spin the rayon pool up before the first parallel measurement; a cold pool inflates
    // whichever PAR number happens to come first.
    {
        use rayon::prelude::*;
        black_box((0..1u64 << 24).into_par_iter().map(|x| x ^ 5).sum::<u64>());
    }

    bench_batch_allocator(n);
    bench_has_relation(n);
    bench_scheduler_throughput(n);
    bench_compile_overhead();
    bench_resources(n);
    bench_events(n);
    bench_query(n);
    bench_structural(n);
    bench_parallel_scheduler(n);
    bench_intra_system_parallel(n);

    println!("\n-- Methodology --");
    println!("  one-shot tests: setup outside the clock, state dropped after it, median of {RUNS}, 1 warm-up");
    println!("  steady tests: {WARMUP_RUNS} warm-up runs, median of {RUNS} (frames: {FRAME_WARMUP_RUNS} warm-up runs, median of {FRAME_RUNS})");
    println!("  seq/par: each variant on its own world, compile() before the clock, speedup = seq/par");
    println!("  every world applies ChunkConfig::from_env()");
}
