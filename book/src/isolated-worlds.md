# Isolated worlds

Not everything belongs in one world. A physics or AI simulation can run on its own thread at its
own rate, a renderer keeps its own copy of what it draws, an editor previews a change in a copy of
the scene. `apex-isolated` gives each of them a world of its own and three ways to cross between
worlds: messages, events and entities.

```rust
{{#include ../code/tests/isolated_worlds.rs:imports}}
```

## A world with its own scheduler {#a-world-with-its-own-scheduler}

An `IsolatedWorld` is a `World` and a `Scheduler` together:

```rust
{{#include ../code/tests/isolated_worlds.rs:own_world}}
```

```rust
{{#include ../code/tests/isolated_worlds.rs:own_world_run}}
```

`tick` runs the scheduler once over the world - one frame, with the world's tick advancing as under
`Scheduler::run`, so `Changed` and `Added` work as anywhere else. Nothing is shared with any other
world: its own entities, resources, events and systems. The two worlds' schedulers know nothing of
each other, so nothing orders a system of one before a system of the other.

## Bridges {#bridges}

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
frame, before `tick`: an event that arrives this way is read by the systems of the next frame, like
any event sent from outside the systems (chapter *Events*).

## Sending from systems {#sending-from-systems}

A `WorldBridge` end is driven from outside the worlds: `apply_incoming` needs the world mutably, so
the end cannot also be a resource of that world for its systems to send through. A
`CloneableBridge` end can: its clones share the same queues. `CloneableBridge::pair()` makes two
ends, each sending to the other. Each world keeps its end as a resource; systems send through
`Res<CloneableBridge>`, and the exclusive system `sync_bridge_cloneable`, in the scheduler of the
world that receives, applies what has arrived:

```rust
{{#include ../code/tests/isolated_worlds.rs:resource_types}}
```

```rust
{{#include ../code/tests/isolated_worlds.rs:resource}}
```

Run `sync_bridge_cloneable` in `First`, so the systems of the same frame read what arrived. A
world holds one `CloneableBridge` resource, so one such bridge per world; `pair_with_config` takes
the same `BridgeConfig` as `WorldBridge::with_config`, and the ends have the same `send_event`,
`register_event` and `stats`.

## Typed events {#typed-events}

`send_event` serializes the event (with `postcard`) and the receiving end turns it back into an
event, but only for types registered on the receiving world:

```rust
{{#include ../code/tests/isolated_worlds.rs:typed_event}}
```

```rust
{{#include ../code/tests/isolated_worlds.rs:typed_event_run}}
```

An event of a type nobody registered is dropped and reported through the receiving world's error
mode. `send_action_event` needs no registration and no serialization; prefer it unless you need
the bytes.

## Backpressure {#backpressure}

A bridge's queue is bounded: 1024 messages in each direction by default. When the receiver falls
behind, `BridgeOverflow::Block` (the default) makes the sender wait - nothing is lost, and a stalled
receiver shows up as a stalled sender. A producer that must never stall, such as a telemetry feed,
chooses `DropLoud`: a message that finds the queue full is dropped and counted. An end sends with no
world in hand, so its drops are reported through the error mode of its own world, the next time it
applies what it received.

```rust
{{#include ../code/tests/isolated_worlds.rs:bounded}}
```

`stats()` counts what was sent, what was dropped, and the deepest the queue has been.

## Moving entities between worlds {#moving-entities-between-worlds}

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
