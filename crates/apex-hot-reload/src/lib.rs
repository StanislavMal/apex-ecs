//! Hot reload of data files into a running world: a config edited in a text editor becomes the
//! new value of its resource, a prefab edited on disk respawns its instances. Nothing restarts
//! and no code is reloaded - only data, through `serde::Deserialize` or a loader of your own.
//!
//! # Architecture
//!
//! ```text
//!   FileWatcher (notify, its own thread)
//!       │  changed paths, debounced
//!       ▼
//!   AssetRegistry::process_changes()
//!       │  AssetChange { id, path } for the registered files
//!       ▼
//!   HotReloadPlugin::apply_changes(&mut world)    ← once a frame, before the scheduler
//!       │  rereads the file with its loader
//!       ▼
//!   World::insert_resource::<T>(new_value)
//! ```
//!
//! [`HotReloadPlugin`] does all of this for configs. For prefabs, [`PrefabPlugin`] takes the
//! [`AssetChange`]s of a [`FileWatcher`] and an [`AssetRegistry`] of your own.
//!
//! # Usage
//!
//! ```ignore
//! let mut hot = HotReloadPlugin::with_default_debounce(Path::new("assets/"))?;
//!
//! // Load the config file as a PhysicsConfig resource, and keep watching it.
//! hot.watch_config::<PhysicsConfig>(Path::new("assets/physics.json"), &mut world)?;
//!
//! // In the game loop:
//! loop {
//!     hot.apply_changes(&mut world); // nothing to do when no file changed
//!     scheduler.run(&mut world);
//! }
//! ```
#![warn(missing_docs)]

pub mod asset_registry;
pub mod watcher;
pub mod plugin;
pub mod prefab_plugin;

pub use asset_registry::{AssetId, AssetRegistry, AssetChange};
pub use watcher::FileWatcher;
pub use plugin::{HotReloadPlugin, HotReloadError, ConfigLoader};
pub use prefab_plugin::{PrefabPlugin, PrefabAsset, PrefabInstance};