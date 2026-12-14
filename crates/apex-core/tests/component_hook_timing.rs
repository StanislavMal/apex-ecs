//! When the component hooks run, and what they see.
//!
//! `on_replace` and `on_remove` run BEFORE a value leaves the entity, on every road that takes it
//! away - `remove`, `despawn`, the cascade of a parent's despawn, commands, `clear_entities`, an
//! insert over an old value - so a hook reads what is being removed. `on_insert` runs after every
//! insert, a replacement included, so an index over a component's VALUE stays in step.

use std::collections::HashMap;

use apex_core::prelude::*;

#[derive(Component, Debug, PartialEq)]
struct Name(&'static str);

#[derive(Component)]
struct Tag;

/// What the hooks saw, in order.
#[derive(Default)]
struct Seen(Vec<String>);

fn seen(world: &World) -> Vec<String> {
    world.resource::<Seen>().0.clone()
}

fn note(world: &mut World, line: String) {
    world.resource_mut::<Seen>().0.push(line);
}

fn removing(world: &mut World, entity: Entity) {
    let alive = world.is_alive(entity);
    let name = world.get::<Name>(entity).map(|n| n.0);
    note(world, format!("remove {name:?} alive={alive}"));
}

fn replacing(world: &mut World, entity: Entity) {
    let name = world.get::<Name>(entity).map(|n| n.0);
    note(world, format!("replace {name:?}"));
}

fn inserted(world: &mut World, entity: Entity) {
    let name = world.get::<Name>(entity).map(|n| n.0);
    note(world, format!("insert {name:?}"));
}

fn added(world: &mut World, entity: Entity) {
    let name = world.get::<Name>(entity).map(|n| n.0);
    note(world, format!("add {name:?}"));
}

fn hooked_world() -> World {
    let mut world = World::new();
    world.insert_resource(Seen::default());
    world.on_add::<Name>(added);
    world.on_insert::<Name>(inserted);
    world.on_replace::<Name>(replacing);
    world.on_remove::<Name>(removing);
    world
}

#[test]
fn every_removal_road_runs_on_remove_while_the_value_is_readable() {
    let mut world = hooked_world();
    let a = world.spawn(Name("a"));
    let b = world.spawn(Name("b"));
    let parent = world.spawn(Tag);
    let c = world.spawn(Name("c"));
    world.add_relation(c, ChildOf, parent);
    let d = world.spawn(Name("d"));
    let e = world.spawn(Name("e"));
    let f = world.spawn(Name("f"));
    world.resource_mut::<Seen>().0.clear();

    world.remove::<Name>(a);
    world.despawn(b);
    world.despawn(parent); // the cascade despawns c
    let mut commands = Commands::new();
    commands.remove::<Name>(d);
    commands.despawn(e);
    commands.apply(&mut world);
    assert!(world.is_alive(a) && !world.has_component::<Name>(a));
    world.clear_entities(); // a, which no longer has a `Name`, and f

    let expected: Vec<String> = ["a", "b", "c", "d", "e", "f"]
        .iter()
        .flat_map(|n| [format!("replace Some(\"{n}\")"), format!("remove Some(\"{n}\") alive=true")])
        .collect();
    assert_eq!(seen(&world), expected);
    for gone in [a, b, c, d, e, f] {
        assert!(!world.is_alive(gone));
    }
}

#[test]
fn a_component_removed_by_raw_id_runs_its_hooks_too() {
    let mut world = hooked_world();
    let a = world.spawn(Name("a"));
    let id = world.registry().get_id::<Name>().unwrap();
    world.resource_mut::<Seen>().0.clear();
    let mut commands = Commands::new();
    commands.remove_raw(a, id);
    commands.apply(&mut world);
    assert_eq!(seen(&world), ["replace Some(\"a\")", "remove Some(\"a\") alive=true"]);
}

#[test]
fn an_insert_over_a_value_runs_on_replace_before_and_on_insert_after() {
    let mut world = hooked_world();
    let a = world.spawn(Name("old"));
    assert_eq!(seen(&world), ["add Some(\"old\")", "insert Some(\"old\")"]);
    world.resource_mut::<Seen>().0.clear();

    world.insert(a, Name("new"));
    assert_eq!(seen(&world), ["replace Some(\"old\")", "insert Some(\"new\")"]);
    world.resource_mut::<Seen>().0.clear();

    // The command road: a batch of inserts on one entity.
    let mut commands = Commands::new();
    commands.insert(a, Name("newer"));
    commands.insert(a, Tag);
    commands.apply(&mut world);
    assert_eq!(seen(&world), ["replace Some(\"new\")", "insert Some(\"newer\")"]);
    world.resource_mut::<Seen>().0.clear();

    // A component the entity lacked: added, then inserted; nothing replaced.
    let b = world.spawn(Tag);
    world.insert(b, Name("b"));
    assert_eq!(seen(&world), ["add Some(\"b\")", "insert Some(\"b\")"]);
}

/// The index the hooks keep: name -> entity. With `on_replace` + `on_insert` it follows a rename
/// done by a plain `insert`.
#[derive(Default)]
struct ByName(HashMap<&'static str, Entity>);

fn index(world: &mut World, entity: Entity) {
    let name = world.get::<Name>(entity).unwrap().0;
    world.resource_mut::<ByName>().0.insert(name, entity);
}

fn unindex(world: &mut World, entity: Entity) {
    let name = world.get::<Name>(entity).unwrap().0;
    world.resource_mut::<ByName>().0.remove(name);
}

#[test]
fn an_index_over_the_value_survives_a_replace_and_a_despawn() {
    let mut world = World::new();
    world.insert_resource(ByName::default());
    world.on_insert::<Name>(index);
    world.on_replace::<Name>(unindex);

    let linus = world.spawn(Name("Linus"));
    world.insert(linus, Name("Torvalds"));
    assert_eq!(world.resource::<ByName>().0, HashMap::from([("Torvalds", linus)]));
    world.despawn(linus);
    assert!(world.resource::<ByName>().0.is_empty());
}

#[test]
fn a_hook_that_removes_its_own_component_does_not_run_again() {
    let mut world = World::new();
    world.insert_resource(Seen::default());
    world.on_remove::<Name>(|world, entity| {
        note(world, "on_remove".into());
        world.remove::<Name>(entity); // the same removal, from inside the hook
    });
    let a = world.spawn(Name("a"));
    assert!(world.remove::<Name>(a));
    assert!(!world.has_component::<Name>(a));
    assert_eq!(seen(&world), ["on_remove"]);
}

#[test]
fn a_hook_may_despawn_the_entity_it_is_called_for() {
    let mut world = World::new();
    world.insert_resource(Seen::default());
    world.on_remove::<Name>(|world, entity| {
        note(world, "on_remove".into());
        world.despawn(entity);
    });
    let a = world.spawn((Name("a"), Tag));
    world.remove::<Name>(a);
    assert!(!world.is_alive(a));
    let b = world.spawn(Name("b"));
    assert!(world.despawn(b));
    assert!(!world.is_alive(b));
    assert_eq!(seen(&world), ["on_remove", "on_remove"]);
}

#[test]
fn an_on_replace_hook_that_writes_the_component_again_does_not_loop() {
    let mut world = World::new();
    world.insert_resource(Seen::default());
    world.on_replace::<Name>(|world, entity| {
        note(world, "on_replace".into());
        world.insert(entity, Name("from the hook"));
    });
    let a = world.spawn(Name("a"));
    world.insert(a, Name("b"));
    assert_eq!(world.get::<Name>(a), Some(&Name("b")), "the outer insert writes last");
    assert_eq!(seen(&world), ["on_replace"]);
}

#[test]
fn a_component_a_hook_gives_a_dying_entity_gets_its_on_remove_too() {
    let mut world = World::new();
    world.insert_resource(Seen::default());
    world.on_remove::<Tag>(|world, entity| {
        note(world, "Tag goes".into());
        world.insert(entity, Name("late"));
    });
    world.on_remove::<Name>(|world, entity| {
        let name = world.get::<Name>(entity).unwrap().0;
        note(world, format!("{name} goes"));
    });
    let a = world.spawn(Tag);
    world.despawn(a);
    assert!(!world.is_alive(a));
    assert_eq!(seen(&world), ["Tag goes", "late goes"]);
}

#[test]
fn a_panicking_remove_hook_does_not_silence_the_next_removal() {
    let mut world = World::new();
    world.insert_resource(Seen::default());
    world.on_remove::<Name>(|world, entity| {
        let name = world.get::<Name>(entity).unwrap().0;
        assert_ne!(name, "boom", "the hook panics on this one");
        note(world, format!("{name} goes"));
    });
    let a = world.spawn(Name("boom"));
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        world.remove::<Name>(a);
    }));
    assert!(caught.is_err());
    assert!(world.has_component::<Name>(a), "the removal did not happen");
    world.insert(a, Name("calm"));
    world.remove::<Name>(a);
    assert_eq!(seen(&world), ["calm goes"]);
}

#[test]
fn removed_events_are_sent_once_whoever_removes() {
    let mut world = World::new();
    world.track_removals::<Name>();
    world.on_remove::<Name>(|world, entity| {
        world.remove::<Name>(entity);
    });
    let a = world.spawn(Name("a"));
    world.remove::<Name>(a);
    world.advance_frame();
    let mut reader = world.event_reader::<Removed<Name>>();
    let removed: Vec<Entity> = reader.read().into_iter().map(|r| r.entity).collect();
    assert_eq!(removed, [a]);
}
