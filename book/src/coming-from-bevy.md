# Coming from Bevy

If you know Bevy's ECS, most of this crate will look familiar: components are derived, systems are
functions whose parameters say what they touch, `Query`, `Res`, `ResMut`, `Commands`, `Single`,
`Changed`, `With` and `run_if` mean what they mean there. This chapter lists the names that
differ, then the few places where the behaviour differs - those are the ones worth reading.

What it says about Bevy is read from the source of `bevy_ecs` 0.20.1, the version this crate's
benchmarks compare against.

The code in this chapter uses these imports:

```rust
{{#include ../code/tests/coming_from_bevy.rs:imports}}
```

## The same program {#the-same-program}

A player and a box move along a line; when the player passes the finish, a system sends an event
and another counts it:

```rust
{{#include ../code/tests/coming_from_bevy.rs:program}}
```

There is no `App`. You build a `World` and a `Scheduler`, and one `run` is one frame:

```rust
{{#include ../code/tests/coming_from_bevy.rs:run}}
```

Outside the systems, a query is built over the world:

```rust
{{#include ../code/tests/coming_from_bevy.rs:outside}}
```

The differences you can see in it:

- A resource and an event are plain types. There is no `#[derive(Resource)]` or
  `#[derive(Message)]`; any `Send + Sync + 'static` type will do.
- What Bevy 0.20 calls a *message* (`MessageWriter`, `MessageReader`, `add_message`) is an *event*
  here: `EventWriter::send`, `EventReader::read`, `world.add_event::<E>()`.
- `Commands` is a parameter by reference, `commands: &mut Commands`.
- `world.spawn` returns the `Entity` itself.

## Names {#names}

| Bevy 0.20 | ApexForge_ECS |
|---|---|
| `App`, plugins, `app.run()` | a `World`, a `Scheduler` and your own loop calling `scheduler.run(&mut world)` |
| `app.add_systems(Update, f)` | `scheduler.add_systems(StageLabel::Update, f)`, then `compile_with_world` once |
| `Startup`, `First`, `PreUpdate`, `FixedUpdate`, `Update`, `PostUpdate`, `Last` | the same names as `StageLabel` variants (see [The scheduler](scheduler.md#stages)) |
| `#[derive(Resource)]`, `init_resource` / `insert_resource` | no derive; `world.insert_resource(value)` |
| `#[derive(Message)]`, `add_message`, `MessageWriter::write`, `MessageReader::read` | no derive; `add_event`, `EventWriter::send`, `EventReader::read` |
| `mut commands: Commands` | `commands: &mut Commands` |
| `query.iter()`, `iter_mut()`, `get(e)`, `single()` | the same; `get` returns an `Option`, `single` a `Result` |
| `query.par_iter_mut().for_each(f)` | `query.par_for_each_mut(f)` (see [Parallelism](parallelism.md#one-query-across-threads)) |
| `Single<D, F>`, `Option<Single<D, F>>` | the same |
| `Changed<T>`, `Added<T>`, `With<T>`, `Without<T>`, `Res::is_changed` | the same |
| `#[require(B)]`, `#[require(B = expr)]` | `#[require(B)]`; `B` comes at its `Default` value (see [Entities and components](entities-and-components.md)) |
| `#[component(on_add = f)]`, `register_component_hooks` | `world.on_add::<T>(f)`, `on_insert`, `on_replace`, `on_remove` |
| hook `on_discard` | `on_replace` |
| `ChildOf`, `Children`, `#[relationship]` | `ChildOf` and relation kinds of your own (see [Relations and hierarchies](relations.md)) |
| `.chain()`, `.before(f)`, `.after(f)`, `.run_if(c)` | the same |
| `#[derive(States)]`, `init_state`, `OnEnter(s)`, `OnExit(s)`, `in_state(s)` | any `Copy + PartialEq + Send + Sync` type; `init_state(&mut world, &mut scheduler, s)`; the conditions `on_enter(s)`, `on_exit(s)`, `in_state(s)` |
| `fn f(world: &mut World)` | the same (see [Systems](systems.md#exclusive-systems)) |
| `DynamicWorld`, `#[derive(Reflect)]` | snapshots (see [Serialization](serialization.md)) |

## Order within a stage {#order-within-a-stage}

This is the difference you will meet first. In Bevy, two systems of one schedule that touch the same
data and are not ordered run in an order the schedule does not promise, and by default nothing tells
you so. Here the scheduler orders them by what they touch: a system that writes data runs before
the systems that read it - components, resources and events alike - and systems that write the
same data run in the order they were added.

So a reader sees this frame's value without being told to wait. Here the reader of an event is even
added first:

```rust
{{#include ../code/tests/coming_from_bevy.rs:data_order}}
```

When each of two systems writes what the other reads, the data gives no order, and the scheduler
does not pick one:

```rust
{{#include ../code/tests/coming_from_bevy.rs:feed_each_other}}
```

```rust
{{#include ../code/tests/coming_from_bevy.rs:feed_each_other_refused}}
```

`.chain()`, `.before()` and `.after()` still decide when the data does not say what you mean, and
outrank it. [The scheduler](scheduler.md#order-within-a-stage) has the whole set of rules.

## Events stay until read {#events-stay-until-read}

Bevy keeps a message for two updates and then drops it, read or not. Here each reader keeps its own
place in the queue, and an event stays until the reader has had its chance: a system that a run
condition skips finds, when it runs again, everything sent meanwhile. See
[Events](events.md#a-system-that-does-not-run).

## Hooks may change the world {#hooks-may-change-the-world}

A Bevy hook gets a `DeferredWorld`, which does not allow structural changes: a hook that wants to
spawn or insert goes through commands. Here a hook is `fn(&mut World, Entity)` and may do anything,
spawning and inserting included. `on_replace` and `on_remove` run before the value goes, so the hook
can still read it. See [The world](the-world.md#hooks).

## Relations are not components {#relations-are-not-components}

`ChildOf` cascades as in Bevy: despawning a parent despawns its children, down the whole tree:

```rust
{{#include ../code/tests/coming_from_bevy.rs:despawn_tree}}
```

But a relation is not a component here. The world keeps relations in indexes beside the
archetypes, so relating two entities moves neither of them to another archetype, and a hierarchy of
any size adds no archetypes. Any number of relation kinds can be declared, each saying whether it
cascades on despawn and whether a subject holds one target or many. See
[Relations and hierarchies](relations.md).

## Parameters that overlap {#parameters-that-overlap}

As in Bevy, a system whose parameters borrow the same value is refused - Bevy panics with error
B0001 when the system is initialised, here it is refused when it is registered, naming both
parameters. `Without<T>` keeps two queries apart in both. See
[Systems](systems.md#parameters-of-one-system).

## The same `Single` {#the-same-single}

`Single` behaves as in Bevy: a system whose `Single` does not match exactly one entity is skipped
for that frame, without an error.

```rust
{{#include ../code/tests/coming_from_bevy.rs:single}}
```

```rust
{{#include ../code/tests/coming_from_bevy.rs:single_run}}
```

## What is here and not in Bevy's ECS {#what-is-here-and-not-in-bevys-ecs}

- The [`system!` macro](systems.md#the-system-macro), a shorter form for a system with one query.
- [Isolated worlds](isolated-worlds.md): a world of its own, run apart and talking to the main world
  through a bridge.
- [Snapshots](serialization.md) of the world to JSON and binary, with diffs and prefabs.
- [Hot reload](hot-reload.md) of data files while the program runs.
- [Systems written in Lua](scripting.md), run by the scheduler beside Rust ones.

## What Bevy has and this crate does not {#what-bevy-has-and-this-crate-does-not}

- Observers and triggered events (`On<E>`, `world.trigger`). Hooks and events cover the same
  ground here.
- `ParamSet`. Keep overlapping queries apart with filters, or split the system.
- Plugins and the `App` around the world: you own the loop.
- Reflection.
