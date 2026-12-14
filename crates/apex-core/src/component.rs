#[cfg(all(not(target_arch = "wasm32"), not(miri)))]
use linkme::distributed_slice;
use rustc_hash::FxHashMap;
use std::any::TypeId;

/// Registrar function type: takes a mutable registry, registers a component.
pub type ComponentRegistrarFn = fn(&mut ComponentRegistry);

/// Global list of all component auto-registrars.
/// Populated by the linker from every crate that uses #[derive(Component)].
#[cfg(all(not(target_arch = "wasm32"), not(miri)))]
#[distributed_slice]
pub static COMPONENT_REGISTRARS: [ComponentRegistrarFn] = [..];

/// On wasm32 (and under Miri) `linkme::distributed_slice` is unavailable —
/// auto-registration on `World::new()` does not run, components are registered
/// lazily (`get_or_register` on spawn/insert). Miri: linkme's distributed-slice
/// address arithmetic overflows under Miri, so the same lazy path is used —
/// components still register on first use (only `#[require]` pre-application is
/// skipped, like wasm). ⚠ Consequence: `#[require(...)]` on wasm is not yet
/// applied (derive registrars do not run) — TD-25 in
/// `apex-engine/plans/TECH_DEBT.md`, to be closed before the first wasm runtime (plan:
/// lazy require via a Component trait method).
#[cfg(any(target_arch = "wasm32", miri))]
pub static COMPONENT_REGISTRARS: [ComponentRegistrarFn; 0] = [];

/// The id of a component type in one world.
///
/// Given by [`ComponentRegistry`] on the type's first registration: dense, counting from 0, and
/// never reused. An id means nothing outside the world that gave it - another world may give
/// the same type another id.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct ComponentId(pub u32);

impl ComponentId {
    /// Sentinel meaning "component not registered" — used by optional query
    /// forms (`Maybe`/`MaybeWrite`) and `Or<>` branches to PRESERVE the
    /// ALIGNMENT of the ids list against `component_count()` (otherwise components after
    /// an unregistered one would read someone else's id — a latent bug until W2).
    /// No real component ever gets this id (`next_id` grows from 0).
    pub const INVALID: Self = Self(u32::MAX);
}

/// A reading of the world's change clock.
///
/// Every component row remembers the tick at which it was added and the tick at which it was
/// last written; `Changed<T>` and `Added<T>` compare them with the tick at which their reader
/// last ran. The clock wraps around, so ticks are compared with [`is_newer_than`](Self::is_newer_than),
/// not with `<`: the derived `Ord` is the order of the raw numbers, not of time.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct Tick(pub u32);

impl Tick {
    /// The tick with the raw value 0.
    pub const ZERO: Self = Self(0);

    /// Maximum "age" of a change tick relative to the world's current tick.
    ///
    /// `is_newer_than` is a wrapping comparison, correct when the difference < 2³¹.
    /// A row unchanged for longer would "wrap around" into a false Changed after
    /// `2³¹ / ticks-per-second` of uptime — the tick advances once per scheduler
    /// STAGE plus the frame boundary, so e.g. a 7-stage schedule @60 FPS runs
    /// ~480 ticks/s ⇒ ≈ 52 days (PE-C7). A periodic clamp
    /// ([`World::check_change_ticks`](crate::World::check_change_ticks))
    /// pulls old ticks up to this age, preserving the invariant (W2-3).
    pub const MAX_CHANGE_AGE: u32 = 1 << 30;

    /// The window of a reader that has never run, at `current`: older than every tick the
    /// world can still carry (rows are clamped to `MAX_CHANGE_AGE`, re-checked every 2²⁶
    /// ticks), so its first run sees every row. `Tick::ZERO` means that only until the tick
    /// wraps past 2³¹ - after that a reader starting from it would see an arbitrary half.
    #[inline]
    pub fn first_window(current: Tick) -> Tick {
        Tick(current.0.wrapping_sub(i32::MAX as u32))
    }

    /// Whether this tick comes strictly after `last_run`.
    ///
    /// A wrapping comparison: correct while the two ticks are less than 2³¹ apart, which the
    /// world keeps true by clamping old ticks to [`MAX_CHANGE_AGE`](Self::MAX_CHANGE_AGE).
    /// A tick equal to `last_run` is not newer.
    #[inline]
    pub fn is_newer_than(self, last_run: Tick) -> bool {
        self.0.wrapping_sub(last_run.0) as i32 > 0
    }

    /// Pull the tick up to the `MAX_CHANGE_AGE` window from `current` if it is older.
    /// Returns `true` if the clamp happened.
    #[inline]
    pub fn check_against(&mut self, current: Tick) -> bool {
        if current.0.wrapping_sub(self.0) > Self::MAX_CHANGE_AGE {
            self.0 = current.0.wrapping_sub(Self::MAX_CHANGE_AGE);
            true
        } else {
            false
        }
    }
}

// ── Component serialization ────────────────────────────────────

/// Result of serializing a single component — bytes in the chosen format.
pub type SerializeResult = Result<Vec<u8>, ComponentSerdeError>;
/// Result of deserializing a single component: the value's bytes, laid out as `T` in memory and
/// ready to be moved into a column. The bytes own the value - they must be written into a
/// column of `T` (or the value is leaked, never dropped).
pub type DeserializeResult = Result<Vec<u8>, ComponentSerdeError>;

/// Why a component could not be serialized or deserialized.
#[derive(Debug, Clone)]
pub enum ComponentSerdeError {
    /// The value could not be written; the text is the encoder's message.
    SerializationFailed(String),
    /// The bytes could not be read as the type; the text is the decoder's message.
    DeserializationFailed(String),
    /// The bytes are in another format than the reader expects.
    FormatMismatch {
        /// The name of the format the reader expected.
        expected: &'static str,
    },
}

impl std::fmt::Display for ComponentSerdeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SerializationFailed(s) => write!(f, "serialize failed: {}", s),
            Self::DeserializationFailed(s) => write!(f, "deserialize failed: {}", s),
            Self::FormatMismatch { expected } => {
                write!(f, "format mismatch, expected {}", expected)
            }
        }
    }
}

/// An opaque **(de)serialization context**, threaded into [`ComponentSerdeFns`] (TD-44). The core does
/// NOT know its contents — the consumer (engine/editor) implements its own type and **downcasts** via
/// [`as_any_mut`](SerdeContext::as_any_mut). This way a component holding an external reference (an asset
/// Handle, an Entity reference during remap) resolves it during (de)serialization, while apex-ecs stays
/// **self-contained** — NOT A SINGLE engine/asset type in the core signatures. Ordinary components ignore the context.
pub trait SerdeContext: std::any::Any {
    /// The context as `Any`, for a component's fns to downcast to the type they expect.
    fn as_any(&self) -> &dyn std::any::Any;
    /// The context as mutable `Any`, for a component's fns to downcast to the type they expect.
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any;

    /// **Is this (de)serialization a shape PROBE rather than a read of a document?** (ADR-014)
    ///
    /// A reflective inspector learns what a value node IS by substituting a candidate and pushing
    /// the tree through the type's own serde: nothing else can tell a `u8` from an `f32` or an enum
    /// from a `String`. That makes the deserializer answer a question the AUTHOR never asked — and a
    /// component that resolves an external reference (an asset handle) would go to the project, and
    /// complain to the author, once per candidate. The core owns the bit because the core owns the
    /// call: it says what this round-trip is FOR, and knows nothing about what a consumer resolves.
    ///
    /// A context that resolves external references must, while this is true, answer "nothing" —
    /// **without looking, and without saying anything**. The verdicts do not change: a probe asks
    /// whether the value comes BACK unchanged, and a reference that resolved to nothing never does.
    #[inline]
    fn probing(&self) -> bool {
        false
    }

    /// Turn [`probing`](Self::probing) on or off, returning what it was — so a probe can restore
    /// the caller's mode instead of assuming it. Default: a context with nothing to resolve has
    /// nothing to suppress, and stays not-probing however it is asked.
    #[inline]
    fn set_probing(&mut self, _on: bool) -> bool {
        false
    }
}

/// The default empty context — for ordinary (de)serialization without resolving external references. The old
/// `WorldSerializer::snapshot/restore` use it, so existing components are unaffected.
pub struct NoContext;
impl SerdeContext for NoContext {
    #[inline]
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    #[inline]
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// The pair of functions that turn one component type into bytes and back, in one format.
///
/// Stored in [`ComponentInfo::serde`]; made by [`make_serde_fns`], [`make_serde_fns_json`] and
/// [`make_serde_fns_named`], or written by hand for a component that needs a [`SerdeContext`].
/// Both functions work on raw bytes: `serialize_fn` reads a live value of the type from a
/// pointer, and `deserialize_fn` returns the bytes of a new value, laid out as the type, to be
/// moved into a column of it.
#[derive(Clone)]
pub struct ComponentSerdeFns {
    /// Serialize the component from a raw pointer into bytes. `ctx` is an optional external-reference resolver
    /// (ordinary components ignore it; context-dependent ones downcast, see [`SerdeContext`]).
    pub serialize_fn: unsafe fn(*const u8, &mut dyn SerdeContext) -> SerializeResult,
    /// Deserialize bytes back into an aligned buffer holding T's data (with the same `ctx`).
    pub deserialize_fn: fn(&[u8], &mut dyn SerdeContext) -> DeserializeResult,
    /// Format name: [`SERDE_FORMAT_JSON`], [`SERDE_FORMAT_POSTCARD`], [`SERDE_FORMAT_MSGPACK`] or
    /// the name a context-dependent pair gives its own bytes. A snapshot stores JSON bytes as a
    /// readable value and anything else as bytes ([`PayloadKind::of`]).
    pub format: &'static str,
}

/// Remap of `Entity` references INSIDE a component (E6, Bevy's MapEntities analog). After
/// a snapshot `restore` all old `Entity`s are recreated with NEW ids; a component
/// holding an `Entity` (e.g. `Target(Entity)`) must update its references, otherwise
/// they point into the void. Called by the SECOND restore pass, when the
/// old→new map is complete (including forward references).
///
/// # Safety
/// `ptr` is a valid `*mut T` of a live component of this type; `f` is applied to
/// each `Entity` reference and returns its new id.
pub type MapEntitiesFn = unsafe fn(*mut u8, f: &mut dyn FnMut(crate::Entity) -> crate::Entity);

/// A component holding `Entity` references that must be remapped on snapshot
/// restore (E6). Registered via
/// [`World::register_map_entities`](crate::World::register_map_entities).
///
/// ```ignore
/// struct Target(Entity);
/// impl MapEntities for Target {
///     fn map_entities(&mut self, f: &mut dyn FnMut(Entity) -> Entity) {
///         self.0 = f(self.0);
///     }
/// }
/// ```
pub trait MapEntities {
    /// Replace every `Entity` this component holds with `f(entity)`.
    fn map_entities(&mut self, f: &mut dyn FnMut(crate::Entity) -> crate::Entity);
}

// ── Component hooks (W3-1) ─────────────────────────────────────

/// Composition hook: a function the world calls when a component comes, is replaced or goes.
///
/// - `on_add` - `T` appeared on the entity (spawn, insert of a component it lacked);
/// - `on_insert` - a value of `T` was written by an insert, new or over an old one (after `on_add`);
/// - `on_replace` - a value of `T` is about to be overwritten or removed (before `on_remove`);
/// - `on_remove` - `T` is about to leave the entity (remove, despawn, a despawn of its parent).
///
/// `on_add` and `on_insert` run AFTER the structural operation completes, on a consistent world
/// that holds the new value. `on_replace` and `on_remove` run BEFORE the operation touches
/// anything: the old value is still in place, readable through `world.get::<T>(entity)`, and the
/// entity is alive even when it is being despawned. The operation then reads the world afresh,
/// so a hook may do anything, structural changes included; while the `on_replace`/`on_remove`
/// hooks of one entity's component run, the same operation on the same component from inside
/// them does not run them again. Hooks queued by a hook's own operations run after it, from the
/// same queue (no recursion).
///
/// Only non-capturing functions (fn-pointers): the subscriber's state lives in
/// resources/components. One hook per component per event kind; for multiple subscribers
/// use events ([`World::track_removals`](crate::World::track_removals)).
pub type ComponentHookFn = fn(&mut crate::World, crate::Entity);

/// Emitter of the `Removed<T>` event — a monomorphized fn-pointer,
/// installed by `World::track_removals::<T>()`.
pub(crate) type EmitRemovedFn = fn(&mut crate::events::EventRegistry, crate::Entity);

/// `ComponentRegistry::flags` bits — a fast "are there any subscribers" check without
/// a hashmap lookup on hot structural paths.
pub(crate) const FLAG_ON_ADD: u8 = 1;
pub(crate) const FLAG_ON_REMOVE: u8 = 2;
pub(crate) const FLAG_TRACK_REMOVED: u8 = 4;
/// The component has required components (D2-4, `#[require(...)]`). Read by the roads that fold them into the
/// archetype (ADR-019); it is not a subscription - it does not raise [`any_flags`](ComponentRegistry::any_flags).
pub(crate) const FLAG_REQUIRES: u8 = 8;
pub(crate) const FLAG_ON_INSERT: u8 = 16;
pub(crate) const FLAG_ON_REPLACE: u8 = 32;
/// Mask "the appearance of the component is of interest to someone": an `on_add` or `on_insert` hook. Requirements
/// fold into the same move on every road that adds a component (ADR-019); they are not a queue's business.
pub(crate) const ADDED_NOTIFY_MASK: u8 = FLAG_ON_ADD | FLAG_ON_INSERT;
/// Mask "a hook must see the value before it goes": `on_replace` or `on_remove`.
pub(crate) const REMOVE_HOOK_MASK: u8 = FLAG_ON_REPLACE | FLAG_ON_REMOVE;

/// The spawn fold of a requirement (ADR-019): writes `R::default()` into `row` of `R`'s column, growing
/// it if needed - DATA only; the ticks and `len` are the caller's, as for a bundle's own columns.
///
/// # Safety
/// `column` is `R`'s column, and `row` is the row being spawned (the column's next one).
pub(crate) type RequiredDefaultFn = unsafe fn(&mut crate::archetype::Column, usize);

/// The [`RequiredDefaultFn`] of `R`.
unsafe fn write_required_default<R: Component + Default>(column: &mut crate::archetype::Column, row: usize) {
    debug_assert_eq!(column.item_size, std::mem::size_of::<R>());
    // Grown for a zero-sized type too: its capacity holds no bytes, but it sizes the tick blocks
    // every row needs (`Column::size_blocks`).
    while row >= column.capacity {
        column.grow();
    }
    if std::mem::size_of::<R>() == 0 {
        return;
    }
    let value = std::mem::ManuallyDrop::new(R::default());
    // SAFETY: the caller's contract - `column` stores `R`, `row` is within capacity (grown above); the value's
    // ownership moves into the column (`ManuallyDrop` keeps the source from being dropped).
    unsafe {
        // The size of `R`, known at compile time (a few moves, not a `memcpy` call).
        std::ptr::copy_nonoverlapping(&*value as *const R as *const u8, column.get_ptr(row), std::mem::size_of::<R>());
    }
}

#[derive(Default, Clone, Copy)]
pub(crate) struct ComponentHooks {
    pub on_add: Option<ComponentHookFn>,
    pub on_insert: Option<ComponentHookFn>,
    pub on_replace: Option<ComponentHookFn>,
    pub on_remove: Option<ComponentHookFn>,
    pub emit_removed: Option<EmitRemovedFn>,
}

// ── ComponentInfo ──────────────────────────────────────────────

/// What the world knows about one registered component type: its id, name, memory layout and
/// the optional functions that serialize it and remap the entities it holds.
pub struct ComponentInfo {
    /// The type's id in this world.
    pub id: ComponentId,
    /// The full type name, as `std::any::type_name` gives it.
    pub name: &'static str,
    /// The Rust type id of the component type.
    pub type_id: TypeId,
    /// `size_of` the type, in bytes.
    pub size: usize,
    /// `align_of` the type, in bytes.
    pub align: usize,
    /// Drops the value a pointer points to, in place.
    ///
    /// Unsafe to call: the pointer must point to a live, aligned value of this type, which is
    /// not used again afterwards.
    pub drop_fn: unsafe fn(*mut u8),
    /// `std::mem::needs_drop::<T>()`: `false` lets a column skip its per-row `drop_fn` calls on
    /// destruction, which for plain data are calls that do nothing. A registration that cannot
    /// know the type answers `true` - the safe value.
    pub needs_drop: bool,
    /// Serialization functions — `None` if the component is not marked as Serializable.
    /// Populated by a call to `register_component_serde::<T>()`.
    pub serde: Option<ComponentSerdeFns>,
    /// The same type's fns in the OTHER formats (ADR-024, ADR-025): a plain registration
    /// (`register_component_serde`, `register_component_serde_json`) has all three, because all
    /// come from the type's one `serde` implementation — `serde` is the format the registration
    /// named, these are the other two. `[None, None]` for context-dependent fns, which exist in
    /// one format only. Read through [`serde_as`](Self::serde_as).
    pub serde_alt: [Option<ComponentSerdeFns>; 2],
    /// Remap of Entity references on restore (E6) — `None` if the component does not
    /// hold any. Populated by `register_map_entities::<T>()`.
    pub map_entities: Option<MapEntitiesFn>,
    /// Reader of this type's payloads in the retired `bincode` encoding (wire v3 and older) — set
    /// by the plain serde registrations, `None` for context-dependent fns, whose bytes were never
    /// plain bincode. Removed with the dependency (engine TD-608, 2026-12-17).
    pub legacy_bincode: Option<LegacyBincodeDeserializeFn>,
}

impl ComponentInfo {
    /// The fns that write and read this type as a payload of `kind` — the registration's own
    /// format, or another one when the registration can give it
    /// ([`serde_alt`](Self::serde_alt)). `None`: the type has no serde, or not in that kind.
    pub fn serde_as(&self, kind: PayloadKind) -> Option<&ComponentSerdeFns> {
        std::iter::once(&self.serde)
            .chain(&self.serde_alt)
            .flatten()
            .find(|fns| PayloadKind::of(fns.format) == kind)
    }
}

// ── Component trait ────────────────────────────────────────────

/// A type that can be stored on an entity.
///
/// Usually derived: `#[derive(Component)]` implements it and registers the type with every new
/// world (on wasm and under Miri, on its first use); `#[require(R)]` on the type adds required
/// components. A plain `impl Component for T {}` works too - the type is then registered on its
/// first use. A component must be `Send + Sync + 'static`, since systems read components from
/// several threads.
pub trait Component: Send + Sync + 'static {
    /// Registration of **required components** (`#[require(...)]`, D2-4). The default is no requirements;
    /// `#[derive(Component)]` overrides it, calling `register_required::<Self, R>()` for each
    /// `R`. Called from [`ComponentRegistry::register`] EXACTLY ONCE on the type's first registration —
    /// therefore `#[require]` works on **ALL** platforms (including wasm) via lazy registration,
    /// **without** `linkme`/linker magic: natively the requirements are registered by the distributed-slice registrar
    /// (via `register`), on wasm by the component's first use (also via `register`). TD-25.
    fn register_requires(_registry: &mut ComponentRegistry) {}
}

#[cfg(feature = "cgmath")]
impl Component for cgmath::Matrix4<f32> {}

/// Marker: the component can be serialized/deserialized.
///
/// # Example
/// ```ignore
/// #[derive(Serialize, Deserialize)]
/// struct Position { x: f32, y: f32 }
///
/// // Registration:
/// world.register_component_serde::<Position>();
/// ```
///
/// Components without this marker (PhysicsHandle, RenderMesh, …) are skipped
/// during a snapshot — that is fine, they are meant to be recreated from the serialized state.
pub trait Serializable: Component + serde::Serialize + for<'de> serde::Deserialize<'de> {}
impl<T> Serializable for T where T: Component + serde::Serialize + for<'de> serde::Deserialize<'de> {}

// ── Drop helper ────────────────────────────────────────────────

pub(crate) unsafe fn drop_ptr<T>(ptr: *mut u8) {
    ptr.cast::<T>().drop_in_place();
}

// ── serde fn implementation for a concrete T ──────────────────

/// The `format` name of text component and resource fns ([`make_serde_fns_json`]). A snapshot
/// stores such bytes as a JSON value a person can read.
pub const SERDE_FORMAT_JSON: &str = "json";
/// The `format` name of binary component and resource fns ([`make_serde_fns`]): `postcard` 1.x,
/// whose wire format is stable across the 1.x line by its specification.
pub const SERDE_FORMAT_POSTCARD: &str = "postcard";
/// The `format` name of self-describing binary component and resource fns
/// ([`make_serde_fns_named`]): MessagePack with struct fields by name ([`crate::named`]) — the
/// binary bytes a later build still reads (ADR-025).
pub const SERDE_FORMAT_MSGPACK: &str = "msgpack";

/// What a payload's bytes are to the one who carries or reads them (ADR-025). A type with a plain
/// registration has fns of every kind ([`ComponentInfo::serde_as`]); a snapshot is written in the
/// kind its caller names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayloadKind {
    /// A JSON value: a text document carries it as a value a person reads.
    Text,
    /// Compact bytes without field names (`postcard`, or what a context-dependent pair writes):
    /// read only by the build that wrote them.
    Binary,
    /// Self-describing binary bytes ([`crate::named`]): the binary payload of a save.
    Named,
}

impl PayloadKind {
    /// The kind of the bytes a pair of fns with this `format` name writes. A name the core does
    /// not know is a context-dependent pair's own binary format.
    pub fn of(format: &str) -> Self {
        match format {
            SERDE_FORMAT_JSON => PayloadKind::Text,
            SERDE_FORMAT_MSGPACK => PayloadKind::Named,
            _ => PayloadKind::Binary,
        }
    }

    /// The name of the kind in an error message.
    pub fn name(self) -> &'static str {
        match self {
            PayloadKind::Text => SERDE_FORMAT_JSON,
            PayloadKind::Binary => "binary",
            PayloadKind::Named => SERDE_FORMAT_MSGPACK,
        }
    }
}

/// Reads a component payload written by the retired binary encoding (`bincode` 1.x): the format
/// of `Binary` component bytes in snapshots of wire version 3 and older. Kept only so such
/// documents still open; removed together with the dependency (engine TD-608, 2026-12-17).
pub type LegacyBincodeDeserializeFn = fn(&[u8]) -> DeserializeResult;

/// Move a deserialized `T` into an aligned byte buffer for writing into a Column. The value is
/// forgotten, not dropped: its heap parts are owned by the buffer's eventual column.
fn pack_component<T>(val: T) -> Vec<u8> {
    let size = std::mem::size_of::<T>();
    let mut buf = vec![0u8; size];
    if size > 0 {
        // SAFETY: `buf` holds exactly `size_of::<T>()` bytes; the value is moved bitwise and then
        // forgotten, so it is owned once.
        unsafe {
            std::ptr::copy_nonoverlapping(&val as *const T as *const u8, buf.as_mut_ptr(), size);
        }
    }
    std::mem::forget(val);
    buf
}

/// Creates `ComponentSerdeFns` for a type T implementing `Serializable`, in the compact binary
/// format (`postcard`).
pub fn make_serde_fns<T: Serializable>() -> ComponentSerdeFns {
    ComponentSerdeFns {
        serialize_fn: |ptr, _ctx| {
            // SAFETY: the caller guarantees the validity of ptr as *const T
            let val = unsafe { &*(ptr as *const T) };
            crate::binary::to_vec(val)
                .map_err(|e| ComponentSerdeError::SerializationFailed(e.to_string()))
        },
        deserialize_fn: |bytes, _ctx| {
            let val: T = crate::binary::from_bytes(bytes)
                .map_err(|e| ComponentSerdeError::DeserializationFailed(e.to_string()))?;
            Ok(pack_component(val))
        },
        format: SERDE_FORMAT_POSTCARD,
    }
}

/// Creates `ComponentSerdeFns` for a type T implementing `Serializable`
/// using `serde_json` (the text format of scene documents).
pub fn make_serde_fns_json<T: Serializable>() -> ComponentSerdeFns {
    ComponentSerdeFns {
        serialize_fn: |ptr, _ctx| {
            // SAFETY: the caller guarantees the validity of ptr as *const T
            let val = unsafe { &*(ptr as *const T) };
            crate::text::to_vec(val)
                .map_err(|e| ComponentSerdeError::SerializationFailed(e.to_string()))
        },
        deserialize_fn: |bytes, _ctx| {
            let val: T = serde_json::from_slice(bytes)
                .map_err(|e| ComponentSerdeError::DeserializationFailed(e.to_string()))?;
            Ok(pack_component(val))
        },
        format: SERDE_FORMAT_JSON,
    }
}

/// Creates `ComponentSerdeFns` for a type T implementing `Serializable` in the self-describing
/// binary format ([`crate::named`]): the binary payload of a save (ADR-025).
pub fn make_serde_fns_named<T: Serializable>() -> ComponentSerdeFns {
    ComponentSerdeFns {
        serialize_fn: |ptr, _ctx| {
            // SAFETY: the caller guarantees the validity of ptr as *const T
            let val = unsafe { &*(ptr as *const T) };
            crate::named::to_vec(val)
                .map_err(|e| ComponentSerdeError::SerializationFailed(e.to_string()))
        },
        deserialize_fn: |bytes, _ctx| {
            let val: T = crate::named::from_slice(bytes)
                .map_err(|e| ComponentSerdeError::DeserializationFailed(e.to_string()))?;
            Ok(pack_component(val))
        },
        format: SERDE_FORMAT_MSGPACK,
    }
}

/// The legacy reader of a `Serializable` type: its value as the retired `bincode` 1.x wrote it.
fn legacy_bincode_deserialize<T: Serializable>(bytes: &[u8]) -> DeserializeResult {
    let val: T = bincode::deserialize(bytes).map_err(|e| {
        ComponentSerdeError::DeserializationFailed(format!("legacy bincode payload: {e}"))
    })?;
    Ok(pack_component(val))
}

// ── JSON deep merge (RT-2) ─────────────────────────────────────

/// Deep-merge a PARTIAL JSON value tree into `base`: objects merge key-by-key
/// recursively; any non-object (numbers, strings, arrays, enum-variant
/// switches) overwrites the base value at that spot.
///
/// The canonical "partial component edit" semantics shared by every dynamic
/// writer of the serde tree (the editor's `edit_setComponent`, script
/// `set_component`, reflective UI bindings): read the whole component to JSON,
/// merge the partial, write the whole component back.
pub fn json_merge(base: &mut serde_json::Value, overlay: &serde_json::Value) {
    match (base, overlay) {
        (serde_json::Value::Object(base_map), serde_json::Value::Object(over_map)) => {
            for (k, v) in over_map {
                match base_map.get_mut(k) {
                    Some(slot) => json_merge(slot, v),
                    None => {
                        base_map.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (slot, over) => *slot = over.clone(),
    }
}

// ── ComponentRegistry ──────────────────────────────────────────

/// The component types a world knows: their ids, layouts, serde functions, hooks and required
/// components. Each world owns one.
pub struct ComponentRegistry {
    type_to_id: FxHashMap<TypeId, ComponentId>,
    /// Component metadata indexed by `ComponentId.0`. Ids are dense from 0 (allocated
    /// by `register`, one contiguous `push` per new type, never removed), so a `Vec`
    /// is the correct structure — O(1) indexed lookup, no hashing (§1.4: was an
    /// `FxHashMap<u32, _>`, a leftover from pre-CR-M1 arbitrary relation ids).
    by_id: Vec<ComponentInfo>,
    next_id: u32,
    /// Subscription bits per-ComponentId ([`FLAG_ON_ADD`]/[`FLAG_ON_INSERT`]/[`FLAG_ON_REPLACE`]/
    /// [`FLAG_ON_REMOVE`]/[`FLAG_TRACK_REMOVED`]) — index = `ComponentId.0` (ids are dense).
    /// Hot structural paths first check [`any_flags`](Self::any_flags)
    /// (a single bool), then the bit — no hashmap lookups.
    flags: Vec<u8>,
    /// The hooks themselves — only for components with non-zero flags.
    hooks: FxHashMap<u32, ComponentHooks>,
    /// Required components per cid (D2-4), as `(R's id, the write of its default)` - what every road that adds a
    /// component folds into the same archetype move (ADR-019).
    required_defaults: FxHashMap<u32, Vec<(ComponentId, RequiredDefaultFn)>>,
    /// Moves on every new requirement: a bundle resolved before it is resolved again (`BundleCache`).
    requires_generation: u64,
    any_flags: bool,
    /// Any component carries a [`MapEntitiesFn`] (E6) — the cheap gate of
    /// [`any_map_entities`](Self::any_map_entities).
    any_map_entities: bool,
}

impl ComponentRegistry {
    /// An empty registry. It does not run the `#[derive(Component)]` registrars; that is
    /// [`register_all_auto`](Self::register_all_auto).
    pub fn new() -> Self {
        Self {
            type_to_id: FxHashMap::default(),
            by_id: Vec::new(),
            next_id: 0,
            flags: Vec::new(),
            hooks: FxHashMap::default(),
            required_defaults: FxHashMap::default(),
            requires_generation: 0,
            any_flags: false,
            any_map_entities: false,
        }
    }

    /// Declare: component `C` requires `R` (D2-4, Bevy's
    /// `#[require(...)]` analog). When `C` APPEARS on an entity, a missing `R`
    /// is inserted as `R::default()` (an explicitly set value always wins).
    /// Called by the derive-macro registrar or manually
    /// ([`World::require_component`](crate::World::require_component)).
    ///
    /// Idempotent: declaring the same pair again changes nothing. A spawn whose bundle lacks `R` lands in the
    /// archetype WITH `R` and writes its default in the same row; an insert of `C` moves the row straight into the
    /// archetype with `R` (ADR-019).
    pub fn register_required<C: Component, R: Component + Default>(&mut self) {
        let cid = self.register::<C>();
        let rid = self.register::<R>();
        let defaults = self.required_defaults.entry(cid.0).or_default();
        if defaults.iter().any(|(id, _)| *id == rid) {
            return;
        }
        defaults.push((rid, write_required_default::<R>));
        self.requires_generation += 1;
        let idx = cid.0 as usize;
        if self.flags.len() <= idx {
            self.flags.resize(idx + 1, 0);
        }
        self.flags[idx] |= FLAG_REQUIRES;
    }

    /// The requirements of `cid` as the spawn folds them (ADR-019); `None` - it requires nothing.
    #[inline]
    pub(crate) fn required_defaults(&self, cid: ComponentId) -> Option<&[(ComponentId, RequiredDefaultFn)]> {
        self.required_defaults.get(&cid.0).map(|v| v.as_slice())
    }

    /// Moves on every new requirement - the staleness mark of a resolved bundle.
    #[inline]
    pub(crate) fn requires_generation(&self) -> u64 {
        self.requires_generation
    }


    // ── Hooks (W3-1) ───────────────────────────────────────────

    /// Whether the world has at least one composition subscriber (fast-path gate).
    #[inline]
    pub(crate) fn any_flags(&self) -> bool {
        self.any_flags
    }

    /// The component's subscription bits (0 — no subscribers).
    #[inline]
    pub(crate) fn flags(&self, cid: ComponentId) -> u8 {
        self.flags.get(cid.0 as usize).copied().unwrap_or(0)
    }

    pub(crate) fn set_flag(&mut self, cid: ComponentId, flag: u8) {
        let idx = cid.0 as usize;
        if self.flags.len() <= idx {
            self.flags.resize(idx + 1, 0);
        }
        self.flags[idx] |= flag;
        self.any_flags = true;
    }

    #[inline]
    pub(crate) fn hooks(&self, cid: ComponentId) -> Option<&ComponentHooks> {
        self.hooks.get(&cid.0)
    }

    pub(crate) fn hooks_mut(&mut self, cid: ComponentId) -> &mut ComponentHooks {
        self.hooks.entry(cid.0).or_default()
    }

    /// Registers all components declared via `#[derive(Component)]`.
    /// Called once at World creation.
    ///
    /// Works via `linkme::distributed_slice` — the linker collects
    /// the static registrars from every crate that uses the macro.
    pub fn register_all_auto(&mut self) {
        for registrar in COMPONENT_REGISTRARS {
            registrar(self);
        }
    }

    /// Register a component without serialization.
    pub fn register<T: Component>(&mut self) -> ComponentId {
        let type_id = TypeId::of::<T>();
        if let Some(&id) = self.type_to_id.get(&type_id) {
            return id;
        }
        let id = ComponentId(self.next_id);
        self.next_id += 1;
        // Dense push: id.0 == the current length, so `by_id[id.0]` is this entry.
        debug_assert_eq!(self.by_id.len(), id.0 as usize, "component ids must stay dense");
        self.by_id.push(ComponentInfo {
            id,
            name: std::any::type_name::<T>(),
            type_id,
            size: std::mem::size_of::<T>(),
            align: std::mem::align_of::<T>(),
            drop_fn: drop_ptr::<T>,
            needs_drop: std::mem::needs_drop::<T>(),
            serde: None,
            serde_alt: [None, None],
            map_entities: None,
            legacy_bincode: None,
        });
        self.type_to_id.insert(type_id, id);
        // Register the required components (`#[require]`) EXACTLY ONCE — here, on the type's first
        // registration (a re-entrant `register::<T>` from `register_required` returns early, since T is already
        // in `type_to_id`). Platform-independent: works even without a distributed-slice (wasm — TD-25).
        T::register_requires(self);
        id
    }

    /// Register a component with serialization support.
    ///
    /// If the component is already registered — only adds the serde functions,
    /// the ID and layout do not change.
    pub fn register_serde<T: Serializable>(&mut self) -> ComponentId {
        let id = self.register::<T>();
        if let Some(info) = self.by_id.get_mut(id.0 as usize) {
            if info.serde.is_none() {
                info.serde = Some(make_serde_fns::<T>());
                info.serde_alt = [Some(make_serde_fns_json::<T>()), Some(make_serde_fns_named::<T>())];
                info.legacy_bincode = Some(legacy_bincode_deserialize::<T>);
            }
        }
        id
    }

    /// Register a component with **context-dependent** serde functions (TD-44): a component with
    /// an external reference (an asset Handle, an Entity reference) is (de)serialized via [`SerdeContext`],
    /// which is provided by `WorldSerializer::*_with` / `PrefabLoader`. Unlike [`register_serde`](Self::register_serde), it **always
    /// replaces** the serde functions (context-dependent ones take priority over the default postcard/json). The resolver itself lives in
    /// the engine/editor — the core stays asset-agnostic.
    pub fn register_serde_with<T: Component>(&mut self, fns: ComponentSerdeFns) -> ComponentId {
        let id = self.register::<T>();
        if let Some(info) = self.by_id.get_mut(id.0 as usize) {
            info.serde = Some(fns);
            info.serde_alt = [None, None];
            info.legacy_bincode = None;
        }
        id
    }

    /// Set the component's [`MapEntitiesFn`] (E6). The component must already be
    /// registered (`id` from `get_or_register`).
    pub(crate) fn set_map_entities(&mut self, id: ComponentId, f: MapEntitiesFn) {
        if let Some(info) = self.by_id.get_mut(id.0 as usize) {
            info.map_entities = Some(f);
            self.any_map_entities = true;
        }
    }

    /// Does ANY registered component hold remappable `Entity` references (E6)?
    ///
    /// The cheap gate for a caller whose only alternative is sweeping every entity of the world to
    /// repair references — the editor's structural undo, which brings a deleted object back under a
    /// NEW handle and must point everything that referenced it at the new one. Most worlds register
    /// nothing of the kind, and this lets them skip the sweep instead of walking the whole world to
    /// discover there was nothing to do. The same shape as `any_flags`: one bool
    /// raised at registration.
    #[inline]
    pub fn any_map_entities(&self) -> bool {
        self.any_map_entities
    }

    /// Register a component with serialization support (JSON format).
    ///
    /// If the component is already registered — only adds the serde functions,
    /// the ID and layout do not change.
    pub fn register_serde_json<T: Serializable>(&mut self) -> ComponentId {
        let id = self.register::<T>();
        if let Some(info) = self.by_id.get_mut(id.0 as usize) {
            if info.serde.is_none() {
                info.serde = Some(make_serde_fns_json::<T>());
                info.serde_alt = [Some(make_serde_fns::<T>()), Some(make_serde_fns_named::<T>())];
                info.legacy_bincode = Some(legacy_bincode_deserialize::<T>);
            }
        }
        id
    }

    /// The id of `T`, or `None` if `T` is not registered. Never registers.
    pub fn get_id<T: Component>(&self) -> Option<ComponentId> {
        self.type_to_id.get(&TypeId::of::<T>()).copied()
    }

    /// Get a ComponentId by TypeId (for dynamic queries).
    pub fn get_id_by_type(&self, type_id: &TypeId) -> Option<ComponentId> {
        self.type_to_id.get(type_id).copied()
    }

    /// The id of `T`, registering it first if needed. The same as [`register`](Self::register).
    pub fn get_or_register<T: Component>(&mut self) -> ComponentId {
        self.register::<T>()
    }

    /// What the registry knows about the component with this id, or `None` if no type has it.
    pub fn get_info(&self, id: ComponentId) -> Option<&ComponentInfo> {
        self.by_id.get(id.0 as usize)
    }

    /// RT-2: resolve a component by name — the full `type_name`, or its
    /// unambiguous last `::`-segment (`"UiText"` for `"apex_ui::text::UiText"`).
    /// The shared resolver of every dynamic consumer (scripting
    /// `get_component`/`set_component`, reflective bindings). Errors are
    /// human-readable strings (§0.2a: unknown and AMBIGUOUS names refuse
    /// loudly instead of guessing).
    pub fn find_by_name(&self, name: &str) -> Result<&ComponentInfo, String> {
        if let Some(info) = self.by_id.iter().find(|i| i.name == name) {
            return Ok(info);
        }
        let mut found: Option<&ComponentInfo> = None;
        for info in &self.by_id {
            if info.name.rsplit("::").next() == Some(name) {
                if let Some(prev) = found {
                    return Err(format!(
                        "component name '{}' is ambiguous ('{}' vs '{}') — use the full type name",
                        name, prev.name, info.name
                    ));
                }
                found = Some(info);
            }
        }
        found.ok_or_else(|| format!("component '{}' is not registered", name))
    }

    /// Iterate over all registered components.
    pub fn iter(&self) -> impl Iterator<Item = &ComponentInfo> {
        self.by_id.iter()
    }

    /// Only components that have serde functions.
    pub fn iter_serializable(&self) -> impl Iterator<Item = &ComponentInfo> {
        self.by_id.iter().filter(|info| info.serde.is_some())
    }

    /// The number of registered component types.
    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    /// Whether no component type is registered.
    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }
}

impl Default for ComponentRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TD-25: `#[require]` works **without** the `linkme` distributed-slice (the wasm path). Registering
    /// a component **lazily** (a bare `register::<T>()`, as a first spawn would on wasm where no startup
    /// registrar runs) must register its required components too — driven by `Component::register_requires`
    /// from inside `register`, not by the registrar. Proven here at registry level (platform-independent).
    #[test]
    fn lazy_register_applies_required_components_without_linkme() {
        #[derive(Default)]
        struct Req;
        impl Component for Req {}

        struct Host; // emulates a `#[derive(Component)] #[require(Req)]` type
        impl Component for Host {
            fn register_requires(reg: &mut ComponentRegistry) {
                reg.register_required::<Host, Req>();
            }
        }

        // Bare registry — NO `register_all_auto` / distributed-slice (exactly the wasm situation).
        let mut reg = ComponentRegistry::new();
        let host_id = reg.register::<Host>(); // lazy first-use registration

        // The require fired from inside `register`: Host has its requirement, and Req is registered.
        assert!(
            reg.required_defaults(host_id).is_some_and(|r| r.len() == 1),
            "register::<Host> must register its #[require] (Req) via Component::register_requires"
        );
        assert!(
            reg.type_to_id.contains_key(&TypeId::of::<Req>()),
            "the required component Req must be registered transitively"
        );

        // Idempotent: re-registering Host does NOT duplicate the requirement.
        reg.register::<Host>();
        assert_eq!(reg.required_defaults(host_id).map(|r| r.len()), Some(1), "no duplicate require on re-register");
    }

    /// **The probe bit travels through the trait object** (ADR-014) — the only thing the core
    /// promises about it. A context that resolves nothing stays not-probing however it is asked
    /// (that is what makes the default safe for every component that ignores the context), and a
    /// context that DOES resolve is both readable and restorable through `&mut dyn SerdeContext`,
    /// which is the only form a probe ever holds one in.
    #[test]
    fn the_probe_bit_is_readable_and_restorable_through_the_trait_object() {
        #[derive(Default)]
        struct Resolving {
            probing: bool,
        }
        impl SerdeContext for Resolving {
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
            fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
                self
            }
            fn probing(&self) -> bool {
                self.probing
            }
            fn set_probing(&mut self, on: bool) -> bool {
                std::mem::replace(&mut self.probing, on)
            }
        }

        let mut plain = NoContext;
        let plain: &mut dyn SerdeContext = &mut plain;
        assert!(!plain.probing(), "a context with nothing to resolve is never probing");
        assert!(!plain.set_probing(true), "…and says so when asked to become one");
        assert!(!plain.probing(), "…and does not become one");

        let mut ctx = Resolving::default();
        let ctx: &mut dyn SerdeContext = &mut ctx;
        assert!(!ctx.probing(), "a fresh resolving context reads the document");
        let was = ctx.set_probing(true);
        assert!(!was, "set_probing hands back what it replaced");
        assert!(ctx.probing(), "the probe is visible to the resolver through the trait object");
        assert!(ctx.set_probing(was), "…and restoring returns the probe's own mode");
        assert!(!ctx.probing(), "the caller's mode is what is left behind");
    }
}
