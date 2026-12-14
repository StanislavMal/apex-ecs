//! Relations in systems: ships with crews (`ChildOf`) and a frigate that escorts the flagship
//! (a relation kind of our own). Systems read relations through `Related<R>` and change them
//! through commands; sinking a ship takes its crew down with it, but not its escort.
//!
//! Run: cargo run -p apex-examples --example relations

use apex_core::prelude::*;
use apex_scheduler::prelude::*;

#[derive(Component)]
struct Name(&'static str);

#[derive(Component)]
struct Ship;

#[derive(Component)]
struct Hull(u32);

/// A ship escorts one other ship at a time. When that ship sinks, the escort sails on.
#[derive(Clone, Copy)]
struct Escorts;

impl RelationKind for Escorts {
    fn exclusive() -> bool {
        true
    }
    // `cascade_delete_on_target_despawn` keeps its default, `false`.
}

fn launch_fleet(commands: &mut Commands) {
    let flagship = commands
        .spawn((Name("Flagship"), Ship, Hull(10)))
        .with_children(|deck| {
            deck.spawn(Name("Cook"));
            deck.spawn(Name("Gunner"));
        })
        .id();
    // The id is real before the commands are applied, so it can already be a relation target.
    let frigate = commands
        .spawn((Name("Frigate"), Ship, Hull(5)))
        .add_relation(Escorts, flagship)
        .id();
    commands.spawn(Name("Lookout")).set_parent(frigate);
}

/// Lists each ship's crew (`targets_of`: the subjects pointing at the ship) and the ship it
/// escorts (`target_of`: the one target of the subject).
fn muster(
    ships: Query<(Entity, &Name), With<Ship>>,
    names: Query<&Name>,
    crew: Related<ChildOf>,
    escorts: Related<Escorts>,
) {
    let name = |e| names.get(e).map_or("?", |n| n.0);
    for (ship, ship_name) in ships.iter() {
        let aboard: Vec<_> = crew.targets_of(ship).map(name).collect();
        let duty = match escorts.target_of(ship) {
            Some(charge) => format!(", escorts {}", name(charge)),
            None => String::new(),
        };
        println!("  {}: crew {:?}{duty}", ship_name.0, aboard);
    }
}

/// A ship whose hull is gone is despawned. `ChildOf` cascades, so the crew goes down with it;
/// `Escorts` does not, so an escort only loses its relation.
fn sink(
    commands: &mut Commands,
    ships: Query<(Entity, &Name, &Hull)>,
    crew: Related<ChildOf>,
    escorts: Related<Escorts>,
) {
    for (ship, name, hull) in ships.iter() {
        if hull.0 > 0 {
            continue;
        }
        println!("  {} sinks with {} aboard", name.0, crew.targets_of(ship).count());
        for (other, other_name, _) in ships.iter() {
            if escorts.has_relation(other, ship) {
                println!("  {} has nothing left to escort", other_name.0);
            }
        }
        commands.despawn(ship);
    }
}

fn main() {
    let mut world = World::new();
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Startup, launch_fleet);
    scheduler.add_systems(StageLabel::Update, sink);
    scheduler.add_systems(StageLabel::PostUpdate, muster);
    scheduler.compile_with_world(&world).unwrap();

    println!("frame 1: the fleet sets sail");
    scheduler.run(&mut world);

    let find = |world: &World, wanted: &str| {
        let named = world.query::<(Entity, &Name)>();
        named.iter().find(|(_, n)| n.0 == wanted).map(|(e, _)| e).unwrap()
    };
    let (flagship, frigate, cook) =
        (find(&world, "Flagship"), find(&world, "Frigate"), find(&world, "Cook"));

    // Outside the schedule the world changes relations directly. `ChildOf` is exclusive, so
    // setting a new parent moves the cook rather than giving him two.
    world.entity_mut(cook).set_parent(frigate);
    println!("frame 2: the cook moves to the frigate");
    scheduler.run(&mut world);
    assert_eq!(world.targets_of(ChildOf, flagship).count(), 1);

    // The relation queries read the subjects of a relation together with their components.
    let frigate_crew = world.query_relation::<ChildOf, &Name>(ChildOf, frigate).count();
    let crewed = world.query_wildcard::<ChildOf, &Name>(ChildOf).count();
    assert_eq!((frigate_crew, crewed), (2, 3));

    world.get_mut::<Hull>(flagship).unwrap().0 = 0;
    println!("frame 3: a broadside hits the flagship");
    scheduler.run(&mut world);

    let gunner_alive = world.query::<&Name>().iter().any(|n| n.0 == "Gunner");
    assert!(!world.is_alive(flagship) && !gunner_alive, "the crew sank with the flagship");
    assert!(world.is_alive(frigate) && world.is_alive(cook), "the frigate and its crew sail on");
    assert_eq!(world.target_of(frigate, Escorts), None);
}
