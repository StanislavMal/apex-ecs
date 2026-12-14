# Parallelism

ApexForge_ECS runs systems on several threads without you writing any synchronisation. It can do
that because every system declares what it touches, and the scheduler only runs systems at the same
time when their declarations do not overlap.

## Systems side by side {#systems-side-by-side}

Three systems that touch different components, and a fourth that writes what one of them reads:

```rust
{{#include ../code/tests/parallelism.rs:disjoint}}
```

```rust
{{#include ../code/tests/parallelism.rs:overlapping}}
```

and one exclusive system, which can touch anything:

```rust
{{#include ../code/tests/parallelism.rs:exclusive}}
```

`debug_plan` shows what the scheduler made of them:

```rust
{{#include ../code/tests/parallelism.rs:plan}}
```

```text
Group 0 [PARALLEL] (Update) :
  - regenerate [par | R:0 W:1]
  - fade [par | R:0 W:1]
  - friction [par | R:0 W:1]
Group 1 [parallel/single] (Update) :
  - movement [par | R:1 W:1]
Group 2 [sequential] (Update) :
  - census [seq | full &mut World]
```

`regenerate`, `fade` and `friction` share nothing and form one group that may run at once.
`movement` reads the `Velocity` that `friction` writes, so it runs after it. The exclusive `census`
runs alone. `debug_plan_verbose` adds which data caused each split.

Two systems conflict when one writes something the other reads or writes: a component, a resource
or an event type. Reading the same data never conflicts.

Whether a group really goes to several threads is decided frame by frame: the scheduler measures
how long each stage takes and runs a stage that is too small to gain from threads on one thread.
The result is the same either way. `run_sequential` runs everything on the calling thread - for
tests and debugging:

```rust
{{#include ../code/tests/parallelism.rs:sequential}}
```

## One query across threads {#one-query-across-threads}

A system with a lot of rows to process can split its own query: `par_for_each` and
`par_for_each_mut` hand ranges of rows to different threads:

```rust
{{#include ../code/tests/parallelism.rs:par_for_each}}
```

The closure runs on several threads at once, so it must not depend on the order of the rows, and
whatever it captures must be safe to share. For small queries the split costs more than it saves;
it pays off from thousands of rows of real work. `par_for_each_chunk` and `par_for_each_chunk_mut`
do the same with slices.

## Deterministic spawning {#deterministic-spawning}

Systems that run in parallel and spawn entities through commands reserve ids at the same time, so
by default which entity gets which id can differ from run to run. For replays, rollback networking
and reproducible tests, the scheduler can make it deterministic:

```rust
{{#include ../code/tests/parallelism.rs:deterministic}}
```

Each system then draws its ids from a block of its own, and the same world with the same inputs gets
the same ids on every run. It costs some id space, so it is off by default.
