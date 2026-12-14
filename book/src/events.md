# Events

An *event* is a message from one system to others: a hit, a collision, a button press. The
sender does not need to know who reads it, and a reader sees each event once.

An event is any `Send + Sync + 'static` type:

```rust
{{#include ../code/tests/events.rs:event}}
```

## Sending and reading

A system sends events through an `EventWriter<E>` and reads them through an `EventReader<E>`.
`read()` hands out the events this system has not seen yet:

```rust
{{#include ../code/tests/events.rs:systems}}
```

Register each event type with `world.add_event::<E>()` before the systems that use it run:

```rust
{{#include ../code/tests/events.rs:run}}
```

Events sent in one stage are read in a later stage of the same frame. Each reader keeps its own
place in the queue, so two systems reading the same events both see all of them, and a system
that runs again does not see the same event twice.

Within one stage, the scheduler runs the systems that send an event type before the systems that
read it, so the readers still get the events in the frame they were sent - whatever order the
systems were added in:

```rust
{{#include ../code/tests/events.rs:same_stage}}
```

In `system!`, a reader is `&[E]` (or `EventReader<E>`) and a writer `&mut Vec<E>` (or
`EventWriter<E>`):

```rust
{{#include ../code/tests/events.rs:macro_systems}}
```

## A system that does not run

A reader keeps its events until it runs. A system that has run before and is then skipped by the
scheduler - its run condition is false - finds everything that was sent meanwhile when it runs
again:

```rust
{{#include ../code/tests/events.rs:gated}}
```

```rust
{{#include ../code/tests/events.rs:gated_run}}
```

A system that runs has had its chance: whatever it did not read in that run is gone for it, even if
it returned early without looking. To let events pile up, skip the system with a condition rather
than returning from it.

## Outside the scheduler

After each stage the scheduler makes the events its systems sent readable. Code that drives a world
without a scheduler calls `advance_frame` once per frame, which does the same and advances the
change tick:

```rust
{{#include ../code/tests/events.rs:by_hand}}
```

`send_event` registers the type when it has to; `event_reader` does not, so a type that nothing
has sent yet needs `add_event`.

The scheduler makes readable only the types its systems declare they send, plus every type after a
stage that holds an exclusive system. An event that no system sends - one sent into the world
between frames, or arriving over a bridge from another world - waits until something flushes the
queues. In the current release, call `flush_all_events` after sending it:

```rust
{{#include ../code/tests/events.rs:from_outside}}
```

```rust
{{#include ../code/tests/events.rs:from_outside_run}}
```

## Removals as events

Removing a component leaves nothing to query. To learn about removals, ask the world to report
them for a type; each removal, or despawn of an entity that had the component, becomes a
`Removed<T>` event:

```rust
{{#include ../code/tests/events.rs:removed}}
```

The world sends `Removed<T>` itself, so no system declares it, and today the scheduler does not make
it readable: a system that reads `Removed<T>` receives nothing. Read removals as above, after
`advance_frame` or `flush_all_events`. This is a known limitation of the current release.
