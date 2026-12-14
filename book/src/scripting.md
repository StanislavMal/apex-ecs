# Scripting with Lua

`apex-scripting` runs Lua 5.4 (through `mlua`) against the world: gameplay logic, triggers, quests,
tuning - code that changes often and gains from reloading without a rebuild. A Lua script declares
systems, and the scheduler runs them next to the Rust ones.

A Lua VM runs on one thread, and calls into it cost more than Rust code does. Keep the work over
thousands of entities in Rust systems, and give Lua the logic that changes.

```rust
{{#include ../code/tests/scripting.rs:imports}}
```

`#[derive(Scriptable)]` generates code that names `mlua`, so a crate that uses it depends on `mlua`
as well, with the same version and features as `apex-scripting`.

## Types for Lua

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

## Lua systems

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
set for the frame.

```rust
{{#include ../code/tests/scripting.rs:changed}}
```

## Next to Rust systems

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

## Declared access

What a system's `query` declares is what the scheduler trusts, so the declaration is enforced. A
system that names a component nobody registered for scripting is refused: it is not added at all,
and the refusal is logged. Inside the function, `query` and `commit` reach only the declared
components; asking for more gives nothing:

```rust
{{#include ../code/tests/scripting.rs:declared}}
```

## Effects

Besides `commit`, a Lua system can spawn and despawn entities, write resources and send events. All
of them are deferred, like `Commands`, and applied after the stage:

```rust
{{#include ../code/tests/scripting.rs:effects}}
```

```rust
{{#include ../code/tests/scripting.rs:effects_run}}
```

`spawn_entity` does not return the new entity: it does not exist until the stage ends.

An event a Lua system sends is sent from outside every Rust system, and in the current release the
scheduler does not make such an event readable by itself (chapter *Events*). Call
`flush_all_events` between frames; the Rust readers then see it on the next frame:

```rust
{{#include ../code/tests/scripting.rs:count_hits}}
```

```rust
{{#include ../code/tests/scripting.rs:lua_events}}
```

## Shapes of data

A struct with one unnamed field is a table with a `_value` field. An enum without data is a set of
constants - `Stance.Running`:

```rust
{{#include ../code/tests/scripting.rs:shapes}}
```

```rust
{{#include ../code/tests/scripting.rs:shapes_run}}
```

## Errors

A script that does not compile is refused when it is loaded. A Lua system that fails at run time
logs its error, and the frame goes on - the other systems run:

```rust
{{#include ../code/tests/scripting.rs:errors}}
```

## Hot reload

`ScriptEngine::with_dir` loads scripts from a directory and watches it:

```rust
{{#include ../code/tests/scripting.rs:hot_reload}}
```

When a file changes, `poll_hot_reload` recompiles it, and `register_systems` replaces the script's
systems with the new ones:

```rust
{{#include ../code/tests/scripting.rs:hot_reload_frame}}
```

The replacements are new systems, and a new system has no last run: on its first frame, `Changed`
and `Added` match every entity. In the current release `poll_hot_reload` does not say whether a
file changed, so the loop above registers the systems again on every frame, and a script's
`Changed` and `Added` filters match everything on every frame. A script that relies on them should
be reloaded on demand - on a key press, say - rather than every frame.

## One function for the whole script

A script can define a function `run` instead of systems. `engine.run` calls it once, outside the
scheduler, with the whole world to itself - simple, and nothing else runs beside it:

```rust
{{#include ../code/tests/scripting.rs:run_fn}}
```
