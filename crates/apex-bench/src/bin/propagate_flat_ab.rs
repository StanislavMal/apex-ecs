//! Probe: what `propagate_transforms` costs on hierarchy shapes where the flat road (the `ChildOf`
//! hierarchy kept as parent-before-child arrays) and the classic road (dirty list + relation walk)
//! differ, so two builds of the core can be compared on the SAME rows (an A/B stand).
//!
//! Every row is the median per-frame cost over `FRAMES` frames, after `WARMUP` frames that let the
//! flat arrays get built. The moves happen outside the timed call.
//!
//! - `forest 0.1%`      - 300 roots x 20 nodes, 6 nodes moved per frame (the subtree walk);
//! - `forest 10%`       - the same forest, 600 nodes moved (one sequential pass);
//! - `forest all`       - every node moved (the parallel cut over root subtrees);
//! - `rig 1000 leaves`  - 50 rings x 200 characters x 27 bones (~280k nodes, the many-foxes shape),
//!   1000 leaf bones moved;
//! - `rig all`          - every node of the rig moved (few roots: the classic road on both builds);
//! - `forest edited`    - the forest with one node reparented every frame, 6 nodes moved (the
//!   arrays never settle - the flat road must cost nothing here);
//! - `mass + forest`    - 100k childless movers and the forest, everything moved.
//!
//! Compare builds by alternating their binaries; `APEX_PROP_FLAT=0` switches the flat road off in
//! the new build (a control, not the "before" - that is the old build).
//!
//! Run: `cargo run --release -p apex-bench --bin propagate_flat_ab`
//! Tuning: `FRAMES=40 WARMUP=8`

use apex_core::prelude::*;
use apex_core::transform::{propagate_transforms, LocalTransform};
use std::time::Instant;

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn lt(x: f64) -> LocalTransform {
    LocalTransform::from_xyz(x, 0.5, 0.0)
}

/// `roots` trees of `size` nodes each, every node hung under a random earlier node of its tree.
fn forest(world: &mut World, roots: usize, size: usize, seed: &mut u64) -> Vec<Entity> {
    let mut nodes = Vec::with_capacity(roots * size);
    for r in 0..roots {
        let root = world.spawn((lt(r as f64),));
        let base = nodes.len();
        nodes.push(root);
        for i in 1..size {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            let parent = nodes[base + (*seed as usize) % i];
            let child = world.spawn((lt(i as f64 * 0.1),));
            world.add_relation(child, ChildOf, parent);
            nodes.push(child);
        }
    }
    nodes
}

/// Rings -> characters -> a chain of bones; returns (all nodes, the leaf bones).
fn rig(world: &mut World, rings: usize, chars: usize, bones: usize) -> (Vec<Entity>, Vec<Entity>) {
    let mut all = Vec::new();
    let mut leaves = Vec::new();
    for r in 0..rings {
        let ring = world.spawn((lt(r as f64),));
        all.push(ring);
        for c in 0..chars / rings.max(1) {
            let ch = world.spawn((lt(c as f64),));
            world.add_relation(ch, ChildOf, ring);
            all.push(ch);
            let mut parent = ch;
            for b in 0..bones {
                let bone = world.spawn((lt(b as f64 * 0.01),));
                world.add_relation(bone, ChildOf, parent);
                all.push(bone);
                parent = bone;
            }
            leaves.push(parent);
        }
    }
    (all, leaves)
}

fn nudge(world: &mut World, which: &[Entity], frame: usize) {
    for &e in which {
        if let Some(mut l) = world.get_mut::<LocalTransform>(e) {
            l.translation.z = frame as f64 * 0.001;
        }
    }
}

fn median_us(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

/// Median frame cost; `edit` runs before the moves of each frame (outside the timing).
fn run(
    world: &mut World,
    movers: &[Entity],
    warmup: usize,
    frames: usize,
    mut edit: impl FnMut(&mut World, usize),
) -> f64 {
    let mut times = Vec::with_capacity(frames);
    for f in 0..warmup + frames {
        world.tick();
        edit(world, f);
        nudge(world, movers, f);
        let t = Instant::now();
        propagate_transforms(world);
        if f >= warmup {
            times.push(t.elapsed().as_secs_f64() * 1e6);
        }
    }
    median_us(times)
}

fn main() {
    let frames = env_usize("FRAMES", 40);
    let warmup = env_usize("WARMUP", 8);
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut rows: Vec<(&str, f64)> = Vec::new();

    let mut w = World::new();
    let nodes = forest(&mut w, 300, 20, &mut seed);
    let few: Vec<Entity> = nodes.iter().copied().step_by(1000).collect();
    rows.push(("forest 0.1%", run(&mut w, &few, warmup, frames, |_, _| {})));
    let tenth: Vec<Entity> = nodes.iter().copied().step_by(10).collect();
    rows.push(("forest 10%", run(&mut w, &tenth, warmup, frames, |_, _| {})));
    rows.push(("forest all", run(&mut w, &nodes, warmup, frames, |_, _| {})));
    // One node hops between two parents every frame: the graph never holds still.
    let (hopper, p0, p1) = (nodes[25], nodes[40], nodes[60]);
    rows.push((
        "forest edited",
        run(&mut w, &few, warmup, frames, move |w, f| {
            w.add_relation(hopper, ChildOf, if f % 2 == 0 { p0 } else { p1 });
        }),
    ));
    drop(w);

    let mut w = World::new();
    let (all, leaves) = rig(&mut w, 50, 10_000, 27);
    rows.push(("rig 1000 leaves", run(&mut w, &leaves[..1000.min(leaves.len())], warmup, frames, |_, _| {})));
    rows.push(("rig all", run(&mut w, &all, warmup, frames.min(15), |_, _| {})));
    drop(w);

    let mut w = World::new();
    let mut movers: Vec<Entity> = (0..100_000).map(|i| w.spawn((lt(i as f64),))).collect();
    movers.extend(forest(&mut w, 300, 20, &mut seed));
    rows.push(("mass + forest", run(&mut w, &movers, warmup, frames, |_, _| {})));

    println!("propagate_flat_ab: FRAMES={frames} WARMUP={warmup} (median per frame, us)");
    for (name, v) in rows {
        println!("{name:<20} {v:>10.1}");
    }
}
