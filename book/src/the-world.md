# The world

`World` is the container of everything: entities and their components, resources (values that
belong to the world as a whole rather than to one entity), events, and the relations between
entities. Systems get their data from it, and a program usually has one main world.

The examples in this chapter use these imports:

```rust
{{#include ../code/tests/the_world.rs:imports}}
```

## Creating a world

```rust
{{#include ../code/tests/the_world.rs:new}}
```

Components need no registration: a type is registered the first time the world sees it.

## Resources, briefly

A resource is a single value stored by type. Resources get their own chapter; here is the one
used below:

```rust
{{#include ../code/tests/the_world.rs:score}}
```

`clear_entities` empties the world of entities and keeps its resources - handy for loading the
next level:

```rust
{{#include ../code/tests/the_world.rs:clear}}
```

## Hooks

A hook is a function the world calls when a component appears on an entity (`on_add`) or leaves
it (`on_remove`). Hooks are plain functions that get the world and the entity:

```rust
{{#include ../code/tests/the_world.rs:hooks}}
```

```rust
{{#include ../code/tests/the_world.rs:hooks_use}}
```

What the hooks see:

- `on_add` runs once the component is in place, on a consistent world, so the hook can do
  anything, including spawning or inserting. It runs when the component is *added*: replacing the
  value of a component the entity already has is a change, not an addition, and does not call it.
- `on_remove` runs after the component is gone, whether it was removed or the entity was
  despawned. The value no longer exists, so the hook gets only the entity; after a despawn, the
  entity is dead too.
- A component has at most one hook of each kind; registering a second one panics. When several
  parts of a program need to react, send an event instead.

## When something is used wrongly

Some calls cannot do what they were asked: inserting into an entity that was already despawned,
for example. The world never fails silently. What it does instead is set by its *error mode*:

| Mode | What happens |
|---|---|
| `ErrorMode::Warn` (the default) | The case is logged, once per place in the code, so a mistake that repeats every frame does not flood the log. |
| `ErrorMode::Panic` | The first such call panics. The strict mode for tests. |
| `ErrorMode::Silent` | Nothing is logged, but every case is counted. |
| `ErrorMode::Custom` | Your callback is called for every case. |

In every mode the world counts what happened. A test or a headless run can check that nothing was
lost:

```rust
{{#include ../code/tests/the_world.rs:silent}}
```

The same mistake in a strict world:

```rust
{{#include ../code/tests/the_world.rs:panic}}
```

The mode can also come from the environment, so a CI run can be made strict without changing the
code:

```rust
{{#include ../code/tests/the_world.rs:from_env}}
```
