//! The code of the chapter "Isolated worlds" (`book/src/isolated-worlds.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.

// ANCHOR: imports
use apex_core::prelude::*;
use apex_core::{NoContext, WorldRegistrar};
use apex_isolated::{
    exchange, sync_bridge_cloneable, BridgeConfig, BridgeOverflow, CloneableBridge, IsolatedWorld,
    WorldBridge,
};
use apex_scheduler::{Scheduler, StageLabel};
use serde::{Deserialize, Serialize};
// ANCHOR_END: imports

#[derive(Component, Serialize, Deserialize, Debug, PartialEq)]
struct Health(u32);

#[derive(Component, Serialize, Deserialize, Debug, PartialEq)]
struct Name(String);

// ANCHOR: own_world
#[derive(Default)]
struct Steps(u32);

fn step(mut steps: ResMut<Steps>) {
    steps.0 += 1;
}
// ANCHOR_END: own_world

#[test]
fn a_world_with_its_own_scheduler() {
    // ANCHOR: own_world_run
    let mut physics = IsolatedWorld::new();
    physics.world_mut().insert_resource(Steps::default());
    physics.scheduler_mut().add_systems(StageLabel::Update, step);

    physics.tick(); // runs its scheduler once over its world
    physics.tick();
    assert_eq!(physics.read_resource::<Steps>().map(|s| s.0), Some(2));
    // ANCHOR_END: own_world_run
}

// ANCHOR: bridge_types
struct SpawnRocks(u32); // main -> simulation

struct RockCount(usize); // simulation -> main, as a resource

fn spawn_rocks(mut requests: EventReader<SpawnRocks>, commands: &mut Commands) {
    for request in requests.read() {
        for _ in 0..request.0 {
            commands.spawn(Health(10));
        }
    }
}
// ANCHOR_END: bridge_types

#[test]
fn a_world_on_another_thread() {
    // ANCHOR: thread
    let mut world = World::new();
    let (to_sim, from_main) = WorldBridge::new();

    let mut sim = IsolatedWorld::new();
    sim.world_mut().add_event::<SpawnRocks>();
    sim.scheduler_mut().add_systems(StageLabel::Update, spawn_rocks);

    to_sim.send_action_event(SpawnRocks(3)); // queued until the other side applies it
    to_sim.send_action_event(SpawnRocks(2));

    let worker = std::thread::spawn(move || {
        from_main.apply_incoming(sim.world_mut()); // the events arrive, in order
        sim.tick(); // and are read in this frame
        let rocks = sim.world_mut().entity_count();
        from_main.send_action(Box::new(move |world: &mut World| {
            world.insert_resource(RockCount(rocks));
        }));
    });
    worker.join().unwrap();

    to_sim.apply_incoming(&mut world);
    assert_eq!(world.resource::<RockCount>().0, 5);
    // ANCHOR_END: thread
}

// ANCHOR: resource_types
struct Hit(u32); // simulation -> main, sent by a system

#[derive(Default)]
struct Hp(u32);

fn strike(bridge: Res<CloneableBridge>) {
    bridge.send_action_event(Hit(3)); // a system sends through its world's end
}

fn take_hits(mut hits: EventReader<Hit>, mut hp: ResMut<Hp>) {
    for hit in hits.read() {
        hp.0 -= hit.0;
    }
}
// ANCHOR_END: resource_types

#[test]
fn systems_send_through_a_bridge() {
    // ANCHOR: resource
    let (main_end, sim_end) = CloneableBridge::pair(); // each end sends to the other

    let mut world = World::new();
    world.add_event::<Hit>();
    world.insert_resource(Hp(20));
    world.insert_resource(main_end);
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::First, sync_bridge_cloneable); // applies what arrived
    scheduler.add_systems(StageLabel::Update, take_hits);

    let mut sim = IsolatedWorld::new();
    sim.world_mut().insert_resource(sim_end);
    sim.scheduler_mut().add_systems(StageLabel::Update, strike);

    for _ in 0..2 {
        sim.tick(); // sends a hit
        scheduler.run(&mut world); // applies it in First, takes it in Update
    }
    assert_eq!(world.resource::<Hp>().0, 14);
    // ANCHOR_END: resource
}

#[test]
fn bridged_events_are_read_once() {
    let (to_sim, from_main) = WorldBridge::new();
    let mut sim = IsolatedWorld::new();
    sim.world_mut().add_event::<SpawnRocks>();
    sim.scheduler_mut().add_systems(StageLabel::Update, spawn_rocks);
    sim.tick();

    to_sim.send_action_event(SpawnRocks(3));
    from_main.apply_incoming(sim.world_mut());
    sim.tick();
    sim.tick();
    assert_eq!(sim.world_mut().entity_count(), 3);
}

// ANCHOR: typed_event
#[derive(Serialize, Deserialize)]
struct Score(u32);
// ANCHOR_END: typed_event

#[test]
fn typed_events() {
    // ANCHOR: typed_event_run
    let (to_main, from_sim) = WorldBridge::new();
    let mut main = World::new();

    to_main.send_event(&Score(7));
    from_sim.apply_incoming(&mut main); // the type is not registered: dropped, with a warning

    from_sim.register_event::<Score>(&mut main); // on the receiving world
    to_main.send_event(&Score(8));
    from_sim.apply_incoming(&mut main);
    assert_eq!(main.events::<Score>().len(), 1); // only the second
    // ANCHOR_END: typed_event_run
}

#[test]
fn a_bounded_bridge() {
    // ANCHOR: bounded
    let config = BridgeConfig { capacity: 2, overflow: BridgeOverflow::DropLoud };
    let (to_sim, _from_main) = WorldBridge::with_config(config);
    for n in 0..3 {
        to_sim.send_action_event(SpawnRocks(n)); // the third finds the queue full
    }
    assert_eq!(to_sim.stats().sent(), 2);
    assert_eq!(to_sim.stats().dropped(), 1);
    assert_eq!(to_sim.stats().high_water(), 2);
    // ANCHOR_END: bounded

    let default = BridgeConfig::default();
    assert_eq!((default.capacity, default.overflow), (1024, BridgeOverflow::Block));
}

#[derive(Component)]
struct Selected; // editor state, not saved

// ANCHOR: schema
fn schema() -> WorldRegistrar {
    let mut schema = WorldRegistrar::new();
    schema
        .register_component_serde_json::<Name>()
        .register_component_serde_json::<Health>(); // ChildOf is known to every world
    schema
}
// ANCHOR_END: schema

#[test]
fn moving_entities_between_worlds() {
    // ANCHOR: transfer
    let schema = schema();
    let mut main = schema.new_world();
    let ship = main.spawn((Name("Ship".into()), Health(100), Selected));
    let mast = main.spawn(Name("Mast".into()));
    main.add_relation(mast, ChildOf, ship);
    main.spawn(Name("Elsewhere".into()));

    let mut preview = IsolatedWorld::from_registrar(&schema);
    let ids = exchange::transfer_entities(&main, preview.world_mut(), &[ship]).unwrap();
    let preview_ship = ids[&ship.index()];
    let preview_mast = ids[&mast.index()];

    let preview_world = preview.world_mut();
    assert_eq!(preview_world.entity_count(), 2); // the ship and its tree, nothing else
    assert_eq!(preview_world.target_of(preview_mast, ChildOf), Some(preview_ship));
    // ANCHOR_END: transfer

    // ANCHOR: apply_back
    preview_world.get_mut::<Health>(preview_ship).unwrap().0 = 40; // an edit in the copy

    let edited = exchange::export_entities(preview_world, &[preview_ship], &mut NoContext).unwrap();
    let originals = [ship, mast].map(|e| (ids[&e.index()].index(), e));
    let before = main.entity_count();
    exchange::apply_back(&mut main, &edited, &mut NoContext, &mut |index| {
        originals.iter().find(|(copy, _)| *copy == index).map(|(_, original)| *original)
    })
    .unwrap();

    assert_eq!(main.get::<Health>(ship), Some(&Health(40))); // on the same entity...
    assert_eq!(main.entity_count(), before); // ...not on a duplicate
    assert!(main.get::<Selected>(ship).is_some()); // not in the snapshot, left alone
    // ANCHOR_END: apply_back
}
