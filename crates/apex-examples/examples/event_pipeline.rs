//! Apex ECS — Event Pipeline Example
//!
//! Demonstrates pipelined event processing over two event types:
//! Producer → Consumer/Producer → [Consumer, Consumer (parallel)].
//!
//! Scenario: CollisionSystem emits DamageEvent → ArmorSystem reads it,
//! applies armor (modifies Health directly) and emits WoundEvent with the
//! damage that got through → HealthSystem reads Health (modified by
//! ArmorSystem in the same frame) + SoundSystem reads the wounds.
//!
//! ## Why two event types
//!
//! A system that read DamageEvent and emitted DamageEvent again would read back
//! its own output on the next run - the reduced hits would be reduced again,
//! frame after frame, and their number would double each time. The scheduler
//! refuses such a system when it is registered (a reader of a queue and a writer
//! into it are two live borrows of it), so a stage that turns events into other
//! events reads one type and writes another: it is the consumer of one pipeline
//! and the producer of the next.
//!
//! ## How the pipeline works with per-Stage flush
//!
//! The pipelines guarantee execution order: collision → armor → [health, sound].
//! The Scheduler automatically flushes events after each Stage,
//! so events sent at Stage N are visible at Stage N+1 of the same frame.
//!
//! cargo run -p apex-examples --example event_pipeline --release

use apex_core::prelude::*;
use apex_macros::Component;
use apex_scheduler::{Scheduler, StageLabel, sys};

// ── Components ─────────────────────────────────────────────────

#[derive(Component, Clone, Copy, Debug)]
struct Collider;

#[derive(Component, Clone, Copy, Debug)]
struct Health {
    current: f32,
    max: f32,
}

#[derive(Component, Clone, Copy, Debug)]
struct Armor(f32);

// ── Events ─────────────────────────────────────────────────────

/// A hit, before armor.
#[derive(Clone, Copy, Debug, PartialEq)]
struct DamageEvent {
    target: Entity,
    amount: f32,
}

/// The damage that got through the armor.
#[derive(Clone, Copy, Debug, PartialEq)]
struct WoundEvent {
    target: Entity,
    amount: f32,
}

// ── Producer: CollisionSystem ──────────────────────────────────

system! {
    fn collision_system(
        q: (&Collider,),
        writer: &mut Vec<DamageEvent>,
    ) {
        let count = q.len();
        q.for_each(|entity, (_,)| {
            writer.send(DamageEvent { target: entity, amount: 25.0 });
        });
        println!("  [CollisionSystem] emitted {}x DamageEvent(25.0)", count);
    }
}

// ── Consumer of DamageEvent, producer of WoundEvent: ArmorSystem ─
// Reads DamageEvent, MODIFIES Health (a component), emits WoundEvent
// for the following stages.

system! {
    fn armor_system(
        q: (&Armor, &mut Health),
        hits: &[DamageEvent],
        wounds: &mut Vec<WoundEvent>,
    ) {
        let mut count = 0usize;

        for hit in hits.iter() {
            count += 1;

            let mut reduced = hit.amount;
            let mut armor_val = 0.0;
            q.for_each_mut(|entity, (armor, mut hp)| {
                if entity == hit.target {
                    let reduction = (armor.0 / (armor.0 + 100.0)).min(0.8);
                    reduced = hit.amount * (1.0 - reduction);
                    hp.current = (hp.current - reduced).max(0.0);
                    armor_val = armor.0;
                }
            });

            wounds.send(WoundEvent { target: hit.target, amount: reduced });
            println!("  [ArmorSystem]  entity={:?} dmg={:.1} armor={:.0} → wound={:.1}",
                hit.target, hit.amount, armor_val, reduced);
        }
        if count == 0 {
            println!("  [ArmorSystem]  (no hits to process)");
        }
    }
}

// ── Consumer: HealthSystem ─────────────────────────────────────
// Simply reads Health — sees ArmorSystem's changes from the same frame.

system! {
    fn health_system(
        q: (&Health,),
    ) {
        q.for_each(|entity, (hp,)| {
            println!("  [HealthSystem] entity={:?} HP={:.1}/{}", entity, hp.current, hp.max);
        });
    }
}

// ── Consumer: SoundSystem ──────────────────────────────────────

system! {
    fn sound_system(
        q: (&Collider,),
        wounds: &[WoundEvent],
    ) {
        let events: Vec<_> = wounds.iter().to_vec();
        if !events.is_empty() {
            println!("  [SoundSystem]  {} sounds (first wound={:.1})", events.len(), events[0].amount);
        }
    }
}

// ── main ───────────────────────────────────────────────────────

fn main() {
    println!("=== Apex ECS — Event Pipeline Example ===\n");
    println!("Pipelines: CollisionSystem -DamageEvent-> ArmorSystem -WoundEvent-> [HealthSystem, SoundSystem]\n");
    println!("Technique: ArmorSystem modifies Health (a component), so the changes are\n\
              visible to HealthSystem in the same frame.\n");

    let mut world = World::new();
    world.add_event::<DamageEvent>();
    world.add_event::<WoundEvent>();

    // Two characters: a player with armor, an enemy without armor
    let _player = world.spawn((Collider, Health { current: 100.0, max: 100.0 }, Armor(50.0)));
    let _enemy  = world.spawn((Collider, Health { current: 80.0, max: 80.0 },  Armor(0.0)));

    // ── Scheduler ────────────────────────────────────────────────

    let mut sched = Scheduler::new();

    sched.add_systems(StageLabel::Update, (
        sys("collision", collision_system),
        sys("armor",     armor_system),
        sys("health",    health_system),
        sys("sound",     sound_system),
    ));

    // Event pipelines: explicit execution order. Armor consumes the hits and
    // produces the wounds.
    Scheduler::event_pipeline::<DamageEvent>()
        .produced_by("collision")
        .consumed_by("armor")
        .build(&mut sched);
    Scheduler::event_pipeline::<WoundEvent>()
        .produced_by("armor")
        .consumed_by("health")
        .consumed_by("sound")
        .build(&mut sched);

    sched.compile_with_world(&world).unwrap();

    println!("--- Execution plan ---\n{}", sched.debug_plan());

    // ── Tick 1 ───────────────────────────────────────────────────
    // tick() increments the counter, sched.run() automatically
    // flushes events after each Stage.
    //   1. Collision writes 2x DamageEvent (pending buffer)
    //   2. Armor reads the hits flushed after Collision's stage, writes Health
    //      and 2x WoundEvent
    //   3. HealthSystem reads Health after Armor
    //   4. SoundSystem reads the wounds flushed after Armor's stage

    println!("\n--- Tick 1 ---\n");
    world.tick();
    sched.run(&mut world);

    // ── Tick 2 ───────────────────────────────────────────────────
    // The same again: each hit is read once, each wound is read once -
    // no system reads back what it emitted.

    println!("\n--- Tick 2 ---\n");
    world.tick();
    sched.run(&mut world);

    // ── Summary ──────────────────────────────────────────────────
    println!("\n=== Summary ===");
    println!(" - Execution order: collision → armor → [health, sound] (guaranteed by the pipelines)");
    println!(" - The Scheduler flushes events after each Stage, so events are visible in the same frame");
    println!(" - ArmorSystem modifies Health — HealthSystem reads the changed values in the same frame");
    println!(" - ArmorSystem reads DamageEvent and writes WoundEvent: it never reads its own output");

    println!("\nEntities: {}", world.entity_count());
}
