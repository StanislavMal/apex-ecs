# Filters

The shape of a query says what it reads. A *filter* says which entities it visits, without reading
anything. A filter is the second type parameter of `Query`:

```rust
{{#include ../code/tests/filters.rs:with}}
```

The examples in this chapter run on a world with a player, two enemies (one of them a boss) and
an npc, each with a `Health`.

## With and Without {#with-and-without}

`With<T>` keeps the entities that have `T`; `Without<T>` keeps those that do not:

```rust
{{#include ../code/tests/filters.rs:without}}
```

A tuple of filters keeps an entity only if every filter in it does:

```rust
{{#include ../code/tests/filters.rs:and}}
```

## Or {#or}

`Or<(A, B, ...)>` keeps an entity if any one of its filters does. Each element can itself be a
filter, a tuple of filters or another `Or`:

```rust
{{#include ../code/tests/filters.rs:or}}
```

## A filter inside the shape {#a-filter-inside-the-shape}

A filter can also stand inside the shape, next to the data. It yields `()` there. This is the form
the `system!` macro uses for its query parameters, so you will meet it in the *Systems* chapter:

```rust
{{#include ../code/tests/filters.rs:inline}}
```

## Components the world has never seen {#components-the-world-has-never-seen}

A component type the world has never seen is not an error in a filter. No entity can have it, so
`With` of it matches nothing and `Without` of it matches everything:

```rust
{{#include ../code/tests/filters.rs:unseen}}
```

## Filters by archetype and filters by row {#filters-by-archetype-and-filters-by-row}

`With`, `Without` and `Or` of them decide by archetype: every entity of an archetype passes or
fails together, so a query skips the archetypes that fail and never looks at their rows.
`Changed<T>` and `Added<T>`, from the next chapter, decide row by row.

Only filters by archetype go with `for_each_chunk`, which hands out whole columns; a per-row filter
there does not compile.

```rust
{{#include ../code/tests/filters.rs:chunk_filter}}
```
