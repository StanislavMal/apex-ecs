# Archetypes and storage

You can use ApexForge_ECS without knowing how it stores components. This chapter is for when you
want to know what an operation costs, and why some ways of building a world are faster than
others.

## Archetypes {#archetypes}

An *archetype* holds all the entities that have exactly the same set of component types. Inside
it, each component type has its own column, and an entity is one row across the columns:

```text
Archetype { Position, Velocity }

            Position     Velocity
  row 0     (0.0, 0.0)   (1.0, 0.0)    <- entity A
  row 1     (5.0, 5.0)   (0.0, 1.0)    <- entity B
  row 2     (2.0, 7.0)   (0.5, 0.5)    <- entity C
```

The values of one component sit next to each other in memory. A system that reads every
`Position` walks one contiguous array - the access pattern processors are fastest at.

The set is what counts, not the order in which you list it:

```rust
{{#include ../code/tests/archetypes_and_storage.rs:same_set}}
```

## Structural changes move entities {#structural-changes-move-entities}

Adding a component to an entity, or removing one, changes its set, so the entity moves to another
archetype: its row is copied there. Removing the component again moves it back:

```rust
{{#include ../code/tests/archetypes_and_storage.rs:move}}
```

A move is cheap - the world remembers which archetype each insert or remove leads to, so it does
not search - but it is a copy of the whole row. Two habits follow:

- **Spawn an entity with everything it will have.** One spawn with the full bundle places the
  entity once; a spawn followed by several inserts moves it once per insert.
- **Change values, not sets, in hot code.** Replacing a component's value never moves the entity.
  If a flag flips every frame, a `bool` field is cheaper than adding and removing a marker.

## Fragmentation {#fragmentation}

Every distinct set of components is an archetype. A few optional components multiply them: three
markers that can each be present or not make up to eight sets of the same entity type. The rows
spread over more, smaller archetypes, and everything that goes archetype by archetype - a query
above all - has more of them to visit, with fewer rows in each.

`archetype_stats` shows how a world is spread out:

```rust
{{#include ../code/tests/archetypes_and_storage.rs:stats}}
```

An archetype that loses all its entities stays allocated and is reused when that set appears
again; `empty_archetypes` counts them.

Fragmentation is not a mistake to avoid at all costs - markers are often the clearest way to say
what a thing is. It is a number to watch, on the scenes your program really has.

## Relations do not fragment {#relations-do-not-fragment}

Links between entities - a parent and its children, an owner and what it owns - are *relations*,
and they are not part of the set of components. A hierarchy with a hundred different parents
lives in the same archetypes as the entities would without it:

```rust
{{#include ../code/tests/archetypes_and_storage.rs:relations}}
```

Relations have their own chapter in *Beyond the basics*.
