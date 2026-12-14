//! Events carry messages from one system to any number of others. This example follows hits
//! through a small combat pipeline: a collision sends `Damage`, the armor system turns it into a
//! `Wound`, and two independent readers - health and sound - both see every wound.
//!
//! Run: cargo run -p apex-examples --example events

use apex_core::prelude::*;
use apex_scheduler::{Scheduler, StageLabel};

#[derive(Component)]
struct Name(&'static str);

#[derive(Component)]
struct Health(u32);

/// The share of each hit that the armor absorbs, in percent.
#[derive(Component)]
struct Armor(u32);

/// Something hit `target`. Armor has not been applied yet.
#[derive(Debug, Clone, Copy)]
struct Damage {
    target: Entity,
    amount: u32,
}

/// The part of a hit that got through the armor.
#[derive(Debug, Clone, Copy)]
struct Wound {
    target: Entity,
    amount: u32,
}

/// What the sound system played, so the end of `main` can check it.
#[derive(Default)]
struct Sounds(Vec<String>);

/// Stands in for a physics step: everyone still standing is hit for 20 each frame.
fn collide(mut damage: EventWriter<Damage>, targets: Query<(Entity, &Health)>) {
    for (target, health) in targets.iter() {
        if health.0 > 0 {
            damage.send(Damage { target, amount: 20 });
        }
    }
}

/// Reads one event type and sends another: the consumer of `Damage`, the producer of `Wound`.
fn apply_armor(
    mut damage: EventReader<Damage>,
    mut wounds: EventWriter<Wound>,
    armor: Query<&Armor>,
) {
    for hit in damage.read() {
        let absorbed = armor.get(hit.target).map_or(0, |armor| hit.amount * armor.0 / 100);
        wounds.send(Wound { target: hit.target, amount: hit.amount - absorbed });
    }
}

/// The first reader of `Wound` changes components through its query.
fn apply_wounds(mut wounds: EventReader<Wound>, mut targets: Query<(&Name, &mut Health)>) {
    for wound in wounds.read() {
        if let Some((name, mut health)) = targets.get_mut(wound.target) {
            health.0 = health.0.saturating_sub(wound.amount);
            println!("  {} takes {} damage, {} hp left", name.0, wound.amount, health.0);
        }
    }
}

/// The second reader of `Wound` sees the same events: readers do not take events from each other.
fn play_sounds(mut wounds: EventReader<Wound>, names: Query<&Name>, mut sounds: ResMut<Sounds>) {
    for wound in wounds.read() {
        if let Some(name) = names.get(wound.target) {
            let sound = if wound.amount >= 20 { "a scream" } else { "a clang" };
            println!("  sound: {} from {}", sound, name.0);
            sounds.0.push(sound.to_string());
        }
    }
}

fn main() {
    let mut world = World::new();
    world.add_event::<Damage>();
    world.add_event::<Wound>();
    world.insert_resource(Sounds::default());

    let knight = world.spawn((Name("knight"), Health(100), Armor(50)));
    let goblin = world.spawn((Name("goblin"), Health(40)));

    let mut scheduler = Scheduler::new();
    // `Damage` is sent in Update and read in PostUpdate: the scheduler makes the events of a
    // stage readable before the next stage starts, so they arrive in the same frame.
    scheduler.add_systems(StageLabel::Update, collide);
    // All three systems below are in one stage. The one that sends `Wound` runs before the two
    // that read it, whatever order they are listed in. The two readers have no order between
    // them and may run at the same time.
    scheduler.add_systems(StageLabel::PostUpdate, (play_sounds, apply_wounds, apply_armor));
    scheduler.compile_with_world(&world).unwrap();

    for frame in 1..=3 {
        println!("frame {frame}");
        scheduler.run(&mut world);
    }

    // Each hit was applied exactly once: 10 a frame through the knight's armor, 20 to the goblin,
    // who stopped being a target once he was down.
    assert_eq!(world.get::<Health>(knight).unwrap().0, 70);
    assert_eq!(world.get::<Health>(goblin).unwrap().0, 0);
    // Five wounds in all (knight three, goblin two), and the sound system heard all five.
    assert_eq!(world.resource::<Sounds>().0.len(), 5);
}
