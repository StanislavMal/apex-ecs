//! The core of ApexForge_ECS: the world, entities and components, queries, resources, events,
//! relations, and the system traits the scheduler runs.
//!
//! - A [`World`] holds the entities, their components, the resources and the event queues.
//! - A component is a plain type with `#[derive(Component)]`; entities with the same set of
//!   components share an archetype, stored column by column.
//! - A [`Query`] visits the entities that have what it asks for, narrowed by filters such as
//!   [`With`], [`Without`], [`Changed`] and [`Added`].
//! - A system is a plain function whose parameters say what it reads and writes ([`Query`],
//!   [`Res`], [`ResMut`], [`EventReader`], [`EventWriter`], [`Commands`]), or a function written
//!   with the [`system!`] macro. The `apex-scheduler` crate orders systems into stages and runs
//!   them in parallel where their access allows.
//! - Relations link entities without being components: [`ChildOf`] is the hierarchy, and
//!   [`RelationKind`] declares kinds of your own.
//!
//! Most programs need only the prelude: `use apex_core::prelude::*;`.
//!
//! ```
//! use apex_core::prelude::*;
//!
//! #[derive(Component)]
//! struct Position(f32);
//!
//! #[derive(Component)]
//! struct Velocity(f32);
//!
//! let mut world = World::new();
//! let ball = world.spawn((Position(0.0), Velocity(2.0)));
//! let wall = world.spawn((Position(5.0),));
//!
//! // Every entity with both a `Velocity` and a `Position`: the ball, not the wall.
//! world
//!     .query_mut::<(&Velocity, &mut Position)>()
//!     .for_each_mut(|_entity, (velocity, mut position)| position.0 += velocity.0);
//!
//! assert_eq!(world.get::<Position>(ball).unwrap().0, 2.0);
//! assert_eq!(world.get::<Position>(wall).unwrap().0, 5.0);
//! ```
//!
//! The book in the repository's `book/` directory explains every part of the library with
//! examples that are run as tests.
#![warn(missing_docs)]

// ── clippy policy ──────────────────────────────────────────────
// The core is low-level high-performance code with a large amount of internal
// `unsafe` (storage/archetype/query). The following lints are deliberately
// relaxed: "fixing" them either hurts perf/readability, or concerns internal
// primitives whose safety contracts are documented at the type level.
// Correctness comes first: the `unsafe` invariants are covered by tests and
// debug_assert.
#![allow(
    clippy::needless_range_loop,   // indexed loops in hot paths — intentional
    clippy::nonminimal_bool,       // explicit boolean expressions for readability
    clippy::question_mark,         // explicit if-let for control-flow clarity
    clippy::type_complexity,       // complex types in the query/scheduler API
    clippy::too_many_arguments,    // low-level storage fns
)]

// Lets `#[derive(Component)]` (which emits `::apex_core::…` paths) work on
// types INSIDE apex-core itself (transform, etc.).
extern crate self as apex_core;

/// Emit a `log::warn!` at most once per call site.
///
/// Misuse paths — operating on a dead entity, an unknown template name, a
/// dropped component — must be surfaced, but they can recur every frame and
/// would flood the log. This macro logs the first hit at a given call site and
/// suppresses the rest (a per-site `AtomicBool` latch, `Relaxed` — no ordering
/// requirement, we only need eventual single emission). Mirrors Bevy's
/// `warn_once!`. Re-exported so downstream crates share one loudness style.
#[macro_export]
macro_rules! warn_once {
    ($($arg:tt)*) => {{
        static WARNED: ::std::sync::atomic::AtomicBool =
            ::std::sync::atomic::AtomicBool::new(false);
        if !WARNED.swap(true, ::std::sync::atomic::Ordering::Relaxed) {
            ::log::warn!($($arg)*);
        }
    }};
}

/// Report an [`Anomaly`](crate::error::Anomaly) through a world's
/// [`ErrorHandler`](crate::error::ErrorHandler) — the policy-driven successor to
/// [`warn_once!`]. The first `$world` argument is anything exposing
/// `error_handler()` (a `&World` or `&mut World`); the rest describe the
/// anomaly: severity, operation, optional entity, optional component name, then
/// a `format!`-style message.
///
/// The per-call-site `AtomicBool` throttle lives in the expansion (same latch
/// `warn_once!` uses), so a hot misuse path logs once — but the handler still
/// counts every hit, and `Panic`/`Custom` modes fire every time.
///
/// ```ignore
/// crate::anomaly!(
///     self, $crate::Severity::Warn, "World::insert",
///     Some(entity), Some(::std::any::type_name::<T>()),
///     "component dropped, not inserted (entity already despawned)"
/// );
/// ```
#[macro_export]
macro_rules! anomaly {
    ($world:expr, $severity:expr, $op:expr, $entity:expr, $component:expr, $($detail:tt)+) => {{
        static __ANOMALY_THROTTLE: ::std::sync::atomic::AtomicBool =
            ::std::sync::atomic::AtomicBool::new(false);
        $world.error_handler().report(
            &$crate::error::Anomaly {
                severity: $severity,
                op: $op,
                entity: $entity,
                component: $component,
                detail: ::std::format_args!($($detail)+),
            },
            &__ANOMALY_THROTTLE,
        );
    }};
}

/// The access a system declares - what it reads and writes - which the scheduler uses to order
/// systems and to run them in parallel.
pub mod access;
/// Archetypes: the tables that store the entities of one component set, one column per component.
pub mod archetype;
pub mod binary;
pub mod named;
pub mod text;
pub mod clock;
/// Commands: structural changes a system records and the world applies later.
pub mod commands;
/// Components: the [`Component`](component::Component) trait, component ids and the registry,
/// change ticks, and the serialization functions of a component type.
pub mod component;
pub mod dense;
/// Entity ids, their allocation, and their reservation from other threads.
pub mod entity;
pub mod error;
pub mod events;
pub mod fn_system;
#[doc(hidden)]
pub mod idle_probe;
/// How parallel iteration cuts the rows of a query into chunks for the worker threads.
pub mod par_utils;
/// Queries: what a query asks for (`&T`, `&mut T`, [`Maybe`], [`MaybeWrite`]), its filters
/// ([`With`], [`Without`], [`Changed`], [`Added`], [`Or`]), and the query types that iterate them.
pub mod query;
pub mod registrar;
pub mod relations;
/// Resources: one value per type stored in the world, with change ticks and serialization.
pub mod resources;
/// [`SubWorld`]: the archetypes and rows one parallel task of a system may touch.
pub mod sub_world;
/// The [`system!`] macro, which turns a function into a system and derives its access.
pub mod system_macro;
pub mod system_param;
pub mod template;
pub mod transform;
pub mod unsafe_world_cell;
pub mod visibility;
/// The [`World`]: entities, components, resources, events and relations in one place, and the
/// operations on them.
pub mod world;

pub use access::AccessDescriptor;
pub use apex_macros::Bundle as BundleDerive;
pub use apex_macros::Component;
pub use archetype::ArchetypeId;
pub use commands::Commands;
pub use component::{
    json_merge, make_serde_fns, make_serde_fns_json, make_serde_fns_named,
    Component as ComponentTrait, ComponentHookFn, ComponentId, ComponentRegistry,
    ComponentSerdeFns, MapEntities, MapEntitiesFn, NoContext, PayloadKind, Serializable,
    SerdeContext, Tick, SERDE_FORMAT_JSON, SERDE_FORMAT_MSGPACK, SERDE_FORMAT_POSTCARD,
};
pub use entity::Entity;
pub use error::{Anomaly, AnomalyCounts, ErrorHandler, ErrorMode, Severity};
pub use events::{
    DelayedQueue, EventCursor, EventIterator, EventReadGuard, Events, PartialReadGuard, PeekGuard,
    Removed,
};
pub use fn_system::{short_system_name, SystemParamFunction};
pub use linkme; // re-exported for #[derive(Component)] macro
pub use dense::DenseQuery;
pub use query::{
    Added, ArchetypeFilter, Changed, DynItem, DynItemMut, DynIter, DynQuery, DynQueryError,
    DynQueryMut, Maybe, MaybeWrite, Mut, Or, Query, QueryBuilder, QueryBuilderMut, QueryIter,
    QuerySingleError, ReadOnlyWorldQuery, Single, With, Without, WorldQuery,
};
pub use registrar::WorldRegistrar;
pub use relations::{ChildOf, Owns, RelationHookFn, RelationKind, Related};
pub use resources::{ResourceCodec, Resources, SerializedResource};
pub use smallvec; // re-exported for #[derive(Bundle)] macro
pub use sub_world::SubWorld;
pub use system_param::{
    AutoSystem, CommandsParam, ContextReads, Emit, EventAccessList, EventReader, EventWriter, ExclusiveSystem,
    IntoAutoSystem, IntoExclusiveSystem, Listen, QueryParam, RemovedComponents, Res, ResMut,
    ResRead, ResWrite, ResourceAccessList, SystemParam, WorldQuerySystemAccess,
};
pub use transform::IndexStamp;
pub use visibility::Visibility;
pub use unsafe_world_cell::UnsafeWorldCell;
pub use world::{
    ArchetypeStats, Bundle, EventCursors, QueryState, ReleasedEventCursor, SystemContext, World,
};

/// Shortcut for `Default::default()`, handy in struct-update literals:
/// `Settings { volume: 0.5, ..default() }` instead of `..Default::default()`.
#[inline]
pub fn default<T: Default>() -> T {
    T::default()
}

/// The names most programs need: `use apex_core::prelude::*;`.
pub mod prelude {
    // The golden path plus the first-class way of writing a system by hand: the
    // `AutoSystem`/`ExclusiveSystem` traits with their `SystemContext` and the
    // `type Resources`/`type Events` markers (`ResRead`/`ResWrite`, `Listen`/`Emit`).
    // Nothing here needs `unsafe` to use. Advanced / internal names - among them the
    // `QueryParam`/`CommandsParam` markers, reachable only through the unsafe
    // `SystemParam::fetch` - are reached by explicit path (docs/CONVENTIONS.md §2).
    pub use crate::default;
    pub use crate::commands::Commands;
    pub use crate::component::{Component as ComponentTrait, Serializable, Tick};
    pub use crate::entity::Entity;
    pub use crate::events::{EventReadGuard, Events, Removed};
    pub use crate::fn_system::SystemParamFunction;
    pub use crate::impl_entity_template;
    pub use crate::query::{
        Added, ArchetypeFilter, Changed, Maybe, MaybeWrite, Mut, Or, Query, QuerySingleError,
        ReadOnlyWorldQuery, Single, With, Without, WorldQuery,
    };
    pub use crate::relations::{ChildOf, Owns, RelationKind, Related};
    pub use crate::system;
    pub use crate::system_param::{
        AutoSystem, Emit, EventReader, EventWriter, ExclusiveSystem, Listen, RemovedComponents,
        Res, ResMut, ResRead, ResWrite, SystemParam,
    };
    pub use crate::template::{EntityTemplate, TemplateParam, TemplateParams};
    pub use crate::world::{Bundle, QueryState, SystemContext, World};
    pub use crate::BundleDerive as Bundle;
    pub use crate::Component;
}
