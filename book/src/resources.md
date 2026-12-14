# Resources

A *resource* is a value that belongs to the world as a whole rather than to an entity: settings,
the time of the frame, a score, a handle to an asset store. The world holds at most one value of
each resource type. Any `Send + Sync + 'static` type can be a resource; no derive is needed.

```rust
{{#include ../code/tests/resources.rs:types}}
```

## In the world {#in-the-world}

```rust
{{#include ../code/tests/resources.rs:basics}}
```

`resource` panics when the world has no value of that type - asking for a resource that was never
inserted is a mistake in the program, not a state to handle:

```rust
{{#include ../code/tests/resources.rs:missing}}
```

When a resource may legitimately be absent, use the `try_` forms, `has_resource` and
`remove_resource`:

```rust
{{#include ../code/tests/resources.rs:optional}}
```

## Changes {#changes}

`resource_mut` returns a `ResMut<T>`, which works like `Mut<T>` for components: taking it is not a
change, writing through it is.

```rust
{{#include ../code/tests/resources.rs:lazy}}
```

And like `Mut<T>`, it has `set_if_neq` for a writer that may write the same value again:

```rust
{{#include ../code/tests/resources.rs:set_if_neq}}
```

`world.resource_changed_tick::<T>()` tells when a resource was last written, and
`world.resource_added_tick::<T>()` when it was added. Inserting a resource the world already holds
replaces the value: that is a change, not an addition.

## In systems {#in-systems}

A system names the resources it uses as `Res<T>` (read) and `ResMut<T>` (write). The scheduler
reads those declarations: two systems that only read a resource can run at the same time, a
system that writes it runs apart from every other system that touches it.

```rust
{{#include ../code/tests/resources.rs:systems}}
```

A `Res<T>` or `ResMut<T>` parameter tells whether the resource changed since the system last ran -
the same window its `Changed<T>` queries use. The first run sees it as new:

```rust
{{#include ../code/tests/resources.rs:is_changed}}
```

```rust
{{#include ../code/tests/resources.rs:is_changed_run}}
```

A system that sleeps behind a run condition catches up when it wakes: its window began when it
last ran, not when the frame began.

A resource that may be absent is taken as `Option<Res<T>>` (or `Option<ResMut<T>>`): `None`
instead of the panic a plain `Res<T>` gives. `is_added()` tells that it arrived since the system
last ran:

```rust
{{#include ../code/tests/resources.rs:is_added}}
```

```rust
{{#include ../code/tests/resources.rs:is_added_run}}
```

To run a whole system only when a resource changed, use a run condition; the *Change detection*
chapter shows them.
