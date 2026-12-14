# Entity templates

A game spawns the same kinds of entities again and again: a goblin, an orc, a recruit of a squad.
A *template* is the recipe for one kind, registered in the world under a name. Code that spawns a
goblin then names it instead of repeating its components, and the recipe lives in one place.

## A template {#a-template}

A template is any type that implements `EntityTemplate`: its `spawn` builds the entity in the world
and returns it.

```rust
{{#include ../code/tests/templates.rs:template}}
```

The world keeps templates by name. `spawn_template` returns the new entity, or `None` when no
template has that name:

```rust
{{#include ../code/tests/templates.rs:register}}
```

## Parameters {#parameters}

One recipe often needs a few values chosen at spawn time. A *parameter* is a marker type that
implements `TemplateParam` and names the type of its value. The template reads it from
`TemplateParams` and falls back to its own choice when the caller did not set it:

```rust
{{#include ../code/tests/templates.rs:params}}
```

```rust
{{#include ../code/tests/templates.rs:params_use}}
```

## In systems {#in-systems}

A system spawns from a template through its commands. The entities appear when the commands are
applied, as any other spawn by commands does:

```rust
{{#include ../code/tests/templates.rs:systems}}
```

```rust
{{#include ../code/tests/templates.rs:systems_run}}
```

A name that no template has spawns nothing. The commands are applied long after the call that
recorded them, so there is no `None` to return; the world reports the case instead, as it reports
every call that cannot do what it was asked (see *When something is used wrongly* in
[The world](the-world.md)):

```rust
{{#include ../code/tests/templates.rs:unknown}}
```

## A parent {#a-parent}

A template whose `parent` returns an entity makes each new entity a child of it: the world adds the
`ChildOf` relation after `spawn`.

```rust
{{#include ../code/tests/templates.rs:parent}}
```

```rust
{{#include ../code/tests/templates.rs:parent_use}}
```

## A shorter form {#a-shorter-form}

For a template that is only its `spawn`, `impl_entity_template!` writes the impl from a closure:

```rust
{{#include ../code/tests/templates.rs:macro}}
```

```rust
{{#include ../code/tests/templates.rs:macro_use}}
```

## Prefabs {#prefabs}

A prefab - an entity and its children read from a file - is a template too, and its parameters can
replace the values of its components. The [Serialization](serialization.md) chapter shows how.
