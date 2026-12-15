# Changelog

## [Unreleased]

## [0.1.1] - 2026-12-15 (`apex-ecs` only)

### Fixed — the README's links on crates.io (2026-12-15)

- crates.io resolves a readme's relative links against the crate's own directory, so on the 0.1.0
  pages every link into the book, to the licence and to the examples was dead. The README links
  absolute URLs only, and a test holds every shipped readme to that. The README also gained
  badges, the `cargo add apex-ecs` line and a link to docs.rs.

## [0.1.0] - 2026-12-15

The first release on crates.io: `apex-ecs` (one crate for all of it), `apex-core`, `apex-macros`,
`apex-scheduler`, `apex-serialization`, `apex-isolated`, `apex-scripting` and `apex-hot-reload` at
`0.1.0`; `apexforge` and `apexforge-ecs` at `0.0.1` hold the project's names. The documentation is
the book at <https://stanislavmal.github.io/apex-ecs/> and the API reference on docs.rs.

### Fixed — one scheduler over several worlds reads the events of each (2026-12-14)

- **A reader's event cursor is per world.** A cursor is a seat in one world's queue, and a host
  may run one scheduler over several worlds - an editor runs its document's scheduler over the
  play world it forks and back. The readers' cursors were declared once per scheduler, in the
  first world: in the next one a reader read through a seat that did not exist there, its queue
  had no readers at all, and every event in it was dropped as read - a click in an editor's play
  world never reached its widget. Now each world seats each reader the first time the scheduler
  runs it, a reader resumes where it stopped when the scheduler comes back to a world, a removed
  system gives back its seat in each world when the scheduler next runs it, and the cursors of a
  world that is gone are dropped. Gates: `one_scheduler_reads_the_events_of_every_world_it_runs`
  (both executors, `fn` and `system!` readers, an event sent before a world's first frame),
  `a_reader_removed_in_another_world_gives_back_its_seat_in_each` and
  `event_cursors_drop_the_groups_of_worlds_that_are_gone`; five injections, each caught.

### Added — ready for crates.io (2026-12-14)

- **`apex-ecs`, one crate for all of it.** Its root is `apex-core`; `scheduler`, `serialization`,
  `isolated`, `hot_reload` and `scripting` (feature `scripting`) are the other crates whole;
  `apex_ecs::prelude` is the preludes of the core and the scheduler together.
- **The derives work through the facade.** `#[derive(Component)]`, `#[derive(Bundle)]` and
  `#[derive(Scriptable)]` read the manifest of the deriving crate and name `apex-core` (or
  `apex-scripting`) the way that crate can: directly, under a renamed dependency, or through
  `apex_ecs`. `#[apex(crate = path)]` names the path by hand, for a crate that reaches the ECS
  through a re-export of its own.
- Every published crate carries a description, keywords, categories, the repository, the book as
  its homepage, the README and the MIT licence text (`LICENSE`). Dependencies between the crates
  carry versions. `apexforge` and `apexforge-ecs` hold the brand names.
- `apex-core` no longer depends on `bitvec` and `thunderdome`, nor `apex-scripting` on `rustc-hash`:
  none of them was used, and every user would have built them.

### Added — the book is published (2026-12-14)

- CI publishes both books on GitHub Pages from `main`, once the tests and the book build are green:
  the English book at <https://stanislavmal.github.io/apex-ecs/>, the Russian one under `ru/`.
- Every page links to the same page and section in the other language (`book/lang-switch.js`).

### Fixed — the core's open debts closed before the first release (2026-12-14)

- **A filtered snapshot names the relations it leaves out.** A relation with one end captured and the
  other filtered out cannot be saved; it used to vanish without a word, and the captured end loaded
  unattached. `WorldSnapshot::dropped_relations` (`DroppedRelation`: subject, target, kind name)
  lists them, from `snapshot_with_filter`/`snapshot_opts` and `snapshot_entities` alike. It is a
  report about the capture, not part of the document. New `World::relations_from(subject)`.
- **A diff carries the order of children.** Swapped children, or a child inserted before the others,
  came out of `apply_diff_to_snapshot` in the old order. A sibling group whose order applying would
  get wrong is now carried whole (its old edges removed, its new ones added in order); the byte form
  of a diff is unchanged.
- **The JSON doors of the world read a type registered binary.** `World::component_json*`,
  `set_component_json*` and `apply_component_json*` take the type's JSON fns, whichever format it was
  registered with; only a type with context-dependent fns in one other format is refused.
- **Misuse reports go through the world's error mode wherever there is a world:** a `DynItem` read
  with the wrong type (an error), a template parameter for a component the prefab's root lacks, an
  event a bridge received with no handler or could not decode, and the sends a bridge end dropped
  (reported to that end's world on its next `apply_incoming`, once per reason).
- **A template parameter whose value does not serialize refuses the prefab** — `instantiate` returns
  `SerializeFailed` and leaves nothing spawned, rather than spawn with the prefab's value as though the
  parameter were not set. `TemplateParams::json_override_failures` lists such parameters.
- **`Commands` dropped with commands in them say so** for any command, not only for queued spawns;
  `clear()` discards on purpose and says nothing.
- **Breaking:** `BridgeStats` has private fields: make one with `Default`.

### Security — the core's dependency policy (2026-12-14)

- `serde_json` 1.0.157 (RUSTSEC-2026-0649, -0650, -0659) and `crossbeam-epoch` 0.9.21
  (RUSTSEC-2026-0204).
- **Breaking:** the `cgmath` feature of `apex-core` is removed: `cgmath` is unmaintained and has an
  unsound function, and the feature existed for one benchmark.
- `deny.toml` of the core and a `cargo deny` job in CI on every push: known vulnerabilities, yanked
  versions, licences from an explicit list, crates.io only. The comparison stand `apex-bench` is left
  out of the graph, with the reason in the file.

### Added — the Russian book (2026-12-14)

- The book is translated into Russian through gettext (`book/po/ru.po`; rules and glossary in
  `book/po/README.md`). There is one source, the English text. The code in the chapters is not
  translated: it is included from the same tests. Build with `MDBOOK_BOOK__LANGUAGE=ru mdbook build
  book` and `mdbook-i18n-helpers` 0.4.0. CI builds both books and checks with `msgcmp` that the
  translation covers the current English text.
- Section headings in the English source carry explicit `{#id}`, the same ids mdBook generated
  before: no section address changed, and they are the same in both books.
- Book gates: the test `translation` (the catalog is complete, and every entry keeps the code, links
  and emphasis of the English) and `no_wrapped_line_opens_a_list`. In the chapter "Events" a wrapped
  line began with `- `, and the middle of a sentence rendered as a list item; fixed.

### Removed — reading wire v0–v3 documents, and the `bincode` dependency (LEGACY-BINCODE, 2026-12-14)

- **Breaking for old files:** a snapshot or diff of version 3 or older is no longer read. A text
  document gives `VersionMismatch { expected: 4, found }`; a binary one without the magic word
  `APXW`/`APXD` gives `NotADocument`. To keep such a document, read it with a build from before this
  change and write it again.
- Removed `ComponentInfo::legacy_bincode`, `ResourceSerdeFns::legacy_bincode`,
  `World::restore_resource_serde_legacy_bincode`, `Resources::restore_serde_legacy_bincode`,
  `DataFormat::LegacyBincode`, and the variants `SerializationError::LegacyBincode` and
  `LegacyPayload`. `bincode` 1.x (unmaintained, RUSTSEC-2025-0141) is no longer in the dependency
  graph.

### Changed — the public rustdoc of `apex-core` carries no internal codes (DOC-INTERNAL-REFS, 2026-12-14)

- The docs of 146 public items no longer carry audit, wave and campaign codes, `§0.2a`, engine `TD-`
  ids or dates; their meaning is kept in plain words. Twelve docs that had gone false are fixed:
  among them, `World::get_mut` and `try_resource_mut` are lazy and mark a change only on a write;
  `SystemParam::State` and `get_param`; `#[require]` works on wasm too. The panic messages about a
  system whose parameters conflict and about an undeclared context read lost their internal labels.

### Changed — the public API narrowed before the first release (PUBLIC-SURFACE, 2026-12-14)

- **Breaking:** removed `Scheduler::event_pipeline`/`EventPipelineBuilder` (the scheduler orders
  senders before readers itself; anything else is `.before()`/`.after()`),
  `World::as_parallel_world`/`ParallelWorld`, `World::template_registry` (use `World::has_template`),
  `archetype_chunks`, and the variants `ComponentSerdeError::FormatMismatch`,
  `SerializationError::DiffError` and `ScriptError::Watcher`.
- **Breaking:** the crate `apex-graph` became a private module of `apex-scheduler` (it was
  `publish = false`, while the published scheduler depended on it).
- **Breaking:** `WorldQuery` is sealed: only the core's query shapes implement it, and its methods are
  hidden from the docs. The fields of `Archetype` are private; use `id()`, `component_ids()`,
  `columns()`, `entities()`. The constructors and writing methods of archetypes, columns and
  `EntityAllocator` are internal. The modules of `apex-scripting` and `apex-hot-reload` are private;
  what they offer is re-exported at the crate root.
- The full list, with reasons, is the PUBLIC-SURFACE entry of `plans/TECH_DEBT.md`.

### Changed — the old guides are removed; the book covers their topics (2026-12-14)

- **Removed** the old user guide of the core and the scripting guide of `apex-scripting` (ADR-026):
  the public documentation is the book in `book/` and rustdoc. Topics the book did not have moved
  into it as tests: the chapter **Entity templates** (templates, parameters,
  `Commands::spawn_template`, a parent, `impl_entity_template!`); in the scripting chapter, `Vec` and
  `HashMap` in Lua, `entity_count`/`read_resource`/`inspect`, the sandbox, and a table of every Lua
  function. The advanced mechanisms (`SystemParam` used directly, `MainWorld`, `QueryBuilder`, a
  hand-written `ScriptableRegistrar`) are in rustdoc.
- **Scripts: `get_component`/`set_component` worked only in `run()`.** A Lua system must declare a
  component in `query`, and the declaration refused any type without `Scriptable`, which is exactly
  the types these functions exist for. New `WorldScriptingExt::register_scriptable_json::<T>()` /
  `ScriptEngine::register_component_json::<T>()`: a type with a serde form is declared in `query` as
  `Read:T`/`Write:T` (`Changed`/`Added` on it are refused with the reason: `query` has no Lua form
  for it).
- **`inspect` printed fields in random order, lost keys that are not strings, and called a function
  `<userdata>`.** Fields are now sorted, keys of any type are shown (`[10]`, `[true]`), and anything
  else by its Lua type (`<function>`). `unpack` is gone from the sandbox list: Lua 5.4 has only
  `table.unpack`.

### Changed — documentation of the public API, and what writing it turned up (2026-12-14)

- **Breaking for hand-written implementations:** `Bundle` is an `unsafe trait`, and `write_into`,
  `write_into_batch` and `write_data_into_batch` are `unsafe fn`. Safe code could call `write_into`
  with an invented row and write past a column, and a hand-written implementation with a wrong
  `static_component_ids` or `needs_drop` wrote into the wrong column, with no `unsafe` on the writing
  side. `#[derive(Bundle)]`, tuples and components are not affected. Gates: the trybuild fixtures
  `bundle_write_is_unsafe` and `bundle_impl_is_unsafe`.
- **`Scheduler` is `Send`.** A system with non-`Send` state (`add_dynamic_nonsend_system`) is bound to
  the thread that registered it: running it on another thread panics with the system's name, and
  removing it there leaks it instead of running its destructor. `unsafe impl Send for IsolatedWorld`
  is gone: `IsolatedWorld` is now `Send` on its own, and the old claim (false whenever its scheduler
  held such a system) is no longer needed.
- **Prefabs read and write components through their JSON fns.** A prefab took the first registered
  pair, which `register_component_serde` makes binary: `entity_to_prefab` of such a component failed,
  and loading `{"current":1,"max":2}` silently gave other numbers. A component with no JSON form is
  `SerializationError::PayloadFormat`, naming it.
- A prefab from a newer build is `PrefabError::NewerPrefabVersion` (it used to load as is);
  `UnmigratablePrefabVersion` now tells the truth (an old version with no migration step).
- `PrefabPlugin::reapply_asset` spawns all the new instances first and removes the old ones after: a
  prefab edit with an error no longer leaves the scene half rebuilt or loses the list of instances.
- `Events::clear` no longer forgets the free cursor slots: a reader added after a `clear` and the
  removal of another reader got a number past the end of the cursors and saw no event at all.
- `enable_event_ordering` works after the plan is first built too (the graph is rebuilt); the edges of
  the first build used to stay.
- `every_n_frames(0)` panics with the reason (it used to run once and then never). Tuples of 9 and 10
  conditions are `Condition` (they were missing).
- `ScriptEngine::load_scripts` loads scripts in file-name order, so the first (active) one is the same
  on every platform.
- Documentation: every public item of the eight crates has rustdoc, with `#![warn(missing_docs)]` in
  each (CI denies warnings). A README at the root, whose example is a test of the book, checked letter
  for letter. Docs that lied about behaviour are fixed (among them "`Scheduler` is never `Send`",
  "`register_component_serde` gives a prefab error", and the docs of `Scheduler::run` and
  `configure_stages`, which had drifted onto other items). `apex-core` no longer pulls the unused
  `apex-graph`.

### Fixed — a system split by rows: no shared `&mut`, and a system whose parameters have state is not split (2026-12-14)

- A system whose parameter has state of its own (`SystemParam::State` of non-zero size) counted as
  stateless, because the check looked at the size of the function rather than of its parameters'
  state, and the scheduler split it by rows. On the stand, one such system ran a frame as 8 tasks,
  all writing the same state: a race from safe code (`ROWSPLIT-SELF-ALIAS`). Now only a system whose
  function and parameter state are both zero-sized is stateless; any other runs as one task.
- The tasks of a split system no longer form a `&mut` to one wrapper (`FnParSystem`, the
  `AutoSystem` adapters) at the same time: they take a shared reference, and the body runs through a
  zero-sized borrow of its own per task (`ParSystem::splittable`/`run_split`, internal). Splitting of
  stateless systems (a plain fn, `system!`, a `par`/`par_access` closure without captures) is kept.
- The gate `asd_row_split_no_descriptor_aliasing` split nothing: one system over 256 entities is below
  the cold-start threshold, and the stage ran on one thread. It and the new stand `tests/row_split.rs`
  force the parallel path.

### Changed — run conditions on the golden path; `or_else` as the first condition; a stage of your own beside a standard one; names in the plan (2026-12-14)

- **Fixed:** `or_else` as a system's first condition made it unconditional (`Or([always, a])`). Now
  the first `or_else` is the whole condition: `s.or_else(a).or_else(b)` is `a || b`, as the docs of
  `ConditionTree` promised.
- `run_if_cond`, `or_else`, `or_else_cond` and `par_for_each_used` work directly on a function system
  (`FnSystemExt`), without `.into_config()`. The ready conditions (`resource_exists`,
  `resource_equals`, `any_with_component`, `every_n_frames`, `run_until`, `not`) and the trait
  `Condition` are in `apex_scheduler::prelude`.
- Documentation: conditions are checked in order up to the first that decides; a condition with a
  counter counts the frames on which it was asked (the claim that conditions have no state was
  wrong).
- `Scheduler::insert_stage_before(anchor, stage)` / `insert_stage_after`: a stage of your own beside a
  standard one, with the rest in place (`configure_stages` wanted the whole order, and the standard
  stages left out of it went to the end). Panics with the names if `anchor` is not in the order.
- The plan output names groups **`Group N`** (it was `Stage N`, easy to confuse with stages such as
  `Update`). **Migration:** code that parsed the text of `debug_plan` by `"Stage "` should use
  `plan_groups()`. New: `Scheduler::plan_groups()` (system names by group, in execution order) and
  `Scheduler::system_name(SystemId)`.
- `debug_plan_verbose` and the conflict reasons name resources and types that appeared after the
  first run (they said `<component>`; commit `b09d8c1`). A type with no name is `<unnamed type>`.

### Changed — the core's examples rewritten: one idea per file, the golden path, output that proves it (2026-12-14)

- `crates/apex-examples`: 22 examples instead of 14 (the catalog is
  `crates/apex-examples/README.md`). New: `ecs_guide`, `system_macro`, `change_detection`,
  `component_hooks`, `single`, `error_handling`, `events`, `event_queues`, `optional_components`,
  `bundles`, `system_ordering`, `run_conditions`, `states`, `fixed_timestep`, `parallel_query`,
  `relations`, `transform_hierarchy`, `prefabs`, `isolated_world`, `serialization`, `hot_reload`;
  `scripting` is rewritten. Removed: `basic`, `bundle_composition`, `event_pipeline`,
  `maybe_and_events`, `stages`, `transform_example`, `prefab_isolated`, `serialization_hot_reload`,
  `scheduling_features`, `system_param`, `hot_reload_test`, `run_tests_and_examples.txt`.
- The mistakes of the old examples are not carried over: position integrated twice per frame
  (`basic`), a fake `ChildOf` pair (`serialization_hot_reload`), a bridge that "delivered" nothing
  (`prefab_isolated`), wrong comments (`maybe_and_events`).
- The checks that lived in examples are tests now: `apex-scheduler/tests/scheduling_scenarios.rs`,
  `system_param_markers.rs`, `apex-scripting/tests/lua_api.rs`,
  `apex-core/tests/transform_change_ticks.rs`.
- The measuring stands `perf` and `parallel_diagnostics` moved to `apex-bench`
  (`cargo run -p apex-bench --release --example perf`), with fixes: the chunk configuration is
  applied, building the scheduler and resetting the world are outside the timing, a warm-up,
  medians; a double division in the progress line; windows of 200–2000 frames instead of 20.

### Changed — events: an unregistered type is named, and refused before the first run; `EventReader::iter()` is an iterator (2026-12-14)

- **An unregistered event type is named.** Every path that finds no queue (`event_reader`/
  `event_writer`, the `EventReader`/`EventWriter` parameters, `events()`) panics naming the type and
  the call to make: ``call `world.add_event::<my_game::Alarm>()` ``. It used to say
  `event_writer_unchecked: event type not registered`, with no type and no system, pointing at an
  internal function. New: `World::check_event_access(system, &access) -> Result<(), UnregisteredEvent>`
  and `assert_event_access`. **The scheduler checks the declarations of all systems before the first
  run** (and when the plan is rebuilt), and refuses with the names of the system, the type and the
  call. The rule, as in Bevy: event types of systems are registered explicitly with `add_event` when
  the world is built; only `send_event` registers by itself. **Migration:** a type that a Startup
  system used to register must be registered before the first `run`.
- **`EventReader::iter()` is a real iterator.** It returns `std::slice::Iter` instead of `&[T]`:
  `reader.iter().map(..)` compiles in a plain fn and in `system!` (`hits: &[E]`). New `as_slice()` and
  `for e in &reader`. **Migration:** where the result of `iter()` was used as a slice
  (`.iter().iter()`, `.to_vec()`, an index, a `&[T]` argument), write `as_slice()`.
- **Event docs fixed:** `Events<T>` is `Sync` when `T: Send + Sync` (the docs said it is not);
  nobody flushes a `DelayedQueue` by itself, its owner calls `flush_delayed` (the docs said
  "automatically from `World::tick()`").

### Changed — resource changes in systems; hooks `on_insert`/`on_replace`, `on_remove` before the removal; `system!` without the prelude (2026-12-14)

- **A system sees a resource change.** `Res<T>`/`ResMut<T>` answer `is_changed()`/`is_added()` in the
  system's own window (since its last run, like its `Changed<T>` queries); `Res::last_changed()`,
  `ResMut::set_changed()`. A resource has an added tick: `insert_resource` over a present value is a
  replacement (a change), not an addition. New parameters `Option<Res<T>>`/`Option<ResMut<T>>`. On the
  world: `is_resource_changed::<T>()`, `is_resource_added::<T>()`, `resource_added_tick::<T>()`. The
  conditions `resource_changed::<T>()` (panics naming the resource if it is absent),
  `resource_exists_and_changed::<T>()` and `resource_added::<T>()` declare a read of `T` and are in
  the scheduler's prelude. **Migration:** a hand-written
  `resource_changed_tick(..).is_newer_than(world.last_run_tick())` becomes `res.is_changed()`,
  `world.is_resource_changed::<T>()` or a condition; `Res` is no longer a tuple struct (`res.0` is now
  a field of the resource itself, through `Deref`).
- **Hooks: `on_remove` sees what is removed; `on_replace` and `on_insert` are added** (as in Bevy).
  `on_replace` (before an insert overwrites the value, and before a removal) and `on_remove` (before a
  removal) run BEFORE the value goes, on every road: `remove`, `despawn`, the cascade of a parent's
  despawn, commands, `clear_entities`. The value is read with `world.get`, and on a despawn the entity
  is alive. `on_insert` runs after any write of the value (after `on_add` for a new one). A hook may
  change the world structurally; the same operation on the same pair from its own hook does not call
  it again. **Migration:** an `on_remove` hook that relied on the component being gone or the entity
  dead now sees them in place; the workaround "remove and insert again for the hooks" is the pair
  `on_replace` + `on_insert`.
- **`system!` does not depend on the prelude.** The macro named `ResRead`/`ResWrite`/`Listen`/`Emit`
  without a path, so a `system!` with a resource or an event did not compile without
  `use apex_core::prelude::*`.
- **Prelude: `QueryParam`/`CommandsParam` removed** (they are only used by the unsafe
  `SystemParam::fetch`). **Migration:** `use apex_core::{CommandsParam, QueryParam};`. The rule of the
  prelude: everything in it is usable without `unsafe` (`docs/CONVENTIONS.md` §2).
- The docs of `fn_system` no longer mention the nonexistent `CachedQuery<Q>` and `Local<T>`.

### Fixed — scripting: auto-commit, print/log, hot reload (2026-12-14)

- **Auto-commit no longer loses the last row.** With `set_auto_commit(true)` a row of a `query`
  iterator was committed only when the next one was asked for, so a `break` or `return` out of a `for`
  silently lost the write to the last row. `query()` now gives `for` a Lua 5.4 closing value as its
  fourth value: a row is committed exactly once, when the loop moves to the next row or leaves the
  loop, however it ends. A row whose loop body raised an error is not committed (a warning names the
  entity). An iterator called by hand outside a `for` commits its last row at the end of the run
  (`run()`, or the run of a script system), unless the run ended in an error. **Migration:** none;
  `local a, b, c, d = query(...)` now sees the extra values.
- **`print`/`log`/`log_debug`/`log_warn`/`log_error` take any values**, like Lua's `print`: any number
  of arguments of any type, each through `tostring`, separated by tabs. An argument that was not a
  string (`print({1,2})`, `print(nil)`) used to be a runtime error that stopped the script.
- **Hot reload no longer loses an edit inside the 50 ms window.** A file change that arrived within
  50 ms of a script reload was skipped forever (an editor that saves in two writes left the first,
  incomplete one loaded). It is now postponed, and the first `poll_hot_reload()` after the window reads
  the file again.

### Fixed — prefabs, templates, isolated worlds (2026-12-14)

- **Prefabs: template parameters are applied in `PrefabLoader::instantiate`.** `params` (the fifth
  argument) used to be passed down the recursion and ignored: a `TemplateParam` with
  `component_type_name()` silently did not change the prefab. Now a parameter that names a component
  of the prefab's root replaces its value. It acts on the root only (the children keep their values).
  Precedence on the root: the prefab, then `params`, then the per-copy `overrides`. A parameter that
  names a component the root lacks is skipped with a warning. **Migration:** spawning a prefab
  template (`spawn_template_with`) with such a parameter used to ADD the component; now it is a warning
  and a skip; add a component through `overrides`.
- **`IsolatedWorld::tick` advances the tick as `Scheduler::run` does.** An extra `world.tick()` before
  `run` added one tick per frame of an isolated world (`Changed<T>` was not affected, but its clock
  drifted from an ordinary scheduler's). **Migration:** none; code comparing absolute ticks of an
  isolated world between frames sees one less per frame.
- **`CloneableBridge::pair()` / `pair_with_config(config)`.** Two cloneable ends, each sending to the
  other: an end is put into a world as a resource, systems send through `Res<CloneableBridge>`, and
  `sync_bridge_cloneable` in `First` applies what arrived. `CloneableBridge::new(outgoing, incoming)`
  from raw channels stays (its directions are easy to mix up; prefer `pair()`). Each end has its own
  registry of typed events (`register_event` on the receiving end). The book, "Isolated worlds",
  section "Sending from systems".
- **Template docs:** the examples of `template.rs` are compiled doctests; references to the
  nonexistent `World::spawn_from_template` are replaced by `World::spawn_template[_with]`; the book's
  "Serialization" chapter describes prefab overrides and parameters.

### Changed — reads through a system's context are checked against its declared access; `Related<R>` (2026-12-14)

- The safe readers of `SystemContext` (`query`, `query_changed`, `query_relation`, `query_wildcard`,
  `resource`, `try_resource`), in a body that receives the context itself (a hand-written
  `AutoSystem`, a `par`/`par_access` closure, a dynamic system from `add_dynamic_system` or
  `add_dynamic_nonsend_system`), **check the type read against the declared access** and panic naming
  the system and the type (`CTX-READS`). An undeclared read used to run beside a parallel system that
  wrote the type: a race from safe code (confirmed by a probe). The `With`/`Without` filters,
  `entity_count` and reading relations need no declaration. **Migration:** declare what is read
  (`type Resources`/`type Query`, `access_desc!(read<T>)`) or the whole world (`NEEDS_WHOLE_WORLD`,
  `AccessDescriptor::whole_world()`).
- `ctx: Ctx` in `system!` declares the whole world **wherever it stands** (as the last parameter it
  declared nothing and ran beside writers), and **is refused at registration beside a writing
  parameter** (`ResMut<T>`, `(&mut T,)`): the body read through `ctx` what the parameter held as `&mut`
  (like `&World` beside a mutable parameter in Bevy). **Migration:** take what is read through
  parameters: `Res<T>`, a query, and `Related<R>` for relations.
- New: `Related<R>`, a parameter that reads relations (`targets_of`, `target_of`, `has_relation`) for
  `system!` and plain-fn systems, with no access declaration (relations change only through
  `&mut World`); in the prelude. `AutoSystem::CONTEXT_READS` (`#[doc(hidden)]`, set by `system!`) and
  `ContextReads`; `access::ParamAccess::reads_world`/`read_world`, `ParamOverlap::World`;
  `world::DeclaredReads` and `SystemContext::with_declared_reads` (`#[doc(hidden)]`, a seam of the
  scheduler).
- `SystemContext::world_ref` is an `unsafe fn` (it handed out `&World` past the check). The safe query
  readers require `Q: WorldQuerySystemAccess` (every query shape implements it).
- Scripting: a script system declares a read of every resource bound by the time of
  `register_systems` (`read_resource` may name any of them; a script used to read a resource beside a
  Rust system writing it). A resource bound later reads as `nil` from it, with a warning.
  `ResourceBinding` has a new field `type_id`.

### Changed — the parameters of one system are checked against each other; the pipeline's `Transformer` role is removed (2026-12-14)

- A system two of whose parameters take one value, at least one of them writing it (two `ResMut<T>`,
  `Res<T>` + `ResMut<T>`, `Query<&mut A>` + `Query<&A>`, a reader and a writer of one event type, or
  two readers, `&mut Commands` twice), **is refused at registration**, with a panic naming the system,
  both parameters and the shared value (`PARAM-SELF-CONFLICT`; like `error[B0001]` in Bevy). Such a
  system used to run with two live borrows of one value. Queries kept apart by filters (`With<M>` or a
  term `&M` in one, `Without<M>` in the other) pass. **Migration:** add `Without<…>` to the second
  query or merge the queries; an event turned into another is another type.
- New: `access::ParamAccess`, `SystemParam::param_accesses`, `WorldQuerySystemAccess::param_access`,
  `ResourceAccessList::resource_param_accesses`, `EventAccessList::event_param_accesses` (all with
  defaults), `system_param::assert_system_params_disjoint`/`assert_auto_system_params_disjoint`.
- `SystemContext::commands` is an `unsafe fn` (two calls handed out two `&mut` of one buffer). A second
  `cmd: Cmd` in `system!` is a compile error.
- **Removed:** `EventPipelineBuilder::transformed_by`, `PipelineRole::Transformer`,
  `PipelineValidationError::TransformerIncomplete`. The role required `Listen<E>` + `Emit<E>` of one
  type; such a system no longer registers (and would read back its own events). The link between
  types is the consumer of one pipeline and the producer of the next (`examples/event_pipeline.rs`).

### Changed — the ways around the access check are `unsafe`; `SystemParam` is an `unsafe trait` (2026-12-14)

- `SystemContext::query_unchecked`, `resource_mut_unchecked`, `try_resource_mut_unchecked`,
  `event_reader_unchecked`, `event_reader_persistent_auto`, `event_writer_unchecked`,
  `fetch_unchecked`, `World::event_reader_unchecked`/`event_writer_unchecked`, and
  `SystemParam::fetch`/`get_param`/`validate` are `unsafe fn`; `SystemParam` is an `unsafe trait`.
  Being safe, they handed out two live `&mut` of one value through a shared reference
  (`UNCHECKED-ESCAPES`). **Migration:** a call from the body of `AutoSystem::run` or `par_access` goes
  in `unsafe {}` with the reason that the system declared the access; an implementation of
  `SystemParam` of your own is `unsafe impl`. Ordinary systems (functions with parameters, `system!`)
  do not change.

### Fixed — a query over a relation only reads (2026-12-14)

- `World::query_relation`/`query_wildcard` and `ctx.query_relation`/`ctx.query_wildcard` require
  `ReadOnlyWorldQuery`: through a shared reference, a writing shape gave two live `Mut<T>` of one
  component (`RELATION-QUERY-ALIAS`). Write the subjects by their ids through `get_mut`/`query_mut`.

### Fixed — everything the scheduler runs has its own `Changed` window; a query through the world uses the world's window (2026-12-14)

- `World::query`, `query_mut`, `Query::new`, `new_mut`, `new_unchecked`, `query_relation` and
  `query_wildcard` compare `Changed<T>`/`Added<T>` with the world's window (`World::last_run_tick`),
  not with zero: outside the scheduler, with the end of the last frame; before the first frame,
  everything is new. Such a query used to see every row as changed, always (`EXCL-CHANGED`).
- An exclusive system sees in `world.query` what changed since ITS last run, also after sleeping
  under `run_if` and after the plan was rebuilt. A `run_if` condition sees the changes since it was
  last checked, including those made by a late stage of the previous frame.
- `ctx.query_relation`/`ctx.query_wildcard` in a system, and the Lua filters `Changed:`/`Added:`, use
  the window of their system. `SystemContext::last_run()` is public.
- The window of a system that has not run yet is `Tick::first_window` (new); `Tick::ZERO` stopped
  meaning "before everything" after 2³¹ ticks. The scheduler's windows are clamped every 2²⁶ ticks, as
  the world's rows are; `Scheduler::check_change_ticks` is for a loop of your own.

### Fixed — an explicit order through a chain of systems no longer makes a false cycle; `run_if` on a function comes from the prelude (2026-12-14)

- A write conflict (two `ResMut` of one resource, and the like) is ordered by registration only if
  the explicit orders have not already ordered the pair, also through a chain (`first -> update -> a`):
  the registration order of systems can no longer turn a complete, consistent explicit order into a
  cycle (`SCHED-TRANSITIVE-CYCLE`).
- `apex_scheduler::prelude` exports `FnSystemExt` (`.run_if` on a plain function)
  (`PRELUDE-FNSYSTEMEXT`).

### Fixed — reloading scripts does not reset `Changed`; rebuilding the plan resets it for nobody (2026-12-14)

- `ScriptEngine::register_systems` does nothing while no script has changed since it last registered
  into the same scheduler: calling it every frame is free, and `Changed:`/`Added:` in Lua no longer see
  everything on every frame. Into another scheduler it registers without removing anything there.
  `poll_hot_reload()` returns whether a script was reloaded. `Scheduler::id()` is new.
- Rebuilding the plan (adding or removing any system) no longer zeroes the `last_run` of the systems:
  on the next frame every system used to see every entity as changed (`SCRIPT-RELOAD-LOOP`).

### Fixed — `#[derive(Scriptable)]` does not need a dependency on `mlua` of its own (2026-12-14)

- `apex_scripting` re-exports `mlua`, and the derive names it `::apex_scripting::mlua`: a crate using
  the derive no longer needs `mlua` among its dependencies, and does not pull another version of the
  VM (`SCRIPTABLE-MLUA-PATH`).

### Fixed — a hierarchy survives a restore into a fresh world; skipping relations of an unknown kind is no longer silent (2026-12-14)

- `World::new` registers the built-in relation kinds (`ChildOf`, `Owns`, `Likes`): a snapshot with a
  hierarchy restored into `World::new()` no longer comes back flat. A kind of your own:
  `World::register_relation_kind::<R>()` (new) or `WorldRegistrar::register_relation_kind`.
- Relations of a kind the world does not know are still skipped (a document whose kind was removed
  stays readable), but the skip goes to the world's `ErrorHandler`, one report per kind with the
  count, instead of a line in the log (`SERDE-RELKIND`).

### Fixed — events reach their readers, whoever sent them and whenever the reader first runs (2026-12-14)

- An event sent by something other than a writer system (`world.send_event` between frames, a
  bridge's `apply_incoming`, `Removed<T>` when commands are applied, `emit_event` from Lua) no longer
  lies unread forever: the scheduler makes it readable at the start of the frame and after every
  stage (`World::flush_pending_events`; 2.2 ns per queue per flush). The workaround `flush_all_events`
  is not needed.
- The cursor of a declared reader is made when the plan is built, not on its first run: a reader
  switched off by `run_if` from the first frame gets everything accumulated (ADR-010). A removed system
  returns its cursors; a reader that is declared but whose body never builds it holds no queue; a
  dynamic system that declared a read reads each event once (`EVENTS-FIRST-RUN`,
  `EVENTS-OUTSIDE-SEND`).

### Added — the ApexForge_ECS book: its frame and "Quick start" (2026-12-13)

- The public documentation moves into the book `book/` (mdBook, English). The code in its chapters is
  included from the tests of `book/code`, which `cargo test` compiles and runs; the gate
  `book_includes` lets no hand-written code into a chapter (ADR-026, `plans/archive/DOCS_BOOK.md`).
  The old guide is frozen.
- CI builds the book (job `book`, mdBook 0.5.4). mdBook's playground is off: it wrapped snippets in a
  hidden `fn main` that the tests never compiled; the gate `book_includes` holds that (2026-12-14).
- Chapters of "Core concepts": Entities and components, The world, Archetypes and storage
  (2026-12-14).
- Chapters of "Queries": Queries, Filters, Change detection (2026-12-14).
- Chapters "Systems", Resources, Events, Commands (2026-12-14). Found on the way: `EVENTS-FIRST-RUN`
  in the debt registry.
- Chapters The scheduler, Parallelism (2026-12-14). Found on the way: `SCHED-TRANSITIVE-CYCLE`,
  `PRELUDE-FNSYSTEMEXT`.
- Chapters Relations and hierarchies, Serialization, Isolated worlds (2026-12-14). Found on the way:
  `EVENTS-OUTSIDE-SEND` (an event from outside systems, and `Removed<T>`, did not reach readers
  without `flush_all_events`), `SERDE-RELKIND` (`restore` into a world that did not know a relation
  kind lost its relations with `Ok`). The chapter Events now says which events the scheduler makes
  readable itself.
- Chapters Hot reload, Scripting with Lua (2026-12-14): "Beyond the basics" is complete. Found on the
  way: `SCRIPT-RELOAD-LOOP` (reloading scripts every frame reset `Changed:`/`Added:` of Lua systems),
  `SCRIPTABLE-MLUA-PATH` (`#[derive(Scriptable)]` needed a dependency on `mlua` of its own);
  `emit_event` from Lua is the same class as `EVENTS-OUTSIDE-SEND`.

### Changed — a query from `QueryState` borrows the component numbers; the dense pass has no bounds checks (2026-12-13)

- `QueryState::query[_mut]` no longer copies the component numbers into the query: the copy cost a
  small query more than all its work. Building a query 7.8 → 3.2 ns, reading one row 16.8 → 4.2 ns,
  `changed_iter_static` 15.6 → 6.1 ns.
- The dense pass of `for_each` takes the entity from a slice rather than by index: without a bounds
  check in the loop, the guard that closes the ticks need not keep its state in memory.
  `fragmented_iter` 214 → 190 ns, `changed_iter_frag` −19 % (`plans/active/CORE_AUDIT.md`, part 2).

### Changed — a component's column is found by a direct index (2026-12-13)

- An archetype holds an array "component number → column" instead of a linear search through its
  component list (and a hash table for wide archetypes): `changed_iter` −24 %, `get_component` −10 %,
  insert/remove/spawn −2 %. The price is two bytes of memory per component number up to the largest
  in the archetype (`plans/active/CORE_AUDIT.md`, part 2).

### Fixed — adding a relation and a static frame of `propagate_transforms` are back at their cost from before the flat hierarchy (2026-12-13)

- A relation kind's epoch no longer comes from a global atomic counter on every added pair: an edit
  marks it stale, and the first read takes a new number. `relations` (10k children) 650 → 611 µs.
- The flat hierarchy lives in `TransformScratch` behind a pointer: a frame without changes no longer
  copies it twice. `propagate_static` 113 → 102.5 ns (`plans/active/CORE_AUDIT.md`, part 2, checked
  with criterion).

### Fixed — a few heavy rows of `par_for_each` no longer run sequentially (2026-12-13)

- A query whose row count fits in one chunk (fewer than 16 rows per thread, or 64 rows) always ran
  sequentially: 100 rows of 30 µs each took 4.4 ms on 12 threads. Now the first rows are timed, and
  heavy work goes to the pool: ×5.3–6.4 (100 × 30 µs), ×1.9–2.8 (60 × 3 µs). A light query of that
  size pays 0.1–0.2 µs for the timing. `ChunkConfig::par_wake_ns_per_worker` (`APEX_PAR_WAKE_NS`;
  `0` turns the timing off) (`plans/active/CORE_AUDIT.md`, part 2, patch 1).

### Changed — `Added<T>` skips blocks of 256 rows with no new rows (2026-12-13)

- A column keeps a bound of added ticks for every 256 rows, beside the bound of changes; `Added<T>`
  reads only the blocks something was added to: one new entity among 100k is found in 0.8 µs instead
  of 24.5 (×30). A write pays nothing; both arrays are brought up to date in one shared pass
  (`plans/active/CORE_AUDIT.md`, part 2, patch 2).

### Changed — despawning an entity without relations takes a direct road (2026-12-13)

- An entity that no relation touches, and whose components nobody listens to for removal, is removed
  without the cascade; a column without a destructor closes the hole with a plain copy. despawn
  ×1.58–1.66 (in order, scattered, with `String`); entities with relations take the old cascade
  (`plans/active/CORE_AUDIT.md`, part 2, patch 4).

### Changed — moving an entity between archetypes in one merge pass (2026-12-13)

- Inserting or removing a component matches the columns of the two archetypes in one pass over the
  sorted lists, and copies small components without calling `memcpy`: ×1.05 on entities of one
  component, ×1.18 on wide ones (`plans/active/CORE_AUDIT.md`, part 2 of the outside proposals,
  patch 3).

### Changed — `par_for_each` cuts rows into shrinking chunks (guided self-scheduling) (2026-12-13)

- On three threads and more, the leaves of `par_for_each` are chunks of `remaining / threads`,
  shrinking towards the end, which the threads take from a shared counter; on one or two threads,
  the old halving. The idle time the probe found goes away: `heavy_compute` on 12 threads ×1.37
  (efficiency 0.62 → 0.90), skewed archetypes ×1.04–1.12, a heavy tail of rows ×1.5–2.7, light work
  no slower (`plans/active/CORE_AUDIT.md`, step 6; the stand `par_leaves_ab`).
- `APEX_PAR_LEAVES=split` brings back the old cutting (the control for an A/B).

### Added — a probe of idle time in parallel work, `APEX_IDLE_PROBE=1` (2026-12-13)

- `apex_core::idle_probe`: the executor's stages and `par_for_each` record the intervals of their
  tasks; a region folds into an efficiency and a tail of idle threads (`take_idle_samples`, a summary
  in the log every ~2 s). Switched off, it costs one flag read per region. The stand `sched_idle`.
- Measured (`plans/active/CORE_AUDIT.md`): ordering a stage's tasks (LPT) is rejected, as there is
  nothing to win; ~15 % idle time exists in `par_for_each`, from the grain of its chunks.

### Changed — `propagate_transforms` walks the `ChildOf` hierarchy as flat arrays (2026-12-13)

The fourth step of the outside performance proposals (`plans/active/CORE_AUDIT.md`).

- While the hierarchy does not change, it is kept as "parent before child" arrays, and a frame
  recomputes transforms in one linear pass (only the subtrees of changed nodes; large work runs in
  parallel by subtree). Stands: a rig of ~280k nodes with 1000 moving bones ×2.6, a forest with 10 %
  moving ×1.9, chains with moving roots ×1.5, a crowd with a hierarchy ×1.2. The result is bit for
  bit the old one.
- The arrays are rebuilt after a few frames without hierarchy edits; a hierarchy edited all the time
  stays on the old road with no extra cost. `APEX_PROP_FLAT=0` turns the flat road off.

### Changed — `Changed<T>` skips blocks of 256 rows where nothing changed (2026-12-13)

The third step of the outside performance proposals (`plans/active/CORE_AUDIT.md`).

- A column keeps a bound of ticks for every 256 rows; `for_each`/`par_for_each` with `Changed<T>`, and
  the scanner of `propagate_transforms`, read only the blocks where something changed. The stand
  `changed_blocks_ab` (100,000 entities): 0.1 % changed ×2.7, clustered changes ×20, `propagate` with
  0.1 % moving ×2.2, a write without changes ×1.6.
- The price on writes: a `for_each_mut` that wrote only the first rows −10 %; `get_mut` +1 ns; a
  parallel write of all rows −6…14 %; `propagate` with 100 % moving −3 %.
- Fixed a data race: a leaf of a parallel `for_each_mut` folded the aggregate of ticks over the whole
  column while neighbouring leaves wrote it.

### Fixed — a change of a descendant under a node without `LocalTransform` is no longer lost (2026-12-13)

If an ancestor and a descendant changed in the same frame, with a node without `LocalTransform`
between them, `propagate_transforms` did not recompute the descendant's `GlobalTransform`: it counted
as covered by the ancestor's cascade, and the cascade stops at a node without a transform. Now such a
descendant is recomputed from the stored world matrix of its parent, as if the ancestor had not
changed in this frame. The cascade still does not pass through a node without a transform.

### Changed — a spawn writes a component by the size of its type, a column without drop glue walks no rows, a `Commands` batch has no intermediate vector (2026-12-13)

The first step of the outside performance proposals (`plans/active/CORE_AUDIT.md`, "Unplanned work
2026-12-13").

- A typed component write copies `size_of::<T>()` (known at compile time) instead of the column's
  runtime size; the same for required components (`#[require]`).
- **`ComponentInfo::needs_drop`**, a new public field (`std::mem::needs_drop::<T>()`): the column of
  a type without drop glue does not call an empty destructor on every row when it is destroyed.
  **⚠ A `ComponentInfo { .. }` literal outside the core** must now give the field; for an unknown type
  the safe value is `true`.
- The batched `apply` of spawn commands of one type moves the bundle from the arena straight into the
  columns; a panic in the middle of a batch drops each bundle not yet taken exactly once, as before.
- The stand `spawn_drop_ab` (alternating A/B): `Commands::spawn` + `apply` ×1.29, destroying the world
  ×1.38, `simple_insert` ×1.14; `despawn` and types with drop glue unchanged.

### Added — binary saves: a third payload format, MessagePack with field names (2026-11-12, ADR-025)

A consumer's question (null-ark) after ADR-024: how big a job is a "self-describing binary format"?
Measured on its save: a name table in the header gives nothing on disk (compression removes the
repeats itself), and ready-made MessagePack with field names gives what a save needs.

- **`apex_core::named`**: MessagePack, a struct written as a map of field names (`rmp-serde` 1.x). A
  new type reads an old payload when a field was added (`#[serde(default)]`), removed or reordered,
  or an enum variant was added or reordered. `skip_serializing_if`, `flatten` and untagged enums
  work; `inf` and `NaN` are numbers as they are. One road: `named::to_vec`, `named::from_slice`
  (bytes left over after the value are an error). The bytes are pinned by a test.
- **`Payloads::Named`**: all payloads of a snapshot in this format; with `WorldSnapshot::to_binary`
  it is **the binary save format**. `DataFormat::Named`, `ComponentSnapshot::new_named`.
- A plain registration gives a type all three pairs of fns: `PayloadKind { Text, Binary, Named }`,
  `make_serde_fns_named`, `SERDE_FORMAT_MSGPACK`.
- **⚠ `ComponentInfo::serde_as(bool)` → `serde_as(PayloadKind)`**; `serde_alt` is now an array of two
  pairs; `ResourceSerdeFns::other` → `others` (all of it the API of ADR-024, a day old). The new
  variant `DataFormat::Named` breaks a `match` on `DataFormat` without a default arm.
- Containers: the binary one has a third format tag (last, so earlier documents read as before), the
  text one `msgpack_components` / `msgpack_resources`. The format version did not change: a document
  without such payloads is the same byte for byte.
- The stand `serialization_load`, 20,000 entities, a whole save (snapshot and write / read and
  restore): text 7.8 MB, 46.9 / 61.1 ms; with names 2.7 MB, 16.6 / 25.1 ms; `postcard` 1.7 MB,
  11.8 / 21.3 ms. The stand's earlier rows did not change.
- A new dependency: `rmp-serde` 1.3.

### Changed — the write chooses the payload format; canonical snapshots; a non-finite number is a write error (2026-11-12, ADR-024)

A field report from a game project (null-ark, a world save): three places where the game worked
around the core with code of its own.

- **The write chooses the payload format, not the registration.** A plain registration
  (`register_component_serde`, `register_component_serde_json`, the same for resources) gives a type
  both pairs of fns. `WorldSerializer::snapshot_opts` with
  `SnapshotOptions { payloads: Payloads::Text | Binary, .. }` writes all payloads in the named format;
  `restore` reads a payload with the fns of its format. **⚠ `restore` no longer rejects a payload of
  the "wrong" format** for a type with a plain registration. A type with context-dependent fns exists
  in one format: in another it is not written (`SerializationError::PayloadFormat`) and not read (the
  old error). `Payloads::Binary` is `postcard` without field names: a format for a snapshot within one
  run, not for a save file.
- **Canonical snapshots:** `SnapshotOptions { canonical: Some(&key), .. }`: equal worlds give equal
  bytes, whatever their history. Entities are in the order of the consumer's key, numbered 0, 1, 2…;
  `Entity` references in components with `MapEntities` and the ends of relations use these numbers;
  components are by type name, relations by kind name and target; the tick is 0. A key shared by two
  entities is `CanonicalKeyTwice`; a reference to an entity outside the snapshot is
  `CanonicalOutsideRef`.
- **⚠ A non-finite number (`inf`, `-inf`, `NaN`) in a JSON payload is a write error.** `serde_json`
  used to write `null`: the document was written and did not open. The new module `apex_core::text`
  is the one road of text writes (`to_vec`), as `apex_core::binary` is for binary. A field where such
  a value is legitimate gets `#[serde(with = "apex_core::text::non_finite")]`: `"Infinity"`,
  `"-Infinity"`, `"NaN"` in text, the number itself in the binary form. A consumer with JSON fns of
  its own (`register_component_serde_with`) should write through `apex_core::text::to_vec`.
- **⚠ A resource whose payload does not read is a `restore` error** (`DeserializeFailed`, naming the
  type), as for a component. It used to be a line in the log, and the world loaded with the
  resource's old value. A resource of an unregistered type is still skipped with a warning.
- **New API:** `apex_core::text`, `ComponentInfo::{serde_alt, serde_as}`, `ResourceSerdeFns::other`,
  `ResourceCodec`, `World::snapshot_resources_serde_as`,
  `apex_serialization::{Payloads, SnapshotOptions}`, `WorldSerializer::snapshot_opts`. The fields
  `serde_alt` and `other` break whoever builds a `ComponentInfo` or `ResourceSerdeFns` as a literal.

### Fixed — the events of an exclusive system reach the next stage (2026-10-25, ADR-023)

- **Events from `seq(..)` and `system!` with `world: &mut World` never became readable.** A stage's
  flush swapped the buffers only of the declared `writes_event`, and an exclusive system declares
  nothing. Found when integrating the core into a game project (Voxelia). Now a stage with an
  exclusive system flushes every event queue after it runs: the contract "events of stage N are
  visible in stage N+1" holds for it too.

### Fixed — the order of stages orders systems (2026-10-16, ADR-021)

- **A false `CircularDependency` between stages.** Two systems reading and writing across each other
  in stages that the order ranks (`configure_stages`, or the different priorities of the built-in
  stages) compiled into a cycle, though the executor does not overlap stages. Found when integrating
  the core into a game project. Now there are no conflict edges, no explicit edges and no shared
  barrier of exclusive systems between ranked stages: the graph is built per stage.
- **An explicit order against the order of stages was silently not kept.** It is now
  `SchedulerError::OrderingAgainstStages`, with the names of the systems and stages (a new error
  variant).
- **A stage is no longer split** by a conflict or an order with a system of an earlier stage: its
  systems that shared no data used to run in sequential sub-stages.
- `configure_stages` with a new order rebuilds the graph. `Custom` stages without `configure_stages`
  are still ordered by the graph, with the old strictness.

### Changed — `system!`: visibility, attributes, and the stateless form is a function (2026-10-16, ADR-022)

- **Visibility and attributes in every form:** `system! { /// doc  pub fn name(…) { … } }`,
  `pub struct …`, `#[cfg]`. Systems can be declared in one module and registered in another.
- **⚠ The stateless form declares `fn name() -> impl AutoSystem`** (an exclusive one
  `impl ExclusiveSystem`) instead of a unit struct `name`. The system's name no longer captures the
  bindings `|_, (name,)|` and `let name` in the module. Registration, `sys(…)`, `.before/.after` and
  string names do not change. Code that used the system as a value (`name.run(ctx)`) calls the
  function: `name()`.
- **New API:** `apex_core::{IntoAutoSystem, IntoExclusiveSystem}` (they take a system or its
  function); an exclusive system can be a typed target of `.before`/`.after`.
- The `cmd: Cmd` arm writes `$crate::Commands` instead of `apex_core::Commands`.

### Fixed — the scheduler crashed in the browser on its first `run` (2026-10-12, ADR-020)

- **`std::time::Instant::now()` panics on `wasm32-unknown-unknown`**, and the scheduler called it in
  every stage (the cost model's timing, ADR-003), so the first `Scheduler::run` in a browser died in
  `unreachable`. CI checked the wasm slice with `cargo check` only, and that check was green.
- **`apex_core::clock::Instant`**, the core's clock: `std::time::Instant` on every platform, and on
  `wasm32-unknown-unknown` a clock that always reads zero. The scheduler (the cost model and
  `APEX_MAIN_PROF`) and `propagate_transforms` (`APEX_PROP_TRACE`, `APEX_PROP_LADDER`) read time
  through it. Without a clock the cost model does not warm up, and a heuristic by entity count picks
  the stage's road.
- **A new crate `apex-wasm-smoke` and a CI step:** the wasm build runs under Node, and its state hash
  must equal the native one (`24eae632e87c2995`): 4000 entities, reused ids, a transform hierarchy.

### Changed — a required component comes with the spawn and the insert (2026-10-07, ADR-019)

- **Requirements fold into the spawn's archetype:** a bundle without the required `R` goes straight
  into the archetype with `R`, and the default value is written into the same row (`spawn`,
  `spawn_reserved`, `spawn_many`, the batched spawn of commands). `R` used to be inserted after the
  spawn by a separate archetype move: one requirement doubled the spawn (the engine's probe: 100,000
  entities, 10.3 → 20.9 ms).
- **An insert** (`insert`, the batched insert of commands) moves the row straight into the archetype
  with the component and its missing requirements, in one move; the requirements' `on_add` runs.
- **`require_component` is idempotent** in fact (a repeat added a second closure that ran on every
  appearance).

### Changed — a scene can be read; the binary format is postcard (2026-09-17, ADR-018)

- **Wire version 4.** The text document (`to_json`) holds a component or resource as a VALUE under its
  full type name (`"game::Health": {"hp":50.0}`), byte for byte as serde wrote it; before v4 the
  payload was an array of byte values (the engine's scene: 640 KB of nothing a person could read). An
  unknown field and a type named twice are errors.
- **`bincode` → `postcard`** (RUSTSEC-2025-0141: `bincode` is unmaintained, the whole line): the
  binary snapshot and diff (magic `APXW`/`APXD`, the version as the first field),
  `register_component_serde`, `register_resource_serde`, the events of
  `WorldBridge`/`CloneableBridge`.
- **API:** `to_bincode`/`from_bincode` → `to_binary`/`from_binary`; `SaveFormat::Bincode` →
  `Binary`; the format methods return `SerializationError`; new `register_resource_serde_json`,
  `ResourceSnapshot { format }` and `ResourceSnapshot::decode::<R>()`, `SERDE_FORMAT_JSON` /
  `SERDE_FORMAT_POSTCARD`; `snapshot_resources_serde` → `Result<Vec<SerializedResource>, String>`
  (sorted by name), `restore_resource_serde(name, format, bytes)`. The in-memory snapshot types are
  no longer `Serialize`/`Deserialize`: the byte forms live only in `wire`/`legacy`.
- **A diff carries resources** (`changed_resources`, `removed_resources`): an incremental save used
  to keep the old value of a changed resource without a word.
- **Old documents (v0–v3) are read** until 2026-12-17: the `bincode` bytes of resources and binary
  components are tagged `DataFormat::LegacyBincode` and decoded by the type's reader on restore.
  (Removed 2026-12-14, LEGACY-BINCODE.)
- **`apex_core::binary::to_vec`** is the only road of binary writes (the size is known beforehand;
  `to_allocvec` was twice as slow on small values).
- **Fixed — a float from a text document reads back to the last bit:** `serde_json` with
  `float_roundtrip`. Without it a load and save moved an f64 by an ulp (gate
  `a_float_survives_the_text_document_to_the_last_bit`).

### Fixed — a write right after a direct transform pass was lost forever (2026-09-14, ADR-016)

- **`World::increment_change_tick() -> Tick`** (as in Bevy): the current tick, with the window behind
  it closed. A reader that marks its `last_run` base takes it with this call, and every write after
  the mark is strictly newer. `propagate_transforms` marked its base with `current_tick()` and did not
  move the clock: an entity spawned or moved on the same tick after a direct call (the editor's
  maintenance pass, an edit between frames) never got a `GlobalTransform`, on the next pass or any
  other (apex-engine TD-565: three frames without a world transform, and picking cast its ray from
  the origin). Inside a schedule there was no hole: the stage windows move the clock between systems.
  Gate `a_transform_written_right_after_a_pass_is_propagated_by_the_next`; injecting a return of
  `current_tick()` gives `None` instead of `(0, 2, 0)`.

### Added — `apex-test-dir`: a test's directory is removed with its value (2026-09-14, ADR-017)

- **`TestDir::new(label)`**: a fresh directory under `<temp>/apex_test_dirs/`, removed on `Drop`, also
  on a panic; a failed removal fails the test with the path (the reference, `tempfile`, says
  nothing). `APEX_KEEP_TEST_DIRS=1` keeps the directories. **`audit::offenders`**: a source rule for
  both repositories: a bare `std::env::temp_dir()` outside the allow list, and a `TestDir` that dies in
  its own statement, are rejected (the core's gate `workspace_hygiene`, the engine's
  `source_hygiene`). The tests of `apex-hot-reload` and `apex-serialization` are moved to it;
  `watch_fs` piled up directories named by pid (apex-engine TD-564 found 25.5 GB of them in the
  engine's `%TEMP%`).

### Added — a LOAN of a resource no longer reads as a change of it (2026-09-11)

- **`World::insert_resource_with_tick(value, tick)`**: puts a resource back into the world with THE
  tick it was taken with, instead of the current one. A plain `insert_resource` means "a value
  arrived": a new value is a change, and every reader gated on the tick must read again. A LOAN had no
  such meaning at all. A bracket that takes a resource out of the world for the length of a call (so
  that a `&mut World` inside does not alias it) and puts THE SAME value back changed nothing, but the
  insert said it had, and a reader whose whole job is to skip frames while the value stands rebuilt
  itself because someone LOOKED at the world. The engine measured the cost: the editor's asset
  bracket is on the road of every inspect, and dragging a gizmo dropped the viewport frame from 9.5 to
  30 ms (apex-engine TD-530). Whether the loan was a write stays the caller's call: if it wrote, put
  it back with a plain insert. The gate `a_resource_put_back_as_a_loan_does_not_look_changed` holds
  both halves (a loan does not move the tick, a write does); the injection "a loan stamps the current
  tick" gives Tick(3) against Tick(1).

### Fixed — the application grew SLOWER after a mass removal (2026-08-06)

- **`EntityAllocator::flush` rebuilt the lease on every idle call.** The fast path checked
  `free_list.is_empty() && lease.free.is_empty()`, and stopped firing forever as soon as a single
  entity was removed: from then on the freed indices live in the lease, so every flush walked the
  whole pool and allocated a new `Vec` + `Arc`. `Commands::apply` calls `World::flush_reserved` for
  EVERY command buffer of EVERY stage of EVERY frame, so the steady per-frame cost grew with the
  number of REMOVED entities: the more objects were deleted, the slower the application (found by the
  user in the editor after deleting a few hundred models). The condition gained "the lease is
  untouched" (`unconsumed == lease.free.len()`): then a return and reissue would give a byte-identical
  lease, and both can be skipped. **20k freed: 87.4 µs → 0.026 µs per idle flush (×3400).** Regression
  test `idle_flush_does_not_rebuild_the_lease` (structural: `Arc::ptr_eq`, an idle flush does not
  reissue the lease).
- **The scheduler applied command slots beyond the current stage** (a consequence of the PE-C4 pool):
  the pool keeps the slots of the widest stage, and the apply loop walked the whole vector, with extra
  `flush_reserved` calls for buffers no system could write to. Now strictly the live prefix
  `[..stage_ids.len()]`.

### Changed — CORE_ECONOMY: the per-frame cost follows what changed (2026-08-06, ADR-011/012)

- **Per-column tick aggregates (PE-C2, ADR-011):** `Column::max_change_tick`/`max_added_tick` (an
  upper bound of the per-row ticks, only ever raised) + `WorldQuery::skip_archetype`:
  `Changed<T>`/`Added<T>` skip untouched archetypes in O(1) in every iteration loop and in dynamic
  queries. The static case: 2.84 µs → 15.6 ns (×182) on 10k rows. The skip is semantically
  transparent; an archetype move raises the receiver's aggregate (regression test).
- **`propagate_transforms` (PE-C1):** the changed phase skips archetypes by the aggregate: a static
  hierarchy of 10k nodes 2.96 µs → 112.5 ns (×26).
- **BREAKING: `World::resource_mut`/`try_resource_mut` → a lazy `ResMut<T>` (PE-C6, ADR-012, as in
  Bevy):** taking is not changing; the stamp is on `deref_mut`. New `ResMut::set_if_neq` (an equal
  value is quiet) and `ResMut::into_inner` (a deliberate exit to `&mut T`, which stamps). Migrating
  calls: `let mut` on the binding; sites that hand `&mut T` out use `.into_inner()`.
  `FixedTime`/`NextState`/`StateTransitions` are no longer "changed" on every idle frame.
- **Small things:** `any_with_component` exits early (`is_empty`, not `count`); the scheduler's command
  slots reuse their arenas (`Commands::reset_for_reuse`); the identity vectors of archetypes are
  replaced by a cache; the rustdoc of the tick clamp interval is rewritten as a formula (the tick moves
  per stage: ~39 h at 60 FPS with 7 stages; the wrap horizon is about 52 days).

### Added — reactive plumbing for dynamic consumers (2026-07-14, ADR-009)

- **Change ticks on resources (RT-1):** a resource slot carries a tick, stamped by `insert_resource`,
  by a `&mut` acquisition through the exclusive world, and by restore; `ResMut<T>` stamps LAZILY on
  `deref_mut` (like `Mut<T>`): a system that did not write in a frame makes no change. Reading:
  `World::resource_changed_tick::<T>()`; the wrap clamp is in the shared `check_change_ticks`. The
  internal signatures `Resources::insert/get_mut/try_get_mut` and `ResourceSerdeFns::deserialize` take
  a `Tick` (the outer `World` API did not change).
- **A component's tick by hand:** `World::component_tick(entity, id)` /
  `component_tick_of::<T>(entity)`, for consumers outside queries (bindings, tooling); inside systems
  the canon is still `Changed<T>`.
- **JSON reflection of resources (RT-2, read-only):** `World::register_resource_reflect::<R>()`,
  `resource_json_by_name`, `resource_changed_tick_by_name` (a full name or an unambiguous last
  segment; an ambiguous one is refused).
- **Lua: a serde road to components:** the globals `get_component`/`set_component` (a partial deep
  merge, the semantics of the editor's `edit_setComponent`) through `ComponentSerdeFns` + `insert_dyn`:
  `register_component_serde_json` is enough, without a per-type `Scriptable`; a read is immediate, a
  write is deferred through `Commands`; the declared access of phase B is respected. The canonical
  `apex_core::json_merge` is one deep merge for the editor, scripts and the engine. The sandbox gains
  `assert`/`error`/`pcall`. The pioneering consumer is the engine's reflective `UiBind` (UI.5).

### Fixed — scheduler: a false CircularDependency on the chain "exclusive before params" (2026-07-13)

- **The first `compile()` ignored the user's explicit edges when it built the sequential barrier.**
  `has_existing_edges` was taken BEFORE the `.before/.after/.chain` edges were added, so the barrier
  edges `par → barrier → seq` were added blindly (without the `has_path` guards), and a chain that
  legally put an exclusive system BEFORE a params system (`seq → par → seq`) failed with a fabricated
  `CircularDependency` at application start. The snapshot moved AFTER the explicit dependencies: the
  guards see the user's order and skip barrier edges that contradict it. Schedules that compiled
  before get the same graph (the skip fires only where there used to be a cycle). Found by the
  engine's UI chain (`ui_sync_viewport(seq) → ui_watch_*(par) → ui_layout/stack(seq)`); regression
  test `chained_sequential_before_parallel_compiles_on_first_compile`.

### Added — ordered relations: sibling order is a public guarantee (2026-07-13, ADR-008)

- **The order of the subjects of each `(kind, target)` pair is a guarantee for EVERY relation kind:**
  `add_relation` appends, a removal keeps the order of the rest (it was a `swap_remove`: the last child
  teleported into the hole), `targets_of` yields the children in exactly this order, and an exclusive
  re-parent appends to the new parent's list.
- **New API:** `World::insert_relation_at` (ensure at a position), `World::set_relation_index` (a pure
  reorder, no hooks), `World::relation_index` (the position).
- **Snapshots emit relations target-major, deterministically** (kinds ascending, targets ascending,
  subjects in sibling order; `World::iter_relations_target_major`): a restore reproduces the order of
  children exactly. The wire format did not change; the byte order of the relations section changes
  when a document is saved again. A snapshot diff was blind to a pure reorder (it compared edge sets):
  fixed 2026-12-14 (DIFF-REORDER).
- A deliberate exception: `query_relation`/`query_wildcard` do NOT keep the order (they regroup by
  archetype for speed); documented.
- **Relation hooks: fan-out and a reorder event** (the consumer is the engine's retained UI):
  `on_relation_add/remove` accept SEVERAL hooks per kind (in registration order; a second one used to
  panic); the new `World::on_relation_reorder` runs on a pure reorder (`set_relation_index`, or
  `insert_relation_at` of an existing pair); the add/remove hooks are still NOT called on a reorder
  (the set of edges does not change). Component hooks (`on_add::<T>`) stay one per type (fan-out
  there goes through events): a deliberate asymmetry, since relation hooks have several independent
  subscribers (UI and the editor), a proven case.

### Changed — wave P of ADR-004: `Read<T>`/`Write<T>` REMOVED (2026-07-10, before release, without deprecation)

- **The only query vocabulary is the canon of ADR-004: `&T` / `&mut T`.** The marker types
  `query::Read<T>`/`query::Write<T>` are removed entirely (the root and prelude exports are gone);
  their `WorldQuery` implementations moved to `&'a T`/`&'a mut T` (the delegation is inverted, the
  semantics bit for bit the same: `&mut T` gives `Mut<T>` with a change-tick stamp on `DerefMut`, and
  there is no "untracked" mutable specifier).
- **Associated types and `QueryState` positions** are written with `'static`: `&'static T` is the
  canonical spelling, and the borrow is rebound to the world's lifetime in `WorldQuery::Item<'_>`.
- **`system!`: a single query is ALWAYS a 1-tuple** `q: (&mut T,)`; tuples of queries accept
  `&T`/`&mut T` (the macro adds `'static` through `__q_static!`). A bare `q: &T`/`q: &mut T` stays a
  loud compile error (the "resource" trap): otherwise a resource intent would silently become an
  empty query.
- **Typed system ordering:** `.before(target)`/`.after(target)` on a config accept THE SYSTEM itself (a
  fn item or an `AutoSystem` value) through the new trait `OrderTarget<Marker>`: the edge's name is
  derived from the type and cannot drift from the registered one. String targets are accepted by the
  same method; the dynamic string API `Scheduler::before/after/chain` is untouched.
- `Ref<T>` is NOT introduced: the name stays reserved for a future read change-detection type; adding
  it is additive and will need no rework.

### Changed — a revision of the public API (2026-06-12, the engine was not published, so without deprecation)

- **`Scheduler::add_systems(label, …)` is the only entry for registering systems.** A public zoo of 15
  methods is removed (`add_auto_system[_to_stage]`, `add_system[_to_stage]`, `add_par[_to_stage]`,
  `add_par_access[_to_stage]`, `add_startup_*`, `add_exclusive_system[_to_stage|_startup]`,
  `set_default_stage`, `par_for_each_used(id)`, `add_dependency(id,id)`, `system_access(id)`,
  `set_run_if[_cond]`): all of it is `add_systems` with the constructors
  `sys`/`seq`/`par`/`par_access`/`SystemConfig::exclusive` and bare identifiers; order is
  `.chain()`/`.before()`/`.after()` on the configs (by name for the dynamic case); `par_for_each` is
  declared through `SystemConfig::par_for_each_used()`.
- **`staged(label, f)` → `scoped(f)`**: scope conditions are separated from stages (a stage is now
  always explicit in `add_systems`). Two latent bugs closed on the way: (1) the `add_systems` road
  silently lost scope conditions (the documented pattern did not work); (2) a scope condition was
  never reset and "stuck" to every later registration. Regression test
  `scoped_condition_applies_to_add_systems_and_does_not_leak`.
- **`App` (apex-app)**: removed `add_system`/`add_system_with`/`AppSystemBuilder`/
  `add_startup_system`/`add_sequential_system`/`add_exclusive_system`; the single `add_systems`
  remains (the same forms as the Scheduler's).
- **`World::query_typed::<Q>()` → `World::query::<Q>()`** (as in Bevy); the dynamic builder
  `World::query()` → `World::query_builder()`.
- **Removed `World::try_send_event`**, a duplicate of `send_event` (it always returned true).
- `add_systems(Startup, …)` after the Startup stage has finished now warns in the log (only the
  removed `add_startup_*` used to warn).

### Changed — the API golden path (2026-07-05, the core was not published, so without a deprecation cycle)

- **Renames to the naming canon** (`docs/CONVENTIONS.md`): `World::insert_raw_pub` → `insert_dyn`;
  `children_of` → `targets_of`, `get_relation_target` → `target_of` (World, SystemContext,
  RelationRegistry); `World/Commands::spawn_from_template` → `spawn_template_with` (the pair of
  `spawn_template`); the imperative `Scheduler::par_for_each_used_by_name` → the declarative
  `SystemConfig::par_for_each_used()`. The `Ref<T>` alias is removed (it was a semantic-trap synonym of
  `Read<T>`; the name is reserved for a future change-detection type). The transitional
  `#[deprecated]` aliases are removed before release (every internal call was migrated; the core was
  not published, so no major bump).
- **The `Query` zoo collapsed into one `Query<'w, 's, D, F>`** (`CachedQuery` and the view part of
  `QueryState` are gone); read and write are split by type (a `&self` read requires
  `ReadOnlyWorldQuery`, the `*_mut` writes are exclusive).
- **The event surface is narrowed:** `EventRegistry` → `pub(crate)`;
  `Events::{send_sync,send_batch_sync,flush_sync}` → `#[doc(hidden)]` (the golden path is the
  `EventWriter<T>` parameter).
- **`ErrorHandler`:** a per-World policy for deliberate drops (`Warn`/`Panic`/`Silent`/`Custom`, with
  anomaly counters), `world.set_error_mode(..)`, `APEX_ERROR_MODE`.

### Added

- **Self-contained hierarchical prefabs (2026-06-22).** `PrefabChild` became
  `#[serde(untagged)] enum { Ref { prefab, overrides } | Inline(PrefabManifest) }`: a child is either a
  reference to a named sub-prefab (as before) or an **inline** subtree.
  `WorldSerializer::hierarchy_to_prefab[_with]` now writes the children inline (only the child's NAME
  used to be written, and the sub-manifest was lost, so `instantiate` failed with
  `SubPrefabNotFound`). A hierarchical prefab is now one self-contained file, instantiated through
  `PrefabLoader` without loading sub-prefabs first. The format is backward compatible with old files
  of references. Test `hierarchy_to_prefab_is_self_contained`.
- **`for e in reader.read()`: direct iteration over events (as in Bevy, engine TD-24, 2026-06-12).**
  `EventReadGuard` got `IntoIterator` (an owning `EventIterator<'q, T>` that yields `&T` and advances
  the cursor to the end of the buffer on drop: the guard's semantics are kept, and a `break` skips the
  rest) and `IntoIterator` by reference (`for e in &guard` without consuming it). `len()`/`is_empty()`
  are on the guard through `Deref<[T]>`. `EventIterator`/`EventReadGuard` are exported from the root
  and the prelude.

## [0.1.0] — 2026-05-18

### Core Stabilization — Phase 0

Release v0.1 freezes the public API of apex-core. Breaking changes after this release come only with
a major version.

### Added

- **`ComponentMask` grows to 512 bits (8 × u64).** `access.rs`: a ceiling of 256 components was a
  realistic limit for a full game engine. A 64-byte mask is one cache line, zero cost.
- **`FixedUpdate` added to `StageLabel`.** `stage.rs`: for physics and deterministic systems with a
  fixed step. The standard order: `Startup → First → PreUpdate → FixedUpdate → Update → PostUpdate →
  Last`.
- **`PrefabManifest::spawn` with `TemplateParams` turns them into overrides.** `template.rs` +
  `prefab.rs`: a `TemplateParam` may now declare `component_type_name()`, and its parameters are
  serialized to JSON automatically to override components in prefabs.
- **Tests for `archetype.rs`**: 17 tests of columns, archetypes and chunks.
- **Tests for `commands.rs`**: 14 tests of commands, the arena and edge cases.
- **`TemplateParams::json_overrides_iter()`**: an iterator over the pre-serialized JSON overrides.

### Changed

- `TemplateParam::Value` now requires `Serialize`.
- `TemplateParam` gains the method `component_type_name()`, with the default `""`.
- `TemplateParams` also stores `type_names` and `json_overrides`.
- `ComponentMask::set/get/word_idx/bit_idx` take `u16` instead of `u8`.
- `AccessDescriptor::assign_masks` takes a `HashMap<TypeId, u16>`.
- The priorities of `StageLabel` moved: `Update=4`, `PostUpdate=5`, `Last=6`, `Custom=7`.

### Fixed

- `PrefabManifest::spawn` now uses `TemplateParams` to make component overrides instead of ignoring
  the parameters.

### API Stability

- `apex-core` v0.1: the public API is frozen.
- `apex-scheduler` v0.1: `StageLabel` grew without removing variants.
- Semver: breaking changes only with major ≥ 1.0.
