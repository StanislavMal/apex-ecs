//! A bundle is a set of components spawned together. A tuple of components is a bundle, a single
//! component is one, and `#[derive(Bundle)]` gives a set a name. Bundles nest and mix with loose
//! components; the entity always gets the flattened set.
//!
//! Run: cargo run -p apex-examples --example bundles

use apex_core::prelude::*;

#[derive(Component)]
struct Position {
    x: f32,
    y: f32,
}

#[derive(Component)]
struct Health(u32);

#[derive(Component)]
struct Team(u8);

#[derive(Component)]
struct Weapon(&'static str);

#[derive(Component)]
struct Armor(u32);

#[derive(Component)]
struct Speed(f32);

/// What every fighter has.
#[derive(Bundle)]
struct Fighter {
    position: Position,
    health: Health,
    team: Team,
}

/// A bundle inside a bundle is flattened: a knight has the fighter's three components and two more.
#[derive(Bundle)]
struct Knight {
    fighter: Fighter,
    weapon: Weapon,
    armor: Armor,
}

#[derive(Bundle)]
struct Gear {
    weapon: Weapon,
    armor: Armor,
}

fn fighter(x: f32, health: u32, team: u8) -> Fighter {
    Fighter { position: Position { x, y: 0.0 }, health: Health(health), team: Team(team) }
}

/// The components an entity has, by name.
fn components_of(world: &World, entity: Entity) -> Vec<&'static str> {
    let mut names = Vec::new();
    if world.has_component::<Position>(entity) {
        names.push("Position");
    }
    if world.has_component::<Health>(entity) {
        names.push("Health");
    }
    if world.has_component::<Team>(entity) {
        names.push("Team");
    }
    if world.has_component::<Weapon>(entity) {
        names.push("Weapon");
    }
    if world.has_component::<Armor>(entity) {
        names.push("Armor");
    }
    if world.has_component::<Speed>(entity) {
        names.push("Speed");
    }
    names
}

fn main() {
    let mut world = World::new();

    // A named bundle with a nested one.
    let knight = world.spawn(Knight {
        fighter: fighter(0.0, 100, 1),
        weapon: Weapon("sword"),
        armor: Armor(50),
    });
    println!("knight: {:?}", components_of(&world, knight));
    let archetypes = world.archetype_count();

    // A tuple of two bundles. It spells the same set as `Knight`, so the entity lands in the same
    // archetype: a bundle only names components, it is not stored anywhere.
    let squire = world.spawn((fighter(2.0, 60, 1), Gear { weapon: Weapon("spear"), armor: Armor(20) }));
    println!("squire: {:?}", components_of(&world, squire));
    assert_eq!(world.archetype_count(), archetypes);

    // A bundle and a loose component in one tuple. Each component type may appear only once in
    // the whole set, nested bundles included; `spawn` panics on a duplicate.
    let scout = world.spawn((fighter(5.0, 40, 2), Speed(8.0)));
    println!("scout: {:?}", components_of(&world, scout));

    // A single component is a bundle too.
    let flag = world.spawn(Position { x: 9.0, y: 9.0 });
    println!("flag: {:?}", components_of(&world, flag));

    assert_eq!(components_of(&world, knight), ["Position", "Health", "Team", "Weapon", "Armor"]);
    assert_eq!(components_of(&world, squire), ["Position", "Health", "Team", "Weapon", "Armor"]);
    assert_eq!(components_of(&world, scout), ["Position", "Health", "Team", "Speed"]);
    assert_eq!(components_of(&world, flag), ["Position"]);
    // The values reach the entity whatever the nesting.
    assert_eq!(world.get::<Weapon>(squire).unwrap().0, "spear");
    assert_eq!(world.get::<Armor>(squire).unwrap().0, 20);
    assert_eq!(world.get::<Speed>(scout).unwrap().0, 8.0);
    assert_eq!(world.get::<Position>(flag).unwrap().y, 9.0);

    // Queries see components, not bundles: the three fighters match, however they were spawned.
    let fighters = world.query::<(&Position, &Health, &Team)>();
    for (position, health, team) in fighters.iter() {
        println!("fighter at x = {}: {} hp, team {}", position.x, health.0, team.0);
    }
    assert_eq!(fighters.len(), 3);
}
