//! A query built from the world reads `Changed`/`Added` against the world's window.
//!
//! `World::query`, `World::query_mut`, `Query::new*` and the relation queries compared against
//! `Tick::ZERO` - every row changed, always - while `QueryState::query` and `QueryBuilder` took
//! `world.last_run_tick()`. Outside a schedule that window is the last frame boundary; inside an
//! exclusive system it is the system's own last run (EXCL-CHANGED).

use apex_core::prelude::*;

#[derive(Component)]
struct Pos(f32);

#[test]
fn every_world_query_reads_against_the_worlds_window() {
    let mut world = World::new();
    let parent = world.spawn(Pos(9.0));
    let moved = world.spawn(Pos(0.0));
    let still = world.spawn(Pos(1.0));
    world.add_relation(moved, ChildOf, parent);
    world.add_relation(still, ChildOf, parent);
    world.advance_change_tick(); // a frame boundary: everything so far is old
    world.get_mut::<Pos>(moved).unwrap().0 = 2.0;
    world.spawn(Pos(3.0)); // added after the boundary

    assert_eq!(world.query::<(&Pos, Changed<Pos>)>().iter().count(), 2);
    assert_eq!(world.query::<(&Pos, Added<Pos>)>().iter().count(), 1);
    assert_eq!(Query::<&Pos, Changed<Pos>>::new(&world).iter().count(), 2);
    assert_eq!(world.query_wildcard::<ChildOf, (&Pos, Changed<Pos>)>(ChildOf).count(), 1);
    assert_eq!(world.query_relation::<ChildOf, (&Pos, Changed<Pos>)>(ChildOf, parent).count(), 1);
    // SAFETY: no other view of the world is live while this query is.
    let unchecked = unsafe {
        Query::<&Pos, Changed<Pos>>::new_unchecked(world.as_unsafe_world_cell_readonly())
            .iter()
            .count()
    };
    assert_eq!(unchecked, 2);
    assert_eq!(world.query_mut::<(&mut Pos, Changed<Pos>)>().iter_mut().count(), 2);
    assert_eq!(Query::<&mut Pos, Changed<Pos>>::new_mut(&mut world).iter_mut().count(), 2);
}

#[test]
fn before_the_first_frame_boundary_everything_is_new() {
    let mut world = World::new();
    world.spawn(Pos(0.0));
    world.spawn(Pos(1.0));
    assert_eq!(world.query::<(&Pos, Changed<Pos>)>().iter().count(), 2);
    assert_eq!(world.query::<(&Pos, Added<Pos>)>().iter().count(), 2);
}

/// A reader that has never run starts from `Tick::first_window`: older than every tick the
/// world can still carry. `Tick::ZERO` stops meaning that once the tick passes 2^31.
#[test]
fn the_first_window_is_older_than_every_live_tick() {
    for current in [Tick(5), Tick((1 << 31) + 7), Tick(u32::MAX - 3)] {
        let first = Tick::first_window(current);
        // Rows are clamped to MAX_CHANGE_AGE, re-checked every 2^26 ticks.
        let oldest_row = Tick(current.0.wrapping_sub(Tick::MAX_CHANGE_AGE + (1 << 26)));
        for row in [oldest_row, Tick(current.0.wrapping_sub(1)), current] {
            assert!(row.is_newer_than(first), "row {row:?} at {current:?}");
        }
    }
    let past_wrap = Tick((1 << 31) + 7);
    assert!(!Tick(past_wrap.0 - 1).is_newer_than(Tick::ZERO)); // what ZERO got wrong
}
