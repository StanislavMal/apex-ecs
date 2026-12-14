//! The code of the chapter "Entity templates" (`book/src/templates.md`).
//! Every claim the chapter makes about behaviour is an `assert` here.

use apex_core::impl_entity_template;
use apex_core::prelude::*;
use apex_scheduler::{Scheduler, StageLabel};

// ANCHOR: template
#[derive(Component, Debug, PartialEq)]
struct Health(u32);

#[derive(Component, Debug, PartialEq)]
struct Speed(f32);

struct Goblin {
    health: u32,
    speed: f32,
}

impl EntityTemplate for Goblin {
    fn spawn(&self, world: &mut World, _params: &TemplateParams) -> Entity {
        world.spawn((Health(self.health), Speed(self.speed)))
    }
}
// ANCHOR_END: template

#[test]
fn a_template_spawns_by_name() {
    // ANCHOR: register
    let mut world = World::new();
    world.register_template("goblin", Goblin { health: 30, speed: 4.0 });

    let goblin = world.spawn_template("goblin").unwrap();
    assert_eq!(world.get::<Health>(goblin), Some(&Health(30)));

    assert!(world.spawn_template("dragon").is_none()); // no template by that name
    // ANCHOR_END: register
}

// ANCHOR: params
struct HealthParam;
impl TemplateParam for HealthParam {
    type Value = u32;
}

struct Orc;

impl EntityTemplate for Orc {
    fn spawn(&self, world: &mut World, params: &TemplateParams) -> Entity {
        let health = params.get::<HealthParam>().copied().unwrap_or(50); // 50 unless told otherwise
        world.spawn((Health(health), Speed(3.0)))
    }
}
// ANCHOR_END: params

#[test]
fn parameters_override_what_the_template_chooses() {
    // ANCHOR: params_use
    let mut world = World::new();
    world.register_template("orc", Orc);

    let plain = world.spawn_template("orc").unwrap();
    let boss = world
        .spawn_template_with("orc", &TemplateParams::new().set::<HealthParam>(400))
        .unwrap();

    assert_eq!(world.get::<Health>(plain), Some(&Health(50)));
    assert_eq!(world.get::<Health>(boss), Some(&Health(400)));
    // ANCHOR_END: params_use
}

// ANCHOR: systems
#[derive(Default)]
struct Wave(u32);

fn spawn_wave(commands: &mut Commands, mut wave: ResMut<Wave>) {
    wave.0 += 1;
    for _ in 0..wave.0 {
        commands.spawn_template("goblin");
    }
    commands.spawn_template_with("orc", TemplateParams::new().set::<HealthParam>(100 * wave.0));
}
// ANCHOR_END: systems

#[test]
fn systems_spawn_templates_through_commands() {
    // ANCHOR: systems_run
    let mut world = World::new();
    world.register_template("goblin", Goblin { health: 30, speed: 4.0 });
    world.register_template("orc", Orc);
    world.insert_resource(Wave::default());

    let mut scheduler = Scheduler::new();
    scheduler.add_systems(StageLabel::Update, spawn_wave);
    scheduler.compile_with_world(&world).unwrap();

    scheduler.run(&mut world); // wave 1: one goblin and an orc with 100
    scheduler.run(&mut world); // wave 2: two goblins and an orc with 200
    assert_eq!(world.query::<&Speed>().iter().filter(|s| s.0 == 4.0).count(), 3);

    let mut orcs: Vec<u32> = world.query::<(&Health, &Speed)>().iter()
        .filter(|(_, speed)| speed.0 == 3.0)
        .map(|(health, _)| health.0)
        .collect();
    orcs.sort();
    assert_eq!(orcs, vec![100, 200]);
    // ANCHOR_END: systems_run
}

#[test]
fn a_queued_template_of_an_unknown_name_spawns_nothing() {
    // ANCHOR: unknown
    let mut world = World::new();
    let mut commands = Commands::new();
    commands.spawn_template("dragon"); // never registered
    commands.apply(&mut world);
    assert_eq!(world.entity_count(), 0); // nothing is spawned
    assert_eq!(world.error_handler().counts().warn, 1); // and the world reports it
    // ANCHOR_END: unknown
}

// ANCHOR: parent
#[derive(Component)]
struct Squad;

struct Recruit {
    squad: Entity,
}

impl EntityTemplate for Recruit {
    fn spawn(&self, world: &mut World, _params: &TemplateParams) -> Entity {
        world.spawn(Health(10))
    }

    fn parent(&self) -> Option<Entity> {
        Some(self.squad)
    }
}
// ANCHOR_END: parent

#[test]
fn a_template_with_a_parent_spawns_its_child() {
    // ANCHOR: parent_use
    let mut world = World::new();
    let squad = world.spawn(Squad);
    world.register_template("recruit", Recruit { squad });

    let first = world.spawn_template("recruit").unwrap();
    let second = world.spawn_template("recruit").unwrap();
    assert_eq!(world.target_of(first, ChildOf), Some(squad));
    assert_eq!(world.targets_of(ChildOf, squad).collect::<Vec<_>>(), vec![first, second]);
    // ANCHOR_END: parent_use
}

// ANCHOR: macro
struct Bat {
    speed: f32,
}

impl_entity_template!(Bat, |this, world, _params| world.spawn(Speed(this.speed)));
// ANCHOR_END: macro

#[test]
fn the_macro_writes_the_same_impl() {
    // ANCHOR: macro_use
    let mut world = World::new();
    world.register_template("bat", Bat { speed: 9.0 });
    let bat = world.spawn_template("bat").unwrap();
    assert_eq!(world.get::<Speed>(bat), Some(&Speed(9.0)));
    // ANCHOR_END: macro_use
}
