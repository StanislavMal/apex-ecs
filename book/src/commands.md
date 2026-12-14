# Commands

A system that iterates over entities cannot despawn one of them in the middle: the world is busy
being read. And a system that runs in parallel with others cannot reshape the world under them.
*Commands* solve both: they record structural changes - spawn, despawn, insert, remove - and apply
them later, at a moment when nothing else holds the world.

## By hand {#by-hand}

```rust
{{#include ../code/tests/commands.rs:by_hand}}
```

## In systems {#in-systems}

A system takes `&mut Commands` (a plain function) or `cmd: Cmd` (`system!`). `entity(...)` gives
a builder for changes to one entity:

```rust
{{#include ../code/tests/commands.rs:systems}}
```

The scheduler applies a system's commands at the end of its stage. A later stage sees the result:

```rust
{{#include ../code/tests/commands.rs:stages}}
```

A system in the same stage does not - it sees the change on the next frame:

```rust
{{#include ../code/tests/commands.rs:same_stage}}
```

When a system must see another's commands within the same stage, order the two explicitly; the
*Scheduler* chapter shows how the scheduler then applies the commands between them.

## Ids before the entity exists {#ids-before-the-entity-exists}

`spawn` returns a builder whose `id()` is the entity's real id, reserved at once. The entity itself
appears when the commands are applied, but the id can already be stored - in a resource, in a
component of another entity, in a relation. `with_children` spawns entities that are children of
this one:

```rust
{{#include ../code/tests/commands.rs:children}}
```

## Anything else {#anything-else}

`add` records any closure over the world, for changes the other commands do not cover:

```rust
{{#include ../code/tests/commands.rs:add}}
```
