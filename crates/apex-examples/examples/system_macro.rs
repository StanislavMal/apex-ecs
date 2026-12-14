//! The `system!` macro next to the plain functions that do the same work: a query with
//! resources, events as slices, commands, a system with its own state, and an exclusive system.
//! Both sets run the same little simulation and must produce the same log.
//!
//! Run: cargo run -p apex-examples --example system_macro

use apex_core::prelude::*;
use apex_scheduler::prelude::*;

#[derive(Component)]
struct Crate(&'static str);

#[derive(Component)]
struct Height(f32);

/// Added to a crate once it is on the ground, so it stops falling.
#[derive(Component)]
struct Grounded;

struct Gravity(f32);

struct Landed(&'static str);

#[derive(Default)]
struct Log(Vec<String>);

// THE MACRO FORMS
//
// The query is written as the tuple of its shape; filters stand in it and yield `()`. A system
// has at most one query. `Res<T>`/`ResMut<T>` are resources, `&mut Vec<E>` sends events of type
// `E`, `&[E]` reads them, `Cmd` records commands. Every parameter is already bound mutably.

system! {
    fn fall(
        crates: (&Crate, &mut Height, Without<Grounded>),
        gravity: Res<Gravity>,
        cmd: Cmd,
        landed: &mut Vec<Landed>,
    ) {
        crates.for_each_mut(|entity, (name, mut height, ())| {
            height.0 = (height.0 - gravity.0).max(0.0);
            if height.0 == 0.0 {
                cmd.entity(entity).insert(Grounded);
                landed.send(Landed(name.0));
            }
        });
    }
}

// A system with state of its own is a struct: its fields and their starting values come first,
// and `s: &mut Self` reaches them in the body. The state lives as long as the system.
system! {
    struct Announcer {
        frame: u32 = 0,
    }
    fn run(s: &mut Self, landed: &[Landed], log: ResMut<Log>) {
        s.frame += 1;
        let frame = s.frame;
        log.0.extend(landed.iter().map(|event| format!("frame {frame}: crate {} landed", event.0)));
    }
}

// An exclusive system takes the whole world and nothing else. It can do anything at once, and
// runs alone: use it for setup and for work that reshapes the world.
system! {
    fn drop_crates(world: &mut World) {
        for (name, height) in [("A", 1.0), ("B", 2.5), ("C", 4.0)] {
            world.spawn((Crate(name), Height(height)));
        }
    }
}

// THE SAME SYSTEMS AS PLAIN FUNCTIONS
//
// Parameters as in Bevy: `Query<D, F>` (a system may take several), `EventWriter`/`EventReader`,
// `&mut Commands`. State lives in the variables a closure captures.
//
// Which to pick: the two forms mix freely in one scheduler. The macro is shorter for a system
// with one query and reads events as a slice; a plain function is the choice when a system needs
// two queries, and reads like Bevy.

fn fall_fn(
    mut crates: Query<(Entity, &Crate, &mut Height), Without<Grounded>>,
    gravity: Res<Gravity>,
    commands: &mut Commands,
    mut landed: EventWriter<Landed>,
) {
    for (entity, name, mut height) in crates.iter_mut() {
        height.0 = (height.0 - gravity.0).max(0.0);
        if height.0 == 0.0 {
            commands.entity(entity).insert(Grounded);
            landed.send(Landed(name.0));
        }
    }
}

fn announcer_fn() -> impl FnMut(EventReader<Landed>, ResMut<Log>) + Send + Sync + 'static {
    let mut frame = 0;
    move |mut landed: EventReader<Landed>, mut log: ResMut<Log>| {
        frame += 1;
        for event in landed.read() {
            log.0.push(format!("frame {}: crate {} landed", frame, event.0));
        }
    }
}

fn drop_crates_fn(world: &mut World) {
    for (name, height) in [("A", 1.0), ("B", 2.5), ("C", 4.0)] {
        world.spawn((Crate(name), Height(height)));
    }
}

fn new_world() -> World {
    let mut world = World::new();
    world.insert_resource(Gravity(1.0));
    world.insert_resource(Log::default());
    world.add_event::<Landed>();
    world
}

fn main() {
    let mut by_macro = new_world();
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Startup, drop_crates);
    scheduler.add_systems(StageLabel::Update, (fall, Announcer::default()).chain());
    scheduler.compile_with_world(&by_macro).unwrap();
    for _ in 0..5 {
        scheduler.run(&mut by_macro);
    }

    let mut by_fn = new_world();
    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Startup, drop_crates_fn);
    scheduler.add_systems(StageLabel::Update, (fall_fn, announcer_fn()).chain());
    scheduler.compile_with_world(&by_fn).unwrap();
    for _ in 0..5 {
        scheduler.run(&mut by_fn);
    }

    let log = &by_macro.resource::<Log>().0;
    for line in log {
        println!("{line}");
    }
    assert_eq!(
        *log,
        ["frame 1: crate A landed", "frame 3: crate B landed", "frame 4: crate C landed"]
    );
    assert_eq!(by_fn.resource::<Log>().0, *log);
    println!("the plain functions wrote the same log");
}
