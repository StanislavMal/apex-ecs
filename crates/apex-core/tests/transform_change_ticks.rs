//! `propagate_transforms` marks as changed every `GlobalTransform` it recomputes, and no other:
//! a reader of `Changed<GlobalTransform>` (picking, culling, a render extract) sees exactly what
//! moved. That the scheduler carries such a write from `PostUpdate` to `PreUpdate` of the next
//! frame is covered for any component by the cross-stage change-detection tests of apex-scheduler.

use apex_core::prelude::*;
use apex_core::transform::{propagate_transforms, GlobalTransform, LocalTransform};

fn changed_globals(world: &World) -> Vec<u32> {
    let mut changed: Vec<u32> = world
        .query::<(Entity, Changed<GlobalTransform>)>()
        .iter()
        .map(|(entity, _)| entity.index())
        .collect();
    changed.sort();
    changed
}

#[test]
fn propagation_marks_changed_exactly_the_globals_it_recomputes() {
    let mut world = World::new();
    let root = world.spawn(LocalTransform::from_xyz(0.0, 0.0, 0.0));
    let child = world.spawn(LocalTransform::from_xyz(0.0, 1.0, 0.0));
    let grandchild = world.spawn(LocalTransform::from_xyz(0.0, 1.0, 0.0));
    let unrelated = world.spawn(LocalTransform::from_xyz(5.0, 0.0, 0.0));
    world.entity_mut(child).set_parent(root);
    world.entity_mut(grandchild).set_parent(child);

    propagate_transforms(&mut world);
    assert_eq!(
        changed_globals(&world),
        [root, child, grandchild, unrelated].map(|e| e.index()),
        "the first propagation creates every GlobalTransform"
    );

    // Moving a root re-stamps its whole subtree and nothing outside it.
    world.advance_change_tick();
    world.get_mut::<LocalTransform>(root).unwrap().translation.x = 1.0;
    propagate_transforms(&mut world);
    assert_eq!(changed_globals(&world), [root, child, grandchild].map(|e| e.index()));
    assert_eq!(world.get::<GlobalTransform>(grandchild).unwrap().translation.x, 1.0);

    // Nothing moved: propagation writes nothing.
    world.advance_change_tick();
    propagate_transforms(&mut world);
    assert_eq!(changed_globals(&world), Vec::<u32>::new());

    // A leaf moved: only the leaf is re-stamped, its ancestors are not.
    world.advance_change_tick();
    world.get_mut::<LocalTransform>(grandchild).unwrap().translation.y = 2.0;
    propagate_transforms(&mut world);
    assert_eq!(changed_globals(&world), [grandchild.index()]);
}
