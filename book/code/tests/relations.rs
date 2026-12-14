//! The code of the chapter "Relations and hierarchies" (`book/src/relations.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.

// ANCHOR: imports
use apex_core::prelude::*;
use apex_core::transform::{propagate_transforms, GlobalTransform, LocalTransform};
// ANCHOR_END: imports
use apex_scheduler::{Scheduler, StageLabel};

#[derive(Component, Debug, PartialEq)]
struct Health(u32);

#[derive(Component)]
struct Knight;

#[derive(Component)]
struct Sword;

#[derive(Component)]
struct Shield;

#[test]
fn relate() {
    // ANCHOR: relate
    let mut world = World::new();
    let knight = world.spawn(Knight);
    let sword = world.spawn(Sword);
    let shield = world.spawn(Shield);
    let archetypes = world.archetype_count();

    world.add_relation(knight, Owns, sword);
    world.add_relation(knight, Owns, shield);

    assert!(world.has_relation(knight, Owns, sword));
    assert!(world.has_relation(knight, Owns, shield));
    // Who owns the sword? The subjects pointing at a target:
    assert_eq!(world.targets_of(Owns, sword).collect::<Vec<_>>(), vec![knight]);

    world.remove_relation(knight, Owns, shield);
    assert!(!world.has_relation(knight, Owns, shield));

    // A relation is not a component: the knight did not move to another archetype.
    assert_eq!(world.archetype_count(), archetypes);
    // ANCHOR_END: relate
}

#[test]
fn parent_and_children() {
    // ANCHOR: hierarchy
    let mut world = World::new();
    let ship = world.spawn(Health(100));
    let mut parts = Vec::new();
    world.entity_mut(ship).with_children(|ship| {
        parts.push(ship.spawn(Health(80)).id());
        parts.push(ship.spawn(Health(20)).id());
    });
    let (hull, mast) = (parts[0], parts[1]);

    assert_eq!(world.target_of(hull, ChildOf), Some(ship)); // the parent
    assert_eq!(world.targets_of(ChildOf, ship).collect::<Vec<_>>(), vec![hull, mast]); // the children

    // An entity has one parent: a second ChildOf replaces the first.
    let dock = world.spawn(Health(500));
    world.entity_mut(mast).set_parent(dock);
    assert_eq!(world.target_of(mast, ChildOf), Some(dock));
    assert_eq!(world.targets_of(ChildOf, ship).collect::<Vec<_>>(), vec![hull]);
    // ANCHOR_END: hierarchy
}

#[test]
fn refused_edges() {
    // ANCHOR: refused
    let mut world = World::new();
    let a = world.spawn(Health(1));
    let b = world.spawn(Health(2));
    let gone = world.spawn(Health(3));
    world.despawn(gone);

    world.add_relation(a, ChildOf, a); // to itself
    world.add_relation(a, ChildOf, gone); // to a dead entity
    assert_eq!(world.target_of(a, ChildOf), None);

    world.add_relation(a, ChildOf, b);
    world.add_relation(b, ChildOf, a); // would close a cycle
    assert_eq!(world.target_of(b, ChildOf), None);
    // ANCHOR_END: refused
}

// ANCHOR: custom_kind
#[derive(Clone, Copy)]
struct Orbits;

impl RelationKind for Orbits {
    // A moon goes with its planet.
    fn cascade_delete_on_target_despawn() -> bool {
        true
    }
    // A body orbits one thing at a time.
    fn exclusive() -> bool {
        true
    }
}

#[derive(Clone, Copy)]
struct Follows; // the defaults: many targets, and despawning a target keeps the subjects
impl RelationKind for Follows {}
// ANCHOR_END: custom_kind

#[test]
fn despawn_and_relations() {
    // ANCHOR: despawn
    let mut world = World::new();
    let sun = world.spawn(Health(1000));
    let earth = world.spawn(Health(100));
    let moon = world.spawn(Health(10));
    world.add_relation(earth, Orbits, sun);
    world.add_relation(moon, Orbits, earth);

    let fan = world.spawn(Health(1));
    world.add_relation(fan, Follows, earth);

    world.despawn(earth);
    assert!(!world.is_alive(moon)); // cascades down the Orbits tree
    assert!(world.is_alive(fan)); // Follows does not cascade...
    assert!(!world.has_relation(fan, Follows, earth)); // ...but the relation is gone
    assert!(world.is_alive(sun));

    let comet = world.spawn(Health(3));
    world.add_relation(comet, Follows, sun);
    world.despawn(comet); // a despawned subject takes its own relations along
    assert_eq!(world.targets_of(Follows, sun).count(), 0);
    // ANCHOR_END: despawn
}

#[test]
fn despawn_recursive_on_a_plain_kind() {
    // ANCHOR: despawn_recursive
    let mut world = World::new();
    let leader = world.spawn(Health(10));
    let first = world.spawn(Health(5));
    let second = world.spawn(Health(5));
    world.add_relation(first, Follows, leader);
    world.add_relation(second, Follows, first);

    world.despawn_recursive(Follows, leader); // the leader and every follower down the chain
    assert!(!world.is_alive(first));
    assert!(!world.is_alive(second));
    // ANCHOR_END: despawn_recursive
}

#[test]
fn sibling_order() {
    // ANCHOR: order
    let mut world = World::new();
    let menu = world.spawn(Health(0));
    let [a, b, c] = [1, 2, 3].map(|n| world.spawn(Health(n)));
    for item in [a, b, c] {
        world.add_relation(item, ChildOf, menu); // each goes to the end
    }
    let children = |world: &World| world.targets_of(ChildOf, menu).collect::<Vec<_>>();

    world.remove_relation(b, ChildOf, menu);
    assert_eq!(children(&world), vec![a, c]); // removal keeps the others' order

    world.insert_relation_at(b, ChildOf, menu, 0);
    assert_eq!(children(&world), vec![b, a, c]);

    assert!(world.set_relation_index(c, ChildOf, menu, 1)); // move an existing child
    assert_eq!(children(&world), vec![b, c, a]);
    assert_eq!(world.relation_index(a, ChildOf, menu), Some(2));

    let stranger = world.spawn(Health(9));
    assert!(!world.set_relation_index(stranger, ChildOf, menu, 0)); // moves, never creates
    // ANCHOR_END: order
}

#[test]
fn queries_over_relations() {
    // ANCHOR: query_relation
    let mut world = World::new();
    let fleet = world.spawn(Knight);
    let lone = world.spawn(Health(7));
    let [x, y] = [30, 40].map(|hp| world.spawn(Health(hp)));
    world.add_relation(x, ChildOf, fleet);
    world.add_relation(y, ChildOf, fleet);
    let other = world.spawn(Knight);
    world.add_relation(lone, ChildOf, other);

    // The children of one parent, with their data:
    let mut fleet_hp: Vec<u32> =
        world.query_relation::<ChildOf, &Health>(ChildOf, fleet).map(|(_, hp)| hp.0).collect();
    fleet_hp.sort();
    assert_eq!(fleet_hp, vec![30, 40]);

    // Every entity that has a parent at all:
    assert_eq!(world.query_wildcard::<ChildOf, &Health>(ChildOf).count(), 3);
    // ANCHOR_END: query_relation
}

// ANCHOR: hooks
#[derive(Default)]
struct Outline(Vec<&'static str>);

fn on_attach(world: &mut World, _child: Entity, _parent: Entity) {
    world.resource_mut::<Outline>().0.push("attach");
}

fn on_detach(world: &mut World, _child: Entity, _parent: Entity) {
    world.resource_mut::<Outline>().0.push("detach");
}

fn on_reorder(world: &mut World, _child: Entity, _parent: Entity) {
    world.resource_mut::<Outline>().0.push("reorder");
}
// ANCHOR_END: hooks

#[test]
fn relation_hooks() {
    // ANCHOR: hooks_run
    let mut world = World::new();
    world.insert_resource(Outline::default());
    world.on_relation_add::<ChildOf>(on_attach);
    world.on_relation_remove::<ChildOf>(on_detach);
    world.on_relation_reorder::<ChildOf>(on_reorder);

    let [old, new] = [0, 0].map(|hp| world.spawn(Health(hp)));
    let [first, second] = [1, 2].map(|hp| world.spawn(Health(hp)));
    world.add_relation(first, ChildOf, old);
    world.add_relation(second, ChildOf, old);
    world.set_relation_index(second, ChildOf, old, 0);
    world.add_relation(first, ChildOf, new); // a move to another parent
    world.despawn(new); // takes the child with it

    assert_eq!(
        world.resource::<Outline>().0,
        ["attach", "attach", "reorder", "detach", "attach", "detach"]
    );
    // ANCHOR_END: hooks_run
}

// ANCHOR: in_systems
#[derive(Default)]
struct Crews(Vec<usize>);

system! {
    fn count_crews(ships: (&Knight,), crew: Related<ChildOf>, crews: ResMut<Crews>) {
        crews.0.clear();
        ships.for_each(|ship, _| crews.0.push(crew.targets_of(ship).count()));
    }
}

fn board(
    commands: &mut Commands,
    sailors: Query<Entity, Without<Knight>>,
    ships: Query<Entity, With<Knight>>,
) {
    let Some(ship) = ships.iter().next() else { return };
    for sailor in sailors.iter() {
        commands.add_relation(sailor, ChildOf, ship);
    }
}
// ANCHOR_END: in_systems

#[test]
fn relations_in_systems() {
    // ANCHOR: in_systems_run
    let mut world = World::new();
    world.insert_resource(Crews::default());
    world.spawn(Knight);
    world.spawn(Health(1));
    world.spawn(Health(2));

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, board);
    scheduler.add_systems(StageLabel::PostUpdate, count_crews);
    scheduler.run(&mut world);

    assert_eq!(world.resource::<Crews>().0, vec![2]); // boarded in Update, counted in PostUpdate
    // ANCHOR_END: in_systems_run
}

#[test]
fn transforms_follow_the_hierarchy() {
    // ANCHOR: transforms
    let mut world = World::new();
    let ship = world.spawn(LocalTransform::from_xyz(10.0, 0.0, 0.0));
    let mast = world.spawn(LocalTransform::from_xyz(0.0, 5.0, 0.0));
    world.entity_mut(mast).set_parent(ship);
    assert!(world.get::<GlobalTransform>(mast).is_none()); // made by the first propagation

    propagate_transforms(&mut world);
    let at = |world: &World, e| world.get::<GlobalTransform>(e).unwrap().translation;
    assert_eq!((at(&world, mast).x, at(&world, mast).y), (10.0, 5.0));

    // Move the parent: the child follows on the next propagation.
    world.get_mut::<LocalTransform>(ship).unwrap().translation.x = 20.0;
    propagate_transforms(&mut world);
    assert_eq!(at(&world, mast).x, 20.0);
    // ANCHOR_END: transforms
}

#[test]
fn reparenting_does_not_move_by_itself() {
    // ANCHOR: reparent
    let mut world = World::new();
    let ship = world.spawn(LocalTransform::from_xyz(10.0, 0.0, 0.0));
    let dock = world.spawn(LocalTransform::from_xyz(-50.0, 0.0, 0.0));
    let mast = world.spawn(LocalTransform::from_xyz(0.0, 5.0, 0.0));
    world.entity_mut(mast).set_parent(ship);
    propagate_transforms(&mut world);
    let at = |world: &World, e| world.get::<GlobalTransform>(e).unwrap().translation.x;

    world.entity_mut(mast).set_parent(dock);
    propagate_transforms(&mut world);
    assert_eq!(at(&world, mast), 10.0); // still where the old parent put it

    // Say what you meant. Here: keep the local offset, follow the new parent.
    world.get_mut::<LocalTransform>(mast).unwrap().set_changed();
    propagate_transforms(&mut world);
    assert_eq!(at(&world, mast), -50.0);
    // ANCHOR_END: reparent
}

#[test]
fn propagation_as_a_system() {
    // ANCHOR: transform_system
    let mut world = World::new();
    let ship = world.spawn(LocalTransform::from_xyz(3.0, 0.0, 0.0));

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::PostUpdate, propagate_transforms);
    scheduler.run(&mut world);

    assert_eq!(world.get::<GlobalTransform>(ship).unwrap().translation.x, 3.0);
    // ANCHOR_END: transform_system
}
