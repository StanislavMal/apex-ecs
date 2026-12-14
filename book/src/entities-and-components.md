# Entities and components

An *entity* is an identity: a handle that says "this thing exists". It holds no data. The data
lives in *components*, plain Rust values attached to entities. What an entity is depends only on
which components it has: give a thing a `Position` and a `Velocity` and it moves; take the
`Velocity` away and it stops.

The examples in this chapter import the prelude, `use apex_core::prelude::*;`.

## Components {#components}

Any `Send + Sync + 'static` type becomes a component with `#[derive(Component)]`. Structs, tuple
structs and enums all work, and a type without fields is a *marker*: it carries no data, and
having it is the information.

```rust
{{#include ../code/tests/entities_and_components.rs:components}}
```

## Spawning entities {#spawning-entities}

`World::spawn` creates an entity from a *bundle* of components and returns its handle. A tuple of
components is a bundle, a single component is a bundle, and so is the empty tuple:

```rust
{{#include ../code/tests/entities_and_components.rs:spawn}}
```

## Reading and writing {#reading-and-writing}

`get` returns a component by reference, or `None` when the entity does not have it;
`has_component` only asks:

```rust
{{#include ../code/tests/entities_and_components.rs:read}}
```

`get_mut` gives mutable access. Writing through it marks the component as changed, which is what
change-detection queries look for:

```rust
{{#include ../code/tests/entities_and_components.rs:write}}
```

These per-entity calls are for the odd lookup. To go over many entities, use a query - see the
*Queries* chapter.

## Adding and removing components {#adding-and-removing-components}

`insert` adds a component to an existing entity, or replaces its value if the entity already has
one. `remove` takes it away and tells you whether there was anything to take:

```rust
{{#include ../code/tests/entities_and_components.rs:insert}}
```

`entity_mut` gives a handle for a run of changes to one entity:

```rust
{{#include ../code/tests/entities_and_components.rs:entity_mut}}
```

Adding or removing a component changes the entity's set of components, and with it where its data
is stored; the next chapters explain what that costs. Replacing a value does not.

## Despawning {#despawning}

`despawn` removes an entity with all its components. Its handle is dead from then on: `is_alive`
says so and every lookup returns `None`.

A handle is an index plus a *generation*. When a later entity reuses the freed index, it gets a
new generation, so an old handle that someone kept by mistake can never reach the new entity's
data:

```rust
{{#include ../code/tests/entities_and_components.rs:despawn}}
```

Despawning a dead handle again does nothing and returns `false`.

## Bundles with names {#bundles-with-names}

A tuple is fine for a few components. When the same set is spawned in many places, give it a name
with `#[derive(Bundle)]`. A field of a bundle can be another bundle; it is flattened into the
entity:

```rust
{{#include ../code/tests/entities_and_components.rs:bundles}}
```

A named bundle spawns like any other, alone or in a tuple with loose components:

```rust
{{#include ../code/tests/entities_and_components.rs:spawn_bundle}}
```

## Spawning many {#spawning-many}

`spawn_many` creates many entities with the same set of components in one call. The closure gets
the index of the entity it is building:

```rust
{{#include ../code/tests/entities_and_components.rs:spawn_many}}
```

It is the fastest way to fill a world: the storage for the set is looked up once and grows once,
instead of per entity.

## Required components {#required-components}

Some components make no sense alone: a rigid body needs a position and a mass. Declare that with
`#[require(...)]`. The required types must implement `Default`:

```rust
{{#include ../code/tests/entities_and_components.rs:require}}
```

When the owner arrives, the required components that are missing come with it, at their default
value. A value you give yourself always wins:

```rust
{{#include ../code/tests/entities_and_components.rs:require_spawn}}
```

The same happens when the owner is inserted later. Components the entity already has are left
alone:

```rust
{{#include ../code/tests/entities_and_components.rs:require_insert}}
```

The required components arrive with the spawn or insert itself, not after it: by the time `spawn`
returns, the entity is complete. Requirements are transitive - if `Mass` required something, that
would come too. For a type whose `Component` impl is written by hand,
`world.require_component::<RigidBody, Mass>()` declares the same.
