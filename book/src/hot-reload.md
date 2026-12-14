# Hot reload

`apex-hot-reload` watches files on disk and brings their changes into a running world: a config
edited in a text editor becomes the new value of its resource, a prefab edited on disk respawns its
instances. Nothing restarts and no code is reloaded - only data. Lua scripts reload too; that is
part of the next chapter.

```rust
{{#include ../code/tests/hot_reload.rs:imports}}
```

## Configs {#configs}

A config is a JSON file that holds a resource. `watch_config` loads it at once and keeps watching
it:

```rust
{{#include ../code/tests/hot_reload.rs:config_type}}
```

```rust
{{#include ../code/tests/hot_reload.rs:config}}
```

The watcher runs on a thread of its own and only collects changes. They reach the world when you
call `apply_changes`, once a frame, before the scheduler runs. It returns what it reloaded:

```rust
{{#include ../code/tests/hot_reload.rs:frame}}
```

An editor often saves a file in several writes, as above. The watcher waits until a
file has been quiet for the debounce period - 100 ms with `with_default_debounce`, your choice with
`new` - and reports it once.

A file that does not load - saved halfway, or with a typo - leaves the resource as it was, and the
error goes to the log. `force_reload` reloads a file without waiting for the watcher and returns
the error instead:

```rust
{{#include ../code/tests/hot_reload.rs:broken}}
```

## Formats of your own {#formats-of-your-own}

For anything but JSON, implement `ConfigLoader`: read the file and put the result into the world.

```rust
{{#include ../code/tests/hot_reload.rs:loader}}
```

```rust
{{#include ../code/tests/hot_reload.rs:loader_run}}
```

## Prefabs {#prefabs}

`PrefabPlugin` keeps prefab files (chapter *Serialization*) loaded and remembers the entities
spawned from each. A `FileWatcher` reports changed paths, and an `AssetRegistry` turns them into the
files the plugin loaded:

```rust
{{#include ../code/tests/hot_reload.rs:prefabs}}
```

When a prefab file changes, the plugin rereads it and respawns every tracked instance: the old
entity is despawned and a new one spawned from the new file:

```rust
{{#include ../code/tests/hot_reload.rs:prefabs_frame}}
```

An instance spawned under a parent or with overrides is tracked with `track_entity_with`, which
takes them too. `load_directory` loads every `*.prefab.json` in a directory and nothing else:

```rust
{{#include ../code/tests/hot_reload.rs:directory}}
```

Respawning gives the instances new ids - the last assert of the frame above. A reference to an old
instance kept elsewhere, in another component or a resource, points at a despawned entity.
