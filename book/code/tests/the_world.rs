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

struct AliveInHook(Vec<bool>);

fn sees_it_gone(world: &mut World, player: Entity) {
    assert!(!world.has_component::<Player>(player));
    let alive = world.is_alive(player);
    world.resource_mut::<AliveInHook>().0.push(alive);
}

#[test]
fn on_remove_runs_after_the_component_is_gone() {
    let mut world = World::new();
    world.insert_resource(AliveInHook(Vec::new()));
    world.on_remove::<Player>(sees_it_gone);
    let a = world.spawn((Player, Health(1)));
    let b = world.spawn(Player);
    world.remove::<Player>(a);
    assert!(world.is_alive(a), "remove keeps the entity");
    world.despawn(b);
    // Removed: the entity lives on. Despawned: it is already dead in the hook.
    assert_eq!(world.resource::<AliveInHook>().0, vec![true, false]);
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
