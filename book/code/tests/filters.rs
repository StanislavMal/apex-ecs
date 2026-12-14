//! The code of the chapter "Filters" (`book/src/filters.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.

use apex_core::prelude::*;

#[derive(Component, Debug, PartialEq)]
struct Health(u32);

#[derive(Component)]
struct Player;

#[derive(Component)]
struct Enemy;

#[derive(Component)]
struct Boss;

#[derive(Component)]
struct Npc;

/// Never spawned anywhere in this file.
#[derive(Component)]
struct Invisible;

fn scene() -> World {
    let mut world = World::new();
    world.spawn((Health(100), Player));
    world.spawn((Health(30), Enemy));
    world.spawn((Health(500), Enemy, Boss));
    world.spawn((Health(50), Npc));
    world
}

fn total<F: ReadOnlyWorldQuery>(world: &World) -> u32 {
    Query::<&Health, F>::new(world).iter().map(|health| health.0).sum()
}

#[test]
fn with_and_without() {
    let world = scene();

    // ANCHOR: with
    let enemies = Query::<&Health, With<Enemy>>::new(&world);
    assert_eq!(enemies.iter().map(|health| health.0).sum::<u32>(), 530);
    // ANCHOR_END: with

    // ANCHOR: without
    let not_enemies = Query::<&Health, Without<Enemy>>::new(&world);
    assert_eq!(not_enemies.len(), 2); // the player and the npc
    // ANCHOR_END: without

    // ANCHOR: and
    let minions = Query::<&Health, (With<Enemy>, Without<Boss>)>::new(&world);
    assert_eq!(minions.single().unwrap(), &Health(30));
    // ANCHOR_END: and
}

#[test]
fn or() {
    let world = scene();

    // ANCHOR: or
    let characters = Query::<&Health, Or<(With<Player>, With<Npc>)>>::new(&world);
    assert_eq!(characters.len(), 2);
    // ANCHOR_END: or

    assert_eq!(total::<Or<(With<Player>, With<Boss>)>>(&world), 600);
    assert_eq!(total::<Or<(With<Enemy>, (With<Npc>, Without<Player>))>>(&world), 580);
    assert_eq!(total::<Or<(With<Npc>, Or<(With<Player>, With<Boss>)>)>>(&world), 650);
}

#[test]
fn a_filter_inside_the_data() {
    let world = scene();

    // ANCHOR: inline
    let mut sum = 0;
    world
        .query::<(&Health, With<Enemy>)>()
        .for_each(|_, (health, ())| sum += health.0);
    assert_eq!(sum, 530);
    // ANCHOR_END: inline
}

#[test]
fn a_component_the_world_never_saw() {
    let world = scene();

    // ANCHOR: unseen
    assert_eq!(Query::<&Health, With<Invisible>>::new(&world).len(), 0);
    assert_eq!(Query::<&Health, Without<Invisible>>::new(&world).len(), 4);
    // ANCHOR_END: unseen
    assert_eq!(total::<Or<(With<Invisible>, With<Player>)>>(&world), 100);
}

#[test]
fn chunks_take_archetype_filters() {
    let mut world = scene();

    // ANCHOR: chunk_filter
    let mut sum = 0;
    Query::<&Health, (With<Enemy>, Without<Boss>)>::new(&world).for_each_chunk(
        |_entities, healths| {
            sum += healths.iter().map(|health| health.0).sum::<u32>();
        },
    );
    assert_eq!(sum, 30);
    // ANCHOR_END: chunk_filter

    world.spawn((Health(1), Enemy));
    let mut chunks = 0;
    Query::<&Health, With<Enemy>>::new(&world).for_each_chunk(|_, _| chunks += 1);
    assert_eq!(chunks, 2, "one call per archetype: (Health, Enemy) and (Health, Enemy, Boss)");
}
