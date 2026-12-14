//! The code of the chapter "Parallelism" (`book/src/parallelism.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.

use apex_core::prelude::*;
use apex_scheduler::prelude::*;

#[derive(Component, Debug, Clone, Copy, PartialEq)]
struct Position(f32);

#[derive(Component, Debug, Clone, Copy, PartialEq)]
struct Velocity(f32);

#[derive(Component, Debug, Clone, Copy, PartialEq)]
struct Health(u32);

#[derive(Component, Debug, Clone, Copy, PartialEq)]
struct Color(u8);

// ANCHOR: disjoint
fn movement(mut q: Query<(&Velocity, &mut Position)>) {
    q.for_each_mut(|_, (velocity, mut position)| position.0 += velocity.0);
}

fn regenerate(mut q: Query<&mut Health>) {
    q.for_each_mut(|_, mut health| health.0 += 1);
}

fn fade(mut q: Query<&mut Color>) {
    q.for_each_mut(|_, mut color| color.0 = color.0.saturating_sub(1));
}
// ANCHOR_END: disjoint

// ANCHOR: overlapping
fn friction(mut q: Query<&mut Velocity>) {
    q.for_each_mut(|_, mut velocity| velocity.0 *= 0.9);
}
// ANCHOR_END: overlapping

// ANCHOR: exclusive
system! {
    fn census(world: &mut World) {
        let _ = world.entity_count();
    }
}
// ANCHOR_END: exclusive

/// The groups of the compiled plan: each inner list is one group of systems that may run at once.
fn groups(scheduler: &Scheduler) -> Vec<Vec<String>> {
    let mut groups: Vec<Vec<String>> = Vec::new();
    for line in scheduler.debug_plan().lines() {
        if line.starts_with("Group ") {
            groups.push(Vec::new());
        } else if let Some(rest) = line.trim_start().strip_prefix("- ") {
            let name = rest.split(" [").next().unwrap().rsplit("::").next().unwrap();
            groups.last_mut().unwrap().push(name.to_string());
        }
    }
    groups
}

#[test]
fn the_plan() {
    let world = World::new();

    // ANCHOR: plan
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (movement, regenerate, fade, friction, census));
    scheduler.compile_with_world(&world).unwrap();
    println!("{}", scheduler.debug_plan());
    // ANCHOR_END: plan

    assert_eq!(
        groups(&scheduler),
        [
            vec!["regenerate", "fade", "friction"], // nothing in common: together
            vec!["movement"],                      // reads the Velocity friction writes: after it
            vec!["census"],                        // the whole world: alone
        ]
    );

    // The chapter prints this plan as a text block, which no include can hold: keep it equal to
    // what `debug_plan` prints.
    let chapter = include_str!("../../src/parallelism.md").replace('\r', "");
    let after_include = chapter.split("parallelism.rs:plan}}").nth(1).expect("the plan include");
    let shown = after_include
        .split("```text\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .expect("the text block after the plan include");
    assert_eq!(shown.trim_end(), scheduler.debug_plan().trim_end(), "book/src/parallelism.md shows another plan");
}

// ANCHOR: par_for_each
fn integrate_many(mut q: Query<(&Velocity, &mut Position)>) {
    q.par_for_each_mut(|_, (velocity, mut position)| position.0 += velocity.0);
}
// ANCHOR_END: par_for_each

#[test]
fn a_query_split_across_threads() {
    let mut world = World::new();
    world.spawn_many(20_000, |i| (Position(0.0), Velocity(i as f32)));
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, integrate_many);
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    scheduler.run(&mut world);
    let sum: f64 = world.query::<&Position>().iter().map(|p| p.0 as f64).sum();
    let expected: f64 = (0..20_000).map(|i| 2.0 * i as f64).sum();
    assert_eq!(sum, expected);
}

#[test]
fn parallel_and_sequential_agree() {
    let make = || {
        let mut world = World::new();
        world.spawn_many(5_000, |i| (Position(i as f32), Velocity(1.0), Health(1), Color(200)));
        world
    };
    let schedule = || {
        let mut scheduler = Scheduler::new();
        scheduler.add_systems(StageLabel::Update, (movement, regenerate, fade, friction));
        scheduler
    };
    let mut parallel = make();
    let mut sequential = make();
    let mut p = schedule();
    let mut s = schedule();
    p.compile_with_world(&parallel).unwrap();
    s.compile_with_world(&sequential).unwrap();
    for _ in 0..3 {
        // ANCHOR: sequential
        p.run(&mut parallel); // the parallel road
        s.run_sequential(&mut sequential); // one system after another, on this thread
        // ANCHOR_END: sequential
    }
    let a: Vec<f32> = parallel.query::<&Position>().iter().map(|p| p.0).collect();
    let b: Vec<f32> = sequential.query::<&Position>().iter().map(|p| p.0).collect();
    assert_eq!(a, b);
}

#[derive(Component)]
struct Seed(u32);

#[derive(Component, Clone, Copy)]
struct Made(u32, u32);

fn spawn_a(commands: &mut Commands, seeds: Query<&Seed>) {
    seeds.for_each(|_, seed| {
        commands.spawn(Made(0, seed.0));
    });
}
fn spawn_b(commands: &mut Commands, seeds: Query<&Seed>) {
    seeds.for_each(|_, seed| {
        commands.spawn(Made(1, seed.0));
    });
}
fn spawn_c(commands: &mut Commands, seeds: Query<&Seed>) {
    seeds.for_each(|_, seed| {
        commands.spawn(Made(2, seed.0));
    });
}

/// One fresh run: which id got which spawned content.
fn spawned_ids(deterministic: bool) -> Vec<(u32, u32, u32)> {
    let mut world = World::new();
    for i in 0..64 {
        world.spawn(Seed(i));
    }
    // Force the parallel road even for this small stage, so the three spawners really race.
    world.set_chunk_config(apex_core::world::ChunkConfig {
        auto_disable_stage_parallel: false,
        stage_parallel_min_entities: 0,
        ..Default::default()
    });
    // ANCHOR: deterministic
    let mut scheduler = Scheduler::new();
    scheduler.set_deterministic_spawn(true);
    // ANCHOR_END: deterministic
    scheduler.set_deterministic_spawn(deterministic);
    scheduler.add_systems(StageLabel::Update, (spawn_a, spawn_b, spawn_c));
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    let mut made: Vec<(u32, u32, u32)> =
        world.query::<(Entity, &Made)>().iter().map(|(e, m)| (e.index(), m.0, m.1)).collect();
    made.sort();
    made
}

#[test]
fn deterministic_ids() {
    let first = spawned_ids(true);
    assert_eq!(first.len(), 192);
    for _ in 0..40 {
        assert_eq!(spawned_ids(true), first);
    }
}
