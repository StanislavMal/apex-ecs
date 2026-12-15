//! A restored row must be seen by `Changed<T>` and `Added<T>`, which skip whole blocks of 256 rows
//! by a per-block bound of the row ticks.
//!
//! Restore writes the columns through `World::insert_dyn`: a fresh entity gets its component
//! appended (above the column's watermark, which the next scan folds into the bounds), a resolved
//! one (apply-back, `restore_merge_with`) gets it replaced in place, usually below the mark, where
//! the write itself must raise the bound. Either road losing the bound hides the loaded data from
//! every consumer gated on change detection - transform propagation, render extract, picking -
//! the very thing restore stamps a fresh tick for. The scans run sequentially and in parallel
//! leaves smaller than a block, so a leaf settles only part of one.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use apex_core::prelude::*;
use apex_core::query::{Added, Changed, Query};
use apex_core::world::ChunkConfig;
use serde::{Deserialize, Serialize};

use apex_serialization::WorldSerializer;

#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Pos(f32);

/// A world of `rows` entities holding `Pos`, with parallel leaves of 37..100 rows.
fn world_of(rows: usize, base: f32) -> World {
    let mut world = World::new();
    world.register_component_serde_json::<Pos>();
    world.set_chunk_config(ChunkConfig {
        min_entities_per_thread: 1,
        dynamic_min_chunk: 37,
        max_chunk_size: 100,
        auto_serial_fallback: false,
        ..ChunkConfig::default()
    });
    for i in 0..rows {
        world.spawn((Pos(base + i as f32),));
    }
    world
}

fn changed(world: &World, since: Tick) -> HashSet<Entity> {
    let mut out = HashSet::new();
    Query::<Entity, Changed<Pos>>::new_with_tick(world, since).for_each(|e, _| {
        out.insert(e);
    });
    out
}

fn changed_par(world: &World, since: Tick) -> HashSet<Entity> {
    let out = Mutex::new(HashSet::new());
    Query::<Entity, Changed<Pos>>::new_with_tick(world, since).par_for_each(|e, _| {
        out.lock().unwrap().insert(e);
    });
    out.into_inner().unwrap()
}

fn added(world: &World, since: Tick) -> HashSet<Entity> {
    let mut out = HashSet::new();
    Query::<Entity, Added<Pos>>::new_with_tick(world, since).for_each(|e, _| {
        out.insert(e);
    });
    out
}

fn added_par(world: &World, since: Tick) -> HashSet<Entity> {
    let out = Mutex::new(HashSet::new());
    Query::<Entity, Added<Pos>>::new_with_tick(world, since).par_for_each(|e, _| {
        out.lock().unwrap().insert(e);
    });
    out.into_inner().unwrap()
}

fn assert_scans(world: &World, since: Tick, changed_rows: &HashSet<Entity>, added_rows: &HashSet<Entity>, at: &str) {
    assert_eq!(&changed(world, since), changed_rows, "{at}: Changed, for_each");
    assert_eq!(&changed_par(world, since), changed_rows, "{at}: Changed, par_for_each");
    assert_eq!(&added(world, since), added_rows, "{at}: Added, for_each");
    assert_eq!(&added_par(world, since), added_rows, "{at}: Added, par_for_each");
}

#[test]
fn restored_rows_are_seen_by_the_block_bounds_of_changed_and_added() {
    let mut world = world_of(700, 0.0);
    let old: Vec<Entity> = {
        let mut v = Vec::new();
        Query::<(Entity, &Pos)>::new(&world).for_each(|e, _| v.push(e));
        v
    };
    assert_eq!(old.len(), 700);

    // Bring the bounds up to the end of the column, then let despawns swap rows into holes, which
    // lowers the watermark to the first hole: restore then appends above a mark that is not `len`.
    // The holes lie in the third block (rows 512..768), the block the appended rows start in, so
    // the scan after the load raises that block's bound (exact below the mark) and rebuilds the
    // fourth one from its rows - the two halves of the catch-up.
    // A scan whose column aggregate shows no change skips the archetype without a catch-up, so the
    // bounds are brought up by a scan that finds one row.
    let since = world.current_tick();
    world.tick();
    world.get_mut::<Pos>(old[5]).unwrap().0 += 1.0;
    let one: HashSet<Entity> = [old[5]].into_iter().collect();
    assert_scans(&world, since, &one, &HashSet::new(), "before the load");
    for &e in old.iter().skip(600).step_by(29) {
        world.despawn(e);
    }
    let survivors: Vec<Entity> = old.iter().copied().filter(|&e| world.is_alive(e)).collect();

    // Classic restore: 300 fresh entities, appended past the old rows and across a block border.
    let source = world_of(300, 1000.0);
    let snapshot = WorldSerializer::snapshot(&source).unwrap();
    let since = world.current_tick();
    world.tick();
    let map = WorldSerializer::restore(&mut world, &snapshot).unwrap();
    let restored: HashSet<Entity> = map.values().copied().collect();
    assert_eq!(restored.len(), 300);
    assert_scans(&world, since, &restored, &restored, "after restore");

    // Apply-back: three snapshot entities resolve onto old rows in three different blocks, so the
    // load replaces their values in place (Changed, not Added); the fourth is spawned fresh.
    let edit = world_of(4, 5000.0);
    let edit_snapshot = WorldSerializer::snapshot(&edit).unwrap();
    let targets = [survivors[3], survivors[300], survivors[600]];
    let mut by_index: HashMap<u32, Entity> = HashMap::new();
    for (snap, &target) in edit_snapshot.entities.iter().zip(&targets) {
        by_index.insert(snap.original_index, target);
    }
    let since = world.current_tick();
    world.tick();
    let map = WorldSerializer::restore_merge_with(
        &mut world,
        &edit_snapshot,
        &mut apex_core::NoContext,
        &mut |index| by_index.get(&index).copied(),
    )
    .unwrap();
    let fresh: HashSet<Entity> = map.values().copied().filter(|e| !targets.contains(e)).collect();
    assert_eq!(fresh.len(), 1);
    for &target in &targets {
        assert!(world.get::<Pos>(target).unwrap().0 >= 5000.0, "apply-back wrote {target:?}");
    }
    let replaced: HashSet<Entity> = targets.iter().copied().chain(fresh.iter().copied()).collect();
    assert_scans(&world, since, &replaced, &fresh, "after apply-back");

    // A sparse write after the load: one old row, one restored row. Every other block must be
    // skippable, so a bound left too old by the load would hide one of these two.
    let since = world.current_tick();
    world.tick();
    let some_restored = *restored.iter().next().unwrap();
    world.get_mut::<Pos>(survivors[10]).unwrap().0 += 1.0;
    world.get_mut::<Pos>(some_restored).unwrap().0 += 1.0;
    let written: HashSet<Entity> = [survivors[10], some_restored].into_iter().collect();
    assert_scans(&world, since, &written, &HashSet::new(), "after a sparse write");
}
