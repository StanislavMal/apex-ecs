//! The code of the chapter "Commands" (`book/src/commands.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.

use apex_core::prelude::*;
use apex_scheduler::{Scheduler, StageLabel};

#[derive(Component, Debug, PartialEq)]
struct Health(u32);

#[derive(Component)]
struct Ship;

#[derive(Component)]
struct Engine;

#[derive(Component)]
struct Wreck;

#[test]
fn deferred_while_iterating() {
    // ANCHOR: by_hand
    let mut world = World::new();
    world.spawn(Health(0));
    world.spawn(Health(5));

    let mut commands = Commands::new();
    world.query::<(Entity, &Health)>().for_each(|_, (entity, health)| {
        if health.0 == 0 {
            commands.despawn(entity); // recorded, not done: the query still reads the world
        }
    });
    assert_eq!(world.entity_count(), 2);

    commands.apply(&mut world);
    assert_eq!(world.entity_count(), 1);
    // ANCHOR_END: by_hand
}

// ANCHOR: systems
fn sink_wrecks(commands: &mut Commands, ships: Query<(Entity, &Health), With<Ship>>) {
    for (ship, health) in ships.iter() {
        if health.0 == 0 {
            commands.entity(ship).remove::<Ship>().insert(Wreck);
        }
    }
}

system! {
    fn launch(cmd: Cmd, ships: (&Ship,)) {
        if ships.is_empty() {
            cmd.spawn((Ship, Health(100)));
        }
    }
}
// ANCHOR_END: systems

#[derive(Default)]
struct Seen(Vec<usize>);

fn count_ships(ships: Query<&Ship>, mut seen: ResMut<Seen>) {
    seen.0.push(ships.len());
}

#[test]
fn commands_land_at_the_end_of_the_stage() {
    // ANCHOR: stages
    let mut world = World::new();
    world.insert_resource(Seen::default());

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, launch);
    scheduler.add_systems(StageLabel::PostUpdate, count_ships);
    scheduler.compile_with_world(&world).unwrap();

    scheduler.run(&mut world);
    assert_eq!(world.resource::<Seen>().0, vec![1]); // spawned in Update, seen in PostUpdate
    // ANCHOR_END: stages
}

#[test]
fn not_within_the_stage() {
    // ANCHOR: same_stage
    let mut world = World::new();
    world.insert_resource(Seen::default());

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (launch, count_ships));
    scheduler.compile_with_world(&world).unwrap();

    scheduler.run(&mut world);
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Seen>().0, vec![0, 1]); // the same stage sees it a frame later
    // ANCHOR_END: same_stage
}

#[test]
fn entity_commands_chain() {
    let mut world = World::new();
    let afloat = world.spawn((Ship, Health(10)));
    let sunk = world.spawn((Ship, Health(0)));
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, sink_wrecks);
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    assert!(world.has_component::<Ship>(afloat));
    assert!(!world.has_component::<Ship>(sunk));
    assert!(world.has_component::<Wreck>(sunk));
}

// ANCHOR: children
struct Flagship(Entity);

fn build_flagship(commands: &mut Commands) {
    let ship = commands
        .spawn((Ship, Health(100)))
        .with_children(|ship| {
            ship.spawn(Engine);
            ship.spawn(Engine);
        })
        .id(); // a real id, usable before the commands are applied
    commands.insert_resource(Flagship(ship));
}
// ANCHOR_END: children

#[test]
fn a_spawned_id_is_real_at_once() {
    let mut world = World::new();
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Startup, build_flagship);
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);

    let ship = world.resource::<Flagship>().0;
    assert!(world.is_alive(ship));
    assert!(world.has_component::<Ship>(ship));
    let engines: Vec<Entity> = world.query::<(Entity, &Engine)>().iter().map(|(e, _)| e).collect();
    assert_eq!(engines.len(), 2);
    for engine in engines {
        assert!(world.has_relation(engine, ChildOf, ship));
    }
}

#[test]
fn any_world_operation() {
    let mut world = World::new();
    // ANCHOR: add
    let mut commands = Commands::new();
    commands.add(|world: &mut World| {
        world.spawn_many(3, |_| Health(1));
    });
    commands.apply(&mut world);
    assert_eq!(world.entity_count(), 3);
    // ANCHOR_END: add
}
