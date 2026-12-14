//! Component hooks run a function whenever a component comes, changes value or goes, however that
//! happens. `on_insert` runs after a value of `T` is written; `on_replace` runs before a value of
//! `T` is overwritten or removed, while it is still readable; `on_remove` runs before `T` leaves
//! the entity (`on_add`, not used here, runs when `T` first appears). Here they keep a
//! name-to-entity index in step with the world, so systems can look entities up by name.
//!
//! Run: cargo run -p apex-examples --example component_hooks

use std::collections::HashMap;

use apex_core::prelude::*;
use apex_scheduler::prelude::*;

#[derive(Component)]
struct Name(&'static str);

/// The name of the crew member this one follows.
#[derive(Component)]
struct Follows(&'static str);

#[derive(Default)]
struct NameIndex(HashMap<&'static str, Entity>);

/// Runs after a `Name` was written on `entity`: by spawn, by `insert` - new or over an old name -
/// from commands alike.
fn index_name(world: &mut World, entity: Entity) {
    let name = world.get::<Name>(entity).unwrap().0;
    world.resource_mut::<NameIndex>().0.insert(name, entity);
}

/// Runs before a `Name` is overwritten or removed. The old value is still there to read.
fn unindex_name(world: &mut World, entity: Entity) {
    let name = world.get::<Name>(entity).unwrap().0;
    world.resource_mut::<NameIndex>().0.remove(name);
}

/// Runs before `entity` loses its `Name` - here, when it is despawned.
fn farewell(world: &mut World, entity: Entity) {
    println!("  {} leaves the crew", world.get::<Name>(entity).unwrap().0);
}

fn spawn_crew(commands: &mut Commands) {
    commands.spawn((Name("Ada"), Follows("Grace")));
    commands.spawn(Name("Grace"));
    commands.spawn((Name("Linus"), Follows("Ada")));
}

/// Resolves each `Follows` through the index instead of searching every entity by name.
fn report_leaders(followers: Query<(&Name, &Follows)>, index: Res<NameIndex>) {
    for (name, follows) in followers.iter() {
        match index.0.get(follows.0) {
            Some(_) => println!("  {} follows {}", name.0, follows.0),
            None => println!("  {} looks for {}, who is gone", name.0, follows.0),
        }
    }
}

fn indexed_names(world: &World) -> Vec<&'static str> {
    let mut names: Vec<_> = world.resource::<NameIndex>().0.keys().copied().collect();
    names.sort();
    names
}

fn main() {
    let mut world = World::new();
    world.insert_resource(NameIndex::default());
    // One hook of each kind per component type; registering a second one panics.
    world.on_insert::<Name>(index_name);
    world.on_replace::<Name>(unindex_name);
    world.on_remove::<Name>(farewell);

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Startup, spawn_crew);
    scheduler.add_systems(StageLabel::Update, report_leaders);
    scheduler.compile_with_world(&world).unwrap();

    println!("frame 1: the crew is spawned through commands");
    scheduler.run(&mut world);
    assert_eq!(indexed_names(&world), ["Ada", "Grace", "Linus"]);

    println!("frame 2: Grace is despawned");
    let grace = world.resource::<NameIndex>().0["Grace"];
    world.despawn(grace);
    scheduler.run(&mut world);
    assert_eq!(indexed_names(&world), ["Ada", "Linus"]);

    // Inserting a new `Name` over the old one renames: `on_replace` unindexes the old name,
    // `on_insert` indexes the new one.
    println!("frame 3: Linus is renamed Torvalds");
    let linus = world.resource::<NameIndex>().0["Linus"];
    world.insert(linus, Name("Torvalds"));
    scheduler.run(&mut world);
    assert_eq!(indexed_names(&world), ["Ada", "Torvalds"]);
    assert_eq!(world.resource::<NameIndex>().0["Torvalds"], linus);
}
