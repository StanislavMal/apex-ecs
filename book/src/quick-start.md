# Quick start

This chapter builds a tiny world: two entities, one system that moves them, and a scheduler that
runs it.

## Add the crates {#add-the-crates}

ApexForge_ECS is split into crates. The two you always need are `apex-core` (the world, queries
and systems) and `apex-scheduler` (stages and parallel execution).

<!-- i18n:skip -->

```toml
[dependencies]
apex-core = "0.1"
apex-scheduler = "0.1"
```

Or one dependency for all of it: `apex-ecs` re-exports every crate of the library, and
`use apex_ecs::prelude::*;` brings both preludes, the derives included. This book names the crates
one by one, so that each chapter shows where a name comes from.

<!-- i18n:skip -->

```toml
[dependencies]
apex-ecs = "0.1"
```

Then import the prelude and the scheduler:

```rust
{{#include ../code/tests/quick_start.rs:imports}}
```

## Components {#components}

A component is a plain Rust type with `#[derive(Component)]`:

```rust
{{#include ../code/tests/quick_start.rs:components}}
```

## A system {#a-system}

A system is a function over a query. The `system!` macro turns the function into something the
scheduler can run: `q` matches every entity that has both a `Velocity` and a `Position`, reading
the first and writing the second.

```rust
{{#include ../code/tests/quick_start.rs:system}}
```

Writing through `position` marks the component as changed, so a later `Changed<Position>` query
will see it.

## The world {#the-world}

Entities are created with `spawn`, from a tuple of components:

```rust
{{#include ../code/tests/quick_start.rs:world}}
```

## Running it {#running-it}

The scheduler places systems in stages and runs them in order, in parallel where it can:

```rust
{{#include ../code/tests/quick_start.rs:schedule}}
```

After three runs the ball has moved three steps, and the wall, which has no velocity, has not:

```rust
{{#include ../code/tests/quick_start.rs:check}}
```
