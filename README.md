# ApexForge_ECS

[![crates.io](https://img.shields.io/crates/v/apex-ecs.svg)](https://crates.io/crates/apex-ecs)
[![docs.rs](https://img.shields.io/docsrs/apex-ecs)](https://docs.rs/apex-ecs)
[![CI](https://github.com/StanislavMal/apex-ecs/actions/workflows/ci.yml/badge.svg)](https://github.com/StanislavMal/apex-ecs/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](https://github.com/StanislavMal/apex-ecs/blob/main/LICENSE)

An entity component system for Rust: archetype storage, a scheduler that orders systems by the data
they touch and runs the rest in parallel, relations between entities, change detection, events,
snapshots of the world, isolated worlds, and systems written in Lua.

```sh
cargo add apex-ecs
```

`apex-ecs` is all of it behind one prelude, `use apex_ecs::prelude::*;` (Lua behind the
`scripting` feature). The example below names two of its crates, `apex-core` and `apex-scheduler`,
the way a program that wants fewer dependencies does (the table of crates is below).

```rust
use apex_core::prelude::*;
use apex_scheduler::prelude::*;

#[derive(Component)]
struct Position(f32);

#[derive(Component)]
struct Velocity(f32);

// A system is a function; its parameters say what it reads and writes.
fn movement(mut bodies: Query<(&Velocity, &mut Position)>) {
    for (velocity, mut position) in bodies.iter_mut() {
        position.0 += velocity.0;
    }
}

fn main() {
    let mut world = World::new();
    let ball = world.spawn((Position(0.0), Velocity(1.5)));

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, movement);
    scheduler.compile_with_world(&world).unwrap();

    for _ in 0..4 {
        scheduler.run(&mut world); // one frame
    }
    assert_eq!(world.get::<Position>(ball).unwrap().0, 6.0);
}
```

## What it offers

- **Systems are functions.** `Query`, `Res`, `ResMut`, `EventReader`, `EventWriter`, `Commands` and
  `Single` as parameters, or the shorter [`system!`](https://stanislavmal.github.io/apex-ecs/systems.html#the-system-macro) macro.
  Two parameters that would borrow one value are refused when the system is registered.
- **Order from the data.** Within a stage, a system that writes data runs before the systems that
  read it; systems that share nothing run at the same time. Explicit `.before()`, `.after()` and
  `.chain()` decide where the data does not, and two systems that feed each other must be ordered
  before the schedule builds. See [The scheduler](https://stanislavmal.github.io/apex-ecs/scheduler.html).
- **Change detection that costs little when little changed.** `Changed<T>` and `Added<T>` skip the
  columns and blocks of rows nothing wrote. See [Change detection](https://stanislavmal.github.io/apex-ecs/change-detection.html).
- **Events that wait for their readers.** A system skipped by a run condition finds the events sent
  meanwhile when it runs again. See [Events](https://stanislavmal.github.io/apex-ecs/events.html).
- **Relations.** Hierarchies and kinds of your own, kept beside the archetypes: relating entities
  moves no entity and adds no archetype. See [Relations and hierarchies](https://stanislavmal.github.io/apex-ecs/relations.html).
- **Snapshots.** The world to JSON or binary and back, with diffs and prefabs. See
  [Serialization](https://stanislavmal.github.io/apex-ecs/serialization.html).
- **Isolated worlds**, run apart and talking to the main world through a bridge. See
  [Isolated worlds](https://stanislavmal.github.io/apex-ecs/isolated-worlds.html).
- **Lua scripting and hot reload.** Systems written in Lua run beside Rust ones; data files reload
  while the program runs. See [Scripting with Lua](https://stanislavmal.github.io/apex-ecs/scripting.html) and
  [Hot reload](https://stanislavmal.github.io/apex-ecs/hot-reload.html).
- **The browser.** The core compiles to `wasm32-unknown-unknown` and runs there; CI checks both.

## Crates

| Crate | What it holds |
|---|---|
| `apex-ecs` | all of the crates below in one: one dependency, one prelude (Lua behind the `scripting` feature) |
| `apex-core` | the world, entities, components, queries, resources, events, relations, system parameters |
| `apex-scheduler` | stages, ordering, run conditions, states, the fixed step, parallel execution |
| `apex-macros` | `#[derive(Component)]`, `#[derive(Bundle)]` and the other derives |
| `apex-serialization` | snapshots of a world, diffs, prefabs |
| `apex-isolated` | worlds run apart, and the bridge between them |
| `apex-scripting` | systems written in Lua |
| `apex-hot-reload` | reloading data files while the program runs |

One dependency, `apex-ecs`, brings all of them, and `use apex_ecs::prelude::*;` the names most
programs need. A program that wants fewer dependencies names the crates one by one: most need
`apex-core` and `apex-scheduler`, and add the others for what they do.

## Documentation

- **The book**, at <https://stanislavmal.github.io/apex-ecs/>
  ([in Russian](https://stanislavmal.github.io/apex-ecs/ru/)): every part of the library, from a
  [quick start](https://stanislavmal.github.io/apex-ecs/quick-start.html) to
  [coming from Bevy](https://stanislavmal.github.io/apex-ecs/coming-from-bevy.html). Its code is the
  code of tests that `cargo test` runs, so it cannot fall behind the API. Its source is `book/` in
  the repository; [mdBook](https://rust-lang.github.io/mdBook/) builds it: `mdbook build book`.
- **The API reference**: [docs.rs/apex-ecs](https://docs.rs/apex-ecs), or `cargo doc --open`.
- **Examples**, one idea each:
  [`crates/apex-examples`](https://github.com/StanislavMal/apex-ecs/tree/main/crates/apex-examples).
- **Performance**: how to measure, and one measurement against `bevy_ecs` and `legion` with
  everything needed to repeat it - [Performance](https://stanislavmal.github.io/apex-ecs/performance.html).

## License

MIT - see [LICENSE](https://github.com/StanislavMal/apex-ecs/blob/main/LICENSE).
