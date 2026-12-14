//! A query can read or write a component without requiring it: `Maybe<T>` yields `Option<&T>` and
//! `MaybeWrite<T>` yields `Option<Mut<T>>`. One query then visits entities with and without the
//! component, instead of two queries or a lookup per entity.
//!
//! Run: cargo run -p apex-examples --example optional_components

use apex_core::prelude::*;
use apex_scheduler::{IntoScheduleConfigs, Scheduler, StageLabel};

#[derive(Component)]
struct Name(&'static str);

#[derive(Component, Clone, Copy)]
struct Position {
    x: f32,
    y: f32,
}

#[derive(Component)]
struct Velocity {
    x: f32,
    y: f32,
}

#[derive(Component, Debug, PartialEq)]
struct Health(u32);

/// An explosion this frame.
struct Blast {
    at: Position,
    radius: f32,
    damage: u32,
}

/// Everything near the blast is caught in it; only what has `Health` can lose any.
fn explode(blast: Res<Blast>, mut things: Query<(&Name, &Position, MaybeWrite<Health>)>) {
    things.for_each_mut(|_, (name, position, health)| {
        let (dx, dy) = (position.x - blast.at.x, position.y - blast.at.y);
        if (dx * dx + dy * dy).sqrt() > blast.radius {
            return;
        }
        match health {
            Some(mut health) => {
                health.0 = health.0.saturating_sub(blast.damage);
                println!("{} is caught in the blast, {} hp left", name.0, health.0);
            }
            None => println!("{} is caught in the blast, but has no health to lose", name.0),
        }
    });
}

/// `Position` is required, so every thing is visited; velocity and health are reported if present.
fn describe(things: Query<(&Name, &Position, Maybe<Velocity>, Maybe<Health>)>) {
    for (name, position, velocity, health) in things.iter() {
        let motion = match velocity {
            Some(v) => format!("moving ({}, {})", v.x, v.y),
            None => "standing still".to_string(),
        };
        let health = match health {
            Some(health) => format!("{} hp", health.0),
            None => "indestructible".to_string(),
        };
        println!("{} at ({}, {}): {}, {}", name.0, position.x, position.y, motion, health);
    }
}

fn main() {
    let mut world = World::new();
    world.insert_resource(Blast { at: Position { x: 0.0, y: 0.0 }, radius: 5.0, damage: 30 });

    let player = world.spawn((
        Name("player"),
        Position { x: 1.0, y: 0.0 },
        Velocity { x: 1.0, y: 0.0 },
        Health(100),
    ));
    let barrel = world.spawn((Name("barrel"), Position { x: 3.0, y: 3.0 }, Health(20)));
    let tree = world.spawn((Name("tree"), Position { x: 0.0, y: 4.0 }));
    let enemy = world.spawn((Name("enemy"), Position { x: 9.0, y: 0.0 }, Health(50)));

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (explode, describe).chain());
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);

    assert_eq!(world.get::<Health>(player), Some(&Health(70)));
    assert_eq!(world.get::<Health>(barrel), Some(&Health(0)));
    assert_eq!(world.get::<Health>(enemy), Some(&Health(50))); // out of range
    // `MaybeWrite` writes a component the entity has; it never adds one.
    assert!(!world.has_component::<Health>(tree));
}
