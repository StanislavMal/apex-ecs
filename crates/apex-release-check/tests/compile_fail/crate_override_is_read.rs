use apex_ecs::prelude::*;

#[derive(Component)]
#[apex(crate = no_such_crate)]
struct Position;

fn main() {}
