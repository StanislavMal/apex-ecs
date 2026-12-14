# Systems

A *system* is a function the scheduler runs: once a frame, or once at startup, or on a condition.
What makes it more than a function is that it says up front what it touches - which components it
reads and writes, which resources, which events. The scheduler uses that to run systems in
parallel when they do not touch the same data, and in a safe order when they do.

The examples in this chapter use these imports:

```rust
{{#include ../code/tests/systems.rs:imports}}
```

and these resources:

```rust
{{#include ../code/tests/systems.rs:resources}}
```

There are two ways to write a system: with the `system!` macro, or as a plain function.

## The `system!` macro

You have seen it in the Quick start. A query parameter is written as a tuple of the query's shape;
filters can stand in it and yield `()`:

```rust
{{#include ../code/tests/systems.rs:macro_system}}
```

Other parameters bring resources, events and commands:

```rust
{{#include ../code/tests/systems.rs:macro_params}}
```

| Parameter | What it is |
|---|---|
| `q: (&A, &mut B, With<C>)` | the system's query; a single component is still a tuple, `(&A,)` |
| `name: Res<T>` | a resource, read |
| `name: ResMut<T>` | a resource, written |
| `name: &[E]` or `name: EventReader<E>` | events of type `E`, read |
| `name: &mut Vec<E>` or `name: EventWriter<E>` | events of type `E`, sent with `.send(...)` |
| `name: Cmd` | commands: structural changes applied later |
| `name: Ctx` | the system's context, for what the other parameters do not cover |

Two rules of the macro, both checked by the compiler:

- A resource is `Res<T>` or `ResMut<T>`, never a bare `&T`. In a query `&T` means a component, and
  letting it mean a resource here too would be a trap.
- A system has at most one query parameter. Two would be joined into one query that matches only
  entities with everything in both, which is never what two parameters mean - so it does not
  compile. Put what you need into one shape, or split the system.

The parameters are bound mutably for you: `frames.0 += 1` above needs no `mut`.

## Plain functions

A plain function is a system too. Its parameters are the same as in Bevy: `Query<D, F>` for
components, `Res<T>` and `ResMut<T>` for resources, `EventReader<E>` and `EventWriter<E>` for
events, `&mut Commands` for commands:

```rust
{{#include ../code/tests/systems.rs:plain_fn}}
```

The two forms mix freely. Use whichever reads better; the macro is shorter for a system with one
query, a plain function is familiar if you come from Bevy.

## Registering

Systems are added to a stage of the scheduler, alone or several at once in a tuple. A system is
registered under its function's name:

```rust
{{#include ../code/tests/systems.rs:register}}
```

The *Scheduler* chapter covers stages, order and conditions.

## Systems with state

A system that remembers something between runs is a struct. Its fields, with their starting
values, come first; `s: &mut Self` gives the run access to them:

```rust
{{#include ../code/tests/systems.rs:stateful}}
```

It is registered as a value:

```rust
{{#include ../code/tests/systems.rs:stateful_register}}
```

## Exclusive systems

A system whose only parameter is `world: &mut World` gets the whole world, with every power that
gives - spawning and despawning at once, running queries of any kind, replacing resources:

```rust
{{#include ../code/tests/systems.rs:exclusive}}
```

The price is that it runs alone: nothing else runs while it does. Use it for setup, loading and
other work that reshapes the world; for structural changes from an ordinary system, use commands.
