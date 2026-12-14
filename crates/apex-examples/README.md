# Examples

One idea per example. Each one prints what happens frame by frame and ends with assertions, so an
example that runs to the end has shown what it claims.

```sh
cargo run -p apex-examples --example ecs_guide
```

Start with `ecs_guide`, then read the topic you need. The book (`book/`) explains each topic in
depth; the examples show it working in one file.

## Basics

| Example | What it shows |
|---|---|
| [`ecs_guide`](examples/ecs_guide.rs) | A guided tour: components, resources, events, systems and the scheduler in a tiny game |
| [`bundles`](examples/bundles.rs) | Spawning sets of components: tuples, `#[derive(Bundle)]`, nested and mixed bundles |
| [`optional_components`](examples/optional_components.rs) | `Maybe<T>` / `MaybeWrite<T>`: one query over entities with and without a component |
| [`single`](examples/single.rs) | `Single<D, F>` for the one entity a query must match, and what happens with zero or two |
| [`system_macro`](examples/system_macro.rs) | The `system!` macro forms next to the plain functions that do the same work |

## Change and lifecycle

| Example | What it shows |
|---|---|
| [`change_detection`](examples/change_detection.rs) | `Added<T>`, `Changed<T>`, removals, resource changes and `set_if_neq` |
| [`component_hooks`](examples/component_hooks.rs) | Hooks that run when a component is added, replaced or removed, keeping an index in step |
| [`error_handling`](examples/error_handling.rs) | What the world does with an operation it refuses: count, log, panic or call your handler |

## Events

| Example | What it shows |
|---|---|
| [`events`](examples/events.rs) | `EventWriter` / `EventReader` across stages; every reader sees every event |
| [`event_queues`](examples/event_queues.rs) | Reading part of a queue per frame (`read_partial`) and holding events back (`DelayedQueue`) |

## Scheduling

| Example | What it shows |
|---|---|
| [`system_ordering`](examples/system_ordering.rs) | Stages, a stage of your own, data-driven order, `.before()` / `.after()` / `.chain()` |
| [`run_conditions`](examples/run_conditions.rs) | `run_if`, ready-made conditions, `.not()`, `or_else`, counting conditions |
| [`states`](examples/states.rs) | `State<S>` / `NextState<S>` with `in_state`, `on_enter`, `on_exit` |
| [`fixed_timestep`](examples/fixed_timestep.rs) | `FixedUpdate` driven by `FixedTime`: steps per frame, the step cap, interpolation |
| [`parallel_query`](examples/parallel_query.rs) | `par_for_each_mut` inside a system, and independent systems run side by side |

## Hierarchy and worlds

| Example | What it shows |
|---|---|
| [`relations`](examples/relations.rs) | `ChildOf` and a relation kind of your own, read in systems through `Related<R>` |
| [`transform_hierarchy`](examples/transform_hierarchy.rs) | `LocalTransform` → `GlobalTransform` propagation down a parent chain, only where it changed |
| [`prefabs`](examples/prefabs.rs) | JSON prefabs with children and overrides, and code templates with typed parameters |
| [`isolated_world`](examples/isolated_world.rs) | A simulation in a world of its own, talking to the main world through a bridge |

## Persistence and scripting

| Example | What it shows |
|---|---|
| [`serialization`](examples/serialization.rs) | Snapshots to JSON and binary, restore with new entity ids, incremental saves |
| [`hot_reload`](examples/hot_reload.rs) | A JSON config edited on disk while the game runs |
| [`scripting`](examples/scripting.rs) | Gameplay systems written in Lua and run by the scheduler |

## Measurements

The performance harnesses live in `crates/apex-bench`: `cargo run -p apex-bench --release --example
perf` and `--example parallel_diagnostics` (add `-- --quick` for a short run), next to the criterion
suite (`cargo bench -p apex-bench`).
