# The scheduler

The scheduler decides when each system runs: in which stage of the frame, in what order within it,
whether at all this frame, and which systems can run at the same time.

The examples in this chapter use these imports:

```rust
{{#include ../code/tests/scheduler.rs:imports}}
```

Each of their systems writes its name into a `Trace` resource, so the examples can show the order
the systems ran in.

## Stages {#stages}

A frame is a sequence of stages, always in this order:

| Stage | Meant for |
|---|---|
| `Startup` | setup; runs once, on the first frame only |
| `First` | the start of the frame |
| `PreUpdate` | input, data from outside |
| `FixedUpdate` | fixed-step simulation (see below) |
| `Update` | the game or program logic |
| `PostUpdate` | what follows from it: transforms, collisions |
| `Last` | the end of the frame |

The order in which you add systems to stages does not matter:

```rust
{{#include ../code/tests/scheduler.rs:stages}}
```

`StageLabel::Custom(name)` (or `StageLabel::tag(name)`) adds stages of your own. A custom stage
runs after `Last` until you give it a place: `insert_stage_before` / `insert_stage_after` put it next
to a stage, every other stage keeping its place, and `configure_stages` sets the whole order at once
(a stage it does not list runs after the ones it does).

```rust
{{#include ../code/tests/scheduler.rs:custom_stage}}
```

Between two stages the scheduler applies the commands and moves the events of the stage that ended,
so the next stage sees both.

`compile_with_world` builds the plan once, after the systems are added; `run` runs one frame.

## Order within a stage {#order-within-a-stage}

Within a stage, the scheduler orders systems by what they touch:

- A system that writes data runs before the systems that read it - components, resources and
  events alike. So the reader sees this frame's value.
- Systems that write the same data run in the order they were added.
- Systems that share nothing have no order between them, and run at the same time.

```rust
{{#include ../code/tests/scheduler.rs:writer_reader}}
```

```rust
{{#include ../code/tests/scheduler.rs:writer_first}}
```

## Explicit order {#explicit-order}

When the order the data implies is not the one you want, say it. `.after(other)` and
`.before(other)` take the other system itself, so a typo is a compile error; `.chain()` runs a tuple
of systems in the order written. The orders combine, and the order you register the systems in
does not matter once they are given:

```rust
{{#include ../code/tests/scheduler.rs:chain}}
```

An explicit order outranks the one the data implies.

## Two systems that feed each other {#two-systems-that-feed-each-other}

Sometimes each of two systems writes what the other reads:

```rust
{{#include ../code/tests/scheduler.rs:cycle}}
```

Either order is a valid program, but they give different results, and the scheduler will not pick
one for you: building the plan fails until you do.

```rust
{{#include ../code/tests/scheduler.rs:cycle_error}}
```

When the order really does not matter, `independent` says so. The two still never run at the same
time - they share data - and the scheduler keeps them in the order they were added, the same on
every run:

```rust
{{#include ../code/tests/scheduler.rs:independent}}
```

## Commands between ordered systems {#commands-between-ordered-systems}

Commands are applied at the end of a stage. When one system's commands must be visible to another
in the same stage, order the two: the scheduler then applies the commands between them.

```rust
{{#include ../code/tests/scheduler.rs:deferred}}
```

```rust
{{#include ../code/tests/scheduler.rs:deferred_run}}
```

## Run conditions {#run-conditions}

A condition is a function of the world; the system runs on the frames it returns `true`:

```rust
{{#include ../code/tests/scheduler.rs:run_if}}
```

```rust
{{#include ../code/tests/scheduler.rs:run_if_use}}
```

Ready-made conditions - `resource_exists`, `resource_equals`, `any_with_component`,
`every_n_frames`, `run_until` - are values of the `Condition` trait. `run_if_cond` takes one, and a
condition reads only what it declares, so the scheduler orders it like a system that reads the same.
`.not()` inverts one, chained conditions must all hold, and `or_else` adds an alternative (as the
first condition it is the whole condition):

```rust
{{#include ../code/tests/scheduler.rs:run_if_cond}}
```

Conditions are checked in order and stop at the first that decides. A condition that counts
(`every_n_frames`, `run_until`) counts the frames it was checked on, so put it first when it must
count every frame.

A system skipped by a condition keeps its unread events for when it runs again - see *Events*.

## States {#states}

A *state* is a value that says which part of the program is live: a menu, a level, a pause screen.
`init_state` sets it up; a system asks for a change through the `NextState` resource:

```rust
{{#include ../code/tests/scheduler.rs:states}}
```

`in_state` runs a system while the state has a value; `on_enter` and `on_exit` run it on the one
frame of the change (`a` below leaves the menu). A change asked for in one frame takes effect at the start of the next, so a
whole frame always sees one state:

```rust
{{#include ../code/tests/scheduler.rs:states_use}}
```

## A fixed step {#a-fixed-step}

Simulation often needs a fixed time step, whatever the frame rate. With a `FixedTime` resource in
the world, the scheduler runs the `FixedUpdate` stage as many times per frame as the accumulated
time allows, and carries the rest over:

```rust
{{#include ../code/tests/scheduler.rs:fixed}}
```

Feed it the frame's time with `accumulate` before each `run`. Without a `FixedTime`, `FixedUpdate`
runs once per frame like any other stage.
