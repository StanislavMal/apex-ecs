//! PARAM-SELF-CONFLICT: every `Cmd` parameter binds the system's one command buffer, so a second
//! one would be a second live `&mut` of it. `system!` rejects it.

apex_core::system! {
    fn two_buffers(a: Cmd, b: Cmd) {}
}

fn main() {}
