//! Saving an ECS world and loading it back: a whole world as a snapshot ([`WorldSnapshot`]), the
//! change between two of them as a diff ([`WorldDiff`]), and an entity with its children as a
//! prefab ([`PrefabManifest`]). [`WorldSerializer`] does the work.
//!
//! # What is saved
//!
//! Only what you register. A world holds state worth saving (a position, health, a name) next to
//! state that is rebuilt on every run (a GPU handle, a physics body), and only the first kind
//! belongs in a save. Components and resources that implement `Serialize` and `Deserialize` are
//! registered with `register_component_serde_json` / `register_resource_serde_json` (text by
//! default) or `register_component_serde` / `register_resource_serde` (compact binary by
//! default); everything else is skipped. Every snapshot can still choose its own payload format
//! ([`Payloads`]).
//!
//! # Usage
//!
//! ```ignore
//! // Saving
//! let snapshot = WorldSerializer::snapshot(&world)?;
//! let json = snapshot.to_json()?;
//! std::fs::write("save.json", &json)?;
//!
//! // Loading
//! let json = std::fs::read("save.json")?;
//! let snapshot = WorldSnapshot::from_json(&json)?;
//! let entity_map = WorldSerializer::restore(&mut world, &snapshot)?;
//! // entity_map: saved entity index -> new Entity, for patching external references
//! ```
#![warn(missing_docs)]

pub mod prefab;
pub mod snapshot;
pub mod serializer;
pub(crate) mod wire;
pub(crate) mod legacy;

pub use prefab::{PrefabManifest, PrefabComponent, PrefabChild, PrefabLoader, PrefabError};
pub use snapshot::{
    ComponentSnapshot, DataFormat, EntitySnapshot, RelationSnapshot, ResourceSnapshot, SaveFormat,
    WorldDiff, WorldSnapshot,
};
pub use serializer::{
    Payloads, RestoreEntityMap, SerializationError, SnapshotOptions, WorldSerializer,
};