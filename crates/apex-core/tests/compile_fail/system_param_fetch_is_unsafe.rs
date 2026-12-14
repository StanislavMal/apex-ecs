//! UNCHECKED-ESCAPES: `SystemParam::fetch` and `validate` borrow what the parameter declares;
//! only a caller that knows the running system declared it may call them, so both are `unsafe`.
#![allow(dead_code, unused_must_use)]

use apex_core::world::SystemContext;
use apex_core::{ResWrite, SystemParam};

struct Score(u32);

fn through_the_trait<'w>(ctx: &'w SystemContext<'w>) {
    <ResWrite<Score> as SystemParam>::fetch(ctx);
    <ResWrite<Score> as SystemParam>::validate(ctx);
}

fn main() {}
