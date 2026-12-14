//! `WorldQuery` is sealed: its methods are the crate's iteration machinery and change without
//! notice, so no other crate may implement it - not even with `unsafe impl`.
#![allow(dead_code)]

use apex_core::query::WorldQuery;

struct MyShape;

unsafe impl WorldQuery for MyShape {}

fn main() {}
