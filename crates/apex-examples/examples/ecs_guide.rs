//! A guided tour of the ECS: components, resources, events, systems and the scheduler, put
//! together into a tiny turn-based game that prints every frame.
//!
//! Run: cargo run -p apex-examples --example ecs_guide
//!
//! - A *component* is plain data attached to an entity (`Position`, `Health`).
//! - An *entity* is an id that groups components.
//! - A *resource* is one global value of a type (`Score`, `Frame`).
//! - An *event* is a message one system sends and others read (`Hit`).
//! - A *system* is a function whose parameters say what it reads and writes.

use apex_core::prelude::*;
use apex_scheduler::prelude::*;

// COMPONENTS: plain Rust types with `#[derive(Component)]`.

#[derive(Component)]
struct Name(&'static str);

/// Position on a one-dimensional track, to keep the arithmetic easy to follow.
#[derive(Component)]
struct Position(f32);

#[derive(Component)]
struct Velocity(f32);

#[derive(Component)]
struct Health(u32);

/// What the hero can do to an enemy within `reach`.
#[derive(Component)]
struct Attack {
    reach: f32,
    damage: u32,
}

/// Marker components carry no data; queries use them to pick entities.
#[derive(Component)]
struct Hero;

#[derive(Component)]
struct Enemy;

// RESOURCES: plain Rust types, one value per type in the world.

#[derive(Default)]
struct Frame(u32);

#[derive(Default)]
struct Score {
    defeated: Vec<&'static str>,
}

// EVENTS: plain Rust types sent by one system and read by others.

struct Hit {
    target: Entity,
    damage: u32,
}

// SYSTEMS

/// A startup system runs once, before the first frame. `Commands` records spawns that the
/// scheduler applies at the end of the stage.
fn spawn_world(commands: &mut Commands) {
    commands.spawn((
        Name("Hero"),
        Position(0.0),
        Velocity(1.0),
        Attack { reach: 1.5, damage: 4 },
        Hero,
    ));
    commands.spawn((Name("Green slime"), Position(3.0), Health(8), Enemy));
    commands.spawn((Name("Blue slime"), Position(6.0), Health(8), Enemy));
    commands.spawn((Name("Red slime"), Position(12.0), Health(12), Enemy));
}

/// `ResMut` writes a resource.
fn start_frame(mut frame: ResMut<Frame>) {
    frame.0 += 1;
    println!("frame {}", frame.0);
}

/// A `Query` visits every entity that has all the components it names.
fn movement(mut bodies: Query<(&Name, &Velocity, &mut Position)>) {
    for (name, velocity, mut position) in bodies.iter_mut() {
        position.0 += velocity.0;
        println!("  {} walks to x = {}", name.0, position.0);
    }
}

/// Filters such as `With<Hero>` narrow a query without reading the component.
fn attack(
    heroes: Query<(&Position, &Attack), With<Hero>>,
    enemies: Query<(Entity, &Position), With<Enemy>>,
    mut hits: EventWriter<Hit>,
) {
    for (hero_position, attack) in heroes.iter() {
        for (enemy, enemy_position) in enemies.iter() {
            if (enemy_position.0 - hero_position.0).abs() <= attack.reach {
                hits.send(Hit { target: enemy, damage: attack.damage });
            }
        }
    }
}

/// An `EventReader` sees each event once.
fn apply_hits(mut hits: EventReader<Hit>, mut targets: Query<(&Name, &mut Health)>) {
    for hit in hits.read() {
        if let Some((name, mut health)) = targets.get_mut(hit.target) {
            health.0 = health.0.saturating_sub(hit.damage);
            println!("  {} takes {} damage, {} hp left", name.0, hit.damage, health.0);
        }
    }
}

fn remove_defeated(
    commands: &mut Commands,
    enemies: Query<(Entity, &Name, &Health), With<Enemy>>,
    mut score: ResMut<Score>,
) {
    for (enemy, name, health) in enemies.iter() {
        if health.0 == 0 {
            println!("  {} is defeated", name.0);
            score.defeated.push(name.0);
            commands.despawn(enemy);
        }
    }
}

fn main() {
    let mut world = World::new();
    world.insert_resource(Frame::default());
    world.insert_resource(Score::default());
    world.add_event::<Hit>();

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Startup, spawn_world);
    scheduler.add_systems(StageLabel::First, start_frame);
    // The scheduler already orders a writer of some data before its readers. `.chain()` states
    // the order of the whole turn explicitly: move, then attack, then resolve the hits.
    scheduler.add_systems(
        StageLabel::Update,
        (movement, attack, apply_hits, remove_defeated).chain(),
    );
    scheduler.compile_with_world(&world).unwrap();

    // The game loop: one `run` is one frame.
    for _ in 0..8 {
        scheduler.run(&mut world);
    }

    let score = world.resource::<Score>();
    println!("defeated: {:?}", score.defeated);
    assert_eq!(score.defeated, ["Green slime", "Blue slime"]);

    // The hero moved one step per frame: one movement system, run once per frame.
    let hero = Query::<&Position, With<Hero>>::new(&world);
    assert_eq!(hero.single().map(|position| position.0), Ok(8.0));
    assert_eq!(Query::<&Name, With<Enemy>>::new(&world).len(), 1);
}
