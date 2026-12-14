//! States: a value that says which part of the program is live. `in_state` runs a system while
//! the state has a value; `on_enter` and `on_exit` run it on the one frame of a change.
//!
//! Run: cargo run -p apex-examples --example states

use apex_core::prelude::*;
use apex_scheduler::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Screen {
    Menu,
    Playing,
    Paused,
}

/// A key pressed this frame, set by `main` in place of a real input system.
#[derive(Clone, Copy, PartialEq)]
enum Key {
    Enter,
    Escape,
    Quit,
}

struct Pressed(Option<Key>);

/// What the systems did this frame, printed and cleared by `main`.
#[derive(Default)]
struct Log(Vec<&'static str>);

// Input handlers: each is live in one state and asks for the next one through `NextState`.
fn menu_input(key: Res<Pressed>, mut next: ResMut<NextState<Screen>>, mut log: ResMut<Log>) {
    if key.0 == Some(Key::Enter) {
        next.set(Screen::Playing);
        log.0.push("Enter: asks for Playing");
    }
}
fn game_input(key: Res<Pressed>, mut next: ResMut<NextState<Screen>>, mut log: ResMut<Log>) {
    if key.0 == Some(Key::Escape) {
        next.set(Screen::Paused);
        log.0.push("Escape: asks for Paused");
    }
}
fn pause_input(key: Res<Pressed>, mut next: ResMut<NextState<Screen>>, mut log: ResMut<Log>) {
    match key.0 {
        Some(Key::Escape) => {
            next.set(Screen::Playing);
            log.0.push("Escape: asks for Playing");
        }
        Some(Key::Quit) => {
            next.set(Screen::Menu);
            log.0.push("Quit: asks for Menu");
        }
        _ => {}
    }
}

fn show_menu(mut log: ResMut<Log>) {
    log.0.push("show menu");
}
fn start_level(mut log: ResMut<Log>) {
    log.0.push("start level");
}
fn play(mut log: ResMut<Log>) {
    log.0.push("play");
}
fn show_pause_overlay(mut log: ResMut<Log>) {
    log.0.push("show pause overlay");
}
fn hide_pause_overlay(mut log: ResMut<Log>) {
    log.0.push("hide pause overlay");
}

fn main() {
    let mut world = World::new();
    world.insert_resource(Pressed(None));
    world.insert_resource(Log::default());

    let mut scheduler = Scheduler::new();
    init_state(&mut world, &mut scheduler, Screen::Menu);
    scheduler.add_systems(
        StageLabel::Update,
        (
            menu_input.run_if(in_state(Screen::Menu)),
            game_input.run_if(in_state(Screen::Playing)),
            pause_input.run_if(in_state(Screen::Paused)),
            show_menu.run_if(on_enter(Screen::Menu)),
            // Leaving the menu, not entering Playing: resuming from Paused enters Playing too.
            start_level.run_if(on_exit(Screen::Menu)),
            hide_pause_overlay.run_if(on_exit(Screen::Paused)),
            show_pause_overlay.run_if(on_enter(Screen::Paused)),
            play.run_if(in_state(Screen::Playing)),
        ),
    );
    scheduler.compile_with_world(&world).unwrap();

    use Key::*;
    let keys = [
        None, Some(Enter), None, Some(Escape), None, Some(Escape), Some(Escape), Some(Quit), None,
    ];
    let mut screens = Vec::new();
    let mut logs = Vec::new();
    for (frame, key) in keys.into_iter().enumerate() {
        world.resource_mut::<Pressed>().0 = key;
        scheduler.run(&mut world);
        // A change asked for in one frame takes effect at the start of the next, so a whole
        // frame sees one state.
        let screen = world.resource::<State<Screen>>().get();
        let log = std::mem::take(&mut world.resource_mut::<Log>().0);
        println!("frame {}  {:<8} {}", frame + 1, format!("{screen:?}"), log.join(", "));
        screens.push(screen);
        logs.push(log);
    }

    use Screen::*;
    assert_eq!(screens, [Menu, Menu, Playing, Playing, Paused, Paused, Playing, Paused, Menu]);
    assert_eq!(logs[0], ["show menu"]); // `on_enter` of the first state fires on the first frame
    assert_eq!(logs[2], ["start level", "play"]); // `on_exit(Menu)` and `in_state(Playing)`
    assert_eq!(logs[4], ["show pause overlay"]);
    assert_eq!(logs[6], ["Escape: asks for Paused", "hide pause overlay", "play"]);
    assert_eq!(logs[8], ["show menu", "hide pause overlay"]);
}
