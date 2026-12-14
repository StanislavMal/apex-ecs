//! A prefab is JSON, so it must be read and written through a component's text serde pair,
//! whichever pair the component was registered with first. `register_component_serde` registers
//! a binary pair first (with the JSON one beside it): a prefab that used the first pair failed
//! to capture such a component, and - worse - read its JSON bytes as binary without a word,
//! loading `{"current":1,"max":2}` as some other value.

use apex_core::prelude::*;
use apex_serialization::{PrefabLoader, SerializationError, WorldSerializer};
use serde::{Deserialize, Serialize};

#[derive(Component, Serialize, Deserialize, Debug, Clone, PartialEq)]
struct Health {
    current: u32,
    max: u32,
}

fn world_with_binary_first_registration() -> World {
    let mut world = World::new();
    world.register_component_serde::<Health>();
    world
}

#[test]
fn a_prefab_reads_its_json_through_the_text_pair() {
    let mut world = world_with_binary_first_registration();
    let mut prefabs = PrefabLoader::new();
    let type_name = std::any::type_name::<Health>();
    let json = format!(
        r#"{{ "name": "Orc", "components": [
            {{ "type_name": "{type_name}", "value": {{ "current": 1, "max": 2 }} }}
        ] }}"#
    );
    let orc = prefabs.load_json(&json).unwrap().clone();
    let entity = prefabs.instantiate(&mut world, &orc, &[], None, None).unwrap();
    assert_eq!(world.get::<Health>(entity), Some(&Health { current: 1, max: 2 }));
}

#[test]
fn a_prefab_taken_from_an_entity_writes_json_and_comes_back_equal() {
    let mut world = world_with_binary_first_registration();
    let original = world.spawn((Health { current: 7, max: 10 },));

    let manifest = WorldSerializer::entity_to_prefab(&world, original).unwrap();
    let written = &manifest.components[0].value;
    assert_eq!(written, &serde_json::json!({ "current": 7, "max": 10 }));

    let copy = PrefabLoader::new().instantiate(&mut world, &manifest, &[], None, None).unwrap();
    assert_eq!(world.get::<Health>(copy), Some(&Health { current: 7, max: 10 }));
}

#[derive(Component, Debug, Clone, PartialEq)]
struct Opaque(u8);

#[test]
fn a_component_with_no_text_form_is_refused_by_name() {
    let mut world = World::new();
    // A context-dependent pair that writes only its own binary format.
    world.register_component_serde_with::<Opaque>(apex_core::ComponentSerdeFns {
        serialize_fn: |_ptr, _ctx| Ok(vec![0]),
        deserialize_fn: |bytes, _ctx| Ok(bytes.to_vec()),
        format: "opaque-binary",
    });
    let entity = world.spawn((Opaque(3),));
    match WorldSerializer::entity_to_prefab(&world, entity) {
        Err(SerializationError::PayloadFormat { type_name, registered, .. }) => {
            assert!(type_name.ends_with("Opaque"));
            assert_eq!(registered, "opaque-binary");
        }
        other => panic!("expected PayloadFormat, got {other:?}"),
    }
}
