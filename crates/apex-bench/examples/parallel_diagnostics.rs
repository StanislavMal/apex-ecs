//! Parallelism scaling diagnostics for the scheduler.
//!
//! Every scenario reports the wall time of ONE tick (`world.tick()` plus one scheduler pass):
//! the median of five timed batches, each batch a per-tick mean, after a warm-up, over a ladder
//! of entity counts. World construction and scheduler compilation happen before the clock starts.
//!
//! Scenarios:
//!   1. sequential vs parallel scheduler pass over three independent readers
//!   2. one system on one archetype vs four archetypes, sequential vs parallel
//!   3. event pipeline: a writer system that emits events, a listener that reads them
//!   4. full pipeline of six systems (readers, a writer, a chained listener)
//!
//! Run:
//!   cargo run -p apex-bench --release --example parallel_diagnostics
//!   cargo run -p apex-bench --release --example parallel_diagnostics -- --quick   (<= 10k entities)
//!
//! `APEX_PAR_CHUNK_SIZE` and `APEX_PAR_WAKE_NS` are honoured (applied to every world through
//! `ChunkConfig::from_env`).

use std::hint::black_box;
use std::time::{Duration, Instant};

use apex_core::prelude::*;
use apex_core::world::ChunkConfig;
use apex_macros::Component;
use apex_scheduler::{sys, Scheduler, StageLabel};

// ── Components ───────────────────────────────────────────────────────────────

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
}

#[derive(Component, Clone, Copy)]
struct Mass(f32);

#[derive(Component, Clone, Copy)]
struct Acceleration {
    y: f32,
}

#[derive(Component, Clone, Copy)]
struct Damage(f32);

#[derive(Component, Clone, Copy)]
struct Cooldown(f32);

#[derive(Component, Clone, Copy)]
struct TagA;
#[derive(Component, Clone, Copy)]
struct TagB;
#[derive(Component, Clone, Copy)]
struct TagC;
#[derive(Component, Clone, Copy)]
struct TagD;

// ── Resources and events ─────────────────────────────────────────────────────

struct DeltaTime(f32);
struct Gravity(f32);

#[derive(Clone, Copy)]
struct DamageEvent {
    amount: f32,
}

// ── Systems ──────────────────────────────────────────────────────────────────

system! {
    fn movement_reader_system(
        q: (&Position, &Velocity),
        dt: Res<DeltaTime>,
    ) {
        let mut sum = 0.0f32;
        q.for_each(|_, (pos, vel)| {
            sum += pos.x + pos.y + pos.z + vel.x * dt.0;
        });
        black_box(sum);
    }
}

system! {
    fn health_reader_system(
        q: (&Health,),
    ) {
        let mut dead = 0u32;
        q.for_each(|_, (hp,)| {
            if hp.current <= 0.0 { dead += 1; }
        });
        black_box(dead);
    }
}

system! {
    fn physics_reader_system(
        q: (&Mass, &Acceleration),
        g: Res<Gravity>,
    ) {
        let mut force_sum = 0.0f32;
        q.for_each(|_, (m, a)| {
            force_sum += m.0 * (a.y + g.0);
        });
        black_box(force_sum);
    }
}

system! {
    fn movement_writer_system(
        q: (&mut Position, &Velocity),
        dt: Res<DeltaTime>,
    ) {
        q.for_each_mut(|_, (mut pos, vel)| {
            pos.x += vel.x * dt.0;
            pos.y += vel.y * dt.0;
            pos.z += vel.z * dt.0;
        });
    }
}

system! {
    fn health_writer_system(
        q: (&mut Health, &Damage),
        writer: &mut Vec<DamageEvent>,
    ) {
        let n = q.len();
        writer.reserve(n / 10 + 1);
        q.for_each_mut(|_, (mut hp, dmg)| {
            hp.current -= dmg.0;
            if hp.current < 0.0 {
                writer.send(DamageEvent { amount: dmg.0 });
            }
        });
    }
}

system! {
    fn damage_listener_system(
        q: (&Health,),
        reader: &[DamageEvent],
    ) {
        let mut total = 0.0f32;
        for e in reader.iter() {
            total += e.amount;
        }
        black_box(total);
    }
}

system! {
    fn cooldown_system(
        q: (&mut Cooldown,),
        dt: Res<DeltaTime>,
    ) {
        q.for_each_mut(|_, (mut cd,)| {
            if cd.0 > 0.0 { cd.0 -= dt.0; }
        });
    }
}

// ── Measurement ──────────────────────────────────────────────────────────────

/// Mean cost of one tick, with the size of the world and the stage count it ran with.
#[derive(Clone, Copy)]
struct Measured {
    /// Wall time of one tick (already divided by the tick count).
    per_tick: Duration,
    entities: usize,
    stages: usize,
}

impl Measured {
    fn micros(&self) -> f64 {
        self.per_tick.as_secs_f64() * 1e6
    }

    /// Entities processed per second, in millions.
    fn meps(&self) -> f64 {
        let secs = self.per_tick.as_secs_f64();
        if secs == 0.0 {
            return 0.0;
        }
        self.entities as f64 / secs / 1e6
    }
}

/// How a scheduler pass is driven.
#[derive(Clone, Copy)]
enum Mode {
    Sequential,
    Parallel,
}

impl Mode {
    fn run(self, sched: &mut Scheduler, world: &mut World) {
        match self {
            Mode::Sequential => sched.run_sequential(world),
            Mode::Parallel => sched.run(world),
        }
    }
}

fn new_world() -> World {
    let mut world = World::new();
    world.set_chunk_config(ChunkConfig::from_env());
    world.insert_resource(DeltaTime(0.016));
    world.insert_resource(Gravity(-9.81));
    world.add_event::<DamageEvent>();
    world
}

/// Ticks per timed batch: enough that a batch lasts tens of milliseconds at every size.
fn ticks_for(n: usize) -> usize {
    if n < 1_000 {
        2_000
    } else if n < 10_000 {
        1_000
    } else if n < 50_000 {
        400
    } else {
        200
    }
}

const BATCHES: usize = 5;

/// Warm up, then time `BATCHES` batches of `ticks` ticks each and return the median batch's
/// per-tick mean. The scheduler is already compiled; nothing but `tick` + one pass is inside
/// the clock.
fn measure(world: &mut World, sched: &mut Scheduler, mode: Mode, ticks: usize) -> Measured {
    for _ in 0..(ticks / 5).max(1) {
        world.tick();
        mode.run(sched, world);
    }
    let entities = world.entity_count();
    let stages = sched.stages().map(|s| s.len()).unwrap_or(0);

    let mut batch_means = Vec::with_capacity(BATCHES);
    for _ in 0..BATCHES {
        let t0 = Instant::now();
        for _ in 0..ticks {
            world.tick();
            mode.run(sched, world);
        }
        batch_means.push(t0.elapsed() / ticks as u32);
    }
    batch_means.sort();
    black_box(world.entity_count());

    Measured { per_tick: batch_means[BATCHES / 2], entities, stages }
}

/// A compiled scheduler holding the given systems in the `Update` stage.
fn compiled(world: &World, build: impl FnOnce(&mut Scheduler)) -> Scheduler {
    let mut sched = Scheduler::new();
    build(&mut sched);
    sched.compile_with_world(world).expect("compile");
    sched
}

fn speedup(seq: &Measured, par: &Measured) -> f64 {
    seq.per_tick.as_secs_f64() / par.per_tick.as_secs_f64().max(1e-12)
}

const ENTITY_COUNTS: &[usize] = &[100, 500, 1_000, 5_000, 10_000, 25_000, 50_000, 100_000, 200_000];

// ── Scenario 1: SEQ vs PAR over three independent readers ────────────────────

struct SeqPar {
    n: usize,
    seq: Measured,
    par: Measured,
}

fn readers_world(n: usize) -> World {
    let mut world = new_world();
    for i in 0..n {
        let f = i as f32;
        world.spawn((
            Position { x: f, y: f * 0.1, z: 0.0 },
            Velocity { x: 1.0, y: 0.0, z: 0.0 },
            Health { current: 100.0 },
            Mass(1.0 + f * 0.001),
            Acceleration { y: -9.81 },
        ));
    }
    world
}

fn add_readers(s: &mut Scheduler) {
    s.add_systems(StageLabel::Update, sys("movement_reader", movement_reader_system));
    s.add_systems(StageLabel::Update, sys("health_reader", health_reader_system));
    s.add_systems(StageLabel::Update, sys("physics_reader", physics_reader_system));
}

fn run_ideal_parallel(counts: &[usize]) -> Vec<SeqPar> {
    println!("\n=== SCENARIO 1: SEQ vs PAR, 3 independent systems ===");
    let mut out = Vec::new();
    for &n in counts {
        let ticks = ticks_for(n);
        let mut ws = readers_world(n);
        let mut ss = compiled(&ws, add_readers);
        let seq = measure(&mut ws, &mut ss, Mode::Sequential, ticks);

        let mut wp = readers_world(n);
        let mut sp = compiled(&wp, add_readers);
        let par = measure(&mut wp, &mut sp, Mode::Parallel, ticks);

        println!(
            "  n={n:>7}: SEQ {:>9.1} us | PAR {:>9.1} us | {:.2}x",
            seq.micros(),
            par.micros(),
            speedup(&seq, &par)
        );
        out.push(SeqPar { n, seq, par });
    }
    out
}

// ── Scenario 2: one system, 1 vs 4 archetypes ────────────────────────────────

struct IntraSys {
    n: usize,
    seq_one: Measured,
    par_one: Measured,
    seq_four: Measured,
    par_four: Measured,
}

fn mover_world(n: usize, archetypes: usize) -> World {
    let mut world = new_world();
    let pos = |i: usize| Position { x: i as f32, y: 0.0, z: 0.0 };
    let vel = Velocity { x: 1.0, y: 0.0, z: 0.0 };
    if archetypes == 1 {
        world.spawn_many_silent(n, |i| (pos(i), vel));
    } else {
        let q = n / 4;
        world.spawn_many_silent(q, |i| (pos(i), vel, TagA));
        world.spawn_many_silent(q, |i| (pos(i), vel, TagB));
        world.spawn_many_silent(q, |i| (pos(i), vel, TagC));
        world.spawn_many_silent(q, |i| (pos(i), vel, TagD));
    }
    world
}

fn measure_mover(n: usize, archetypes: usize, mode: Mode, ticks: usize) -> Measured {
    let mut world = mover_world(n, archetypes);
    let mut sched = compiled(&world, |s| {
        s.add_systems(StageLabel::Update, sys("movement", movement_writer_system));
    });
    measure(&mut world, &mut sched, mode, ticks)
}

fn run_intra_system_parallel(counts: &[usize]) -> Vec<IntraSys> {
    println!("\n=== SCENARIO 2: one system, 1 vs 4 archetypes ===");
    let mut out = Vec::new();
    for &n in counts {
        let ticks = ticks_for(n);
        let r = IntraSys {
            n,
            seq_one: measure_mover(n, 1, Mode::Sequential, ticks),
            par_one: measure_mover(n, 1, Mode::Parallel, ticks),
            seq_four: measure_mover(n, 4, Mode::Sequential, ticks),
            par_four: measure_mover(n, 4, Mode::Parallel, ticks),
        };
        println!(
            "  n={n:>7}: 1arch SEQ {:>9.1} us / PAR {:>9.1} us | 4arch SEQ {:>9.1} us / PAR {:>9.1} us",
            r.seq_one.micros(),
            r.par_one.micros(),
            r.seq_four.micros(),
            r.par_four.micros(),
        );
        out.push(r);
    }
    out
}

// ── Scenarios 3 and 4: pipelines ─────────────────────────────────────────────

struct Pipe {
    n: usize,
    res: Measured,
}

fn run_event_pipeline(counts: &[usize]) -> Vec<Pipe> {
    println!("\n=== SCENARIO 3: event pipeline (emit then listen) ===");
    let mut out = Vec::new();
    for &n in counts {
        let mut world = new_world();
        for i in 0..n {
            world.spawn((
                Health { current: 50.0 - (i % 30) as f32 },
                Damage(1.0 + i as f32 * 0.001),
            ));
        }
        let mut sched = compiled(&world, |s| {
            s.add_systems(
                StageLabel::Update,
                (
                    sys("health_writer", health_writer_system),
                    sys("damage_listener", damage_listener_system),
                ),
            );
            s.chain(&["health_writer", "damage_listener"]).expect("chain");
        });
        let res = measure(&mut world, &mut sched, Mode::Parallel, ticks_for(n));
        println!("  n={n:>7}: {:>9.1} us", res.micros());
        out.push(Pipe { n, res });
    }
    out
}

fn run_full_pipeline(counts: &[usize]) -> Vec<Pipe> {
    println!("\n=== SCENARIO 4: full pipeline (6 systems) ===");
    let mut out = Vec::new();
    for &n in counts {
        let mut world = new_world();
        for i in 0..n {
            let f = i as f32;
            world.spawn((
                Position { x: f, y: f * 0.1, z: 0.0 },
                Velocity { x: 1.0, y: 0.5, z: 0.0 },
                Health { current: 100.0 - (i % 50) as f32 },
                Mass(1.0),
                Acceleration { y: -9.81 },
                Damage(0.5),
                Cooldown(0.1),
            ));
        }
        let mut sched = compiled(&world, |s| {
            add_readers(s);
            s.add_systems(
                StageLabel::Update,
                (
                    sys("health_writer", health_writer_system),
                    sys("cooldown", cooldown_system),
                    sys("damage_listener", damage_listener_system),
                ),
            );
            s.chain(&["health_writer", "damage_listener"]).expect("chain");
        });
        let res = measure(&mut world, &mut sched, Mode::Parallel, ticks_for(n));
        println!("  n={n:>7}: {:>9.1} us", res.micros());
        out.push(Pipe { n, res });
    }
    out
}

// ── Summary tables ───────────────────────────────────────────────────────────

fn print_seqpar_table(results: &[SeqPar]) {
    println!("\nSEQ vs PAR, 3 independent systems (per-tick means)");
    println!(
        "{:>8} {:>12} {:>12} {:>10} {:>10} {:>9} {:>7}",
        "N", "SEQ us", "PAR us", "Meps SEQ", "Meps PAR", "Speedup", "Stages"
    );
    for r in results {
        println!(
            "{:>8} {:>12.1} {:>12.1} {:>10.2} {:>10.2} {:>8.2}x {:>7}",
            r.n,
            r.seq.micros(),
            r.par.micros(),
            r.seq.meps(),
            r.par.meps(),
            speedup(&r.seq, &r.par),
            r.seq.stages,
        );
    }
}

fn print_intrasys_table(results: &[IntraSys]) {
    println!("\nIntra-system parallelism, one movement system (per-tick means)");
    println!(
        "{:>8} {:>12} {:>12} {:>9} {:>12} {:>12} {:>9}",
        "N", "1arch SEQ us", "1arch PAR us", "1arch spd", "4arch SEQ us", "4arch PAR us", "4arch spd"
    );
    for r in results {
        println!(
            "{:>8} {:>12.1} {:>12.1} {:>8.2}x {:>12.1} {:>12.1} {:>8.2}x",
            r.n,
            r.seq_one.micros(),
            r.par_one.micros(),
            speedup(&r.seq_one, &r.par_one),
            r.seq_four.micros(),
            r.par_four.micros(),
            speedup(&r.seq_four, &r.par_four),
        );
    }
}

fn print_pipe_table(title: &str, results: &[Pipe]) {
    println!("\n{title} (per-tick means)");
    println!("{:>8} {:>12} {:>10} {:>7}", "N", "us", "Meps", "Stages");
    for r in results {
        println!("{:>8} {:>12.1} {:>10.2} {:>7}", r.n, r.res.micros(), r.res.meps(), r.res.stages);
    }
}

fn main() {
    let quick = std::env::args().any(|a| a == "--quick");
    let counts: Vec<usize> = ENTITY_COUNTS
        .iter()
        .copied()
        .filter(|&n| !quick || n <= 10_000)
        .collect();

    println!("Apex ECS parallelism diagnostics (scaling benchmark)");
    println!(
        "  cores: {} | rayon threads: {} | build: {}",
        std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        rayon::current_num_threads(),
        if cfg!(debug_assertions) { "DEBUG (use --release)" } else { "release" },
    );
    println!("  entity counts: {counts:?}");

    let t_all = Instant::now();
    let r1 = run_ideal_parallel(&counts);
    let r2 = run_intra_system_parallel(&counts);
    let r3 = run_event_pipeline(&counts);
    let r4 = run_full_pipeline(&counts);
    let elapsed_all = t_all.elapsed();

    println!("\n=== SUMMARY ===");
    print_seqpar_table(&r1);
    print_intrasys_table(&r2);
    print_pipe_table("Event pipeline", &r3);
    print_pipe_table("Full pipeline (6 systems)", &r4);

    println!("\nSEQ/PAR cross-over (3 independent systems):");
    for r in &r1 {
        let s = speedup(&r.seq, &r.par);
        let verdict = if s >= 1.5 {
            "PAR faster"
        } else if s >= 1.0 {
            "weak speedup"
        } else {
            "PAR slower"
        };
        println!("  n={:>7}: speedup {s:>5.2}x  {verdict}", r.n);
    }

    println!("\nFragmentation, 1 archetype vs 4 (SEQ):");
    for r in &r2 {
        let (one, four) = (r.seq_one.micros(), r.seq_four.micros());
        println!(
            "  n={:>7}: 1arch {one:>9.1} us  4arch {four:>9.1} us  overhead {:>+6.1}%",
            r.n,
            (four / one.max(1e-3) - 1.0) * 100.0
        );
    }

    println!("\nAll measurements completed in {:.1} s", elapsed_all.as_secs_f64());
}
