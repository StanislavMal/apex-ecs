//! Run conditions decide, frame by frame, whether a system runs. A condition is any function of
//! the world that returns `bool`; the scheduler's prelude has ready-made ones.
//!
//! Run: cargo run -p apex-examples --example run_conditions

use apex_core::prelude::*;
use apex_scheduler::prelude::*;

struct Paused(bool);

struct Score(u32);

/// Exists once the game is over.
struct GameOver;

/// The systems that ran this frame, printed and cleared by `main`.
#[derive(Default)]
struct Ran(Vec<&'static str>);

/// A condition: a plain function of the world.
fn not_paused(world: &World) -> bool {
    !world.resource::<Paused>().0
}

/// A function that makes a condition, for conditions that take a parameter.
fn score_at_least(n: u32) -> impl Fn(&World) -> bool + Send + Sync + 'static {
    move |world: &World| world.resource::<Score>().0 >= n
}

fn play(mut score: ResMut<Score>, mut ran: ResMut<Ran>) {
    score.0 += 1;
    ran.0.push("play");
}
fn menu(mut ran: ResMut<Ran>) {
    ran.0.push("menu");
}
fn tutorial(mut ran: ResMut<Ran>) {
    ran.0.push("tutorial");
}
fn autosave(mut ran: ResMut<Ran>) {
    ran.0.push("autosave");
}
fn high_score(mut ran: ResMut<Ran>) {
    ran.0.push("high_score");
}

fn main() {
    let mut world = World::new();
    world.insert_resource(Paused(false));
    world.insert_resource(Score(0));
    world.insert_resource(Ran::default());

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(
        StageLabel::Update,
        (
            // Two conditions on one system must both hold. The ready-made ones are typed
            // `Condition`s and go through `run_if_cond`; `.not()` turns one around.
            play.run_if(not_paused)
                .run_if_cond(resource_exists::<GameOver>().not()),
            // `or_else` adds an alternative: the menu shows while paused, or once the game is over.
            menu.run_if(|world: &World| world.resource::<Paused>().0)
                .or_else_cond(resource_exists::<GameOver>()),
            // These count the frames they are asked on.
            tutorial.run_if_cond(run_until(2)),
            autosave.run_if_cond(every_n_frames(3)),
        ),
    );
    // A condition is checked just before its system's group runs. PostUpdate comes after
    // Update, so this one sees the score `play` reached this frame.
    scheduler.add_systems(StageLabel::PostUpdate, high_score.run_if(score_at_least(3)));
    scheduler.compile_with_world(&world).unwrap();

    let mut frames = Vec::new();
    for frame in 1..=6 {
        // What the player does before each frame.
        match frame {
            3 => world.resource_mut::<Paused>().0 = true,
            5 => world.resource_mut::<Paused>().0 = false,
            6 => world.insert_resource(GameOver),
            _ => {}
        }
        scheduler.run(&mut world);
        let ran = std::mem::take(&mut world.resource_mut::<Ran>().0);
        let score = world.resource::<Score>().0;
        println!("frame {frame} (score {score}): {}", ran.join(", "));
        frames.push(ran);
    }

    assert_eq!(
        frames,
        [
            vec!["play", "tutorial", "autosave"],
            vec!["play", "tutorial"],
            vec!["menu"],
            vec!["menu", "autosave"],
            vec!["play", "high_score"],
            vec!["menu", "high_score"],
        ]
    );
}
