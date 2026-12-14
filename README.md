# ApexForge_ECS

An entity component system for Rust: archetype storage, a scheduler that orders systems by the data
they touch and runs the rest in parallel, relations between entities, change detection, events,
snapshots of the world, isolated worlds, and systems written in Lua.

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
  `Single` as parameters, or the shorter [`system!`](book/src/systems.md#the-system-macro) macro.
  Two parameters that would borrow one value are refused when the system is registered.
- **Order from the data.** Within a stage, a system that writes data runs before the systems that
  read it; systems that share nothing run at the same time. Explicit `.before()`, `.after()` and
  `.chain()` decide where the data does not, and two systems that feed each other must be ordered
  before the schedule builds. See [The scheduler](book/src/scheduler.md).
- **Change detection that costs little when little changed.** `Changed<T>` and `Added<T>` skip the
  columns and blocks of rows nothing wrote. See [Change detection](book/src/change-detection.md).
- **Events that wait for their readers.** A system skipped by a run condition finds the events sent
  meanwhile when it runs again. See [Events](book/src/events.md).
- **Relations.** Hierarchies and kinds of your own, kept beside the archetypes: relating entities
  moves no entity and adds no archetype. See [Relations and hierarchies](book/src/relations.md).
- **Snapshots.** The world to JSON or binary and back, with diffs and prefabs. See
  [Serialization](book/src/serialization.md).
- **Isolated worlds**, run apart and talking to the main world through a bridge. See
  [Isolated worlds](book/src/isolated-worlds.md).
- **Lua scripting and hot reload.** Systems written in Lua run beside Rust ones; data files reload
  while the program runs. See [Scripting with Lua](book/src/scripting.md) and
  [Hot reload](book/src/hot-reload.md).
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

- **The book**, in [`book/`](book/src/SUMMARY.md): every part of the library, from a
  [quick start](book/src/quick-start.md) to [coming from Bevy](book/src/coming-from-bevy.md). Its
  code is the code of tests that `cargo test` runs, so it cannot fall behind the API. Read it at
  <https://stanislavmal.github.io/apex-ecs/> ([in Russian](https://stanislavmal.github.io/apex-ecs/ru/)),
  or build it with [mdBook](https://rust-lang.github.io/mdBook/): `mdbook build book`.
- **The API reference**: `cargo doc --open`.
- **Examples**, one idea each: [`crates/apex-examples`](crates/apex-examples/README.md).
- **Performance**: how to measure, and one measurement against `bevy_ecs` and `legion` with
  everything needed to repeat it - [Performance](book/src/performance.md).

## License

MIT - see [LICENSE](LICENSE).
