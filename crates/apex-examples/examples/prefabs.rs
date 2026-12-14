//! Two ways to stamp out the same kind of entity: a prefab, which is data (JSON, with children,
//! overridable per copy), and an `EntityTemplate`, which is code (a registered spawn function
//! that takes typed parameters). Typed parameters reach prefabs too, when they name a component.
//!
//! Run: cargo run -p apex-examples --example prefabs

use apex_core::prelude::*;
use apex_scheduler::prelude::*;
use apex_serialization::{PrefabComponent, PrefabLoader};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Component, Serialize, Deserialize, Debug, PartialEq)]
struct Name(String);

#[derive(Component, Serialize, Deserialize, Debug, PartialEq)]
struct Health {
    hp: u32,
}

#[derive(Component, Serialize, Deserialize, Debug, PartialEq)]
struct Damage(u32);

// A prefab names its components by their full type name; this example's crate is `prefabs`.
const ORC: &str = r#"{
    "name": "Orc",
    "components": [
        { "type_name": "prefabs::Name",   "value": "Orc" },
        { "type_name": "prefabs::Health", "value": { "hp": 30 } }
    ],
    "children": [
        { "name": "Club", "components": [
            { "type_name": "prefabs::Name",   "value": "Club" },
            { "type_name": "prefabs::Damage", "value": 4 }
        ] }
    ]
}"#;

/// A typed parameter that sets the `Health` of a prefab's root entity.
struct OrcHp;
impl TemplateParam for OrcHp {
    type Value = Health;
    fn component_type_name() -> &'static str {
        std::any::type_name::<Health>() // "prefabs::Health", as the prefab writes it
    }
}

/// A template is code: it spawns whatever it likes and reads the parameters it was given.
struct Goblin;

/// A typed parameter of the goblin template.
struct GoblinHp;
impl TemplateParam for GoblinHp {
    type Value = u32;
}

impl EntityTemplate for Goblin {
    fn spawn(&self, world: &mut World, params: &TemplateParams) -> Entity {
        let hp = params.get::<GoblinHp>().copied().unwrap_or(7);
        world.spawn((Name("Goblin".into()), Health { hp }))
    }
}

/// Systems spawn from a template through commands.
fn reinforce(commands: &mut Commands) {
    commands.spawn_template("goblin");
}

fn describe(world: &World, entity: Entity) -> String {
    let name = &world.get::<Name>(entity).unwrap().0;
    let hp = world.get::<Health>(entity).unwrap().hp;
    let mut text = format!("{name} (hp {hp})");
    for item in world.targets_of(ChildOf, entity) {
        text += &format!(" with a {}", world.get::<Name>(item).unwrap().0);
    }
    text
}

fn main() {
    let mut world = World::new();
    // A prefab can only use components registered with a serde format.
    world.register_component_serde_json::<Name>();
    world.register_component_serde_json::<Health>();
    world.register_component_serde_json::<Damage>();

    let mut prefabs = PrefabLoader::new();
    let orc = prefabs.load_json(ORC).unwrap().clone();
    let (components, children) = (orc.components.len(), orc.children.len());
    println!("loaded prefab {}: {components} components, {children} child", orc.name);

    // Every instantiation is a fresh copy of the whole tree, here the orc and its club.
    let grunt = prefabs.instantiate(&mut world, &orc, &[], None, None).unwrap();
    println!("spawned {}", describe(&world, grunt));

    // Overrides replace components of the root entity for this copy only.
    let overrides = [
        PrefabComponent { type_name: "prefabs::Name".into(), value: json!("Orc Chief") },
        PrefabComponent { type_name: "prefabs::Health".into(), value: json!({ "hp": 60 }) },
    ];
    let chief = prefabs.instantiate(&mut world, &orc, &overrides, None, None).unwrap();
    println!("spawned {}", describe(&world, chief));

    // A parameter naming a component replaces it on the root (the club keeps its own values).
    let params = TemplateParams::new().set::<OrcHp>(Health { hp: 45 });
    let veteran = prefabs.instantiate(&mut world, &orc, &[], None, Some(&params)).unwrap();
    println!("spawned {}, hp set by OrcHp", describe(&world, veteran));

    // `spawn_template` uses the template's defaults; `spawn_template_with` passes parameters.
    // Both return `None` when no template is registered under the name.
    world.register_template("goblin", Goblin);
    let scout = world.spawn_template("goblin").unwrap();
    let brute = world
        .spawn_template_with("goblin", &TemplateParams::new().set::<GoblinHp>(25))
        .unwrap();
    println!("spawned {} from the goblin template", describe(&world, scout));
    println!("spawned {} from the goblin template with GoblinHp", describe(&world, brute));

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, reinforce);
    scheduler.compile_with_world(&world).unwrap();
    scheduler.run(&mut world);
    let goblins = world.query::<&Name>().iter().filter(|n| n.0 == "Goblin").count();
    println!("a system called in reinforcements: {goblins} goblins now");

    assert_eq!(world.get::<Health>(grunt), Some(&Health { hp: 30 }));
    assert_eq!(world.get::<Health>(chief), Some(&Health { hp: 60 }));
    assert_eq!(world.get::<Health>(veteran), Some(&Health { hp: 45 }));
    let club = world.targets_of(ChildOf, chief).next().unwrap();
    assert_eq!(world.get::<Damage>(club), Some(&Damage(4)), "each copy has its own club");
    assert_ne!(club, world.targets_of(ChildOf, grunt).next().unwrap());
    assert_eq!(world.get::<Health>(scout).unwrap().hp, 7);
    assert_eq!(world.get::<Health>(brute).unwrap().hp, 25);
    assert_eq!(goblins, 3);
    assert!(world.spawn_template("troll").is_none());
}
