//! Gameplay written in Lua: a script declares systems with `system{}`, and the scheduler runs
//! them every frame like Rust systems. Components of any shape reach Lua as tables: a `Vec` as an
//! array, a `HashMap` as a table by key, an enum without data as a set of constants.
//!
//! Run: cargo run -p apex-examples --example scripting

use std::collections::HashMap;

use apex_core::prelude::*;
use apex_scheduler::Scheduler;
use apex_scripting::{ScriptEngine, Scriptable, WorldScriptingExt};

#[derive(Component, Scriptable, Clone, Debug, PartialEq)]
struct Name(String); // one unnamed field: `name._value` in Lua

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

#[derive(Component, Scriptable, Clone, Debug, PartialEq)]
struct Health {
    current: f32,
    max: f32,
}

/// What a unit carries: a list of items and the ammunition of each kind.
#[derive(Component, Scriptable, Clone, Debug, PartialEq)]
struct Pack {
    items: Vec<String>,
    ammo: HashMap<String, i32>,
}

#[derive(Component, Scriptable, Clone, Copy, Debug, PartialEq)]
enum Mood {
    Calm,
    Fleeing,
}

const GAMEPLAY: &str = r#"
system{
    name  = "movement",
    query = {"Read:Velocity", "Write:Position"},
    fn = function()
        for e in query({"Read:Velocity", "Write:Position"}) do
            e.position.x = e.position.x + e.velocity.x * delta_time()
            e.position.y = e.position.y + e.velocity.y * delta_time()
            commit(e) -- a written value goes back to the world only when committed
        end
    end,
}

-- Poison drains every unit. A unit at zero is removed and a recruit takes its place.
system{
    name  = "poison",
    query = {"Read:Name", "Write:Health"},
    fn = function()
        for e in query({"Read:Name", "Write:Health"}) do
            e.health.current = e.health.current - 40 * delta_time()
            if e.health.current > 0 then
                commit(e)
            else
                despawn(e.entity)
                spawn_entity({
                    name     = Name.new("Recruit of " .. e.name._value),
                    position = Position.new(0, 0),
                    health   = Health.new(100, 100),
                    pack     = Pack.new({"spear"}, {}),
                    mood     = Mood.Calm,
                })
            end
        end
    end,
}

-- A unit below half health flees: it drops the last item of its pack and all its arrows.
system{
    name  = "morale",
    query = {"Read:Health", "Write:Mood", "Write:Pack"},
    fn = function()
        for e in query({"Read:Health", "Write:Mood", "Write:Pack"}) do
            if e.mood == Mood.Calm and e.health.current < e.health.max / 2 then
                e.mood = Mood.Fleeing
                table.remove(e.pack.items)
                e.pack.ammo["arrows"] = 0
                commit(e)
            end
        end
    end,
}
"#;

fn main() {
    // A Lua system that fails logs its error and the frame goes on: keep a logger to see it.
    env_logger::Builder::new().filter_level(log::LevelFilter::Info).init();

    let mut world = World::new();
    let mut engine = ScriptEngine::new();
    world.register_scriptable::<Name>(&mut engine);
    world.register_scriptable::<Position>(&mut engine);
    world.register_scriptable::<Velocity>(&mut engine);
    world.register_scriptable::<Health>(&mut engine);
    world.register_scriptable::<Pack>(&mut engine);
    world.register_scriptable::<Mood>(&mut engine);

    let archer = world.spawn((
        Name("Archer".into()),
        Position { x: 0.0, y: 0.0 },
        Velocity { x: 2.0, y: 0.0 },
        Health { current: 100.0, max: 100.0 },
        Pack {
            items: vec!["bread".into(), "bow".into()],
            ammo: HashMap::from([("arrows".into(), 12), ("bolts".into(), 4)]),
        },
        Mood::Calm,
    ));
    let scout = world.spawn((
        Name("Scout".into()),
        Position { x: 5.0, y: 5.0 },
        Velocity { x: 0.0, y: -1.0 },
        Health { current: 30.0, max: 30.0 },
        Pack { items: vec!["map".into()], ammo: HashMap::new() },
        Mood::Calm,
    ));

    engine.load_script_str("gameplay", GAMEPLAY).expect("the script compiles");
    let mut scheduler = Scheduler::new();
    engine.register_systems(&mut scheduler); // each system{} becomes a system of Update

    for frame in 1..=3 {
        engine.set_delta_time(0.5); // what delta_time() returns this frame
        scheduler.run(&mut world);

        // Spawns and despawns from Lua are deferred like commands: applied when the stage ends.
        world.query::<(&Name, &Health, &Mood, &Position, &Pack)>().for_each(
            |_, (name, health, mood, position, pack)| {
                println!(
                    "frame {frame}: {:<17} {:>3} hp  {:<7}  at ({}, {})  carries {:?}, {} arrows",
                    name.0,
                    health.current,
                    format!("{mood:?}"),
                    position.x,
                    position.y,
                    pack.items,
                    pack.ammo.get("arrows").copied().unwrap_or(0),
                );
            },
        );
    }

    assert!(!world.is_alive(scout)); // poisoned to death on frame 2
    let names = world.query::<(Entity, &Name)>();
    let (recruit, _) = names.iter().find(|(_, n)| n.0 == "Recruit of Scout").expect("a recruit");
    assert_eq!(world.get::<Health>(recruit).unwrap().current, 80.0); // one frame of poison

    assert_eq!(world.get::<Position>(archer), Some(&Position { x: 3.0, y: 0.0 }));
    assert_eq!(world.get::<Health>(archer).unwrap().current, 40.0);
    assert_eq!(world.get::<Mood>(archer), Some(&Mood::Fleeing));
    let pack = world.get::<Pack>(archer).unwrap();
    assert_eq!(pack.items, ["bread"]);
    assert_eq!(pack.ammo["arrows"], 0);
    assert_eq!(pack.ammo["bolts"], 4); // the rest of the table comes back untouched
}
