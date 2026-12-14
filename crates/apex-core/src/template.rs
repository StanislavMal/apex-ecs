//! EntityTemplate — programmatic entity templates.
//!
//! Lets you register named templates in a [`World`] and spawn an
//! entity with a predefined set of components, supporting field overrides
//! via [`TemplateParams`].
//!
//! # Example
//!
//! ```
//! use apex_core::prelude::*;
//!
//! #[derive(Component)]
//! struct Health {
//!     current: f32,
//!     max: f32,
//! }
//!
//! #[derive(Component)]
//! struct Speed(f32);
//!
//! struct MonsterTemplate {
//!     health: f32,
//!     speed: f32,
//! }
//!
//! struct MonsterHealth;
//! impl TemplateParam for MonsterHealth {
//!     type Value = f32;
//! }
//!
//! struct MonsterSpeed;
//! impl TemplateParam for MonsterSpeed {
//!     type Value = f32;
//! }
//!
//! impl EntityTemplate for MonsterTemplate {
//!     fn spawn(&self, world: &mut World, params: &TemplateParams) -> Entity {
//!         let health = params.get::<MonsterHealth>().copied().unwrap_or(self.health);
//!         let speed = params.get::<MonsterSpeed>().copied().unwrap_or(self.speed);
//!         world.spawn((Health { current: health, max: health }, Speed(speed)))
//!     }
//! }
//!
//! let mut world = World::new();
//! world.register_template("Monster", MonsterTemplate { health: 100.0, speed: 5.0 });
//!
//! let fast = world
//!     .spawn_template_with("Monster", &TemplateParams::new().set::<MonsterSpeed>(10.0))
//!     .unwrap();
//! assert_eq!(world.get::<Speed>(fast).unwrap().0, 10.0); // the parameter
//! assert_eq!(world.get::<Health>(fast).unwrap().max, 100.0); // the template's default
//! assert!(world.spawn_template("Dragon").is_none()); // no template by that name
//! ```
//!
//! A system spawns from a template through `Commands::spawn_template[_with]`. A prefab
//! (`apex_serialization::PrefabManifest`) is an `EntityTemplate` too; for prefabs the
//! parameters that name a component (see [`TemplateParam::component_type_name`]) replace that
//! component's value on the prefab's root entity.

use crate::{entity::Entity, world::World};
use serde::Serialize;
use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::Arc;

// ── TemplateParam trait ──────────────────────────────────────────

/// Marker trait for typed template parameters.
///
/// Each parameter is identified by a marker type implementing `TemplateParam`.
/// This lets us use `TypeId` as the key instead of strings.
///
/// To have a parameter set a component of a prefab, override
/// [`component_type_name()`](TemplateParam::component_type_name).
///
/// # Example
///
/// ```
/// use apex_core::prelude::*;
///
/// struct SpawnX;
/// impl TemplateParam for SpawnX {
///     type Value = f32;
/// }
///
/// let params = TemplateParams::new().set::<SpawnX>(99.0);
/// assert_eq!(params.get::<SpawnX>().copied().unwrap_or(10.0), 99.0);
/// ```
pub trait TemplateParam: Send + Sync + 'static {
    /// The parameter's value type.
    type Value: Send + Sync + 'static + Serialize;

    /// The full type name of the component this parameter sets in a prefab, as
    /// `std::any::type_name` spells it and a prefab file writes it.
    ///
    /// When it is not empty, [`TemplateParams::set`] also stores the value as JSON, and
    /// `apex_serialization::PrefabLoader::instantiate` (and spawning a registered
    /// `PrefabManifest` template) replaces that component's value on the prefab's root
    /// entity with it. The value must serialize to the component's JSON form, so `Value` is
    /// usually the component type itself. A parameter whose component the root does not have
    /// is skipped with a warning. The default (empty) means "not a prefab component": the
    /// parameter is only read by templates through [`TemplateParams::get`].
    ///
    /// # Example
    /// ```
    /// use apex_core::prelude::*;
    ///
    /// #[derive(Component, serde::Serialize)]
    /// struct Health(u32);
    ///
    /// struct MonsterHealth;
    /// impl TemplateParam for MonsterHealth {
    ///     type Value = Health;
    ///     fn component_type_name() -> &'static str {
    ///         std::any::type_name::<Health>()
    ///     }
    /// }
    ///
    /// let params = TemplateParams::new().set::<MonsterHealth>(Health(99));
    /// assert!(params.has_json_overrides());
    /// ```
    fn component_type_name() -> &'static str {
        ""
    }
}

// ── TemplateParams ───────────────────────────────────────────────

/// Template parameters — values for overriding fields at spawn time.
///
/// Stores `HashMap<TypeId, Box<dyn Any + Send + Sync>>`. Accessed via
/// [`set::<P>()`](TemplateParams::set) and [`get::<P>()`](TemplateParams::get)
/// by the marker type `P: TemplateParam`.
///
/// A parameter whose [`TemplateParam::component_type_name`] is set is also kept as
/// (component type name, JSON value): the form in which a prefab
/// (`apex_serialization::PrefabLoader::instantiate`) applies it to its root entity.
#[derive(Default)]
pub struct TemplateParams {
    params: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
    /// TypeId → component type name (for prefab parameters)
    type_names: HashMap<TypeId, String>,
    /// TypeId → pre-serialized JSON value
    json_overrides: HashMap<TypeId, serde_json::Value>,
    /// TypeId → why its value did not encode as JSON (it has no `json_overrides` entry).
    json_failures: HashMap<TypeId, String>,
}

impl TemplateParams {
    /// An empty set of parameters.
    pub fn new() -> Self {
        Self {
            params: HashMap::default(),
            type_names: HashMap::default(),
            json_overrides: HashMap::default(),
            json_failures: HashMap::default(),
        }
    }

    /// Set a parameter by its marker type.
    ///
    /// If [`TemplateParam::component_type_name()`] is overridden, the value is also
    /// serialized to JSON, the form a prefab applies to its root entity. A value that does not
    /// serialize is kept for templates, which read it typed, and recorded: a prefab refuses to
    /// spawn with it ([`json_override_failures`](Self::json_override_failures)) rather than
    /// spawn with the component's default as if the parameter had not been set.
    ///
    /// # Example
    /// ```
    /// use apex_core::prelude::*;
    ///
    /// struct HealthParam;
    /// impl TemplateParam for HealthParam {
    ///     type Value = f32;
    /// }
    ///
    /// struct NameParam;
    /// impl TemplateParam for NameParam {
    ///     type Value = String;
    /// }
    ///
    /// let params = TemplateParams::new()
    ///     .set::<HealthParam>(150.0)
    ///     .set::<NameParam>("Elite Monster".to_string());
    /// assert_eq!(params.get::<NameParam>().map(String::as_str), Some("Elite Monster"));
    /// ```
    pub fn set<P: TemplateParam>(mut self, value: P::Value) -> Self {
        let type_id = TypeId::of::<P>();
        let name = P::component_type_name();
        if !name.is_empty() {
            self.type_names.insert(type_id, name.to_string());
            match serde_json::to_value(&value) {
                Ok(json) => {
                    self.json_overrides.insert(type_id, json);
                    self.json_failures.remove(&type_id);
                }
                // There is no world here to report to, so the failure is kept and the prefab
                // that would apply the override refuses (a log line used to be all, and the
                // prefab spawned with the default, the `.set(...)` looking ignored).
                Err(e) => {
                    self.json_overrides.remove(&type_id);
                    self.json_failures
                        .insert(type_id, format!("parameter `{}`: {e}", std::any::type_name::<P>()));
                }
            }
        }
        self.params.insert(type_id, Box::new(value));
        self
    }

    /// Get a parameter's value by its marker type.
    pub fn get<P: TemplateParam>(&self) -> Option<&P::Value> {
        self.params
            .get(&TypeId::of::<P>())
            .and_then(|b| b.downcast_ref::<P::Value>())
    }

    /// Are there any overrides?
    pub fn is_empty(&self) -> bool {
        self.params.is_empty()
    }

    /// Iterator over the (component type name, JSON value) pairs of the parameters that name
    /// a component — what `apex_serialization::PrefabLoader::instantiate` applies to the
    /// prefab's root entity.
    pub fn json_overrides_iter(&self) -> impl Iterator<Item = (&str, &serde_json::Value)> {
        self.type_names.iter().filter_map(|(tid, name)| {
            self.json_overrides
                .get(tid)
                .map(|json| (name.as_str(), json))
        })
    }

    /// The parameters that name a component but whose value did not serialize to JSON, as
    /// (component type name, reason). A prefab does not spawn while there is one: its override
    /// cannot be applied.
    pub fn json_override_failures(&self) -> impl Iterator<Item = (&str, &str)> {
        self.json_failures
            .iter()
            .filter_map(|(tid, why)| self.type_names.get(tid).map(|name| (name.as_str(), why.as_str())))
    }

    /// Is there at least one override with a component type name?
    pub fn has_json_overrides(&self) -> bool {
        !self.json_overrides.is_empty()
    }
}

// ── EntityTemplate trait ─────────────────────────────────────────

/// Trait for entity templates.
///
/// Lets you spawn an entity with a predefined set of components,
/// supporting field overrides via [`TemplateParams`].
///
/// # Implementation
///
/// 1. Implement `EntityTemplate` for your struct
/// 2. Register it via [`World::register_template`]
/// 3. Spawn entities via [`World::spawn_template`] / [`World::spawn_template_with`], or from a
///    system via [`Commands::spawn_template`](crate::commands::Commands::spawn_template)
///
/// `Send + Sync` is required for storage in the world
/// (access from parallel systems).
pub trait EntityTemplate: Send + Sync {
    /// Spawn an entity in the given world with the given parameters.
    ///
    /// `params` holds the values supplied by the caller of
    /// [`World::spawn_template_with`]. If a parameter is not set,
    /// use the template's default value.
    fn spawn(&self, world: &mut World, params: &TemplateParams) -> Entity;

    /// Optional parent for the spawned entity.
    ///
    /// If this returns `Some(parent_entity)`, a `ChildOf(parent)` relation
    /// is automatically established after spawning.
    /// Returns `None` by default (no parent).
    fn parent(&self) -> Option<Entity> {
        None
    }
}

// ── TemplateRegistry ─────────────────────────────────────────────

/// Registry of named templates.
///
/// Stores `HashMap<String, Arc<dyn EntityTemplate>>`. `Arc` (not `Box`)
/// lets us clone the template handle and release the registry borrow BEFORE
/// calling `spawn` — otherwise a template that re-registers itself from its own
/// `spawn` would free the `Box` out from under a live pointer (UAF, B4).
/// The world keeps one; each template is invoked by name via [`World::spawn_template_with`].
pub(crate) struct TemplateRegistry {
    templates: HashMap<String, Arc<dyn EntityTemplate>>,
}

impl TemplateRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self {
            templates: HashMap::default(),
        }
    }

    /// Register a named template.
    pub fn register(&mut self, name: &str, template: impl EntityTemplate + 'static) {
        self.templates.insert(name.to_string(), Arc::new(template));
    }

    /// Clone the template handle by name. The `Arc` clone detaches the template
    /// from the registry borrow, so the caller can hold `&mut World` during
    /// `spawn` without risk of UAF, even if the template re-registers itself (B4).
    pub(crate) fn get_arc(&self, name: &str) -> Option<Arc<dyn EntityTemplate>> {
        self.templates.get(name).cloned()
    }

    /// Check whether a template is registered.
    pub fn has(&self, name: &str) -> bool {
        self.templates.contains_key(name)
    }
}

impl Default for TemplateRegistry {
    fn default() -> Self {
        Self::new()
    }
}

// ── Pre-exported macro ───────────────────────────────────────────

/// Macro for conveniently implementing `EntityTemplate` with a closure.
///
/// # Example
///
/// ```
/// use apex_core::impl_entity_template;
/// use apex_core::prelude::*;
///
/// #[derive(Component)]
/// struct Health(f32);
///
/// struct MonsterTemplate {
///     health: f32,
/// }
///
/// struct MonsterHealth;
/// impl TemplateParam for MonsterHealth {
///     type Value = f32;
/// }
///
/// impl_entity_template!(MonsterTemplate, |this, world, params| {
///     let health = params.get::<MonsterHealth>().copied().unwrap_or(this.health);
///     world.spawn((Health(health),))
/// });
///
/// let mut world = World::new();
/// world.register_template("Monster", MonsterTemplate { health: 100.0 });
/// let monster = world.spawn_template("Monster").unwrap();
/// assert_eq!(world.get::<Health>(monster).unwrap().0, 100.0);
/// ```
#[macro_export]
macro_rules! impl_entity_template {
    ($ty:ty, |$this:ident, $world:ident, $params:ident| $body:expr) => {
        impl $crate::template::EntityTemplate for $ty {
            fn spawn(
                &self,
                $world: &mut $crate::World,
                $params: &$crate::template::TemplateParams,
            ) -> $crate::entity::Entity {
                let $this = self;
                $body
            }
        }
    };
}

// ── Tests ────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::World;

    use crate::component::Component;

    struct Position {
        x: f32,
        y: f32,
    }
    impl Component for Position {}

    struct Label(String);
    impl Component for Label {}

    // ── Marker types for typed parameters ────────────────────────

    struct ParamX;
    impl TemplateParam for ParamX {
        type Value = f32;
    }

    struct ParamY;
    impl TemplateParam for ParamY {
        type Value = f32;
    }

    struct ParamLabel;
    impl TemplateParam for ParamLabel {
        type Value = String;
    }

    struct ParamVal;
    impl TemplateParam for ParamVal {
        type Value = i32;
    }

    // ── Helper template ──────────────────────────────────────────

    struct TestTemplate {
        default_x: f32,
        default_y: f32,
    }

    impl EntityTemplate for TestTemplate {
        fn spawn(&self, world: &mut World, params: &TemplateParams) -> Entity {
            let x = params.get::<ParamX>().copied().unwrap_or(self.default_x);
            let y = params.get::<ParamY>().copied().unwrap_or(self.default_y);
            let label = params
                .get::<ParamLabel>()
                .cloned()
                .unwrap_or_else(|| "default".to_string());

            world.spawn((Position { x, y }, Label(label)))
        }
    }

    // ── Tests ────────────────────────────────────────────────────

    #[test]
    fn template_register_and_spawn() {
        let mut world = World::new();
        world.register_component::<Position>();
        world.register_component::<Label>();

        world.register_template(
            "test",
            TestTemplate {
                default_x: 10.0,
                default_y: 20.0,
            },
        );

        let entity = world
            .spawn_template_with("test", &TemplateParams::new())
            .unwrap();
        let pos = world.get::<Position>(entity).unwrap();
        assert_eq!(pos.x, 10.0);
        assert_eq!(pos.y, 20.0);
        let label = world.get::<Label>(entity).unwrap();
        assert_eq!(label.0, "default");
    }

    #[test]
    fn template_with_params() {
        let mut world = World::new();
        world.register_component::<Position>();
        world.register_component::<Label>();

        world.register_template(
            "test",
            TestTemplate {
                default_x: 10.0,
                default_y: 20.0,
            },
        );

        let entity = world
            .spawn_template_with(
                "test",
                &TemplateParams::new()
                    .set::<ParamX>(99.0f32)
                    .set::<ParamLabel>("custom".to_string()),
            )
            .unwrap();

        let pos = world.get::<Position>(entity).unwrap();
        assert_eq!(pos.x, 99.0); // override
        assert_eq!(pos.y, 20.0); // default
        let label = world.get::<Label>(entity).unwrap();
        assert_eq!(label.0, "custom"); // override
    }

    #[test]
    fn template_default_params() {
        let mut world = World::new();
        world.register_component::<Position>();
        world.register_component::<Label>();

        world.register_template(
            "test",
            TestTemplate {
                default_x: 10.0,
                default_y: 20.0,
            },
        );

        let entity = world.spawn_template("test").unwrap();
        let pos = world.get::<Position>(entity).unwrap();
        assert_eq!(pos.x, 10.0);
        assert_eq!(pos.y, 20.0);
    }

    #[test]
    fn template_not_found() {
        let mut world = World::new();
        let result = world.spawn_template_with("nonexistent", &TemplateParams::new());
        assert!(result.is_none());
    }

    #[test]
    fn template_registry_has() {
        let mut world = World::new();
        world.register_template(
            "a",
            TestTemplate {
                default_x: 1.0,
                default_y: 2.0,
            },
        );
        world.register_template(
            "b",
            TestTemplate {
                default_x: 3.0,
                default_y: 4.0,
            },
        );

        assert!(world.has_template("a"));
        assert!(world.has_template("b"));
        assert!(!world.has_template("c"));
    }

    #[test]
    fn template_macro_works() {
        struct MyTemplate {
            value: i32,
        }
        impl Component for MyTemplate {}

        impl_entity_template!(MyTemplate, |this, world, params| {
            let val = params.get::<ParamVal>().copied().unwrap_or(this.value);
            world.spawn((MyTemplate { value: val },))
        });

        let mut world = World::new();
        world.register_component::<MyTemplate>();
        world.register_template("my", MyTemplate { value: 42 });

        let entity = world.spawn_template("my").unwrap();
        let v = world.get::<MyTemplate>(entity).unwrap();
        assert_eq!(v.value, 42);

        let entity2 = world
            .spawn_template_with("my", &TemplateParams::new().set::<ParamVal>(100i32))
            .unwrap();
        let v2 = world.get::<MyTemplate>(entity2).unwrap();
        assert_eq!(v2.value, 100);
    }

    #[test]
    fn template_in_commands() {

        let mut world = World::new();
        world.register_component::<Position>();
        world.register_component::<Label>();
        world.register_template(
            "test",
            TestTemplate {
                default_x: 10.0,
                default_y: 20.0,
            },
        );

        let mut commands = crate::commands::Commands::new();
        commands.spawn_template("test");
        commands.apply(&mut world);

        // There should be exactly one entity with Position
        let query = world.query::<&Position>();
        let mut count = 0;
        query.for_each(|_, _| count += 1);
        assert_eq!(count, 1);
    }

    #[test]
    fn template_parent_relation() {
        use crate::relations::ChildOf;

        #[allow(dead_code)]
        struct ChildTemplate;

        impl EntityTemplate for ChildTemplate {
            fn spawn(&self, world: &mut World, _params: &TemplateParams) -> Entity {
                world.spawn((Position { x: 1.0, y: 2.0 },))
            }
            fn parent(&self) -> Option<Entity> {
                // Will be set by external code via a closure or by storing the parent in the struct.
                // In this test we exercise the mechanism through registration.
                None
            }
        }

        struct ParentBoundChild {
            parent: Entity,
        }

        impl EntityTemplate for ParentBoundChild {
            fn spawn(&self, world: &mut World, _params: &TemplateParams) -> Entity {
                world.spawn((Label("child".to_string()),))
            }
            fn parent(&self) -> Option<Entity> {
                Some(self.parent)
            }
        }

        let mut world = World::new();
        world.register_component::<Position>();
        world.register_component::<Label>();

        let parent = world.spawn(());

        world.register_template("child", ParentBoundChild { parent });

        let child = world.spawn_template("child").unwrap();

        // Verify that child has the ChildOf(parent) relation
        assert!(world.has_relation(child, ChildOf, parent));
    }
}
