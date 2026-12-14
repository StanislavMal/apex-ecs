# Scripting with Lua

`apex-scripting` runs Lua 5.4 (through `mlua`) against the world: gameplay logic, triggers, quests,
tuning - code that changes often and gains from reloading without a rebuild. A Lua script declares
systems, and the scheduler runs them next to the Rust ones.

A Lua VM runs on one thread, and calls into it cost more than Rust code does. Keep the work over
thousands of entities in Rust systems, and give Lua the logic that changes.

```rust
{{#include ../code/tests/scripting.rs:imports}}
```

## Types for Lua {#types-for-lua}

A type that Lua reads or writes derives `Scriptable`, and is registered with the world and the
engine together:

```rust
{{#include ../code/tests/scripting.rs:types}}
```

```rust
{{#include ../code/tests/scripting.rs:register}}
```

In Lua a component is a table under the type's name in lowercase - `e.position.x` - and every
registered type has a constructor: `Position.new(x, y)`.

## Lua systems {#lua-systems}

A script declares its systems with `system{}`: a name, the query that declares what the system
touches, and the function to run.

```rust
{{#include ../code/tests/scripting.rs:script}}
```

`register_systems` turns each declaration of the active script into a system of the scheduler, in
`Update`:

```rust
{{#include ../code/tests/scripting.rs:run}}
```

`query` takes strings of the form `"Mode:Type"`:

- `Read` and `Write` give the component's value; a written value goes back to the world with
  `commit(e)`.
- `With` and `Without` filter by a component without giving its value.
- `Changed` and `Added` filter by what changed since the system's last run; add `Read` of the same
  type for its value.

`e.entity` names the entity, for `despawn(e.entity)`. `delta_time()` returns what `set_delta_time`
set for the frame. `print(...)` and `log(...)` write to the `log` crate at the info level, formatted
as Lua's own `print` does - any number of values of any type, each through `tostring`, separated by
tabs; `log_debug`, `log_warn` and `log_error` do the same at their levels.

```rust
{{#include ../code/tests/scripting.rs:changed}}
```

## Auto-commit {#auto-commit}

`set_auto_commit(true)` makes every loop over `query` commit its rows without `commit(e)`. Each row is
committed once: when the loop moves on to the next row, or when the loop ends - after its last row,
by `break`, by `return`. A row whose loop body raised an error did not finish, and is not committed;
a warning names it:

```rust
{{#include ../code/tests/scripting.rs:auto_commit}}
```

An iterator called by hand, outside a `for` loop, commits its last row at the end of the run - unless
the run ended by an error.

## Next to Rust systems {#next-to-rust-systems}

A Lua system is a system like any other: the scheduler orders it by what its `query` declares, and
change detection sees its writes:

```rust
{{#include ../code/tests/scripting.rs:after_lua}}
```

```rust
{{#include ../code/tests/scripting.rs:with_rust}}
```

All Lua systems share one VM on the main thread, so no two of them run at once. A Lua system does
run beside Rust systems that touch other data:

```rust
{{#include ../code/tests/scripting.rs:census}}
```

```rust
{{#include ../code/tests/scripting.rs:plan}}
```

## Declared access {#declared-access}

What a system's `query` declares is what the scheduler trusts, so the declaration is enforced. A
system that names a component nobody registered for scripting is refused: it is not added at all,
and the refusal is logged. Inside the function, `query` and `commit` reach only the declared
components; asking for more gives nothing:

```rust
{{#include ../code/tests/scripting.rs:declared}}
```

## Effects {#effects}

Besides `commit`, a Lua system can spawn and despawn entities, write resources and send events. All
of them are deferred, like `Commands`, and applied after the stage:

```rust
{{#include ../code/tests/scripting.rs:effects}}
```

```rust
{{#include ../code/tests/scripting.rs:effects_run}}
```

`spawn_entity` does not return the new entity: it does not exist until the stage ends.

An event a Lua system sends becomes readable after its stage, like the commands: a Rust system of a
later stage reads it in the same frame:

```rust
{{#include ../code/tests/scripting.rs:count_hits}}
```

```rust
{{#include ../code/tests/scripting.rs:lua_events}}
```

## Shapes of data {#shapes-of-data}

A struct with one unnamed field is a table with a `_value` field. An enum without data is a set of
constants - `Stance.Running`:

```rust
{{#include ../code/tests/scripting.rs:shapes}}
```

```rust
{{#include ../code/tests/scripting.rs:shapes_run}}
```

A `Vec` is a Lua array, so its first element is `[1]`, and a `HashMap` with `String` keys is a table
keyed by name. Changes to either go back with `commit`, as any other field does:

```rust
{{#include ../code/tests/scripting.rs:collections}}
```

```rust
{{#include ../code/tests/scripting.rs:collections_run}}
```

## Looking around {#looking-around}

`entity_count()` is the number of entities in the world. `read_resource("Name")` returns a copy of
a resource as a table, or `nil` when there is none; change the copy and `write_resource` it back.
`inspect(value)` turns any Lua value into readable text, fields sorted by name - for a log line
while you work on a script:

```rust
{{#include ../code/tests/scripting.rs:looking_around}}
```

## Components without `Scriptable` {#components-without-scriptable}

A type that cannot derive `Scriptable` - one from another crate, say - can still be reached through
its serde form. `register_scriptable_json` registers it; a system declares it in its query like any
other component, `get_component(entity, "Name")` reads it as a table, and
`set_component(entity, "Name", fields)` changes only the fields it is given. The write is deferred,
as the other effects are. `query` does not give such a component - there is no Lua form of it to
iterate over - so iterate over something else and ask for it by entity:

```rust
{{#include ../code/tests/scripting.rs:json_type}}
```

```rust
{{#include ../code/tests/scripting.rs:json}}
```

## Errors {#errors}

A script that does not compile is refused when it is loaded. A Lua system that fails at run time
logs its error, and the frame goes on - the other systems run:

```rust
{{#include ../code/tests/scripting.rs:errors}}
```

## Hot reload {#hot-reload}

`ScriptEngine::with_dir` loads scripts from a directory and watches it:

```rust
{{#include ../code/tests/scripting.rs:hot_reload}}
```

When a file changes, `poll_hot_reload` recompiles it and says so, and `register_systems` replaces
the script's systems with the new ones. An editor often saves a file in several writes: a change
that comes within 50 ms of the script's reload waits, and the first call after those 50 ms reloads
the file as it is then - call `poll_hot_reload` on every frame, and the last write is the one loaded:

```rust
{{#include ../code/tests/scripting.rs:hot_reload_frame}}
```

The replacements are new systems, and a new system has no last run: on its first frame, `Changed`
and `Added` match every entity. Every other system, Rust or Lua, keeps its change detection.
`register_systems` does nothing while no script has changed since its last call, so calling it on
every frame is also fine:

```rust
{{#include ../code/tests/scripting.rs:register_every_frame}}
```

## What a script can reach {#what-a-script-can-reach}

A script runs in an environment of its own. It has Lua's `math`, `string` and `table`, the basic
functions (`pairs`, `ipairs`, `tostring`, `pcall` and the like) and the functions of this chapter -
nothing else. There is no `io`, `os`, `require`, `load` or `debug`, so a script cannot read files,
start programs or load code, and no `setmetatable`:

```rust
{{#include ../code/tests/scripting.rs:sandbox}}
```

## The functions at a glance {#the-functions-at-a-glance}

| Function | What it does |
|---|---|
| `system{ name, query, fn }` | Declares a system (see *Lua systems*) |
| `query(descriptors)` | Iterates over the entities that match, with the components asked for |
| `commit(e)` | Writes the changed components of `e` back |
| `spawn_entity(components)` | Spawns an entity after the stage |
| `despawn(entity)` | Despawns an entity after the stage |
| `read_resource(name)` | A copy of a resource, or `nil` |
| `write_resource(name, value)` | Replaces a resource after the stage |
| `emit_event(name, value)` | Sends an event, readable after the stage |
| `get_component(entity, name)` | A component through its serde form, or `nil` |
| `set_component(entity, name, fields)` | Changes the given fields of a component after the stage |
| `delta_time()` | The frame's delta time |
| `entity_count()` | The number of entities |
| `inspect(value)` | Any value as readable text |
| `print(...)`, `log(...)`, `log_debug`, `log_warn`, `log_error` | Write to the log |

## One function for the whole script {#one-function-for-the-whole-script}

A script can define a function `run` instead of systems. `engine.run` calls it once, outside the
scheduler, with the whole world to itself - simple, and nothing else runs beside it:

```rust
{{#include ../code/tests/scripting.rs:run_fn}}
```
