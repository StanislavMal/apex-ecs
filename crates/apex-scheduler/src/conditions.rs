//! Common run conditions — out of the box.
//!
//! Each built-in condition implements [`Condition`] with a typed `access()`.
//! The scheduler knows which data a condition reads → automatically builds dependency edges.
//!
//! # Usage
//!
//! ```ignore
//! use apex_scheduler::conditions;
//!
//! sched.add_systems(
//!     StageLabel::Update,
//!     (
//!         movement
//!             .run_if_cond(conditions::resource_exists::<GameState>())
//!             .run_if_cond(conditions::resource_equals(GamePhase::Playing)),
//!         rebuild_ui.run_if_cond(conditions::resource_changed::<Settings>()),
//!         init.run_if_cond(conditions::run_until(1)),
//!     ),
//! );
//! ```

use crate::Condition;
use apex_core::component::Component;
use apex_core::query::Query;
use apex_core::world::World;
use apex_core::AccessDescriptor;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU32, Ordering};

/// See [`resource_exists`].
pub struct ResourceExists<T>(PhantomData<T>);

impl<T> Clone for ResourceExists<T> {
    fn clone(&self) -> Self {
        Self(PhantomData)
    }
}

impl<T: Send + Sync + 'static> Condition for ResourceExists<T> {
    fn check(&self, w: &World) -> bool {
        w.has_resource::<T>()
    }
    fn access(&self) -> AccessDescriptor {
        AccessDescriptor::new().read::<T>()
    }
}

/// The system runs while the world has a resource `T`.
pub fn resource_exists<T: Send + Sync + 'static>() -> ResourceExists<T> {
    ResourceExists(PhantomData)
}

/// See [`resource_equals`].
pub struct ResourceEquals<T> {
    value: T,
}

impl<T: Clone> Clone for ResourceEquals<T> {
    fn clone(&self) -> Self {
        Self {
            value: self.value.clone(),
        }
    }
}

impl<T: Send + Sync + 'static + PartialEq> Condition for ResourceEquals<T> {
    fn check(&self, w: &World) -> bool {
        w.try_resource::<T>()
            .map(|r| *r == self.value)
            .unwrap_or(false)
    }
    fn access(&self) -> AccessDescriptor {
        AccessDescriptor::new().read::<T>()
    }
}

/// The system runs while resource `T` equals `value`; `false` while the world has no `T`.
pub fn resource_equals<T: Send + Sync + 'static + PartialEq>(value: T) -> ResourceEquals<T> {
    ResourceEquals { value }
}

/// See [`resource_changed`].
pub struct ResourceChanged<T>(PhantomData<T>);

impl<T> Clone for ResourceChanged<T> {
    fn clone(&self) -> Self {
        Self(PhantomData)
    }
}

impl<T: Send + Sync + 'static> Condition for ResourceChanged<T> {
    fn check(&self, w: &World) -> bool {
        assert!(
            w.has_resource::<T>(),
            "run condition `resource_changed::<{0}>()`: the world has no `{0}` - use `resource_exists_and_changed` when it may be absent",
            std::any::type_name::<T>()
        );
        w.is_resource_changed::<T>()
    }
    fn access(&self) -> AccessDescriptor {
        AccessDescriptor::new().read::<T>()
    }
}

/// The system runs when resource `T` was written since this condition was last checked -
/// inserted, replaced, or written through a `ResMut` (`deref_mut`, `set_if_neq` with a different
/// value). The first check sees it as new. Panics when the world has no `T`:
/// [`resource_exists_and_changed`] is the form for a resource that may be absent.
pub fn resource_changed<T: Send + Sync + 'static>() -> ResourceChanged<T> {
    ResourceChanged(PhantomData)
}

/// See [`resource_exists_and_changed`].
pub struct ResourceExistsAndChanged<T>(PhantomData<T>);

impl<T> Clone for ResourceExistsAndChanged<T> {
    fn clone(&self) -> Self {
        Self(PhantomData)
    }
}

impl<T: Send + Sync + 'static> Condition for ResourceExistsAndChanged<T> {
    fn check(&self, w: &World) -> bool {
        w.is_resource_changed::<T>()
    }
    fn access(&self) -> AccessDescriptor {
        AccessDescriptor::new().read::<T>()
    }
}

/// [`resource_changed`] that answers `false` while the world has no `T`.
pub fn resource_exists_and_changed<T: Send + Sync + 'static>() -> ResourceExistsAndChanged<T> {
    ResourceExistsAndChanged(PhantomData)
}

/// See [`resource_added`].
pub struct ResourceAdded<T>(PhantomData<T>);

impl<T> Clone for ResourceAdded<T> {
    fn clone(&self) -> Self {
        Self(PhantomData)
    }
}

impl<T: Send + Sync + 'static> Condition for ResourceAdded<T> {
    fn check(&self, w: &World) -> bool {
        w.is_resource_added::<T>()
    }
    fn access(&self) -> AccessDescriptor {
        AccessDescriptor::new().read::<T>()
    }
}

/// The system runs when resource `T` was added since this condition was last checked - inserted
/// while the world held none. Inserting over a present value is a change, not an addition.
/// `false` while the world has no `T`.
pub fn resource_added<T: Send + Sync + 'static>() -> ResourceAdded<T> {
    ResourceAdded(PhantomData)
}

/// See [`any_with_component`].
pub struct AnyWithComponent<T>(PhantomData<T>);

impl<T> Clone for AnyWithComponent<T> {
    fn clone(&self) -> Self {
        Self(PhantomData)
    }
}

impl<T: Component> Condition for AnyWithComponent<T> {
    fn check(&self, w: &World) -> bool {
        // PE-C3: existence, not cardinality — `is_empty` stops at the first
        // match (its archetype-level fast path is O(archetypes)); `count()`
        // walked every row with `T` per check per frame.
        !Query::<&T>::new(w).is_empty()
    }
    fn access(&self) -> AccessDescriptor {
        AccessDescriptor::new().read::<T>()
    }
}

/// The system runs while at least one entity has component `T`.
pub fn any_with_component<T: Component>() -> AnyWithComponent<T> {
    AnyWithComponent(PhantomData)
}

/// See [`run_until`].
pub struct RunUntil {
    limit: u32,
    counter: AtomicU32,
}

impl Condition for RunUntil {
    fn check(&self, _: &World) -> bool {
        let n = self.counter.fetch_add(1, Ordering::Relaxed);
        n < self.limit
    }
}

/// The system runs on the first `limit` checks of this condition, then never again.
///
/// It counts the frames it is checked on: placed after another condition that was false, it
/// is not checked and does not count (see [`ConditionTree`](crate::ConditionTree)).
pub fn run_until(limit: u32) -> RunUntil {
    RunUntil {
        limit,
        counter: AtomicU32::new(0),
    }
}

/// See [`every_n_frames`].
pub struct EveryNFrames {
    n: u32,
    counter: AtomicU32,
}

impl Condition for EveryNFrames {
    fn check(&self, _: &World) -> bool {
        let tick = self.counter.fetch_add(1, Ordering::Relaxed);
        tick.is_multiple_of(self.n)
    }
}

/// The system runs on every `n`-th check of this condition, starting with the first.
///
/// Like [`run_until`] it counts the checks, not the frames.
///
/// # Panics
///
/// When `n` is 0: "every zeroth frame" has no meaning, and a condition that quietly ran once
/// and never again would hide the mistake.
pub fn every_n_frames(n: u32) -> EveryNFrames {
    assert!(n > 0, "every_n_frames(0): n must be at least 1 - every_n_frames(1) runs on every frame");
    EveryNFrames {
        n,
        counter: AtomicU32::new(0),
    }
}

/// The condition that holds when `cond` does not; the same as [`Condition::not`].
pub fn not<C: Condition>(cond: C) -> crate::NotCondition<C> {
    cond.not()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FnSystemExt, Scheduler, StageLabel};

    struct Settings(u32);

    #[derive(Default)]
    struct Runs(Vec<&'static str>);

    fn on_change(mut runs: apex_core::ResMut<Runs>) {
        runs.0.push("changed");
    }

    fn on_add(mut runs: apex_core::ResMut<Runs>) {
        runs.0.push("added");
    }

    fn on_change_if_present(mut runs: apex_core::ResMut<Runs>) {
        runs.0.push("present and changed");
    }

    fn frame(scheduler: &mut Scheduler, world: &mut World) -> Vec<&'static str> {
        scheduler.run(world);
        std::mem::take(&mut world.resource_mut::<Runs>().0)
    }

    /// Each condition sees a write once, in its own window - including a write made between
    /// frames, after the condition was checked.
    #[test]
    fn resource_change_conditions_see_each_write_once() {
        let mut world = World::new();
        world.insert_resource(Runs::default());
        let mut scheduler = Scheduler::new();
        scheduler.add_systems(
            StageLabel::Update,
            (
                on_add.run_if_cond(resource_added::<Settings>()),
                on_change.run_if_cond(resource_changed::<Settings>()),
                on_change_if_present
                    .run_if_cond(resource_exists_and_changed::<Settings>()),
            ),
        );
        scheduler.compile_with_world(&world).unwrap();

        world.insert_resource(Settings(1));
        assert_eq!(frame(&mut scheduler, &mut world), ["added", "changed", "present and changed"]);
        assert_eq!(frame(&mut scheduler, &mut world), Vec::<&str>::new(), "nothing written");

        world.resource_mut::<Settings>().0 = 2;
        assert_eq!(frame(&mut scheduler, &mut world), ["changed", "present and changed"]);

        // Taking `ResMut` without writing is not a change.
        let _ = world.resource_mut::<Settings>().0;
        assert_eq!(frame(&mut scheduler, &mut world), Vec::<&str>::new());

        // Inserting over the present value is a change, not an addition.
        world.insert_resource(Settings(3));
        assert_eq!(frame(&mut scheduler, &mut world), ["changed", "present and changed"]);
    }

    #[test]
    fn exists_and_changed_is_false_without_the_resource() {
        let mut world = World::new();
        world.insert_resource(Runs::default());
        let mut scheduler = Scheduler::new();
        scheduler.add_systems(
            StageLabel::Update,
            on_change_if_present.run_if_cond(resource_exists_and_changed::<Settings>()),
        );
        scheduler.add_systems(StageLabel::Update, on_add.run_if_cond(resource_added::<Settings>()));
        scheduler.compile_with_world(&world).unwrap();
        assert_eq!(frame(&mut scheduler, &mut world), Vec::<&str>::new());
    }

    #[test]
    #[should_panic(expected = "resource_exists_and_changed")]
    fn resource_changed_names_the_absent_resource() {
        let world = World::new();
        resource_changed::<Settings>().check(&world);
    }

    #[test]
    fn the_conditions_declare_what_they_read() {
        let read = AccessDescriptor::new().read::<Settings>();
        for access in [
            resource_changed::<Settings>().access(),
            resource_exists_and_changed::<Settings>().access(),
            resource_added::<Settings>().access(),
        ] {
            assert_eq!(format!("{access:?}"), format!("{read:?}"));
        }
    }
}
