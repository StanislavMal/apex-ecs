//! PrefabPlugin — integration of prefabs with AssetRegistry and hot-reload.
//!
//! Lets you load `.prefab.json` files as assets,
//! automatically track their changes, and reload the cache.
//!
//! # Usage
//!
//! ```ignore
//! use apex_hot_reload::{AssetRegistry, FileWatcher, PrefabPlugin};
//!
//! let dir = Path::new("assets/prefabs/");
//! let mut watcher = FileWatcher::new(dir, Duration::from_millis(100))?;
//! let mut registry = AssetRegistry::new();
//! let mut plugin = PrefabPlugin::new();
//!
//! // Load all prefabs from a directory
//! plugin.load_directory(dir, &mut registry)?;
//!
//! // In the game loop — reread the changed prefabs and respawn their tracked instances
//! let paths: Vec<_> = watcher.poll().into_iter().map(|change| change.path).collect();
//! for change in registry.process_changes(paths.iter()) {
//!     plugin.on_asset_changed(&change)?;
//!     plugin.reapply_asset(&mut world, change.id)?;
//! }
//! ```

use std::{
    collections::HashMap,
    path::Path,
};

use apex_core::entity::Entity;
use apex_core::relations::ChildOf;
use apex_core::world::World;
use apex_serialization::prefab::{PrefabComponent, PrefabLoader, PrefabManifest};

use crate::asset_registry::{AssetChange, AssetId, AssetRegistry};
use crate::plugin::HotReloadError;

/// Spawn context of one tracked prefab instance.
///
/// Stores everything needed to recreate the instance faithfully on hot-reload:
/// its current root [`Entity`], the parent it was spawned under, and the
/// per-instance component overrides. Without this, a reload would collapse
/// N instances (e.g. three goblins in different spots, each with its own
/// parent/overrides) into a single default one at the world root.
#[derive(Debug, Clone)]
pub struct PrefabInstance {
    /// Current root entity of this instance (updated on every reapply).
    pub entity: Entity,
    /// Parent the instance was spawned under (`None` = world root).
    pub parent: Option<Entity>,
    /// Per-instance component overrides applied on top of the manifest.
    pub overrides: Vec<PrefabComponent>,
}

/// An asset representing a loaded prefab.
///
/// Stores the prefab manifest and the list of instances created from it
/// (to support hot-reload — recreating entities when the file changes).
#[derive(Debug, Clone)]
pub struct PrefabAsset {
    /// The prefab manifest (components + children).
    pub manifest: PrefabManifest,
    /// Instances created from this prefab.
    /// Populated by external code on spawn (see [`PrefabPlugin::track_entity`]).
    ///
    /// Each entry keeps its own parent/overrides so hot-reload recreates every
    /// instance in place, not a single collapsed one.
    pub spawned_entities: Vec<PrefabInstance>,
}

/// Plugin for integrating prefabs with AssetRegistry.
///
/// * Scans a directory for `.prefab.json` files
/// * Registers them in `AssetRegistry`
/// * Loads them into `PrefabLoader`
/// * On a file change — reloads the prefab into the cache
pub struct PrefabPlugin {
    /// The internal prefab loader with a cache.
    loader: PrefabLoader,
    /// AssetId → prefab name (for lookup in the loader after reload).
    prefab_names: HashMap<u32, String>,
    /// AssetId → info about the loaded prefab (optional).
    assets: HashMap<u32, PrefabAsset>,
}

impl PrefabPlugin {
    /// An empty plugin: no prefab loaded, nothing tracked.
    pub fn new() -> Self {
        Self {
            loader: PrefabLoader::new(),
            prefab_names: HashMap::new(),
            assets: HashMap::new(),
        }
    }

    /// Load all `.prefab.json` files from the given directory.
    ///
    /// Each file found is:
    /// 1. Registered in `AssetRegistry` (gets an `AssetId`)
    /// 2. Loaded into `PrefabLoader`
    /// 3. The `AssetId → prefab name` mapping is stored
    pub fn load_directory(
        &mut self,
        dir: &Path,
        registry: &mut AssetRegistry,
    ) -> Result<(), HotReloadError> {
        let read_dir = std::fs::read_dir(dir).map_err(|e| HotReloadError::FileRead {
            path: dir.display().to_string(),
            reason: e.to_string(),
        })?;

        for entry in read_dir {
            let entry = entry.map_err(|e| HotReloadError::FileRead {
                path: dir.display().to_string(),
                reason: e.to_string(),
            })?;

            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json")
                && path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.ends_with(".prefab"))
            {
                self.load_file(&path, registry)?;
            }
        }

        Ok(())
    }

    /// Load a single `.prefab.json` file.
    ///
    /// Returns the `AssetId` of the registered asset.
    pub fn load_file(
        &mut self,
        path: &Path,
        registry: &mut AssetRegistry,
    ) -> Result<AssetId, HotReloadError> {
        let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let id = registry.register(canonical.clone());

        // Read and load into PrefabLoader
        let content = std::fs::read_to_string(path).map_err(|e| HotReloadError::FileRead {
            path: path.display().to_string(),
            reason: e.to_string(),
        })?;

        // Route through the load choke point so an older-version prefab migrates
        // up to current (mirrors the loader cache / editor read paths).
        let manifest = PrefabManifest::from_json_str(&content).map_err(|e| {
            HotReloadError::Deserialize {
                path: path.display().to_string(),
                reason: e.to_string(),
            }
        })?;

        let prefab_name = manifest.name.clone();

        // Load into the cache
        self.loader
            .load_json(&content)
            .map_err(|e| HotReloadError::Deserialize {
                path: path.display().to_string(),
                reason: e.to_string(),
            })?;

        self.prefab_names.insert(id.0, prefab_name.clone());

        self.assets.insert(
            id.0,
            PrefabAsset {
                manifest,
                spawned_entities: Vec::new(),
            },
        );

        log::debug!(
            "[prefab] loaded `{}` as `{}` (AssetId={})",
            path.display(),
            prefab_name,
            id.0
        );

        Ok(id)
    }

    /// Handle a change to a prefab file.
    ///
    /// Reloads the prefab into the `PrefabLoader` cache.
    /// If the prefab was loaded — updates the manifest in `assets`.
    ///
    /// **Does not recreate entities** — use [`reapply_asset`](PrefabPlugin::reapply_asset)
    /// after calling this method if you need to recreate entities from the updated prefab.
    pub fn on_asset_changed(&mut self, change: &AssetChange) -> Result<(), HotReloadError> {
        let path = &change.path;

        let content = std::fs::read_to_string(path).map_err(|e| HotReloadError::FileRead {
            path: path.display().to_string(),
            reason: e.to_string(),
        })?;

        // Reload into the cache (load_json overwrites the existing prefab)
        self.loader
            .load_json(&content)
            .map_err(|e| HotReloadError::Deserialize {
                path: path.display().to_string(),
                reason: e.to_string(),
            })?;

        // Update the manifest in assets (migrating an older version on the way in)
        if let Ok(manifest) = PrefabManifest::from_json_str(&content) {
            let prefab_name = manifest.name.clone();
            if let Some(asset) = self.assets.get_mut(&change.id.0) {
                asset.manifest = manifest;
            }
            self.prefab_names.insert(change.id.0, prefab_name);
        }

        log::info!(
            "[prefab] reloaded `{}` (AssetId={})",
            path.display(),
            change.id.0
        );

        Ok(())
    }

    /// Get a reference to the internal PrefabLoader.
    pub fn loader(&self) -> &PrefabLoader {
        &self.loader
    }

    /// Get a mutable reference to the internal PrefabLoader.
    pub fn loader_mut(&mut self) -> &mut PrefabLoader {
        &mut self.loader
    }

    /// Get info about a prefab asset by AssetId.
    pub fn get_asset(&self, id: AssetId) -> Option<&PrefabAsset> {
        self.assets.get(&id.0)
    }

    /// Get a mutable reference to a prefab asset.
    pub fn get_asset_mut(&mut self, id: AssetId) -> Option<&mut PrefabAsset> {
        self.assets.get_mut(&id.0)
    }

    /// Prefab name by AssetId.
    pub fn prefab_name(&self, id: AssetId) -> Option<&str> {
        self.prefab_names.get(&id.0).map(|s| s.as_str())
    }

    /// Number of loaded prefabs.
    pub fn len(&self) -> usize {
        self.loader.len()
    }

    /// Whether no prefab is loaded.
    pub fn is_empty(&self) -> bool {
        self.loader.is_empty()
    }

    /// Add an entity to the tracked list for the given prefab.
    ///
    /// On a call to [`reapply_asset`](PrefabPlugin::reapply_asset) all tracked entities
    /// will be despawned and recreated from the updated manifest.
    ///
    /// This records the instance with no parent and no overrides. When the
    /// instance was spawned under a parent or with per-instance overrides, use
    /// [`track_entity_with`](PrefabPlugin::track_entity_with) so hot-reload can
    /// restore that context.
    pub fn track_entity(&mut self, id: AssetId, entity: Entity) {
        self.track_entity_with(id, entity, None, Vec::new());
    }

    /// Track a spawned instance together with its full spawn context.
    ///
    /// `parent` and `overrides` are the exact arguments the instance was
    /// spawned with (via `PrefabLoader::instantiate`). They are replayed on
    /// [`reapply_asset`](PrefabPlugin::reapply_asset) so every instance is
    /// recreated in place — under its parent and with its overrides — instead
    /// of collapsing all instances into one default root entity.
    pub fn track_entity_with(
        &mut self,
        id: AssetId,
        entity: Entity,
        parent: Option<Entity>,
        overrides: Vec<PrefabComponent>,
    ) {
        if let Some(asset) = self.assets.get_mut(&id.0) {
            asset.spawned_entities.push(PrefabInstance {
                entity,
                parent,
                overrides,
            });
        }
    }

    /// Recreate all instances of a prefab by `AssetId`.
    ///
    /// Every tracked instance is instantiated again from the reloaded manifest, **with its own
    /// parent and overrides**, and then the old root entities are despawned together with their
    /// children. The tracking list holds the new roots, so the next reload finds them. If the
    /// prefab had N instances (three goblins in different spots), it still has N afterwards - not
    /// one collapsed default at the world root.
    ///
    /// # Errors
    ///
    /// When an instance cannot be instantiated (the edited prefab names a component the world
    /// does not know, say), the new instances made so far are despawned, the old ones are left in
    /// the world and in the tracking list, and the error is returned: a broken edit leaves the
    /// scene as it was.
    pub fn reapply_asset(&mut self, world: &mut World, id: AssetId) -> Result<(), HotReloadError> {
        let prefab_name = self
            .prefab_names
            .get(&id.0)
            .ok_or_else(|| HotReloadError::Deserialize {
                path: "unknown".to_string(),
                reason: format!("prefab with AssetId={} not found", id.0),
            })?
            .clone();

        // Take the tracked instances out so we can borrow `self.loader` mutably
        // while iterating. Each instance carries its own spawn context.
        let instances = match self.assets.get_mut(&id.0) {
            Some(asset) => std::mem::take(&mut asset.spawned_entities),
            None => Vec::new(),
        };

        // Nothing tracked yet — reloading the manifest is enough; there is no
        // instance to recreate. (Manifest was already refreshed by
        // `on_asset_changed`; the cache holds the latest version.)
        if instances.is_empty() {
            return Ok(());
        }

        // Build every new instance BEFORE touching the old ones: if one fails, the new ones made so
        // far are removed and the old instances stay in the world and in the tracking list, so a
        // broken edit of the prefab file leaves the scene as it was instead of half rebuilt.
        let mut new_instances = Vec::with_capacity(instances.len());
        let mut failure = None;
        for inst in &instances {
            let Some(manifest) = self.loader.get(&prefab_name) else {
                failure = Some(HotReloadError::Deserialize {
                    path: "unknown".to_string(),
                    reason: format!("prefab `{}` not found in cache after reload", prefab_name),
                });
                break;
            };
            match self.loader.instantiate(world, manifest, &inst.overrides, inst.parent, None) {
                Ok(new_entity) => new_instances.push(PrefabInstance {
                    entity: new_entity,
                    parent: inst.parent,
                    overrides: inst.overrides.clone(),
                }),
                Err(e) => {
                    failure = Some(HotReloadError::Deserialize {
                        path: "unknown".to_string(),
                        reason: e.to_string(),
                    });
                    break;
                }
            }
        }
        if let Some(error) = failure {
            for created in &new_instances {
                world.despawn_recursive(ChildOf, created.entity);
            }
            if let Some(asset) = self.assets.get_mut(&id.0) {
                asset.spawned_entities = instances;
            }
            return Err(error);
        }

        // All rebuilt: now the old roots go (recursively, together with their children).
        for inst in &instances {
            world.despawn_recursive(ChildOf, inst.entity);
        }

        let count = new_instances.len();

        // Store the rebuilt instance list (with fresh root entities).
        if let Some(asset) = self.assets.get_mut(&id.0) {
            asset.spawned_entities = new_instances;
        }

        log::info!(
            "[prefab] reapplied `{}` (AssetId={}) — respawned {} instance(s)",
            prefab_name,
            id.0,
            count,
        );

        Ok(())
    }

    /// Recreate all entities from all registered prefabs.
    ///
    /// Useful for a full scene refresh after bulk changes.
    pub fn reapply_all(&mut self, world: &mut World) -> Result<(), HotReloadError> {
        let ids: Vec<AssetId> = self.prefab_names.keys().copied().map(AssetId).collect();
        for id in ids {
            self.reapply_asset(world, id)?;
        }
        Ok(())
    }
}

impl Default for PrefabPlugin {
    fn default() -> Self {
        Self::new()
    }
}

// ── Tests ────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use apex_core::relations::ChildOf;
    use apex_core::world::World;

    /// Minimal serializable component for the E4 test. Hand-implements
    /// `Component` (the derive macro is not a dependency of this crate).
    /// Its `value` is what we override per-instance and assert survives reload.
    #[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Tag {
        value: i32,
    }
    impl apex_core::component::Component for Tag {}

    /// Build a self-contained `.prefab.json` for `Tag` with a default value.
    /// The `type_name` must equal `std::any::type_name::<Tag>()` (that is how
    /// the registry names hand-registered components).
    fn tag_prefab_json(name: &str, default_value: i32) -> String {
        format!(
            r#"{{ "name": "{name}", "components": [ {{ "type_name": "{ty}", "value": {{ "value": {v} }} }} ] }}"#,
            name = name,
            ty = std::any::type_name::<Tag>(),
            v = default_value,
        )
    }

    /// One `PrefabComponent` override setting `Tag.value`.
    fn tag_override(value: i32) -> PrefabComponent {
        PrefabComponent {
            type_name: std::any::type_name::<Tag>().to_string(),
            value: serde_json::json!({ "value": value }),
        }
    }

    /// E4 regression: hot-reloading a prefab with N tracked instances must
    /// recreate all N (each under its own parent, with its own overrides) —
    /// not collapse them into a single default instance at the world root.
    #[test]
    fn reapply_preserves_all_instances_with_parent_and_overrides() {
        let mut world = World::new();
        world.register_component_serde_json::<Tag>();

        let mut plugin = PrefabPlugin::new();
        let mut registry = AssetRegistry::new();

        // Write the prefab file and register it.
        let dir = apex_test_dir::TestDir::new("apex_prefab_e4");
        let file_path = dir.join("goblin.prefab.json");
        std::fs::write(&file_path, tag_prefab_json("Goblin", 0)).unwrap();
        let id = plugin.load_file(&file_path, &mut registry).unwrap();

        // Three parents in the world (distinct "spots"), each hosting one goblin
        // with its own override value.
        let parents = [world.spawn(()), world.spawn(()), world.spawn(())];
        let override_vals = [11, 22, 33];

        let manifest = plugin.loader().get("Goblin").unwrap().clone();
        for (parent, &ov) in parents.iter().zip(override_vals.iter()) {
            let overrides = vec![tag_override(ov)];
            let e = plugin
                .loader()
                .instantiate(&mut world, &manifest, &overrides, Some(*parent), None)
                .unwrap();
            plugin.track_entity_with(id, e, Some(*parent), overrides);
        }

        // Sanity: three instances tracked, each with correct parent + value.
        assert_eq!(plugin.get_asset(id).unwrap().spawned_entities.len(), 3);
        for (inst, (&parent, &ov)) in plugin
            .get_asset(id)
            .unwrap()
            .spawned_entities
            .iter()
            .zip(parents.iter().zip(override_vals.iter()))
        {
            assert_eq!(world.target_of(inst.entity, ChildOf), Some(parent));
            assert_eq!(world.get::<Tag>(inst.entity), Some(&Tag { value: ov }));
        }

        // Hot-reload: bump the prefab default (irrelevant — overrides win) and reapply.
        std::fs::write(&file_path, tag_prefab_json("Goblin", 999)).unwrap();
        plugin
            .on_asset_changed(&AssetChange { id, path: file_path.clone() })
            .unwrap();
        plugin.reapply_asset(&mut world, id).unwrap();

        // Still THREE instances (E4: not collapsed to one).
        let instances = &plugin.get_asset(id).unwrap().spawned_entities;
        assert_eq!(instances.len(), 3, "reapply collapsed instances");

        // Each recreated instance kept its parent and its override value.
        let mut seen_vals = Vec::new();
        for inst in instances {
            let parent = world
                .target_of(inst.entity, ChildOf)
                .expect("recreated instance lost its parent");
            assert!(parents.contains(&parent), "recreated under an unknown parent");
            let tag = world.get::<Tag>(inst.entity).expect("recreated instance lost Tag");
            // Override must win over the reloaded default (999).
            assert_ne!(tag.value, 999, "override was lost — reverted to reloaded default");
            seen_vals.push(tag.value);
        }
        seen_vals.sort();
        assert_eq!(seen_vals, vec![11, 22, 33], "per-instance overrides not preserved");
    }

    /// A reload that fails on one instance must leave the scene as it was: the instances rebuilt
    /// before the failure are removed, the old ones stay alive and stay tracked. Before, the old
    /// roots were despawned first and the tracking list was dropped on the error.
    #[test]
    fn a_failed_reapply_leaves_the_old_instances_in_place() {
        let mut world = World::new();
        world.register_component_serde_json::<Tag>();
        let mut plugin = PrefabPlugin::new();
        let mut registry = AssetRegistry::new();
        let dir = apex_test_dir::TestDir::new("apex_prefab_reapply_rollback");
        let file_path = dir.join("goblin.prefab.json");
        std::fs::write(&file_path, tag_prefab_json("Goblin", 0)).unwrap();
        let id = plugin.load_file(&file_path, &mut registry).unwrap();

        let manifest = plugin.loader().get("Goblin").unwrap().clone();
        let mut old = Vec::new();
        for value in [1, 2, 3] {
            let overrides = vec![tag_override(value)];
            let e = plugin.loader().instantiate(&mut world, &manifest, &overrides, None, None).unwrap();
            old.push(e);
            // The second instance is tracked with an override the world cannot read, so the
            // reload rebuilds the first and fails on the second.
            let tracked = if value == 2 {
                vec![PrefabComponent {
                    type_name: "no::such::Component".to_string(),
                    value: serde_json::json!(0),
                }]
            } else {
                overrides
            };
            plugin.track_entity_with(id, e, None, tracked);
        }
        let entities_before = world.entity_count();

        assert!(plugin.reapply_asset(&mut world, id).is_err());

        assert_eq!(world.entity_count(), entities_before, "a rebuilt instance was left behind");
        for (&e, value) in old.iter().zip([1, 2, 3]) {
            assert!(world.is_alive(e), "an old instance was despawned");
            assert_eq!(world.get::<Tag>(e), Some(&Tag { value }));
        }
        let tracked: Vec<Entity> =
            plugin.get_asset(id).unwrap().spawned_entities.iter().map(|i| i.entity).collect();
        assert_eq!(tracked, old, "the tracking list was lost");
    }

    #[test]
    fn prefab_plugin_new_is_empty() {
        let plugin = PrefabPlugin::new();
        assert!(plugin.is_empty());
        assert_eq!(plugin.len(), 0);
    }

    #[test]
    fn prefab_plugin_load_from_str() {
        let mut plugin = PrefabPlugin::new();
        let mut registry = AssetRegistry::new();

        // Create a temporary .prefab.json file
        let dir = apex_test_dir::TestDir::new("apex_prefab");
        let file_path = dir.join("test_entity.prefab.json");

        let json = r#"{
            "name": "TestEntity",
            "components": [
                { "type_name": "test::Health", "value": { "current": 100, "max": 100 } }
            ]
        }"#;

        std::fs::write(&file_path, json).unwrap();

        let id = plugin.load_file(&file_path, &mut registry).unwrap();
        assert!(plugin.loader().has("TestEntity"));
        assert_eq!(plugin.prefab_name(id), Some("TestEntity"));
    }

    #[test]
    fn prefab_plugin_reload_updates_cache() {
        let mut plugin = PrefabPlugin::new();
        let mut registry = AssetRegistry::new();

        let dir = apex_test_dir::TestDir::new("apex_prefab_reload");
        let file_path = dir.join("reload_test.prefab.json");

        // First version
        std::fs::write(
            &file_path,
            r#"{"name": "V1", "components": []}"#,
        )
        .unwrap();

        let id = plugin.load_file(&file_path, &mut registry).unwrap();
        assert!(plugin.loader().has("V1"));

        // Second version — overwrite the file
        std::fs::write(
            &file_path,
            r#"{"name": "V2", "components": []}"#,
        )
        .unwrap();

        let change = AssetChange {
            id,
            path: file_path.clone(),
        };
        plugin.on_asset_changed(&change).unwrap();

        // After reload — the name must update
        assert!(plugin.loader().has("V2"));
        assert_eq!(plugin.prefab_name(id), Some("V2"));
    }

    #[test]
    fn prefab_plugin_load_directory() {
        let mut plugin = PrefabPlugin::new();
        let mut registry = AssetRegistry::new();

        let dir = apex_test_dir::TestDir::new("apex_prefab_dir");

        // Create several prefab files
        std::fs::write(
            dir.join("a.prefab.json"),
            r#"{"name": "A", "components": []}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("b.prefab.json"),
            r#"{"name": "B", "components": []}"#,
        )
        .unwrap();

        // Not a prefab file — ignored
        std::fs::write(dir.join("not_prefab.json"), r#"{}"#).unwrap();

        plugin.load_directory(&dir, &mut registry).unwrap();
        assert_eq!(plugin.len(), 2);
        assert!(plugin.loader().has("A"));
        assert!(plugin.loader().has("B"));
    }
}
