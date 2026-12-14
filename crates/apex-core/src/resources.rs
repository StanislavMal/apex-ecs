use rustc_hash::FxHashMap;
/// Resources — the world's global singletons.
use std::any::{Any, TypeId};
use std::cell::UnsafeCell;

use crate::archetype::TickCell;
use crate::component::{Tick, SERDE_FORMAT_JSON, SERDE_FORMAT_MSGPACK, SERDE_FORMAT_POSTCARD};

/// A resource slot: the value behind `UnsafeCell` so `get_raw_parts` can hand
/// out a `*mut T` whose provenance is the cell's interior — writing through it
/// is legal — rather than laundering a `*mut` out of a shared `&T`, which is UB
/// (A3). The scheduler serializes mutable access per resource via
/// `AccessDescriptor`, so the interior mutation never actually aliases.
///
/// `ticks` are the resource's add and change ticks (RT-1, same discipline as component
/// columns): see [`ResourceTicks`].
struct ResourceCell {
    value: UnsafeCell<Box<dyn Any + Send + Sync>>,
    /// The resource's type name, for diagnostics that only hold its `TypeId`.
    type_name: &'static str,
    ticks: ResourceTicks,
}

/// The change-detection ticks of one resource.
///
/// `added` is stamped when the resource is inserted into a world that does not hold one of its
/// type; inserting over a present value replaces it and keeps `added` (a replacement is a change,
/// not an addition - the rule of components). `changed` is stamped on every insert, on `&mut`
/// acquisition through [`Resources::get_mut`], and lazily on `ResMut::deref_mut`. Read via
/// [`Resources::changed_tick`] / `World::resource_changed_tick`, or as `Res::is_changed` /
/// `Res::is_added` against a system's own window.
pub(crate) struct ResourceTicks {
    pub(crate) added: TickCell,
    pub(crate) changed: TickCell,
}

// SAFETY: the inner value is `Send + Sync`; concurrent access is serialized by
// the scheduler's AccessDescriptor discipline (two systems mutating the same
// resource never share a stage), so exposing `Sync` is sound. The tick cell
// follows the same discipline as component-column ticks.
unsafe impl Sync for ResourceCell {}

/// E7: serialize/deserialize fns for a resource type registered for snapshots.
#[derive(Clone)]
pub struct ResourceSerdeFns {
    /// The resource's type name, as `std::any::type_name` gives it: the key of a snapshot entry.
    pub type_name: &'static str,
    /// [`SERDE_FORMAT_JSON`] or [`SERDE_FORMAT_POSTCARD`] — the format the registration named:
    /// what `serialize` writes and `deserialize` reads.
    pub format: &'static str,
    /// Serialize the resource if it is currently present.
    pub serialize: fn(&Resources) -> Option<Result<Vec<u8>, String>>,
    /// Deserialize bytes and insert the resource (stamping `tick` — a restore
    /// IS a change for change-detection consumers, RT-1).
    pub deserialize: fn(&mut Resources, &[u8], Tick) -> Result<(), String>,
    /// Reader of the retired `bincode` payload: every resource of wire v3 and older was written
    /// so, whatever the type's registration today. Removed with engine TD-608 (2026-12-17).
    pub legacy_bincode: fn(&mut Resources, &[u8], Tick) -> Result<(), String>,
    /// The same resource in the OTHER formats (ADR-024, ADR-025): both registrations fill both,
    /// because every format comes from the type's one `serde` implementation.
    pub others: [Option<ResourceCodec>; 2],
}

/// One format's pair of resource fns — see [`ResourceSerdeFns::others`].
#[derive(Clone, Copy)]
pub struct ResourceCodec {
    /// [`SERDE_FORMAT_JSON`], [`SERDE_FORMAT_POSTCARD`] or [`SERDE_FORMAT_MSGPACK`].
    pub format: &'static str,
    /// Serialize the resource in this format if it is currently present.
    pub serialize: fn(&Resources) -> Option<Result<Vec<u8>, String>>,
    /// Deserialize bytes of this format and insert the resource, stamping `tick`.
    pub deserialize: fn(&mut Resources, &[u8], Tick) -> Result<(), String>,
}

impl ResourceSerdeFns {
    /// The pair that writes and reads `format`: the registration's own or one of the others.
    fn codec(&self, format: &str) -> Option<ResourceCodec> {
        if self.format == format {
            Some(ResourceCodec { format: self.format, serialize: self.serialize, deserialize: self.deserialize })
        } else {
            self.others.iter().flatten().find(|c| c.format == format).copied()
        }
    }

    /// The fns of a plain registration: `json` names the registered format, the other two formats
    /// of the type's `serde` implementation ride along.
    fn plain<R: serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static>(json: bool) -> Self {
        let text = ResourceCodec {
            format: SERDE_FORMAT_JSON,
            serialize: ser_resource_json::<R>,
            deserialize: de_resource_json::<R>,
        };
        let binary = ResourceCodec {
            format: SERDE_FORMAT_POSTCARD,
            serialize: ser_resource::<R>,
            deserialize: de_resource::<R>,
        };
        let named = ResourceCodec {
            format: SERDE_FORMAT_MSGPACK,
            serialize: ser_resource_named::<R>,
            deserialize: de_resource_named::<R>,
        };
        let (own, other) = if json { (text, binary) } else { (binary, text) };
        ResourceSerdeFns {
            type_name: std::any::type_name::<R>(),
            format: own.format,
            serialize: own.serialize,
            deserialize: own.deserialize,
            legacy_bincode: de_resource_legacy_bincode::<R>,
            others: [Some(other), Some(named)],
        }
    }
}

/// One registered, present resource as the snapshot takes it.
#[derive(Clone, Debug)]
pub struct SerializedResource {
    /// The resource's type name, as `std::any::type_name` gives it.
    pub type_name: String,
    /// [`SERDE_FORMAT_JSON`], [`SERDE_FORMAT_POSTCARD`] or [`SERDE_FORMAT_MSGPACK`].
    pub format: &'static str,
    /// The serialized value.
    pub data: Vec<u8>,
}

/// RT-2: name-addressed JSON view of a resource for dynamic consumers (the
/// inspector class of tools, reflective UI bindings, scripting). The same
/// serde-tree idea as `ComponentSerdeFns` in its JSON flavor, read-only:
/// resources are SOURCES for reflective consumers; writes stay typed.
#[derive(Clone)]
pub struct ResourceReflectFns {
    /// The resource's type name, as `std::any::type_name` gives it.
    pub type_name: &'static str,
    /// The resource's `TypeId`.
    pub type_id: TypeId,
    /// Serialize the resource to a JSON tree if it is currently present.
    pub to_json: fn(&Resources) -> Option<Result<serde_json::Value, String>>,
}

fn ser_resource<R: serde::Serialize + Send + Sync + 'static>(
    res: &Resources,
) -> Option<Result<Vec<u8>, String>> {
    res.try_get::<R>().map(|r| crate::binary::to_vec(r).map_err(|e| e.to_string()))
}
fn de_resource<R: serde::de::DeserializeOwned + Send + Sync + 'static>(
    res: &mut Resources,
    bytes: &[u8],
    tick: Tick,
) -> Result<(), String> {
    let r: R = crate::binary::from_bytes(bytes).map_err(|e| e.to_string())?;
    res.insert(r, tick);
    Ok(())
}
fn ser_resource_json<R: serde::Serialize + Send + Sync + 'static>(
    res: &Resources,
) -> Option<Result<Vec<u8>, String>> {
    res.try_get::<R>().map(|r| crate::text::to_vec(r).map_err(|e| e.to_string()))
}
fn de_resource_json<R: serde::de::DeserializeOwned + Send + Sync + 'static>(
    res: &mut Resources,
    bytes: &[u8],
    tick: Tick,
) -> Result<(), String> {
    let r: R = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    res.insert(r, tick);
    Ok(())
}
fn ser_resource_named<R: serde::Serialize + Send + Sync + 'static>(
    res: &Resources,
) -> Option<Result<Vec<u8>, String>> {
    res.try_get::<R>().map(|r| crate::named::to_vec(r).map_err(|e| e.to_string()))
}
fn de_resource_named<R: serde::de::DeserializeOwned + Send + Sync + 'static>(
    res: &mut Resources,
    bytes: &[u8],
    tick: Tick,
) -> Result<(), String> {
    let r: R = crate::named::from_slice(bytes).map_err(|e| e.to_string())?;
    res.insert(r, tick);
    Ok(())
}
fn de_resource_legacy_bincode<R: serde::de::DeserializeOwned + Send + Sync + 'static>(
    res: &mut Resources,
    bytes: &[u8],
    tick: Tick,
) -> Result<(), String> {
    let r: R = bincode::deserialize(bytes).map_err(|e| format!("legacy bincode payload: {e}"))?;
    res.insert(r, tick);
    Ok(())
}
fn reflect_resource<R: serde::Serialize + Send + Sync + 'static>(
    res: &Resources,
) -> Option<Result<serde_json::Value, String>> {
    res.try_get::<R>()
        .map(|r| serde_json::to_value(r).map_err(|e| e.to_string()))
}

/// The resource store: at most one value per type, each with its add and change ticks, plus the
/// registrations that let a resource type be snapshotted or read as JSON by name.
///
/// A [`World`](crate::World) keeps one; a program reaches its resources through the world's
/// methods and the `Res`/`ResMut` system parameters rather than through this type.
pub struct Resources {
    data: FxHashMap<TypeId, ResourceCell>,
    /// E7: resource types opted into snapshots (`register_serde`).
    serde: FxHashMap<TypeId, ResourceSerdeFns>,
    /// RT-2: resource types opted into the name-addressed JSON view.
    reflect: FxHashMap<TypeId, ResourceReflectFns>,
}

impl Resources {
    /// An empty store with no registrations.
    pub(crate) fn new() -> Self {
        Self {
            data: FxHashMap::default(),
            serde: FxHashMap::default(),
            reflect: FxHashMap::default(),
        }
    }

    /// E7: opt a resource type into snapshots in the binary format (`postcard`). Present resources
    /// of this type are then included by [`snapshot_serde`](Self::snapshot_serde) and restored by
    /// [`restore_serde`](Self::restore_serde). A resource that rides a text document a person
    /// reads (a scene) registers with [`register_serde_json`](Self::register_serde_json) instead.
    pub fn register_serde<R: serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static>(
        &mut self,
    ) {
        self.serde.insert(TypeId::of::<R>(), ResourceSerdeFns::plain::<R>(false));
    }

    /// E7: opt a resource type into snapshots as a JSON value — the resource counterpart of
    /// `register_component_serde_json`, for resources that live in text documents.
    pub fn register_serde_json<
        R: serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static,
    >(
        &mut self,
    ) {
        self.serde.insert(TypeId::of::<R>(), ResourceSerdeFns::plain::<R>(true));
    }

    /// RT-2: opt a resource type into the name-addressed JSON view (read-only
    /// reflection for dynamic consumers). Independent of the snapshot registry:
    /// a resource may be reflectable without being snapshot-persisted.
    pub fn register_reflect<R: serde::Serialize + Send + Sync + 'static>(&mut self) {
        self.reflect.insert(
            TypeId::of::<R>(),
            ResourceReflectFns {
                type_name: std::any::type_name::<R>(),
                type_id: TypeId::of::<R>(),
                to_json: reflect_resource::<R>,
            },
        );
    }

    /// RT-2: resolve a registered reflectable resource by name — the full
    /// `type_name`, or its unambiguous last `::`-segment (`"Inventory"` for
    /// `"game::items::Inventory"`). `None` when unknown OR ambiguous (two
    /// registered resources sharing a short name must be addressed fully).
    pub fn reflect_by_name(&self, name: &str) -> Option<&ResourceReflectFns> {
        if let Some(fns) = self.reflect.values().find(|f| f.type_name == name) {
            return Some(fns);
        }
        let mut found: Option<&ResourceReflectFns> = None;
        for fns in self.reflect.values() {
            if fns.type_name.rsplit("::").next() == Some(name) {
                if found.is_some() {
                    return None; // ambiguous short name
                }
                found = Some(fns);
            }
        }
        found
    }

    /// E7: every registered resource that is present, serialized. A resource whose serializer
    /// fails is an error naming it, not a silent absence from the document (§0.2a).
    pub fn snapshot_serde(&self) -> Result<Vec<SerializedResource>, String> {
        self.snapshot_serde_as(None)
    }

    /// [`snapshot_serde`](Self::snapshot_serde) with the format chosen by the caller (ADR-024):
    /// `None` — each resource as registered; `Some(format)` — every resource in that format. A
    /// resource whose registration cannot write it is an error naming it.
    pub fn snapshot_serde_as(&self, format: Option<&str>) -> Result<Vec<SerializedResource>, String> {
        let mut out = Vec::new();
        for fns in self.serde.values() {
            let codec = fns.codec(format.unwrap_or(fns.format)).ok_or_else(|| {
                format!(
                    "resource `{}` cannot be written as {}: its registration gives only {}",
                    fns.type_name,
                    format.unwrap_or(fns.format),
                    fns.format
                )
            })?;
            if let Some(bytes) = (codec.serialize)(self) {
                let data = bytes.map_err(|e| format!("resource `{}` serialize failed: {e}", fns.type_name))?;
                out.push(SerializedResource {
                    type_name: fns.type_name.to_string(),
                    format: codec.format,
                    data,
                });
            }
        }
        // Registration lives in a hash map: sort so a document's bytes do not depend on hash order.
        out.sort_by(|a, b| a.type_name.cmp(&b.type_name));
        Ok(out)
    }

    /// E7: deserialize+insert a resource by `type_name`, stamping `tick` as its
    /// change tick (a restore is a change, RT-1). `format` is what the bytes were written as: it
    /// is read by the registration's fns of that format, whichever format the registration named
    /// (ADR-024). A payload in a format the type has no reader for is an error naming both, not a
    /// parse failure of the wrong reader. `Ok(false)` if that type_name was never registered
    /// (unknown resource — caller may warn).
    pub fn restore_serde(
        &mut self,
        type_name: &str,
        format: &str,
        bytes: &[u8],
        tick: Tick,
    ) -> Result<bool, String> {
        let fns = self.serde.values().find(|f| f.type_name == type_name).cloned();
        match fns {
            Some(f) => {
                let codec = f.codec(format).ok_or_else(|| {
                    format!("the payload is {format}, the type is registered as {}", f.format)
                })?;
                (codec.deserialize)(self, bytes, tick)?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// E7: [`restore_serde`](Self::restore_serde) for a payload in the retired `bincode` encoding
    /// (every resource of wire v3 and older), whatever the type's registration today.
    pub fn restore_serde_legacy_bincode(
        &mut self,
        type_name: &str,
        bytes: &[u8],
        tick: Tick,
    ) -> Result<bool, String> {
        let fns = self.serde.values().find(|f| f.type_name == type_name).cloned();
        match fns {
            Some(f) => {
                (f.legacy_bincode)(self, bytes, tick)?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Insert a resource, stamping `tick` as its change tick (RT-1). Into a world that holds no
    /// `T` the resource is also added at `tick`; over a present `T` the old value is dropped and
    /// the add tick stays - a replacement is a change, not an addition.
    pub fn insert<T: Send + Sync + 'static>(&mut self, value: T, tick: Tick) {
        match self.data.entry(TypeId::of::<T>()) {
            std::collections::hash_map::Entry::Occupied(mut slot) => {
                let cell = slot.get_mut();
                *cell.value.get_mut() = Box::new(value);
                *cell.ticks.changed.get_mut() = tick;
            }
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(ResourceCell {
                    value: UnsafeCell::new(Box::new(value)),
                    type_name: std::any::type_name::<T>(),
                    ticks: ResourceTicks { added: TickCell::new(tick), changed: TickCell::new(tick) },
                });
            }
        }
    }

    /// The resource of type `T`.
    ///
    /// # Panics
    ///
    /// If no `T` is present; [`try_get`](Self::try_get) returns `None` instead.
    #[track_caller]
    pub fn get<T: Send + Sync + 'static>(&self) -> &T {
        self.try_get::<T>().unwrap_or_else(|| {
            panic!(
                "Resource `{}` not found. Did you forget insert_resource()?",
                std::any::type_name::<T>()
            )
        })
    }

    /// Exclusive access, stamping `tick` (acquisition through `&mut self` is
    /// presumed a write — the precise lazy path is `ResMut::deref_mut`).
    #[track_caller]
    pub fn get_mut<T: Send + Sync + 'static>(&mut self, tick: Tick) -> &mut T {
        self.try_get_mut::<T>(tick).unwrap_or_else(|| {
            panic!(
                "Resource `{}` not found. Did you forget insert_resource()?",
                std::any::type_name::<T>()
            )
        })
    }

    /// The resource of type `T`, or `None` if none is present.
    pub fn try_get<T: Send + Sync + 'static>(&self) -> Option<&T> {
        let cell = self.data.get(&TypeId::of::<T>())?;
        // SAFETY: shared read of the cell interior; the scheduler guarantees no
        // concurrent mutable access to this resource.
        unsafe { (*cell.value.get()).downcast_ref::<T>() }
    }

    /// See [`get_mut`](Self::get_mut) for the stamping contract.
    pub fn try_get_mut<T: Send + Sync + 'static>(&mut self, tick: Tick) -> Option<&mut T> {
        // `&mut self` — exclusive; take the interior mutably without unsafe.
        let cell = self.data.get_mut(&TypeId::of::<T>())?;
        let r = cell.value.get_mut().downcast_mut::<T>();
        if r.is_some() {
            *cell.ticks.changed.get_mut() = tick;
        }
        r
    }

    /// The resource's change tick (RT-1); `None` when absent.
    pub fn changed_tick<T: Send + Sync + 'static>(&self) -> Option<Tick> {
        self.changed_tick_by_type(&TypeId::of::<T>())
    }

    /// [`changed_tick`](Self::changed_tick) by `TypeId` (dynamic consumers).
    pub fn changed_tick_by_type(&self, type_id: &TypeId) -> Option<Tick> {
        self.data.get(type_id).map(|cell| cell.ticks.changed.get())
    }

    /// The tick at which the resource was added to the world - inserted while none of its type
    /// was present; `None` when absent.
    pub fn added_tick<T: Send + Sync + 'static>(&self) -> Option<Tick> {
        self.data.get(&TypeId::of::<T>()).map(|cell| cell.ticks.added.get())
    }

    /// The resource with its add and change ticks, for a `Res` that answers `is_changed` /
    /// `is_added`.
    pub(crate) fn get_with_ticks<T: Send + Sync + 'static>(&self) -> Option<(&T, Tick, Tick)> {
        let cell = self.data.get(&TypeId::of::<T>())?;
        // SAFETY: shared read of the cell interior; the scheduler guarantees no
        // concurrent mutable access to this resource.
        let value = unsafe { (*cell.value.get()).downcast_ref::<T>() }?;
        Some((value, cell.ticks.added.get(), cell.ticks.changed.get()))
    }

    /// Get raw parts of a resource: value pointer + its tick cells.
    ///
    /// Used by `SystemContext::resource_mut` for parallel access; the change cell
    /// lets `ResMut` stamp lazily on `deref_mut` (A13 discipline).
    ///
    /// # Safety
    /// The calling code must guarantee that only one system holds mutable access
    /// to T at any given time. The scheduler ensures this via `AccessDescriptor`.
    pub(crate) fn get_raw_parts<T: Send + Sync + 'static>(
        &self,
    ) -> Option<(*mut T, *const ResourceTicks)> {
        let cell = self.data.get(&TypeId::of::<T>())?;
        // SAFETY: the `*mut` provenance is the UnsafeCell interior (via `get()`),
        // so writing through it is legal (A3). The scheduler guarantees exclusive
        // access to this resource while the pointer is live.
        let boxed: &mut Box<dyn Any + Send + Sync> = unsafe { &mut *cell.value.get() };
        boxed
            .downcast_mut::<T>()
            .map(|r| (r as *mut T, &cell.ticks as *const ResourceTicks))
    }

    /// Take the resource of type `T` out of the store; `None` if none is present.
    ///
    /// The type's snapshot and reflection registrations stay.
    pub fn remove<T: Send + Sync + 'static>(&mut self) -> Option<T> {
        self.data
            .remove(&TypeId::of::<T>())
            .and_then(|cell| cell.value.into_inner().downcast::<T>().ok().map(|b| *b))
    }

    /// Whether a resource of type `T` is present.
    #[inline]
    pub fn contains<T: Send + Sync + 'static>(&self) -> bool {
        self.data.contains_key(&TypeId::of::<T>())
    }

    /// The type of every present resource, with its name.
    pub fn type_names(&self) -> impl Iterator<Item = (TypeId, &'static str)> + '_ {
        self.data.iter().map(|(id, cell)| (*id, cell.type_name))
    }

    /// The number of present resources.
    pub fn len(&self) -> usize {
        self.data.len()
    }
    /// Whether no resource is present.
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Clamp stale resource change ticks against the `MAX_CHANGE_AGE` window
    /// (mirrors the column-tick clamp in `World::check_change_ticks`).
    pub(crate) fn check_change_ticks(&mut self, current: Tick) {
        for cell in self.data.values_mut() {
            cell.ticks.added.get_mut().check_against(current);
            cell.ticks.changed.get_mut().check_against(current);
        }
    }
}

impl Default for Resources {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Gravity(f32);
    struct Score(u32);

    #[test]
    fn insert_get() {
        let mut map = Resources::new();
        map.insert(Gravity(9.8), Tick(1));
        assert_eq!(map.get::<Gravity>().0, 9.8);
    }

    #[test]
    fn get_mut() {
        let mut map = Resources::new();
        map.insert(Score(0), Tick(1));
        map.get_mut::<Score>(Tick(2)).0 += 10;
        assert_eq!(map.get::<Score>().0, 10);
    }

    #[test]
    fn try_get_missing() {
        let map = Resources::new();
        assert!(map.try_get::<Gravity>().is_none());
    }

    #[test]
    fn remove() {
        let mut map = Resources::new();
        map.insert(Score(42), Tick(1));
        assert!(map.contains::<Score>());
        map.remove::<Score>();
        assert!(!map.contains::<Score>());
    }

    #[test]
    fn get_raw_parts() {
        let mut map = Resources::new();
        map.insert(Score(10), Tick(1));
        let (ptr, tick) = map.get_raw_parts::<Score>().unwrap();
        // SAFETY: the test is the sole owner
        unsafe {
            (*ptr).0 = 99;
            (*tick).changed.set(Tick(7));
        }
        assert_eq!(map.get::<Score>().0, 99);
        assert_eq!(map.changed_tick::<Score>(), Some(Tick(7)));
    }

    #[test]
    #[should_panic(expected = "not found")]
    fn get_panics_if_missing() {
        let map = Resources::new();
        let _ = map.get::<Gravity>();
    }

    // ── RT-1: change ticks ────────────────────────────────────

    #[test]
    fn insert_stamps_tick() {
        let mut map = Resources::new();
        map.insert(Score(1), Tick(5));
        assert_eq!(map.changed_tick::<Score>(), Some(Tick(5)));
        assert_eq!(map.changed_tick::<Gravity>(), None);
    }

    #[test]
    fn get_mut_stamps_tick_only_when_present() {
        let mut map = Resources::new();
        map.insert(Score(1), Tick(1));
        let _ = map.try_get_mut::<Score>(Tick(9));
        assert_eq!(map.changed_tick::<Score>(), Some(Tick(9)));
        // A missing resource must not materialize a phantom tick.
        assert!(map.try_get_mut::<Gravity>(Tick(9)).is_none());
        assert_eq!(map.changed_tick::<Gravity>(), None);
    }

    #[test]
    fn insert_over_a_present_value_keeps_the_add_tick() {
        let mut map = Resources::new();
        map.insert(Score(1), Tick(2));
        assert_eq!(map.added_tick::<Score>(), Some(Tick(2)));
        map.insert(Score(5), Tick(6));
        assert_eq!(map.get::<Score>().0, 5);
        assert_eq!(map.changed_tick::<Score>(), Some(Tick(6)), "a replacement is a change");
        assert_eq!(map.added_tick::<Score>(), Some(Tick(2)), "and not an addition");
        map.remove::<Score>();
        map.insert(Score(7), Tick(9));
        assert_eq!(map.added_tick::<Score>(), Some(Tick(9)), "after a removal it is added again");
    }

    #[test]
    fn shared_read_does_not_stamp() {
        let mut map = Resources::new();
        map.insert(Score(1), Tick(3));
        let _ = map.get::<Score>();
        let _ = map.try_get::<Score>();
        assert_eq!(map.changed_tick::<Score>(), Some(Tick(3)));
    }

    // ── RT-2: JSON reflection ─────────────────────────────────

    #[derive(serde::Serialize)]
    struct Inventory {
        items: Vec<String>,
    }

    #[test]
    fn reflect_by_full_and_short_name() {
        let mut map = Resources::new();
        map.register_reflect::<Inventory>();
        map.insert(
            Inventory { items: vec!["sword".into()] },
            Tick(1),
        );
        let full = std::any::type_name::<Inventory>();
        for name in [full, "Inventory"] {
            let fns = map.reflect_by_name(name).expect("resolved");
            let value = (fns.to_json)(&map).expect("present").expect("serialized");
            assert_eq!(value.pointer("/items/0").and_then(|v| v.as_str()), Some("sword"));
        }
        assert!(map.reflect_by_name("NoSuch").is_none());
    }

    #[test]
    fn reflect_absent_resource_is_none() {
        let mut map = Resources::new();
        map.register_reflect::<Inventory>();
        let fns = map.reflect_by_name("Inventory").expect("registered");
        assert!((fns.to_json)(&map).is_none(), "registered but not inserted");
    }
}
