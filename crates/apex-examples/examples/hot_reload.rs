//! Hot reload of a config: a JSON file on disk is loaded into a resource, and when the file is
//! edited while the game runs, the resource takes the new value on the next frame.
//!
//! Run: cargo run -p apex-examples --example hot_reload

use std::time::{Duration, Instant};

use apex_core::prelude::*;
use apex_hot_reload::HotReloadPlugin;
use serde::Deserialize;

/// A resource that lives in `physics.json`.
#[derive(Deserialize, Debug, PartialEq)]
struct Physics {
    gravity: f32,
}

fn main() {
    // A directory of its own; a game keeps its configs under `assets/`.
    let assets = std::env::temp_dir().join("apex_hot_reload_example");
    std::fs::create_dir_all(&assets).unwrap();
    let config = assets.join("physics.json");
    std::fs::write(&config, r#"{ "gravity": 9.8 }"#).unwrap();

    let mut world = World::new();
    let mut hot = HotReloadPlugin::with_default_debounce(&assets).unwrap(); // watches the directory
    let physics = hot.watch_config::<Physics>(&config, &mut world).unwrap(); // loads it now
    println!("loaded physics.json: gravity = {}", world.resource::<Physics>().gravity);
    assert_eq!(world.resource::<Physics>().gravity, 9.8);

    // The watcher runs on its own thread; give it a moment to start before the edit.
    std::thread::sleep(Duration::from_millis(200));
    std::fs::write(&config, r#"{ "gravity": 1.62 }"#).unwrap();
    println!("edited the file on disk: gravity = 1.62");

    // The game loop. Changes reach the world only when `apply_changes` runs, once a frame
    // before the scheduler. The watcher waits until the file has been quiet for 100 ms.
    let start = Instant::now();
    loop {
        let reloaded = hot.apply_changes(&mut world);
        if !reloaded.is_empty() {
            println!(
                "a later frame reloaded {} file: gravity = {}",
                reloaded.len(),
                world.resource::<Physics>().gravity,
            );
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "the edit was never seen");
        std::thread::sleep(Duration::from_millis(16)); // the rest of the frame
    }
    assert_eq!(world.resource::<Physics>().gravity, 1.62);

    // A file saved halfway does not load, and the resource keeps its last good value. The
    // watcher would log the error; `force_reload` reloads at once and returns it.
    std::fs::write(&config, r#"{ "gravity": "#).unwrap();
    let error = hot.force_reload(physics, &mut world).unwrap_err();
    println!("broken save refused ({error}); gravity = {}", world.resource::<Physics>().gravity);
    assert_eq!(world.resource::<Physics>().gravity, 1.62);

    drop(hot);
    std::fs::remove_dir_all(&assets).unwrap();
}
