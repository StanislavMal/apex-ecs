# Isolated worlds

Not everything belongs in one world. A physics or AI simulation can run on its own thread at its
own rate, a renderer keeps its own copy of what it draws, an editor previews a change in a copy of
the scene. `apex-isolated` gives each of them a world of its own and three ways to cross between
worlds: messages, events and entities.

```rust
{{#include ../code/tests/isolated_worlds.rs:imports}}
```

## A world with its own scheduler

An `IsolatedWorld` is a `World` and a `Scheduler` together:

```rust
{{#include ../code/tests/isolated_worlds.rs:own_world}}
```

```rust
{{#include ../code/tests/isolated_worlds.rs:own_world_run}}
```

`tick` advances the world's tick and runs the scheduler once. Nothing is shared with any other
world: its own entities, resources, events and systems. The two worlds' schedulers know nothing of
each other, so nothing orders a system of one before a system of the other.

## Bridges

An `IsolatedWorld` can be moved to another thread. A `WorldBridge` connects it with the world that
stays behind: `WorldBridge::new()` returns two ends, each sending to the other.
`send_action_event` queues an event for the other world, `send_action` any closure over it, and
`apply_incoming` on the receiving end runs what has arrived, in the order it was sent:

```rust
{{#include ../code/tests/isolated_worlds.rs:bridge_types}}
```

```rust
{{#include ../code/tests/isolated_worlds.rs:thread}}
```

Messages wait in the bridge until the other side applies them, so the sender never touches the
other world while it runs. Apply them at a moment of your choice - typically at the start of each
frame, before `tick`.

An event that arrives this way is sent from outside every system, and in the current release the
scheduler does not make such an event readable by itself (chapter *Events*). Call
`flush_all_events` after `apply_incoming`, as above.

## Typed events

`send_event` serializes the event (with `postcard`) and the receiving end turns it back into an
event, but only for types registered on the receiving world:

```rust
{{#include ../code/tests/isolated_worlds.rs:typed_event}}
```

```rust
{{#include ../code/tests/isolated_worlds.rs:typed_event_run}}
```

An event of a type nobody registered is dropped with a warning in the log. `send_action_event`
needs no registration and no serialization; prefer it unless you need the bytes.

## Backpressure

A bridge's queue is bounded: 1024 messages in each direction by default. When the receiver falls
behind, `BridgeOverflow::Block` (the default) makes the sender wait - nothing is lost, and a stalled
receiver shows up as a stalled sender. A producer that must never stall, such as a telemetry feed,
chooses `DropLoud`: a message that finds the queue full is dropped, counted and reported in the log.

```rust
{{#include ../code/tests/isolated_worlds.rs:bounded}}
```

`stats()` counts what was sent, what was dropped, and the deepest the queue has been.

## Moving entities between worlds

`exchange` copies entities from one world into another: an entity with its whole `ChildOf` tree,
with fresh ids in the receiving world; the relations between them, and the references that
`MapEntities` rewrites, point at the copies. It is built on
snapshots (chapter *Serialization*), so both worlds need the same schema; an `IsolatedWorld` can be
made from a `WorldRegistrar` directly:

```rust
{{#include ../code/tests/isolated_worlds.rs:schema}}
```

```rust
{{#include ../code/tests/isolated_worlds.rs:transfer}}
```

The returned map leads from an entity's index in the source world to its copy. To commit edits made
in the copy back to the original entities - not to new copies of them - export the copy and apply
it back, telling `apply_back` which original each copied entity is:

```rust
{{#include ../code/tests/isolated_worlds.rs:apply_back}}
```

`apply_back` overwrites the components named in the snapshot and leaves the others alone - here
the ship's `Selected`, which the schema does not save.
