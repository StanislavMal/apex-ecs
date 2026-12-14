//! The code of the chapter "Archetypes and storage" (`book/src/archetypes-and-storage.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.

use apex_core::prelude::*;

#[derive(Component, Debug, Default, PartialEq)]
struct Position(f32, f32);

#[derive(Component, Debug, Default, PartialEq)]
struct Velocity(f32, f32);

#[derive(Component)]
struct Frozen;

#[test]
fn one_archetype_per_set_of_components() {
    // ANCHOR: same_set
    let mut world = World::new();
    let before = world.archetype_count();

    world.spawn((Position(0.0, 0.0), Velocity(1.0, 0.0)));
    world.spawn((Velocity(0.0, 1.0), Position(5.0, 5.0))); // same set, other order
    assert_eq!(world.archetype_count(), before + 1);

    world.spawn(Position(9.0, 9.0)); // a new set
    assert_eq!(world.archetype_count(), before + 2);
    // ANCHOR_END: same_set
}

#[test]
fn adding_a_component_moves_the_entity() {
    // ANCHOR: move
    let mut world = World::new();
    let e = world.spawn((Position(0.0, 0.0), Velocity(1.0, 0.0)));
    let first = world.entity_location(e).unwrap().archetype_id;

    world.insert(e, Frozen); // a new set of components: a new archetype
    let second = world.entity_location(e).unwrap().archetype_id;
    assert_ne!(first, second);

    world.remove::<Frozen>(e); // back to the old set, back to its archetype
    assert_eq!(world.entity_location(e).unwrap().archetype_id, first);
    // ANCHOR_END: move

    world.insert(e, Position(3.0, 3.0)); // replacing a value does not move the entity
    assert_eq!(world.entity_location(e).unwrap().archetype_id, first);
    assert_eq!(world.get::<Position>(e), Some(&Position(3.0, 3.0)));

    // The archetype the entity left is empty now, and it stays: it is not freed.
    let stats = world.archetype_stats();
    assert_eq!(stats.archetypes, world.archetype_count());
    assert!(stats.empty_archetypes >= 1);
}

#[derive(Component)]
struct TagA;
#[derive(Component)]
struct TagB;
#[derive(Component)]
struct TagC;

#[test]
fn optional_markers_multiply_archetypes() {
    // ANCHOR: stats
    let mut world = World::new();
    for i in 0..800u32 {
        let e = world.spawn(Position(i as f32, 0.0));
        // Three optional markers make up to 2^3 = 8 different sets of components.
        if i & 1 != 0 {
            world.insert(e, TagA);
        }
        if i & 2 != 0 {
            world.insert(e, TagB);
        }
        if i & 4 != 0 {
            world.insert(e, TagC);
        }
    }

    let stats = world.archetype_stats();
    assert_eq!(stats.total_rows, 800);
    assert_eq!(stats.max_rows_in_archetype, 100); // 800 entities spread over 8 sets
    println!(
        "{} archetypes, {} empty, {} bytes",
        stats.archetypes,
        stats.empty_archetypes,
        stats.total_bytes()
    );
    // ANCHOR_END: stats
    assert_eq!(stats.archetypes - stats.empty_archetypes, 8);
}

#[test]
fn relations_do_not_split_archetypes() {
    // ANCHOR: relations
    let mut world = World::new();
    let parents = world.spawn_many(100, |_| Position::default());
    let archetypes = world.archetype_count();

    for &parent in &parents {
        let child = world.spawn(Position::default());
        world.add_relation(child, ChildOf, parent);
    }

    // A hundred different parents, and not one archetype more.
    assert_eq!(world.archetype_count(), archetypes);
    // ANCHOR_END: relations
    assert_eq!(world.entity_count(), 200);
}
