//! The code of the chapter "Hot reload" (`book/src/hot-reload.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.
//!
//! The file watcher is the operating system's, so a change arrives after some delay: the tests
//! wait for it frame by frame, as a game loop would, with a generous limit.

use std::path::Path;
use std::time::{Duration, Instant};

// ANCHOR: imports
use apex_core::prelude::*;
use apex_hot_reload::{AssetRegistry, ConfigLoader, FileWatcher, HotReloadError, HotReloadPlugin, PrefabPlugin};
use serde::Deserialize;
// ANCHOR_END: imports

const LIMIT: Duration = Duration::from_secs(10);

/// Run `frame` until it reports something or the limit passes.
fn frames_until<T>(mut frame: impl FnMut() -> Vec<T>) -> Vec<T> {
    let start = Instant::now();
    loop {
        let out = frame();
        if !out.is_empty() || start.elapsed() > LIMIT {
            return out;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The watcher needs a moment to arm before the first write it should see.
fn let_the_watcher_arm() {
    std::thread::sleep(Duration::from_millis(200));
}

// ANCHOR: config_type
#[derive(Deserialize, Debug, PartialEq)]
struct Physics {
    gravity: f32,
}
// ANCHOR_END: config_type

#[test]
fn configs() -> Result<(), HotReloadError> {
    let dir = apex_test_dir::TestDir::new("book_hot_reload_configs");
    let assets: &Path = &dir;
    std::fs::write(assets.join("physics.json"), r#"{ "gravity": 9.8 }"#).unwrap();

    // ANCHOR: config
    let mut world = World::new();
    let mut hot = HotReloadPlugin::with_default_debounce(assets)?; // watches the directory
    let physics = hot.watch_config::<Physics>(&assets.join("physics.json"), &mut world)?; // loads it now
    assert_eq!(world.resource::<Physics>().gravity, 9.8);
    // ANCHOR_END: config
    let_the_watcher_arm();

    // ANCHOR: frame
    for gravity in ["1.2", "1.4", "1.6"] {
        // an editor saving in several writes
        std::fs::write(assets.join("physics.json"), format!(r#"{{ "gravity": {gravity} }}"#)).unwrap();
    }

    // Once a frame, before the scheduler runs:
    let reloaded = frames_until(|| hot.apply_changes(&mut world));
    assert_eq!(reloaded.len(), 1); // three writes, one reload
    assert_eq!(world.resource::<Physics>().gravity, 1.6);
    // ANCHOR_END: frame

    // ANCHOR: broken
    std::fs::write(assets.join("physics.json"), r#"{ "gravity": "#).unwrap(); // saved mid-edit
    assert!(hot.force_reload(physics, &mut world).is_err()); // the reload fails...
    assert_eq!(world.resource::<Physics>().gravity, 1.6); // ...and the old value stays
    // ANCHOR_END: broken
    Ok(())
}

// ANCHOR: loader
/// A config in `key = value` lines rather than JSON.
struct LinesLoader;

#[derive(Debug, PartialEq)]
struct Volume(f32);

impl ConfigLoader for LinesLoader {
    fn reload(&self, path: &Path, world: &mut World) -> Result<(), HotReloadError> {
        let text = std::fs::read_to_string(path).map_err(|e| HotReloadError::FileRead {
            path: path.display().to_string(),
            reason: e.to_string(),
        })?;
        let volume = text
            .lines()
            .find_map(|line| line.strip_prefix("volume = "))
            .and_then(|value| value.trim().parse().ok())
            .ok_or_else(|| HotReloadError::Deserialize {
                path: path.display().to_string(),
                reason: "no `volume = <number>` line".into(),
            })?;
        world.insert_resource(Volume(volume));
        Ok(())
    }
}
// ANCHOR_END: loader

#[test]
fn a_loader_of_your_own() -> Result<(), HotReloadError> {
    let dir = apex_test_dir::TestDir::new("book_hot_reload_loader");
    let assets: &Path = &dir;
    std::fs::write(assets.join("audio.cfg"), "volume = 0.5\n").unwrap();
    // ANCHOR: loader_run
    let mut world = World::new();
    let mut hot = HotReloadPlugin::with_default_debounce(assets)?;
    hot.watch_config_with_loader(&assets.join("audio.cfg"), &mut world, LinesLoader)?;
    assert_eq!(*world.resource::<Volume>(), Volume(0.5));
    // ANCHOR_END: loader_run
    let_the_watcher_arm();
    std::fs::write(assets.join("audio.cfg"), "volume = 0.25\n").unwrap();
    frames_until(|| hot.apply_changes(&mut world));
    assert_eq!(*world.resource::<Volume>(), Volume(0.25));
    Ok(())
}

#[derive(Component, Deserialize, serde::Serialize, Debug, PartialEq)]
struct Health(u32);

fn orc(hp: u32) -> String {
    format!(r#"{{ "name": "Orc", "components": [ {{ "type_name": "hot_reload::Health", "value": {hp} }} ] }}"#)
}

#[test]
fn prefabs() -> Result<(), HotReloadError> {
    let dir = apex_test_dir::TestDir::new("book_hot_reload_prefabs");
    let assets: &Path = &dir;
    std::fs::write(assets.join("orc.prefab.json"), orc(30)).unwrap();
    let mut world = World::new();
    world.register_component_serde_json::<Health>();

    // ANCHOR: prefabs
    let mut watcher = FileWatcher::new(assets, Duration::from_millis(100)).unwrap();
    let mut files = AssetRegistry::new();
    let mut prefabs = PrefabPlugin::new();
    let orc_file = prefabs.load_file(&assets.join("orc.prefab.json"), &mut files)?;

    // Spawn two orcs, and tell the plugin about them:
    let mut first = None;
    for _ in 0..2 {
        let manifest = prefabs.get_asset(orc_file).unwrap().manifest.clone();
        let orc = prefabs.loader().instantiate(&mut world, &manifest, &[], None, None).unwrap();
        prefabs.track_entity(orc_file, orc);
        first.get_or_insert(orc);
    }
    // ANCHOR_END: prefabs
    let_the_watcher_arm();
    std::fs::write(assets.join("orc.prefab.json"), orc(45)).unwrap();

    // ANCHOR: prefabs_frame
    // Once a frame:
    let changed = frames_until(|| {
        let paths: Vec<_> = watcher.poll().into_iter().map(|change| change.path).collect();
        files.process_changes(paths.iter())
    });
    for change in &changed {
        prefabs.on_asset_changed(change)?; // reread the file
        prefabs.reapply_asset(&mut world, change.id)?; // respawn its instances
    }

    let mut orcs = Vec::new();
    world.query::<&Health>().for_each(|_, health| orcs.push(health.0));
    assert_eq!(orcs, vec![45, 45]);
    assert!(!world.is_alive(first.unwrap())); // new entities, new ids
    // ANCHOR_END: prefabs_frame
    Ok(())
}

#[test]
fn a_directory_of_prefabs() -> Result<(), HotReloadError> {
    let dir = apex_test_dir::TestDir::new("book_hot_reload_directory");
    let assets: &Path = &dir;
    std::fs::write(assets.join("orc.prefab.json"), orc(30)).unwrap();
    std::fs::write(assets.join("physics.json"), r#"{ "gravity": 9.8 }"#).unwrap();
    // ANCHOR: directory
    let mut prefabs = PrefabPlugin::new();
    prefabs.load_directory(assets, &mut AssetRegistry::new())?;
    assert_eq!(prefabs.len(), 1); // orc.prefab.json; physics.json is not a prefab
    // ANCHOR_END: directory
    Ok(())
}
