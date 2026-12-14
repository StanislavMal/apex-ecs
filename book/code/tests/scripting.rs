//! The code of the chapter "Scripting with Lua" (`book/src/scripting.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

// ANCHOR: imports
use apex_core::prelude::*;
use apex_scheduler::{Scheduler, StageLabel};
use apex_scripting::{ScriptEngine, ScriptError, Scriptable, WorldScriptingExt};
// ANCHOR_END: imports

// ANCHOR: types
#[derive(Component, Scriptable, Clone, Debug, PartialEq)]
struct Position {
    x: f32,
    y: f32,
}

#[derive(Component, Scriptable, Clone, Debug, PartialEq)]
struct Velocity {
    x: f32,
    y: f32,
}

#[derive(Component, Scriptable, Clone)]
struct Frozen; // a marker: a filter in queries

#[derive(Scriptable, Clone, Debug, PartialEq)]
struct Score {
    value: i32,
} // a resource

#[derive(Scriptable, Clone, Debug, PartialEq)]
struct Hit {
    damage: i32,
} // an event
// ANCHOR_END: types

// ANCHOR: register
fn setup() -> (World, ScriptEngine) {
    let mut world = World::new();
    let mut engine = ScriptEngine::new();
    world.register_scriptable::<Position>(&mut engine);
    world.register_scriptable::<Velocity>(&mut engine);
    world.register_scriptable::<Frozen>(&mut engine);
    world.register_scriptable_resource::<Score>(&mut engine);
    world.register_scriptable_event::<Hit>(&mut engine);
    (world, engine)
}
// ANCHOR_END: register

// ANCHOR: script
const MOVEMENT: &str = r#"
system{
    name  = "movement",
    query = {"Read:Velocity", "Write:Position", "Without:Frozen"},
    fn = function()
        local dt = delta_time()
        for e in query({"Read:Velocity", "Write:Position", "Without:Frozen"}) do
            e.position.x = e.position.x + e.velocity.x * dt
            e.position.y = e.position.y + e.velocity.y * dt
            commit(e)
        end
    end,
}
"#;
// ANCHOR_END: script

#[test]
fn lua_systems() -> Result<(), ScriptError> {
    // ANCHOR: run
    let (mut world, mut engine) = setup();
    let ship = world.spawn((Position { x: 0.0, y: 0.0 }, Velocity { x: 2.0, y: 4.0 }));
    let rock = world.spawn((Position { x: 0.0, y: 0.0 }, Velocity { x: 1.0, y: 1.0 }, Frozen));

    engine.load_script_str("movement", MOVEMENT)?; // compiled now; the first one loaded is active
    let mut scheduler = Scheduler::new();
    engine.register_systems(&mut scheduler); // each system{} of the active script becomes a system

    engine.set_delta_time(0.5); // what delta_time() returns this frame
    scheduler.run(&mut world);

    assert_eq!(world.get::<Position>(ship), Some(&Position { x: 1.0, y: 2.0 }));
    assert_eq!(world.get::<Position>(rock), Some(&Position { x: 0.0, y: 0.0 }));
    // ANCHOR_END: run
    Ok(())
}

// ANCHOR: after_lua
#[derive(Default)]
struct Seen(Vec<f32>);

fn after_lua(positions: Query<&Position, Changed<Position>>, mut seen: ResMut<Seen>) {
    seen.0.extend(positions.iter().map(|p| p.x));
}
// ANCHOR_END: after_lua

#[test]
fn lua_and_rust_together() -> Result<(), ScriptError> {
    let (mut world, mut engine) = setup();
    engine.load_script_str("movement", MOVEMENT)?;
    // ANCHOR: with_rust
    world.insert_resource(Seen::default());
    world.spawn((Position { x: 0.0, y: 0.0 }, Velocity { x: 2.0, y: 4.0 }));
    let mut scheduler = Scheduler::new();
    engine.register_systems(&mut scheduler); // Lua systems go to Update
    scheduler.add_systems(StageLabel::PostUpdate, after_lua);

    engine.set_delta_time(1.0);
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Seen>().0, vec![2.0]); // Changed<Position> saw the Lua write
    // ANCHOR_END: with_rust
    Ok(())
}

// ANCHOR: count_hits
#[derive(Default)]
struct Hits(Vec<i32>);

fn count_hits(mut hits: EventReader<Hit>, mut seen: ResMut<Hits>) {
    seen.0.extend(hits.read().into_iter().map(|h| h.damage));
}
// ANCHOR_END: count_hits

// ANCHOR: effects
const EFFECTS: &str = r#"
system{
    name  = "effects",
    query = {"Read:Position"},
    fn = function()
        for e in query({"Read:Position"}) do
            if e.position.x > 100 then
                despawn(e.entity)
            end
        end
        spawn_entity({ position = Position.new(0, 0) })
        local score = read_resource("Score")
        score.value = score.value + 1
        write_resource("Score", score)
        emit_event("Hit", Hit.new(7))
    end,
}
"#;
// ANCHOR_END: effects

#[test]
fn effects() -> Result<(), ScriptError> {
    let (mut world, mut engine) = setup();
    engine.load_script_str("effects", EFFECTS)?;
    let mut scheduler = Scheduler::new();
    engine.register_systems(&mut scheduler);
    // ANCHOR: effects_run
    world.insert_resource(Score { value: 0 });
    let far = world.spawn(Position { x: 500.0, y: 0.0 });

    scheduler.run(&mut world); // the effects apply after the stage, like commands
    assert!(!world.is_alive(far));
    assert_eq!(world.entity_count(), 1); // the one spawn_entity made
    assert_eq!(world.resource::<Score>().value, 1);
    // ANCHOR_END: effects_run
    Ok(())
}

#[test]
fn events_from_lua() -> Result<(), ScriptError> {
    let (mut world, mut engine) = setup();
    world.insert_resource(Score { value: 0 });
    engine.load_script_str("effects", EFFECTS)?;
    // ANCHOR: lua_events
    world.insert_resource(Hits::default());
    let mut scheduler = Scheduler::new();
    engine.register_systems(&mut scheduler);
    scheduler.add_systems(StageLabel::PostUpdate, count_hits);

    scheduler.run(&mut world);
    assert_eq!(world.resource::<Hits>().0, vec![7]); // sent in Update, read in PostUpdate
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Hits>().0, vec![7, 7]); // one a frame, each read once
    // ANCHOR_END: lua_events
    Ok(())
}

#[test]
fn errors() -> Result<(), ScriptError> {
    let (mut world, mut engine) = setup();
    // ANCHOR: errors
    let broken = engine.load_script_str("broken", "system{ name = ");
    assert!(matches!(broken, Err(ScriptError::Compile { .. }))); // refused at load

    engine.load_script_str(
        "faulty",
        r#"
        system{ name = "faulty", query = {"Write:Position"}, fn = function()
            error("boom")
        end }
        system{ name = "fine", query = {"Write:Velocity"}, fn = function()
            for e in query({"Write:Velocity"}) do e.velocity.x = 9; commit(e) end
        end }
        "#,
    )?;
    engine.set_active("faulty")?;
    let ship = world.spawn((Position { x: 1.0, y: 1.0 }, Velocity { x: 0.0, y: 0.0 }));
    let mut scheduler = Scheduler::new();
    engine.register_systems(&mut scheduler);

    scheduler.run(&mut world); // "faulty" fails: logged, and the frame goes on
    assert_eq!(world.get::<Velocity>(ship), Some(&Velocity { x: 9.0, y: 0.0 }));
    // ANCHOR_END: errors
    Ok(())
}

#[derive(Component, Scriptable, Clone)]
struct Secret {
    code: i32,
}

#[test]
fn declared_access() -> Result<(), ScriptError> {
    let (mut world, mut engine) = setup();
    world.spawn((Position { x: 1.0, y: 1.0 }, Secret { code: 1 }));
    // ANCHOR: declared
    engine.load_script_str(
        "access",
        r#"
        system{ name = "unknown", query = {"Write:Secret"}, fn = function() end }
        system{ name = "sneaky", query = {"Read:Position"}, fn = function()
            for e in query({"Write:Position"}) do e.position.x = 50; commit(e) end
        end }
        "#,
    )?;
    let mut scheduler = Scheduler::new();
    engine.register_systems(&mut scheduler);
    scheduler.run(&mut world);

    assert!(!scheduler.debug_plan().contains("unknown")); // Secret is not registered: refused
    let mut xs = Vec::new();
    world.query::<&Position>().for_each(|_, p| xs.push(p.x));
    assert_eq!(xs, vec![1.0]); // "sneaky" declared a read, so its write was refused
    // ANCHOR_END: declared
    Ok(())
}

fn push_script(speed: f32) -> String {
    format!(
        r#"system{{ name = "push", query = {{"Write:Position"}}, fn = function()
    for e in query({{"Write:Position"}}) do e.position.x = e.position.x + {speed}; commit(e) end
end }}"#
    )
}

#[test]
fn hot_reload() -> Result<(), ScriptError> {
    let dir = apex_test_dir::TestDir::new("book_scripting_hot_reload");
    let scripts: &Path = &dir;
    std::fs::write(scripts.join("push.lua"), push_script(1.0)).unwrap();
    // ANCHOR: hot_reload
    let mut world = World::new();
    let mut engine = ScriptEngine::with_dir(scripts); // watches the directory
    world.register_scriptable::<Position>(&mut engine);
    engine.load_scripts()?; // every .lua file in it; push.lua is the active one
    let ship = world.spawn(Position { x: 0.0, y: 0.0 });
    let mut scheduler = Scheduler::new();
    engine.register_systems(&mut scheduler);
    scheduler.run(&mut world);
    assert_eq!(world.get::<Position>(ship).unwrap().x, 1.0);
    // ANCHOR_END: hot_reload
    std::thread::sleep(Duration::from_millis(200)); // let the watcher arm
    std::fs::write(scripts.join("push.lua"), push_script(10.0)).unwrap();
    let start = Instant::now();
    let mut step = 0.0;
    while step != 10.0 && start.elapsed() < Duration::from_secs(10) {
        let before = world.get::<Position>(ship).unwrap().x;
        // ANCHOR: hot_reload_frame
        // Once a frame, before the scheduler runs:
        if engine.poll_hot_reload() {
            // a changed file was recompiled: replace the script's systems
            engine.register_systems(&mut scheduler);
        }
        scheduler.run(&mut world);
        // ANCHOR_END: hot_reload_frame
        step = world.get::<Position>(ship).unwrap().x - before;
        std::thread::sleep(Duration::from_millis(30));
    }
    assert_eq!(step, 10.0); // the edited script runs, the old one no longer does
    Ok(())
}

#[test]
fn monolithic_run() -> Result<(), ScriptError> {
    let (mut world, mut engine) = setup();
    let ship = world.spawn((Position { x: 0.0, y: 0.0 }, Velocity { x: 3.0, y: 0.0 }));
    // ANCHOR: run_fn
    engine.load_script_str(
        "game",
        r#"
        function run()
            for e in query({"Read:Velocity", "Write:Position"}) do
                e.position.x = e.position.x + e.velocity.x * delta_time()
                commit(e)
            end
        end
        "#,
    )?;
    engine.run(2.0, &mut world); // the whole script, once, outside the scheduler
    assert_eq!(world.get::<Position>(ship).unwrap().x, 6.0);
    // ANCHOR_END: run_fn
    Ok(())
}

// ANCHOR: shapes
#[derive(Component, Scriptable, Clone, Debug, PartialEq)]
struct Fuel(f32); // one field: `_value` in Lua

#[derive(Component, Scriptable, Clone, Copy, Debug, PartialEq)]
enum Stance {
    Idle,
    Running,
} // no data: constants in Lua
// ANCHOR_END: shapes

#[test]
fn shapes_in_lua() -> Result<(), ScriptError> {
    let (mut world, mut engine) = setup();
    world.register_scriptable::<Fuel>(&mut engine);
    world.register_scriptable::<Stance>(&mut engine);
    // ANCHOR: shapes_run
    let ship = world.spawn((Fuel(10.0), Stance::Idle));
    engine.load_script_str(
        "burn",
        r#"
        system{ name = "burn", query = {"Write:Fuel", "Write:Stance"}, fn = function()
            for e in query({"Write:Fuel", "Write:Stance"}) do
                e.fuel._value = e.fuel._value - 1
                e.stance = Stance.Running
                commit(e)
            end
            spawn_entity({ position = Position.new(3, 4) }) -- a constructor per type
        end }
        "#,
    )?;
    let mut scheduler = Scheduler::new();
    engine.register_systems(&mut scheduler);
    scheduler.run(&mut world);

    assert_eq!(world.get::<Fuel>(ship), Some(&Fuel(9.0)));
    assert_eq!(world.get::<Stance>(ship), Some(&Stance::Running));
    let mut spawned = Vec::new();
    world.query::<&Position>().for_each(|_, p| spawned.push(p.clone()));
    assert_eq!(spawned, vec![Position { x: 3.0, y: 4.0 }]);
    // ANCHOR_END: shapes_run
    Ok(())
}

// ANCHOR: collections
#[derive(Component, Scriptable, Clone, Debug, PartialEq)]
struct Cargo {
    items: Vec<String>,            // an array: items[1] is the first
    weights: HashMap<String, f32>, // a table keyed by name
}
// ANCHOR_END: collections

#[test]
fn collections_in_lua() -> Result<(), ScriptError> {
    let (mut world, mut engine) = setup();
    world.register_scriptable::<Cargo>(&mut engine);
    // ANCHOR: collections_run
    let ship = world.spawn(Cargo {
        items: vec!["rope".to_string()],
        weights: HashMap::from([("rope".to_string(), 2.5)]),
    });
    engine.load_script_str(
        "load",
        r#"
        system{ name = "load", query = {"Write:Cargo"}, fn = function()
            for e in query({"Write:Cargo"}) do
                local items = e.cargo.items
                items[#items + 1] = "lamp"
                e.cargo.weights.lamp = e.cargo.weights.rope / 2
                commit(e)
            end
        end }
        "#,
    )?;
    let mut scheduler = Scheduler::new();
    engine.register_systems(&mut scheduler);
    scheduler.run(&mut world);

    let cargo = world.get::<Cargo>(ship).unwrap();
    assert_eq!(cargo.items, vec!["rope", "lamp"]);
    assert_eq!(cargo.weights["lamp"], 1.25);
    // ANCHOR_END: collections_run
    Ok(())
}

#[derive(Scriptable, Clone, Debug, PartialEq, Default)]
struct Note {
    text: String,
} // a resource

#[test]
fn looking_around() -> Result<(), ScriptError> {
    let (mut world, mut engine) = setup();
    world.register_scriptable_resource::<Note>(&mut engine);
    // ANCHOR: looking_around
    world.insert_resource(Score { value: 7 });
    world.insert_resource(Note::default());
    world.spawn(Position { x: 0.0, y: 0.0 });
    world.spawn(Position { x: 1.0, y: 0.0 });
    engine.load_script_str(
        "census",
        r#"
        system{ name = "census", query = {}, fn = function()
            local score = read_resource("Score") -- a copy; nil if there is none
            score.value = score.value + entity_count()
            write_resource("Score", score)
            write_resource("Note", { text = inspect(score) }) -- inspect: any value as text
        end }
        "#,
    )?;
    let mut scheduler = Scheduler::new();
    engine.register_systems(&mut scheduler);
    scheduler.run(&mut world);

    assert_eq!(world.resource::<Score>().value, 9);
    assert_eq!(world.resource::<Note>().text, "{\n  value = 9\n}");
    // ANCHOR_END: looking_around
    Ok(())
}

#[test]
fn a_script_reaches_only_its_api() -> Result<(), ScriptError> {
    let (mut world, mut engine) = setup();
    // ANCHOR: sandbox
    world.insert_resource(Score { value: 0 });
    engine.load_script_str(
        "probe",
        r#"
        system{ name = "probe", query = {}, fn = function()
            local closed = io == nil and os == nil and require == nil and load == nil
                and dofile == nil and setmetatable == nil and debug == nil
            local open = math ~= nil and string ~= nil and table ~= nil and pcall ~= nil
            write_resource("Score", { value = (closed and open) and 1 or 0 })
        end }
        "#,
    )?;
    let mut scheduler = Scheduler::new();
    engine.register_systems(&mut scheduler);
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Score>().value, 1);
    // ANCHOR_END: sandbox
    Ok(())
}

// ANCHOR: json_type
#[derive(Component, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Armor {
    plates: u32,
    rating: f32,
} // serde only: no Scriptable
// ANCHOR_END: json_type

#[test]
fn components_reached_through_json() -> Result<(), ScriptError> {
    let (mut world, mut engine) = setup();
    // ANCHOR: json
    world.register_scriptable_json::<Armor>(&mut engine);
    let knight = world.spawn((Position { x: 0.0, y: 0.0 }, Armor { plates: 3, rating: 0.5 }));
    engine.load_script_str(
        "smith",
        r#"
        system{ name = "smith", query = {"Read:Position", "Write:Armor"}, fn = function()
            for e in query({"Read:Position"}) do
                local armor = get_component(e.entity, "Armor") -- a table, or nil
                if armor and armor.plates < 4 then
                    set_component(e.entity, "Armor", { plates = armor.plates + 1 })
                end
            end
        end }
        "#,
    )?;
    let mut scheduler = Scheduler::new();
    engine.register_systems(&mut scheduler);
    scheduler.run(&mut world);

    // only the field given changed; the write is deferred like the other effects
    assert_eq!(world.get::<Armor>(knight), Some(&Armor { plates: 4, rating: 0.5 }));
    // ANCHOR_END: json
    Ok(())
}

/// The parallel groups of the plan, by system name (as in the chapter "Parallelism").
fn groups(scheduler: &Scheduler) -> Vec<Vec<String>> {
    let mut groups: Vec<Vec<String>> = Vec::new();
    for line in scheduler.debug_plan().lines() {
        if line.starts_with("Group ") {
            groups.push(Vec::new());
        } else if let Some(rest) = line.trim_start().strip_prefix("- ") {
            let name = rest.split(" [").next().unwrap().rsplit("::").next().unwrap();
            groups.last_mut().unwrap().push(name.to_string());
        }
    }
    groups
}

// ANCHOR: census
fn census(ships: Query<&Velocity>) {
    let _ = ships.iter().count();
}
// ANCHOR_END: census

#[test]
fn lua_systems_in_the_plan() -> Result<(), ScriptError> {
    let (mut world, mut engine) = setup();
    world.spawn((Position { x: 0.0, y: 0.0 }, Velocity { x: 0.0, y: 0.0 }, Fuel(1.0)));
    world.register_scriptable::<Fuel>(&mut engine);
    // ANCHOR: plan
    engine.load_script_str(
        "two",
        r#"
        system{ name = "drift", query = {"Write:Position"}, fn = function() end }
        system{ name = "burn", query = {"Write:Fuel"}, fn = function() end }
        "#,
    )?;
    let mut scheduler = Scheduler::new();
    engine.register_systems(&mut scheduler);
    scheduler.add_systems(StageLabel::Update, census);
    scheduler.compile_with_world(&world).unwrap();

    // A Lua system runs beside a Rust system that touches other data;
    // two Lua systems never run at once.
    assert_eq!(groups(&scheduler), [vec!["drift", "census"], vec!["burn"]]);
    // ANCHOR_END: plan
    Ok(())
}

#[test]
fn changed_in_lua() -> Result<(), ScriptError> {
    let (mut world, mut engine) = setup();
    world.insert_resource(Score { value: 0 });
    // ANCHOR: changed
    engine.load_script_str(
        "watch",
        r#"
        system{ name = "watch", query = {"Read:Position", "Changed:Position"}, fn = function()
            local n = 0
            for e in query({"Read:Position", "Changed:Position"}) do n = n + 1 end
            write_resource("Score", Score.new(n))
        end }
        "#,
    )?;
    let ship = world.spawn(Position { x: 0.0, y: 0.0 });
    world.spawn(Position { x: 5.0, y: 0.0 });
    let mut scheduler = Scheduler::new();
    engine.register_systems(&mut scheduler);

    scheduler.run(&mut world);
    assert_eq!(world.resource::<Score>().value, 2); // both new since the system's last run
    world.get_mut::<Position>(ship).unwrap().x = 1.0;
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Score>().value, 1); // only the one that changed
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Score>().value, 0);
    // ANCHOR_END: changed
    Ok(())
}

#[test]
fn auto_commit() -> Result<(), ScriptError> {
    let (mut world, mut engine) = setup();
    // ANCHOR: auto_commit
    engine.set_auto_commit(true); // for every script of this engine
    engine.load_script_str(
        "land",
        r#"
        system{ name = "land", query = {"Write:Position"}, fn = function()
            for e in query({"Write:Position"}) do
                e.position.y = 0 -- no commit(e): committed when the loop moves on
            end
            for e in query({"Write:Position"}) do
                e.position.x = 100
                break -- committed when the loop ends, however it ends
            end
            pcall(function()
                for e in query({"Write:Position"}) do
                    e.position.x = -1
                    error("not finished") -- this row is not committed
                end
            end)
        end }
        "#,
    )?;
    let ship = world.spawn(Position { x: 1.0, y: 5.0 });
    let mut scheduler = Scheduler::new();
    engine.register_systems(&mut scheduler);
    scheduler.run(&mut world);
    assert_eq!(world.get::<Position>(ship), Some(&Position { x: 100.0, y: 0.0 }));
    // ANCHOR_END: auto_commit

    // An iterator called by hand, outside a `for`: its last row is committed at the end of the run.
    engine.load_script_str(
        "by_hand",
        r#"function run() local e = query({"Write:Position"})(); e.position.x = 7 end"#,
    )?;
    engine.set_active("by_hand")?;
    engine.run(0.0, &mut world);
    assert_eq!(world.get::<Position>(ship).unwrap().x, 7.0);
    Ok(())
}

#[test]
fn printing() -> Result<(), ScriptError> {
    let (mut world, mut engine) = setup();
    let ship = world.spawn(Position { x: 0.0, y: 0.0 });
    engine.load_script_str(
        "chatty",
        r#"
        function run()
            print("ships:", entity_count(), {}, nil) -- any values, like Lua's print
            log_warn(Position.new(1, 2))
            for e in query({"Write:Position"}) do e.position.x = 1; commit(e) end
        end
        "#,
    )?;
    engine.run(0.0, &mut world);
    assert_eq!(world.get::<Position>(ship).unwrap().x, 1.0); // the script went on
    Ok(())
}

const WATCH: &str = r#"
system{ name = "watch", query = {"Read:Position", "Changed:Position"}, fn = function()
    local n = 0
    for e in query({"Read:Position", "Changed:Position"}) do n = n + 1 end
    write_resource("Score", Score.new(n))
end }
"#;

#[test]
fn registering_again_without_a_change_costs_nothing() -> Result<(), ScriptError> {
    let (mut world, mut engine) = setup();
    world.insert_resource(Score { value: 0 });
    engine.load_script_str("watch", WATCH)?;
    world.spawn(Position { x: 0.0, y: 0.0 });
    world.spawn(Position { x: 5.0, y: 0.0 });
    let mut scheduler = Scheduler::new();
    // ANCHOR: register_every_frame
    let mut seen = Vec::new();
    for _ in 0..3 {
        engine.register_systems(&mut scheduler); // nothing changed since the last call: no-op
        scheduler.run(&mut world);
        seen.push(world.resource::<Score>().value);
    }
    assert_eq!(seen, vec![2, 0, 0]); // nothing changed after the first frame

    engine.load_script_str("watch", WATCH)?; // a new version of the script
    engine.register_systems(&mut scheduler); // replaces its systems
    scheduler.run(&mut world);
    assert_eq!(world.resource::<Score>().value, 2); // a new system's first run sees everything
    // ANCHOR_END: register_every_frame
    Ok(())
}
