# Performance

How fast an ECS is depends on the machine, the compiler and the shape of the work, so this chapter
does not give a speed-up to quote. It gives a way to measure, one measurement with everything needed
to repeat it, and what the measurement does and does not say.

## The benchmarks {#the-benchmarks}

`crates/apex-bench` runs the same workloads on ApexForge_ECS, on `bevy_ecs` and on `legion`, under
criterion:

<!-- i18n:skip -->

```sh
cargo bench -p apex-bench --bench benchmarks --features "bevy legion"
```

The features bring in the other two; without them only ApexForge_ECS is measured. A filter after
`--` runs some groups only, for example `-- fragmented_iter`. Criterion writes its results under
`target/criterion`, with a report in `target/criterion/report/index.html`.

Each group is one workload, written for each library in its own idiom - the bevy and legion
versions are in `crates/apex-bench/src/bevy` and `src/legion`, beside the ApexForge_ECS one in
`src/apex`:

| Group | Workload |
|---|---|
| `simple_insert` | spawn 10 000 entities of four components in one batch |
| `spawn_wide` | the same, one `spawn` call per entity |
| `commands_spawn` | 10 000 spawns of two components through commands, then apply |
| `commands_insert` | insert a component into 10 000 entities through commands |
| `add_remove_component` | insert a component into 10 000 entities, then remove it |
| `despawn` | despawn 10 000 entities one by one |
| `get_component` | read one component of 10 000 entities by id |
| `simple_iter` | 10 000 entities: add velocity to position |
| `wide_iter` | 10 000 entities: sum four components into a fifth |
| `fragmented_iter` | 26 archetypes of 20 entities: double one component |
| `heavy_compute` | 1 000 entities, a hundred matrix inversions each, on all threads |
| `changed_iter` | 10 000 entities, 1 000 changed: find them with `Changed<T>` |
| `changed_iter_static` | 10 000 entities, none changed: find that out |
| `changed_iter_frag` | 26 archetypes, one of them changed |
| `schedule` | three systems over 10 000 entities, two of which can run in parallel |
| `events` | send 10 000 events and read them all |
| `events_frame_loop` | 1 000 frames of 512 events sent and read |
| `events_frame_idle` | 10 000 frames of one event sent and read |
| `relations` | parent 10 000 children to one entity, then visit them |
| `despawn_recursive` | despawn a parent with 1 000 children |
| `propagate` | 200 chains of 50 transforms, all moved, propagated (ApexForge_ECS only) |
| `propagate_static` | the same with nothing moved |

`simple_iter` is also measured as `apex_chunked`: the same work through `for_each_chunk_mut`, which
hands out slices of a column instead of one row at a time.

## A snapshot {#a-snapshot}

One run of the suite, the median of each group:

- **Date:** 2026-12-14
- **ApexForge_ECS:** commit `b396563`
- **Others:** `bevy_ecs` 0.20.1 (feature `multi_threaded`), `legion` 0.4.0
- **Toolchain:** rustc 1.95.0, release profile of the workspace, criterion 0.3.6
- **Machine:** Intel Core i5-12400F (6 cores, 12 threads), 32 GB, Windows 11

In brackets: the other library's time divided by ApexForge_ECS's. Above 1, ApexForge_ECS is faster.

| Group | ApexForge_ECS | bevy_ecs | legion |
|---|---|---|---|
| `simple_insert` | 265.2 µs | 274.3 µs (1.03) | 206.1 µs (0.78) |
| `spawn_wide` | 533.6 µs | 589.3 µs (1.10) | - |
| `commands_spawn` | 189.7 µs | 414.8 µs (2.19) | - |
| `commands_insert` | 427.2 µs | 433.9 µs (1.02) | - |
| `add_remove_component` | 495.6 µs | 670.4 µs (1.35) | 2.40 ms (4.84) |
| `despawn` | 138.1 µs | 299.4 µs (2.17) | 430.4 µs (3.12) |
| `get_component` | 28.2 µs | 34.6 µs (1.23) | 46.6 µs (1.65) |
| `simple_iter` | 8.1 µs | 8.4 µs (1.04) | 5.4 µs (0.67) |
| `simple_iter`, chunked | 6.1 µs | - | - |
| `wide_iter` | 3.3 µs | 3.3 µs (1.01) | 2.1 µs (0.64) |
| `fragmented_iter` | 188 ns | 121 ns (0.64) | 163 ns (0.87) |
| `heavy_compute` | 402.1 µs | 455.5 µs (1.13) | 386.8 µs (0.96) |
| `changed_iter` | 5.0 µs | 7.9 µs (1.57) | - |
| `changed_iter_static` | 6 ns | 3.3 µs (550) | - |
| `changed_iter_frag` | 304 ns | 4.4 µs (14.6) | - |
| `schedule` | 30.0 µs | 37.2 µs (1.24) | 29.4 µs (0.98) |
| `events` | 12.9 µs | 24.7 µs (1.91) | - |
| `events_frame_loop` | 279.2 µs | 503.3 µs (1.80) | - |
| `events_frame_idle` | 46.2 µs | 31.2 µs (0.68) | - |
| `relations` | 573.5 µs | 576.7 µs (1.01) | - |
| `despawn_recursive` | 20.5 µs | 46.6 µs (2.27) | - |
| `propagate` | 257.2 µs | - | - |
| `propagate_static` | 98 ns | - | - |

A dash: the library has no such feature, or the group is not written for it.

## Reading it {#reading-it}

**Where ApexForge_ECS is ahead.** Finding out what changed costs little when little did: besides a tick
for each row, every column keeps the newest tick of each block of rows and of the whole column, so
a `Changed<T>` query skips the columns and blocks that nothing wrote. That is the 550× and 14.6× above; with a tenth of the rows
changed (`changed_iter`) the lead is 1.57×. Commands, despawning and sending events also come out
ahead.

**Where it is behind.**

- `fragmented_iter`: a query over many small archetypes pays more per archetype than bevy's.
  With 20 rows an archetype, that cost is most of the work.
- `simple_iter` and `wide_iter` against legion: legion's iteration is the fastest of the three on a
  dense query. `for_each_chunk_mut` closes most of the gap (6.1 µs against 5.4 µs).
- `events_frame_idle`: a reader that skips frames - a system held back by a run condition - keeps
  every event sent meanwhile (see [Events](events.md#a-system-that-does-not-run)), where bevy
  drops what is two updates old. With one event a frame that bookkeeping is most of the frame; with
  512 (`events_frame_loop`) it is lost in the work.
- `simple_insert` against legion.

**How far to trust a number.** One run on one machine. Measured again on the same machine the same
day, `fragmented_iter` moved by about 5 % between runs of the same code, and `schedule` by about as
much; take a difference of a few percent as noise. The ratios carry over between machines better
than the times do, but not exactly: caches, core counts and the compiler all move them.

**What it does not measure.** A frame of a real program runs many systems over many archetypes;
none of these groups is such a frame. To see the whole frame cost of the scheduler and its parallel
execution, run the harnesses in `crates/apex-bench/examples`:

<!-- i18n:skip -->

```sh
cargo run -p apex-bench --release --example perf
cargo run -p apex-bench --release --example parallel_diagnostics
```

## Keeping it fast {#keeping-it-fast}

The repository holds the numbers of the last recorded run in
`tools/baselines/core_bench.baseline.json`. On Windows, after `cargo bench`,

<!-- i18n:skip -->

```sh
powershell -File tools/bench_baseline.ps1
```

compares the results on disk with that baseline and reports a group of ApexForge_ECS that became more
than 20 % slower. It checks the bevy and legion numbers first: if they moved, the machine moved, and
the comparison is refused instead of reported as a regression. `-Record` writes a new baseline.
