# Queries

A query visits every entity that has a given set of components, and hands you those components.
It is how a program works on many entities at once - which is most of what an ECS program does.

The examples in this chapter run on this small scene:

```rust
{{#include ../code/tests/queries.rs:scene}}
```

## Reading {#reading}

`world.query::<D>()` takes the shape of the data you want, `D`. It matches every entity that has
all the components in `D`, whatever else it has, and skips the rest. `for_each` calls a closure
with each entity and its data:

```rust
{{#include ../code/tests/queries.rs:for_each}}
```

A query is also an iterator. `iter()` yields the data alone; put `Entity` into the shape when you
need the entity too:

```rust
{{#include ../code/tests/queries.rs:iter}}
```

## Writing {#writing}

`world.query` only reads, so it can be used while anything else reads the world too. To write,
use `world.query_mut`, which borrows the world exclusively, and `for_each_mut`:

```rust
{{#include ../code/tests/queries.rs:for_each_mut}}
```

`&mut T` in the shape does not hand out a bare `&mut T` but a `Mut<T>`, a smart pointer that
marks the component as changed when you write through it - that is what the next chapters'
`Changed` filter sees. That is why the binding is `mut position`: the pointer itself is mutated
on write.

The iterator form works the same way, through `iter_mut`:

```rust
{{#include ../code/tests/queries.rs:iter_mut}}
```

Asking `world.query` for `&mut T` does not compile: the read-only query cannot hand out writes.

## The shapes of a query {#the-shapes-of-a-query}

| In the shape | You get | The entity must have it |
|---|---|---|
| `&T` | `&T` | yes |
| `&mut T` | `Mut<T>` | yes |
| `Entity` | the entity | - |
| `Maybe<T>` | `Option<&T>` | no |
| `MaybeWrite<T>` | `Option<Mut<T>>` | no |
| `(A, B, ...)` | a tuple of the above | all of the required ones |

`Maybe` and `MaybeWrite` read or write a component when it is there, without making it a
condition of the match:

```rust
{{#include ../code/tests/queries.rs:maybe}}
```

```rust
{{#include ../code/tests/queries.rs:maybe_write}}
```

## One entity {#one-entity}

`get` looks up one entity through the query. It returns `None` when the entity does not match:

```rust
{{#include ../code/tests/queries.rs:get}}
```

```rust
{{#include ../code/tests/queries.rs:get_mut}}
```

`single` is for a query that must match exactly one entity - the player, the camera. It returns
an error that says which way the count is wrong. The query below also has a *filter*, the second
type parameter of `Query`; the next chapter is about filters:

```rust
{{#include ../code/tests/queries.rs:single}}
```

## Keeping a query {#keeping-a-query}

Building a query means finding the archetypes that match its shape. `world.query` takes that
list from a cache the world keeps. Code that runs the same query over and over - every frame -
can own the list instead, in a `QueryState`. It is built once and keeps up with the world: an
archetype created later is picked up on the next call.

```rust
{{#include ../code/tests/queries.rs:query_state}}
```

In a struct, the references in the shape are written `'static`:

```rust
{{#include ../code/tests/queries.rs:query_state_struct}}
```

Inside systems you rarely need this: the scheduler keeps the state of a system's query for you.

## Whole columns at once {#whole-columns-at-once}

`for_each_chunk` and `for_each_chunk_mut` hand out the matched columns as slices, one call per
archetype, instead of one call per entity:

```rust
{{#include ../code/tests/queries.rs:chunks}}
```

A loop over slices is the easiest form for the compiler to vectorise, and it is the fastest way to
run plain arithmetic over many entities. A write slice marks every row of its range as changed,
written or not - the *Change detection* chapter shows it.

## And then {#and-then}

- *Filters*: which entities a query visits, beyond the components it reads.
- *Change detection*: visiting only what changed.
- In a system, a query is a parameter, and the scheduler runs systems whose queries do not
  conflict in parallel - see *Systems* and *Parallelism*.
