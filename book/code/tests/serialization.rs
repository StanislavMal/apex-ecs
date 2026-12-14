//! The code of the chapter "Serialization" (`book/src/serialization.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.

// ANCHOR: imports
use apex_core::prelude::*;
use apex_core::{MapEntities, WorldRegistrar};
use apex_serialization::{
    Payloads, PrefabLoader, SerializationError, SnapshotOptions, WorldSerializer, WorldSnapshot,
};
use serde::{Deserialize, Serialize};
// ANCHOR_END: imports

// ANCHOR: types
#[derive(Component, Serialize, Deserialize, Debug, PartialEq)]
struct Name(String);

#[derive(Component, Serialize, Deserialize, Debug, PartialEq)]
struct Health {
    hp: u32,
}

#[derive(Component, Serialize, Deserialize)]
struct Flagship; // a marker: its presence is all it says

#[derive(Component)]
struct GpuMesh(u64); // runtime state: rebuilt after a load, never saved

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Difficulty(u8);

#[derive(Clone, Copy)]
struct Tows; // a relation kind of our own: a tug tows a barge
impl RelationKind for Tows {}
// ANCHOR_END: types

// ANCHOR: register
fn schema() -> WorldRegistrar {
    let mut schema = WorldRegistrar::new();
    schema
        .register_component_serde_json::<Name>()
        .register_component_serde_json::<Health>()
        .register_component_serde_json::<Flagship>()
        .register_relation_kind::<Tows>()
        .with(|world| world.register_resource_serde_json::<Difficulty>());
    schema
}
// ANCHOR_END: register

fn ship_world() -> World {
    let mut world = schema().new_world();
    world.insert_resource(Difficulty(3));
    let ship = world.spawn((Name("Ship".into()), Health { hp: 100 }, GpuMesh(7)));
    let mast = world.spawn(Name("Mast".into()));
    let sail = world.spawn(Name("Sail".into()));
    world.add_relation(mast, ChildOf, ship);
    world.add_relation(sail, ChildOf, ship);
    world
}

fn find(world: &World, name: &str) -> Entity {
    let mut found = None;
    world.query::<(Entity, &Name)>().for_each(|_, (entity, n)| {
        if n.0 == name {
            found = Some(entity);
        }
    });
    found.unwrap()
}

#[test]
fn the_document() {
    let mut world = schema().new_world();
    world.insert_resource(Difficulty(3));
    let ship = world.spawn((Name("Ship".into()), Health { hp: 100 }, Flagship));
    let mast = world.spawn(Name("Mast".into()));
    world.add_relation(mast, ChildOf, ship);
    let json = WorldSerializer::snapshot(&world).unwrap().to_json().unwrap();
    // ANCHOR: document
    const DOCUMENT: &str = r#"{
  "format": "apex-world",
  "version": 4,
  "tick": 1,
  "entities": [
    {
      "id": 0,
      "components": {
        "serialization::Name": "Ship",
        "serialization::Health": {"hp":100},
        "serialization::Flagship": null
      }
    },
    {
      "id": 1,
      "components": {
        "serialization::Name": "Mast"
      }
    }
  ],
  "relations": [
    {
      "subject": 1,
      "target": 0,
      "kind": "apex_core::relations::ChildOf"
    }
  ],
  "resources": {
    "serialization::Difficulty": 3
  }
}"#;
    // ANCHOR_END: document
    assert_eq!(String::from_utf8(json).unwrap(), DOCUMENT);
}

#[test]
fn a_plain_registration_defaults_to_binary() {
    let mut world = World::new();
    world.register_component_serde::<Health>();
    world.spawn(Health { hp: 1 });
    let snapshot = WorldSerializer::snapshot(&world).unwrap();
    assert!(!snapshot.entities[0].components[0].is_json());

    let mut world = World::new();
    world.register_component_serde_json::<Health>();
    world.spawn(Health { hp: 1 });
    let snapshot = WorldSerializer::snapshot(&world).unwrap();
    assert!(snapshot.entities[0].components[0].is_json());
}

#[test]
fn save_and_load() -> Result<(), SerializationError> {
    let world = ship_world();
    assert_eq!(world.get::<GpuMesh>(find(&world, "Ship")).map(|mesh| mesh.0), Some(7));
    // ANCHOR: save_load
    let snapshot = WorldSerializer::snapshot(&world)?;
    let bytes: Vec<u8> = snapshot.to_json()?; // write these to a file

    let mut loaded = schema().new_world(); // the same schema as the world that saved
    WorldSerializer::restore(&mut loaded, &WorldSnapshot::from_json(&bytes)?)?;

    let ship = find(&loaded, "Ship");
    assert_eq!(loaded.get::<Health>(ship), Some(&Health { hp: 100 }));
    assert!(loaded.get::<GpuMesh>(ship).is_none()); // not registered, not saved
    assert_eq!(*loaded.resource::<Difficulty>(), Difficulty(3));
    let children: Vec<Entity> = loaded.targets_of(ChildOf, ship).collect();
    assert_eq!(children, vec![find(&loaded, "Mast"), find(&loaded, "Sail")]); // in order
    // ANCHOR_END: save_load
    Ok(())
}

#[test]
fn a_world_that_does_not_know_the_kind_drops_its_relations() {
    let mut world = schema().new_world();
    let tug = world.spawn(Name("Tug".into()));
    let barge = world.spawn(Name("Barge".into()));
    world.add_relation(tug, Tows, barge);
    // ANCHOR: unknown_kind
    let snapshot = WorldSerializer::snapshot(&world).unwrap();
    let mut loaded = World::new(); // registers the components, but not the kind
    loaded.register_component_serde_json::<Name>();
    WorldSerializer::restore(&mut loaded, &snapshot).unwrap();
    let barge = find(&loaded, "Barge");
    assert_eq!(loaded.targets_of(Tows, barge).count(), 0); // the relation is gone
    assert_eq!(loaded.error_handler().counts().warn, 1); // and the loss is reported
    // ANCHOR_END: unknown_kind
}

#[test]
fn every_world_knows_the_hierarchy() {
    let world = ship_world();
    let snapshot = WorldSerializer::snapshot(&world).unwrap();
    let mut loaded = World::new();
    loaded.register_component_serde_json::<Name>();
    loaded.register_component_serde_json::<Health>();
    WorldSerializer::restore(&mut loaded, &snapshot).unwrap();
    let ship = find(&loaded, "Ship");
    assert_eq!(loaded.targets_of(ChildOf, ship).count(), 2);
    assert_eq!(loaded.error_handler().counts().total(), 0);
}

#[test]
fn binary_forms() -> Result<(), SerializationError> {
    let world = ship_world();
    // ANCHOR: binary
    let compact = WorldSerializer::snapshot_opts(
        &world,
        &mut apex_core::NoContext,
        &SnapshotOptions { payloads: Payloads::Named, ..Default::default() },
    )?
    .to_binary()?;
    let text = WorldSerializer::snapshot(&world)?.to_json()?;
    assert!(compact.len() * 3 < text.len());

    let mut loaded = schema().new_world(); // registered for text, reads the binary all the same
    WorldSerializer::restore(&mut loaded, &WorldSnapshot::from_binary(&compact)?)?;
    assert_eq!(loaded.get::<Health>(find(&loaded, "Ship")), Some(&Health { hp: 100 }));
    // ANCHOR_END: binary
    Ok(())
}

mod v1 {
    #[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
    pub struct Health {
        pub hp: u32,
    }
}

mod renamed {
    #[derive(serde::Deserialize, Debug, PartialEq)]
    pub struct Health {
        pub health: u32,
    }
}

mod renamed_with_alias {
    #[derive(serde::Deserialize, Debug, PartialEq)]
    pub struct Health {
        #[serde(alias = "hp")]
        pub health: u32,
    }
}

mod v2 {
    #[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
    pub struct Health {
        pub hp: u32,
        #[serde(default)]
        pub shield: u32,
    }
}

#[test]
fn named_payloads_survive_a_new_field() {
    // ANCHOR: evolve
    let old_save = apex_core::named::to_vec(&v1::Health { hp: 40 }).unwrap();
    let read: v2::Health = apex_core::named::from_slice(&old_save).unwrap();
    assert_eq!(read, v2::Health { hp: 40, shield: 0 }); // a field added with a default

    let new_save = apex_core::named::to_vec(&v2::Health { hp: 40, shield: 5 }).unwrap();
    let read: v1::Health = apex_core::named::from_slice(&new_save).unwrap();
    assert_eq!(read, v1::Health { hp: 40 }); // a field removed

    assert!(apex_core::named::from_slice::<renamed::Health>(&old_save).is_err()); // a field renamed
    let read: renamed_with_alias::Health = apex_core::named::from_slice(&old_save).unwrap();
    assert_eq!(read.health, 40); // ...unless the old name stays as an alias

    let compact = apex_core::binary::to_vec(&v1::Health { hp: 40 }).unwrap();
    assert!(apex_core::binary::from_bytes::<v2::Health>(&compact).is_err()); // postcard: no names
    // ANCHOR_END: evolve
}

// ANCHOR: map_entities
#[derive(Component, Serialize, Deserialize)]
struct Target(Entity);

impl MapEntities for Target {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.0 = map(self.0);
    }
}
// ANCHOR_END: map_entities

#[test]
fn entity_references() -> Result<(), SerializationError> {
    // ANCHOR: map_entities_run
    let mut schema = schema();
    schema.register_component_serde_json::<Target>().with(|world| {
        world.register_map_entities::<Target>();
    });
    let mut world = schema.new_world();
    let ship = world.spawn(Name("Ship".into()));
    world.spawn((Name("Gun".into()), Target(ship)));

    let mut loaded = schema.new_world();
    loaded.spawn(Name("Already here".into())); // the restored ids will differ
    WorldSerializer::restore(&mut loaded, &WorldSerializer::snapshot(&world)?)?;
    let gun = find(&loaded, "Gun");
    assert_eq!(loaded.get::<Target>(gun).unwrap().0, find(&loaded, "Ship"));
    assert_eq!(loaded.entity_count(), 3); // restore adds to the world, it does not replace it
    // ANCHOR_END: map_entities_run
    Ok(())
}

#[derive(Component)]
struct Generated; // rebuilt from its source file on load, so never saved

#[test]
fn part_of_a_world() -> Result<(), SerializationError> {
    let mut world = ship_world();
    // ANCHOR: filter
    let model = world.spawn((Name("Model".into()), Generated));
    let lantern = world.spawn(Name("Lantern".into()));
    world.add_relation(lantern, ChildOf, model); // hangs on a generated entity

    let keep = |e: Entity| !world.has_component::<Generated>(e);
    let snapshot = WorldSerializer::snapshot_with_filter(&world, &mut apex_core::NoContext, &keep)?;
    assert_eq!(snapshot.entity_count(), 4); // Ship, Mast, Sail, Lantern

    // The lantern is saved, its parent is not: it will load unattached. The snapshot says so.
    let dropped = &snapshot.dropped_relations;
    assert_eq!(dropped.len(), 1);
    assert_eq!((dropped[0].subject, dropped[0].target), (lantern, model));
    // ANCHOR_END: filter
    Ok(())
}

#[derive(Component, Serialize, Deserialize)]
struct UnitId(u64);

fn canonical_json(world: &World) -> Vec<u8> {
    // ANCHOR: canonical
    let key = |e: Entity| world.get::<UnitId>(e).unwrap().0;
    let snapshot = WorldSerializer::snapshot_opts(
        world,
        &mut apex_core::NoContext,
        &SnapshotOptions { canonical: Some(&key), ..Default::default() },
    )
    .unwrap();
    // ANCHOR_END: canonical
    snapshot.to_json().unwrap()
}

#[test]
fn canonical_snapshots() {
    // ANCHOR: canonical_run
    let mut schema = schema();
    schema.register_component_serde_json::<UnitId>();

    let mut a = schema.new_world();
    a.spawn((UnitId(1), Health { hp: 10 }));
    a.spawn((UnitId(2), Health { hp: 20 }));

    let mut b = schema.new_world();
    let scratch = b.spawn(Health { hp: 0 });
    b.despawn(scratch);
    b.spawn((UnitId(2), Health { hp: 20 })); // other order, other ids
    b.spawn((UnitId(1), Health { hp: 10 }));

    assert_ne!(WorldSerializer::snapshot(&a).unwrap().to_json().unwrap(),
               WorldSerializer::snapshot(&b).unwrap().to_json().unwrap());
    assert_eq!(canonical_json(&a), canonical_json(&b));

    let mut loaded = schema.new_world();
    let saved = canonical_json(&a);
    WorldSerializer::restore(&mut loaded, &WorldSnapshot::from_json(&saved).unwrap()).unwrap();
    assert_eq!(canonical_json(&loaded), saved); // load, save again: the same bytes
    // ANCHOR_END: canonical_run
}

// ANCHOR: non_finite
#[derive(Component, Serialize, Deserialize)]
struct Cooldown(f64);

#[derive(Component, Serialize, Deserialize, Debug, PartialEq)]
struct Deadline {
    #[serde(with = "apex_core::text::non_finite")]
    at: f64,
}
// ANCHOR_END: non_finite

#[test]
fn non_finite_numbers() {
    // ANCHOR: non_finite_run
    let mut world = World::new();
    world.register_component_serde_json::<Cooldown>();
    world.register_component_serde_json::<Deadline>();
    let never = world.spawn(Cooldown(f64::INFINITY));
    assert!(WorldSerializer::snapshot(&world).is_err()); // JSON has no infinity

    world.despawn(never);
    world.spawn(Deadline { at: f64::INFINITY });
    let bytes = WorldSerializer::snapshot(&world).unwrap().to_json().unwrap();
    let mut loaded = World::new();
    loaded.register_component_serde_json::<Deadline>();
    WorldSerializer::restore(&mut loaded, &WorldSnapshot::from_json(&bytes).unwrap()).unwrap();
    let mut at = None;
    loaded.query::<&Deadline>().for_each(|_, d| at = Some(d.at));
    assert_eq!(at, Some(f64::INFINITY));
    // ANCHOR_END: non_finite_run
}

#[test]
fn diffs() -> Result<(), SerializationError> {
    let mut world = ship_world();
    // ANCHOR: diff
    let before = WorldSerializer::snapshot(&world)?;
    let ship = find(&world, "Ship");
    world.get_mut::<Health>(ship).unwrap().hp = 60;

    let diff = WorldSerializer::diff(&before, &world)?;
    assert_eq!(diff.modified_components.len(), 1); // one entity...
    assert_eq!(diff.modified_components[0].1.len(), 1); // ...and of it, Health only
    assert!(diff.added_entities.is_empty() && diff.removed_entities.is_empty());

    let after = WorldSerializer::apply_diff_to_snapshot(&before, &diff)?;
    let mut loaded = schema().new_world();
    WorldSerializer::restore(&mut loaded, &after)?;
    assert_eq!(loaded.get::<Health>(find(&loaded, "Ship")), Some(&Health { hp: 60 }));
    // ANCHOR_END: diff
    Ok(())
}

#[test]
fn prefabs() {
    // ANCHOR: prefab
    let mut world = schema().new_world();
    let mut prefabs = PrefabLoader::new();
    let orc = prefabs
        .load_json(
            r#"{
                "name": "Orc",
                "components": [
                    { "type_name": "serialization::Name",   "value": "Orc" },
                    { "type_name": "serialization::Health", "value": { "hp": 30 } }
                ],
                "children": [
                    { "name": "Club", "components": [
                        { "type_name": "serialization::Name", "value": "Club" }
                    ] }
                ]
            }"#,
        )
        .unwrap()
        .clone();

    let first = prefabs.instantiate(&mut world, &orc, &[], None, None).unwrap();
    let second = prefabs.instantiate(&mut world, &orc, &[], None, None).unwrap();
    assert_ne!(first, second);
    assert_eq!(world.get::<Health>(second), Some(&Health { hp: 30 }));
    let club = world.targets_of(ChildOf, second).next().unwrap();
    assert_eq!(world.get::<Name>(club), Some(&Name("Club".into())));
    // ANCHOR_END: prefab
}

// ANCHOR: prefab_param
struct OrcHealth; // a template parameter that sets a prefab's component

impl TemplateParam for OrcHealth {
    type Value = Health;
    fn component_type_name() -> &'static str {
        std::any::type_name::<Health>() // "serialization::Health", as the prefab writes it
    }
}
// ANCHOR_END: prefab_param

#[test]
fn prefab_parameters() {
    let mut world = schema().new_world();
    let mut prefabs = PrefabLoader::new();
    let orc = prefabs
        .load_json(
            r#"{
                "name": "Orc",
                "components": [
                    { "type_name": "serialization::Name",   "value": "Orc" },
                    { "type_name": "serialization::Health", "value": { "hp": 30 } }
                ],
                "children": [
                    { "name": "Shield", "components": [
                        { "type_name": "serialization::Health", "value": { "hp": 5 } }
                    ] }
                ]
            }"#,
        )
        .unwrap()
        .clone();
    // ANCHOR: prefab_param_run
    let params = TemplateParams::new().set::<OrcHealth>(Health { hp: 60 });
    let chief = prefabs.instantiate(&mut world, &orc, &[], None, Some(&params)).unwrap();
    assert_eq!(world.get::<Health>(chief), Some(&Health { hp: 60 }));
    let shield = world.targets_of(ChildOf, chief).next().unwrap();
    assert_eq!(world.get::<Health>(shield), Some(&Health { hp: 5 })); // the root only

    world.register_template("orc", orc); // a prefab is a template too
    let boss = world.spawn_template_with("orc", &params).unwrap();
    assert_eq!(world.get::<Health>(boss), Some(&Health { hp: 60 }));
    // ANCHOR_END: prefab_param_run
}

#[test]
fn prefab_from_the_world() {
    let world = ship_world();
    // ANCHOR: to_prefab
    let ship = find(&world, "Ship");
    let prefab = WorldSerializer::hierarchy_to_prefab(&world, ship).unwrap();

    let mut other = schema().new_world();
    let copy = PrefabLoader::new().instantiate(&mut other, &prefab, &[], None, None).unwrap();
    assert_eq!(other.targets_of(ChildOf, copy).count(), 2);
    // ANCHOR_END: to_prefab
}
