//! The code of the chapter "Entities and components" (`book/src/entities-and-components.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.

use apex_core::prelude::*;

// ANCHOR: components
#[derive(Component, Debug, Default, Clone, Copy, PartialEq)]
struct Position {
    x: f32,
    y: f32,
}

#[derive(Component, Debug, Clone, Copy, PartialEq)]
struct Velocity {
    x: f32,
    y: f32,
}

#[derive(Component, Debug, PartialEq)]
struct Health(u32);

#[derive(Component, Debug, Clone, Copy, PartialEq)]
enum Team {
    Red,
    Blue,
}

/// A marker: it carries no data, having it is the fact.
#[derive(Component)]
struct Player;
// ANCHOR_END: components

#[test]
fn spawn_read_and_write() {
    // ANCHOR: spawn
    let mut world = World::new();

    let player = world.spawn((Position { x: 0.0, y: 0.0 }, Health(100), Player));
    let rock = world.spawn(Position { x: 4.0, y: 2.0 }); // a single component is a bundle too
    let nothing = world.spawn(()); // an entity with no components at all
    // ANCHOR_END: spawn

    // ANCHOR: read
    assert_eq!(world.get::<Health>(player), Some(&Health(100)));
    assert!(world.has_component::<Player>(player));
    assert!(!world.has_component::<Player>(rock));
    assert_eq!(world.get::<Health>(nothing), None);
    // ANCHOR_END: read

    // ANCHOR: write
    if let Some(mut health) = world.get_mut::<Health>(player) {
        health.0 -= 30;
    }
    assert_eq!(world.get::<Health>(player), Some(&Health(70)));
    // ANCHOR_END: write

    let red = world.spawn(Team::Red);
    let blue = world.spawn(Team::Blue);
    assert_eq!(world.get::<Team>(red), Some(&Team::Red));
    assert_eq!(world.get::<Team>(blue), Some(&Team::Blue));
}

#[test]
fn components_come_and_go() {
    let mut world = World::new();
    let rock = world.spawn(Position { x: 4.0, y: 2.0 });

    // ANCHOR: insert
    world.insert(rock, Velocity { x: 0.0, y: -1.0 }); // new to the rock: it is added
    world.insert(rock, Position { x: 4.0, y: 10.0 }); // already there: the value is replaced
    assert_eq!(world.get::<Position>(rock), Some(&Position { x: 4.0, y: 10.0 }));

    assert!(world.remove::<Velocity>(rock)); // `true`: it was there
    assert!(!world.remove::<Velocity>(rock)); // `false`: nothing left to remove
    // ANCHOR_END: insert

    // ANCHOR: entity_mut
    world
        .entity_mut(rock)
        .insert(Health(5))
        .insert(Velocity { x: 1.0, y: 0.0 });
    // ANCHOR_END: entity_mut
    assert_eq!(world.get::<Health>(rock), Some(&Health(5)));
    assert!(world.has_component::<Velocity>(rock));
}

#[test]
fn a_despawned_entity_stays_dead() {
    // ANCHOR: despawn
    let mut world = World::new();
    let old = world.spawn(Health(1));

    assert!(world.despawn(old));
    assert!(!world.is_alive(old));
    assert_eq!(world.get::<Health>(old), None);

    // The new entity takes the freed slot, but not the old handle's identity.
    let new = world.spawn(Health(2));
    assert_eq!(new.index(), old.index());
    assert_ne!(new.generation(), old.generation());
    assert_eq!(world.get::<Health>(old), None);
    // ANCHOR_END: despawn

    assert!(!world.despawn(old), "a second despawn of the same handle is a no-op");
    assert_eq!(world.get::<Health>(new), Some(&Health(2)));
}

// ANCHOR: bundles
#[derive(Bundle)]
struct Body {
    position: Position,
    velocity: Velocity,
}

#[derive(Bundle)]
struct PlayerBundle {
    body: Body, // a bundle inside a bundle is flattened
    health: Health,
    player: Player,
}
// ANCHOR_END: bundles

#[test]
fn bundles_name_a_composition() {
    let mut world = World::new();

    // ANCHOR: spawn_bundle
    let hero = world.spawn(PlayerBundle {
        body: Body {
            position: Position { x: 0.0, y: 0.0 },
            velocity: Velocity { x: 1.0, y: 0.0 },
        },
        health: Health(100),
        player: Player,
    });

    // Bundles and loose components mix in a tuple.
    let ghost = world.spawn((
        Body {
            position: Position { x: 5.0, y: 5.0 },
            velocity: Velocity { x: 0.0, y: 0.5 },
        },
        Health(1),
    ));
    // ANCHOR_END: spawn_bundle

    assert!(world.has_component::<Position>(hero));
    assert!(world.has_component::<Velocity>(hero));
    assert_eq!(world.get::<Health>(hero), Some(&Health(100)));
    assert!(world.has_component::<Player>(hero));
    assert_eq!(world.get::<Velocity>(ghost), Some(&Velocity { x: 0.0, y: 0.5 }));
    assert!(!world.has_component::<Player>(ghost));
}

#[test]
fn many_entities_at_once() {
    let mut world = World::new();

    // ANCHOR: spawn_many
    let swarm = world.spawn_many(1_000, |i| {
        (
            Position { x: i as f32, y: 0.0 },
            Velocity { x: 0.0, y: 1.0 },
        )
    });
    // ANCHOR_END: spawn_many

    assert_eq!(swarm.len(), 1_000);
    assert_eq!(world.entity_count(), 1_000);
    assert_eq!(world.get::<Position>(swarm[7]), Some(&Position { x: 7.0, y: 0.0 }));
}

// ANCHOR: require
#[derive(Component, Debug, Default, PartialEq)]
struct Mass(f32);

#[derive(Component)]
#[require(Position, Mass)]
struct RigidBody;
// ANCHOR_END: require

#[test]
fn required_components_arrive_with_their_owner() {
    let mut world = World::new();

    // ANCHOR: require_spawn
    let ball = world.spawn((RigidBody, Mass(2.5)));

    assert_eq!(world.get::<Position>(ball), Some(&Position::default())); // pulled in
    assert_eq!(world.get::<Mass>(ball), Some(&Mass(2.5))); // the given value wins
    // ANCHOR_END: require_spawn

    // ANCHOR: require_insert
    let crate_ = world.spawn(Position { x: 3.0, y: 0.0 });
    world.insert(crate_, RigidBody);

    assert_eq!(world.get::<Mass>(crate_), Some(&Mass(0.0)));
    assert_eq!(world.get::<Position>(crate_), Some(&Position { x: 3.0, y: 0.0 }));
    // ANCHOR_END: require_insert
}
