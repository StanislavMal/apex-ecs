//! The code of the chapter "The world" (`book/src/the-world.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.

// ANCHOR: imports
use apex_core::prelude::*;
use apex_core::{ErrorHandler, ErrorMode};
// ANCHOR_END: imports

#[derive(Component, Debug, PartialEq)]
struct Health(u32);

#[derive(Component)]
struct Player;

#[test]
fn the_world_holds_everything() {
    // ANCHOR: new
    let mut world = World::new();
    assert_eq!(world.entity_count(), 0);

    world.spawn((Health(100), Player));
    world.spawn(Health(20));
    assert_eq!(world.entity_count(), 2);
    // ANCHOR_END: new
}

// ANCHOR: score
struct Score(u32);
// ANCHOR_END: score

#[test]
fn clearing_entities_keeps_resources() {
    let mut world = World::new();
    // ANCHOR: clear
    world.insert_resource(Score(10));
    world.spawn_many(50, |_| Health(1));

    world.clear_entities(); // every entity goes, the resources stay
    assert_eq!(world.entity_count(), 0);
    assert_eq!(world.resource::<Score>().0, 10);
    // ANCHOR_END: clear
}

// ANCHOR: hooks
/// Every new player starts with full health.
fn give_health(world: &mut World, player: Entity) {
    world.insert(player, Health(100));
}

/// Counts the players the world has lost.
fn count_fallen(world: &mut World, _player: Entity) {
    world.resource_mut::<Score>().0 += 1;
}
// ANCHOR_END: hooks

#[test]
fn hooks_run_when_a_component_comes_and_goes() {
    // ANCHOR: hooks_use
    let mut world = World::new();
    world.insert_resource(Score(0));
    world.on_add::<Player>(give_health);
    world.on_remove::<Player>(count_fallen);

    let player = world.spawn(Player);
    assert_eq!(world.get::<Health>(player), Some(&Health(100)));

    world.despawn(player);
    assert_eq!(world.resource::<Score>().0, 1);
    // ANCHOR_END: hooks_use
}

#[test]
fn replacing_a_value_is_not_adding_it() {
    let mut world = World::new();
    world.insert_resource(Score(0));
    world.on_add::<Player>(give_health);
    let player = world.spawn(Player);
    world.insert(player, Health(5));
    world.insert(player, Player); // replaces: the hook must not run again
    assert_eq!(world.get::<Health>(player), Some(&Health(5)));
}

#[test]
#[should_panic(expected = "already registered")]
fn one_hook_per_component() {
    let mut world = World::new();
    world.on_add::<Player>(give_health);
    world.on_add::<Player>(give_health);
}

struct LastHealth(Vec<(bool, u32)>);

fn sees_it_still_there(world: &mut World, player: Entity) {
    assert!(world.has_component::<Player>(player));
    let alive = world.is_alive(player);
    let health = world.get::<Health>(player).unwrap().0;
    world.resource_mut::<LastHealth>().0.push((alive, health));
}

#[test]
fn on_remove_runs_while_the_component_is_still_there() {
    let mut world = World::new();
    world.insert_resource(LastHealth(Vec::new()));
    world.on_remove::<Player>(sees_it_still_there);
    let a = world.spawn((Player, Health(1)));
    let b = world.spawn((Player, Health(2)));
    world.remove::<Player>(a);
    assert!(world.is_alive(a) && !world.has_component::<Player>(a));
    world.despawn(b);
    assert!(!world.is_alive(b));
    // Removed or despawned, the hook ran first: the entity alive, the components readable.
    assert_eq!(world.resource::<LastHealth>().0, vec![(true, 1), (true, 2)]);
}

// ANCHOR: index
#[derive(Component)]
struct Name(&'static str);

#[derive(Default)]
struct ByName(std::collections::HashMap<&'static str, Entity>);

/// A value of `Name` was written - by a spawn, an insert, or an insert over the old name.
fn index_name(world: &mut World, entity: Entity) {
    let name = world.get::<Name>(entity).unwrap().0;
    world.resource_mut::<ByName>().0.insert(name, entity);
}

/// A value of `Name` is about to go - overwritten, removed or despawned. It is still readable.
fn unindex_name(world: &mut World, entity: Entity) {
    let name = world.get::<Name>(entity).unwrap().0;
    world.resource_mut::<ByName>().0.remove(name);
}
// ANCHOR_END: index

#[test]
fn an_index_follows_the_value() {
    // ANCHOR: index_use
    let mut world = World::new();
    world.insert_resource(ByName::default());
    world.on_insert::<Name>(index_name);
    world.on_replace::<Name>(unindex_name);

    let ship = world.spawn(Name("Nautilus"));
    world.insert(ship, Name("Argo")); // a rename: on_replace sees the old name, on_insert the new
    assert_eq!(world.resource::<ByName>().0.get("Argo"), Some(&ship));
    assert!(!world.resource::<ByName>().0.contains_key("Nautilus"));

    world.despawn(ship);
    assert!(world.resource::<ByName>().0.is_empty());
    // ANCHOR_END: index_use
}

#[test]
fn the_default_mode_warns() {
    let world = World::new();
    assert!(matches!(world.error_handler().mode(), ErrorMode::Warn));
    // ANCHOR: from_env
    let mut world = World::new();
    world.set_error_handler(ErrorHandler::from_env()); // APEX_ERROR_MODE=warn|panic|silent
    // ANCHOR_END: from_env
    if std::env::var_os("APEX_ERROR_MODE").is_none() {
        assert!(matches!(world.error_handler().mode(), ErrorMode::Warn));
    }
}

#[test]
fn a_lost_write_is_counted() {
    // ANCHOR: silent
    let mut world = World::new();
    world.set_error_mode(ErrorMode::Silent);

    let gone = world.spawn(Health(1));
    world.despawn(gone);
    world.insert(gone, Health(2)); // the entity is dead: the component is dropped

    assert_eq!(world.error_handler().counts().warn, 1);
    // ANCHOR_END: silent
}

#[test]
#[should_panic(expected = "entity already despawned")]
fn a_strict_world_panics_on_a_lost_write() {
    // ANCHOR: panic
    let mut world = World::new();
    world.set_error_mode(ErrorMode::Panic);

    let gone = world.spawn(Health(1));
    world.despawn(gone);
    world.insert(gone, Health(2)); // panics: "component dropped, not inserted (entity already despawned)"
    // ANCHOR_END: panic
}
