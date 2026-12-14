//! Saves a world and loads it back: a snapshot written as JSON and as binary, restored into a
//! fresh world where every entity gets a new id, and an incremental save that holds only what
//! changed since the last one.
//!
//! Run: cargo run -p apex-examples --example serialization

use apex_core::prelude::*;
use apex_core::WorldRegistrar;
use apex_serialization::{Payloads, SnapshotOptions, WorldSerializer, WorldSnapshot};
use serde::{Deserialize, Serialize};

#[derive(Component, Serialize, Deserialize, Debug, PartialEq)]
struct Name(String);

#[derive(Component, Serialize, Deserialize, Debug, PartialEq)]
struct Position {
    x: f32,
    y: f32,
}

#[derive(Component, Serialize, Deserialize, Debug, PartialEq)]
struct Health {
    current: u32,
    max: u32,
}

/// Runtime state, rebuilt after a load: it is not registered, so it is never saved.
#[derive(Component)]
struct GpuMesh(u64);

/// A resource worth saving.
#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Difficulty(u8);

/// What a save holds. The world that saves and the world that loads must share it.
fn schema() -> WorldRegistrar {
    let mut schema = WorldRegistrar::new();
    schema
        .register_component_serde_json::<Name>()
        .register_component_serde_json::<Position>()
        .register_component_serde_json::<Health>()
        .with(|world| world.register_resource_serde_json::<Difficulty>());
    schema
}

fn main() {
    let mut world = schema().new_world();
    world.insert_resource(Difficulty(2));
    let hero = world.spawn((
        Name("Hero".into()),
        Position { x: 3.0, y: 4.0 },
        Health { current: 100, max: 100 },
        GpuMesh(42),
    ));
    let sword = world.spawn((Name("Sword".into()), Position { x: 3.5, y: 4.0 }));
    world.add_relation(sword, ChildOf, hero); // the sword is carried by the hero
    let wolf = world.spawn((Name("Wolf".into()), Health { current: 30, max: 30 }));

    // One world, two encodings. `to_json` writes a document people can read and diff; `Named`
    // payloads in the binary container are compact and still load after a field is added.
    let text = WorldSerializer::snapshot(&world).unwrap().to_json().unwrap();
    let options = SnapshotOptions { payloads: Payloads::Named, ..Default::default() };
    let binary = WorldSerializer::snapshot_opts(&world, &mut apex_core::NoContext, &options)
        .unwrap()
        .to_binary()
        .unwrap();
    println!(
        "saved 3 entities: JSON {} bytes, binary {} bytes (binary is {:.1}x smaller)",
        text.len(),
        binary.len(),
        text.len() as f64 / binary.len() as f64,
    );

    // Load into another world that already holds an entity, so the saved ids are taken.
    let mut loaded = schema().new_world();
    loaded.spawn(Name("Camera".into()));
    let snapshot = WorldSnapshot::from_binary(&binary).unwrap();
    let ids = WorldSerializer::restore(&mut loaded, &snapshot).unwrap(); // saved index -> new entity
    let (new_hero, new_sword) = (ids[&hero.index()], ids[&sword.index()]);
    println!("loaded: hero {hero} is now {new_hero}, sword {sword} is now {new_sword}");

    assert_ne!(new_hero, hero);
    assert_eq!(loaded.entity_count(), 4); // restore adds to the world: the camera stays
    assert_eq!(loaded.get::<Health>(new_hero), Some(&Health { current: 100, max: 100 }));
    assert!(loaded.get::<GpuMesh>(new_hero).is_none()); // not registered, not saved
    println!("loaded: mesh handle {} was not saved, rebuild it", world.get::<GpuMesh>(hero).unwrap().0);
    assert_eq!(*loaded.resource::<Difficulty>(), Difficulty(2));

    // The relation points at the hero's new id, not at whatever now holds the old one.
    let carrier = loaded.target_of(new_sword, ChildOf);
    println!("loaded: the sword is carried by {}", loaded.get::<Name>(carrier.unwrap()).unwrap().0);
    assert_eq!(carrier, Some(new_hero));

    // An incremental save: the diff between the last snapshot and the world as it is now.
    let last_save = WorldSerializer::snapshot(&world).unwrap();
    world.get_mut::<Health>(hero).unwrap().current = 60;
    world.despawn(wolf);
    let diff = WorldSerializer::diff(&last_save, &world).unwrap();
    println!(
        "diff: {} entity modified, {} removed, {} bytes against {} for a full save",
        diff.modified_components.len(),
        diff.removed_entities.len(),
        diff.to_binary().unwrap().len(),
        last_save.to_binary().unwrap().len(),
    );
    assert_eq!(diff.modified_components.len(), 1); // the hero's Health, nothing else
    assert_eq!(diff.removed_entities, vec![wolf.index()]);

    // The last full save plus the diff gives the current state.
    let current = WorldSerializer::apply_diff_to_snapshot(&last_save, &diff).unwrap();
    let mut replayed = schema().new_world();
    WorldSerializer::restore(&mut replayed, &current).unwrap();
    let mut alive = Vec::new();
    replayed.query::<(&Name, &Health)>().for_each(|_, (name, health)| {
        println!("replayed: {} has {}/{} hp", name.0, health.current, health.max);
        alive.push((name.0.clone(), health.current));
    });
    assert_eq!(alive, [("Hero".to_string(), 60)]); // the wolf is gone, the hero is hurt
}
