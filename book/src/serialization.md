# Serialization

`apex-serialization` saves a world and loads it back: a whole world as a *snapshot*, the change
between two of them as a *diff*, and an entity with its children as a *prefab*.

```rust
{{#include ../code/tests/serialization.rs:imports}}
```

## What is saved {#what-is-saved}

Only what you register. A world holds state worth saving next to state that is rebuilt on every
run - a GPU handle, a physics body - and only the first kind belongs in a save. Components and
resources need `Serialize` and `Deserialize`:

```rust
{{#include ../code/tests/serialization.rs:types}}
```

The registrations form the world's *schema*. A `WorldRegistrar` records them once and applies them
to any number of worlds - the one that saves and the one that loads must agree:

```rust
{{#include ../code/tests/serialization.rs:register}}
```

`register_component_serde_json` and `register_resource_serde_json` make the type's default
format text; `register_component_serde` and `register_resource_serde` make it compact binary. The
default matters little: every snapshot can choose its format, as the section on binary forms
shows.

## Save and load {#save-and-load}

```rust
{{#include ../code/tests/serialization.rs:save_load}}
```

`restore` spawns fresh entities and returns a map from the saved ids to the new ones. It adds to
the world it is given rather than replacing it. Relations come back with their order of children.

A relation kind is part of the schema too. The world finds it by its type name. Every world knows
the built-in kinds - `ChildOf`, `Owns`, `Likes` - so a hierarchy always comes back; a kind of your
own must be registered, as `Tows` is in the schema above. A world that has never seen a kind still
loads the document, drops the relations of that kind and reports the loss through its error
handler (chapter *The world*):

```rust
{{#include ../code/tests/serialization.rs:unknown_kind}}
```

## The document {#the-document}

`to_json` writes a document meant to be read and diffed by people. Each component is written under
its full type name, as `std::any::type_name` spells it (the test crate here is `serialization`):

```rust
{{#include ../code/tests/serialization.rs:document}}
```

A component without data - a marker - is written as `null`. The ids are the world's own entity
indexes, and the order of entities follows its archetypes: two worlds in the same state can write
different documents. When that matters, write a canonical snapshot (below).

## Binary forms {#binary-forms}

The same snapshot can be written as binary. `Payloads::Named` writes each value as MessagePack
with field names, in a binary container - several times smaller than the text, and still readable
after the types change:

```rust
{{#include ../code/tests/serialization.rs:binary}}
```

`restore` reads each value in the format it was written in, whatever the registration's default.

A format with field names is what lets a save outlive a change of its types. Adding a field with
`#[serde(default)]` and removing a field both keep old saves readable; renaming a field does not,
unless the old name stays as `#[serde(alias = "...")]`. `Payloads::Binary` writes
`postcard`, which has no field names: it is the most compact, and only the build that wrote it can
read it back. Use it for a snapshot that lives within one run, never for a save file:

```rust
{{#include ../code/tests/serialization.rs:evolve}}
```

## References to entities {#references-to-entities}

An `Entity` stored inside a component is an id of the world that saved it. After `restore` the
entities have new ids, so such a component must say how to rewrite its references:

```rust
{{#include ../code/tests/serialization.rs:map_entities}}
```

```rust
{{#include ../code/tests/serialization.rs:map_entities_run}}
```

Without `register_map_entities` the gun would aim at whatever entity got the old id in the new
world.

## Canonical snapshots {#canonical-snapshots}

An ordinary snapshot depends on the world's history: its ids are the allocator's indexes, its
order the order of the archetypes. A *canonical* snapshot depends only on the state: equal worlds
give equal bytes, and a world loaded from a canonical document writes that same document again. It
needs a key that you keep stable, unique among the entities:

```rust
{{#include ../code/tests/serialization.rs:canonical}}
```

```rust
{{#include ../code/tests/serialization.rs:canonical_run}}
```

Entities are written in key order and numbered 0, 1, 2 in that order, and so are the references
that `MapEntities` rewrites and the ends of relations. Use it to compare a world before a save with
the world after the load, to hash a game state, or to diff two saves.

## Saving part of a world {#saving-part-of-a-world}

`snapshot_with_filter` saves only the entities a closure keeps: a scene without the editor's
camera, a level without what is rebuilt on load. A relation with one end kept and the other left
out cannot be saved, and the end that was kept will load unattached. The snapshot lists such
relations in `dropped_relations`, so you learn it before the save, not after the next load:

```rust
{{#include ../code/tests/serialization.rs:filter}}
```

A relation with neither end kept is not listed: it never belonged to the part you saved.
`snapshot_entities` takes a list of entities instead of a closure, reads only them, and reports
the same way. The list is not part of the document: a snapshot read from bytes has none.

## Numbers JSON cannot write {#numbers-json-cannot-write}

JSON has no infinity and no NaN. A snapshot refuses to write them rather than produce a document
that will not open. A field where such a value is legitimate - "never", "no limit" - gets a
spelling:

```rust
{{#include ../code/tests/serialization.rs:non_finite}}
```

```rust
{{#include ../code/tests/serialization.rs:non_finite_run}}
```

In the document the field reads `"Infinity"`, `"-Infinity"` or `"NaN"`.

## Diffs {#diffs}

A diff holds what changed between a snapshot and the world, value by value - for an incremental
save, or to see what a step of a simulation touched:

```rust
{{#include ../code/tests/serialization.rs:diff}}
```

A diff also lists added and removed entities, components, relations and resources. The order of
children goes through it too: when children were swapped or one was inserted before the others,
the diff carries that parent's children whole, in their new order.

## Prefabs {#prefabs}

A prefab describes an entity and its children in JSON, to spawn as many copies as you like. Its
components are written by full type name, and each child is either written inline, as here, or
refers to another prefab loaded into the same `PrefabLoader`:

```rust
{{#include ../code/tests/serialization.rs:prefab}}
```

`instantiate` takes three more arguments: component values for this copy's root entity, a parent
for the copy, and template parameters. A per-copy value (a `PrefabComponent`) replaces the prefab's
component of the same type name, or adds it. A template parameter whose `component_type_name` names
a component of the prefab's root replaces that component's value:

```rust
{{#include ../code/tests/serialization.rs:prefab_param}}
```

```rust
{{#include ../code/tests/serialization.rs:prefab_param_run}}
```

Parameters set the root's components only; the children keep their own. A parameter adjusts the
prefab and never extends it: one that names a component the root does not have is skipped and
reported through the world's error mode. A parameter whose value does not serialize to JSON
cannot be applied, and `instantiate` returns an error rather than spawn the prefab as though the
parameter were not set. Where a parameter and a per-copy value name the same component, the
per-copy value wins. A prefab registered as a template takes the same parameters through
`spawn_template_with`; such a template has no loader, so its children must be written inline.

A prefab can also be taken from a world - an entity with its whole `ChildOf` tree, children
inline, ready to be saved as one file:

```rust
{{#include ../code/tests/serialization.rs:to_prefab}}
```

## Outside references {#outside-references}

A component that refers to something outside the world - an asset, a file - cannot be saved by
`serde` alone: the reference must become a stable name on save and a live reference again on load.
`register_component_serde_with` takes functions that receive a context of your own type, and every
operation has a variant that passes it: `snapshot_with`, `restore_with`, `diff_with`,
`hierarchy_to_prefab_with`, `instantiate_with`. The core does not know what the context holds;
your engine or editor does.
