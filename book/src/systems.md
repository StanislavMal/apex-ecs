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

## The `system!` macro {#the-system-macro}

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
| `name: Related<R>` | relations of kind `R`, read (see [Relations](relations.md#in-systems)) |
| `name: Ctx` | the system's context, for what the other parameters do not cover; it reads the whole world |

Three rules of the macro, all checked by the compiler:

- A resource is `Res<T>` or `ResMut<T>`, never a bare `&T`. In a query `&T` means a component, and
  letting it mean a resource here too would be a trap.
- A system has at most one query parameter. Two would be joined into one query that matches only
  entities with everything in both, which is never what two parameters mean - so it does not
  compile. Put what you need into one shape, or split the system.
- `Cmd` appears at most once: every `Cmd` is the system's one command buffer.

The parameters are bound mutably for you: `frames.0 += 1` above needs no `mut`.

## Plain functions {#plain-functions}

A plain function is a system too. Its parameters are the same as in Bevy: `Query<D, F>` for
components, `Res<T>` and `ResMut<T>` for resources, `EventReader<E>` and `EventWriter<E>` for
events, `&mut Commands` for commands:

```rust
{{#include ../code/tests/systems.rs:plain_fn}}
```

The two forms mix freely. Use whichever reads better; the macro is shorter for a system with one
query, a plain function is familiar if you come from Bevy.

## Parameters of one system {#parameters-of-one-system}

All the parameters of a system are built for the same run, so two of them may not borrow one value
when either writes it: two `ResMut<T>`, a `Res<T>` beside a `ResMut<T>`, a `Query<&mut A>` beside a
`Query<&A>`, a reader and a writer of one event type (or two readers of it: a system has one
cursor per event type), `Commands` twice. Such a system is refused
when it is registered - the panic names the system, both parameters and what they share. Here
`hunters` visits the player too:

```rust
{{#include ../code/tests/systems.rs:param_overlap}}
```

```rust
{{#include ../code/tests/systems.rs:param_refused}}
```

Two queries over one component are fine when their filters cannot both hold: `With<M>` (or a `&M`
term) on one, `Without<M>` on the other. No entity is in both, so no value is borrowed twice:

```rust
{{#include ../code/tests/systems.rs:param_apart}}
```

`Changed<T>` and `Added<T>` read the change ticks a `&mut T` writes, so beside a writer of `T` they
need the same separation. An `Or` keeps entities apart only by what every one of its branches
requires.

`ctx: Ctx` can read any resource and any component, so it counts as a read of the whole world. The
scheduler runs such a system alone, and it may not have a parameter that writes anything - take
what the body reads as parameters instead:

```rust
{{#include ../code/tests/systems.rs:ctx_whole_world}}
```

A hand-written `AutoSystem`, whose `run` gets the context itself, is checked as it runs: reading
through the context a resource or a component the system does not declare panics, naming both.

## Registering {#registering}

Systems are added to a stage of the scheduler, alone or several at once in a tuple. A system is
registered under its function's name:

```rust
{{#include ../code/tests/systems.rs:register}}
```

The *Scheduler* chapter covers stages, order and conditions.

## Systems with state {#systems-with-state}

A system that remembers something between runs is a struct. Its fields, with their starting
values, come first; `s: &mut Self` gives the run access to them:

```rust
{{#include ../code/tests/systems.rs:stateful}}
```

It is registered as a value:

```rust
{{#include ../code/tests/systems.rs:stateful_register}}
```

## Exclusive systems {#exclusive-systems}

A system whose only parameter is `world: &mut World` gets the whole world, with every power that
gives - spawning and despawning at once, running queries of any kind, replacing resources:

```rust
{{#include ../code/tests/systems.rs:exclusive}}
```

The price is that it runs alone: nothing else runs while it does. Use it for setup, loading and
other work that reshapes the world; for structural changes from an ordinary system, use commands.
