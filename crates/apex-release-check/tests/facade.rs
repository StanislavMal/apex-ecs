//! A crate whose manifest names only `apex-ecs`: the derives, the prelude and every module of
//! the facade work without a direct dependency on the crates behind it.

use apex_ecs::prelude::*;
use apex_ecs::scripting::{Scriptable, ScriptableRegistrar};

#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
struct Position {
    x: f32,
}

#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
#[require(Position)]
struct Velocity {
    x: f32,
}

#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
struct Generic<T: Send + Sync + 'static>(T);

#[derive(Bundle)]
struct Body {
    velocity: Velocity,
    tag: Generic<u8>,
}

#[derive(Scriptable, Clone, Copy, Debug, PartialEq)]
struct Speed {
    value: f32,
}

system! {
    fn movement(q: (&Velocity, &mut Position)) {
        q.for_each_mut(|_entity, (velocity, mut position)| {
            position.x += velocity.x;
        });
    }
}

#[test]
fn a_program_runs_on_the_facade_alone() {
    let mut world = World::new();
    // The bundle derive, and the requirement of the component derive: `Position` comes by itself.
    let body = world.spawn(Body { velocity: Velocity { x: 2.0 }, tag: Generic(7) });
    assert_eq!(world.get::<Position>(body), Some(&Position { x: 0.0 }));
    assert_eq!(world.get::<Generic<u8>>(body), Some(&Generic(7)));

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, movement);
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    scheduler.run(&mut world);
    assert_eq!(world.get::<Position>(body), Some(&Position { x: 4.0 }));
}

#[test]
fn the_scriptable_derive_reaches_scripting_through_the_facade() {
    assert_eq!(Speed::field_names(), &["value"]);
    assert_eq!(Speed::type_name_str(), "Speed");
}

#[test]
fn every_crate_is_a_module_of_the_facade() {
    // One type from each, named through the facade.
    fn named<T>() {}
    named::<apex_ecs::scheduler::Scheduler>();
    named::<apex_ecs::serialization::WorldSnapshot>();
    named::<apex_ecs::isolated::IsolatedWorld>();
    named::<apex_ecs::hot_reload::AssetRegistry>();
    named::<apex_ecs::scripting::ScriptEngine>();
}

/// The override `#[apex(crate = path)]` is read: a path that names nothing fails to compile, and
/// a key other than `crate` is refused by name.
#[test]
fn compile_fail() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/compile_fail/*.rs");
}
