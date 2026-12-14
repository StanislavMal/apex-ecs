# Events

An *event* is a message from one system to others: a hit, a collision, a button press. The
sender does not need to know who reads it, and a reader sees each event once.

An event is any `Send + Sync + 'static` type:

```rust
{{#include ../code/tests/events.rs:event}}
```

## Sending and reading {#sending-and-reading}

A system sends events through an `EventWriter<E>` and reads them through an `EventReader<E>`.
`read()` hands out the events this system has not seen yet:

```rust
{{#include ../code/tests/events.rs:systems}}
```

Register each event type with `world.add_event::<E>()` before the systems that use it run:

```rust
{{#include ../code/tests/events.rs:run}}
```

Registration is explicit, as in Bevy: an `EventReader<E>` or `EventWriter<E>` parameter does not
create the queue of `E`. The one call that registers a type on its own is `world.send_event`,
which sends from outside the systems through the exclusive `&mut World`. A system whose event type
was never registered panics, and the message names the type and the call that is missing:

```rust
{{#include ../code/tests/events.rs:unregistered}}
```

The scheduler checks this before its first run, and again whenever its plan is rebuilt: a system
whose event types the world has not registered is refused with the system's name, the type and the
call to make - before any system runs, Startup included, so register the types while building the
world, not from a system. A runner of your own asks the world the same:
`world.check_event_access(name, &access)` returns an `UnregisteredEvent` for the first event type the
declared access names and the world has no queue for.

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
`EventWriter<E>`). Under either spelling the body gets an `EventReader<E>`: `read()` takes the
unread events, `iter()` looks at them without taking them and is an ordinary iterator, so
`.map(..)` and the rest work on it, and `as_slice()` gives the slice:

```rust
{{#include ../code/tests/events.rs:macro_systems}}
```

## A system that does not run {#a-system-that-does-not-run}

A reader keeps its events until it runs. A system the scheduler skips - its run condition is false -
finds everything that was sent meanwhile when it does run, whether it has run before or is
skipped from the very first frame:

```rust
{{#include ../code/tests/events.rs:gated}}
```

```rust
{{#include ../code/tests/events.rs:gated_run}}
```

A system that runs has had its chance: whatever it did not read in that run is gone for it, even if
it returned early without looking. To let events pile up, skip the system with a condition rather
than returning from it.

## Outside the scheduler {#outside-the-scheduler}

After each stage the scheduler makes the events its systems sent readable. Code that drives a world
without a scheduler calls `advance_frame` once per frame, which does the same and advances the
change tick:

```rust
{{#include ../code/tests/events.rs:by_hand}}
```

`send_event` registers the type when it has to; `event_reader` does not, so a type that nothing
has sent yet needs `add_event`.

An event sent from outside every system - into the world between frames, or arriving over a bridge
from another world - is part of the next frame: the scheduler makes it readable when the run
starts, and the readers of that frame see it:

```rust
{{#include ../code/tests/events.rs:from_outside}}
```

```rust
{{#include ../code/tests/events.rs:from_outside_run}}
```

## Removals as events {#removals-as-events}

Removing a component leaves nothing to query. To learn about removals, ask the world to report
them for a type; each removal, or despawn of an entity that had the component, becomes a
`Removed<T>` event:

```rust
{{#include ../code/tests/events.rs:removed}}
```

Under a scheduler, removals made by a stage's commands reach the systems of the later stages of the
same frame:

```rust
{{#include ../code/tests/events.rs:removed_systems}}
```

```rust
{{#include ../code/tests/events.rs:removed_run}}
```
