# Change detection

Most of a program's state does not change from one frame to the next. *Change detection* lets a
query visit only what did: the entities whose component was written, or added, since a given
moment.

## Ticks {#ticks}

The world keeps a clock, the *change tick*. Every component remembers the tick at which it was
last written and the tick at which it was added to its entity. A query with a `Changed<T>` filter
and a starting tick visits the entities whose `T` was written after that tick:

```rust
{{#include ../code/tests/change_detection.rs:since}}
```

Inside systems you do not handle ticks at all: the scheduler gives each system the tick at which
it last ran (see below). Explicit ticks are for code outside the scheduler.

Take the mark with `increment_change_tick`: it returns the current tick and moves the clock on, so
anything written after the mark is strictly newer than it. `current_tick` only reads the clock, and
a write at the same tick as the mark is not "after" it:

```rust
{{#include ../code/tests/change_detection.rs:same_tick}}
```

## What counts as a change {#what-counts-as-a-change}

A change is a write through `Mut<T>` - the pointer that `get_mut` and `&mut T` in a query hand
out. Reading through it is not a change:

```rust
{{#include ../code/tests/change_detection.rs:read_through_mut}}
```

Writing a value equal to the old one is a change too, since the world does not compare values:

```rust
{{#include ../code/tests/change_detection.rs:same_value}}
```

When a system writes the same value every frame, `set_if_neq` compares first and writes - and
marks - only on a difference:

```rust
{{#include ../code/tests/change_detection.rs:set_if_neq}}
```

Two escape hatches, for when the default is wrong. `set_changed` marks without writing:

```rust
{{#include ../code/tests/change_detection.rs:set_changed}}
```

`bypass_change_detection` writes without marking - for bookkeeping that no reader should react to:

```rust
{{#include ../code/tests/change_detection.rs:bypass}}
```

## Added {#added}

`Added<T>` visits the entities that got `T` after the tick: spawned with it, or given it by
`insert`. A component that is added is also changed. Replacing a component's value with `insert`
is a change, not an addition; and moving an entity to another archetype, by adding or removing
some other component, is neither:

```rust
{{#include ../code/tests/change_detection.rs:added}}
```

Removal leaves nothing to query. To react to it, ask the world to record it -
`world.track_removals::<T>()` - and read the `Removed<T>` events; the *Events* chapter covers them.
The `on_remove` hook from *The world* is the other way: it runs before the value goes, and can
read it.

## Any of several {#any-of-several}

`Or` combines change filters like any others:

```rust
{{#include ../code/tests/change_detection.rs:or}}
```

## Slices mark their whole range {#slices-mark-their-whole-range}

`for_each_chunk_mut` hands out a slice, and the world cannot see which rows you wrote through it.
It marks the whole range as changed when it hands it out:

```rust
{{#include ../code/tests/change_detection.rs:chunks}}
```

Use the slice form for work that writes every row anyway. When only some rows change, `for_each_mut`
marks exactly those.

## In systems {#in-systems}

A system's query takes `Changed<T>` and `Added<T>` in its shape, like any filter:

```rust
{{#include ../code/tests/change_detection.rs:system}}
```

The scheduler remembers when each system last ran and uses that as its starting tick. The first
run sees everything as new; each later run sees what changed since the run before:

```rust
{{#include ../code/tests/change_detection.rs:system_run}}
```

An exclusive system reads the world directly, and the same holds for it: `world.query` inside it
compares against the tick at which that system last ran. A sleeping system - one whose run
condition said no - catches up on what changed while it slept:

```rust
{{#include ../code/tests/change_detection.rs:exclusive}}
```

```rust
{{#include ../code/tests/change_detection.rs:exclusive_run}}
```

A run condition has a starting tick of its own, the moment it was last checked. It sees each
change once, including one made late in the previous frame, after it had already been checked:

```rust
{{#include ../code/tests/change_detection.rs:condition}}
```

## Resources {#resources}

A resource has the same two ticks as a component: when it was added, and when it was last written.
Its `Res<T>` answers `is_changed()` and `is_added()` in the system's own window, as the system's
queries do - the *Resources* chapter shows them. Inserting over a present resource replaces the
value: a change, not an addition.

A run condition asks the same with `resource_changed::<T>()`, `resource_exists_and_changed::<T>()`
(`false` while there is no `T`, where `resource_changed` panics) and `resource_added::<T>()`, from
`apex_scheduler::conditions`. They declare that they read `T`, and each sees a write once, in the
condition's own window:

```rust
{{#include ../code/tests/change_detection.rs:resource_condition}}
```

An exclusive system, or a condition written as a closure, asks the world, which measures from the
same window as `world.query`:

```rust
{{#include ../code/tests/change_detection.rs:resource_exclusive}}
```

## Outside the scheduler {#outside-the-scheduler}

Outside the scheduler, `world.query` and `Query::new` start at the end of the last frame:

```rust
{{#include ../code/tests/change_detection.rs:outside}}
```

Before the first frame that is the beginning of the world, so everything is new.

## What it costs {#what-it-costs}

Reading changes is cheap: besides the tick of each row, the world keeps the newest tick of each
column and of each block of rows, so a query for changes skips whole archetypes and blocks where
nothing was written instead of checking every row. Writing pays a little for that - a write updates
the tick of its row, its block and its column. If a component is written every frame on every
entity, a `Changed` query over it visits everything anyway; change detection pays off on state
that changes rarely.
