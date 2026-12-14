//! `Single<D, F>`: a system parameter for the one entity a query must match, such as the
//! player. The system runs only in frames where exactly one entity matches; with zero or two
//! it is skipped without a word. `Option<Single<D, F>>` also runs when nothing matches.
//!
//! Run: cargo run -p apex-examples --example single

use apex_core::prelude::*;
use apex_scheduler::prelude::*;

#[derive(Component)]
struct Player;

#[derive(Component)]
struct Position(f32);

struct Camera {
    x: f32,
}

/// What the systems did this frame; `main` prints and clears it.
#[derive(Default)]
struct Trace(Vec<String>);

/// `Single` derefs to the query's item, here `Mut<Position>`.
fn move_player(mut player: Single<&mut Position, With<Player>>, mut trace: ResMut<Trace>) {
    player.0 += 1.0;
    trace.0.push(format!("move_player: the player walks to x = {}", player.0));
}

fn follow_player(player: Single<&Position, With<Player>>, mut camera: ResMut<Camera>) {
    camera.x = player.0;
}

/// With `Option`, zero matches is `None` instead of a skip; two matches still skip.
fn show_hud(player: Option<Single<&Position, With<Player>>>, mut trace: ResMut<Trace>) {
    let line = match player {
        Some(position) => format!("show_hud: player at x = {}", position.0),
        None => "show_hud: no player".to_string(),
    };
    trace.0.push(line);
}

fn run_frame(scheduler: &mut Scheduler, world: &mut World, expected: &[&str]) {
    scheduler.run(world);
    let trace = std::mem::take(&mut world.resource_mut::<Trace>().0);
    for line in &trace {
        println!("  {line}");
    }
    println!("  camera at x = {}", world.resource::<Camera>().x);
    assert_eq!(trace, expected);
}

fn main() {
    let mut world = World::new();
    world.insert_resource(Camera { x: 0.0 });
    world.insert_resource(Trace::default());

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, (move_player, follow_player, show_hud).chain());
    scheduler.compile_with_world(&world).unwrap();

    println!("frame 1: one player");
    let player = world.spawn((Player, Position(0.0)));
    run_frame(
        &mut scheduler,
        &mut world,
        &["move_player: the player walks to x = 1", "show_hud: player at x = 1"],
    );
    assert_eq!(world.resource::<Camera>().x, 1.0);

    println!("frame 2: no player - the systems taking Single are skipped");
    world.despawn(player);
    run_frame(&mut scheduler, &mut world, &["show_hud: no player"]);
    assert_eq!(world.resource::<Camera>().x, 1.0, "the camera stayed where it was");

    println!("frame 3: two players - every system here is skipped, show_hud too");
    world.spawn((Player, Position(5.0)));
    world.spawn((Player, Position(9.0)));
    run_frame(&mut scheduler, &mut world, &[]);
    assert_eq!(world.resource::<Camera>().x, 1.0);

    // Nothing reports the skip. When zero or several matches is an error worth handling, take a
    // `Query` and call `single()`, which says which case it was.
    let players = Query::<&Position, With<Player>>::new(&world);
    let error = players.single().map(|_| ()).unwrap_err();
    println!("Query::single says: {error}");
    assert_eq!(error, QuerySingleError::MultipleEntities);
}
