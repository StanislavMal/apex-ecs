//! A cart carries a crate, and a cat sits on the crate. Each one stores its `LocalTransform`
//! relative to its parent; `propagate_transforms` turns the `ChildOf` chain into a
//! `GlobalTransform` per entity, and recomputes only the subtrees whose `LocalTransform` changed.
//!
//! Run: cargo run -p apex-examples --example transform_hierarchy

use apex_core::prelude::*;
use apex_core::transform::{propagate_transforms, GlobalTransform, LocalTransform};
use apex_scheduler::prelude::*;

#[derive(Component)]
struct Name(&'static str);

/// How many more steps the cart can drive.
#[derive(Component)]
struct Fuel(u32);

#[derive(Component)]
struct Cat;

/// Sent from outside the schedule: the cat jumps up on the next frame.
struct Jump;

/// The names whose `GlobalTransform` changed this frame, in the order the reporter saw them.
#[derive(Default)]
struct Recomputed(Vec<&'static str>);

/// Moves the cart one unit along x while it has fuel. Only touch the transform when moving:
/// a mutable access marks `LocalTransform` changed, and a changed one is propagated again.
fn drive(mut carts: Query<(&mut LocalTransform, &mut Fuel)>) {
    carts.for_each_mut(|_, (mut transform, mut fuel)| {
        if fuel.0 > 0 {
            fuel.0 -= 1;
            transform.translation.x += 1.0;
        }
    });
}

fn jump(mut jumps: EventReader<Jump>, mut cats: Query<&mut LocalTransform, With<Cat>>) {
    for _ in jumps.read() {
        cats.for_each_mut(|_, mut transform| transform.translation.y += 1.0);
    }
}

/// Runs after propagation and sees exactly the entities it recomputed.
fn report(
    moved: Query<(&Name, &GlobalTransform), Changed<GlobalTransform>>,
    mut recomputed: ResMut<Recomputed>,
) {
    for (name, global) in moved.iter() {
        let at = global.translation;
        println!("  {:<5} now at ({}, {}, {})", name.0, at.x, at.y, at.z);
        recomputed.0.push(name.0);
    }
}

fn main() {
    let mut world = World::new();
    world.insert_resource(Recomputed::default());
    world.add_event::<Jump>();

    // Spawn only `LocalTransform`: the first propagation adds `GlobalTransform`.
    let cart = world.spawn((Name("cart"), LocalTransform::from_xyz(0.0, 0.0, 0.0), Fuel(2)));
    let crate_ = world.spawn((Name("crate"), LocalTransform::from_xyz(0.0, 1.0, 0.0)));
    let cat = world.spawn((Name("cat"), Cat, LocalTransform::from_xyz(0.0, 0.5, 0.0)));
    world.entity_mut(crate_).set_parent(cart);
    world.entity_mut(cat).set_parent(crate_);

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (drive, jump));
    // Movement happens in Update; the world positions follow in PostUpdate.
    scheduler.add_systems(StageLabel::PostUpdate, (propagate_transforms, report).chain());
    scheduler.compile_with_world(&world).unwrap();

    let mut frames = Vec::new();
    for frame in 1..=4 {
        if frame == 4 {
            world.send_event(Jump);
        }
        println!("frame {frame}:");
        scheduler.run(&mut world);
        let mut recomputed = std::mem::take(&mut world.resource_mut::<Recomputed>().0);
        if recomputed.is_empty() {
            println!("  nothing moved, nothing recomputed");
        }
        recomputed.sort();
        frames.push(recomputed);
    }

    // Frames 1-2: the cart drives, and the whole chain follows it.
    assert_eq!(frames[0], ["cart", "cat", "crate"]);
    assert_eq!(frames[1], ["cart", "cat", "crate"]);
    // Frame 3: out of fuel - no `LocalTransform` changed, so propagation did no work.
    assert!(frames[2].is_empty());
    // Frame 4: only the cat moved itself; its parents keep their transforms.
    assert_eq!(frames[3], ["cat"]);

    let at = |e| world.get::<GlobalTransform>(e).unwrap().translation;
    assert_eq!((at(cart).x, at(cart).y), (2.0, 0.0));
    assert_eq!((at(crate_).x, at(crate_).y), (2.0, 1.0));
    assert_eq!((at(cat).x, at(cat).y), (2.0, 2.5));
}
