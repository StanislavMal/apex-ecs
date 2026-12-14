# Relations and hierarchies

A *relation* links one entity to another: a child to its parent, a knight to the sword it owns, a
moon to the planet it orbits. The linking entity is the *subject*, the linked one the *target*, and
the kind of link is a type - `ChildOf`, `Owns`, or one of your own.

```rust
{{#include ../code/tests/relations.rs:imports}}
```

## Relating entities {#relating-entities}

```rust
{{#include ../code/tests/relations.rs:relate}}
```

A relation is not a component. The world keeps relations in two indexes beside the archetypes:
from a subject to its pairs, and from a `(kind, target)` to its subjects. Adding or removing one
moves no entity, makes no archetype and leaves the queries' caches alone. A hierarchy of any size
costs the same number of archetypes as no hierarchy at all.

The names read from the subject's side: `target_of(subject, kind)` is the one target of a subject,
`targets_of(kind, target)` the subjects that point at a target - the children of a parent.

## Parents and children {#parents-and-children}

`ChildOf` is the hierarchy. `with_children` spawns children under an entity, `set_parent`,
`add_child`, `remove_parent` and `clear_children` rearrange them - on an entity of the world, as
here, or on an entity of `Commands`, deferred:

```rust
{{#include ../code/tests/relations.rs:hierarchy}}
```

## Edges the world refuses {#edges-the-world-refuses}

Some edges would never be cleaned up or would loop forever. The world logs a warning and does not
add them:

```rust
{{#include ../code/tests/relations.rs:refused}}
```

A relation to itself and a relation to a dead entity are refused for every kind. A cycle is
refused for the kinds that form hierarchies - exclusive or cascading ones, like `ChildOf` - since
a cycle there would spin transform propagation and cascade despawn without end. Other kinds may
form cycles.

## Kinds of your own {#kinds-of-your-own}

A kind is a `Copy` type that implements `RelationKind`. Two questions define it:

```rust
{{#include ../code/tests/relations.rs:custom_kind}}
```

- `cascade_delete_on_target_despawn`: does despawning the target despawn its subjects?
  `ChildOf` says yes, `Owns` says no.
- `exclusive`: does a subject hold one target of this kind at most, a new one replacing the old?
  `ChildOf` says yes - an entity has one parent. `Owns` says no - a knight owns many things.

## Despawn {#despawn}

No relation outlives its target. Despawning a target despawns the subjects of a cascading kind,
down the whole tree, and for every other kind removes the relation while the subject lives on:

```rust
{{#include ../code/tests/relations.rs:despawn}}
```

Despawning a subject removes its own relations too, as the last lines show.

To tear down a tree of a kind that does not cascade, ask for it:

```rust
{{#include ../code/tests/relations.rs:despawn_recursive}}
```

## The order of children {#the-order-of-children}

The subjects of a `(kind, target)` are kept in order, for every kind. A new relation goes to the
end, removing one keeps the order of the others, and `targets_of` yields them in that order.
A snapshot restores it exactly (chapter *Serialization*). Three methods place a child explicitly -
for a UI's paint order, an editor's outliner, a scene that must come out the same every time:

```rust
{{#include ../code/tests/relations.rs:order}}
```

`insert_relation_at` creates the relation if it is missing; `set_relation_index` only moves an
existing one and says whether it did.

## Queries over relations {#queries-over-relations}

`query_relation` gives the subjects of one target together with their components;
`query_wildcard` the subjects of any target of a kind:

```rust
{{#include ../code/tests/relations.rs:query_relation}}
```

These two group the subjects by archetype to fetch their data quickly, so they do not keep the
order of children. When you need both the order and the data, walk `targets_of` and `get` each
child.

## Hooks {#hooks}

A relation hook is a plain function called with the subject and the target after the operation is
complete, on a world that is consistent again. A kind may have several hooks for the same event:
they run in the order they were registered.

```rust
{{#include ../code/tests/relations.rs:hooks}}
```

```rust
{{#include ../code/tests/relations.rs:hooks_run}}
```

A move to another parent is a removal and an addition: an exclusive kind drops the old pair first.
A reorder changes no pair, so it calls only the reorder hooks. A remove hook also runs for the
pairs a despawn clears; by then the entities may be dead.

## In systems {#in-systems}

A system reads relations through a `Related<R>` parameter - in `system!` and in a plain function
alike - which has `targets_of`, `target_of` and `has_relation`. It declares no access: relations
change only between stages, so reading them never races another system. Any system changes them
through commands:

```rust
{{#include ../code/tests/relations.rs:in_systems}}
```

```rust
{{#include ../code/tests/relations.rs:in_systems_run}}
```

An exclusive system has the same methods on its `world`, and `query_relation` and `query_wildcard`
besides; so does a `ctx: Ctx` parameter, which reads the whole world (see
[Systems](systems.md#parameters-of-one-system)).

## Transforms {#transforms}

The core ships hierarchical transforms. `LocalTransform` is an entity's position, rotation and
scale relative to its parent; `GlobalTransform` is the result in the world, computed by
`propagate_transforms` down the `ChildOf` tree:

```rust
{{#include ../code/tests/relations.rs:transforms}}
```

It is a function of `&mut World`, so in a game it runs as an exclusive system, usually in
`PostUpdate`, after the systems that move things:

```rust
{{#include ../code/tests/relations.rs:transform_system}}
```

Propagation starts from the entities whose `LocalTransform` changed since its last run and
recomputes their subtrees. An entity gets its `GlobalTransform` on the first
propagation, not at spawn.

Moving an entity to another parent changes no `LocalTransform`, so it does not move the entity by
itself. Whether the entity should keep its place in the world or its offset from the new parent is
your decision. To keep the place, write a new `LocalTransform` relative to the new parent. To keep
the offset, mark the old one changed:

```rust
{{#include ../code/tests/relations.rs:reparent}}
```
