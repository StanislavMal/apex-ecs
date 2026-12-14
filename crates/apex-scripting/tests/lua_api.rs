//! The Lua API surface that the other end-to-end tests do not reach: `delta_time()` and
//! `entity_count()`, the `With:`/`Without:` filters, a struct with one unnamed field (`_value`)
//! as a component and as a resource, auto-commit however a loop ends, `log`/`print` of any values,
//! and the hot reload of a script that defines `run()`.

use std::path::Path;
use std::time::{Duration, Instant};

use apex_core::prelude::*;
use apex_scripting::{ScriptEngine, Scriptable, WorldScriptingExt};

#[derive(Component, Clone, Copy, Debug, PartialEq, Scriptable)]
struct Position {
    x: f32,
    y: f32,
}

#[derive(Component, Clone, Copy, Debug, PartialEq, Scriptable)]
struct Velocity {
    x: f32,
    y: f32,
}

#[derive(Component, Clone, Copy, Debug, PartialEq, Scriptable)]
struct Gravity(f32);

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Scriptable)]
struct Player;

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Scriptable)]
struct Enemy;

#[derive(Clone, Copy, Debug, PartialEq, Scriptable)]
struct Probe {
    a: f32,
    b: f32,
}

/// The positions of the world, sorted by x.
fn xs(world: &World) -> Vec<f32> {
    let mut xs = Vec::new();
    world.query::<&Position>().for_each(|_, p| xs.push(p.x));
    xs.sort_by(f32::total_cmp);
    xs
}

#[test]
fn delta_time_and_entity_count_see_the_frame_and_the_world() {
    let mut world = World::new();
    let mut engine = ScriptEngine::new();
    world.register_scriptable::<Position>(&mut engine);
    world.register_scriptable_resource::<Probe>(&mut engine);
    world.insert_resource(Probe { a: 0.0, b: 0.0 });
    world.spawn(Position { x: 0.0, y: 0.0 });
    world.spawn(Position { x: 1.0, y: 0.0 });
    world.spawn(Position { x: 2.0, y: 0.0 });

    engine
        .load_script_str(
            "probe",
            r#"
            function run()
                write_resource("Probe", Probe.new(delta_time(), entity_count()))
            end
            "#,
        )
        .unwrap();
    engine.run(0.25, &mut world);

    assert_eq!(*world.resource::<Probe>(), Probe { a: 0.25, b: 3.0 });
}

#[test]
fn with_and_without_filter_by_presence() {
    let mut world = World::new();
    let mut engine = ScriptEngine::new();
    world.register_scriptable::<Position>(&mut engine);
    world.register_scriptable::<Player>(&mut engine);
    world.register_scriptable::<Enemy>(&mut engine);
    world.spawn((Position { x: 0.0, y: 0.0 }, Player));
    world.spawn((Position { x: 10.0, y: 0.0 }, Enemy));
    world.spawn(Position { x: 20.0, y: 0.0 });

    engine
        .load_script_str(
            "filters",
            r#"
            function run()
                for e in query({"Write:Position", "With:Player"}) do
                    e.position.x = e.position.x + 1
                    commit(e)
                end
                for e in query({"Write:Position", "Without:Enemy"}) do
                    e.position.x = e.position.x + 100
                    commit(e)
                end
            end
            "#,
        )
        .unwrap();
    engine.run(0.0, &mut world);

    // The player matched both queries, the enemy neither, the third entity only `Without:Enemy`.
    assert_eq!(xs(&world), vec![10.0, 101.0, 120.0]);
}

#[test]
fn a_struct_with_one_unnamed_field_is_a_value_field() {
    let mut world = World::new();
    let mut engine = ScriptEngine::new();
    world.register_scriptable::<Gravity>(&mut engine);
    world.register_scriptable_resource::<Gravity>(&mut engine);
    world.insert_resource(Gravity(9.8));
    let planet = world.spawn(Gravity(1.0));

    engine
        .load_script_str(
            "gravity",
            r#"
            function run()
                local g = read_resource("Gravity")
                write_resource("Gravity", Gravity.new(g._value + 1.0))
                for e in query({"Write:Gravity"}) do
                    e.gravity._value = e.gravity._value * 3
                    commit(e)
                end
                spawn_entity({ gravity = Gravity.new(5.5) })
            end
            "#,
        )
        .unwrap();
    engine.run(0.0, &mut world);

    assert_eq!(world.resource::<Gravity>().0, 10.8);
    assert_eq!(world.get::<Gravity>(planet), Some(&Gravity(3.0)));
    let mut all = Vec::new();
    world.query::<&Gravity>().for_each(|_, g| all.push(g.0));
    all.sort_by(f32::total_cmp);
    assert_eq!(all, vec![3.0, 5.5]);
}

#[test]
fn auto_commit_writes_every_row_of_a_finished_loop() {
    let mut world = World::new();
    let mut engine = ScriptEngine::new();
    world.register_scriptable::<Position>(&mut engine);
    world.register_scriptable::<Velocity>(&mut engine);
    world.spawn((Position { x: 0.0, y: 0.0 }, Velocity { x: 1.0, y: 0.0 }));
    world.spawn((Position { x: 5.0, y: 0.0 }, Velocity { x: 2.0, y: 0.0 }));

    engine.set_auto_commit(true);
    engine
        .load_script_str(
            "integrate",
            r#"
            function run()
                for e in query({"Read:Velocity", "Write:Position"}) do
                    e.position.x = e.position.x + e.velocity.x * delta_time()
                end
            end
            "#,
        )
        .unwrap();
    engine.run(0.5, &mut world);

    assert_eq!(xs(&world), vec![0.5, 6.0]); // the last row too, with no commit() anywhere
}

#[test]
fn log_and_print_do_not_stop_the_script() {
    let mut world = World::new();
    let mut engine = ScriptEngine::new();
    world.register_scriptable::<Position>(&mut engine);
    let ship = world.spawn(Position { x: 0.0, y: 0.0 });

    engine
        .load_script_str(
            "chatty",
            r#"
            function run()
                log("from log")
                print("from print")
                print(42)
                print({1, 2})          -- any type, through tostring
                print(nil, 1, true)    -- any number of values, tab-separated
                print()
                log({}, "and", 2.5)
                log_debug({})
                log_warn(nil)
                log_error(Position.new(1, 2))
                for e in query({"Write:Position"}) do
                    e.position.x = 1
                    commit(e)
                end
            end
            "#,
        )
        .unwrap();
    engine.run(0.0, &mut world);

    assert_eq!(world.get::<Position>(ship).unwrap().x, 1.0);
}

/// Run `script` once over one ship at x = 0 with auto-commit on; the ship's x after it, and the
/// x a second query read in the same run after the first loop (`Probe.a`).
fn auto_commit_run(script: &str) -> (f32, f32) {
    let mut world = World::new();
    let mut engine = ScriptEngine::new();
    world.register_scriptable::<Position>(&mut engine);
    world.register_scriptable_resource::<Probe>(&mut engine);
    world.insert_resource(Probe { a: -1.0, b: 0.0 });
    let ship = world.spawn(Position { x: 0.0, y: 0.0 });
    engine.set_auto_commit(true);
    engine.load_script_str("auto", script).unwrap();
    engine.run(0.0, &mut world);
    (world.get::<Position>(ship).unwrap().x, world.resource::<Probe>().a)
}

/// Writes `Probe.a` = the x the world holds now.
const READ_BACK: &str = r#"
function read_back()
    for e in query({"Read:Position"}) do write_resource("Probe", Probe.new(e.position.x, 0)) end
end
"#;

#[test]
fn auto_commit_commits_a_row_left_by_break() {
    let script = format!(
        r#"{READ_BACK}
        function run()
            for e in query({{"Write:Position"}}) do e.position.x = 7; break end
            read_back()
        end"#
    );
    // Committed when the loop ended, before the next query read it.
    assert_eq!(auto_commit_run(&script), (7.0, 7.0));
}

#[test]
fn auto_commit_commits_a_row_left_by_return() {
    let script = format!(
        r#"{READ_BACK}
        local function first()
            for e in query({{"Write:Position"}}) do e.position.x = 8; return e end
        end
        function run()
            first()
            read_back()
        end"#
    );
    assert_eq!(auto_commit_run(&script), (8.0, 8.0));
}

#[test]
fn auto_commit_does_not_commit_a_row_whose_body_raised() {
    let script = format!(
        r#"{READ_BACK}
        function run()
            pcall(function()
                for e in query({{"Write:Position"}}) do e.position.x = 9; error("boom") end
            end)
            read_back()
        end"#
    );
    // The row did not finish: not committed (a warning names it), and the script goes on.
    assert_eq!(auto_commit_run(&script), (0.0, 0.0));
}

#[test]
fn auto_commit_commits_a_row_of_an_iterator_called_by_hand_at_the_end_of_the_run() {
    let script = r#"
        function run()
            local next_row = query({"Write:Position"})
            local e = next_row()
            e.position.x = 5
        end"#;
    assert_eq!(auto_commit_run(script).0, 5.0);

    let failing = r#"
        function run()
            local next_row = query({"Write:Position"})
            local e = next_row()
            e.position.x = 5
            error("boom")
        end"#;
    assert_eq!(auto_commit_run(failing).0, 0.0); // the run failed: not committed
}

#[test]
fn without_auto_commit_a_row_needs_commit() {
    let mut world = World::new();
    let mut engine = ScriptEngine::new();
    world.register_scriptable::<Position>(&mut engine);
    let ship = world.spawn(Position { x: 0.0, y: 0.0 });
    engine
        .load_script_str(
            "manual",
            r#"function run() for e in query({"Write:Position"}) do e.position.x = 7; break end end"#,
        )
        .unwrap();
    engine.run(0.0, &mut world);
    assert_eq!(world.get::<Position>(ship).unwrap().x, 0.0);
}

#[test]
fn auto_commit_commits_a_row_left_by_break_in_a_script_system() {
    let mut world = World::new();
    let mut engine = ScriptEngine::new();
    world.register_scriptable::<Position>(&mut engine);
    world.spawn(Position { x: 0.0, y: 0.0 });
    world.spawn(Position { x: 0.0, y: 0.0 });
    engine.set_auto_commit(true);
    engine
        .load_script_str(
            "first_only",
            r#"system{ name = "first_only", query = {"Write:Position"}, fn = function()
                for e in query({"Write:Position"}) do e.position.x = 7; break end
            end }"#,
        )
        .unwrap();
    let mut scheduler = apex_scheduler::Scheduler::new();
    engine.register_systems(&mut scheduler);
    scheduler.run(&mut world);
    assert_eq!(xs(&world), vec![0.0, 7.0]); // the row the loop left, and only it
}

fn push_script(step: f32) -> String {
    format!(
        r#"function run()
    for e in query({{"Write:Position"}}) do e.position.x = e.position.x + {step}; commit(e) end
end"#
    )
}

#[test]
fn a_run_script_edited_on_disk_is_reloaded() {
    let dir = apex_test_dir::TestDir::new("lua_api_run_hot_reload");
    let scripts: &Path = &dir;
    std::fs::write(scripts.join("push.lua"), push_script(1.0)).unwrap();

    let mut world = World::new();
    let mut engine = ScriptEngine::with_dir(scripts);
    world.register_scriptable::<Position>(&mut engine);
    engine.load_scripts().unwrap();
    let ship = world.spawn(Position { x: 0.0, y: 0.0 });
    engine.run(0.0, &mut world);
    assert_eq!(world.get::<Position>(ship).unwrap().x, 1.0);

    std::thread::sleep(Duration::from_millis(200)); // let the watcher arm
    std::fs::write(scripts.join("push.lua"), push_script(10.0)).unwrap();
    let start = Instant::now();
    let mut step = 0.0;
    while step != 10.0 && start.elapsed() < Duration::from_secs(10) {
        let before = world.get::<Position>(ship).unwrap().x;
        engine.poll_hot_reload();
        engine.run(0.0, &mut world);
        step = world.get::<Position>(ship).unwrap().x - before;
        std::thread::sleep(Duration::from_millis(30));
    }
    assert_eq!(step, 10.0); // the edited script runs, the old one no longer does
}
