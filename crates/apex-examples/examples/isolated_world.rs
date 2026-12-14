//! An AI simulation in a world of its own. The main world tells the simulation where the player
//! is; goblins in the simulation chase the player and send back the hits they land. Each world
//! has its own entities and its own scheduler, and they meet only through the two ends of a
//! `CloneableBridge`: systems send through their world's end, and `sync_bridge_cloneable` applies
//! what arrived. An `IsolatedWorld` is `Send`, so in a game it could tick on a thread of its own.
//!
//! Run: cargo run -p apex-examples --example isolated_world

use apex_core::prelude::*;
use apex_isolated::{sync_bridge_cloneable, CloneableBridge, IsolatedWorld};
use apex_scheduler::prelude::*;

#[derive(Component)]
struct Position(f32);

#[derive(Component)]
struct Player;

#[derive(Component)]
struct Health(u32);

#[derive(Component)]
struct Goblin(&'static str);

/// Main world to simulation: where the player was seen.
struct PlayerAt(f32);

/// Simulation to main world: a goblin landed a blow.
struct Hit {
    by: &'static str,
    damage: u32,
}

/// How much damage the simulation has sent, to check that all of it arrived.
#[derive(Default)]
struct DamageSent(u32);

// Main world systems.

fn take_hits(mut hits: EventReader<Hit>, mut players: Query<&mut Health, With<Player>>) {
    for hit in hits.read() {
        players.for_each_mut(|_, mut health| {
            health.0 = health.0.saturating_sub(hit.damage);
            println!("  main: {} hits the player for {} (hp {})", hit.by, hit.damage, health.0);
        });
    }
}

fn walk(mut players: Query<&mut Position, With<Player>>, bridge: Res<CloneableBridge>) {
    players.for_each_mut(|_, mut position| {
        position.0 += 1.0;
        println!("  main: the player walks to {}", position.0);
        bridge.send_action_event(PlayerAt(position.0));
    });
}

// Simulation systems.

fn chase(
    mut sightings: EventReader<PlayerAt>,
    mut goblins: Query<(&Goblin, &mut Position)>,
    bridge: Res<CloneableBridge>,
    mut sent: ResMut<DamageSent>,
) {
    let Some(target) = sightings.read().last().map(|seen| seen.0) else { return };
    let mut moves = Vec::new();
    let mut strikers = Vec::new();
    goblins.for_each_mut(|_, (goblin, mut position)| {
        position.0 += (target - position.0).clamp(-2.0, 2.0);
        moves.push(format!("{} moves to {}", goblin.0, position.0));
        if (target - position.0).abs() <= 1.0 {
            strikers.push(goblin.0);
        }
    });
    println!("  sim:  the player was seen at {target}; {}", moves.join(", "));
    for by in strikers {
        println!("  sim:  {by} strikes");
        bridge.send_action_event(Hit { by, damage: 3 });
        sent.0 += 3;
    }
}

fn main() {
    // Each end sends to the other. Each world keeps its end as a resource: its systems send
    // through it, and `sync_bridge_cloneable`, first in each frame, applies what arrived.
    let (main_end, sim_end) = CloneableBridge::pair();

    let mut world = World::new();
    world.add_event::<Hit>();
    world.insert_resource(main_end);
    let player = world.spawn((Player, Position(0.0), Health(20)));
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::First, sync_bridge_cloneable);
    scheduler.add_systems(StageLabel::Update, (take_hits, walk).chain());
    scheduler.compile_with_world(&world).unwrap();

    let mut sim = IsolatedWorld::new();
    sim.world_mut().add_event::<PlayerAt>();
    sim.world_mut().insert_resource(sim_end);
    sim.world_mut().insert_resource(DamageSent::default());
    let grik = sim.world_mut().spawn((Goblin("Grik"), Position(8.0)));
    sim.world_mut().spawn((Goblin("Snot"), Position(12.0)));
    sim.scheduler_mut().add_systems(StageLabel::First, sync_bridge_cloneable);
    sim.scheduler_mut().add_systems(StageLabel::Update, chase);

    for frame in 1..=6 {
        println!("frame {frame}:");
        // The simulation reads what the main world sent last frame...
        sim.tick();
        // ...and the main world reads this frame's hits.
        scheduler.run(&mut world);
    }

    // Main to simulation: the goblins only know where the player is from the bridge.
    assert_eq!(sim.world_mut().get::<Position>(grik).unwrap().0, 5.0);
    // Simulation to main: every point of damage sent arrived and was applied.
    let sent = sim.read_resource::<DamageSent>().unwrap().0;
    assert_eq!(sent, 15);
    assert_eq!(world.get::<Health>(player).unwrap().0, 20 - sent);
}
