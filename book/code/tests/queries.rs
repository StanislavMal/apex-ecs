//! The code of the chapter "Queries" (`book/src/queries.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.

use apex_core::prelude::*;

#[derive(Component, Debug, Clone, Copy, PartialEq)]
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

#[derive(Component)]
struct Player;

#[derive(Component)]
struct Enemy;

struct Scene {
    world: World,
    player: Entity,
    tree: Entity,
}

// ANCHOR: scene
fn scene() -> Scene {
    let mut world = World::new();
    let player = world.spawn((
        Position { x: 0.0, y: 0.0 },
        Velocity { x: 1.0, y: 0.0 },
        Health(100),
        Player,
    ));
    world.spawn((Position { x: 8.0, y: 0.0 }, Health(30), Enemy));
    world.spawn((Position { x: 9.0, y: 1.0 }, Velocity { x: -1.0, y: 0.0 }, Health(20), Enemy));
    let tree = world.spawn(Position { x: 4.0, y: 4.0 });
    Scene { world, player, tree }
}
// ANCHOR_END: scene

#[test]
fn reading() {
    let Scene { world, .. } = scene();

    // ANCHOR: for_each
    let mut total = 0;
    world
        .query::<(&Position, &Health)>()
        .for_each(|_entity, (_position, health)| total += health.0);
    assert_eq!(total, 150); // the tree has no Health, so it is not visited
    // ANCHOR_END: for_each

    // ANCHOR: iter
    let weak = world.query::<&Health>().iter().filter(|health| health.0 < 50).count();
    assert_eq!(weak, 2);

    let query = world.query::<(Entity, &Health)>();
    for (entity, health) in &query {
        assert!(world.is_alive(entity) && health.0 > 0);
    }
    // ANCHOR_END: iter
    assert_eq!(query.len(), 3);
}

#[test]
fn writing() {
    let Scene { mut world, player, .. } = scene();

    // ANCHOR: for_each_mut
    world
        .query_mut::<(&Velocity, &mut Position)>()
        .for_each_mut(|_entity, (velocity, mut position)| {
            position.x += velocity.x;
            position.y += velocity.y;
        });
    // ANCHOR_END: for_each_mut
    assert_eq!(world.get::<Position>(player), Some(&Position { x: 1.0, y: 0.0 }));

    // ANCHOR: iter_mut
    for (velocity, mut position) in world.query_mut::<(&Velocity, &mut Position)>().iter_mut() {
        position.x += velocity.x;
    }
    // ANCHOR_END: iter_mut
    assert_eq!(world.get::<Position>(player), Some(&Position { x: 2.0, y: 0.0 }));
}

#[test]
fn one_entity() {
    let Scene { mut world, player, tree } = scene();

    // ANCHOR: get
    let query = world.query::<&Health>();
    assert_eq!(query.get(player), Some(&Health(100)));
    assert_eq!(query.get(tree), None); // the tree does not match the query
    // ANCHOR_END: get

    // ANCHOR: get_mut
    let mut query = world.query_mut::<&mut Health>();
    if let Some(mut health) = query.get_mut(player) {
        health.0 -= 10;
    }
    // ANCHOR_END: get_mut
    assert_eq!(world.get::<Health>(player), Some(&Health(90)));

    // ANCHOR: single
    let players = Query::<&Health, With<Player>>::new(&world);
    let health = players.single().expect("there is exactly one player");
    assert_eq!(health, &Health(90));

    let everyone = world.query::<&Health>();
    assert!(matches!(everyone.single(), Err(QuerySingleError::MultipleEntities)));
    // ANCHOR_END: single
    let nobody = Query::<&Health, (With<Player>, With<Enemy>)>::new(&world);
    assert!(matches!(nobody.single(), Err(QuerySingleError::NoEntities)));
}

#[test]
fn optional_components() {
    let Scene { mut world, .. } = scene();

    // ANCHOR: maybe
    let mut moving = 0;
    let mut still = 0;
    world
        .query::<(&Position, Maybe<Velocity>)>()
        .for_each(|_, (_position, velocity)| match velocity {
            Some(_) => moving += 1,
            None => still += 1,
        });
    assert_eq!((moving, still), (2, 2));
    // ANCHOR_END: maybe

    // ANCHOR: maybe_write
    world
        .query_mut::<(&Position, MaybeWrite<Health>)>()
        .for_each_mut(|_, (_position, health)| {
            if let Some(mut health) = health {
                health.0 += 1;
            }
        });
    // ANCHOR_END: maybe_write
    let total: u32 = world.query::<&Health>().iter().map(|h| h.0).sum();
    assert_eq!(total, 153);
}

#[test]
fn a_query_state_is_kept() {
    let Scene { mut world, .. } = scene();

    // ANCHOR: query_state
    let mut enemies = QueryState::<&Health, With<Enemy>>::new();
    assert_eq!(enemies.query(&world).len(), 2);

    let archetypes = world.archetype_count();
    world.spawn((Health(5), Enemy)); // a set no entity had: a new archetype
    assert_eq!(world.archetype_count(), archetypes + 1);
    assert_eq!(enemies.query(&world).len(), 3); // the state picks it up
    // ANCHOR_END: query_state
}

// ANCHOR: query_state_struct
struct EnemyCounter {
    enemies: QueryState<&'static Health, With<Enemy>>,
}

impl EnemyCounter {
    fn count(&mut self, world: &World) -> usize {
        self.enemies.query(world).len()
    }
}
// ANCHOR_END: query_state_struct

#[test]
fn a_query_state_lives_in_a_struct() {
    let Scene { world, .. } = scene();
    let mut counter = EnemyCounter { enemies: QueryState::new() };
    assert_eq!(counter.count(&world), 2);
    assert_eq!(counter.count(&world), 2);
}

#[test]
fn chunks() {
    let Scene { mut world, player, .. } = scene();

    // ANCHOR: chunks
    world
        .query_mut::<(&Velocity, &mut Position)>()
        .for_each_chunk_mut(|_entities, (velocities, positions)| {
            for (position, velocity) in positions.iter_mut().zip(velocities) {
                position.x += velocity.x;
                position.y += velocity.y;
            }
        });
    // ANCHOR_END: chunks
    assert_eq!(world.get::<Position>(player), Some(&Position { x: 1.0, y: 0.0 }));
}
